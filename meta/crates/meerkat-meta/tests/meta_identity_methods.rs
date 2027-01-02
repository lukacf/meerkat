#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::uninlined_format_args
)]

//! `meta/identity/*`: the changes and reads of a mob's long-term agents,
//! through a real gateway.
//!
//! Each row is a `rpc_gateway` process on a pipe, on a persistent state
//! directory, with an identity roster the row answers as the SDK host and
//! the launch's identity policy in `runtime_options.identity_creation`. The
//! row speaks JSON-RPC as the stdio host (the operator, on the host surface
//! `rpc`) and reads back what it changed through the family's own reads and
//! through Meta's status of the agent.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// A configured agent with a plain name.
const HOST_A: &str = "host-a";
/// A configured agent whose name the member id encoding rewrites.
const DESK: &str = "desk:front";
/// A configured agent of the profile no rule of the rows' policy names.
const REVIEWER: &str = "reviewer-a";

const MOB_CONFIG: &str = r#"
[mob]
id = "meta-identity-methods-test"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true

[profiles.reviewer]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.reviewer.tools]
comms = true
"#;

/// The JSON-RPC code of every refusal of the family.
const REFUSED: i64 = -32058;
const LINE_WAIT: Duration = Duration::from_mins(3);

/// The family's methods, in the order `meta/capabilities` lists them.
const METHODS: [&str; 15] = [
    "meta/identity/adopt",
    "meta/identity/get",
    "meta/identity/list",
    "meta/identity/operation",
    "meta/identity/create",
    "meta/identity/update",
    "meta/identity/archive",
    "meta/identity/unarchive",
    "meta/identity/remove",
    "meta/identity/withdraw",
    "meta/identity/changes_hold",
    "meta/identity/directory",
    "meta/identity/plan",
    "meta/identity/settle_preparation",
    "meta/identity/tools",
];

/// The rows' policy: the stdio host may make every change of an agent of
/// the profile `worker`, at once. Every rule selects by target profile, so
/// nothing is said of an agent of the profile `reviewer`: its changes get
/// the default, deny.
fn worker_policy() -> Value {
    json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive", "capability", "peers", "profile", "archive",
                       "remove", "adopt"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
        "peers": {"default": "allow"},
    })
}

/// `policy`, with a rule for a change of an agent's tools
/// (`approval.tools`) that selects whom and what its first approval rule
/// selects, as the row has left that rule, and gives the same outcome. A
/// change of tools is no change class: no approval rule names it, and
/// without this rule it is refused.
fn tools_ruled_as_the_first_rule(policy: &mut Value) {
    let mut rule = policy["approval"]["rules"][0].clone();
    rule.as_object_mut()
        .expect("the first approval rule")
        .remove("change");
    policy["approval"]["tools"] = json!({"rules": [rule]});
}

/// One `rpc_gateway` process on a pipe. Requests go to its stdin; a reader
/// thread hands every stdout line to the row, and the row answers the
/// gateway's roster callback as the SDK host.
struct Gateway {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    next_id: u64,
    /// Roster entries the row answers the roster callback after the three
    /// every row has. Empty unless a row adds some.
    more_roster: Vec<Value>,
}

impl Gateway {
    fn start(scratch: &Path) -> Self {
        Self::start_with(scratch, Some("sk-regression-test"))
    }

    /// [`Self::start`] of a child that holds no provider key at all: its
    /// environment is cleared and given only a fixed minimal search path, a
    /// home inside `scratch` and the two state directories, so nothing of
    /// the host's environment or home reaches it.
    ///
    /// Not closed by this start: a file at a fixed path outside the home
    /// (a system-wide configuration, were the host to hold one), and an
    /// authorizer that asks a cloud metadata address for a token with no
    /// variable at all, which only a profile bound to it would use. No row
    /// that starts this way binds such a profile.
    fn start_keyless(scratch: &Path) -> Self {
        Self::start_with(scratch, None)
    }

    fn start_with(scratch: &Path, placeholder_key: Option<&str>) -> Self {
        Self::start_with_archive(scratch, placeholder_key, None)
    }

    fn start_with_archive(
        scratch: &Path,
        placeholder_key: Option<&str>,
        archive: Option<&Path>,
    ) -> Self {
        let stderr = File::create(scratch.join(format!(
            "gateway-{}.stderr",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        )))
        .expect("gateway stderr file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command.arg("--persistent");
        if let Some(directory) = archive {
            command
                .arg("--instruction-archive-dir")
                .arg(directory)
                .args(["--instruction-archive-ttl-seconds", "3600"]);
        }
        match placeholder_key {
            Some(key) => {
                command.env("OPENAI_API_KEY", key);
            }
            None => {
                let home = scratch.join("home");
                std::fs::create_dir_all(&home).expect("the child's home");
                command
                    .env_clear()
                    .env("HOME", home)
                    .env("PATH", "/usr/bin:/bin");
            }
        }
        let mut child = command
            .env("XDG_STATE_HOME", scratch.join("xdg-state"))
            .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
            .current_dir(scratch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr))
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
            stdin,
            lines,
            next_id: 0,
            more_roster: Vec::new(),
        }
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").expect("write");
        self.stdin.flush().expect("flush");
    }

    /// The NAMES of the variables in the child's environment, sorted; never
    /// a value. The read waits, within a bound, for the child's program to
    /// be in place: between a spawn and the end of the child's exec the
    /// kernel answers an empty environment for it, which is no environment
    /// of the gateway's.
    #[cfg(target_os = "linux")]
    fn environment_names(&self) -> Vec<String> {
        let path = format!("/proc/{}/environ", self.child.id());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let raw = loop {
            let raw = std::fs::read(&path).expect("the child's environment");
            if !raw.is_empty() || std::time::Instant::now() >= deadline {
                break raw;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut names: Vec<String> = raw
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let name = entry.split(|byte| *byte == b'=').next().unwrap_or_default();
                String::from_utf8_lossy(name).into_owned()
            })
            .collect();
        names.sort();
        names
    }

    /// Send `method` and read stdout until its answer, answering the
    /// gateway's roster callback on the way.
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = format!("identity-{}", self.next_id);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(LINE_WAIT)
                .unwrap_or_else(|_| panic!("no answer to {method}"));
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
                    "callback/roster_provider/roster" => {
                        let mut roster = vec![
                            json!({"identity": HOST_A, "profile": "worker",
                                   "display_name": "Host A",
                                   "additional_instructions": ["Keep the ledger."],
                                   "labels": {"desk": "east"}}),
                            json!({"identity": DESK, "profile": "worker",
                                   "labels": {"team": "core", "shift": "day", "floor": "2",
                                              "zone": "b"}}),
                            json!({"identity": REVIEWER, "profile": "reviewer"}),
                        ];
                        roster.extend(self.more_roster.iter().cloned());
                        json!({"jsonrpc": "2.0", "id": callback_id, "result": roster})
                    }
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

    /// `meta/init` on `state` with the identity roster and, when the row
    /// gives one, the identity policy.
    fn init(&mut self, state: &Path, policy: Option<Value>) -> Value {
        self.init_mob(state, MOB_CONFIG, policy)
    }

    /// [`Self::init`] with the mob configuration `mob_config`.
    fn init_mob(&mut self, state: &Path, mob_config: &str, policy: Option<Value>) -> Value {
        let mut runtime_options = json!({"demo_llm": true});
        if let Some(policy) = policy {
            runtime_options["identity_creation"] = policy;
        }
        self.init_with(state, mob_config, runtime_options)
    }

    /// `meta/init` on `state` with the identity roster, the mob
    /// configuration `mob_config` and the runtime options `runtime_options`
    /// as they are.
    fn init_with(&mut self, state: &Path, mob_config: &str, runtime_options: Value) -> Value {
        self.rpc(
            "meta/init",
            json!({
                "mob_config": mob_config,
                "persistent_state": state,
                "has_roster_provider": true,
                "runtime_options": runtime_options,
            }),
        )
    }

    /// A gateway launched on `scratch` with `policy`, its init accepted.
    fn launched(scratch: &Path, policy: Option<Value>) -> Self {
        let mut gateway = Self::start(scratch);
        let init = gateway.init(&scratch.join("state"), policy);
        assert!(
            init["error"].is_null() && init["result"]["contract_version"].is_string(),
            "the launch is accepted: {init:#}"
        );
        gateway
    }

    fn launched_keyless(scratch: &Path, policy: Option<Value>) -> Self {
        let mut gateway = Self::start_keyless(scratch);
        let init = gateway.init(&scratch.join("state"), policy);
        assert!(init["error"].is_null() && init["result"]["contract_version"].is_string());
        gateway
    }

    /// The result of `method`, which must answer one.
    fn ok(&mut self, method: &str, params: Value) -> Value {
        let answer = self.rpc(method, params.clone());
        assert!(
            answer["error"].is_null(),
            "{method} {params} answers a result: {answer:#}"
        );
        answer["result"].clone()
    }

    /// The refusal of `method`: the `data` of the family's one error.
    fn refused(&mut self, method: &str, params: Value) -> Value {
        let answer = self.rpc(method, params.clone());
        assert_eq!(
            answer["error"]["code"],
            json!(REFUSED),
            "{method} {params} is refused with the family's code: {answer:#}"
        );
        let data = answer["error"]["data"].clone();
        assert_eq!(
            answer["error"]["message"], data["detail"],
            "the error's message is the refusal's sentence: {answer:#}"
        );
        assert!(
            data["retryable"].is_boolean() && data["detail"].is_string(),
            "a refusal says whether it is retryable and what to do: {answer:#}"
        );
        data
    }

    fn get(&mut self, name: &str) -> Value {
        self.ok("meta/identity/get", json!({"name": name}))
    }

    /// The agents a list names, by name.
    fn listed(&mut self, params: Value) -> Vec<Value> {
        self.ok("meta/identity/list", params)["agents"]
            .as_array()
            .expect("a list names agents")
            .clone()
    }

    fn status(&mut self, name: &str) -> Value {
        self.ok("meta/status_identity", json!({"identity": name}))
    }

    /// One tracked turn of `name`, waited until it completes.
    fn turn(&mut self, name: &str, text: &str) {
        let sent = self.ok(
            "meta/send",
            json!({"identity": name, "content": text, "track_turn": true}),
        );
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("an untracked turn: {sent}"))
            .to_string();
        let waited = self.ok(
            "meta/wait_for_turn",
            json!({"identity": name, "ticket": ticket, "timeout_ms": 90_000}),
        );
        assert_eq!(
            waited["state"],
            json!("completed"),
            "the turn {text:?} completes: {waited}"
        );
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn named<'a>(agents: &'a [Value], name: &str) -> &'a Value {
    agents
        .iter()
        .find(|agent| agent["name"] == json!(name))
        .unwrap_or_else(|| panic!("the list names {name}: {agents:?}"))
}

/// The verdict of one directory entry.
fn verdict_of(entry: &Value) -> &str {
    entry["verdict"]
        .as_str()
        .unwrap_or_else(|| panic!("a directory entry carries its verdict flat: {entry:#}"))
}

/// A launch without an identity policy, and one whose policy is not
/// enabled, list the family's methods and serve its reads. Every change and
/// every plan is refused `change_denied`, with a sentence that says the
/// launch gives no identity creation policy; the directory answers every
/// entry not allowed; nothing is written and no method answers method not
/// found.
#[test]
fn a_launch_without_an_enabled_identity_policy_serves_the_reads_and_refuses_every_change() {
    for policy in [None, Some(json!({"enabled": false}))] {
        let scratch = tempfile::tempdir().unwrap();
        let mut gateway = Gateway::launched(scratch.path(), policy.clone());
        let capabilities = gateway.ok("meta/capabilities", json!({}));
        let advertised = capabilities["methods"].as_array().expect("methods");
        for method in METHODS {
            assert!(
                advertised.contains(&json!(method)),
                "{method} is advertised under {policy:?}"
            );
        }

        // The reads answer.
        let agents = gateway.listed(json!({"include_archived": true}));
        let digest = named(&agents, HOST_A)["spec_digest"].clone();
        assert_eq!(gateway.get(HOST_A)["spec_digest"], digest);
        let directory = gateway.ok("meta/identity/directory", json!({}));
        let profiles = directory["profiles"].as_array().expect("profiles");
        let peers = directory["peers"].as_array().expect("peers");
        assert_eq!(profiles.len(), 2, "{directory:#}");
        assert_eq!(peers.len(), 3, "{directory:#}");
        for entry in profiles.iter().chain(peers) {
            assert_eq!(verdict_of(entry), "not_allowed", "{directory:#}");
        }
        let unknown = gateway.ok(
            "meta/identity/operation",
            json!({"request_id": "never-asked"}),
        );
        assert_eq!(unknown["outcome"], json!("unknown"), "{unknown:#}");

        // Every change is refused, and so is its plan.
        let one = json!({"name": HOST_A, "expected_spec_digest": digest});
        let changes = [
            (
                "create",
                json!({"agents": [{"name": "scout", "profile": "worker"}]}),
                "create",
            ),
            (
                "update",
                json!({"name": HOST_A, "expected_spec_digest": digest,
                       "set": {"display_name": "Other"}}),
                "descriptive",
            ),
            (
                "update",
                json!({"name": HOST_A, "expected_spec_digest": digest,
                       "set": {"profile": "reviewer"}}),
                "profile",
            ),
            (
                "update",
                json!({"name": HOST_A, "expected_spec_digest": digest, "peers_add": [DESK]}),
                "peers",
            ),
            ("archive", one.clone(), "archive"),
            ("unarchive", one.clone(), "archive"),
            ("remove", one.clone(), "remove"),
            ("adopt", one.clone(), "adopt"),
        ];
        let no_policy = |data: &Value, class: &str, asked: &str| {
            assert_eq!(data["kind"], json!("change_denied"), "{asked}: {data:#}");
            assert_eq!(data["change"], json!(class), "{asked}: {data:#}");
            assert_eq!(data["retryable"], json!(false), "{asked}: {data:#}");
            assert!(
                data["detail"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("no identity creation policy")),
                "{asked} says why: {data:#}"
            );
        };
        for (index, (change, body, class)) in changes.iter().enumerate() {
            let mut params = body.clone();
            params["request_id"] = json!(format!("no-policy-{index}"));
            let method = format!("meta/identity/{change}");
            let refused = gateway.refused(&method, params.clone());
            no_policy(&refused, class, &method);
            params["change"] = json!(change);
            let planned = gateway.refused("meta/identity/plan", params);
            no_policy(&planned, class, &format!("the plan of {change}"));
        }
        let withdrawn = gateway.refused(
            "meta/identity/withdraw",
            json!({"request_id": "no-policy-0"}),
        );
        no_policy(&withdrawn, "create", "meta/identity/withdraw");
        let held = gateway.refused("meta/identity/changes_hold", json!({"held": true}));
        no_policy(&held, "create", "meta/identity/changes_hold");
        let settled = gateway.refused(
            "meta/identity/settle_preparation",
            json!({"request_id": "no-policy-settle", "name": HOST_A}),
        );
        no_policy(&settled, "create", "meta/identity/settle_preparation");

        // Nothing was written: no operation, and the agents are as they were.
        let unknown = gateway.ok(
            "meta/identity/operation",
            json!({"request_id": "no-policy-0"}),
        );
        assert_eq!(unknown["outcome"], json!("unknown"), "{unknown:#}");
        assert_eq!(
            gateway.listed(json!({"include_archived": true})),
            agents,
            "the agents are as they were under {policy:?}"
        );
        let missing = gateway.refused("meta/identity/get", json!({"name": "scout"}));
        assert_eq!(missing["kind"], json!("identity_unknown"), "{missing:#}");
        let status = gateway.status(HOST_A);
        assert_eq!(status["identity"], json!(HOST_A), "{status:#}");
    }
}

/// The launch's identity policy reaches the family: the gateway lists the
/// family's fourteen methods, and its reads answer the agents the host
/// configures.
#[test]
fn the_launch_policy_reaches_the_family_and_its_methods_are_advertised() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let capabilities = gateway.ok("meta/capabilities", json!({}));
    let advertised = capabilities["methods"].as_array().expect("methods");
    for method in METHODS {
        assert!(
            advertised.contains(&json!(method)),
            "{method} is advertised"
        );
    }
    let agents = gateway.listed(json!({}));
    let mut names: Vec<&str> = agents
        .iter()
        .filter_map(|agent| agent["name"].as_str())
        .collect();
    names.sort_unstable();
    assert_eq!(names, [DESK, HOST_A, REVIEWER], "{agents:?}");
}

/// A list and a get read a configured agent the way they read every agent:
/// its name, display name, profile, spec digest, readiness, and in full its
/// instructions, context and labels, with no word of where its record
/// lives. No read wakes it: it is dormant before and after every read.
#[test]
fn get_and_list_read_a_configured_agent_and_wake_nothing() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let before = gateway.listed(json!({}));
    let host_a = named(&before, HOST_A).clone();
    assert_eq!(host_a["display_name"], json!("Host A"), "{host_a:#}");
    assert_eq!(host_a["profile"], json!("worker"));
    assert_eq!(host_a["archived"], json!(false));
    assert_eq!(host_a["readiness"], json!("dormant"), "{host_a:#}");
    let digest = host_a["spec_digest"].as_str().expect("a spec digest");
    assert!(digest.starts_with("sha256:"), "{digest}");
    for absent in [
        "provenance",
        "spec_revision",
        "open_operations",
        "origin",
        "custody",
    ] {
        assert!(host_a.get(absent).is_none(), "{absent}: {host_a:#}");
    }

    let record = gateway.get(HOST_A);
    assert_eq!(record["name"], json!(HOST_A), "{record:#}");
    assert_eq!(
        record["spec_digest"],
        json!(digest),
        "one digest: {record:#}"
    );
    assert_eq!(record["instructions"], json!(["Keep the ledger."]));
    assert_eq!(record["labels"], json!({"desk": "east"}));
    assert_eq!(record["peers"], json!([]));
    assert!(record.get("context").is_none(), "{record:#}");
    assert!(record.get("spec").is_none(), "no internal spec: {record:#}");

    // The filters of a list, and the other reads.
    let workers = gateway.listed(json!({"profile": "worker"}));
    assert_eq!(workers.len(), 2, "{workers:?}");
    // A list is in one stable order, and `after` continues it: the agents
    // after a name are exactly the ones the whole list names after it.
    let order = |agents: &[Value]| -> Vec<String> {
        agents
            .iter()
            .filter_map(|agent| agent["name"].as_str().map(str::to_owned))
            .collect()
    };
    let whole = order(&before);
    assert_eq!(whole.len(), 3, "{before:?}");
    assert_eq!(order(&gateway.listed(json!({}))), whole, "a stable order");
    for (index, name) in whole.iter().enumerate() {
        let after = gateway.listed(json!({"after": name}));
        assert_eq!(order(&after), whole[index + 1..], "after {name}");
    }
    let directory = gateway.ok("meta/identity/directory", json!({}));
    let profiles: Vec<&str> = directory["profiles"]
        .as_array()
        .expect("profiles")
        .iter()
        .filter_map(|profile| profile["profile"].as_str())
        .collect();
    assert_eq!(profiles, ["reviewer", "worker"], "{directory:#}");
    let unknown = gateway.ok(
        "meta/identity/operation",
        json!({"request_id": "never-asked"}),
    );
    assert_eq!(unknown["outcome"], json!("unknown"), "{unknown:#}");
    assert!(
        unknown["operation_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("host.") && id.ends_with(".never-asked")),
        "{unknown:#}"
    );

    let after = gateway.listed(json!({}));
    for name in [HOST_A, DESK, REVIEWER] {
        assert_eq!(
            named(&after, name)["readiness"],
            json!("dormant"),
            "no read woke {name}: {after:?}"
        );
    }
    let missing = gateway.refused("meta/identity/get", json!({"name": "nobody"}));
    assert_eq!(missing["kind"], json!("identity_unknown"), "{missing:#}");
    assert_eq!(missing["field"], json!("name"), "{missing:#}");
}

/// An adoption releases a configured agent from configuration and keeps
/// everything it is: its member, its generation, its session and its
/// history. The same request answers the same outcome again; the operation
/// reads back by the caller's request id and by the outcome's operation id;
/// and the agent's record now says how it entered.
#[test]
fn an_adopt_keeps_the_agents_member_session_and_history_and_replays() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.turn(HOST_A, "remember the number 41");
    let before = gateway.status(HOST_A);
    let session = before["session_id"]
        .as_str()
        .expect("a session")
        .to_string();
    let record = gateway.get(HOST_A);
    assert_eq!(
        record["readiness"],
        json!("live"),
        "a turn woke it: {record:#}"
    );
    let digest = record["spec_digest"].clone();

    let request = json!({"request_id": "adopt-1", "name": HOST_A, "expected_spec_digest": digest});
    let adopted = gateway.ok("meta/identity/adopt", request.clone());
    assert_eq!(adopted["outcome"], json!("done"), "{adopted:#}");
    let agent = &adopted["agents"][0];
    assert_eq!(agent["name"], json!(HOST_A), "{adopted:#}");
    assert_eq!(agent["state"], json!("committed"), "{adopted:#}");
    assert_eq!(agent["spec_digest"], digest, "an adoption moves no digest");
    assert_eq!(agent["spec_revision"], json!(1), "{adopted:#}");
    assert_eq!(agent["session_id"], json!(session), "{adopted:#}");
    let operation_id = adopted["operation_id"].as_str().expect("an operation id");
    assert!(operation_id.ends_with(".adopt-1"), "{operation_id}");

    let after = gateway.status(HOST_A);
    for kept in ["session_id", "generation", "agent_runtime_id", "member_id"] {
        assert_eq!(after[kept], before[kept], "the adoption keeps {kept}");
    }
    let record = gateway.get(HOST_A);
    assert_eq!(record["spec_digest"], digest, "{record:#}");
    assert_eq!(record["spec_revision"], json!(1), "{record:#}");
    assert_eq!(record["instructions"], json!(["Keep the ledger."]));
    assert_eq!(
        record["provenance"]["entered"],
        json!("adopted"),
        "{record:#}"
    );
    assert_eq!(record["provenance"]["requester_kind"], json!("host"));
    assert_eq!(record["provenance"]["requester"], json!("rpc"));
    assert_eq!(record["provenance"]["consent"], json!({"form": "allowed"}));
    // The conversation goes on where it was.
    gateway.turn(HOST_A, "which number did I give you?");
    assert_eq!(gateway.status(HOST_A)["session_id"], json!(session));

    // The same request again: the same outcome, and nothing new.
    let again = gateway.ok("meta/identity/adopt", request);
    assert_eq!(again, adopted, "a retry replays");
    for read in [
        json!({"request_id": "adopt-1"}),
        json!({"operation_id": operation_id}),
    ] {
        let outcome = gateway.ok("meta/identity/operation", read.clone());
        assert_eq!(outcome, adopted, "{read}");
    }
    // Another request under the same id is refused, and so is another
    // adoption of the agent: there is nothing left to adopt.
    let reused = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "adopt-1", "name": DESK, "expected_spec_digest": digest}),
    );
    assert_eq!(reused["kind"], json!("operation_reused"), "{reused:#}");
    let nothing = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "adopt-2", "name": HOST_A, "expected_spec_digest": digest}),
    );
    assert_eq!(nothing["kind"], json!("not_adoptable"), "{nothing:#}");
    assert_eq!(nothing["reason"], json!("nothing_to_adopt"), "{nothing:#}");
}

/// One spec digest on every surface: the digest a list and a get name, the
/// digest an outcome names and the digest a `stale_spec` refusal names
/// agree for an agent whose name the member id encoding rewrites, before
/// and after its adoption. The adoption of a dormant agent wakes nothing.
#[test]
fn one_spec_digest_names_an_agent_before_and_after_its_adoption() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let listed = gateway.listed(json!({}));
    let digest = named(&listed, DESK)["spec_digest"].clone();
    assert_eq!(gateway.get(DESK)["spec_digest"], digest);
    let stale = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    let refused = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "desk-stale", "name": DESK, "expected_spec_digest": stale}),
    );
    assert_eq!(refused["kind"], json!("stale_spec"), "{refused:#}");
    assert_eq!(
        refused["field"],
        json!("expected_spec_digest"),
        "{refused:#}"
    );
    assert_eq!(refused["current_digest"], digest, "{refused:#}");
    assert_eq!(refused["retryable"], json!(false), "{refused:#}");

    let adopted = gateway.ok(
        "meta/identity/adopt",
        json!({"request_id": "desk-1", "name": DESK, "expected_spec_digest": digest}),
    );
    assert_eq!(adopted["agents"][0]["name"], json!(DESK), "{adopted:#}");
    assert_eq!(adopted["agents"][0]["spec_digest"], digest, "{adopted:#}");
    let listed = gateway.listed(json!({}));
    let desk = named(&listed, DESK);
    assert_eq!(desk["spec_digest"], digest, "{desk:#}");
    assert_eq!(
        desk["readiness"],
        json!("dormant"),
        "nothing woke: {desk:#}"
    );
    assert_eq!(gateway.get(DESK)["spec_digest"], digest);
}

/// What an adoption is refused for, each as the family's one error with
/// its kind and the request field it concerns: a change the host's rules do
/// not allow (no rule means deny), a name no agent holds, a request with no
/// request id, one with a member the method does not take, and an operation
/// named twice or not at all.
#[test]
fn adopt_and_operation_refusals_carry_the_code_the_kind_and_the_field() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let digest = gateway.get(REVIEWER)["spec_digest"].clone();
    let denied = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "r-1", "name": REVIEWER, "expected_spec_digest": digest}),
    );
    assert_eq!(denied["kind"], json!("change_denied"), "{denied:#}");
    assert_eq!(denied["change"], json!("adopt"), "{denied:#}");
    assert_eq!(denied["retryable"], json!(false), "{denied:#}");
    let record = gateway.get(REVIEWER);
    assert!(
        record.get("provenance").is_none(),
        "nothing was adopted: {record:#}"
    );

    let unknown = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "r-2", "name": "nobody", "expected_spec_digest": digest}),
    );
    assert_eq!(unknown["kind"], json!("identity_unknown"), "{unknown:#}");
    assert_eq!(unknown["field"], json!("name"), "{unknown:#}");

    let unnamed = gateway.refused(
        "meta/identity/adopt",
        json!({"name": HOST_A, "expected_spec_digest": digest}),
    );
    assert_eq!(unnamed["kind"], json!("invalid_request"), "{unnamed:#}");
    assert_eq!(unnamed["field"], json!("request_id"), "{unnamed:#}");

    let malformed = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "r-3", "identity": HOST_A, "expected_spec_digest": digest}),
    );
    assert_eq!(malformed["kind"], json!("invalid_request"), "{malformed:#}");
    assert_eq!(malformed["problem"], json!("malformed"), "{malformed:#}");

    for params in [
        json!({}),
        json!({"request_id": "r-1", "operation_id": "host.0.r-1"}),
    ] {
        let refused = gateway.refused("meta/identity/operation", params.clone());
        assert_eq!(
            refused["kind"],
            json!("invalid_request"),
            "{params}: {refused:#}"
        );
    }
    let not_an_id = gateway.refused("meta/identity/operation", json!({"operation_id": "r-1"}));
    assert_eq!(not_an_id["kind"], json!("invalid_request"), "{not_an_id:#}");
    assert_eq!(not_an_id["field"], json!("operation_id"), "{not_an_id:#}");
}

/// A policy with no rule denies every change: the default outcome is deny.
#[test]
fn a_policy_without_a_rule_denies_every_change() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(json!({"enabled": true})));
    let digest = gateway.get(HOST_A)["spec_digest"].clone();
    let denied = gateway.refused(
        "meta/identity/adopt",
        json!({"request_id": "r-1", "name": HOST_A, "expected_spec_digest": digest}),
    );
    assert_eq!(denied["kind"], json!("change_denied"), "{denied:#}");
    assert_eq!(denied["change"], json!("adopt"), "{denied:#}");
    let unknown = gateway.ok("meta/identity/operation", json!({"request_id": "r-1"}));
    assert_eq!(
        unknown["outcome"],
        json!("unknown"),
        "a refused change wrote nothing"
    );
}

/// A policy that names an outcome this release does not carry out is
/// refused at init: `notify`, for which no notice reaches an approver, and
/// `review`, for which no reviewer decides. The refusal names the rule and
/// what works today.
#[test]
fn a_policy_naming_notify_or_review_is_refused_at_init() {
    for (outcome, named) in [
        (
            json!({"kind": "notify", "approver": {"id": "owner"}}),
            "notify",
        ),
        (
            json!({"kind": "review", "approver": {"id": "owner"}, "reviewer": HOST_A}),
            "review",
        ),
    ] {
        let scratch = tempfile::tempdir().unwrap();
        let mut gateway = Gateway::start(scratch.path());
        let init = gateway.init(
            &scratch.path().join("state"),
            Some(json!({
                "enabled": true,
                "approval": {"rules": [{
                    "change": ["create"],
                    "target": {"profile": ["worker"]},
                    "outcome": outcome,
                }]},
            })),
        );
        assert_eq!(init["error"]["code"], json!(-32602), "{named}: {init:#}");
        let message = init["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("identity_creation.approval.rules[0].outcome.kind")
                && message.contains(named)
                && message.contains("require_approval"),
            "{named}: {message}"
        );
    }
}

/// A policy that names the preparation `constructed` is refused at init:
/// no launch of this release holds or activates a construction. The
/// refusal names the policy path and the mode a host writes instead. The
/// modes `none` and `required` are accepted: the host settles a required
/// preparation with `meta/identity/settle_preparation`.
#[test]
fn a_policy_naming_a_constructed_preparation_is_refused_at_init() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::start(scratch.path());
    let init = gateway.init(
        &scratch.path().join("state"),
        Some(json!({
            "enabled": true,
            "preparation": {"worker": {"mode": "constructed", "construction_deadline_ms": 60_000}},
        })),
    );
    assert_eq!(init["error"]["code"], json!(-32602), "{init:#}");
    let message = init["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("identity_creation.preparation.worker.mode")
            && message.contains("write required"),
        "{message}"
    );
    // The mode `none` is what every profile has without a word, and the
    // mode `required` is served: both are accepted.
    for mode in ["none", "required"] {
        let scratch = tempfile::tempdir().unwrap();
        let mut gateway = Gateway::start(scratch.path());
        let init = gateway.init(
            &scratch.path().join("state"),
            Some(json!({
                "enabled": true,
                "preparation": {"worker": {"mode": mode}},
            })),
        );
        assert!(init["error"].is_null(), "{mode}: {init:#}");
    }
}

/// A change whose rule says `require_approval` is held: it answers
/// `pending_decision` with its decision, nothing is created, the operation
/// reads back as held, the same request asked again answers the same
/// decision, and another request under its id is `operation_reused`. Its
/// requester withdraws it: the decision ends, and nothing was written.
#[test]
fn a_change_that_needs_approval_is_held_until_it_is_decided_or_withdrawn() {
    let scratch = tempfile::tempdir().unwrap();
    let policy = json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "require_approval", "approver": {"id": "owner"}},
        }]},
    });
    let mut gateway = Gateway::launched(scratch.path(), Some(policy));
    let request = json!({
        "request_id": "held-1",
        "agents": [{"name": "scout", "profile": "worker"}],
    });
    let held = gateway.ok("meta/identity/create", request.clone());
    assert_eq!(held["outcome"], json!("pending_decision"), "{held:#}");
    let decision = held["decision_id"]
        .as_str()
        .expect("a decision id")
        .to_owned();
    assert!(held["deadline_ms"].as_u64().is_some(), "{held:#}");
    assert!(
        held.get("agents").is_none(),
        "nothing was created: {held:#}"
    );
    let missing = gateway.refused("meta/identity/get", json!({"name": "scout"}));
    assert_eq!(missing["kind"], json!("identity_unknown"), "{missing:#}");

    let read = gateway.ok("meta/identity/operation", json!({"request_id": "held-1"}));
    assert_eq!(read["outcome"], json!("pending_decision"), "{read:#}");
    assert_eq!(read["decision_id"], json!(decision), "{read:#}");
    let again = gateway.ok("meta/identity/create", request);
    assert_eq!(
        again["decision_id"],
        json!(decision),
        "one decision: {again:#}"
    );
    let reused = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "held-1", "agents": [{"name": "other", "profile": "worker"}]}),
    );
    assert_eq!(reused["kind"], json!("operation_reused"), "{reused:#}");

    let withdrawn = gateway.ok("meta/identity/withdraw", json!({"request_id": "held-1"}));
    assert_eq!(withdrawn["decision_id"], json!(decision), "{withdrawn:#}");
    assert_eq!(
        withdrawn["operation_id"], held["operation_id"],
        "{withdrawn:#}"
    );
    let closed = gateway.refused("meta/identity/withdraw", json!({"request_id": "held-1"}));
    assert_eq!(closed["kind"], json!("decision_closed"), "{closed:#}");
    let nothing = gateway.refused("meta/identity/withdraw", json!({"request_id": "never"}));
    assert_eq!(nothing["kind"], json!("decision_not_found"), "{nothing:#}");
    let missing = gateway.refused("meta/identity/get", json!({"name": "scout"}));
    assert_eq!(missing["kind"], json!("identity_unknown"), "{missing:#}");
}

// ---------------------------------------------------------------------------
// Create, update, archive, unarchive, remove
// ---------------------------------------------------------------------------

/// A policy for the rows about per-class judgement: the stdio host may
/// create agents of the profile `worker` and change what describes them,
/// and nothing says anything of their peers, so a peers change is denied.
fn descriptive_only_policy() -> Value {
    json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
        "peers": {"default": "allow"},
    })
}

impl Gateway {
    /// Create `agents` as the request `request_id`, which must commit.
    fn create(&mut self, request_id: &str, agents: Value) -> Value {
        let created = self.ok(
            "meta/identity/create",
            json!({"request_id": request_id, "agents": agents}),
        );
        assert_eq!(created["outcome"], json!("done"), "{created:#}");
        created
    }

    /// The spec digest `name` reads now.
    fn digest(&mut self, name: &str) -> Value {
        self.get(name)["spec_digest"].clone()
    }
}

/// The stock process must install this capability only on its embedded
/// Console, and only with both arguments. Exercise the real HTTP listener
/// with the same token for both launches. No custom host or model is used.
#[test]
fn instruction_archive_is_only_on_the_opted_in_stock_console() {
    const SECRET: &str = "instruction-archive-test-key-for-local-fixture";
    const PERSON: &str = "author@example.com";
    const SAVE: &str = "meta/identity/instruction_original/save";
    let token = jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "iss": "http://127.0.0.1/meta-gateway", "aud": "persistent-gateway",
            "sub": "fixture-author", "email": PERSON, "exp": chrono::Utc::now().timestamp() + 300,
        }),
        &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()),
    )
    .unwrap();
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap();
    for enabled in [false, true] {
        let scratch = tempfile::tempdir().unwrap();
        let private = scratch.path().join("private");
        let access = scratch.path().join("access.toml");
        std::fs::write(
            &access,
            format!("enabled = true\nadmins = [\"{PERSON}\"]\n"),
        )
        .unwrap();
        let mut gateway = Gateway::start_with_archive(
            scratch.path(),
            Some("sk-regression-test"),
            enabled.then_some(private.as_path()),
        );
        let mut policy = worker_policy();
        policy["approval"]["rules"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "change": ["descriptive", "capability"], "requester": {"kind": "human"},
                "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"},
            }));
        let state = scratch.path().join("workspace/state");
        let init = gateway.init_with(
            &state,
            MOB_CONFIG,
            json!({
                "demo_llm": true, "identity_creation": policy, "access_config_path": access,
                "auth_config": {
                    "provider":"jwt", "shared_secret": SECRET, "accounts":"personal",
                    "email_allowlist": [PERSON]
                }
            }),
        );
        assert!(init["error"].is_null(), "{init}");
        let base = init["result"]["http_base_url"]
            .as_str()
            .unwrap()
            .trim_end_matches('/');
        assert!(base.starts_with("http://127.0.0.1:"));
        let call = |method: &str, params: &Value| -> Value {
            client
                .post(format!("{base}/console/rpc"))
                .bearer_auth(&token)
                .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
                .send()
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .unwrap()
        };
        gateway.create("create", json!([{"name": KEEPER, "profile":"worker"}]));
        gateway.turn(KEEPER, "First turn");
        let digest = gateway.digest(KEEPER);
        let edit = json!({
            "name":KEEPER, "expected_spec_digest":digest, "words":"Keep the draft private.",
            "request_id":"save", "include_forks":true,
        });
        let stdio = gateway.rpc(SAVE, edit.clone());
        assert!(stdio["error"].is_object(), "{stdio}");
        assert_eq!(gateway.digest(KEEPER), digest);
        let saved = call(SAVE, &edit);
        if !enabled {
            assert_eq!(
                saved["error"]["data"]["kind"], "instruction_original_unavailable",
                "{saved}"
            );
            assert_eq!(gateway.digest(KEEPER), digest);
            assert!(!private.exists());
            continue;
        }
        assert_eq!(saved["result"]["change"]["outcome"], "done", "{saved}");
        assert_eq!(saved["result"]["original"]["retained"], true, "{saved}");
        let id = saved["result"]["original"]["message_id"].as_str().unwrap();
        gateway.turn(KEEPER, "Apply the instruction");
        let read = call(
            "meta/identity/instruction_original/read",
            &json!({
                "name":KEEPER, "message_id":id
            }),
        );
        assert_eq!(read["result"]["words"], edit["words"], "{read}");
        assert_eq!(read["result"]["source"]["message_id"], id);
    }
}

fn outcome_agent<'a>(outcome: &'a Value, name: &str) -> &'a Value {
    outcome["agents"]
        .as_array()
        .and_then(|agents| agents.iter().find(|agent| agent["name"] == json!(name)))
        .unwrap_or_else(|| panic!("the outcome names {name}: {outcome:#}"))
}

/// A create commits its agents together, seats each dormant and wakes
/// nothing: every one reads `seated` and `dormant`, with the spec the
/// request gave it and who asked for it. The agents are there after a
/// restart whose roster never lists them. The same request answers the same
/// outcome again, and another request under its id is `operation_reused`.
#[test]
fn a_create_seats_dormant_agents_wakes_nothing_and_survives_a_restart() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let agents = json!([
        {"name": "scout", "profile": "worker", "display_name": "Scout",
         "instructions": ["Watch the queue."], "labels": {"shift": "night"},
         "context": {"queue": "inbound"}, "peers": ["ledger", HOST_A]},
        {"name": "ledger", "profile": "worker"},
    ]);
    let created = gateway.create("create-1", agents.clone());
    assert_eq!(
        created["agents"].as_array().map(Vec::len),
        Some(2),
        "{created:#}"
    );
    for name in ["scout", "ledger"] {
        let agent = outcome_agent(&created, name);
        assert_eq!(agent["state"], json!("committed"), "{created:#}");
        assert_eq!(agent["seat"], json!("seated"), "{created:#}");
        assert_eq!(agent["spec_revision"], json!(1), "{created:#}");
        assert!(agent["session_id"].is_string(), "{created:#}");
    }

    let listed = gateway.listed(json!({}));
    for name in ["scout", "ledger", HOST_A] {
        assert_eq!(
            named(&listed, name)["readiness"],
            json!("dormant"),
            "the create woke nothing: {listed:?}"
        );
    }
    let scout = gateway.get("scout");
    assert_eq!(
        scout["spec_digest"],
        outcome_agent(&created, "scout")["spec_digest"]
    );
    assert_eq!(scout["display_name"], json!("Scout"), "{scout:#}");
    assert_eq!(scout["instructions"], json!(["Watch the queue."]));
    assert_eq!(scout["labels"], json!({"shift": "night"}));
    assert_eq!(scout["context"], json!({"queue": "inbound"}));
    assert_eq!(scout["peers"], json!([HOST_A, "ledger"]), "{scout:#}");
    assert_eq!(
        scout["provenance"]["entered"],
        json!("created"),
        "{scout:#}"
    );
    assert_eq!(scout["provenance"]["requester_kind"], json!("host"));
    assert_eq!(scout["provenance"]["requester"], json!("rpc"));
    assert_eq!(scout["provenance"]["consent"], json!({"form": "allowed"}));
    for absent in ["origin", "custody", "created_by"] {
        assert!(scout.get(absent).is_none(), "{absent}: {scout:#}");
    }

    // The same request again, and another request under its id.
    let again = gateway.ok(
        "meta/identity/create",
        json!({"request_id": "create-1", "agents": agents}),
    );
    assert_eq!(again, created, "a retry replays");
    let reused = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "create-1",
               "agents": [{"name": "scout", "profile": "worker", "display_name": "Other"},
                          {"name": "ledger", "profile": "worker"}]}),
    );
    assert_eq!(reused["kind"], json!("operation_reused"), "{reused:#}");

    // A restart on the same state: the roster lists neither agent.
    drop(gateway);
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let listed = gateway.listed(json!({}));
    let after = named(&listed, "scout");
    assert_eq!(after["spec_digest"], scout["spec_digest"], "{after:#}");
    assert_eq!(after["readiness"], json!("dormant"), "{after:#}");
    assert_eq!(gateway.get("scout")["peers"], json!([HOST_A, "ledger"]));
    // It takes its first delivery like any agent.
    gateway.turn("scout", "anything in the queue?");
    assert_eq!(gateway.get("scout")["readiness"], json!("live"));
}

/// What a create is refused for, each with its kind and the field of the
/// request it concerns, and nothing of a refused create exists.
#[test]
fn create_refusals_carry_the_kind_and_the_field_and_write_nothing() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let refusals = [
        (
            json!([{"name": "a", "profile": "worker"}, {"name": "b", "profile": "nobody"}]),
            "profile_unknown",
            Some("agents[1].profile"),
        ),
        (
            json!([{"name": "a", "profile": "reviewer"}]),
            "change_denied",
            None,
        ),
        (
            json!([{"name": "mk--x", "profile": "worker"}]),
            "invalid_name",
            Some("agents[0].name"),
        ),
        (
            json!([{"name": "a", "profile": "worker", "peers": ["nobody"]}]),
            "peer_unknown",
            Some("agents[0].peers[0]"),
        ),
        (
            json!([{"name": "a", "profile": "worker", "peers": ["a"]}]),
            "peer_not_allowed",
            Some("agents[0].peers[0]"),
        ),
        (
            json!([{"name": "a", "profile": "worker"}, {"name": "a", "profile": "worker"}]),
            "name_taken",
            Some("agents[1].name"),
        ),
        (json!([]), "invalid_request", Some("agents")),
        (
            json!([{"name": "a", "profile": "worker", "labels": {"role": "x"}}]),
            "reserved_key",
            Some("agents[0].labels"),
        ),
    ];
    for (index, (agents, kind, field)) in refusals.into_iter().enumerate() {
        let refused = gateway.refused(
            "meta/identity/create",
            json!({"request_id": format!("refused-{index}"), "agents": agents}),
        );
        assert_eq!(refused["kind"], json!(kind), "{agents}: {refused:#}");
        match field {
            Some(field) => assert_eq!(refused["field"], json!(field), "{agents}: {refused:#}"),
            None => assert!(refused.get("field").is_none(), "{agents}: {refused:#}"),
        }
    }
    // A name a configured agent holds is taken, and so is a member an
    // unknown member of the request: the method takes no such member.
    let taken = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "taken", "agents": [{"name": HOST_A, "profile": "worker"}]}),
    );
    assert_eq!(taken["kind"], json!("name_taken"), "{taken:#}");
    assert_eq!(taken["by"], json!("identity"), "{taken:#}");
    assert_eq!(taken["field"], json!("agents[0].name"), "{taken:#}");
    let second = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "taken-2",
               "agents": [{"name": "fresh", "profile": "worker"},
                          {"name": HOST_A, "profile": "worker"}]}),
    );
    assert_eq!(second["kind"], json!("name_taken"), "{second:#}");
    assert_eq!(second["field"], json!("agents[1].name"), "{second:#}");
    let nothing = gateway.refused("meta/identity/get", json!({"name": "fresh"}));
    assert_eq!(
        nothing["kind"],
        json!("identity_unknown"),
        "all or nothing: {nothing:#}"
    );
    let unknown_member = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "member",
               "agents": [{"name": "a", "profile": "worker", "tools": ["shell"]}]}),
    );
    assert_eq!(
        unknown_member["kind"],
        json!("invalid_request"),
        "{unknown_member:#}"
    );
    assert_eq!(
        names(&mut gateway),
        [DESK, HOST_A, REVIEWER],
        "no refused create wrote an agent"
    );
}

/// An agent without a display name has no `display_name` member on any
/// read: a list, a get and the directory leave the member out, for an agent
/// created at run time and for one its host configures, and write it for an
/// agent that has one.
#[test]
fn an_agent_without_a_display_name_has_no_display_name_member() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let created = gateway.create(
        "create-1",
        json!([{"name": "plain", "profile": "worker"},
               {"name": "named", "profile": "worker", "display_name": "Named One"}]),
    );
    assert!(
        outcome_agent(&created, "plain")
            .get("display_name")
            .is_none(),
        "{created:#}"
    );
    let listed = gateway.listed(json!({}));
    let directory = gateway.ok("meta/identity/directory", json!({}));
    let peers = directory["peers"].as_array().expect("peers").clone();
    // Created without one, and configured without one.
    for name in ["plain", REVIEWER] {
        assert!(
            named(&listed, name).get("display_name").is_none(),
            "list, {name}: {listed:?}"
        );
        let record = gateway.get(name);
        assert!(
            record.get("display_name").is_none(),
            "get, {name}: {record:#}"
        );
        assert!(
            named(&peers, name).get("display_name").is_none(),
            "directory, {name}: {directory:#}"
        );
    }
    // Created with one, and configured with one.
    for (name, display_name) in [("named", "Named One"), (HOST_A, "Host A")] {
        assert_eq!(
            named(&listed, name)["display_name"],
            json!(display_name),
            "list, {name}"
        );
        assert_eq!(
            gateway.get(name)["display_name"],
            json!(display_name),
            "get, {name}"
        );
        assert_eq!(
            named(&peers, name)["display_name"],
            json!(display_name),
            "directory, {name}"
        );
    }
}

/// An update replaces what it names and keeps the rest: one descriptive
/// label set and another removed keeps every other label; new instructions
/// and a new display name are in the record at once; the digest moves and
/// the revision counts. A stale digest is `stale_spec` with the current
/// one, and the committed update's retry replays.
#[test]
fn an_update_changes_what_it_names_and_keeps_the_rest() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "scout", "profile": "worker", "instructions": ["Watch the queue."],
                "labels": {"shift": "night", "desk": "east", "floor": "2"}},
               {"name": "ledger", "profile": "worker"}]),
    );
    let first = gateway.digest("scout");
    let request = json!({
        "request_id": "update-1", "name": "scout", "expected_spec_digest": first,
        "set": {"display_name": "Scout", "instructions": ["Watch the queue.", "Report hourly."],
                "labels": {"shift": "day"}, "labels_remove": ["floor"]},
        "peers_add": ["ledger"],
    });
    let updated = gateway.ok("meta/identity/update", request.clone());
    assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
    let agent = outcome_agent(&updated, "scout");
    assert_eq!(agent["state"], json!("committed"), "{updated:#}");
    assert_eq!(agent["spec_revision"], json!(2), "{updated:#}");
    assert_ne!(agent["spec_digest"], first, "the spec moved: {updated:#}");

    let scout = gateway.get("scout");
    assert_eq!(scout["spec_digest"], agent["spec_digest"], "{scout:#}");
    assert_eq!(scout["display_name"], json!("Scout"));
    assert_eq!(
        scout["instructions"],
        json!(["Watch the queue.", "Report hourly."])
    );
    assert_eq!(
        scout["labels"],
        json!({"shift": "day", "desk": "east"}),
        "{scout:#}"
    );
    assert_eq!(scout["peers"], json!(["ledger"]), "{scout:#}");
    assert_eq!(
        scout["readiness"],
        json!("dormant"),
        "an update wakes nothing: {scout:#}"
    );

    // The retry of the committed update replays; it is never stale.
    let again = gateway.ok("meta/identity/update", request);
    assert_eq!(
        outcome_agent(&again, "scout")["spec_digest"],
        agent["spec_digest"]
    );
    assert_eq!(outcome_agent(&again, "scout")["spec_revision"], json!(2));
    assert_eq!(
        gateway.get("scout")["spec_revision"],
        json!(2),
        "nothing was written twice"
    );

    let stale = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-2", "name": "scout", "expected_spec_digest": first,
               "set": {"display_name": "Other"}}),
    );
    assert_eq!(stale["kind"], json!("stale_spec"), "{stale:#}");
    assert_eq!(stale["field"], json!("expected_spec_digest"), "{stale:#}");
    assert_eq!(stale["current_digest"], agent["spec_digest"], "{stale:#}");
    let empty = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-3", "name": "scout",
               "expected_spec_digest": agent["spec_digest"]}),
    );
    assert_eq!(empty["kind"], json!("invalid_request"), "{empty:#}");
    assert_eq!(empty["problem"], json!("empty"), "{empty:#}");
    let both = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-4", "name": "scout",
               "expected_spec_digest": agent["spec_digest"],
               "set": {"labels": {"desk": "west"}, "labels_remove": ["desk"]}}),
    );
    assert_eq!(both["kind"], json!("invalid_request"), "{both:#}");
    assert_eq!(both["field"], json!("set.labels_remove"), "{both:#}");
    let profile = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-5", "name": "scout",
               "expected_spec_digest": agent["spec_digest"], "set": {"profile": "nobody"}}),
    );
    assert_eq!(profile["kind"], json!("profile_unknown"), "{profile:#}");
    assert_eq!(profile["field"], json!("set.profile"), "{profile:#}");
}

/// Through the methods, as the wire answers: a create that gives the label
/// Meerkat keeps for its approval branches is refused `reserved_key` naming
/// the key at `agents[0].labels`, a create whose name takes their prefix is
/// refused `invalid_name` at `agents[0].name`, and an update that adds the
/// label is refused `reserved_key` at `set.labels`. Nothing is created, and
/// the agent's record is unchanged.
#[test]
fn the_methods_refuse_the_approval_branch_label_and_name_typed() {
    let label = meerkat_core::approval::decision::APPROVAL_BRANCH_LABEL;
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let labelled = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "create-labelled",
               "agents": [{"name": "scout", "profile": "worker",
                           "labels": {(label): "decision:made-up"}}]}),
    );
    assert_eq!(labelled["kind"], json!("reserved_key"), "{labelled:#}");
    assert_eq!(labelled["key"], json!(label), "{labelled:#}");
    assert_eq!(labelled["field"], json!("agents[0].labels"), "{labelled:#}");
    let named = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "create-named",
               "agents": [{"name": "approval-branch-made-up", "profile": "worker"}]}),
    );
    assert_eq!(named["kind"], json!("invalid_name"), "{named:#}");
    assert_eq!(named["field"], json!("agents[0].name"), "{named:#}");

    // Neither create left an agent: the name is free.
    gateway.create("create-1", json!([{"name": "scout", "profile": "worker"}]));
    let digest = gateway.digest("scout");
    let added = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-labelled", "name": "scout",
               "expected_spec_digest": digest,
               "set": {"labels": {(label): "decision:made-up"}}}),
    );
    assert_eq!(added["kind"], json!("reserved_key"), "{added:#}");
    assert_eq!(added["key"], json!(label), "{added:#}");
    assert_eq!(added["field"], json!("set.labels"), "{added:#}");
    let scout = gateway.get("scout");
    assert_eq!(scout["spec_revision"], json!(1), "{scout:#}");
    assert_eq!(scout["spec_digest"], digest, "{scout:#}");
}

/// An update of descriptive labels writes only what it names: one label
/// set and another removed keep the agent's authority label (a label the
/// policy declares an authority field) and every descriptive label the
/// update does not name. The authority label is no descriptive change: an
/// update that names it under the descriptive rule alone is not admitted.
#[test]
fn an_update_of_descriptive_labels_keeps_every_authority_label_and_every_other_label() {
    let scratch = tempfile::tempdir().unwrap();
    let policy = json!({
        "enabled": true,
        "reserved_keys": {"labels": ["team"]},
        "authority_fields": {"team": {"values": ["core", "field"]}},
        "approval": {"rules": [{
            "change": ["adopt", "descriptive"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    });
    let mut gateway = Gateway::launched(scratch.path(), Some(policy));
    let configured = gateway.digest(DESK);
    let adopted = gateway.ok(
        "meta/identity/adopt",
        json!({"request_id": "adopt-desk", "name": DESK, "expected_spec_digest": configured}),
    );
    assert_eq!(adopted["outcome"], json!("done"), "{adopted:#}");
    let before = gateway.get(DESK);
    assert_eq!(
        before["labels"],
        json!({"team": "core", "shift": "day", "floor": "2", "zone": "b"}),
        "the adoption keeps the labels: {before:#}"
    );

    let updated = gateway.ok(
        "meta/identity/update",
        json!({"request_id": "labels-1", "name": DESK,
               "expected_spec_digest": before["spec_digest"],
               "set": {"labels": {"shift": "night"}, "labels_remove": ["floor"]}}),
    );
    assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
    let after = gateway.get(DESK);
    assert_eq!(
        after["labels"],
        json!({"team": "core", "shift": "night", "zone": "b"}),
        "the authority label and the unnamed label stay: {after:#}"
    );

    // The authority label is not a descriptive label: the descriptive rule
    // alone admits no change of it, and it stays.
    let authority = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "labels-2", "name": DESK,
               "expected_spec_digest": after["spec_digest"],
               "set": {"labels": {"team": "field"}}}),
    );
    assert_eq!(authority["kind"], json!("change_denied"), "{authority:#}");
    assert_eq!(authority["change"], json!("authority"), "{authority:#}");
    assert_eq!(
        gateway.get(DESK)["labels"],
        json!({"team": "core", "shift": "night", "zone": "b"}),
        "a refused update writes nothing"
    );
}

/// An update removes a peer and keeps the rest: the peer it names is no
/// longer listed, and the other stays.
#[test]
fn an_update_removes_a_peer_and_keeps_the_rest() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "scout", "profile": "worker", "peers": ["ledger", "courier"]},
               {"name": "ledger", "profile": "worker"},
               {"name": "courier", "profile": "worker"}]),
    );
    let mut before: Vec<Value> = gateway.get("scout")["peers"]
        .as_array()
        .expect("peers")
        .clone();
    before.sort_by_key(|peer| peer.as_str().map(str::to_owned));
    assert_eq!(before, [json!("courier"), json!("ledger")]);
    let digest = gateway.digest("scout");
    let unwired = gateway.ok(
        "meta/identity/update",
        json!({"request_id": "update-peers", "name": "scout",
               "expected_spec_digest": digest, "peers_remove": ["ledger"]}),
    );
    assert_eq!(unwired["outcome"], json!("done"), "{unwired:#}");
    assert_eq!(gateway.get("scout")["peers"], json!(["courier"]));
    assert_eq!(gateway.get("ledger")["readiness"], json!("dormant"));
}

/// An update that touches several change classes is judged per class and
/// the strictest outcome applies to the whole request: new instructions
/// (allowed) together with a new peer (no rule: denied) are denied as one,
/// and nothing of the update is applied. The instructions alone commit.
#[test]
fn an_update_is_judged_per_change_class_and_the_strictest_outcome_applies() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(descriptive_only_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "scout", "profile": "worker"}, {"name": "ledger", "profile": "worker"}]),
    );
    let digest = gateway.digest("scout");
    let denied = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "update-1", "name": "scout", "expected_spec_digest": digest,
               "set": {"instructions": ["Report hourly."]}, "peers_add": ["ledger"]}),
    );
    assert_eq!(denied["kind"], json!("change_denied"), "{denied:#}");
    assert_eq!(denied["change"], json!("peers"), "{denied:#}");
    let scout = gateway.get("scout");
    assert_eq!(
        scout["spec_digest"], digest,
        "nothing was applied: {scout:#}"
    );
    assert_eq!(scout["instructions"], json!([]), "{scout:#}");
    assert_eq!(scout["peers"], json!([]), "{scout:#}");

    let updated = gateway.ok(
        "meta/identity/update",
        json!({"request_id": "update-2", "name": "scout", "expected_spec_digest": digest,
               "set": {"instructions": ["Report hourly."]}}),
    );
    assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
    assert_eq!(
        gateway.get("scout")["instructions"],
        json!(["Report hourly."])
    );
    // The other classes no rule names are denied the same way.
    let digest = gateway.digest("scout");
    for (request_id, method, change) in [
        ("archive-1", "meta/identity/archive", "archive"),
        ("remove-1", "meta/identity/remove", "remove"),
    ] {
        let denied = gateway.refused(
            method,
            json!({"request_id": request_id, "name": "scout", "expected_spec_digest": digest}),
        );
        assert_eq!(
            denied["kind"],
            json!("change_denied"),
            "{method}: {denied:#}"
        );
        assert_eq!(denied["change"], json!(change), "{method}: {denied:#}");
    }
}

/// An archive stops an agent and keeps it: it is listed only with archived
/// agents, a message to it is refused `identity_archived`, and its
/// unarchive brings it back on the session it was archived on. A removal
/// is for good: the agent is gone and its name is never available again.
#[test]
fn an_archive_keeps_an_agent_an_unarchive_restores_it_and_a_removal_retires_its_name() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create("create-1", json!([{"name": "scout", "profile": "worker"}]));
    gateway.turn("scout", "remember the number 41");
    let session = gateway.status("scout")["session_id"].clone();
    let digest = gateway.digest("scout");
    let named_scout = |request_id: &str| json!({"request_id": request_id, "name": "scout", "expected_spec_digest": digest});

    let not_archived = gateway.refused("meta/identity/unarchive", named_scout("unarchive-0"));
    assert_eq!(
        not_archived["kind"],
        json!("not_archived"),
        "{not_archived:#}"
    );
    assert_eq!(not_archived["field"], json!("name"), "{not_archived:#}");

    let archived = gateway.ok("meta/identity/archive", named_scout("archive-1"));
    let state = outcome_agent(&archived, "scout")["state"].clone();
    assert!(
        state == json!("archived") || state == json!("archiving"),
        "{archived:#}"
    );
    let scout = gateway.get("scout");
    assert_eq!(scout["archived"], json!(true), "{scout:#}");
    assert_eq!(scout["spec_digest"], digest, "an archive moves no digest");
    assert!(
        gateway
            .listed(json!({}))
            .iter()
            .all(|agent| agent["name"] != json!("scout")),
        "a list leaves archived agents out"
    );
    let with_archived = gateway.listed(json!({"include_archived": true}));
    assert_eq!(named(&with_archived, "scout")["archived"], json!(true));
    let refused_send = gateway.rpc(
        "meta/send",
        json!({"identity": "scout", "content": "are you there?"}),
    );
    assert_eq!(
        refused_send["error"]["data"]["kind"],
        json!("identity_archived"),
        "a message to an archived agent is refused: {refused_send:#}"
    );
    // A retry follows the schedules again. There are none on either pass.
    assert_eq!(
        archived["agents"][0]["schedules"],
        json!({"effect": "paused", "count": 0, "schedules": []}),
        "{archived:#}"
    );
    assert_eq!(
        gateway.ok("meta/identity/archive", named_scout("archive-1")),
        archived,
        "a retry reports the current schedule result"
    );

    let restored = gateway.ok("meta/identity/unarchive", named_scout("unarchive-1"));
    assert_eq!(
        outcome_agent(&restored, "scout")["state"],
        json!("restored"),
        "{restored:#}"
    );
    assert_eq!(gateway.get("scout")["archived"], json!(false));
    assert_eq!(
        gateway.status("scout")["session_id"],
        session,
        "it is back on the session it was archived on"
    );
    gateway.turn("scout", "which number did I give you?");

    let removed = gateway.ok("meta/identity/remove", named_scout("remove-1"));
    let state = outcome_agent(&removed, "scout")["state"].clone();
    assert!(
        state == json!("removed") || state == json!("retiring"),
        "{removed:#}"
    );
    let gone = gateway.refused("meta/identity/get", json!({"name": "scout"}));
    assert_eq!(gone["kind"], json!("identity_unknown"), "{gone:#}");
    let retaken = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "create-2", "agents": [{"name": "scout", "profile": "worker"}]}),
    );
    assert_eq!(retaken["kind"], json!("name_taken"), "{retaken:#}");
    assert_eq!(retaken["by"], json!("removed"), "{retaken:#}");
    assert_eq!(
        retaken["field"],
        json!("agents[0].name"),
        "a removed agent's reserved name names its agent of the request: {retaken:#}"
    );
    let again = gateway.ok("meta/identity/remove", named_scout("remove-1"));
    assert_eq!(
        outcome_agent(&again, "scout")["name"],
        json!("scout"),
        "a retry of the removal replays: {again:#}"
    );
}

/// An agent the host's configuration declares takes no run-time change but
/// its adoption: an update, an archive and a removal answer
/// `owner_read_only` at `name`, under a rule that allows each, and the
/// agent and its name are untouched. After its adoption the same changes
/// are admitted.
#[test]
fn a_configured_agent_takes_no_run_time_change_but_its_adoption() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let digest = gateway.digest(HOST_A);
    let named_host = |request_id: &str| json!({"request_id": request_id, "name": HOST_A, "expected_spec_digest": digest});
    let mut update = named_host("update-1");
    update["set"] = json!({"display_name": "Other"});
    for (method, params) in [
        ("meta/identity/update", update),
        ("meta/identity/archive", named_host("archive-1")),
        ("meta/identity/remove", named_host("remove-1")),
    ] {
        let refused = gateway.refused(method, params);
        assert_eq!(
            refused["kind"],
            json!("owner_read_only"),
            "{method}: {refused:#}"
        );
        assert_eq!(refused["field"], json!("name"), "{method}: {refused:#}");
        assert!(
            refused["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("adopt")),
            "the refusal names the two ways: {refused:#}"
        );
    }
    let record = gateway.get(HOST_A);
    assert_eq!(record["spec_digest"], digest, "{record:#}");
    assert_eq!(record["display_name"], json!("Host A"), "{record:#}");

    gateway.ok("meta/identity/adopt", named_host("adopt-1"));
    let mut update = named_host("update-2");
    update["set"] = json!({"display_name": "Other"});
    let updated = gateway.ok("meta/identity/update", update);
    assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
    assert_eq!(gateway.get(HOST_A)["display_name"], json!("Other"));
}

/// The host holds the mob's changes of agents and releases them: while
/// they are held every change is refused the retryable `changes_held` and
/// nothing is written. A withdrawal of an operation no decision is held for
/// is `decision_not_found`.
#[test]
fn a_changes_hold_refuses_every_change_until_it_is_released() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let held = gateway.ok(
        "meta/identity/changes_hold",
        json!({"held": true, "reason": "a deploy window"}),
    );
    assert_eq!(held, json!({"held": true}));
    let request = json!({"request_id": "create-1",
                         "agents": [{"name": "scout", "profile": "worker"}]});
    let refused = gateway.refused("meta/identity/create", request.clone());
    assert_eq!(refused["kind"], json!("changes_held"), "{refused:#}");
    assert_eq!(refused["retryable"], json!(true), "{refused:#}");
    let unknown = gateway.ok("meta/identity/operation", json!({"request_id": "create-1"}));
    assert_eq!(
        unknown["outcome"],
        json!("unknown"),
        "nothing was written: {unknown:#}"
    );

    let released = gateway.ok("meta/identity/changes_hold", json!({"held": false}));
    assert_eq!(released, json!({"held": false}));
    let created = gateway.ok("meta/identity/create", request);
    assert_eq!(
        created["outcome"],
        json!("done"),
        "the same request commits: {created:#}"
    );

    let nothing_held = gateway.refused("meta/identity/withdraw", json!({"request_id": "create-1"}));
    assert_eq!(
        nothing_held["kind"],
        json!("decision_not_found"),
        "{nothing_held:#}"
    );
}

/// A name is taken whoever holds it, and the refusal names the agent of
/// the request that asked for it: a live agent's name and an archived
/// agent's name alike.
#[test]
fn a_taken_name_names_its_agent_of_the_request_whoever_holds_it() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "scout", "profile": "worker"}, {"name": "ledger", "profile": "worker"}]),
    );
    let ledger = gateway.digest("ledger");
    let archived = gateway.ok(
        "meta/identity/archive",
        json!({"request_id": "archive-1", "name": "ledger", "expected_spec_digest": ledger}),
    );
    assert_eq!(archived["outcome"], json!("done"), "{archived:#}");
    for (request_id, holder) in [("taken-live", "scout"), ("taken-archived", "ledger")] {
        let taken = gateway.refused(
            "meta/identity/create",
            json!({"request_id": request_id,
                   "agents": [{"name": "fresh", "profile": "worker"},
                              {"name": holder, "profile": "worker"}]}),
        );
        assert_eq!(taken["kind"], json!("name_taken"), "{holder}: {taken:#}");
        assert_eq!(
            taken["field"],
            json!("agents[1].name"),
            "{holder}: {taken:#}"
        );
    }
    let nothing = gateway.refused("meta/identity/get", json!({"name": "fresh"}));
    assert_eq!(nothing["kind"], json!("identity_unknown"), "{nothing:#}");
}

/// A change of an agent whose profile is bound to a realm profile is held
/// like any other: the holder reads the realm profile from the realm's own
/// store, so the rendering a person decides on shows what the profile
/// declares. Without that read the change could not be shown, and would be
/// refused.
#[test]
fn a_change_on_a_profile_bound_to_a_realm_profile_is_held() {
    let scratch = tempfile::tempdir().unwrap();
    let state = scratch.path().join("state");
    let mob_config =
        format!("{MOB_CONFIG}\n[profiles.shared]\nrealm_profile = \"shared-worker\"\n");
    // A first launch makes the mob's storage, where the realm's profiles
    // are kept. It builds no agent of the profile, so the realm profile the
    // definition names need not exist yet.
    {
        let mut first = Gateway::start(scratch.path());
        let init = first.init_mob(&state, &mob_config, None);
        assert!(init["error"].is_null(), "{init:#}");
    }
    let shared = meerkat_mob::MobDefinition::from_toml(
        "[mob]\nid = \"realm-profile\"\n\n[profiles.shared]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\n\n[profiles.shared.tools]\ncomms = true\n",
    )
    .expect("the realm profile's definition")
    .profiles["shared"]
        .as_inline()
        .cloned()
        .expect("an inline profile");
    let realm_profiles =
        meerkat_mob::store::SqliteRealmProfileStore::open(&state.join("event_log.sqlite3"))
            .expect("the mob storage's realm profiles");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(meerkat_mob::RealmProfileStore::create(
            &realm_profiles,
            "shared-worker",
            &shared,
        ))
        .expect("store the realm profile");
    drop(realm_profiles);

    let policy = json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["shared"]},
            "outcome": {"kind": "require_approval", "approver": {"id": "owner"}},
        }]},
    });
    let mut gateway = Gateway::start(scratch.path());
    let init = gateway.init_mob(&state, &mob_config, Some(policy));
    assert!(init["error"].is_null(), "{init:#}");
    let held = gateway.ok(
        "meta/identity/create",
        json!({"request_id": "held-shared",
               "agents": [{"name": "courier", "profile": "shared"}]}),
    );
    assert_eq!(held["outcome"], json!("pending_decision"), "{held:#}");
    let plan = gateway.ok(
        "meta/identity/plan",
        json!({"change": "create", "request_id": "plan-shared",
               "agents": [{"name": "runner", "profile": "shared"}]}),
    );
    let rendering = plan["rendering"].as_str().expect("a rendering");
    assert!(
        rendering.contains("shared-worker"),
        "the rendering shows the realm profile: {rendering}"
    );
}

/// A plan answers what the host's rules would give a change and the whole
/// rendering a decider would be shown, and writes nothing: the planned
/// agent does not exist afterwards. A change the rules deny is refused as
/// the change itself would be.
#[test]
fn a_plan_answers_the_outcome_and_the_rendering_and_writes_nothing() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    let plan = gateway.ok(
        "meta/identity/plan",
        json!({"change": "create", "request_id": "plan-1",
               "agents": [{"name": "scout", "profile": "worker",
                           "instructions": ["Watch the queue."]}]}),
    );
    assert_eq!(plan["outcome"], json!("allow"), "{plan:#}");
    assert_eq!(plan["change"], json!("create"), "{plan:#}");
    assert!(plan.get("approver_id").is_none(), "{plan:#}");
    let rendering = plan["rendering"].as_str().expect("a rendering");
    assert!(
        rendering.contains("scout") && rendering.contains("Watch the queue."),
        "{rendering}"
    );
    for digest in ["request_digest", "subject_digest"] {
        assert!(
            plan[digest]
                .as_str()
                .is_some_and(|value| value.starts_with("sha256:")),
            "{digest}: {plan:#}"
        );
    }
    let missing = gateway.refused("meta/identity/get", json!({"name": "scout"}));
    assert_eq!(
        missing["kind"],
        json!("identity_unknown"),
        "a plan wrote nothing"
    );
    let unknown = gateway.ok("meta/identity/operation", json!({"request_id": "plan-1"}));
    assert_eq!(unknown["outcome"], json!("unknown"), "{unknown:#}");

    let denied = gateway.refused(
        "meta/identity/plan",
        json!({"change": "create", "request_id": "plan-2",
               "agents": [{"name": "judge", "profile": "reviewer"}]}),
    );
    assert_eq!(denied["kind"], json!("change_denied"), "{denied:#}");
    let unnamed = gateway.refused(
        "meta/identity/plan",
        json!({"request_id": "plan-3", "agents": [{"name": "scout", "profile": "worker"}]}),
    );
    assert_eq!(unnamed["kind"], json!("invalid_request"), "{unnamed:#}");
    assert_eq!(unnamed["field"], json!("change"), "{unnamed:#}");
}

/// Permission to create an agent does not let the caller choose a model
/// merely because the gateway knows it. The plan and the write must name
/// the same refused field and neither may reserve the identity or request.
#[test]
fn new_agent_model_not_permitted_by_the_host_is_refused_before_any_write() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(worker_policy()));
    let create = json!({
        "request_id": "unpermitted-model",
        "agents": [{"name": "scout", "profile": "worker", "model": "gpt-5.4-mini"}],
    });
    let mut plan = create.clone();
    plan["change"] = json!("create");
    let preview = gateway.refused("meta/identity/plan", plan);
    let refused = gateway.refused("meta/identity/create", create);
    for refusal in [&preview, &refused] {
        assert_eq!(refusal["kind"], "change_denied", "{refusal:#}");
        assert_eq!(refusal["field"], "agents[0].model", "{refusal:#}");
    }
    assert_eq!(
        gateway.refused("meta/identity/get", json!({"name": "scout"}))["kind"],
        "identity_unknown"
    );
    assert_eq!(
        gateway.ok(
            "meta/identity/operation",
            json!({"request_id": "unpermitted-model"})
        )["outcome"],
        "unknown"
    );
}

#[test]
fn new_agent_model_policy_is_opt_in_and_part_of_the_host_revision() {
    let mut config = worker_policy();
    let inherited = IdentityCreationPolicy::parse(&config).unwrap().unwrap();
    assert!(inherited.model_choices("worker").is_empty());
    let typed: meerkat_meta::identity_creation::IdentityCreationConfig =
        serde_json::from_value(config.clone()).unwrap();
    let mut old = json!({"format": "meerkat.identity.policy.v1", "policy": typed});
    old.sort_all_objects();
    assert_eq!(
        inherited.revision(),
        &Sha256Digest::of(&serde_json::to_vec(&old).unwrap())
    );
    config["model_choices"] = json!({});
    assert_eq!(
        IdentityCreationPolicy::parse(&config).unwrap().unwrap(),
        inherited
    );
    config["model_choices"] = json!({"worker": ["gpt-5.4-mini"]});
    let selected = IdentityCreationPolicy::parse(&config).unwrap().unwrap();
    assert_ne!(selected.revision(), inherited.revision());
    assert_eq!(selected.model_choices("worker")[0].as_str(), "gpt-5.4-mini");
    assert!(selected.model_choices("reviewer").is_empty());
    assert_eq!(
        selected
            .check_mob_profiles(&Default::default())
            .unwrap_err()
            .path,
        "model_choices.worker"
    );
    for invalid in [
        json!(null),
        json!([]),
        json!({"worker": [null]}),
        json!({"worker": [""]}),
        json!({"worker": [" padded"]}),
        json!({"worker": ["gpt-5.4-mini", "gpt-5.4-mini"]}),
    ] {
        config["model_choices"] = invalid;
        assert!(
            IdentityCreationPolicy::parse(&config)
                .unwrap_err()
                .path
                .starts_with("model_choices")
        );
    }
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(worker_policy()));
    gateway.create("plain", json!([{"name": "scout", "profile": "worker"}]));
    let record = gateway.get("scout");
    assert_eq!(record["model"], "gpt-5.5");
    assert!(record.get("model_override").is_none());
    assert!(record.get("tool_overrides").is_none());
}

#[test]
fn existing_agent_model_changes_and_resets_on_the_same_session_without_a_profile_move() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["model_choices"] =
        json!({"worker": ["gpt-5.4-mini", "gpt-5.4", "gemini-3.8-flash", "unknown"]});
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy.clone()));
    gateway.create("create", json!([
        {"name": "scout", "profile": "worker", "instructions": ["Keep this."], "labels": {"team":"ops"}, "peers": ["ledger"]},
        {"name": "ledger", "profile": "worker"}
    ]));
    let configured = gateway.get(HOST_A);
    assert!(configured.get("model_choices").is_none());
    assert!(configured.get("build_release_owed").is_none());
    let before = gateway.get("scout");
    assert_eq!(before["build_release_owed"], false);
    assert_eq!(before["model_choices"], json!(["gpt-5.4-mini", "gpt-5.4"]));
    assert_eq!(before["profile_model"], "gpt-5.5");
    gateway.turn("scout", "remember the number 42");
    let routing = |gateway: &mut Gateway| {
        gateway.ok("meta/identity/routing_status", json!({"identity":"scout"}))
    };
    let initial = routing(&mut gateway);
    assert_eq!(initial["effective_model"], "gpt-5.5", "{initial:#}");
    assert!(initial["session_id"].is_string());
    let update = json!({
        "request_id":"pin", "name":"scout",
        "expected_spec_digest":before["spec_digest"], "set":{"model":"gpt-5.4-mini"}
    });
    let mut plan = update.clone();
    plan["change"] = json!("update");
    let preview = gateway.ok("meta/identity/plan", plan.clone());
    assert_eq!(preview["change"], "capability");
    assert_eq!(preview["outcome"], "allow");
    assert!(
        preview["rendering"]
            .as_str()
            .unwrap()
            .contains("gpt-5.4-mini")
    );
    plan["set"]["model"] = json!("gpt-5.4");
    let other = gateway.ok("meta/identity/plan", plan.clone());
    for digest in ["request_digest", "subject_digest"] {
        assert_ne!(preview[digest], other[digest]);
    }
    assert_eq!(gateway.digest("scout"), before["spec_digest"]);
    let outcome = gateway.ok("meta/identity/update", update.clone());
    assert_eq!(outcome["outcome"], "done", "{outcome:#}");
    assert_eq!(gateway.ok("meta/identity/update", update.clone()), outcome);
    let mut different = update;
    different["set"]["model"] = json!("gpt-5.4");
    assert_eq!(
        gateway.refused("meta/identity/update", different)["kind"],
        "operation_reused"
    );
    let after = gateway.get("scout");
    assert_ne!(after["spec_digest"], before["spec_digest"]);
    assert_eq!(after["model"], "gpt-5.4-mini");
    assert_eq!(after["model_override"], "gpt-5.4-mini");
    for field in [
        "profile",
        "profile_model",
        "instructions",
        "labels",
        "peers",
    ] {
        assert_eq!(after[field], before[field], "{field}");
    }
    assert_eq!(gateway.get("ledger")["model"], "gpt-5.5");
    assert_eq!(gateway.get("ledger")["readiness"], "dormant");
    plan["request_id"] = json!("stale");
    assert_eq!(
        gateway.refused("meta/identity/plan", plan.clone())["kind"],
        "stale_spec"
    );
    plan.as_object_mut().unwrap().remove("change");
    assert_eq!(
        gateway.refused("meta/identity/update", plan)["kind"],
        "stale_spec"
    );
    gateway.turn("scout", "continue here");
    let pinned = routing(&mut gateway);
    assert_eq!(pinned["session_id"], initial["session_id"]);
    assert_eq!(pinned["effective_model"], "gpt-5.4-mini", "{pinned:#}");
    drop(gateway);
    // Removing the host offer never prevents the return to inheritance.
    policy.as_object_mut().unwrap().remove("model_choices");
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy));
    let restarted = gateway.get("scout");
    assert_eq!(restarted["model_choices"], json!([]));
    assert_eq!(restarted["model_override"], "gpt-5.4-mini");
    let mut clear = json!({
        "request_id":"clear", "change":"update", "name":"scout",
        "expected_spec_digest":after["spec_digest"], "set":{"clear_model":true}
    });
    let preview = gateway.ok("meta/identity/plan", clear.clone());
    assert!(
        preview["rendering"]
            .as_str()
            .unwrap()
            .contains("profile default")
    );
    clear.as_object_mut().unwrap().remove("change");
    assert_eq!(gateway.ok("meta/identity/update", clear)["outcome"], "done");
    let reset = gateway.get("scout");
    assert!(reset.get("model_override").is_none());
    assert_eq!(reset["model"], "gpt-5.5");
    assert_eq!(reset["readiness"], restarted["readiness"]);
    gateway.turn("scout", "continue on the profile model");
    let resumed = routing(&mut gateway);
    assert_eq!(resumed["session_id"], initial["session_id"]);
    assert_eq!(resumed["effective_model"], "gpt-5.5", "{resumed:#}");
}

#[test]
fn existing_agent_model_requires_an_allowed_capability_and_an_explicit_valid_choice() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["model_choices"] = json!({"worker": ["gpt-5.4-mini", "gemini-3.8-flash"]});
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy.clone()));
    gateway.create("create", json!([{"name":"scout","profile":"worker"}]));
    let digest = gateway.digest("scout");
    let refused = |gateway: &mut Gateway, set: Value, kind: &str| {
        let update = json!({"request_id":"rejected", "name":"scout", "expected_spec_digest":digest, "set":set});
        let mut plan = update.clone();
        plan["change"] = json!("update");
        for refusal in [
            gateway.refused("meta/identity/plan", plan),
            gateway.refused("meta/identity/update", update),
        ] {
            assert_eq!(refusal["kind"], kind, "{refusal:#}");
        }
    };
    for set in [
        json!({"model":null, "display_name":"Do not write"}),
        json!({"model":" padded"}),
        json!({"model":false}),
        json!({"model":""}),
        json!({"model":"gpt-5.4-mini", "clear_model":true}),
        json!({"model":"gpt-5.4-mini", "profile":"reviewer"}),
        json!({"clear_model":true, "profile":"reviewer"}),
        json!({"clear_model":true}),
    ] {
        refused(&mut gateway, set, "invalid_request");
    }
    for model in ["gpt-5.4", "gemini-3.8-flash"] {
        refused(&mut gateway, json!({"model":model}), "change_denied");
    }
    assert_eq!(gateway.digest("scout"), digest);
    assert_eq!(gateway.get("scout")["readiness"], "dormant");
    drop(gateway);
    policy["approval"]["rules"][0]["change"] = json!(["create", "descriptive", "profile"]);
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy));
    assert!(gateway.get("scout").get("model_choices").is_none());
    refused(
        &mut gateway,
        json!({"model":"gpt-5.4-mini", "display_name":"Do not write"}),
        "change_denied",
    );
    assert_eq!(gateway.digest("scout"), digest);
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_agent_model_is_bound_to_approval_and_rechecked_after_restart() {
    for withdrawn in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let mob_id = fresh_mob_id();
        let (runtime, _asked, _fail) = launch_with(temp.path(), &mob_id, false, true).await;
        let mut config = worker_policy();
        config["model_choices"] = json!({"worker":["gpt-5.4-mini"]});
        config["approval"]["rules"][0]["change"] = json!(["create"]);
        config["approval"]["rules"].as_array_mut().unwrap().push(json!({
            "change":["capability"],"requester":{"kind":"host","surface":"rpc"},
            "target":{"profile":["worker"]},"outcome":{"kind":"require_approval","approver":{"id":APPROVERS}}
        }));
        let attach = |runtime: &UnifiedRuntime, config: &Value| {
            assert!(runtime.attach_identity_policy(
                Arc::new(IdentityCreationPolicy::parse(config).unwrap().unwrap()),
                IdentityFamilyOptions::new()
            ));
        };
        attach(&runtime, &config);
        let host = ChangeRequester::host("rpc");
        let created = family_change(
            &runtime,
            &host,
            "create",
            create_of(json!([{"name":"scout", "profile":"worker"}])),
        )
        .await;
        assert_eq!(created.token(), "done", "{created:?}");
        let family = runtime.identity_family().unwrap();
        let mob = runtime.mob_handle();
        let before = family
            .get_with_model(&mob, &host, GetAgent::new("scout"))
            .await
            .unwrap();
        let operation = OperationId::for_request(&host.recorded(), "change-model").unwrap();
        let update = IdentityChangeSpec::Update(
            serde_json::from_value(json!({
                "name": "scout",
                "expected_spec_digest": before.record.agent.spec_digest,
                "set": {"model": "gpt-5.4-mini"},
            }))
            .unwrap(),
        );
        let call = IdentityChangeCall::new(operation, update);
        let IdentityReadAnswer::Plan(preview) = family
            .read(&mob, &host, IdentityRead::Plan(Box::new(call.clone())))
            .await
            .unwrap()
        else {
            panic!("missing plan")
        };
        let decision = decision_of(&family.change(&mob, &host, call).await);
        let row = runtime
            .durable_decisions()
            .owner()
            .get(&meerkat_core::approval::decision::DecisionId::new(decision.as_str()).unwrap())
            .unwrap();
        assert_eq!(
            row.descriptor.subject_digest.as_str(),
            preview.subject_digest.as_str()
        );
        assert_eq!(
            row.descriptor.request_digest.as_str(),
            preview.request_digest.as_str()
        );
        let current = family
            .get_with_model(&mob, &host, GetAgent::new("scout"))
            .await
            .unwrap();
        assert_eq!(
            before.record.agent.spec_digest,
            current.record.agent.spec_digest
        );
        drop(family);
        drop(mob);
        let runtime = if withdrawn {
            ended_for_a_reopen(runtime, temp.path()).await;
            let (runtime, _asked, _fail) = launch_with(temp.path(), &mob_id, false, true).await;
            config.as_object_mut().unwrap().remove("model_choices");
            attach(&runtime, &config);
            runtime
        } else {
            runtime
        };
        approve(&runtime, &decision).await;
        let outcome = tokio::time::timeout(TURN_BOUND, async {
            loop {
                if let OperationState::Outcome(outcome) =
                    operation_state(&runtime, &host, "change-model").await
                    && outcome.token() != "pending_decision"
                {
                    break outcome;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the approved update settles");
        let read = runtime
            .identity_family()
            .unwrap()
            .get_with_model(&runtime.mob_handle(), &host, GetAgent::new("scout"))
            .await
            .unwrap();
        if withdrawn {
            assert_eq!(
                refusal_of(&outcome),
                ("change_denied".into(), Some("set.model".into()))
            );
            assert_eq!(
                read.record.agent.spec_digest,
                before.record.agent.spec_digest
            );
        } else {
            assert_eq!(outcome.token(), "done", "{outcome:?}");
            assert_eq!(read.selection.unwrap().model.unwrap(), "gpt-5.4-mini");
        }
        let _ = runtime.shutdown().await;
    }
}

#[test]
fn new_agent_model_survives_a_turn_and_tool_edits_but_does_not_follow_a_profile_move() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["approval"]["rules"][0]["target"]["profile"] = json!(["worker", "reviewer"]);
    tools_ruled_as_the_first_rule(&mut policy);
    policy["model_choices"] = json!({"worker": ["gpt-5.4-mini"]});
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy.clone()));
    gateway.create(
        "create-model",
        json!([{"name": "scout", "profile": "worker", "model": "gpt-5.4-mini"}]),
    );
    gateway.turn("scout", "first turn");
    let edit = |gateway: &mut Gateway, id: &str, set: Value| {
        let digest = gateway.digest("scout");
        let updated = gateway.ok(
            "meta/identity/update",
            json!({
                "request_id": id, "name": "scout", "expected_spec_digest": digest, "set": set,
            }),
        );
        assert_eq!(updated["outcome"], "done", "{updated:#}");
        gateway.get("scout")
    };
    let named = edit(&mut gateway, "rename", json!({"display_name": "New name"}));
    assert_eq!(named["model_override"], "gpt-5.4-mini");
    let tools = edit(
        &mut gateway,
        "add",
        json!({"tool_overrides": {"tools": ["datetime"]}}),
    );
    assert_eq!(tools["model_override"], "gpt-5.4-mini");
    assert_eq!(tools["tool_overrides"], json!({"tools": ["datetime"]}));
    let cleared = edit(&mut gateway, "clear", json!({"tool_overrides": {}}));
    assert!(cleared.get("tool_overrides").is_none());
    assert_eq!(cleared["model_override"], "gpt-5.4-mini");
    drop(gateway);
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy));
    gateway.turn("scout", "after restart");
    assert_eq!(gateway.get("scout")["model_override"], "gpt-5.4-mini");
    let moved = edit(&mut gateway, "move", json!({"profile": "reviewer"}));
    assert_eq!(moved["profile"], "reviewer");
    assert_eq!(moved["model"], "gpt-5.5");
    assert!(moved.get("model_override").is_none());

    // Before the first wake, a return would resume the explicitly selected
    // model with no role transition to consume the reset. Both surfaces
    // refuse it, and the same operation can still run once the move builds.
    let back = json!({"request_id": "back", "name": "scout",
        "expected_spec_digest": moved["spec_digest"], "set": {"profile":"worker"}});
    let mut plan = back.clone();
    plan["change"] = json!("update");
    for refusal in [
        gateway.refused("meta/identity/plan", plan),
        gateway.refused("meta/identity/update", back.clone()),
    ] {
        assert_eq!(refusal["kind"], "unsupported", "{refusal:#}");
    }
    assert_eq!(gateway.digest("scout"), moved["spec_digest"]);
    gateway.turn("scout", "first turn on reviewer");
    assert_eq!(gateway.ok("meta/identity/update", back)["outcome"], "done");
    gateway.turn("scout", "back on worker");
    let returned = gateway.get("scout");
    assert_eq!(returned["profile"], "worker");
    assert!(returned.get("model_override").is_none());
}

/// Two agents of one profile, in reverse name order: the choice belongs to
/// the agent, not to the profile, its sibling or a position after sorting.
#[test]
fn new_agent_model_is_part_of_the_plan_and_only_its_own_durable_record() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["model_choices"] = json!({"worker": ["gpt-5.4-mini"]});
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy.clone()));
    let directory = gateway.ok("meta/identity/directory", json!({}));
    let profiles = directory["profiles"].as_array().unwrap();
    let worker = profiles.iter().find(|p| p["profile"] == "worker").unwrap();
    assert_eq!(worker["model"], "gpt-5.5");
    assert_eq!(worker["model_choices"], json!(["gpt-5.4-mini"]));
    let mut agents = json!([
        {"name": "scout", "profile": "worker", "model": "gpt-5.4-mini"},
        {"name": "ledger", "profile": "worker"},
    ]);
    let plan = gateway.ok(
        "meta/identity/plan",
        json!({"change": "create", "request_id": "model-pair", "agents": agents}),
    );
    assert_eq!(plan["outcome"], "allow");
    assert!(plan["rendering"].as_str().unwrap().contains("gpt-5.4-mini"));
    let saved = gateway.create("model-pair", agents.clone());
    assert_eq!(gateway.create("model-pair", agents.clone()), saved);
    let reversed = json!([agents[1], agents[0]]);
    assert_eq!(gateway.create("model-pair", reversed), saved);
    agents[0].as_object_mut().unwrap().remove("model");
    let inherited = gateway.ok(
        "meta/identity/plan",
        json!({"change": "create", "request_id": "model-pair", "agents": agents}),
    );
    for digest in ["request_digest", "subject_digest"] {
        assert_ne!(inherited[digest], plan[digest]);
    }
    let reused = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "model-pair", "agents": agents}),
    );
    assert_eq!(reused["kind"], "operation_reused");
    let check = |gateway: &mut Gateway| {
        let scout = gateway.get("scout");
        assert_eq!(scout["profile"], "worker");
        assert_eq!(scout["model"], "gpt-5.4-mini");
        assert_eq!(scout["model_override"], "gpt-5.4-mini");
        assert_eq!(
            scout["spec_digest"],
            outcome_agent(&saved, "scout")["spec_digest"]
        );
        assert_eq!(scout["labels"], json!({}));
        let ledger = gateway.get("ledger");
        assert_eq!(ledger["profile"], "worker");
        assert_eq!(ledger["model"], "gpt-5.5");
        assert!(ledger.get("model_override").is_none());
    };
    check(&mut gateway);
    drop(gateway);
    let mut reopened = Gateway::launched_keyless(scratch.path(), Some(policy));
    check(&mut reopened);
}

#[test]
fn new_agent_model_never_turns_invalid_or_unrelated_input_into_inheritance() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["model_choices"] = json!({"worker": ["gpt-5.4-mini"]});
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy));
    for model in [
        json!(null),
        json!(""),
        json!("  "),
        json!("gpt-5.4-mini "),
        json!("gpt\n5"),
        json!(false),
        json!({}),
    ] {
        let create = json!({
            "request_id": "bad-choice",
            "agents": [{"name": "ledger", "profile": "worker"}, {"name": "scout", "profile": "worker", "model": model}],
        });
        let mut plan = create.clone();
        plan["change"] = json!("create");
        for refusal in [
            gateway.refused("meta/identity/plan", plan),
            gateway.refused("meta/identity/create", create),
        ] {
            assert_eq!(refusal["kind"], "invalid_request", "{refusal:#}");
            assert_eq!(refusal["field"], "agents[1].model", "{refusal:#}");
        }
    }
    let refusal = gateway.refused("meta/identity/create", json!({
        "request_id": "bad-field",
        "agents": [{"name": "scout", "profile": "worker", "model": "gpt-5.4-mini", "provider": "openai"}],
    }));
    assert_eq!(refusal["kind"], "invalid_request", "{refusal:#}");
    for name in ["ledger", "scout"] {
        assert_eq!(
            gateway.refused("meta/identity/get", json!({"name": name}))["kind"],
            "identity_unknown"
        );
    }
}

#[test]
fn new_agent_model_choices_narrow_but_never_grant_a_profile_or_a_route() {
    let scratch = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["model_choices"] = json!({
        "worker": ["gpt-5.4-mini", "gemini-3.8-flash", "no-such-route"],
        "reviewer": ["gpt-5.4-mini"],
    });
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(policy));
    let page = gateway.ok("meta/identity/directory", json!({}));
    let profiles = page["profiles"].as_array().unwrap();
    let worker = profiles
        .iter()
        .find(|row| row["profile"] == "worker")
        .unwrap();
    assert_eq!(worker["model_choices"], json!(["gpt-5.4-mini"]));
    let reviewer = profiles
        .iter()
        .find(|row| row["profile"] == "reviewer")
        .unwrap();
    assert_eq!(reviewer["model_choices"], json!([]));
    for (profile, model) in [
        ("worker", "gemini-3.8-flash"),
        ("worker", "no-such-route"),
        ("worker", "gpt-5.4"),
        ("reviewer", "gpt-5.4-mini"),
    ] {
        let create = json!({
            "request_id": "no-route",
            "agents": [{"name": "ledger", "profile": "worker"}, {"name": "scout", "profile": profile, "model": model}],
        });
        let mut plan = create.clone();
        plan["change"] = json!("create");
        for refusal in [
            gateway.refused("meta/identity/plan", plan),
            gateway.refused("meta/identity/create", create),
        ] {
            assert_eq!(refusal["kind"], "change_denied", "{refusal:#}");
            if profile == "worker" {
                assert_eq!(refusal["field"], "agents[1].model", "{refusal:#}");
            }
        }
    }
    for name in ["ledger", "scout"] {
        assert_eq!(
            gateway.refused("meta/identity/get", json!({"name": name}))["kind"],
            "identity_unknown"
        );
    }
}

/// A downstream consumer may freely replace the public tool value without
/// using a setter. The model belongs to the identity, never to that value.
#[test]
fn new_agent_model_does_not_travel_with_public_tool_assignment() {
    use meerkat_mob::CreatedIdentitySpec;

    fn retains_auto_traits<T: Send + Sync + std::panic::UnwindSafe + std::panic::RefUnwindSafe>() {}
    retains_auto_traits::<CreatedIdentitySpec>();
    let inherited = CreatedIdentitySpec::new("alpha", "worker");
    let mut alpha = inherited.clone().with_model_override("gpt-5.4-mini");
    let mut beta = CreatedIdentitySpec::new("beta", "worker");
    let selected = alpha.clone();
    assert_ne!(alpha, inherited);
    assert_ne!(
        alpha.spec_digest().unwrap(),
        inherited.spec_digest().unwrap()
    );
    assert!(alpha.tool_overrides.is_inherit() && beta.tool_overrides.is_inherit());
    let same_tools = alpha.tool_overrides == beta.tool_overrides;
    beta.tool_overrides = alpha.tool_overrides.clone();
    alpha.tool_overrides = Default::default();
    assert_eq!(
        (same_tools, alpha.model_override(), beta.model_override()),
        (true, Some("gpt-5.4-mini"), None),
    );
    assert_eq!(alpha, selected);
    assert_eq!(
        alpha.spec_digest().unwrap(),
        selected.spec_digest().unwrap()
    );
    let CreatedIdentitySpec {
        profile,
        tool_overrides,
        ..
    } = beta;
    assert_eq!(profile.as_str(), "worker");
    assert!(tool_overrides.is_inherit());
}

/// A failed normalization must not match by just the set of names and
/// the number of submitted choices. A duplicated alpha cannot stand in
/// for beta's different choice, even when each alpha agrees with the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_agent_model_duplicate_pending_retry_never_matches_the_held_batch() {
    use meerkat_meta::identity_creation::CreateWithModels;
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail) = launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let mut config = worker_policy();
    config["model_choices"] = json!({"worker": ["gpt-5.4-mini", "gpt-5.4"]});
    config["approval"]["rules"][0]["outcome"] =
        json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    let policy = IdentityCreationPolicy::parse(&config).unwrap().unwrap();
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().unwrap();
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("rpc");
    let operation = OperationId::for_request(&host.recorded(), "held-models").unwrap();
    let call = |agents: Value| {
        let request = CreateWithModels::parse(json!({"agents": agents})).unwrap();
        IdentityChangeCall::create_with_models(operation.clone(), request)
    };
    let alpha = json!({"name": "alpha", "profile": "worker", "model": "gpt-5.4-mini"});
    let beta = json!({"name": "beta", "profile": "worker", "model": "gpt-5.4"});
    let held = family.change(&mob, &host, call(json!([alpha, beta]))).await;
    let decision = decision_of(&held);
    let retry = call(json!([alpha, alpha, {"name": "beta", "profile": "worker"}]));
    let answer = family.change(&mob, &host, retry).await;
    let IdentityOutcome::Refused(refusal) = answer else {
        panic!("a different selection was mistaken for the pending request: {answer:?}")
    };
    assert_eq!(refusal.kind_token(), "operation_reused");
    let replay = family.change(&mob, &host, call(json!([beta, alpha]))).await;
    assert_eq!(decision_of(&replay), decision);
    approve(&runtime, &decision).await;
    assert_eq!(
        model_choice_outcome(&runtime, &operation).await.token(),
        "done"
    );
    for (name, model) in [("alpha", "gpt-5.4-mini"), ("beta", "gpt-5.4")] {
        let read = family
            .get_with_model(&mob, &host, GetAgent::new(name))
            .await
            .unwrap();
        assert_eq!(
            read.selection.unwrap().model_override.unwrap().as_str(),
            model
        );
    }
    let _ = runtime.shutdown().await;
}

fn held_model_policy() -> Arc<IdentityCreationPolicy> {
    let mut config = worker_policy();
    config["model_choices"] = json!({"worker": ["gpt-5.4-mini"]});
    config["approval"]["rules"][0]["outcome"] =
        json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    Arc::new(IdentityCreationPolicy::parse(&config).unwrap().unwrap())
}

async fn hold_model_choice(runtime: &UnifiedRuntime, operation: &OperationId) -> String {
    use meerkat_core::approval::decision::DecisionId;
    use meerkat_meta::identity_creation::CreateWithModels;
    assert!(runtime.attach_identity_policy(held_model_policy(), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().unwrap();
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("rpc");
    let request = CreateWithModels::parse(json!({"agents": [
        {"name": "scout", "profile": "worker", "model": "gpt-5.4-mini"},
        {"name": "ledger", "profile": "worker"},
    ]}))
    .unwrap();
    let call = IdentityChangeCall::create_with_models(operation.clone(), request);
    let preview = family
        .read(&mob, &host, IdentityRead::Plan(Box::new(call.clone())))
        .await
        .unwrap();
    let IdentityReadAnswer::Plan(preview) = preview else {
        panic!("not a create preview")
    };
    assert!(preview.rendering.contains("gpt-5.4-mini"));
    let held = family.change(&mob, &host, call.clone()).await;
    let decision_id = decision_of(&held);
    assert_eq!(
        decision_of(&family.change(&mob, &host, call).await),
        decision_id
    );
    let row = runtime
        .durable_decisions()
        .owner()
        .get(&DecisionId::new(decision_id.as_str()).unwrap())
        .unwrap();
    assert_eq!(
        row.descriptor.subject_digest.as_str(),
        preview.subject_digest.as_str()
    );
    // The two 0.9.23 consequence tags. An older executor must reject the
    // saved body rather than drop the model and commit an unreviewed create.
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum PriorEffect {
        PeerNeedsApproval,
        AuthorityField,
    }
    let held_body = meerkat_meta::identity_creation::HeldIdentityChange::of(&row).unwrap();
    let selected = held_body
        .request
        .consequences
        .iter()
        .find(|item| {
            matches!(
                item.effect,
                meerkat_meta::identity_creation::ConsequenceEffect::ModelSelection { .. }
            )
        })
        .expect("the decision saves the selected model");
    let effect = serde_json::to_value(&selected.effect).unwrap();
    assert_eq!(effect["kind"], "model_selection");
    assert!(serde_json::from_value::<PriorEffect>(effect).is_err());
    let other = IdentityChangeCall::new(
        operation.clone(),
        create_of(json!([
            {"name": "scout", "profile": "worker"}, {"name": "ledger", "profile": "worker"},
        ])),
    );
    let outcome = family.change(&mob, &host, other).await;
    assert!(
        outcome.to_json().to_string().contains("operation_reused"),
        "{outcome:?}"
    );
    assert!(
        family
            .get_with_model(&mob, &host, GetAgent::new("scout"))
            .await
            .is_err()
    );
    decision_id
}

async fn model_choice_outcome(
    runtime: &UnifiedRuntime,
    operation: &OperationId,
) -> IdentityOutcome {
    let family = runtime.identity_family().unwrap();
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("rpc");
    let deadline = std::time::Instant::now() + TURN_BOUND;
    loop {
        if let IdentityReadAnswer::Operation(OperationState::Outcome(outcome)) = family
            .read(&mob, &host, IdentityRead::Operation(operation.clone()))
            .await
            .unwrap()
            && outcome.token() != "pending_decision"
            // Approval can commit the receipt just before the actor publishes
            // its entries. Wait for every created agent to be visible before
            // reading their model choices. A refusal has no entries to await.
            && !matches!(&outcome, IdentityOutcome::Done { agents, .. }
                if agents.iter().any(|agent| agent.seat.is_none()))
        {
            return outcome;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the decision never settled or its created agents never became visible"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn new_agent_model_approved_choice_reaches_just_the_selected_member() {
    use meerkat_meta::identity_creation::core_member_name;
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail) = launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let host = ChangeRequester::host("rpc");
    let operation = OperationId::for_request(&host.recorded(), "approve-model").unwrap();
    let decision = hold_model_choice(&runtime, &operation).await;
    approve(&runtime, &decision).await;
    let outcome = model_choice_outcome(&runtime, &operation).await;
    assert_eq!(outcome.token(), "done", "{outcome:?}");
    let mob = runtime.mob_handle();
    let family = runtime.identity_family().unwrap();
    for (agent, expected) in [("scout", "gpt-5.4-mini"), ("ledger", "gpt-5.5")] {
        let read = family
            .get_with_model(&mob, &host, GetAgent::new(agent))
            .await
            .unwrap();
        let selection = read.selection.unwrap();
        assert_eq!(selection.model.as_deref(), Some(expected));
        assert_eq!(selection.model_override.is_some(), agent == "scout");
        let member = core_member_name(agent).unwrap();
        let profile = mob.effective_member_profile(&member).await.unwrap();
        assert_eq!(profile.model, expected, "{agent}");
    }
    assert_eq!(
        mob.definition()
            .resolve_inline_profile(&ProfileName::from("worker"))
            .unwrap()
            .model,
        "gpt-5.5"
    );
    let _ = runtime.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn new_agent_model_withdrawn_while_held_refuses_the_whole_approved_batch() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("rpc");
    let operation = OperationId::for_request(&host.recorded(), "withdraw-model").unwrap();
    let (runtime, _asked, _fail) = launch_with(temp.path(), &mob_id, false, true).await;
    let decision = hold_model_choice(&runtime, &operation).await;
    ended_for_a_reopen(runtime, temp.path()).await;
    let (runtime, _asked, _fail) = launch_with(temp.path(), &mob_id, false, true).await;
    let current = IdentityCreationPolicy::parse(&worker_policy())
        .unwrap()
        .unwrap();
    assert!(runtime.attach_identity_policy(Arc::new(current), IdentityFamilyOptions::new()));
    approve(&runtime, &decision).await;
    let outcome = model_choice_outcome(&runtime, &operation).await;
    assert_eq!(outcome.token(), "refused", "{outcome:?}");
    let IdentityOutcome::Refused(refusal) = outcome else {
        panic!("the decision was not refused")
    };
    assert_eq!(refusal.kind_token(), "change_denied");
    assert_eq!(refusal.field.as_deref(), Some("agents[0].model"));
    let family = runtime.identity_family().unwrap();
    for name in ["scout", "ledger"] {
        assert!(
            family
                .get_with_model(&runtime.mob_handle(), &host, GetAgent::new(name))
                .await
                .is_err()
        );
    }
    let _ = runtime.shutdown().await;
}

/// The plan of every change shows, through the launch's own family, the
/// tool configuration a decision of it would hold: the agents' tools and
/// the declared configuration of each profile they run on. It guards the
/// rendering of a create, an update, an archive, an unarchive, a removal
/// and an adoption alike, so none of them can lose the block unseen.
#[test]
fn the_plan_of_every_change_shows_the_tool_configuration_a_decision_would_hold() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "scout", "profile": "worker"}, {"name": "ledger", "profile": "worker"}]),
    );
    let ledger = gateway.digest("ledger");
    let archived = gateway.ok(
        "meta/identity/archive",
        json!({"request_id": "archive-1", "name": "ledger", "expected_spec_digest": ledger}),
    );
    assert_eq!(archived["outcome"], json!("done"), "{archived:#}");
    let scout = gateway.digest("scout");
    let ledger = gateway.digest("ledger");
    let host_a = gateway.digest(HOST_A);
    let plans = [
        (
            "create",
            json!({"agents": [{"name": "other", "profile": "worker"}]}),
        ),
        (
            "update",
            json!({"name": "scout", "expected_spec_digest": scout,
                   "set": {"display_name": "Scout"}}),
        ),
        (
            "archive",
            json!({"name": "scout", "expected_spec_digest": scout}),
        ),
        (
            "unarchive",
            json!({"name": "ledger", "expected_spec_digest": ledger}),
        ),
        (
            "remove",
            json!({"name": "scout", "expected_spec_digest": scout}),
        ),
        (
            "adopt",
            json!({"name": HOST_A, "expected_spec_digest": host_a}),
        ),
    ];
    for (change, body) in plans {
        let mut params = body;
        params["change"] = json!(change);
        params["request_id"] = json!(format!("plan-{change}"));
        let plan = gateway.ok("meta/identity/plan", params);
        let rendering = plan["rendering"].as_str().expect("a rendering");
        assert!(
            rendering.contains("Agent profiles")
                && rendering.contains("Declaration of profile")
                && rendering.contains("Profile digest"),
            "the plan of {change} shows the tool configuration: {rendering}"
        );
        assert!(
            !rendering.contains("Expected spec digest"),
            "no rendering shows a spec digest ({change}): {rendering}"
        );
    }
}

// ---------------------------------------------------------------------------
// A candidate launch, and an older copy of the mob's store
// ---------------------------------------------------------------------------

impl Gateway {
    /// A candidate gateway launched on `scratch`, the state an authoritative
    /// launch left there, with `policy`.
    fn launched_candidate(scratch: &Path, policy: Value) -> Self {
        let mut gateway = Self::start(scratch);
        let init = gateway.rpc(
            "meta/init",
            json!({
                "mob_config": MOB_CONFIG,
                "persistent_state": scratch.join("state"),
                "has_roster_provider": true,
                "runtime_options": {
                    "demo_llm": true,
                    "identity_creation": policy,
                    "mob_composition": {"authority": "candidate"},
                },
            }),
        );
        assert!(
            init["error"].is_null(),
            "the candidate launch is accepted: {init:#}"
        );
        gateway
    }
}

/// Copy the directory `from` to `to`, whole.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create the copy");
    for entry in std::fs::read_dir(from).expect("read the directory") {
        let entry = entry.expect("a directory entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("a file type").is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// The names a list names, archived agents included.
/// The names of the mob's agents, archived ones included, in name order
/// (a list's own order is the mob's, which is another for a name the mob
/// stores in another form).
fn names(gateway: &mut Gateway) -> Vec<String> {
    let mut names: Vec<String> = gateway
        .listed(json!({"include_archived": true}))
        .iter()
        .filter_map(|agent| agent["name"].as_str().map(str::to_owned))
        .collect();
    names.sort_unstable();
    names
}

/// A candidate launch changes nothing: it refuses the family's nine
/// writers with the candidate refusal, before anything is read or written,
/// and serves its reads.
#[test]
fn a_candidate_launch_refuses_the_writers_and_serves_the_reads() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(worker_policy()));
    gateway.create("create-1", json!([{"name": "scout", "profile": "worker"}]));
    let digest = gateway.digest("scout");
    drop(gateway);

    let mut candidate = Gateway::launched_candidate(scratch.path(), worker_policy());
    let named_scout =
        json!({"request_id": "candidate-1", "name": "scout", "expected_spec_digest": digest});
    let mut update = named_scout.clone();
    update["set"] = json!({"display_name": "Other"});
    for (method, params) in [
        (
            "meta/identity/create",
            json!({"request_id": "candidate-1",
                   "agents": [{"name": "late", "profile": "worker"}]}),
        ),
        ("meta/identity/update", update),
        ("meta/identity/archive", named_scout.clone()),
        ("meta/identity/unarchive", named_scout.clone()),
        ("meta/identity/remove", named_scout.clone()),
        ("meta/identity/adopt", named_scout),
        (
            "meta/identity/withdraw",
            json!({"request_id": "candidate-1"}),
        ),
        ("meta/identity/changes_hold", json!({"held": true})),
        (
            "meta/identity/settle_preparation",
            json!({"request_id": "candidate-1", "name": "scout"}),
        ),
    ] {
        let answer = candidate.rpc(method, params);
        assert_eq!(
            answer["error"]["code"],
            json!(-32047),
            "{method}: {answer:#}"
        );
        assert_eq!(
            answer["error"]["data"]["kind"],
            json!("candidate_launch"),
            "{method}: {answer:#}"
        );
    }
    assert_eq!(
        candidate.get("scout")["spec_digest"],
        digest,
        "the reads answer"
    );
    assert_eq!(names(&mut candidate), [DESK, HOST_A, REVIEWER, "scout"]);
    let unknown = candidate.ok(
        "meta/identity/operation",
        json!({"request_id": "candidate-1"}),
    );
    assert_eq!(unknown["outcome"], json!("unknown"), "{unknown:#}");
}

/// A host that rolls back to an older copy of the mob's store gets agents
/// whose records, members and sessions agree with that copy: an agent
/// created after the copy is absent and its name is free, a removal made
/// after the copy is undone with its tombstone, an update made after the
/// copy is gone, and every agent of the copy takes its next delivery on the
/// session it had.
#[test]
fn an_older_copy_of_the_store_yields_agents_records_and_sessions_that_agree() {
    let scratch = tempfile::tempdir().unwrap();
    let live = scratch.path().join("live");
    let copy = scratch.path().join("copy");
    std::fs::create_dir_all(&live).unwrap();

    // Before the copy: two agents, one of them with a conversation.
    let mut gateway = Gateway::launched(&live, Some(worker_policy()));
    gateway.create(
        "create-1",
        json!([{"name": "keeper", "profile": "worker", "instructions": ["Keep the ledger."],
                "peers": ["drifter"]},
               {"name": "drifter", "profile": "worker"}]),
    );
    gateway.turn("keeper", "remember the number 41");
    let keeper = gateway.get("keeper");
    let drifter = gateway.get("drifter");
    let keeper_session = gateway.status("keeper")["session_id"].clone();
    let drifter_session = gateway.status("drifter")["session_id"].clone();
    let at_copy = names(&mut gateway);
    drop(gateway);
    copy_dir(&live, &copy);

    // After the copy: a create, a removal and an update.
    let mut gateway = Gateway::launched(&live, Some(worker_policy()));
    gateway.create(
        "create-late",
        json!([{"name": "late", "profile": "worker"}]),
    );
    let removed = gateway.ok(
        "meta/identity/remove",
        json!({"request_id": "remove-drifter", "name": "drifter",
               "expected_spec_digest": drifter["spec_digest"]}),
    );
    assert_eq!(removed["outcome"], json!("done"), "{removed:#}");
    let updated = gateway.ok(
        "meta/identity/update",
        json!({"request_id": "update-keeper", "name": "keeper",
               "expected_spec_digest": keeper["spec_digest"],
               "set": {"instructions": ["Keep two ledgers."]}}),
    );
    assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
    drop(gateway);

    // The host puts the older copy back where its state lives, and starts.
    std::fs::rename(&live, scratch.path().join("newer")).expect("set the newer state aside");
    std::fs::rename(&copy, &live).expect("put the older copy back");
    let mut gateway = Gateway::launched(&live, Some(worker_policy()));
    assert_eq!(
        names(&mut gateway),
        at_copy,
        "the agents of the copy, no more and no less"
    );
    let keeper_now = gateway.get("keeper");
    for member in [
        "spec_digest",
        "spec_revision",
        "instructions",
        "peers",
        "provenance",
    ] {
        assert_eq!(
            keeper_now[member], keeper[member],
            "keeper's {member} is the copy's"
        );
    }
    let drifter_now = gateway.get("drifter");
    assert_eq!(
        drifter_now["spec_digest"], drifter["spec_digest"],
        "the removal is undone"
    );
    assert_eq!(drifter_now["archived"], json!(false), "{drifter_now:#}");
    // Records and members agree: each agent of the copy is seated, on the
    // session it had, and takes its next delivery there.
    for (name, session) in [("keeper", &keeper_session), ("drifter", &drifter_session)] {
        assert_eq!(
            &gateway.status(name)["session_id"],
            session,
            "{name}'s session"
        );
        gateway.turn(name, "are you there?");
        assert_eq!(
            &gateway.status(name)["session_id"],
            session,
            "{name} stays on it"
        );
    }
    // What happened after the copy never happened here: its operations are
    // unknown, the late agent is absent, and its name is free.
    for request_id in ["create-late", "remove-drifter", "update-keeper"] {
        let unknown = gateway.ok("meta/identity/operation", json!({"request_id": request_id}));
        assert_eq!(
            unknown["outcome"],
            json!("unknown"),
            "{request_id}: {unknown:#}"
        );
    }
    let absent = gateway.refused("meta/identity/get", json!({"name": "late"}));
    assert_eq!(absent["kind"], json!("identity_unknown"), "{absent:#}");
    let again = gateway.create(
        "create-late",
        json!([{"name": "late", "profile": "worker"}]),
    );
    assert_eq!(
        outcome_agent(&again, "late")["seat"],
        json!("seated"),
        "{again:#}"
    );
    // The undone removal left no tombstone: the agent is removed again, and
    // only then is its name gone for good.
    let removed = gateway.ok(
        "meta/identity/remove",
        json!({"request_id": "remove-drifter", "name": "drifter",
               "expected_spec_digest": drifter["spec_digest"]}),
    );
    assert_eq!(removed["outcome"], json!("done"), "{removed:#}");
    let retaken = gateway.refused(
        "meta/identity/create",
        json!({"request_id": "create-drifter",
               "agents": [{"name": "drifter", "profile": "worker"}]}),
    );
    assert_eq!(retaken["by"], json!("removed"), "{retaken:#}");
}

// ---------------------------------------------------------------------------
// When a changed instructions text reaches an agent: what the update answers
// and what `meta/instruction_status` reads for the same agent, on a real
// gateway (its own session service and agent builder, a real member session).
// ---------------------------------------------------------------------------

/// The rows' mob: the roster's two profiles, on a model that takes a system
/// instruction after conversation rows, and two profiles on a model that
/// takes one only ahead of the conversation, turn-driven and autonomous.
const INSTRUCTION_MOB_CONFIG: &str = r#"
[mob]
id = "meta-identity-instruction-outcome-test"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true

[profiles.reviewer]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.reviewer.tools]
comms = true

[profiles.prefix]
model = "claude-sonnet-4-6"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.prefix.tools]
comms = true

[profiles.prefix_autonomous]
model = "claude-sonnet-4-6"
external_addressable = true
runtime_mode = "autonomous_host"

[profiles.prefix_autonomous.tools]
comms = true
"#;

/// The namespace of the records the gateway keeps for agents' instructions.
const INSTRUCTIONS_NAMESPACE: &str = "meerkat.identity.instructions";
/// The agent the rows create.
const KEEPER: &str = "keeper";

/// The rows' policy: the stdio host may change agents of the three profiles
/// the rows create agents on, at once.
fn instruction_rows_policy() -> Value {
    json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive", "capability", "peers", "profile", "archive",
                       "remove", "adopt"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker", "prefix", "prefix_autonomous"]},
            "outcome": {"kind": "allow"},
        }]},
        "peers": {"default": "allow"},
    })
}

impl Gateway {
    /// A gateway launched on `scratch` with [`INSTRUCTION_MOB_CONFIG`] and
    /// [`instruction_rows_policy`].
    fn launched_for_instruction_rows(scratch: &Path) -> Self {
        let mut gateway = Self::start(scratch);
        let init = gateway.init_mob(
            &scratch.join("state"),
            INSTRUCTION_MOB_CONFIG,
            Some(instruction_rows_policy()),
        );
        assert!(
            init["error"].is_null() && init["result"]["contract_version"].is_string(),
            "the launch is accepted: {init:#}"
        );
        gateway
    }

    /// Create [`KEEPER`] on `profile` with its first instructions and, when
    /// the row gives one, a first message.
    fn create_keeper(&mut self, profile: &str, first_message: Option<&str>) {
        let mut agent = json!({"name": KEEPER, "profile": profile,
                               "instructions": ["Keep ALPHA records."]});
        if let Some(first_message) = first_message {
            agent["first_message"] = json!(first_message);
        }
        self.create("create-keeper", json!([agent]));
    }

    /// [`Self::launched_for_instruction_rows`] with [`KEEPER`] created on
    /// `profile`, with no first message.
    fn launched_with_keeper_on(scratch: &Path, profile: &str) -> Self {
        let mut gateway = Self::launched_for_instruction_rows(scratch);
        gateway.create_keeper(profile, None);
        gateway
    }

    /// Update [`KEEPER`]'s instructions to `Keep BETA records.` through
    /// `meta/identity/update`, and answer what the update says became of the
    /// change: the `instructions` member of the agent's outcome.
    fn update_keeper_instructions(&mut self) -> Value {
        let digest = self.digest(KEEPER);
        let updated = self.ok(
            "meta/identity/update",
            json!({"request_id": "update-keeper", "name": KEEPER,
                   "expected_spec_digest": digest,
                   "set": {"instructions": ["Keep BETA records."]}}),
        );
        assert_eq!(updated["outcome"], json!("done"), "{updated:#}");
        outcome_agent(&updated, KEEPER)["instructions"].clone()
    }

    /// `meta/instruction_status` for [`KEEPER`]'s record and member.
    fn keeper_instruction_status(&mut self) -> Value {
        self.ok(
            "meta/instruction_status",
            json!({"namespace": INSTRUCTIONS_NAMESPACE, "key": KEEPER, "identity": KEEPER}),
        )
    }

    /// The state of [`KEEPER`]'s slot once its session recorded the mob's
    /// current snapshot (the member's delivery reads `current`).
    fn keeper_slot_state_once_recorded(&mut self) -> Value {
        let deadline = std::time::Instant::now() + LINE_WAIT;
        loop {
            let status = self.keeper_instruction_status();
            let member = &status["members"][0];
            if member["delivery"].to_string().contains("\"current\"") {
                return member["slots"][0]["state"].clone();
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the agent's session records its snapshot: {status:#}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The state of a slot whose change the agent's next run puts in effect.
fn pending_for_the_next_run() -> Value {
    json!({"state": "pending", "reason": "awaiting_run_start"})
}

/// The state of a slot whose change is in effect.
fn in_effect() -> Value {
    json!({"state": "effective"})
}

/// An agent on a model that takes a system instruction only ahead of the
/// conversation, with a conversation: an update of its instructions through
/// `meta/identity/update` answers `applies_at_next_run`, which is what
/// `meta/instruction_status` says of the same agent's slot (`pending`,
/// `awaiting_run_start`), and the agent's next run puts the change in
/// effect, on the same conversation and with no compaction: the gateway's
/// own request for that model carries the entry ahead of the conversation.
#[test]
fn an_instructions_update_of_a_prefix_only_agent_with_a_conversation_answers_next_run_and_its_next_run_applies_it()
 {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_with_keeper_on(scratch.path(), "prefix");
    gateway.turn(KEEPER, "FIRST-TURN");
    let answered = gateway.update_keeper_instructions();
    let slot = gateway.keeper_slot_state_once_recorded();
    assert_eq!(
        (answered, slot),
        (
            json!({"kind": "applies_at_next_run"}),
            pending_for_the_next_run(),
        ),
        "the update's answer and the status read's slot state agree: the change is recorded \
         and waits for the agent's next run"
    );
    gateway.turn(KEEPER, "SECOND-TURN");
    assert_eq!(
        gateway.keeper_slot_state_once_recorded(),
        in_effect(),
        "the agent's next run put the change in effect"
    );
}

/// The same for an autonomous agent on such a model: the answer does not
/// depend on how the agent's runs start. An autonomous agent starts itself,
/// so its create answered once its session existed and it has a
/// conversation when the update arrives. The status read never contradicts
/// the answer: the slot waits for the agent's next run, or is in effect
/// already when a run of the agent started after the record reached its
/// session.
#[test]
fn an_instructions_update_of_an_autonomous_prefix_only_agent_answers_next_run() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_with_keeper_on(scratch.path(), "prefix_autonomous");
    let answered = gateway.update_keeper_instructions();
    let slot = gateway.keeper_slot_state_once_recorded();
    assert_eq!(
        answered,
        json!({"kind": "applies_at_next_run"}),
        "the update's answer for an autonomous agent on such a model; its slot reads {slot}"
    );
    assert!(
        slot == pending_for_the_next_run() || slot == in_effect(),
        "the status read does not contradict the answer: {slot}"
    );
}

/// The sequence of the long-term agents guide: an agent created with a
/// first message and updated at once. A create with a first message answers
/// once the agent's session exists, so the agent has a conversation when
/// the update arrives, and the update answers by its model: on a model that
/// takes a system instruction only ahead of the conversation and on one
/// that takes it after conversation rows alike, `applies_at_next_run`. The
/// status read never contradicts the answer: the slot waits as the answer
/// says, or is in effect already when the record reached the session before
/// the first run started.
#[test]
fn an_instructions_update_right_after_a_create_with_a_first_message_answers_by_the_agents_model() {
    for (profile, expected, waiting) in [
        ("prefix", "applies_at_next_run", pending_for_the_next_run()),
        ("worker", "applies_at_next_run", pending_for_the_next_run()),
    ] {
        let scratch = tempfile::tempdir().unwrap();
        let mut gateway = Gateway::launched_for_instruction_rows(scratch.path());
        gateway.create_keeper(profile, Some("Introduce yourself."));
        let answered = gateway.update_keeper_instructions();
        let slot = gateway.keeper_slot_state_once_recorded();
        assert_eq!(
            answered,
            json!({"kind": expected}),
            "the update's answer on the profile {profile}; its slot reads {slot}"
        );
        assert!(
            slot == waiting || slot == in_effect(),
            "the status read does not contradict the answer on the profile {profile}: {slot}"
        );
    }
}

/// A change on a model that takes a system instruction only ahead of the
/// conversation needs nothing but the agent's next run. A respawn keeps the
/// agent's conversation: the run after it puts the change in effect, as any
/// next run does. A reset starts a new conversation, built from the current
/// text, and the slot is in effect after its first run too.
#[test]
fn an_instructions_update_takes_effect_at_the_next_run_after_a_respawn_and_after_a_reset() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_with_keeper_on(scratch.path(), "prefix");
    gateway.turn(KEEPER, "FIRST-TURN");
    assert_eq!(
        gateway.update_keeper_instructions(),
        json!({"kind": "applies_at_next_run"})
    );
    assert_eq!(
        gateway.keeper_slot_state_once_recorded(),
        pending_for_the_next_run()
    );

    let respawned = gateway.ok("meta/respawn", json!({"identity": KEEPER}));
    gateway.turn(KEEPER, "AFTER-THE-RESPAWN");
    assert_eq!(
        gateway.keeper_slot_state_once_recorded(),
        in_effect(),
        "a respawn keeps the conversation, and its next run puts the change in effect: \
         {respawned:#}"
    );

    let reset = gateway.ok("meta/reset", json!({"identity": KEEPER}));
    assert_ne!(
        reset["session_id"], respawned["session_id"],
        "a reset starts the agent on a new conversation: {reset:#}"
    );
    gateway.turn(KEEPER, "AFTER-THE-RESET");
    assert_eq!(
        gateway.keeper_slot_state_once_recorded(),
        in_effect(),
        "the first run of the new conversation put the change in effect"
    );
}

/// An agent on a model that takes a system instruction after conversation
/// rows, with a conversation, on the same gateway: the update answers
/// `applies_at_next_run`, the status read says the slot waits for a run
/// start, and the agent's next run puts it in effect.
#[test]
fn an_instructions_update_of_a_mid_conversation_agent_answers_next_run_and_its_next_run_applies_it()
{
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_with_keeper_on(scratch.path(), "worker");
    gateway.turn(KEEPER, "FIRST-TURN");
    let answered = gateway.update_keeper_instructions();
    let slot = gateway.keeper_slot_state_once_recorded();
    assert_eq!(
        (answered, slot),
        (
            json!({"kind": "applies_at_next_run"}),
            json!({"state": "pending", "reason": "awaiting_run_start"}),
        ),
        "the update's answer and the status read's slot state agree: the change is recorded \
         and waits for the agent's next run"
    );
    gateway.turn(KEEPER, "SECOND-TURN");
    assert_eq!(
        gateway.keeper_slot_state_once_recorded(),
        json!({"state": "effective"}),
        "the agent's next run put the change in effect"
    );
}

/// An agent on a model that takes a system instruction only ahead of the
/// conversation, with no conversation yet: the update answers
/// `applies_at_next_run` and no record is written, because the agent's first
/// run is built from the current text.
#[test]
fn an_instructions_update_of_a_prefix_only_agent_that_never_ran_answers_next_run_and_writes_no_record()
 {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_with_keeper_on(scratch.path(), "prefix");
    assert_eq!(
        gateway.update_keeper_instructions(),
        json!({"kind": "applies_at_next_run"}),
        "the agent's first run takes the current text"
    );
    let status = gateway.keeper_instruction_status();
    assert_eq!(
        status["desired"],
        json!([]),
        "an agent with no conversation needs no record: {status:#}"
    );
    assert_eq!(
        gateway.get(KEEPER)["instructions"],
        json!(["Keep BETA records."]),
        "the agent's record holds the new text for its first build"
    );
    gateway.turn(KEEPER, "FIRST-TURN");
    let status = gateway.keeper_instruction_status();
    assert_eq!(
        status["desired"],
        json!([]),
        "the first run needed no record either: {status:#}"
    );
}

// ---------------------------------------------------------------------------
// Rows on the gateway's runtime composition, in process: what a stdio
// request cannot show (two requesters, an agent requester, the host's own
// hooks, a first message that does not start, a governed runtime).
// ---------------------------------------------------------------------------

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meerkat_authorization::clock::HostAuthorizationClock;
use meerkat_authorization::grant_policy::{
    AdmittedWorkPolicyOwner, OperationPolicyOwner, WorkOwnerAllowance,
};
use meerkat_authorization::grants::{LocalGrantAuthority, LocalGrantConfiguration};
use meerkat_authorization::policy::{LocalPolicyAllowance, LocalPolicyPurpose};
use meerkat_authorization::publication::LocalAuthorizationPublication;
use meerkat_authorization_contracts::evidence::EvidenceId;
use meerkat_authorization_contracts::work_association::InputAuthorityAssociation;
use meerkat_client::{LlmError, LlmEvent, LlmRequest};
use meerkat_core::auth::{PrincipalKind, PrincipalRef};
use meerkat_core::service::{CreateSessionRequest, SessionError};
use meerkat_core::types::StopReason;
use meerkat_core::{Message, OperationAuthorizationError, PreparedAuthorizationBinding};
use meerkat_meta::identity_creation::{
    AgentReadiness, AgentRecord, AgentRef, AgentSeat, ChangeRequester, ChangesHoldRequest,
    ConsequenceLine, CreateAgents, GetAgent, HookRefusal, IdentityChangeCall, IdentityChangeSpec,
    IdentityCreationPolicy, IdentityFamily, IdentityFamilyOptions, IdentityHostHooks,
    IdentityOutcome, IdentityRead, IdentityReadAnswer, IdentityRequest, InstructionOutcome,
    InstructionStep, InstructionsChanged, ListAgents, OperationId, OperationState, PeerVisibility,
    ReadDirectory, RequesterKind, Sha256Digest, ValidationRefusal,
};
use meerkat_meta::identity_first::contracts::RosterProvider;
use meerkat_meta::identity_first::{
    AgentAddressability, AgentIdentity, DurableAgentSpec, RosterContext, RosterError,
};
use meerkat_meta::{SessionHook, UnifiedRuntime, UnifiedRuntimeBuilder};
use meerkat_mob::{MobDefinition, ProfileName, SpawnMemberSpec};
use meerkat_runtime::input_authority::NativeAdmissionError;
use meerkat_runtime::meerkat_machine::NativeGrantWorkConfiguration;

#[path = "support/custody_wait.rs"]
mod custody_wait;
#[path = "support/llm_usage.rs"]
mod llm_usage;

/// A configured agent of the profile whose members have the mob tools.
const PLANNER: &str = "planner-a";
/// Bounds a failure only; a passing row never waits for it.
const TURN_BOUND: Duration = Duration::from_secs(90);

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

fn in_process_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true

[profiles.planner]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.planner.tools]
comms = true
mob = true

[profiles.runner]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "autonomous_host"

[profiles.runner.tools]
comms = true
"#
    ))
    .expect("parse the definition")
}

fn fresh_mob_id() -> String {
    format!(
        "meta-identity-methods-{}-{}",
        std::process::id(),
        NEXT_MOB.fetch_add(1, Ordering::Relaxed)
    )
}

fn roster_spec(name: &str, profile: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(name).unwrap(),
        profile: ProfileName::from(profile),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

/// The host's roster: one agent of each profile. It never lists an agent a
/// row creates.
struct InProcessRoster;

#[async_trait]
impl RosterProvider for InProcessRoster {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        Ok(vec![
            roster_spec(HOST_A, "worker"),
            roster_spec(PLANNER, "planner"),
        ])
    }
}

fn controller() -> meerkat_core::ControllerModelSelection {
    meerkat_core::ControllerModelSelection::new(
        meerkat_core::SessionLlmIdentity {
            model: "gpt-5.5".into(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        },
        serde_json::from_value(
            serde_json::json!({"realm": "meta-identity-methods", "account": "recording"}),
        )
        .expect("nonsecret identity of the fixture transport"),
        "recording-profile".into(),
        "recording-transport".into(),
    )
}

/// The members' model: each request's last message is sent on the row's
/// channel, and every request answers.
#[derive(Clone)]
struct RecordingClient {
    asked: tokio::sync::mpsc::UnboundedSender<String>,
}

/// How long a session of the rows takes to be built, in milliseconds:
/// none, but in the row about an agent that starts slowly.
static SESSION_DELAY_MS: AtomicU64 = AtomicU64::new(0);

/// How long the rows' model waits before it answers a turn, in
/// milliseconds: none, but in the row about an agent that starts slowly.
static MODEL_DELAY_MS: AtomicU64 = AtomicU64::new(0);

impl meerkat_client::LlmClient for RecordingClient {
    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        Some(controller())
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        if let Some(last) = request
            .messages
            .iter()
            .rev()
            .find(|message| !matches!(message, Message::SystemNotice(_)))
        {
            let _ = self
                .asked
                .send(serde_json::to_string(last).unwrap_or_default());
        }
        let [usage, done] =
            llm_usage::usage_then_done(request, meerkat::Provider::OpenAI, StopReason::EndTurn);
        let delay = MODEL_DELAY_MS.load(Ordering::Relaxed);
        Box::pin(async_stream::stream! {
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            yield Ok(LlmEvent::TextDelta { delta: "noted".to_string(), meta: None });
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The instruction step a row's family is given: it records each update it
/// is asked about and each agent it is told was removed, and answers every
/// update `applies_at_next_run`.
#[derive(Default)]
struct RecordingStep {
    updated: Mutex<Vec<AskedUpdate>>,
    removed: Mutex<Vec<String>>,
}

/// One update the recording step was asked about: the agent, its
/// instructions before and its instructions now.
type AskedUpdate = (String, Vec<String>, Vec<String>);

#[async_trait]
impl InstructionStep for RecordingStep {
    async fn after_update(
        &self,
        _mob: &meerkat_mob::MobHandle,
        change: &InstructionsChanged,
    ) -> InstructionOutcome {
        self.updated.lock().unwrap().push((
            change.identity.clone(),
            change.previous.clone(),
            change.current.clone(),
        ));
        InstructionOutcome::AppliesAtNextRun
    }

    async fn after_removal(&self, _mob: &meerkat_mob::MobHandle, identity: &str) {
        self.removed.lock().unwrap().push(identity.to_owned());
    }
}

/// A host build hook that fails the next session it is asked to create,
/// once armed: the spawn of a new agent's first message then fails.
#[derive(Default)]
struct FailNextSession {
    armed: AtomicBool,
}

#[async_trait]
impl SessionHook for FailNextSession {
    async fn before_create(&self, _req: &mut CreateSessionRequest) -> Result<(), SessionError> {
        let delay = SESSION_DELAY_MS.load(Ordering::Relaxed);
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        if self.armed.swap(false, Ordering::SeqCst) {
            return Err(SessionError::Unsupported(
                "the row fails this session once".to_owned(),
            ));
        }
        Ok(())
    }
}

/// The host's own check: it refuses a request that names the agent
/// `forbidden`, and states one consequence line for every request.
struct NamingHooks;

impl IdentityHostHooks for NamingHooks {
    fn validate(&self, request: &IdentityRequest) -> Result<(), ValidationRefusal> {
        if request.action.identities().contains(&"forbidden") {
            return Err(ValidationRefusal::new(
                "the name forbidden is reserved here",
            ));
        }
        Ok(())
    }

    fn consequences(
        &self,
        _request: &IdentityRequest,
    ) -> Result<Vec<ConsequenceLine>, HookRefusal> {
        Ok(vec![ConsequenceLine::new(
            "This agent can read the ledger.",
        )])
    }
}

/// The in-process rows' policy: every change of an agent of the profile
/// `worker` is allowed to the host, to a person and to an agent of the
/// profile `planner`.
fn in_process_policy() -> Arc<IdentityCreationPolicy> {
    let changes = json!([
        "create",
        "descriptive",
        "capability",
        "peers",
        "profile",
        "archive",
        "remove",
        "adopt"
    ]);
    let rule = |requester: Value| {
        json!({"change": changes, "requester": requester,
               "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"}})
    };
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "approval": {"rules": [
                rule(json!({"kind": "host"})),
                rule(json!({"kind": "human"})),
                rule(json!({"kind": "agent", "profile": ["planner", "worker"]})),
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A host-built native grant configuration whose owners refuse: the runtime
/// it is installed on is governed.
struct RefusingOwner;

impl AdmittedWorkPolicyOwner for RefusingOwner {
    fn authorize_admitted_work(
        &self,
        _association: &InputAuthorityAssociation,
        _binding: &PreparedAuthorizationBinding,
        _purpose: LocalPolicyPurpose,
        _now_ms: u64,
    ) -> Result<WorkOwnerAllowance, OperationAuthorizationError> {
        Err(OperationAuthorizationError::Unavailable)
    }
}

impl OperationPolicyOwner for RefusingOwner {
    fn authorize_operation(
        &self,
        _association: &InputAuthorityAssociation,
        _binding: &PreparedAuthorizationBinding,
        _purpose: LocalPolicyPurpose,
        _now_ms: u64,
    ) -> Result<LocalPolicyAllowance, OperationAuthorizationError> {
        Err(OperationAuthorizationError::Unavailable)
    }
}

fn governed_configuration() -> NativeGrantWorkConfiguration {
    let grants = Arc::new(
        LocalGrantAuthority::new(
            LocalGrantConfiguration {
                root: PrincipalRef::in_domain(
                    PrincipalKind::ServiceAccount,
                    "grant-owner",
                    meerkat_core::TrustDomainId::new("meta-identity-methods").expect("domain"),
                )
                .expect("service principal"),
                namespace: EvidenceId::new("meta-identity-methods-grants").expect("namespace"),
                generation: 1,
            },
            LocalAuthorizationPublication::new(),
            Arc::new(HostAuthorizationClock),
        )
        .expect("host grant owner"),
    );
    let ingress: Arc<meerkat_runtime::meerkat_machine::NativeIngressCheck> =
        Arc::new(|_, _, _, _| -> Result<(), NativeAdmissionError> {
            Err(OperationAuthorizationError::Unavailable.into())
        });
    NativeGrantWorkConfiguration {
        grants,
        ingress,
        invocation_owner: Arc::new(RefusingOwner),
        operation_owner: Arc::new(RefusingOwner),
        retained_resume: None,
        kept_original: None,
        require_scoped_destination: true,
        configured_mcp_attachment: None,
    }
}

/// One booted gateway runtime with the family attached.
struct Rig {
    runtime: UnifiedRuntime,
    asked: tokio::sync::mpsc::UnboundedReceiver<String>,
    step: Arc<RecordingStep>,
    fail_next_session: Arc<FailNextSession>,
}

/// Boot the gateway's runtime composition on `state` and attach the rows'
/// policy to it, with the recording instruction step; `governed` installs a
/// host's native authorization owner, and `hooks` the host's own check.
async fn boot(state: &Path, governed: bool, hooks: Option<Arc<dyn IdentityHostHooks>>) -> Rig {
    let (runtime, asked, fail_next_session) = launch(state, governed).await;
    let step = Arc::new(RecordingStep::default());
    let mut options = IdentityFamilyOptions::new()
        .with_instruction_step(Arc::clone(&step) as Arc<dyn InstructionStep>);
    if let Some(hooks) = hooks {
        options = options.with_host_hooks(hooks);
    }
    assert!(
        runtime.attach_identity_policy(in_process_policy(), options),
        "the runtime serves identities and takes the policy"
    );
    Rig {
        runtime,
        asked,
        step,
        fail_next_session,
    }
}

/// The gateway's runtime composition on `state`, before any identity policy
/// is attached to it.
async fn launch(
    state: &Path,
    governed: bool,
) -> (
    UnifiedRuntime,
    tokio::sync::mpsc::UnboundedReceiver<String>,
    Arc<FailNextSession>,
) {
    launch_with(state, &fresh_mob_id(), governed, false).await
}

/// The approver id the rows' approval rule names.
const APPROVERS: &str = "team:owners";
/// The chat person the approver map lets decide for [`APPROVERS`].
const OWNER: &str = "U123";

/// [`launch`], and with `deciders` a launch whose approver map lets the
/// chat person [`OWNER`] decide for [`APPROVERS`] through a declared
/// ingress.
async fn launch_with(
    state: &Path,
    mob_id: &str,
    governed: bool,
    deciders: bool,
) -> (
    UnifiedRuntime,
    tokio::sync::mpsc::UnboundedReceiver<String>,
    Arc<FailNextSession>,
) {
    launch_roster(state, mob_id, governed, deciders, Arc::new(InProcessRoster)).await
}

/// [`launch_with`], over the host's roster `roster`.
async fn launch_roster(
    state: &Path,
    mob_id: &str,
    governed: bool,
    deciders: bool,
    roster: Arc<dyn RosterProvider>,
) -> (
    UnifiedRuntime,
    tokio::sync::mpsc::UnboundedReceiver<String>,
    Arc<FailNextSession>,
) {
    launch_defined(
        state,
        in_process_definition(mob_id),
        governed,
        deciders,
        roster,
    )
    .await
}

/// [`launch_roster`], of the mob `definition` defines.
async fn launch_defined(
    state: &Path,
    definition: MobDefinition,
    governed: bool,
    deciders: bool,
    roster: Arc<dyn RosterProvider>,
) -> (
    UnifiedRuntime,
    tokio::sync::mpsc::UnboundedReceiver<String>,
    Arc<FailNextSession>,
) {
    let (asked_tx, asked) = tokio::sync::mpsc::unbounded_channel();
    let fail_next_session = Arc::new(FailNextSession::default());
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(definition)
        .persistent_state(state)
        .continuity_from_state_dir(state)
        .await
        .expect("open the state-dir identity substrate")
        .roster_provider(roster)
        .identity_runtime_instance_id("meta-identity-methods")
        .session_hook(Arc::clone(&fail_next_session) as Arc<dyn SessionHook>)
        .default_llm_client(Arc::new(RecordingClient { asked: asked_tx }));
    if governed {
        builder = builder.native_grant_work_configuration(governed_configuration());
    }
    if deciders {
        let access: meerkat_meta::AccessControlConfig = toml::from_str(
            r#"
enabled = false

[approvers."team:owners"]
subjects = ["owner@example.org"]
ingress_subjects = [{ ingress = "chat", subject = "U123" }]
"#,
        )
        .expect("the approver map");
        let ingresses: meerkat_meta::DecisionIngressDeclarations =
            serde_json::from_value(json!({"ingresses": [
                {"ingress": "chat", "attests": "person", "max_clock_skew_ms": 5000},
            ]}))
            .expect("ingress declarations");
        builder = builder
            .decision_ingresses(ingresses)
            .access_controller(meerkat_meta::AccessController::new(access).expect("controller"));
    }
    let runtime = Box::pin(builder.build())
        .await
        .expect("build the gateway-shaped UnifiedRuntime");
    (runtime, asked, fail_next_session)
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_millis(),
    )
    .expect("ms")
}

/// The decisions of a Console that asks for no sign-in, read-only when
/// `read_only`.
fn console_decisions(read_only: bool) -> meerkat_meta::RuntimeDecisionState {
    meerkat_meta::build_runtime_decision_state(meerkat_meta::RuntimeDecisionInputs {
        bigquery: meerkat_meta::BigQueryNaming {
            dataset: "meta_identity_methods".to_string(),
            table: "events".to_string(),
        },
        trusted_meta_toml: "modules = []\n".to_string(),
        auth: meerkat_meta::AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: vec![],
        },
        trusted_oidc: meerkat_meta::TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.local","jwks_uri":"https://trusted.meta.local/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: meerkat_meta::ConsolePolicy {
            require_app_auth: false,
            read_only,
            ..meerkat_meta::ConsolePolicy::default()
        },
        ops: meerkat_meta::RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

/// The decisions of a Console that asks for sign-in and admits the two
/// persons the rows sign in as.
fn signed_console_decisions() -> meerkat_meta::RuntimeDecisionState {
    meerkat_meta::build_runtime_decision_state(meerkat_meta::RuntimeDecisionInputs {
        bigquery: meerkat_meta::BigQueryNaming {
            dataset: "meta_identity_methods".to_string(),
            table: "events".to_string(),
        },
        trusted_meta_toml: "modules = []\n".to_string(),
        auth: meerkat_meta::AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: vec![
                "root@example.org".to_string(),
                "ann@example.org".to_string(),
                "bob@example.org".to_string(),
            ],
        },
        trusted_oidc: meerkat_meta::TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.localhost","jwks_uri":"https://trusted.meta.localhost/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: meerkat_meta::ConsolePolicy {
            require_app_auth: true,
            read_only: false,
            ..meerkat_meta::ConsolePolicy::default()
        },
        ops: meerkat_meta::RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

/// What `/console/experience` says of changes of agents on `app`.
async fn experience_identity_changes(app: &axum::Router) -> Value {
    experience(app).await["identity_changes"].clone()
}

/// The two identity affordances of the agent `name` on `experience`'s
/// sidebar: whether a client offers its change, and its removal.
fn identity_affordances(experience: &Value, name: &str) -> (Value, Value) {
    let agents = experience["agent_sidebar"]["live_snapshot"]["agents"]
        .as_array()
        .unwrap_or_else(|| panic!("the experience lists agents: {experience:#}"));
    let agent = agents
        .iter()
        .find(|agent| agent["identity"] == json!(name))
        .unwrap_or_else(|| panic!("the experience lists {name}: {agents:?}"));
    (
        agent["affordances"]["can_change_identity"].clone(),
        agent["affordances"]["can_remove_identity"].clone(),
    )
}

/// `/console/experience` on `app`.
async fn experience(app: &axum::Router) -> Value {
    use tower::ServiceExt;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/console/experience")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert!(
        status.is_success(),
        "GET /console/experience: {status} {value}"
    );
    value
}

fn create_of(agents: Value) -> IdentityChangeSpec {
    IdentityChangeSpec::Create(
        serde_json::from_value(json!({"agents": agents})).expect("a create as a surface writes it"),
    )
}

fn agent_ref(name: &str, digest: &Sha256Digest) -> AgentRef {
    serde_json::from_value(json!({"name": name, "expected_spec_digest": digest.as_str()}))
        .expect("a change of one agent as a surface writes it")
}

fn refusal_of(outcome: &IdentityOutcome) -> (String, Option<String>) {
    let refusal = outcome
        .refusal()
        .unwrap_or_else(|| panic!("the change is refused: {outcome:?}"));
    (refusal.kind_token().to_owned(), refusal.field.clone())
}

impl Rig {
    fn family(&self) -> Arc<dyn IdentityFamily> {
        self.runtime
            .identity_family()
            .expect("the family is attached")
    }

    /// One change of the family, as `requester`'s request `request_id`.
    async fn change(
        &self,
        requester: &ChangeRequester,
        request_id: &str,
        change: IdentityChangeSpec,
    ) -> IdentityOutcome {
        let operation_id =
            OperationId::for_request(&requester.recorded(), request_id).expect("a request id");
        self.family()
            .change(
                &self.runtime.mob_handle(),
                requester,
                IdentityChangeCall::new(operation_id, change),
            )
            .await
    }

    /// The agent `name` in full, as the host reads it; `None` when no agent
    /// holds the name.
    async fn agent(&self, name: &str) -> Option<AgentRecord> {
        match self
            .family()
            .read(
                &self.runtime.mob_handle(),
                &ChangeRequester::host("ops"),
                IdentityRead::Get(GetAgent::new(name)),
            )
            .await
        {
            Ok(IdentityReadAnswer::Get(record)) => Some(*record),
            Ok(other) => panic!("a get answers one agent: {other:?}"),
            Err(refusal) => {
                assert_eq!(refusal.kind_token(), "identity_unknown", "{refusal}");
                None
            }
        }
    }

    async fn digest(&self, name: &str) -> Sha256Digest {
        self.agent(name)
            .await
            .unwrap_or_else(|| panic!("the agent {name} exists"))
            .agent
            .spec_digest
    }

    /// Wait until a member's turn is asked `marker`; `false` when none is
    /// within the bound.
    async fn asked(&mut self, marker: &str) -> bool {
        tokio::time::timeout(TURN_BOUND, async {
            while let Some(asked) = self.asked.recv().await {
                if asked.contains(marker) {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false)
    }

    /// Whether a member's turn was asked `marker` so far.
    fn was_asked(&mut self, marker: &str) -> bool {
        let mut asked = false;
        while let Ok(turn) = self.asked.try_recv() {
            asked |= turn.contains(marker);
        }
        asked
    }

    async fn shutdown(self) {
        let _ = self.runtime.shutdown().await;
    }
}

/// A launch serves the family's reads from the moment its identity runtime
/// is installed, and its changes exactly when its identity policy is
/// attached. Before that the family is attached, the runtime says changes
/// are not enabled, a change is refused `change_denied`, a read answers and
/// the Console's experience says changes are not available. With the policy
/// the runtime says changes are enabled and the same Console, built before,
/// says they are available; a read-only Console never does.
#[tokio::test(flavor = "multi_thread")]
async fn the_family_serves_changes_exactly_when_the_launch_attached_its_policy() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let family = runtime
        .identity_family()
        .expect("the family is attached with the identity runtime");
    assert!(!runtime.identity_changes_enabled(), "no policy yet");
    let console = runtime.build_reference_app_router(console_decisions(false));
    let read_only_console = runtime.build_reference_app_router(console_decisions(true));
    let closed = experience_identity_changes(&console).await;
    assert_eq!(closed["available"], json!(false), "{closed:#}");
    assert_eq!(closed["can_create"], json!(false), "{closed:#}");

    let host = ChangeRequester::host("ops");
    let alpha = || create_of(json!([{"name": "alpha", "profile": "worker"}]));
    let operation =
        |request: &str| OperationId::for_request(&host.recorded(), request).expect("a request id");
    let refused = family
        .change(
            &runtime.mob_handle(),
            &host,
            IdentityChangeCall::new(operation("r-1"), alpha()),
        )
        .await;
    assert_eq!(refusal_of(&refused).0, "change_denied", "{refused:?}");
    let read = family
        .read(
            &runtime.mob_handle(),
            &host,
            IdentityRead::Get(GetAgent::new(PLANNER)),
        )
        .await;
    assert!(
        matches!(read, Ok(IdentityReadAnswer::Get(_))),
        "a read answers without a policy: {read:?}"
    );

    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    assert!(runtime.identity_changes_enabled(), "the policy is attached");
    let open = experience_identity_changes(&console).await;
    assert_eq!(
        open,
        json!({"available": true, "can_create": true, "can_change": true, "can_remove": true}),
        "the Console built before the policy reads it at each call"
    );
    let read_only = experience_identity_changes(&read_only_console).await;
    assert_eq!(read_only["available"], json!(false), "{read_only:#}");

    // A client is offered a control only for an agent a run-time change
    // can change: an agent the host configures answers both affordances
    // false (its change would be refused `owner_read_only`), an agent
    // created at run time answers them true, and a read-only Console
    // answers false for both.
    let created = runtime
        .identity_family()
        .expect("the family, with the policy")
        .change(
            &runtime.mob_handle(),
            &host,
            IdentityChangeCall::new(operation("r-2"), alpha()),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    let offered = experience(&console).await;
    assert_eq!(
        identity_affordances(&offered, PLANNER),
        (json!(false), json!(false)),
        "an agent the host configures"
    );
    assert_eq!(
        identity_affordances(&offered, "alpha"),
        (json!(true), json!(true)),
        "an agent created at run time"
    );
    let closed = experience(&read_only_console).await;
    assert_eq!(
        identity_affordances(&closed, "alpha"),
        (json!(false), json!(false)),
        "a read-only Console"
    );
    let _ = runtime.shutdown().await;
}

/// A caller that sees the agents it names, and no other.
struct SeesOnly(&'static [&'static str]);

impl PeerVisibility for SeesOnly {
    fn sees(&self, name: &str) -> bool {
        self.0.contains(&name)
    }
}

/// A change names only the peers its caller may see. A peer the caller may
/// not see is answered exactly as a name no agent holds (`peer_unknown`,
/// the same field, the same sentence), whatever else the request gets
/// wrong, and never as `peer_not_allowed`: the peer rule that denies it
/// speaks only to a caller that sees it.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_the_caller_may_not_see_reads_as_a_name_no_agent_holds() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "peers": {
            "rules": [{"id": "no-planner", "target": {"profile": ["planner"]},
                       "outcome": "deny"}],
            "default": "allow",
        },
        "approval": {"rules": [{
            "change": ["create", "peers"],
            "requester": {"kind": "host"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let whole = runtime.identity_family().expect("the family");
    let narrow = runtime
        .identity_family_seen_by(Arc::new(SeesOnly(&[HOST_A])))
        .expect("the family as a caller that sees one agent");
    let wide = runtime
        .identity_family_seen_by(Arc::new(SeesOnly(&[HOST_A, PLANNER])))
        .expect("the family as a caller that sees both agents");

    let host = ChangeRequester::host("ops");
    let mob = runtime.mob_handle();
    let asked = std::sync::atomic::AtomicU64::new(0);
    let refusal = |family: Arc<dyn IdentityFamily>, profile: &'static str, peer: &'static str| {
        let request = format!("peer-{}", asked.fetch_add(1, Ordering::Relaxed));
        let operation = OperationId::for_request(&host.recorded(), &request).expect("a request id");
        let change = create_of(json!([{"name": "gamma", "profile": profile, "peers": [peer]}]));
        let (mob, host) = (mob.clone(), host.clone());
        async move {
            let outcome = family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await;
            let refusal = outcome
                .refusal()
                .unwrap_or_else(|| panic!("the create is refused: {outcome:?}"));
            (
                refusal.kind_token().to_owned(),
                refusal.field.clone(),
                refusal.detail(),
            )
        }
    };

    // A caller that sees the planner is told its peer rule denies it.
    let denied = refusal(Arc::clone(&whole), "worker", PLANNER).await;
    assert_eq!(denied.0, "peer_not_allowed", "{denied:?}");
    assert_eq!(
        denied.1.as_deref(),
        Some("agents[0].peers[0]"),
        "{denied:?}"
    );
    assert_eq!(refusal(Arc::clone(&wide), "worker", PLANNER).await, denied);

    // A caller that does not is told what it is told of a name no agent
    // holds.
    let hidden = refusal(Arc::clone(&narrow), "worker", PLANNER).await;
    let absent = refusal(Arc::clone(&narrow), "worker", "nobody").await;
    assert_eq!(hidden.0, "peer_unknown", "{hidden:?}");
    assert_eq!(
        hidden.1.as_deref(),
        Some("agents[0].peers[0]"),
        "{hidden:?}"
    );
    assert_eq!(hidden, absent, "nothing tells the two apart");
    assert_eq!(
        refusal(Arc::clone(&whole), "worker", "nobody").await,
        absent,
        "and it is what every caller is told of a name no agent holds"
    );

    // Whatever else the request gets wrong, the two still answer alike.
    let hidden = refusal(Arc::clone(&narrow), "no-such-profile", PLANNER).await;
    let absent = refusal(Arc::clone(&narrow), "no-such-profile", "nobody").await;
    assert_eq!(hidden, absent, "nothing tells the two apart");
    assert_ne!(hidden.0, "peer_not_allowed", "{hidden:?}");

    // An update's new peer is read the same way.
    let digest = match narrow
        .read(&mob, &host, IdentityRead::Get(GetAgent::new(HOST_A)))
        .await
    {
        Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest.clone(),
        other => panic!("a get answers one agent: {other:?}"),
    };
    let update = |family: Arc<dyn IdentityFamily>, request: &'static str, peer: &'static str| {
        let operation = OperationId::for_request(&host.recorded(), request).expect("a request id");
        let change = IdentityChangeSpec::Update(
            serde_json::from_value(json!({
                "name": HOST_A, "expected_spec_digest": digest.as_str(), "peers_add": [peer],
            }))
            .expect("an update as a surface writes it"),
        );
        let (mob, host) = (mob.clone(), host.clone());
        async move {
            let outcome = family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await;
            let refusal = outcome
                .refusal()
                .unwrap_or_else(|| panic!("the update is refused: {outcome:?}"));
            (
                refusal.kind_token().to_owned(),
                refusal.field.clone(),
                refusal.detail(),
            )
        }
    };
    let hidden = update(Arc::clone(&narrow), "update-hidden", PLANNER).await;
    let absent = update(Arc::clone(&narrow), "update-absent", "nobody").await;
    assert_eq!(hidden.0, "peer_unknown", "{hidden:?}");
    assert_eq!(hidden, absent, "nothing tells the two apart");
    let _ = runtime.shutdown().await;
}

/// A change that needs approval is held by the family, decided by a person
/// and carried out by the family's own driver, with nobody asking again:
/// the create answers `pending_decision` and creates nothing; the person
/// the approver map names approves it through `meta/decisions/decide`; the
/// agent then exists, dormant, its record names the consent it committed
/// under, the identity runtime serves it, and the operation reads `done`.
/// The requester never committed anything itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_change_is_carried_out_once_a_person_approved_it() {
    use meerkat_core::approval::decision::{
        ApproverId, DecisionId, DecisionReference, PresentationAudience, PresentationRecord,
    };

    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "host"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "require_approval", "approver": {"id": APPROVERS}},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "held-1").expect("a request id");
    let scout = || create_of(json!([{"name": "scout", "profile": "worker"}]));

    let held = family
        .change(
            &mob,
            &host,
            IdentityChangeCall::new(operation.clone(), scout()),
        )
        .await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    let decision_id = held.to_json()["decision_id"]
        .as_str()
        .expect("a decision id")
        .to_owned();
    let get = |name: &'static str| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            match family
                .read(&mob, &host, IdentityRead::Get(GetAgent::new(name)))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => Some(*record),
                _ => None,
            }
        }
    };
    assert!(
        get("scout").await.is_none(),
        "nothing is created while it is held"
    );

    // A host channel shows the decision to its approvers, and the person
    // the approver map names approves it.
    let owner = runtime.durable_decisions().owner().clone();
    let row = owner
        .get(&DecisionId::new(decision_id.as_str()).expect("a decision id"))
        .expect("the decision is read");
    owner
        .present(
            &row.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: ApproverId::new(APPROVERS).expect("approver"),
                },
                &row.descriptor.rendering,
                None,
                DecisionReference::new("chat:owners").expect("channel"),
                DecisionReference::new(format!("message-{}", now_ms())).expect("message"),
                now_ms(),
            ),
        )
        .expect("present");
    struct NoNotices;
    #[async_trait]
    impl meerkat_meta::DecisionNoticeSink for NoNotices {
        async fn deliver(&self, _line: String) -> bool {
            true
        }
    }
    let connection = meerkat_meta::StdioDecisionConnection::new(
        runtime.durable_decisions().realm(),
        Arc::new(NoNotices) as Arc<dyn meerkat_meta::DecisionNoticeSink>,
    );
    let line =
        json!({"jsonrpc": "2.0", "id": "decide", "method": "meta/decisions/decide", "params": {
            "decision_id": decision_id,
            "approve": true,
            "presented_digest": row.descriptor.subject_digest.to_string(),
            "attestation": {
                "ingress": "chat",
                "subject": OWNER,
                "scope": "chat-session-1",
                "event_ref": format!("chat:event:{decision_id}"),
                "observed_at_ms": now_ms(),
            },
        }})
        .to_string();
    let answer: Value = serde_json::from_str(
        &connection
            .handle_line(&runtime, &line)
            .await
            .expect("a decision method answers"),
    )
    .expect("answer JSON");
    assert!(answer["error"].is_null(), "{answer:#}");

    // The family's driver carries it out: nobody asks again.
    let deadline = std::time::Instant::now() + TURN_BOUND;
    let created = loop {
        if let Some(record) = get("scout").await {
            break record;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the approved create was not carried out"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        created.agent.readiness,
        AgentReadiness::Dormant,
        "{created:?}"
    );
    let asked = created.agent.provenance.expect("its record says who asked");
    assert_eq!(asked.requester_kind, RequesterKind::Host);
    assert_eq!(asked.requester, "ops");
    // The registration is the step after the commit: a read between the
    // two sees the record before the runtime serves it, so the row waits
    // for it within its bound.
    let identities = runtime.identity_runtime().expect("the identity runtime");
    let registered_as = AgentIdentity::parse("scout").unwrap();
    let deadline = std::time::Instant::now() + TURN_BOUND;
    while identities.registered_spec(&registered_as).await.is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the identity runtime serves the agent from its record"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    match family
        .read(&mob, &host, IdentityRead::Operation(operation.clone()))
        .await
    {
        Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome))) => {
            assert_eq!(outcome.token(), "done", "{outcome:?}");
        }
        other => panic!("the operation reads as carried out: {other:?}"),
    }
    // The same request asked again answers what was carried out.
    let again = family
        .change(&mob, &host, IdentityChangeCall::new(operation, scout()))
        .await;
    assert_eq!(again.token(), "done", "{again:?}");
    let _ = runtime.shutdown().await;
}

/// The rules of the rows about held changes: the host creates agents of
/// the profile `worker` at once, but `scout`, whose create a person
/// decides, and a person decides every archive and every removal.
fn held_policy() -> Arc<IdentityCreationPolicy> {
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {"rules": [
                {"change": ["create"], "requester": {"kind": "host"},
                 "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"}},
                {"change": ["create"], "requester": {"kind": "host"},
                 "target": {"identity": ["scout"]}, "outcome": approval},
                {"change": ["archive", "remove", "descriptive"], "requester": {"kind": "host"},
                 "target": {"profile": ["worker"]}, "outcome": approval},
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// The held decision of an outcome: its id.
fn decision_of(outcome: &IdentityOutcome) -> String {
    assert_eq!(outcome.token(), "pending_decision", "{outcome:?}");
    outcome.to_json()["decision_id"]
        .as_str()
        .expect("a decision id")
        .to_owned()
}

/// One request id holds one decision. While a create is held under an id,
/// another change under the same id never holds a second decision: a
/// change of an agent the host configures is refused `owner_read_only`
/// before the holder is asked, a change the rules would hold too is
/// `operation_reused`, and the operation still reads the one decision.
#[tokio::test(flavor = "multi_thread")]
async fn one_request_id_holds_one_decision_whatever_is_asked_under_it() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(
        held_policy(),
        IdentityFamilyOptions::new().with_host_hooks(Arc::new(NamingHooks))
    ));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let ask = |request: &'static str, change: IdentityChangeSpec| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            let operation =
                OperationId::for_request(&host.recorded(), request).expect("a request id");
            family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await
        }
    };
    let digest = |name: &'static str| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            match family
                .read(&mob, &host, IdentityRead::Get(GetAgent::new(name)))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest.clone(),
                other => panic!("a get answers {name}: {other:?}"),
            }
        }
    };

    let made = ask(
        "r-0",
        create_of(json!([{"name": "alpha", "profile": "worker"}])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let scout = || create_of(json!([{"name": "scout", "profile": "worker"}]));
    let decision = decision_of(&ask("r-1", scout()).await);

    // An archive of an agent the host configures, under the same id: the
    // owner's rule answers before anything is held.
    let configured = ask(
        "r-1",
        IdentityChangeSpec::Archive(agent_ref(HOST_A, &digest(HOST_A).await)),
    )
    .await;
    assert_eq!(
        refusal_of(&configured).0,
        "owner_read_only",
        "{configured:?}"
    );
    // A removal the rules would hold too, under the same id: it is not the
    // request the decision holds.
    let other = ask(
        "r-1",
        IdentityChangeSpec::Remove(agent_ref("alpha", &digest("alpha").await)),
    )
    .await;
    assert_eq!(refusal_of(&other).0, "operation_reused", "{other:?}");
    // An update the rules would hold too, under the same id.
    let update: IdentityChangeSpec = IdentityChangeSpec::Update(
        serde_json::from_value(json!({
            "name": "alpha", "expected_spec_digest": digest("alpha").await.as_str(),
            "set": {"display_name": "Alpha"},
        }))
        .expect("an update as a surface writes it"),
    );
    let updated = ask("r-1", update).await;
    assert_eq!(refusal_of(&updated).0, "operation_reused", "{updated:?}");
    // A create the host's own check refuses, under the same id: the check
    // is not passed by, and nothing is held for it.
    let forbidden = ask(
        "r-1",
        create_of(json!([{"name": "forbidden", "profile": "worker"}])),
    )
    .await;
    assert_eq!(
        refusal_of(&forbidden).0,
        "validation_refused",
        "{forbidden:?}"
    );
    // A change of an agent the host configures under a fresh id, which the
    // rules would hold: refused, and nothing is held.
    let fresh = ask(
        "r-2",
        IdentityChangeSpec::Archive(agent_ref(HOST_A, &digest(HOST_A).await)),
    )
    .await;
    assert_eq!(refusal_of(&fresh).0, "owner_read_only", "{fresh:?}");
    let unheld = family
        .read(
            &mob,
            &host,
            IdentityRead::Operation(
                OperationId::for_request(&host.recorded(), "r-2").expect("a request id"),
            ),
        )
        .await;
    assert!(
        matches!(
            unheld,
            Ok(IdentityReadAnswer::Operation(OperationState::Unknown))
        ),
        "nothing is held for a refused change: {unheld:?}"
    );
    // Another create under the same id.
    let reused = ask(
        "r-1",
        create_of(json!([{"name": "other", "profile": "worker"}])),
    )
    .await;
    assert_eq!(refusal_of(&reused).0, "operation_reused", "{reused:?}");

    assert_eq!(
        decision_of(&ask("r-1", scout()).await),
        decision,
        "the one decision still holds the operation"
    );
    let _ = runtime.shutdown().await;
}

/// The decision the operation `operation` reads as held, as the host reads
/// it: the id of its decision.
async fn decision_read(
    family: &Arc<dyn IdentityFamily>,
    mob: &meerkat_mob::MobHandle,
    host: &ChangeRequester,
    operation: &OperationId,
) -> String {
    match family
        .read(mob, host, IdentityRead::Operation(operation.clone()))
        .await
    {
        Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome))) => {
            decision_of(&outcome)
        }
        other => panic!("the operation reads its held decision: {other:?}"),
    }
}

/// End the launch `runtime` so that the next launch can reopen its state
/// directory in this process: the teardown is read settled, and the wait is
/// for this lifetime's execution custody.
async fn ended_for_a_reopen(runtime: UnifiedRuntime, state: &Path) {
    let report = runtime.shutdown().await;
    custody_wait::teardown_settled(&report);
    drop(runtime);
    custody_wait::predecessor_custody_released(state).await;
}

/// A held change asked again answers its decision, also when the launch's
/// policy now denies it. A create is held; the next launch has a policy
/// with no rule, which denies every create. The same request under the
/// same id is the held request: it answers `pending_decision` with the
/// decision it was held under, as the operation's read does, and not the
/// refusal a new request gets. What the policy says now is asked when the
/// decision is carried out, never when the held request is asked again.
/// The same create under a fresh id is a new request, and is denied.
///
/// RED before a request under a held operation answered the held state.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_change_asked_again_under_a_policy_that_now_denies_it_answers_its_decision() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "held-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "worker"}]);

    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let held = asked_create(
        &runtime.identity_family().expect("the family"),
        &runtime.mob_handle(),
        &host,
        "held-1",
        scout(),
    )
    .await;
    let decision_id = decision_of(&held);
    ended_for_a_reopen(runtime, temp.path()).await;

    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    let denies = IdentityCreationPolicy::parse(&json!({"enabled": true}))
        .expect("the policy parses")
        .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(denies), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();

    let fresh = asked_create(&family, &mob, &host, "fresh-1", scout()).await;
    assert_eq!(
        refusal_of(&fresh).0,
        "change_denied",
        "the policy of this launch denies the create as a new request: {fresh:?}"
    );
    assert_eq!(
        decision_read(&family, &mob, &host, &operation).await,
        decision_id,
        "the operation still reads its held decision"
    );
    let again = asked_create(&family, &mob, &host, "held-1", scout()).await;
    assert_eq!(
        again.token(),
        "pending_decision",
        "the held request asked again answers its decision, not a new request's refusal: \
         {again:?}"
    );
    assert_eq!(decision_of(&again), decision_id, "{again:?}");
    assert!(
        family
            .read(&mob, &host, IdentityRead::Get(GetAgent::new("scout")))
            .await
            .is_err(),
        "nothing was created"
    );
    let _ = runtime.shutdown().await;
}

/// [`in_process_definition`], with or without the profile `courier`.
fn definition_with_courier(mob_id: &str, courier: bool) -> MobDefinition {
    let mut definition = in_process_definition(mob_id);
    if courier {
        let worker = definition
            .profiles
            .get(&ProfileName::from("worker"))
            .expect("the definition has the profile worker")
            .clone();
        definition
            .profiles
            .insert(ProfileName::from("courier"), worker);
    }
    definition
}

/// A held change asked again answers its decision, also when the mob's
/// definition no longer has the profile it names. A create of an agent of
/// the profile `courier` is held; the host then declares a definition
/// without that profile and starts again. The same request under the same
/// id answers `pending_decision` with the decision it was held under, as
/// the operation's read does, and not `profile_unknown`. The same create
/// under a fresh id is a new request, and is refused `profile_unknown`.
///
/// RED before a request under a held operation answered the held state.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_change_asked_again_after_its_profile_left_the_definition_answers_its_decision() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "held-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "courier"}]);

    let (runtime, _asked, _fail_next_session) = launch_defined(
        temp.path(),
        definition_with_courier(&mob_id, true),
        false,
        true,
        Arc::new(InProcessRoster),
    )
    .await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let held = asked_create(
        &runtime.identity_family().expect("the family"),
        &runtime.mob_handle(),
        &host,
        "held-1",
        scout(),
    )
    .await;
    let decision_id = decision_of(&held);
    ended_for_a_reopen(runtime, temp.path()).await;

    // The edited definition is declared as the stored one's successor: a
    // persistent mob pins its definition, and a start that carries an
    // undeclared edit is refused as divergent.
    let without = definition_with_courier(&mob_id, false);
    {
        let storage = meerkat_mob::MobStorage::persistent(temp.path().join("event_log.sqlite3"))
            .expect("open the mob store");
        meerkat_meta::spec_update_ceremony::declare_spec_update(&storage, &mob_id, &without, 1)
            .await
            .expect("declare the definition without the profile");
    }
    let (runtime, _asked, _fail_next_session) =
        launch_defined(temp.path(), without, false, true, Arc::new(InProcessRoster)).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();

    let fresh = asked_create(&family, &mob, &host, "fresh-1", scout()).await;
    assert_eq!(
        refusal_of(&fresh).0,
        "profile_unknown",
        "the definition of this launch has no such profile for a new request: {fresh:?}"
    );
    assert_eq!(
        decision_read(&family, &mob, &host, &operation).await,
        decision_id,
        "the operation still reads its held decision"
    );
    let again = asked_create(&family, &mob, &host, "held-1", scout()).await;
    assert_eq!(
        again.token(),
        "pending_decision",
        "the held request asked again answers its decision, not a new request's refusal: \
         {again:?}"
    );
    assert_eq!(decision_of(&again), decision_id, "{again:?}");
    let _ = runtime.shutdown().await;
}

/// The host's own check, which a row turns against every request.
#[derive(Default)]
struct TurningHooks {
    refuses: AtomicBool,
}

impl IdentityHostHooks for TurningHooks {
    fn validate(&self, _request: &IdentityRequest) -> Result<(), ValidationRefusal> {
        if self.refuses.load(Ordering::Acquire) {
            return Err(ValidationRefusal::new("the host takes no change now"));
        }
        Ok(())
    }

    fn consequences(
        &self,
        _request: &IdentityRequest,
    ) -> Result<Vec<ConsequenceLine>, HookRefusal> {
        Ok(Vec::new())
    }
}

/// A held change asked again answers its decision, also when the host's own
/// check has turned against it since. The held request is compared before
/// the check is asked again: it answers `pending_decision` with the
/// decision it was held under. Another request under the same id is still
/// answered by the check (`validation_refused`), as a request under a fresh
/// id is: the check is not passed by for a request the decision does not
/// hold.
///
/// RED before the held request was compared ahead of the host's check.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_change_asked_again_after_the_hosts_check_turned_against_it_answers_its_decision() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let hooks = Arc::new(TurningHooks::default());
    assert!(
        runtime.attach_identity_policy(
            held_policy(),
            IdentityFamilyOptions::new()
                .with_host_hooks(Arc::clone(&hooks) as Arc<dyn IdentityHostHooks>)
        )
    );
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let scout = || json!([{"name": "scout", "profile": "worker"}]);

    let decision_id = decision_of(&asked_create(&family, &mob, &host, "r-1", scout()).await);
    hooks.refuses.store(true, Ordering::Release);

    let fresh = asked_create(&family, &mob, &host, "r-2", scout()).await;
    assert_eq!(
        refusal_of(&fresh).0,
        "validation_refused",
        "the host's check refuses the create as a new request: {fresh:?}"
    );
    let other = asked_create(
        &family,
        &mob,
        &host,
        "r-1",
        json!([{"name": "other", "profile": "worker"}]),
    )
    .await;
    assert_eq!(
        refusal_of(&other).0,
        "validation_refused",
        "another request under the held id is answered by the check: {other:?}"
    );
    let again = asked_create(&family, &mob, &host, "r-1", scout()).await;
    assert_eq!(
        again.token(),
        "pending_decision",
        "the held request asked again answers its decision, not the check's refusal: {again:?}"
    );
    assert_eq!(decision_of(&again), decision_id, "{again:?}");
    let _ = runtime.shutdown().await;
}

/// What the answer above costs. A request that the judgment refuses has no
/// normalized form, so it cannot be compared with the request a decision
/// holds; all that can be told of it is its change kind and the agents it
/// names. Under an operation a decision holds, a request of the held
/// change's kind that names the held change's agents and cannot be judged
/// answers the decision as it stands: here another create of `scout`, of a
/// profile the mob does not define, under the id of the held create of
/// `scout` reads that create's `pending_decision` and not
/// `profile_unknown`. Nothing is held or written for it: the operation
/// reads its one decision and no agent was created. Under a fresh id the
/// same request is refused `profile_unknown`.
///
/// RED before a request under a held operation answered the held state.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_the_held_kind_and_agents_that_cannot_be_judged_reads_the_held_decision() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "r-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "worker"}]);
    let unjudged = || json!([{"name": "scout", "profile": "no-such-profile"}]);

    let decision_id = decision_of(&asked_create(&family, &mob, &host, "r-1", scout()).await);
    let fresh = asked_create(&family, &mob, &host, "r-2", unjudged()).await;
    assert_eq!(refusal_of(&fresh).0, "profile_unknown", "{fresh:?}");

    let other = asked_create(&family, &mob, &host, "r-1", unjudged()).await;
    assert_eq!(
        other.token(),
        "pending_decision",
        "a request of the held kind and agents that the judgment refuses reads the held \
         decision: {other:?}"
    );
    assert_eq!(decision_of(&other), decision_id, "{other:?}");
    assert_eq!(
        decision_read(&family, &mob, &host, &operation).await,
        decision_id,
        "the operation reads its one decision"
    );
    assert!(
        family
            .read(&mob, &host, IdentityRead::Get(GetAgent::new("scout")))
            .await
            .is_err(),
        "nothing was created for either request"
    );
    let _ = runtime.shutdown().await;
}

/// A request that the judgment refuses, under an operation a decision
/// holds, is not answered the held decision when what it asks already
/// shows it is another request: another change kind, or other agents. It
/// is `operation_reused`, as any other request under the id is. Under the
/// id of a held create of `scout`: a create of another agent that cannot
/// be judged, an archive of an agent with a digest that is no longer its
/// spec's, and an archive of a name no agent holds. Each is refused by its
/// own cause under a fresh id (`profile_unknown`, `stale_spec`,
/// `identity_unknown`). The held request still answers its decision.
///
/// RED before the held state was answered only to a request of the held
/// change's kind and agents: all three read the held create's
/// `pending_decision` (the last two also before any of this, when
/// `stale_spec` and `identity_unknown` answered the held state to any
/// request under the id).
#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_another_kind_or_other_agents_that_cannot_be_judged_is_operation_reused() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "r-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "worker"}]);
    let digest_of = |name: &'static str| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            match family
                .read(&mob, &host, IdentityRead::Get(GetAgent::new(name)))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest.clone(),
                other => panic!("a get answers {name}: {other:?}"),
            }
        }
    };

    let made = asked_create(
        &family,
        &mob,
        &host,
        "r-0",
        json!([{"name": "alpha", "profile": "worker"}]),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let decision_id = decision_of(&asked_create(&family, &mob, &host, "r-1", scout()).await);
    // A digest that is a spec's, and not the spec of the agent it is sent
    // for: the configured agent's, sent for the created one.
    let stale = digest_of(HOST_A).await;
    assert_ne!(stale, digest_of("alpha").await, "the two specs differ");

    let mut wrong = Vec::new();
    for (what, cause, change) in [
        (
            "a create of another agent that cannot be judged",
            "profile_unknown",
            create_of(json!([{"name": "other", "profile": "no-such-profile"}])),
        ),
        (
            "an archive of an agent with a stale digest",
            "stale_spec",
            IdentityChangeSpec::Archive(agent_ref("alpha", &stale)),
        ),
        (
            "an archive of a name no agent holds",
            "identity_unknown",
            IdentityChangeSpec::Archive(agent_ref("nobody", &stale)),
        ),
    ] {
        let fresh = family
            .change(
                &mob,
                &host,
                IdentityChangeCall::new(
                    OperationId::for_request(&host.recorded(), &format!("fresh-{cause}"))
                        .expect("a request id"),
                    change.clone(),
                ),
            )
            .await;
        match fresh.refusal() {
            Some(refusal) if refusal.kind_token() == cause => {}
            _ => wrong.push(format!(
                "{what}, under a fresh id, answers {} and not {cause}",
                fresh.to_json()
            )),
        }
        let under = family
            .change(
                &mob,
                &host,
                IdentityChangeCall::new(operation.clone(), change),
            )
            .await;
        match under.refusal() {
            Some(refusal) if refusal.kind_token() == "operation_reused" => {}
            _ => wrong.push(format!(
                "{what}, under the held id, answers {}",
                under.to_json()
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(
        decision_of(&asked_create(&family, &mob, &host, "r-1", scout()).await),
        decision_id,
        "the held request still answers its decision"
    );
    let _ = runtime.shutdown().await;
}

/// A decision that ended is the answer of its operation for good, whatever
/// is asked under it: the held request, another request the host's own
/// check refuses, a change of an agent the host configures, and a request
/// that cannot be judged all answer how the decision ended
/// (`decision_closed`), and none of them the refusal a new request gets.
///
/// RED before the held state answered ahead of the owner's rule, the
/// host's check and the judgment's refusals: the three other requests were
/// answered `validation_refused`, `owner_read_only` and `profile_unknown`.
#[tokio::test(flavor = "multi_thread")]
async fn under_an_ended_decision_every_request_answers_how_it_ended() {
    use meerkat_meta::identity_creation::WithdrawRequest;

    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(
        held_policy(),
        IdentityFamilyOptions::new().with_host_hooks(Arc::new(NamingHooks))
    ));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "r-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "worker"}]);

    let held = asked_create(&family, &mob, &host, "r-1", scout()).await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    // Of the host, its operator withdraws a held change.
    family
        .withdraw(
            &mob,
            &ChangeRequester::host_operator("ops"),
            WithdrawRequest::new(operation.clone()),
        )
        .await
        .expect("the host's operator withdraws the held create");

    let configured = match family
        .read(&mob, &host, IdentityRead::Get(GetAgent::new(HOST_A)))
        .await
    {
        Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest.clone(),
        other => panic!("a get answers {HOST_A}: {other:?}"),
    };
    let mut wrong = Vec::new();
    for (what, change) in [
        ("the held request", create_of(scout())),
        (
            "a create the host's check refuses",
            create_of(json!([{"name": "forbidden", "profile": "worker"}])),
        ),
        (
            "an archive of an agent the host configures",
            IdentityChangeSpec::Archive(agent_ref(HOST_A, &configured)),
        ),
        (
            "a create that cannot be judged",
            create_of(json!([{"name": "other", "profile": "no-such-profile"}])),
        ),
    ] {
        let answer = family
            .change(
                &mob,
                &host,
                IdentityChangeCall::new(operation.clone(), change),
            )
            .await;
        match answer.refusal() {
            Some(refusal) if refusal.kind_token() == "decision_closed" => {}
            _ => wrong.push(format!("{what} answers {}", answer.to_json())),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let _ = runtime.shutdown().await;
}

/// [`held_policy`]'s creates, under the peer rules `peers`.
fn held_policy_giving_peers(peers: Value) -> Arc<IdentityCreationPolicy> {
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": peers,
            "approval": {"rules": [
                {"change": ["create"], "requester": {"kind": "host"},
                 "target": {"identity": ["scout"]}, "outcome": approval},
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// NOT CURED, and pinned as it is: a held request asked again that still
/// normalizes, but to another normalized form than the one the decision
/// holds, is refused `operation_reused`, while the operation still reads
/// its decision. A normalized request states what the rules gave it (here
/// the rule each peer is given under), and the held request is compared by
/// the digest of that form. A create with a peer is held while the peer
/// rules' default gives the peer; the next launch's policy gives the same
/// peer under a named rule. The same request under the same id normalizes,
/// its form names the other rule, and it is taken for another request.
/// Telling it apart would take an identity of the request as it was sent,
/// kept with the decision; the held body has none.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_change_asked_again_that_normalizes_to_another_form_is_operation_reused() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "held-1").expect("a request id");
    let scout = || json!([{"name": "scout", "profile": "worker", "peers": [HOST_A]}]);

    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    assert!(runtime.attach_identity_policy(
        held_policy_giving_peers(json!({"default": "allow"})),
        IdentityFamilyOptions::new()
    ));
    let held = asked_create(
        &runtime.identity_family().expect("the family"),
        &runtime.mob_handle(),
        &host,
        "held-1",
        scout(),
    )
    .await;
    let decision_id = decision_of(&held);
    ended_for_a_reopen(runtime, temp.path()).await;

    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    assert!(runtime.attach_identity_policy(
        held_policy_giving_peers(json!({
            "rules": [{"id": "workers", "target": {"profile": ["worker"]}, "outcome": "allow"}],
            "default": "allow",
        })),
        IdentityFamilyOptions::new()
    ));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();

    let again = asked_create(&family, &mob, &host, "held-1", scout()).await;
    assert_eq!(
        refusal_of(&again).0,
        "operation_reused",
        "the same request, normalized to another form, is taken for another: {again:?}"
    );
    assert_eq!(
        decision_read(&family, &mob, &host, &operation).await,
        decision_id,
        "the operation still reads its held decision"
    );
    let _ = runtime.shutdown().await;
}

/// A person's approval is evidence, never authority over the launch's
/// policy. A create is held and approved; the launch that carries it out
/// has a policy that denies creates: nothing is created, the decision ends
/// refused, and the operation's read says the change was denied.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_change_the_launchs_policy_now_denies_is_not_carried_out() {
    use meerkat_core::approval::decision::{
        ApproverId, DecisionId, DecisionReference, PresentationAudience, PresentationRecord,
    };

    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("ops");
    let operation = OperationId::for_request(&host.recorded(), "held-1").expect("a request id");
    let scout = || create_of(json!([{"name": "scout", "profile": "worker"}]));

    // The first launch holds the create.
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let held = runtime
        .identity_family()
        .expect("the family")
        .change(
            &runtime.mob_handle(),
            &host,
            IdentityChangeCall::new(operation.clone(), scout()),
        )
        .await;
    let decision_id = decision_of(&held);
    let report = runtime.shutdown().await;
    // The next launch reopens this state directory in this process
    // (`support/custody_wait.rs`): a teardown that did not settle fails the
    // row here, and the launch waits for this lifetime's execution custody.
    custody_wait::teardown_settled(&report);
    drop(runtime);
    custody_wait::predecessor_custody_released(temp.path()).await;

    // A launch without an identity policy carries nothing out: the person
    // the approver map names approves the decision there.
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    let owner = runtime.durable_decisions().owner().clone();
    let row = owner
        .get(&DecisionId::new(decision_id.as_str()).expect("a decision id"))
        .expect("the decision is read");
    owner
        .present(
            &row.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: ApproverId::new(APPROVERS).expect("approver"),
                },
                &row.descriptor.rendering,
                None,
                DecisionReference::new("chat:owners").expect("channel"),
                DecisionReference::new(format!("message-{}", now_ms())).expect("message"),
                now_ms(),
            ),
        )
        .expect("present");
    struct NoNotices;
    #[async_trait]
    impl meerkat_meta::DecisionNoticeSink for NoNotices {
        async fn deliver(&self, _line: String) -> bool {
            true
        }
    }
    let connection = meerkat_meta::StdioDecisionConnection::new(
        runtime.durable_decisions().realm(),
        Arc::new(NoNotices) as Arc<dyn meerkat_meta::DecisionNoticeSink>,
    );
    let line =
        json!({"jsonrpc": "2.0", "id": "decide", "method": "meta/decisions/decide", "params": {
            "decision_id": decision_id,
            "approve": true,
            "presented_digest": row.descriptor.subject_digest.to_string(),
            "attestation": {
                "ingress": "chat",
                "subject": OWNER,
                "scope": "chat-session-1",
                "event_ref": format!("chat:event:{decision_id}"),
                "observed_at_ms": now_ms(),
            },
        }})
        .to_string();
    let answer: Value = serde_json::from_str(
        &connection
            .handle_line(&runtime, &line)
            .await
            .expect("a decision method answers"),
    )
    .expect("answer JSON");
    assert!(answer["error"].is_null(), "{answer:#}");
    let report = runtime.shutdown().await;
    // The next launch reopens this state directory in this process: the
    // teardown is read settled, and the launch waits for the custody.
    custody_wait::teardown_settled(&report);
    drop((runtime, owner, connection));
    custody_wait::predecessor_custody_released(temp.path()).await;

    // The launch that carries it out has a policy with no rule: it denies
    // every create.
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, true).await;
    let denies = IdentityCreationPolicy::parse(&json!({"enabled": true}))
        .expect("the policy parses")
        .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(denies), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let deadline = std::time::Instant::now() + TURN_BOUND;
    let ended = loop {
        match family
            .read(&mob, &host, IdentityRead::Operation(operation.clone()))
            .await
        {
            Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome)))
                if outcome.token() != "pending_decision" =>
            {
                break outcome;
            }
            Ok(_) => {}
            Err(refusal) => panic!("the operation is read: {refusal}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the approved create was neither carried out nor refused"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(ended.token(), "refused", "{ended:?}");
    let said = ended.to_json().to_string();
    assert!(said.contains("change_denied"), "the read says why: {said}");
    let created = family
        .read(&mob, &host, IdentityRead::Get(GetAgent::new("scout")))
        .await;
    assert!(created.is_err(), "nothing was created: {created:?}");
    let _ = runtime.shutdown().await;
}

/// The rules of the rows about a held create and a taken name: the host on
/// the surface `seed` makes every change of an agent of the profile
/// `worker` at once, and a person decides every create the host asks for
/// on the surface `ops`.
fn taken_name_policy() -> Arc<IdentityCreationPolicy> {
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {"rules": [
                {"change": ["create", "archive", "remove"],
                 "requester": {"kind": "host", "surface": "seed"},
                 "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"}},
                {"change": ["create"], "requester": {"kind": "host", "surface": "ops"},
                 "target": {"profile": ["worker"]},
                 "outcome": {"kind": "require_approval", "approver": {"id": APPROVERS}}},
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A create under a taken name is refused `name_taken` when it is asked
/// for, whatever the rules say of the create: nothing is held, and nobody
/// is asked to decide a create that cannot be carried out. The plan of the
/// same create is refused the same way. A name is taken by an agent the
/// host's roster declares, by an agent created earlier and by a removed
/// agent's name. Every name is asked before the row judges any.
#[tokio::test(flavor = "multi_thread")]
async fn a_create_under_a_taken_name_is_refused_before_a_person_is_asked() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(taken_name_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let mob = rig.runtime.mob_handle();
    let seed = ChangeRequester::host("seed");
    let host = ChangeRequester::host("ops");
    let create = |name: &str| create_of(json!([{"name": name, "profile": "worker"}]));

    // An agent created earlier, and a removed agent's name.
    for (request_id, name) in [("s-1", "earlier"), ("s-2", "former")] {
        let made = rig.change(&seed, request_id, create(name)).await;
        assert_eq!(made.token(), "done", "{made:?}");
    }
    let archived = rig
        .change(
            &seed,
            "s-3",
            IdentityChangeSpec::Archive(agent_ref("former", &rig.digest("former").await)),
        )
        .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    let removed = rig
        .change(
            &seed,
            "s-4",
            IdentityChangeSpec::Remove(agent_ref("former", &rig.digest("former").await)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");

    // A free name is held for its person: the rules hold every create
    // asked for on this surface.
    let free = rig.change(&host, "free-1", create("fresh")).await;
    assert_eq!(free.token(), "pending_decision", "{free:?}");

    let mut wrong = Vec::new();
    for (request_id, name, holder) in [
        ("taken-1", HOST_A, "identity"),
        ("taken-2", "earlier", "identity"),
        ("taken-3", "former", "removed"),
    ] {
        let operation_id =
            OperationId::for_request(&host.recorded(), request_id).expect("a request id");
        let planned = rig
            .family()
            .read(
                &mob,
                &host,
                IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                    operation_id,
                    create(name),
                ))),
            )
            .await;
        match planned {
            Err(refusal) if refusal.kind_token() == "name_taken" => {}
            Err(refusal) => wrong.push(format!("the plan under {name} is refused {refusal}")),
            Ok(IdentityReadAnswer::Plan(plan)) => wrong.push(format!(
                "the plan under {name} answers the outcome {}",
                serde_json::to_value(&*plan).expect("a plan as a surface writes it")["outcome"]
            )),
            Ok(other) => wrong.push(format!("the plan under {name} answers {other:?}")),
        }
        let outcome = rig.change(&host, request_id, create(name)).await;
        match outcome.refusal() {
            Some(refusal) => {
                let data = refusal.to_data();
                let said = json!({"kind": data["kind"], "by": data["by"], "field": refusal.field});
                let expected =
                    json!({"kind": "name_taken", "by": holder, "field": "agents[0].name"});
                if said != expected {
                    wrong.push(format!("the create under {name} is refused {said}"));
                }
            }
            None => wrong.push(format!(
                "the create under {name} answers {}",
                outcome.to_json()
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    rig.shutdown().await;
}

/// What a refused create, or the refused plan of one, says of a taken
/// name: the kind, the holder and the field.
fn taken_as(refusal: &meerkat_meta::identity_creation::IdentityRefusal) -> Value {
    let data = refusal.to_data();
    json!({"kind": data["kind"], "by": data["by"], "field": refusal.field})
}

/// The plan of the create of `agents` as `requester` asks `family` for it:
/// the plan as a surface writes it, or what the refusal says of a taken
/// name.
async fn planned_create(
    family: &Arc<dyn IdentityFamily>,
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
    request_id: &str,
    agents: Value,
) -> Result<Value, Value> {
    let operation_id =
        OperationId::for_request(&requester.recorded(), request_id).expect("a request id");
    match family
        .read(
            mob,
            requester,
            IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                operation_id,
                create_of(agents),
            ))),
        )
        .await
    {
        Ok(IdentityReadAnswer::Plan(plan)) => {
            Ok(serde_json::to_value(&*plan).expect("a plan as a surface writes it"))
        }
        Ok(other) => panic!("a plan answers a plan: {other:?}"),
        Err(refusal) => Err(taken_as(&refusal)),
    }
}

/// The create of `agents` as `requester` asks `family` for it.
async fn asked_create(
    family: &Arc<dyn IdentityFamily>,
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
    request_id: &str,
    agents: Value,
) -> IdentityOutcome {
    let operation_id =
        OperationId::for_request(&requester.recorded(), request_id).expect("a request id");
    family
        .change(
            mob,
            requester,
            IdentityChangeCall::new(operation_id, create_of(agents)),
        )
        .await
}

/// A launch under [`taken_name_policy`] with every kind of taken name: an
/// agent created earlier (`earlier`), an agent the host's roster declares
/// ([`HOST_A`]), an archived agent (`shelved`), a removed agent's name
/// (`former`) and a worker member (`temp`).
async fn taken_names_rig(state: &Path) -> Rig {
    let (runtime, asked, fail_next_session) =
        launch_with(state, &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(taken_name_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let seed = ChangeRequester::host("seed");
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);
    for (request_id, name) in [("s-1", "earlier"), ("s-2", "shelved"), ("s-3", "former")] {
        let made = rig.change(&seed, request_id, create_of(one(name))).await;
        assert_eq!(made.token(), "done", "{made:?}");
    }
    for (request_id, name) in [("s-4", "shelved"), ("s-5", "former")] {
        let archived = rig
            .change(
                &seed,
                request_id,
                IdentityChangeSpec::Archive(agent_ref(name, &rig.digest(name).await)),
            )
            .await;
        assert_eq!(archived.token(), "done", "{archived:?}");
    }
    let removed = rig
        .change(
            &seed,
            "s-6",
            IdentityChangeSpec::Remove(agent_ref("former", &rig.digest("former").await)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");
    Box::pin(rig.runtime.mob_handle().spawn_spec(SpawnMemberSpec::new(
        "worker",
        meerkat_mob::AgentIdentity::from("temp"),
    )))
    .await
    .expect("a worker member is spawned");
    rig
}

/// A plan without what names its request: its digests, and the name
/// `name` wherever it stands.
fn plan_under(mut plan: Value, name: &str) -> Value {
    for digest in ["request_digest", "subject_digest"] {
        plan.as_object_mut().expect("a plan").remove(digest);
    }
    serde_json::from_str(&plan.to_string().replace(name, "NAME")).expect("a plan is JSON")
}

/// The plan of a create that the rules allow at once says what the rules
/// give the create, under a taken name as under a free one: the outcome
/// `allow` and the rendering. The create itself is then refused at its
/// commit. No plan of such a create reads what holds a name.
#[tokio::test(flavor = "multi_thread")]
async fn the_plan_of_a_create_the_rules_allow_is_the_same_plan_under_a_taken_name() {
    let temp = tempfile::tempdir().unwrap();
    let rig = taken_names_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig.family();
    let seed = ChangeRequester::host("seed");
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);
    let free = planned_create(&family, &mob, &seed, "p-free", one("nobody-yet"))
        .await
        .unwrap_or_else(|said| panic!("the plan under a free name: {said}"));
    assert_eq!(free["outcome"], json!("allow"), "{free:#}");
    let free = plan_under(free, "nobody-yet");

    let mut wrong = Vec::new();
    for name in ["earlier", HOST_A, "shelved", "former", "temp"] {
        match planned_create(&family, &mob, &seed, &format!("p-{name}"), one(name)).await {
            Ok(plan) if plan_under(plan.clone(), name) == free => {}
            Ok(plan) => wrong.push(format!("the plan under {name} answers {plan}")),
            Err(said) => wrong.push(format!("the plan under {name} is refused {said}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    rig.shutdown().await;
}

/// What a create answers, by its outcome and the names of its members.
fn answered_with(outcome: &IdentityOutcome) -> (Value, Vec<String>) {
    let answer = outcome.to_json();
    let mut members: Vec<String> = answer
        .as_object()
        .expect("an outcome")
        .keys()
        .cloned()
        .collect();
    members.sort_unstable();
    (answer["outcome"].clone(), members)
}

/// A create that waits for a person answers its decision when it is asked
/// again, also once its name was taken meanwhile: the same request under
/// the same id is the held request, and it is refused when it is carried
/// out, not when it is asked again.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_create_asked_again_after_its_name_was_taken_answers_its_decision() {
    let temp = tempfile::tempdir().unwrap();
    let rig = taken_names_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig.family();
    let seed = ChangeRequester::host("seed");
    let host = ChangeRequester::host("ops");
    let late = || json!([{"name": "late", "profile": "worker"}]);

    let held = asked_create(&family, &mob, &host, "late-1", late()).await;
    let decision_id = decision_of(&held);
    let made = rig.change(&seed, "s-late", create_of(late())).await;
    assert_eq!(made.token(), "done", "{made:?}");
    let again = asked_create(&family, &mob, &host, "late-1", late()).await;
    assert_eq!(
        decision_of(&again),
        decision_id,
        "the held request answers its decision: {again:?}"
    );
    rig.shutdown().await;
}

/// The host's own call for a person, which has no view of the mob, is
/// refused before the hold as the host is: under an agent, under a removed
/// agent's name and under a worker member, each with its holder. An agent
/// is refused under an archived agent it is shown as under any agent.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_no_view_for_a_person_and_an_agent_under_an_archived_agent_are_refused_before_the_hold()
 {
    let temp = tempfile::tempdir().unwrap();
    let rig = limited_sight_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig.family();
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);
    let person = ChangeRequester::human(person_key("person-4"));
    let agent = ChangeRequester::agent_recorded(PLANNER);

    let mut wrong = Vec::new();
    for (who, requester, name, holder) in [
        ("the person", &person, HOST_A, "identity"),
        ("the person", &person, "zz-shelved", "identity"),
        ("the person", &person, "zz-former", "removed"),
        ("the person", &person, "zz-temp", "worker"),
        ("the agent", &agent, "zz-shelved", "identity"),
    ] {
        let taken = json!({"kind": "name_taken", "by": holder, "field": "agents[0].name"});
        match planned_create(&family, &mob, requester, &format!("p-{name}"), one(name)).await {
            Err(said) if said == taken => {}
            Err(said) => wrong.push(format!("{who}: the plan under {name} is refused {said}")),
            Ok(plan) => wrong.push(format!(
                "{who}: the plan under {name} answers the outcome {}",
                plan["outcome"]
            )),
        }
        let held = asked_create(&family, &mob, requester, &format!("c-{name}"), one(name)).await;
        match held.refusal() {
            Some(refusal) if taken_as(refusal) == taken => {}
            _ => wrong.push(format!(
                "{who}: the create under {name} answers {}",
                held.to_json()
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    rig.shutdown().await;
}

/// A caller whose view shows an agent's name and not its record is
/// answered under that name exactly as under a name no agent holds: the
/// plan is the same plan and the create is held the same way.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_view_hides_an_agents_record_is_answered_under_its_name_as_under_a_free_name()
 {
    let temp = tempfile::tempdir().unwrap();
    let rig = limited_sight_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig
        .runtime
        .identity_family_seen_by(Arc::new(SeesNoRecordOf("worker")))
        .expect("the family as a caller that sees no record of the profile");
    let requester = ChangeRequester::human(person_key("person-5"));
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);

    let mut answers = Vec::new();
    for name in ["zz-nobody", HOST_A, "zz-shelved"] {
        let plan = planned_create(&family, &mob, &requester, &format!("p-{name}"), one(name))
            .await
            .unwrap_or_else(|said| panic!("the plan under {name}: {said}"));
        let held = asked_create(&family, &mob, &requester, &format!("c-{name}"), one(name)).await;
        assert_eq!(held.token(), "pending_decision", "{name}: {held:?}");
        answers.push((plan_under(plan, name), answered_with(&held)));
    }
    for (answer, holder) in answers[1..].iter().zip(["an agent", "an archived agent"]) {
        assert_eq!(answer, &answers[0], "under {holder} as under a free name");
    }
    rig.shutdown().await;
}

/// A taken name refused before the hold reads as the one refused when a
/// create is carried out. For a name held by an agent created earlier, by
/// an agent the host's roster declares, by an archived agent, by a removed
/// agent's name and by a worker member, a create the rules hold for a
/// person and its plan answer the kind, the holder and the field that a
/// create the rules allow at once is refused with at its commit.
#[tokio::test(flavor = "multi_thread")]
async fn a_taken_name_refused_before_the_hold_reads_as_the_one_refused_at_the_commit() {
    let temp = tempfile::tempdir().unwrap();
    let rig = taken_names_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig.family();
    let seed = ChangeRequester::host("seed");
    let host = ChangeRequester::host("ops");

    let mut wrong = Vec::new();
    for (tag, name, holder) in [
        ("earlier", "earlier", "identity"),
        ("roster", HOST_A, "identity"),
        ("archived", "shelved", "identity"),
        ("removed", "former", "removed"),
        ("worker", "temp", "worker"),
    ] {
        // The taken name is the second agent of the request, which names
        // its agents in name order: the field names it.
        let agents = json!([
            {"name": format!("aa-{tag}"), "profile": "worker"},
            {"name": name, "profile": "worker"},
        ]);
        let committed = rig
            .change(&seed, &format!("c-{tag}"), create_of(agents.clone()))
            .await;
        let at_the_commit = taken_as(
            committed
                .refusal()
                .unwrap_or_else(|| panic!("the allowed create under {name}: {committed:?}")),
        );
        assert_eq!(
            at_the_commit,
            json!({"kind": "name_taken", "by": holder, "field": "agents[1].name"}),
            "the allowed create under {name}"
        );
        let held = asked_create(&family, &mob, &host, &format!("h-{tag}"), agents.clone()).await;
        match held.refusal() {
            Some(refusal) if taken_as(refusal) == at_the_commit => {}
            _ => wrong.push(format!(
                "the held create under {name} answers {}",
                held.to_json()
            )),
        }
        match planned_create(&family, &mob, &host, &format!("p-{tag}"), agents).await {
            Err(said) if said == at_the_commit => {}
            Err(said) => wrong.push(format!("the plan under {name} is refused {said}")),
            Ok(plan) => wrong.push(format!(
                "the plan under {name} answers the outcome {}",
                plan["outcome"]
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    rig.shutdown().await;
}

/// The rules of the rows about a requester that is not shown every agent:
/// the host on the surface `seed` makes every change of an agent of the
/// profile `worker` at once, and a person decides every create of such an
/// agent that an agent of the profile `planner` or a person asks for.
fn limited_sight_policy() -> Arc<IdentityCreationPolicy> {
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "approval": {"rules": [
                {"change": ["create", "archive", "remove"],
                 "requester": {"kind": "host", "surface": "seed"},
                 "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"}},
                {"change": ["create"], "requester": {"kind": "agent", "profile": ["planner"]},
                 "target": {"profile": ["worker"]}, "outcome": approval},
                {"change": ["create"], "requester": {"kind": "human"},
                 "target": {"profile": ["worker"]}, "outcome": approval},
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// A launch over a roster with an agent private to a person, under
/// [`limited_sight_policy`], with an archived agent (`zz-shelved`), a
/// removed agent's name (`zz-former`), a worker member (`zz-temp`) and a
/// worker member private to a person (`zz-side`).
async fn limited_sight_rig(state: &Path) -> Rig {
    let (runtime, asked, fail_next_session) = launch_roster(
        state,
        &fresh_mob_id(),
        false,
        true,
        Arc::new(RosterWithPrivate {
            first_message: false,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(limited_sight_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let seed = ChangeRequester::host("seed");
    let made = rig
        .change(
            &seed,
            "s-1",
            create_of(json!([{"name": "zz-former", "profile": "worker"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    for (request_id, remove) in [("s-2", false), ("s-3", true)] {
        let agent = agent_ref("zz-former", &rig.digest("zz-former").await);
        let change = if remove {
            IdentityChangeSpec::Remove(agent)
        } else {
            IdentityChangeSpec::Archive(agent)
        };
        let ended = rig.change(&seed, request_id, change).await;
        assert_eq!(ended.token(), "done", "{ended:?}");
    }
    let shelved = rig
        .change(
            &seed,
            "s-4",
            create_of(json!([{"name": "zz-shelved", "profile": "worker"}])),
        )
        .await;
    assert_eq!(shelved.token(), "done", "{shelved:?}");
    let shelved = rig
        .change(
            &seed,
            "s-5",
            IdentityChangeSpec::Archive(agent_ref("zz-shelved", &rig.digest("zz-shelved").await)),
        )
        .await;
    assert_eq!(shelved.token(), "done", "{shelved:?}");
    let mob = rig.runtime.mob_handle();
    Box::pin(mob.spawn_spec(SpawnMemberSpec::new(
        "worker",
        meerkat_mob::AgentIdentity::from("zz-temp"),
    )))
    .await
    .expect("a worker member is spawned");
    Box::pin(mob.spawn_spec(
        SpawnMemberSpec::new("worker", meerkat_mob::AgentIdentity::from("zz-side")).with_labels(
            BTreeMap::from([(PRIVATE_TO.to_owned(), "person-1".to_owned())]),
        ),
    ))
    .await
    .expect("a worker member private to a person is spawned");
    rig
}

/// The principal key of the person `id`: a change held for a decision
/// records the person who asked for it under such a key.
fn person_key(id: &str) -> String {
    meerkat_core::approval::decision::DecisionPrincipalKey::of(
        &PrincipalRef::in_domain(
            PrincipalKind::Human,
            id,
            meerkat_core::TrustDomainId::new("people.example").expect("a trust domain"),
        )
        .expect("a person"),
    )
    .expect("a principal key")
    .to_string()
}

/// The two requesters of the rows that are not shown every agent, each
/// with the family as its calls reach it: an agent, and a person whose
/// view of the mob shows two agents only.
fn of_limited_sight(rig: &Rig) -> [(&'static str, Arc<dyn IdentityFamily>, ChangeRequester); 2] {
    [
        (
            "an agent",
            rig.family(),
            ChangeRequester::agent_recorded(PLANNER),
        ),
        (
            "a person of limited sight",
            rig.runtime
                .identity_family_seen_by(Arc::new(SeesOnly(&[HOST_A, PLANNER])))
                .expect("the family as a caller that sees two agents"),
            ChangeRequester::human(person_key("person-2")),
        ),
    ]
}

/// A requester that is not shown every agent is answered under a name
/// whose holder it is not shown exactly as under a name no agent holds:
/// the plan answers the same plan and the create is held the same way,
/// whether an agent it is not shown, a removed agent's name, a worker
/// member or a worker member private to a person holds the name. Once a
/// person approved it, the create under the taken name is refused when it
/// is carried out, and its operation says so and names no holder.
#[tokio::test(flavor = "multi_thread")]
async fn a_requester_of_limited_sight_is_answered_under_a_name_it_is_not_shown_as_under_a_free_name()
 {
    let temp = tempfile::tempdir().unwrap();
    let rig = limited_sight_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);
    // A plan, without what names the request: its digests, and the name.
    let plan_of = |mut plan: Value, name: &str| {
        for digest in ["request_digest", "subject_digest"] {
            plan.as_object_mut().expect("a plan").remove(digest);
        }
        serde_json::from_str::<Value>(&plan.to_string().replace(name, "NAME"))
            .expect("a plan is JSON")
    };
    // What a held create answers, by its members.
    let members_of = |outcome: &IdentityOutcome| {
        let answer = outcome.to_json();
        let mut members: Vec<String> = answer
            .as_object()
            .expect("an outcome")
            .keys()
            .cloned()
            .collect();
        members.sort_unstable();
        (answer["outcome"].clone(), members)
    };

    let mut held_under_the_private_agent = None;
    for (index, (who, family, requester)) in of_limited_sight(&rig).into_iter().enumerate() {
        let free = format!("zz-nobody-{index}");
        let free_plan = planned_create(&family, &mob, &requester, "p-free", one(&free))
            .await
            .unwrap_or_else(|said| panic!("{who}: the plan under a free name: {said}"));
        assert_eq!(free_plan["outcome"], json!("require_approval"), "{who}");
        let free_plan = plan_of(free_plan, &free);
        let free_held = asked_create(&family, &mob, &requester, "c-free", one(&free)).await;
        assert_eq!(
            free_held.token(),
            "pending_decision",
            "{who}: {free_held:?}"
        );
        let free_held = members_of(&free_held);

        for name in ["confidant", "zz-former", "zz-temp", "zz-side"] {
            let plan = planned_create(&family, &mob, &requester, &format!("p-{name}"), one(name))
                .await
                .unwrap_or_else(|said| panic!("{who}: the plan under {name}: {said}"));
            assert_eq!(
                plan_of(plan, name),
                free_plan,
                "{who}: the plan under {name} is the plan under a free name"
            );
            let held =
                asked_create(&family, &mob, &requester, &format!("c-{name}"), one(name)).await;
            assert_eq!(
                members_of(&held),
                free_held,
                "{who}: the create under {name} is held as under a free name: {held:?}"
            );
            if name == "confidant" && index == 0 {
                held_under_the_private_agent = Some((requester.clone(), decision_of(&held)));
            }
        }
    }

    // Approved, the create under the taken name is refused when it is
    // carried out: the operation names the refusal and no holder.
    let (requester, decision_id) = held_under_the_private_agent.expect("the agent's held create");
    approve(&rig.runtime, &decision_id).await;
    let operation =
        OperationId::for_request(&requester.recorded(), "c-confidant").expect("a request id");
    let family = rig.family();
    let host = ChangeRequester::host("seed");
    let deadline = std::time::Instant::now() + TURN_BOUND;
    let ended = loop {
        match family
            .read(&mob, &host, IdentityRead::Operation(operation.clone()))
            .await
        {
            Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome)))
                if outcome.token() != "pending_decision" =>
            {
                break outcome;
            }
            Ok(_) => {}
            Err(refusal) => panic!("the operation is read: {refusal}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the approved create was neither carried out nor refused"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        ended.to_json(),
        json!({
            "outcome": "refused",
            "kind": "decision_closed",
            "state": "execution_refused",
            "retryable": false,
            "detail": "The approved change was refused when it was carried out (name_taken).",
        }),
        "{ended:?}"
    );
    rig.shutdown().await;
}

/// A caller's view of the mob that shows every agent and says so.
struct SeesEveryAgent;

impl PeerVisibility for SeesEveryAgent {
    fn sees(&self, _name: &str) -> bool {
        true
    }

    fn sees_every_agent(&self) -> bool {
        true
    }
}

/// A caller that has a view of the mob is answered under a name that no
/// agent holds, but a removed agent's name or a worker member does, exactly
/// as under a name nothing holds: the plan is the same plan and the create
/// is held the same way, for a worker member private to a person, for
/// another worker member and for a removed agent's name. A view decides
/// agents: it says nothing of those holders, even one that shows every
/// agent, so only the host's own call is refused such a name before the
/// hold.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_with_a_view_is_answered_under_a_name_no_agent_holds_as_under_a_free_name() {
    let temp = tempfile::tempdir().unwrap();
    let rig = limited_sight_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let family = rig
        .runtime
        .identity_family_seen_by(Arc::new(SeesEveryAgent))
        .expect("the family as a caller whose view shows every agent");
    let requester = ChangeRequester::human(person_key("person-3"));
    let one = |name: &str| json!([{"name": name, "profile": "worker"}]);
    let plan_of = |mut plan: Value, name: &str| {
        for digest in ["request_digest", "subject_digest"] {
            plan.as_object_mut().expect("a plan").remove(digest);
        }
        serde_json::from_str::<Value>(&plan.to_string().replace(name, "NAME"))
            .expect("a plan is JSON")
    };
    let members_of = |outcome: &IdentityOutcome| {
        let answer = outcome.to_json();
        let mut members: Vec<String> = answer
            .as_object()
            .expect("an outcome")
            .keys()
            .cloned()
            .collect();
        members.sort_unstable();
        (answer["outcome"].clone(), members)
    };

    let mut answers = Vec::new();
    for name in ["zz-nobody", "zz-side", "zz-temp", "zz-former"] {
        let plan = planned_create(&family, &mob, &requester, &format!("p-{name}"), one(name))
            .await
            .unwrap_or_else(|said| panic!("the plan under {name}: {said}"));
        let held = asked_create(&family, &mob, &requester, &format!("c-{name}"), one(name)).await;
        assert_eq!(held.token(), "pending_decision", "{name}: {held:?}");
        answers.push((plan_of(plan, name), members_of(&held)));
    }
    for (answer, holder) in answers[1..].iter().zip([
        "a worker member private to a person",
        "a worker member",
        "a removed agent's name",
    ]) {
        assert_eq!(answer, &answers[0], "under {holder} as under a free name");
    }
    rig.shutdown().await;
}

/// A requester that is not shown every agent is refused `name_taken`
/// before the hold under the name of an agent it is shown, and the plan of
/// that create is refused the same way: an agent, and a person whose view
/// of the mob shows the agent. The holder reads `identity`, as it does to
/// such a requester for every taken name.
#[tokio::test(flavor = "multi_thread")]
async fn a_requester_of_limited_sight_is_refused_before_the_hold_under_an_agent_it_is_shown() {
    let temp = tempfile::tempdir().unwrap();
    let rig = limited_sight_rig(temp.path()).await;
    let mob = rig.runtime.mob_handle();
    let agents = json!([{"name": HOST_A, "profile": "worker"}]);
    let taken = json!({"kind": "name_taken", "by": "identity", "field": "agents[0].name"});

    let mut wrong = Vec::new();
    for (who, family, requester) in of_limited_sight(&rig) {
        match planned_create(&family, &mob, &requester, "p-shown", agents.clone()).await {
            Err(said) if said == taken => {}
            Err(said) => wrong.push(format!("{who}: the plan is refused {said}")),
            Ok(plan) => wrong.push(format!(
                "{who}: the plan answers the outcome {}",
                plan["outcome"]
            )),
        }
        let held = asked_create(&family, &mob, &requester, "c-shown", agents.clone()).await;
        match held.refusal() {
            Some(refusal) if taken_as(refusal) == taken => {}
            _ => wrong.push(format!("{who}: the create answers {}", held.to_json())),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    rig.shutdown().await;
}

/// A create a person approved whose name was taken after it was held is
/// refused when it is carried out, for good: what its operation reads
/// says the name is taken and does not tell its requester to ask again,
/// since the same create asked again is refused the same way.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_create_whose_name_was_taken_meanwhile_does_not_say_ask_again() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(taken_name_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let mob = rig.runtime.mob_handle();
    let seed = ChangeRequester::host("seed");
    let host = ChangeRequester::host("ops");
    let create = |name: &str| create_of(json!([{"name": name, "profile": "worker"}]));

    let held = rig.change(&host, "late-1", create("late")).await;
    let decision_id = decision_of(&held);
    let made = rig.change(&seed, "s-1", create("late")).await;
    assert_eq!(made.token(), "done", "{made:?}");
    approve(&rig.runtime, &decision_id).await;

    let operation = OperationId::for_request(&host.recorded(), "late-1").expect("a request id");
    let family = rig.family();
    let deadline = std::time::Instant::now() + TURN_BOUND;
    let ended = loop {
        match family
            .read(&mob, &host, IdentityRead::Operation(operation.clone()))
            .await
        {
            Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome)))
                if outcome.token() != "pending_decision" =>
            {
                break outcome;
            }
            Ok(_) => {}
            Err(refusal) => panic!("the operation is read: {refusal}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the approved create was neither carried out nor refused"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(ended.token(), "refused", "{ended:?}");
    let said = ended.to_json().to_string();
    assert!(said.contains("name_taken"), "the read says why: {said}");
    assert!(
        !said.contains("ask again"),
        "a refusal that stands does not say to ask again: {said}"
    );
    rig.shutdown().await;
}

/// The issuer the Console's sign-in fixture trusts.
const ISSUER: &str = "https://trusted.meta.localhost";

/// The gateway's runtime composition on `state` under the access rules
/// `access` (TOML), with its Console, which asks for sign-in.
async fn console_under(state: &Path, access: &str) -> (UnifiedRuntime, axum::Router) {
    let (asked_tx, _asked) = tokio::sync::mpsc::unbounded_channel();
    let config: meerkat_meta::AccessControlConfig = toml::from_str(access).expect("access TOML");
    let builder = UnifiedRuntimeBuilder::default()
        .definition(in_process_definition(&fresh_mob_id()))
        .persistent_state(state)
        .continuity_from_state_dir(state)
        .await
        .expect("open the state-dir identity substrate")
        .roster_provider(Arc::new(InProcessRoster))
        .identity_runtime_instance_id("meta-identity-methods-console")
        .access_controller(meerkat_meta::AccessController::new(config).expect("controller"))
        .default_llm_client(Arc::new(RecordingClient { asked: asked_tx }));
    let runtime = Box::pin(builder.build())
        .await
        .expect("build the gateway-shaped UnifiedRuntime");
    let app = runtime.build_console_json_router(signed_console_decisions());
    (runtime, app)
}

/// One Console JSON-RPC call on `app`, signed in as `subject` when given.
async fn console_rpc(
    app: &axum::Router,
    subject: Option<&str>,
    method: &str,
    params: Value,
) -> Value {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(axum::http::header::CONTENT_TYPE, "application/json");
    if let Some(subject) = subject {
        let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        header.kid = Some("kid-current".to_string());
        let token = jsonwebtoken::encode(
            &header,
            &json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
                "exp": chrono::Utc::now().timestamp() + 300,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
        )
        .expect("signed fixture token");
        request = request.header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = request
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": "identity", "method": method, "params": params})
                .to_string(),
        ))
        .expect("rpc request");
    let response = tokio::time::timeout(TURN_BOUND, app.clone().oneshot(request))
        .await
        .expect("bounded rpc")
        .expect("rpc response");
    let body = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).unwrap_or_else(|_| panic!("rpc json for {method}"))
}

/// The result of a Console call that must answer one.
fn console_ok(answer: &Value) -> &Value {
    assert!(
        answer["error"].is_null(),
        "the call answers a result: {answer:#}"
    );
    &answer["result"]
}

/// The Console scopes the family to what its caller may see and do. A
/// caller that may view and change one agent: reads no peer it may not
/// view; plans a change only as it could make it, an agent it may not view
/// answering as a name no agent holds; names no peer it may not view;
/// reads only its own operations by id, while an administrator reads any;
/// states neither `proposer` nor `source_evidence`; and holds the mob's
/// changes only with `runtime.admin`.
#[tokio::test(flavor = "multi_thread")]
async fn the_console_scopes_the_family_to_what_its_caller_may_see_and_do() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]

[[rules]]
id = "not-beta"
effect = "deny"
actions = ["agent.view", "agent.identity.manage", "agent.identity.remove"]
agents = ["beta"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "peers": {"default": "allow"},
        "approval": {"rules": [{
            "change": ["create", "descriptive", "peers", "archive", "remove"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));

    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [
            {"name": "alpha", "profile": "worker", "peers": ["beta"]},
            {"name": "beta", "profile": "worker"},
        ]}),
    )
    .await;
    let made = console_ok(&made).clone();
    assert_eq!(made["outcome"], json!("done"), "{made:#}");
    let roots_operation = made["operation_id"]
        .as_str()
        .expect("an operation id")
        .to_owned();
    let get = |subject: &'static str, name: &'static str| {
        let app = app.clone();
        async move {
            console_rpc(
                &app,
                Some(subject),
                "meta/identity/get",
                json!({"name": name}),
            )
            .await
        }
    };

    // A read names no peer the caller may not view.
    let whole = get(ROOT, "alpha").await;
    assert_eq!(console_ok(&whole)["peers"], json!(["beta"]), "{whole:#}");
    let seen = get(ANN, "alpha").await;
    assert_eq!(console_ok(&seen)["peers"], json!([]), "{seen:#}");
    let alpha = console_ok(&seen)["spec_digest"].clone();
    let beta = console_ok(&get(ROOT, "beta").await)["spec_digest"].clone();

    // A plan is judged as the change it plans, on the agent it names: an
    // agent the caller may not view answers as a name no agent holds.
    let plan = |name: &'static str, digest: Value| {
        let app = app.clone();
        async move {
            console_rpc(
                &app,
                Some(ANN),
                "meta/identity/plan",
                json!({"change": "update", "request_id": "plan-1", "name": name,
                       "expected_spec_digest": digest, "set": {"display_name": "Other"}}),
            )
            .await
        }
    };
    let own = plan("alpha", alpha.clone()).await;
    assert_eq!(console_ok(&own)["outcome"], json!("allow"), "{own:#}");
    let hidden = plan("beta", beta.clone()).await;
    let unviewed = get(ANN, "beta").await;
    assert!(
        hidden["result"].is_null(),
        "no plan of an agent it may not view: {hidden:#}"
    );
    assert_eq!(
        (&hidden["error"]["code"], &hidden["error"]["data"]["kind"]),
        (
            &unviewed["error"]["code"],
            &unviewed["error"]["data"]["kind"]
        ),
        "a plan of an agent the caller may not view answers as a get of it: {hidden:#}"
    );
    assert_eq!(
        hidden["error"]["data"]["kind"],
        json!("identity_unknown"),
        "{hidden:#}"
    );

    // A peer the caller may not view is a name no agent holds.
    let peered = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/create",
        json!({"request_id": "ann-0", "agents": [
            {"name": "gamma", "profile": "worker", "peers": ["beta"]},
        ]}),
    )
    .await;
    assert_eq!(
        peered["error"]["data"]["kind"],
        json!("peer_unknown"),
        "{peered:#}"
    );
    assert_eq!(
        peered["error"]["data"]["field"],
        json!("agents[0].peers[0]"),
        "{peered:#}"
    );

    // An operation is read by its own requester, and by an administrator.
    let created = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/create",
        json!({"request_id": "ann-1", "agents": [{"name": "delta", "profile": "worker"}]}),
    )
    .await;
    let anns_operation = console_ok(&created)["operation_id"]
        .as_str()
        .expect("an operation id")
        .to_owned();
    let operation = |subject: &'static str, params: Value| {
        let app = app.clone();
        async move { console_rpc(&app, Some(subject), "meta/identity/operation", params).await }
    };
    let own = operation(ANN, json!({"request_id": "ann-1"})).await;
    assert_eq!(console_ok(&own)["outcome"], json!("done"), "{own:#}");
    let foreign = operation(ANN, json!({"operation_id": roots_operation})).await;
    assert_eq!(
        console_ok(&foreign)["outcome"],
        json!("unknown"),
        "another requester's operation reads as one nobody asked: {foreign:#}"
    );
    let administered = operation(ROOT, json!({"operation_id": anns_operation})).await;
    assert_eq!(
        console_ok(&administered)["outcome"],
        json!("done"),
        "{administered:#}"
    );

    // `proposer` and `source_evidence` are the host plane's: a person
    // states neither, and nothing is recorded.
    for (member, value) in [
        ("proposer", json!("ticket-7")),
        (
            "source_evidence",
            json!({"attestor": "crm", "subject": "case-7", "source_ref": "crm:case:7",
                   "observed_at_ms": 1_762_700_000_000_u64}),
        ),
    ] {
        let mut params = json!({"request_id": format!("ann-{member}"),
                   "agents": [{"name": "epsilon", "profile": "worker"}]});
        params[member] = value;
        let stated = console_rpc(&app, Some(ANN), "meta/identity/create", params).await;
        assert_eq!(
            stated["error"]["data"]["kind"],
            json!("invalid_request"),
            "{stated:#}"
        );
        assert_eq!(
            stated["error"]["data"]["field"],
            json!(member),
            "{stated:#}"
        );
    }
    let listed = console_rpc(&app, Some(ROOT), "meta/identity/list", json!({})).await;
    assert!(
        !console_ok(&listed).to_string().contains("epsilon"),
        "nothing was recorded: {listed:#}"
    );

    // The hold of the mob's changes needs `runtime.admin`: a person who has
    // it holds and releases them, and one who has not does not reach it.
    let denied = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/changes_hold",
        json!({"held": true}),
    )
    .await;
    assert_eq!(
        denied["error"]["data"]["kind"],
        json!("access_denied"),
        "{denied:#}"
    );
    let held = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/changes_hold",
        json!({"held": true}),
    )
    .await;
    assert_eq!(console_ok(&held), &json!({"held": true}), "{held:#}");
    let stopped = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/create",
        json!({"request_id": "ann-2", "agents": [{"name": "zeta", "profile": "worker"}]}),
    )
    .await;
    assert_eq!(
        stopped["error"]["data"]["kind"],
        json!("changes_held"),
        "{stopped:#}"
    );
    let released = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/changes_hold",
        json!({"held": false}),
    )
    .await;
    assert_eq!(
        console_ok(&released),
        &json!({"held": false}),
        "{released:#}"
    );
    let _ = runtime.shutdown().await;
}

/// On the Console a read and a plan of one agent answer an agent the caller
/// may not view exactly as a name no agent holds: the same error, whole.
/// An agent the caller may view and may not change is still refused as
/// access denied, which tells the caller nothing it may not know.
#[tokio::test(flavor = "multi_thread")]
async fn the_console_answers_an_agent_its_caller_may_not_view_as_a_name_no_agent_holds() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]

[[rules]]
id = "not-beta"
effect = "deny"
actions = ["agent.view", "agent.identity.manage", "agent.identity.remove"]
agents = ["beta"]

[[rules]]
id = "reads-gamma-only"
effect = "deny"
actions = ["agent.identity.manage", "agent.identity.remove"]
agents = ["gamma"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive", "archive", "remove"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [
            {"name": "beta", "profile": "worker"},
            {"name": "gamma", "profile": "worker"},
        ]}),
    )
    .await;
    assert_eq!(console_ok(&made)["outcome"], json!("done"), "{made:#}");
    let digest_of = |name: &'static str| {
        let app = app.clone();
        async move {
            let read =
                console_rpc(&app, Some(ROOT), "meta/identity/get", json!({"name": name})).await;
            console_ok(&read)["spec_digest"].clone()
        }
    };
    let beta = digest_of("beta").await;
    let gamma = digest_of("gamma").await;

    // A read of one agent.
    let get = |name: &'static str| {
        let app = app.clone();
        async move { console_rpc(&app, Some(ANN), "meta/identity/get", json!({"name": name})).await }
    };
    let nobody = get("nobody").await;
    assert_eq!(
        nobody["error"]["data"]["kind"],
        json!("identity_unknown"),
        "a name no agent holds: {nobody:#}"
    );
    assert_eq!(
        nobody["error"]["data"]["field"],
        json!("name"),
        "{nobody:#}"
    );
    let unviewed = get("beta").await;
    assert!(unviewed["result"].is_null(), "{unviewed:#}");
    assert_eq!(
        unviewed["error"], nobody["error"],
        "a read of an agent the caller may not view answers as a name no agent holds"
    );

    // A plan of each change of one agent, with the same members for both
    // names.
    for (change, more) in [
        (
            "update",
            json!({"expected_spec_digest": beta.clone(), "set": {"display_name": "Other"}}),
        ),
        ("archive", json!({"expected_spec_digest": beta.clone()})),
        ("remove", json!({"expected_spec_digest": beta.clone()})),
    ] {
        let plan = |name: &'static str| {
            let app = app.clone();
            let mut params = json!({"change": change, "request_id": "plan-1", "name": name});
            for (member, value) in more.as_object().expect("an object") {
                params[member.as_str()] = value.clone();
            }
            async move { console_rpc(&app, Some(ANN), "meta/identity/plan", params).await }
        };
        let nobody = plan("nobody").await;
        assert_eq!(
            nobody["error"]["data"]["kind"],
            json!("identity_unknown"),
            "a plan of {change} for a name no agent holds: {nobody:#}"
        );
        let unviewed = plan("beta").await;
        assert!(unviewed["result"].is_null(), "{unviewed:#}");
        assert_eq!(
            unviewed["error"], nobody["error"],
            "a plan of {change} for an agent the caller may not view answers as a name no \
             agent holds"
        );
    }

    // An agent the caller may view and may not change: the read answers
    // it, and a plan of its change is refused as access denied.
    let viewed = get("gamma").await;
    assert_eq!(console_ok(&viewed)["name"], json!("gamma"), "{viewed:#}");
    let denied = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/plan",
        json!({"change": "update", "request_id": "plan-2", "name": "gamma",
               "expected_spec_digest": gamma, "set": {"display_name": "Other"}}),
    )
    .await;
    assert_eq!(
        denied["error"]["data"]["kind"],
        json!("access_denied"),
        "{denied:#}"
    );
    let _ = runtime.shutdown().await;
}

/// On the Console a change of one agent answers an agent the caller may
/// not view exactly as a name no agent holds: the same error, whole, for
/// an update, an archive, an unarchive, a removal and an adoption. Nothing
/// is changed. An agent the caller may view and may not change is refused
/// as access denied.
#[tokio::test(flavor = "multi_thread")]
async fn the_console_answers_a_change_of_an_agent_its_caller_may_not_view_as_a_name_no_agent_holds()
{
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]

[[rules]]
id = "not-beta"
effect = "deny"
actions = ["agent.view", "agent.identity.manage", "agent.identity.remove"]
agents = ["beta"]

[[rules]]
id = "reads-gamma-only"
effect = "deny"
actions = ["agent.identity.manage", "agent.identity.remove"]
agents = ["gamma"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive", "archive", "remove", "adopt"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [
            {"name": "beta", "profile": "worker"},
            {"name": "gamma", "profile": "worker"},
        ]}),
    )
    .await;
    assert_eq!(console_ok(&made)["outcome"], json!("done"), "{made:#}");
    let read = |name: &'static str| {
        let app = app.clone();
        async move {
            let read =
                console_rpc(&app, Some(ROOT), "meta/identity/get", json!({"name": name})).await;
            console_ok(&read).clone()
        }
    };
    let beta = read("beta").await;
    let digest = beta["spec_digest"].clone();

    let changes = [
        (
            "meta/identity/update",
            json!({"set": {"display_name": "Other"}}),
        ),
        ("meta/identity/archive", json!({})),
        ("meta/identity/unarchive", json!({})),
        ("meta/identity/remove", json!({})),
        ("meta/identity/adopt", json!({})),
    ];
    for (index, (method, more)) in changes.iter().enumerate() {
        let ask = |name: &'static str| {
            let app = app.clone();
            let mut params = json!({"request_id": format!("ann-{index}-{name}"), "name": name,
                                    "expected_spec_digest": digest.clone()});
            for (member, value) in more.as_object().expect("an object") {
                params[member.as_str()] = value.clone();
            }
            async move { console_rpc(&app, Some(ANN), method, params).await }
        };
        let nobody = ask("nobody").await;
        assert_eq!(
            nobody["error"]["data"]["kind"],
            json!("identity_unknown"),
            "{method} of a name no agent holds: {nobody:#}"
        );
        let unviewed = ask("beta").await;
        assert!(unviewed["result"].is_null(), "{method}: {unviewed:#}");
        assert_eq!(
            unviewed["error"], nobody["error"],
            "{method} of an agent the caller may not view answers as a name no agent holds"
        );
        // An agent the caller may view and may not change.
        let denied = ask("gamma").await;
        assert_eq!(
            denied["error"]["data"]["kind"],
            json!("access_denied"),
            "{method}: {denied:#}"
        );
    }
    assert_eq!(
        read("beta").await,
        beta,
        "nothing of the unviewed agent changed"
    );
    let _ = runtime.shutdown().await;
}

/// The Console serves an agent that waits for its host like any agent, and
/// settles no preparation. A signed-in person creates an agent of a profile
/// the host prepares: the create answers `pending_preparation` and the
/// agent reads `preparation_pending`. The settle is the host's operator's,
/// which no Console caller is: the Console lists it to nobody, a caller
/// without `runtime.admin` does not reach it, and an administrator is
/// refused `change_denied` by the family. The agent still waits.
#[tokio::test(flavor = "multi_thread")]
async fn the_console_creates_an_agent_that_waits_and_settles_no_preparation() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    const SETTLE: &str = "meta/identity/settle_preparation";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "preparation": {"worker": {"mode": "required"}},
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));

    let made = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/create",
        json!({"request_id": "ann-1", "agents": [{"name": "scout", "profile": "worker"}]}),
    )
    .await;
    let made = console_ok(&made).clone();
    assert_eq!(made["outcome"], json!("pending_preparation"), "{made:#}");
    let readiness = |app: axum::Router| async move {
        let read = console_rpc(
            &app,
            Some(ANN),
            "meta/identity/get",
            json!({"name": "scout"}),
        )
        .await;
        console_ok(&read)["readiness"].clone()
    };
    assert_eq!(readiness(app.clone()).await, json!("preparation_pending"));

    for subject in [ROOT, ANN] {
        let capabilities = console_rpc(&app, Some(subject), "meta/capabilities", json!({})).await;
        let listed = console_ok(&capabilities).to_string();
        assert!(
            listed.contains("meta/identity/create"),
            "{subject} is listed the family: {listed}"
        );
        assert!(
            !listed.contains(SETTLE),
            "{subject} is not listed the host operator's method: {listed}"
        );
    }
    let settle = json!({"request_id": "settle-1", "name": "scout"});
    let denied = console_rpc(&app, Some(ANN), SETTLE, settle.clone()).await;
    assert_eq!(
        denied["error"]["data"]["kind"],
        json!("access_denied"),
        "{denied:#}"
    );
    let refused = console_rpc(&app, Some(ROOT), SETTLE, settle).await;
    assert_eq!(refused["error"]["code"], json!(REFUSED), "{refused:#}");
    assert_eq!(
        refused["error"]["data"]["kind"],
        json!("change_denied"),
        "{refused:#}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("host's operator")),
        "{refused:#}"
    );
    assert_eq!(
        readiness(app.clone()).await,
        json!("preparation_pending"),
        "no Console caller settled it"
    );
    let _ = runtime.shutdown().await;
}

/// A Console caller reads the open operations it may read, and no other:
/// the person who asked for an agent that waits for its host reads the
/// create's operation on the agent, on a get and on a list; another person
/// who may view the agent reads no operation of it (the member is absent,
/// as for an agent nothing is open for); an administrator reads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_caller_reads_the_open_operations_it_may_read() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    const BOB: &str = "bob@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "preparation": {"worker": {"mode": "required"}},
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));

    let made = console_rpc(
        &app,
        Some(ANN),
        "meta/identity/create",
        json!({"request_id": "ann-1", "agents": [{"name": "scout", "profile": "worker"}]}),
    )
    .await;
    let made = console_ok(&made).clone();
    assert_eq!(made["outcome"], json!("pending_preparation"), "{made:#}");
    let operation = made["operation_id"].clone();
    assert!(operation.is_string(), "{made:#}");

    // What each caller reads of the waiting agent, by a get and by a list.
    let read = |subject: &'static str| {
        let app = app.clone();
        async move {
            let got = console_rpc(
                &app,
                Some(subject),
                "meta/identity/get",
                json!({"name": "scout"}),
            )
            .await;
            let got = console_ok(&got).clone();
            let listed = console_rpc(&app, Some(subject), "meta/identity/list", json!({})).await;
            let listed = console_ok(&listed)["agents"]
                .as_array()
                .and_then(|agents| agents.iter().find(|agent| agent["name"] == json!("scout")))
                .unwrap_or_else(|| panic!("{subject} is listed the agent: {listed:#}"))
                .clone();
            assert_eq!(
                got["readiness"],
                json!("preparation_pending"),
                "{subject}: {got:#}"
            );
            [got, listed]
        }
    };
    for agent in read(ANN).await {
        assert_eq!(
            agent["open_operations"],
            json!([operation]),
            "the person who asked reads their own operation: {agent:#}"
        );
    }
    for agent in read(ROOT).await {
        assert_eq!(
            agent["open_operations"],
            json!([operation]),
            "an administrator reads any operation: {agent:#}"
        );
    }
    for agent in read(BOB).await {
        assert!(
            agent.get("open_operations").is_none(),
            "another person reads no operation they did not ask for: {agent:#}"
        );
    }
    let _ = runtime.shutdown().await;
}

/// A Console caller that is no verified person withdraws nothing and holds
/// nothing: on a Console that signs nobody in, a held change stays held
/// when such a caller asks to withdraw it, and the mob's changes are not
/// held for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_caller_that_is_no_verified_person_withdraws_and_holds_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create"],
            "requester": {"kind": "host", "surface": "console"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "require_approval", "approver": {"id": "owner"}},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let app = runtime.build_reference_app_router(console_decisions(false));
    let held = console_rpc(
        &app,
        None,
        "meta/identity/create",
        json!({"request_id": "anon-1", "agents": [{"name": "scout", "profile": "worker"}]}),
    )
    .await;
    assert_eq!(
        console_ok(&held)["outcome"],
        json!("pending_decision"),
        "{held:#}"
    );

    let withdrawn = console_rpc(
        &app,
        None,
        "meta/identity/withdraw",
        json!({"request_id": "anon-1"}),
    )
    .await;
    assert_eq!(
        withdrawn["error"]["data"]["kind"],
        json!("decision_not_found"),
        "a caller that is no verified person withdraws nothing: {withdrawn:#}"
    );
    let still = console_rpc(
        &app,
        None,
        "meta/identity/operation",
        json!({"request_id": "anon-1"}),
    )
    .await;
    assert_eq!(
        console_ok(&still)["outcome"],
        json!("pending_decision"),
        "{still:#}"
    );
    let hold = console_rpc(
        &app,
        None,
        "meta/identity/changes_hold",
        json!({"held": true}),
    )
    .await;
    assert_eq!(
        hold["error"]["data"]["kind"],
        json!("change_denied"),
        "{hold:#}"
    );
    let _ = runtime.shutdown().await;
}

/// After an adoption the agent's record is its one owner, also while the
/// host's roster still lists the name: what the identity runtime serves
/// the agent from follows the record, at once and after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn after_an_adoption_the_identity_runtime_serves_the_agent_from_its_record() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let host = ChangeRequester::host("ops");
    let served = |runtime: &UnifiedRuntime| {
        let identities = runtime.identity_runtime().expect("the identity runtime");
        async move {
            identities
                .registered_spec(&AgentIdentity::parse(HOST_A).unwrap())
                .await
                .ok()
                .and_then(|registered| {
                    registered
                        .spec
                        .display_name
                        .as_ref()
                        .map(|name| name.as_str().to_owned())
                })
        }
    };
    {
        let (runtime, _asked, _fail_next_session) =
            launch_with(temp.path(), &mob_id, false, false).await;
        assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
        let family = runtime.identity_family().expect("the family");
        let mob = runtime.mob_handle();
        let digest = |family: Arc<dyn IdentityFamily>, mob: meerkat_mob::MobHandle| {
            let host = host.clone();
            async move {
                match family
                    .read(&mob, &host, IdentityRead::Get(GetAgent::new(HOST_A)))
                    .await
                {
                    Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest.clone(),
                    other => panic!("a get answers the agent: {other:?}"),
                }
            }
        };
        let operation =
            |request: &str| OperationId::for_request(&host.recorded(), request).expect("an id");
        let adopted = family
            .change(
                &mob,
                &host,
                IdentityChangeCall::new(
                    operation("adopt-1"),
                    IdentityChangeSpec::Adopt(agent_ref(
                        HOST_A,
                        &digest(Arc::clone(&family), mob.clone()).await,
                    )),
                ),
            )
            .await;
        assert_eq!(adopted.token(), "done", "{adopted:?}");
        let renamed = family
            .change(
                &mob,
                &host,
                IdentityChangeCall::new(
                    operation("update-1"),
                    IdentityChangeSpec::Update(
                        serde_json::from_value(json!({
                            "name": HOST_A,
                            "expected_spec_digest":
                                digest(Arc::clone(&family), mob.clone()).await.as_str(),
                            "set": {"display_name": "Renamed"},
                        }))
                        .expect("an update as a surface writes it"),
                    ),
                ),
            )
            .await;
        assert_eq!(renamed.token(), "done", "{renamed:?}");
        assert_eq!(
            served(&runtime).await.as_deref(),
            Some("Renamed"),
            "the registration follows the record at once"
        );
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
    }
    custody_wait::predecessor_custody_released(temp.path()).await;
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, false).await;
    assert_eq!(
        served(&runtime).await.as_deref(),
        Some("Renamed"),
        "and after a restart, although the roster still lists the name without it"
    );
    let _ = runtime.shutdown().await;
}

/// A create and an update set who reaches an agent and how it runs, with
/// the members and the values of a roster row (`addressability`,
/// `runtime_mode_override`): the agent's registered row carries them as a
/// configured agent's does, an agent that names neither has a roster row's
/// defaults, and a value no roster row takes is no value of the member. An
/// update that sets either is of the change class `capability`: a policy
/// with no rule for that class denies it and nothing is applied.
#[tokio::test(flavor = "multi_thread")]
async fn a_create_and_an_update_set_addressability_and_runtime_mode_as_a_roster_row_does() {
    use meerkat_meta::identity_creation::UpdateAgent;
    use meerkat_mob::MobRuntimeMode;

    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let created = rig
        .change(
            &host,
            "r-1",
            create_of(json!([
                {"name": "clerk", "profile": "worker", "addressability": "internal_only",
                 "runtime_mode_override": "turn_driven"},
                {"name": "scout", "profile": "worker"},
            ])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    let registered = |name: &'static str| {
        let identities = rig
            .runtime
            .identity_runtime()
            .expect("the identity runtime");
        async move {
            identities
                .registered_spec(&AgentIdentity::parse(name).unwrap())
                .await
                .unwrap_or_else(|error| panic!("{name} is registered: {error}"))
                .spec
        }
    };
    let clerk = registered("clerk").await;
    assert_eq!(clerk.addressability, AgentAddressability::InternalOnly);
    assert_eq!(
        clerk.runtime_mode_override,
        Some(MobRuntimeMode::TurnDriven)
    );
    // An agent that names neither has what a roster row that names neither
    // has, as the configured agent beside it.
    let scout = registered("scout").await;
    let configured = registered(HOST_A).await;
    assert_eq!(scout.addressability, configured.addressability);
    assert_eq!(scout.addressability, AgentAddressability::Addressable);
    assert_eq!(scout.runtime_mode_override, None);

    // What a caller sets, it reads back: a get and a list entry say both
    // members, each only when it is not the default.
    let shown = |name: &'static str| {
        let family = rig.family();
        let mob = rig.runtime.mob_handle();
        let host = host.clone();
        async move {
            let got = match family
                .read(&mob, &host, IdentityRead::Get(GetAgent::new(name)))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => {
                    serde_json::to_value(*record).expect("a get as a surface writes it")
                }
                other => panic!("a get answers one agent: {other:?}"),
            };
            let list: ListAgents =
                serde_json::from_value(json!({})).expect("a list as a surface writes it");
            let listed = match family.read(&mob, &host, IdentityRead::List(list)).await {
                Ok(IdentityReadAnswer::List(page)) => page
                    .agents
                    .into_iter()
                    .find(|agent| agent.name == name)
                    .map(|agent| serde_json::to_value(agent).expect("a list entry"))
                    .unwrap_or_else(|| panic!("{name} is listed")),
                other => panic!("a list answers a page: {other:?}"),
            };
            let members = |entry: &Value| {
                (
                    entry.get("addressability").cloned(),
                    entry.get("runtime_mode_override").cloned(),
                )
            };
            assert_eq!(members(&got), members(&listed), "{name}: a get and a list");
            members(&got)
        }
    };
    assert_eq!(
        shown("clerk").await,
        (Some(json!("internal_only")), Some(json!("turn_driven")))
    );
    assert_eq!(
        shown("scout").await,
        (None, None),
        "the defaults are unsaid"
    );
    assert_eq!(
        shown(HOST_A).await,
        (None, None),
        "a configured agent reads the same way"
    );

    let before = rig.digest("scout").await;
    let update = |set: Value| -> UpdateAgent {
        serde_json::from_value(
            json!({"name": "scout", "expected_spec_digest": before.as_str(),
                                      "set": set}),
        )
        .expect("an update as a surface writes it")
    };
    let updated = rig
        .change(
            &host,
            "r-2",
            IdentityChangeSpec::Update(update(json!({
                "addressability": "internal_only",
                "runtime_mode_override": "turn_driven",
            }))),
        )
        .await;
    assert_eq!(updated.token(), "done", "{updated:?}");
    let scout = registered("scout").await;
    assert_eq!(scout.addressability, AgentAddressability::InternalOnly);
    assert_eq!(
        scout.runtime_mode_override,
        Some(MobRuntimeMode::TurnDriven)
    );
    assert_ne!(rig.digest("scout").await, before, "the spec changed");
    assert_eq!(
        shown("scout").await,
        (Some(json!("internal_only")), Some(json!("turn_driven"))),
        "the update reads back"
    );

    // A value no roster row takes is no value of the member.
    for agent in [
        json!({"name": "other", "profile": "worker", "addressability": "public"}),
        json!({"name": "other", "profile": "worker", "runtime_mode_override": "batch"}),
    ] {
        assert!(
            serde_json::from_value::<CreateAgents>(json!({"agents": [agent]})).is_err(),
            "{agent}"
        );
    }
    for set in [
        json!({"addressability": "public"}),
        json!({"runtime_mode_override": "batch"}),
    ] {
        assert!(
            serde_json::from_value::<UpdateAgent>(
                json!({"name": "scout", "expected_spec_digest": before.as_str(), "set": set})
            )
            .is_err(),
            "{set}"
        );
    }
    let _ = rig.runtime.shutdown().await;

    // Under a policy with no rule for the class `capability` the update is
    // denied as that class, and nothing is applied.
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive"],
            "requester": {"kind": "host"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let ask = |request: &'static str, change: IdentityChangeSpec| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            let operation =
                OperationId::for_request(&host.recorded(), request).expect("a request id");
            family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await
        }
    };
    let made = ask(
        "r-1",
        create_of(json!([{"name": "scout", "profile": "worker"}])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let digest = made.agents()[0].spec_digest.clone().expect("a spec digest");
    let denied = ask(
        "r-2",
        IdentityChangeSpec::Update(
            serde_json::from_value(json!({"name": "scout",
                "expected_spec_digest": digest.as_str(),
                "set": {"addressability": "internal_only"}}))
            .expect("an update as a surface writes it"),
        ),
    )
    .await;
    let data = denied
        .refusal()
        .unwrap_or_else(|| panic!("the update is refused: {denied:?}"))
        .to_data();
    assert_eq!(data["kind"], json!("change_denied"), "{data:#}");
    assert_eq!(data["change"], json!("capability"), "{data:#}");
    let unchanged = runtime
        .identity_runtime()
        .expect("the identity runtime")
        .registered_spec(&AgentIdentity::parse("scout").unwrap())
        .await
        .expect("scout is registered")
        .spec;
    assert_eq!(unchanged.addressability, AgentAddressability::Addressable);
    let _ = runtime.shutdown().await;
}

/// The schedules that target an agent follow its archive, its unarchive
/// and its removal, and the change says which. An archive pauses the Active
/// schedules that target the agent and leaves one somebody paused by name
/// as theirs; the same archive asked again changes nothing; a resume by
/// name takes a schedule over; the unarchive resumes exactly the schedules
/// still paused for their target, and says the agent's schedules that are
/// active after it; a removal ends every one. A plan of each change lists
/// what the change would answer. Another agent's schedule is never touched.
#[tokio::test(flavor = "multi_thread")]
async fn the_schedules_that_target_an_agent_follow_its_archive_unarchive_and_removal() {
    use meerkat::SchedulePhase::{Active, Deleted, Paused};
    use meerkat_meta::schedule_wiring::{MobAgentSchedules, ScheduleMobTargetRegistry};

    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let schedules = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let options = IdentityFamilyOptions::new().with_schedules(Arc::new(MobAgentSchedules::new(
        schedules.clone(),
        ScheduleMobTargetRegistry::default(),
    )));
    assert!(runtime.attach_identity_policy(in_process_policy(), options));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let ask = |request: &'static str, change: IdentityChangeSpec| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            let operation =
                OperationId::for_request(&host.recorded(), request).expect("a request id");
            family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await
        }
    };
    let plan = |change: IdentityChangeSpec| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            let operation =
                OperationId::for_request(&host.recorded(), "plan").expect("a request id");
            match family
                .read(
                    &mob,
                    &host,
                    IdentityRead::Plan(Box::new(IdentityChangeCall::new(operation, change))),
                )
                .await
            {
                Ok(IdentityReadAnswer::Plan(plan)) => {
                    serde_json::to_value(*plan).expect("a plan as a surface writes it")
                }
                other => panic!("a plan answers one: {other:?}"),
            }
        }
    };
    let made = ask(
        "r-1",
        create_of(json!([
            {"name": "scout", "profile": "worker"},
            {"name": "ledger", "profile": "worker"},
        ])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let digest = |name: &'static str| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            match family
                .read(&mob, &host, IdentityRead::Get(GetAgent::new(name)))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest,
                other => panic!("a get answers one agent: {other:?}"),
            }
        }
    };

    // Four schedules: three that target scout (one of them paused by name)
    // and one that targets another agent.
    let schedule = |name: &'static str, agent: &'static str| {
        let schedules = schedules.clone();
        async move {
            schedules
                .create(meerkat::CreateScheduleRequest {
                    name: Some(name.to_owned()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Once {
                        due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
                    },
                    target: meerkat::TargetBinding::identity(
                        meerkat::IdentityTargetBinding::resumable(
                            agent,
                            meerkat::ScheduledSessionAction::Prompt {
                                prompt: meerkat_core::ContentInput::Text("Check in.".into()),
                                system_prompt: None,
                                render_metadata: None,
                                skill_refs: Vec::new(),
                                additional_instructions: Vec::new(),
                            },
                        ),
                    ),
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels: std::collections::BTreeMap::new(),
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await
                .unwrap_or_else(|error| panic!("the schedule {name} is created: {error}"))
                .schedule_id
        }
    };
    let daily = schedule("daily", "scout").await;
    let weekly = schedule("weekly", "scout").await;
    let held = schedule("held", "scout").await;
    let other = schedule("other", "ledger").await;
    schedules.pause(&held).await.expect("a pause by name");
    let state = |id: &meerkat::ScheduleId| {
        let (schedules, id) = (schedules.clone(), id.clone());
        async move {
            let schedule = schedules.get(&id).await.expect("the schedule is read");
            (schedule.phase, schedule.paused_for_target())
        }
    };
    // The names a `schedules` member lists, with its effect and count.
    let said = |schedules: &Value| -> (String, u64, Vec<String>) {
        let mut names: Vec<String> = schedules["schedules"]
            .as_array()
            .unwrap_or_else(|| panic!("a list of schedules: {schedules:#}"))
            .iter()
            .map(|schedule| {
                assert!(schedule["schedule_id"].is_string(), "{schedule:#}");
                schedule["name"].as_str().expect("a name").to_owned()
            })
            .collect();
        names.sort_unstable();
        assert!(schedules.get("incomplete").is_none(), "{schedules:#}");
        (
            schedules["effect"].as_str().expect("an effect").to_owned(),
            schedules["count"].as_u64().expect("a count"),
            names,
        )
    };
    let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();

    // An archive: the plan lists what it would pause, and the answer what
    // it paused.
    let scout = digest("scout").await;
    let at_archive = scout.clone();
    let planned = plan(IdentityChangeSpec::Archive(agent_ref("scout", &scout))).await;
    assert_eq!(
        said(&planned["schedules"]),
        ("paused".to_owned(), 2, names(&["daily", "weekly"])),
        "{planned:#}"
    );
    assert_eq!(
        state(&daily).await,
        (Active, false),
        "a plan writes nothing"
    );
    let archived = ask(
        "r-2",
        IdentityChangeSpec::Archive(agent_ref("scout", &scout)),
    )
    .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    assert_eq!(
        said(&archived.to_json()["agents"][0]["schedules"]),
        ("paused".to_owned(), 2, names(&["daily", "weekly"])),
        "{archived:?}"
    );
    assert_eq!(state(&daily).await, (Paused, true));
    assert_eq!(state(&weekly).await, (Paused, true));
    assert_eq!(state(&held).await, (Paused, false), "a pause by name stays");
    assert_eq!(state(&other).await, (Active, false), "another agent's");

    // A retry reports the schedules still paused for this agent.
    let again = ask(
        "r-2",
        IdentityChangeSpec::Archive(agent_ref("scout", &scout)),
    )
    .await;
    assert_eq!(again.token(), "done", "{again:?}");
    assert_eq!(
        said(&again.to_json()["agents"][0]["schedules"]),
        ("paused".to_owned(), 2, names(&["daily", "weekly"])),
        "{again:?}"
    );
    assert_eq!(state(&daily).await, (Paused, true));
    assert_eq!(state(&held).await, (Paused, false));

    // A resume by name while the agent is archived takes the schedule over.
    schedules.resume(&weekly).await.expect("a resume by name");
    assert_eq!(state(&weekly).await, (Active, false));

    // The unarchive resumes exactly the schedule still paused for its
    // target. Its plan and its answer list the agent's schedules that are
    // active after it: the one a person resumed by name too, never the one
    // somebody paused by name.
    let scout = digest("scout").await;
    let planned = plan(IdentityChangeSpec::Unarchive(agent_ref("scout", &scout))).await;
    assert_eq!(
        said(&planned["schedules"]),
        ("resumed".to_owned(), 2, names(&["daily", "weekly"])),
        "{planned:#}"
    );
    let restored = ask(
        "r-3",
        IdentityChangeSpec::Unarchive(agent_ref("scout", &scout)),
    )
    .await;
    assert_eq!(restored.token(), "done", "{restored:?}");
    assert_eq!(
        said(&restored.to_json()["agents"][0]["schedules"]),
        ("resumed".to_owned(), 2, names(&["daily", "weekly"])),
        "{restored:?}"
    );
    assert_eq!(state(&daily).await, (Active, false));
    assert_eq!(state(&weekly).await, (Active, false));
    assert_eq!(state(&held).await, (Paused, false), "a pause by name stays");

    // The archive asked again after the unarchive undid it moves nothing.
    let stale = ask(
        "r-2",
        IdentityChangeSpec::Archive(agent_ref("scout", &at_archive)),
    )
    .await;
    assert_eq!(stale.token(), "done", "{stale:?}");
    assert!(stale.to_json()["agents"][0].get("schedules").is_none());
    assert_eq!(state(&daily).await, (Active, false));

    // A removal ends every schedule that targets the agent.
    let scout = digest("scout").await;
    let planned = plan(IdentityChangeSpec::Remove(agent_ref("scout", &scout))).await;
    assert_eq!(
        said(&planned["schedules"]),
        ("ended".to_owned(), 3, names(&["daily", "held", "weekly"])),
        "{planned:#}"
    );
    let removed = ask(
        "r-4",
        IdentityChangeSpec::Remove(agent_ref("scout", &scout)),
    )
    .await;
    assert_eq!(removed.token(), "done", "{removed:?}");
    assert_eq!(
        said(&removed.to_json()["agents"][0]["schedules"]),
        ("ended".to_owned(), 3, names(&["daily", "held", "weekly"])),
        "{removed:?}"
    );
    for ended in [&daily, &weekly, &held] {
        assert_eq!(state(ended).await.0, Deleted);
    }
    let retry = ask(
        "r-4",
        IdentityChangeSpec::Remove(agent_ref("scout", &scout)),
    )
    .await;
    assert_eq!(
        said(&retry.to_json()["agents"][0]["schedules"]),
        ("ended".to_owned(), 0, vec![]),
        "a removal retry counts only schedules ended on this pass"
    );
    assert_eq!(state(&other).await, (Active, false), "another agent's");

    // A change that stops nobody says nothing of schedules.
    let ledger = digest("ledger").await;
    let updated = ask(
        "r-5",
        IdentityChangeSpec::Update(
            serde_json::from_value(json!({"name": "ledger",
                "expected_spec_digest": ledger.as_str(),
                "set": {"display_name": "The ledger"}}))
            .expect("an update as a surface writes it"),
        ),
    )
    .await;
    assert_eq!(updated.token(), "done", "{updated:?}");
    assert!(
        updated.to_json()["agents"][0].get("schedules").is_none(),
        "{updated:?}"
    );
    let _ = runtime.shutdown().await;
}

/// A one-shot schedule named `name` that targets the agent `agent`, due
/// tomorrow.
async fn check_in_schedule(
    schedules: &meerkat::ScheduleService,
    name: &str,
    agent: &str,
) -> meerkat::ScheduleId {
    schedules
        .create(meerkat::CreateScheduleRequest {
            name: Some(name.to_owned()),
            description: None,
            trigger: meerkat::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
            },
            target: meerkat::TargetBinding::identity(meerkat::IdentityTargetBinding::resumable(
                agent,
                meerkat::ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("Check in.".into()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            )),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .unwrap_or_else(|error| panic!("the schedule {name} is created: {error}"))
        .schedule_id
}

/// An agent that asks for an archive is told what became of the archived
/// agent's schedules and how many they are, and is given no list of them:
/// the schedules may be anybody's. The host, asking for the unarchive, is
/// given the list. The same holds for a plan.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_requester_is_told_what_became_of_the_schedules_and_given_no_list() {
    use meerkat_meta::schedule_wiring::{MobAgentSchedules, ScheduleMobTargetRegistry};

    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let schedules = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let options = IdentityFamilyOptions::new().with_schedules(Arc::new(MobAgentSchedules::new(
        schedules.clone(),
        ScheduleMobTargetRegistry::default(),
    )));
    assert!(runtime.attach_identity_policy(in_process_policy(), options));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let change = |requester: ChangeRequester, request: &'static str, change: IdentityChangeSpec| {
        let (family, mob) = (Arc::clone(&family), mob.clone());
        async move {
            let operation =
                OperationId::for_request(&requester.recorded(), request).expect("a request id");
            family
                .change(&mob, &requester, IdentityChangeCall::new(operation, change))
                .await
        }
    };
    let plan = |requester: ChangeRequester, change: IdentityChangeSpec| {
        let (family, mob) = (Arc::clone(&family), mob.clone());
        async move {
            let operation =
                OperationId::for_request(&requester.recorded(), "plan").expect("a request id");
            match family
                .read(
                    &mob,
                    &requester,
                    IdentityRead::Plan(Box::new(IdentityChangeCall::new(operation, change))),
                )
                .await
            {
                Ok(IdentityReadAnswer::Plan(plan)) => {
                    serde_json::to_value(*plan).expect("a plan as a surface writes it")
                }
                other => panic!("a plan answers one: {other:?}"),
            }
        }
    };
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let host = ChangeRequester::host("ops");
    let made = change(
        planner.clone(),
        "r-1",
        create_of(json!([{"name": "scout", "profile": "worker"}])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let digest = match family
        .read(&mob, &host, IdentityRead::Get(GetAgent::new("scout")))
        .await
    {
        Ok(IdentityReadAnswer::Get(record)) => record.agent.spec_digest,
        other => panic!("a get answers one agent: {other:?}"),
    };
    let daily = check_in_schedule(&schedules, "daily", "scout").await;

    // The agent's plan and its archive: what, how many, and no list.
    let planned = plan(
        planner.clone(),
        IdentityChangeSpec::Archive(agent_ref("scout", &digest)),
    )
    .await;
    assert_eq!(
        planned["schedules"],
        json!({"effect": "paused", "count": 1}),
        "{planned:#}"
    );
    let archived = change(
        planner.clone(),
        "r-2",
        IdentityChangeSpec::Archive(agent_ref("scout", &digest)),
    )
    .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    assert_eq!(
        archived.to_json()["agents"][0]["schedules"],
        json!({"effect": "paused", "count": 1}),
        "{archived:?}"
    );
    let paused = schedules.get(&daily).await.expect("the schedule is read");
    assert!(
        paused.paused_for_target(),
        "the schedule followed the agent"
    );

    // The host's plan and its unarchive: the list.
    let listed = json!({
        "effect": "resumed",
        "count": 1,
        "schedules": [{"schedule_id": daily.to_string(), "name": "daily"}],
    });
    let planned = plan(
        host.clone(),
        IdentityChangeSpec::Unarchive(agent_ref("scout", &digest)),
    )
    .await;
    assert_eq!(planned["schedules"], listed, "{planned:#}");
    let unarchived = change(
        host.clone(),
        "r-3",
        IdentityChangeSpec::Unarchive(agent_ref("scout", &digest)),
    )
    .await;
    assert_eq!(unarchived.token(), "done", "{unarchived:?}");
    assert_eq!(
        unarchived.to_json()["agents"][0]["schedules"],
        listed,
        "{unarchived:?}"
    );
    let _ = runtime.shutdown().await;
}

/// On the Console the list of an agent's schedules, on the answer of its
/// archive, unarchive and removal and on their plan, is an administrator's:
/// a signed-in person without `runtime.admin` who may change the agent is
/// told what became of its schedules and how many they are, and no more.
#[tokio::test(flavor = "multi_thread")]
async fn the_console_lists_an_agents_schedules_only_to_an_administrator() {
    use meerkat_meta::schedule_wiring::{MobAgentSchedules, ScheduleMobTargetRegistry};

    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]
"#,
    )
    .await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "peers": {"default": "allow"},
        "approval": {"rules": [{
            "change": ["create", "archive", "remove"],
            "requester": {"kind": "human"},
            "target": {"profile": ["worker"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    let schedules = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let options = IdentityFamilyOptions::new().with_schedules(Arc::new(MobAgentSchedules::new(
        schedules.clone(),
        ScheduleMobTargetRegistry::default(),
    )));
    assert!(runtime.attach_identity_policy(Arc::new(policy), options));

    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [
            {"name": "alpha", "profile": "worker"},
            {"name": "beta", "profile": "worker"},
        ]}),
    )
    .await;
    assert_eq!(console_ok(&made)["outcome"], json!("done"), "{made:#}");
    let daily = check_in_schedule(&schedules, "daily", "alpha").await;
    let nightly = check_in_schedule(&schedules, "nightly", "beta").await;
    let digest_of = |name: &'static str| {
        let app = app.clone();
        async move {
            let read =
                console_rpc(&app, Some(ROOT), "meta/identity/get", json!({"name": name})).await;
            console_ok(&read)["spec_digest"].clone()
        }
    };
    let call = |subject: &'static str, method: &'static str, params: Value| {
        let app = app.clone();
        async move {
            let answer = console_rpc(&app, Some(subject), method, params).await;
            console_ok(&answer).clone()
        }
    };

    // A person who may change the agent and does not administer the
    // runtime: what, how many, and no list, on the plan and on the answer.
    let alpha = digest_of("alpha").await;
    let counted = json!({"effect": "paused", "count": 1});
    let planned = call(
        ANN,
        "meta/identity/plan",
        json!({"change": "archive", "request_id": "ann-plan", "name": "alpha",
               "expected_spec_digest": alpha.clone()}),
    )
    .await;
    assert_eq!(planned["schedules"], counted, "{planned:#}");
    let archived = call(
        ANN,
        "meta/identity/archive",
        json!({"request_id": "ann-1", "name": "alpha", "expected_spec_digest": alpha}),
    )
    .await;
    assert_eq!(archived["outcome"], json!("done"), "{archived:#}");
    assert_eq!(archived["agents"][0]["schedules"], counted, "{archived:#}");
    let paused = schedules.get(&daily).await.expect("the schedule is read");
    assert!(
        paused.paused_for_target(),
        "the schedule followed the agent"
    );

    // An administrator: the list, on the plan and on the answer.
    let beta = digest_of("beta").await;
    let listed = json!({
        "effect": "paused",
        "count": 1,
        "schedules": [{"schedule_id": nightly.to_string(), "name": "nightly"}],
    });
    let planned = call(
        ROOT,
        "meta/identity/plan",
        json!({"change": "archive", "request_id": "root-plan", "name": "beta",
               "expected_spec_digest": beta.clone()}),
    )
    .await;
    assert_eq!(planned["schedules"], listed, "{planned:#}");
    let archived = call(
        ROOT,
        "meta/identity/archive",
        json!({"request_id": "root-2", "name": "beta", "expected_spec_digest": beta}),
    )
    .await;
    assert_eq!(archived["outcome"], json!("done"), "{archived:#}");
    assert_eq!(archived["agents"][0]["schedules"], listed, "{archived:#}");
    let _ = runtime.shutdown().await;
}

/// A change's answer never waits on another agent's start. An agent of a
/// profile that runs on its own is created, and its first turn is slow
/// (its model takes 20 s to answer): a second create, and an update of the
/// agent just created, are answered within a few seconds all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_after_a_create_does_not_wait_for_the_created_agents_start() {
    const BOUND: Duration = Duration::from_secs(8);
    MODEL_DELAY_MS.store(20_000, Ordering::Relaxed);
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "descriptive"],
            "requester": {"kind": "host"},
            "target": {"profile": ["runner"]},
            "outcome": {"kind": "allow"},
        }]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let family = runtime.identity_family().expect("the family");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let ask = |request: &'static str, change: IdentityChangeSpec| {
        let (family, mob, host) = (Arc::clone(&family), mob.clone(), host.clone());
        async move {
            let operation =
                OperationId::for_request(&host.recorded(), request).expect("a request id");
            let asked = std::time::Instant::now();
            let outcome = family
                .change(&mob, &host, IdentityChangeCall::new(operation, change))
                .await;
            (outcome, asked.elapsed())
        }
    };
    let (first, took) = ask(
        "r-1",
        create_of(json!([{"name": "runner-1", "profile": "runner"}])),
    )
    .await;
    assert_eq!(first.token(), "done", "{first:?}");
    assert!(took < BOUND, "the create itself took {took:?}");
    let (second, took) = ask(
        "r-2",
        create_of(json!([{"name": "runner-2", "profile": "runner"}])),
    )
    .await;
    assert_eq!(second.token(), "done", "{second:?}");
    assert!(
        took < BOUND,
        "a create that follows a create waited {took:?} for the first agent's start"
    );
    let digest = first.agents()[0]
        .spec_digest
        .clone()
        .expect("a spec digest");
    let (renamed, took) = ask(
        "r-3",
        IdentityChangeSpec::Update(
            serde_json::from_value(json!({
                "name": "runner-1", "expected_spec_digest": digest.as_str(),
                "set": {"display_name": "Runner One"},
            }))
            .expect("an update as a surface writes it"),
        ),
    )
    .await;
    assert_eq!(renamed.token(), "done", "{renamed:?}");
    assert!(
        took < BOUND,
        "an update of the agent just created waited {took:?} for its start"
    );
    let _ = runtime.shutdown().await;
}

/// An error of Core's call that comes after Core committed the change is
/// no refusal of it: the seam reads Core's receipt first. After an adoption
/// and after an update committed, the same error answers each as committed;
/// under an operation nothing committed it is the retryable refusal, and
/// under another request's operation it is `operation_reused`.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_error_after_a_committed_update_or_adoption_answers_it_as_committed() {
    use meerkat_meta::identity_creation::{
        AdoptIdentitySpec, ChangeCommit, CoreChangeExecutor, IdentityEntryFacts, RequestContext,
        RequestEnvelope, RequesterFacts, UpdateIdentitySpec, consent_of_plan, normalize_adopt,
        normalize_update,
    };

    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let mob = rig.runtime.mob_handle();
    let policy = in_process_policy();
    let facts = RequesterFacts::host("ops");
    let late = || meerkat_mob::MobError::LifecycleOperationPending {
        intent: "a step of the member is still running".to_owned(),
    };
    let operation =
        |request: &str| OperationId::for_request(&host.recorded(), request).expect("an id");
    let seam = CoreChangeExecutor::new();

    // The adoption, through the family, and the same request as the seam
    // was handed it.
    let configured = rig.digest(HOST_A).await;
    let adopted = rig
        .change(
            &host,
            "adopt-1",
            IdentityChangeSpec::Adopt(agent_ref(HOST_A, &configured)),
        )
        .await;
    assert_eq!(adopted.token(), "done", "{adopted:?}");
    let adopt = normalize_adopt(
        &policy,
        &facts,
        RequestEnvelope::default(),
        &IdentityEntryFacts::new(HOST_A, configured.clone(), None, "worker", BTreeMap::new()),
        &AdoptIdentitySpec::new(HOST_A, configured.clone()),
    )
    .expect("the adoption is allowed");
    let consent = consent_of_plan(&adopt.plan).expect("the rules allow it");
    let answered = seam
        .after_core_error(
            &ChangeCommit::new(&mob, &operation("adopt-1"), &host, consent, &adopt.request),
            late(),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(
        answered.outcome, adopted,
        "an adoption Core committed is answered as committed"
    );
    // Under an operation nothing committed, the error is the refusal.
    let never = seam
        .after_core_error(
            &ChangeCommit::new(
                &mob,
                &operation("adopt-never"),
                &host,
                consent,
                &adopt.request,
            ),
            late(),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(
        refusal_of(&never.outcome).0,
        "admission_unsettled",
        "{never:?}"
    );

    // The update, the same way.
    let before = rig.digest(HOST_A).await;
    let renamed = rig
        .change(
            &host,
            "update-1",
            IdentityChangeSpec::Update(
                serde_json::from_value(json!({
                    "name": HOST_A, "expected_spec_digest": before.as_str(),
                    "set": {"display_name": "Renamed"},
                }))
                .expect("an update as a surface writes it"),
            ),
        )
        .await;
    assert_eq!(renamed.token(), "done", "{renamed:?}");
    let profiles: std::collections::BTreeSet<String> = [
        "worker".to_owned(),
        "planner".to_owned(),
        "runner".to_owned(),
    ]
    .into();
    let peers = BTreeMap::new();
    let spec: UpdateIdentitySpec = serde_json::from_value(json!({
        "identity": HOST_A,
        "expected_spec_digest": before.as_str(),
        "set": {"display_name": "Renamed"},
    }))
    .expect("an update");
    let update = normalize_update(
        &policy,
        &RequestContext {
            requester: &facts,
            profiles: &profiles,
            peers: &peers,
        },
        RequestEnvelope::default(),
        &IdentityEntryFacts::new(HOST_A, before.clone(), Some(1), "worker", BTreeMap::new()),
        &spec,
    )
    .expect("the update is allowed");
    let consent = consent_of_plan(&update.plan).expect("the rules allow it");
    let answered = seam
        .after_core_error(
            &ChangeCommit::new(
                &mob,
                &operation("update-1"),
                &host,
                consent,
                &update.request,
            ),
            late(),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(
        answered.outcome.token(),
        "done",
        "an update Core committed is answered as committed: {answered:?}"
    );
    assert_eq!(
        answered.outcome.agents()[0].spec_digest,
        renamed.agents()[0].spec_digest
    );
    // Another request under the update's operation is not that update.
    let reused = seam
        .after_core_error(
            &ChangeCommit::new(&mob, &operation("update-1"), &host, consent, &adopt.request),
            late(),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(
        refusal_of(&reused.outcome).0,
        "operation_reused",
        "{reused:?}"
    );
    rig.shutdown().await;
}

/// One request id names two operations for two requesters: the host and a
/// person that both choose `r-1` commit two changes, each requester's retry
/// answers its own, and each agent's record names who asked for it. A
/// requester's own id under another request is `operation_reused`.
#[tokio::test(flavor = "multi_thread")]
async fn one_request_id_names_two_operations_for_two_requesters() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let person = ChangeRequester::human("person-1");
    let alpha = || create_of(json!([{"name": "alpha", "profile": "worker"}]));
    let beta = || create_of(json!([{"name": "beta", "profile": "worker"}]));

    let first = rig.change(&host, "r-1", alpha()).await;
    let second = rig.change(&person, "r-1", beta()).await;
    assert_eq!(first.token(), "done", "{first:?}");
    assert_eq!(second.token(), "done", "{second:?}");
    assert_ne!(
        first.operation_id(),
        second.operation_id(),
        "two operations"
    );
    assert_eq!(first.agents()[0].name, "alpha");
    assert_eq!(second.agents()[0].name, "beta");

    assert_eq!(
        rig.change(&host, "r-1", alpha()).await,
        first,
        "the host's retry"
    );
    assert_eq!(
        rig.change(&person, "r-1", beta()).await,
        second,
        "the person's retry"
    );
    let reused = rig.change(&person, "r-1", alpha()).await;
    assert_eq!(refusal_of(&reused).0, "operation_reused", "{reused:?}");

    let alpha = rig.agent("alpha").await.expect("alpha exists");
    let asked = alpha.agent.provenance.expect("its record says who asked");
    assert_eq!(asked.requester_kind, RequesterKind::Host);
    assert_eq!(asked.requester, "ops");
    let beta = rig.agent("beta").await.expect("beta exists");
    let asked = beta.agent.provenance.expect("its record says who asked");
    assert_eq!(asked.requester_kind, RequesterKind::Human);
    assert_eq!(asked.requester, "person-1");

    // The id of a committed operation names its request only: another
    // kind of change of the same agent under it, and the same kind of
    // change of another agent, are `operation_reused`, also where the new
    // request can no longer be judged against its agent (the agent was
    // removed, or the digest it names is not the agent's).
    let digest = alpha.agent.spec_digest.clone();
    let removed = rig
        .change(
            &host,
            "remove-1",
            IdentityChangeSpec::Remove(agent_ref("alpha", &digest)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");
    let other_kind = rig
        .change(
            &host,
            "remove-1",
            IdentityChangeSpec::Archive(agent_ref("alpha", &digest)),
        )
        .await;
    assert_eq!(
        refusal_of(&other_kind).0,
        "operation_reused",
        "{other_kind:?}"
    );
    let other_agent = rig
        .change(
            &host,
            "remove-1",
            IdentityChangeSpec::Remove(agent_ref("beta", &digest)),
        )
        .await;
    assert_eq!(
        refusal_of(&other_agent).0,
        "operation_reused",
        "{other_agent:?}"
    );
    assert!(rig.agent("beta").await.is_some(), "beta is not removed");
    rig.shutdown().await;
}

/// An agent asks for a change as itself, read from its own record: an
/// agent of a profile with the mob tools is admitted by its ordinary grant
/// and by the rule that selects its profile, one without the mob tools is
/// refused by its grant, and no agent changes itself.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_requester_is_judged_by_its_own_profile_and_never_changes_itself() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let created = rig
        .change(
            &planner,
            "r-1",
            create_of(json!([{"name": "scout", "profile": "worker"}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    let scout = rig.agent("scout").await.expect("scout exists");
    let asked = scout.agent.provenance.expect("its record says who asked");
    assert_eq!(asked.requester_kind, RequesterKind::Agent);
    assert_eq!(asked.requester, PLANNER);

    // An agent without the mob tools holds no grant for any profile: asked
    // for by its recorded identity, Core answers that it holds none.
    let worker = ChangeRequester::agent_recorded(HOST_A);
    let refused = rig
        .change(
            &worker,
            "r-1",
            create_of(json!([{"name": "other", "profile": "worker"}])),
        )
        .await;
    assert_eq!(refusal_of(&refused).0, "grant_revoked", "{refused:?}");
    assert!(rig.agent("other").await.is_none(), "nothing was created");

    // No agent changes itself, whatever the change.
    let scout_requester = ChangeRequester::agent_recorded("scout");
    let digest = scout.agent.spec_digest.clone();
    for (request_id, change) in [
        (
            "self-archive",
            IdentityChangeSpec::Archive(agent_ref("scout", &digest)),
        ),
        (
            "self-unarchive",
            IdentityChangeSpec::Unarchive(agent_ref("scout", &digest)),
        ),
        (
            "self-remove",
            IdentityChangeSpec::Remove(agent_ref("scout", &digest)),
        ),
    ] {
        let refused = rig.change(&scout_requester, request_id, change).await;
        assert_eq!(
            refusal_of(&refused).0,
            "self_change_refused",
            "{request_id}: {refused:?}"
        );
    }
    // An agent's call carries no proposer: that is the host plane's.
    let mut proposed: CreateAgents =
        serde_json::from_value(json!({"agents": [{"name": "third", "profile": "worker"}]}))
            .unwrap();
    proposed.proposer = Some("somebody".to_owned());
    let refused = rig
        .change(&planner, "r-2", IdentityChangeSpec::Create(proposed))
        .await;
    assert_eq!(
        refusal_of(&refused),
        ("invalid_request".to_owned(), Some("proposer".to_owned())),
        "{refused:?}"
    );
    rig.shutdown().await;
}

/// The policy judges an agent's change as the identity its surface
/// attributed to the call, and Core reads the grant of the member of the
/// session the call ran in and records that member as the requester: the
/// two are one agent. A call attributed to one agent in the session of
/// another is refused `invalid_request`, naming no field, before Core is
/// asked for a grant, and nothing is created. The session's own member is
/// admitted by its grant.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_call_attributed_to_another_agent_than_its_sessions_member_is_refused() {
    use meerkat_meta::identity_creation::{
        ChangeCommit, CoreChangeExecutor, IdentityChangeExecutor, RequestContext, RequestEnvelope,
        RequesterFacts, consent_of_plan, core_member_name, normalize_create,
    };

    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch(temp.path(), false).await;
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [
            {"change": ["create"], "requester": {"kind": "host"},
             "target": {"profile": ["worker", "planner"]}, "outcome": {"kind": "allow"}},
            {"change": ["create"],
             "requester": {"kind": "agent", "profile": ["worker", "planner"]},
             "target": {"profile": ["worker"]}, "outcome": {"kind": "allow"}},
        ]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    let policy = Arc::new(policy);
    assert!(runtime.attach_identity_policy(Arc::clone(&policy), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let host = ChangeRequester::host("ops");

    // An agent with the mob tools whose first message runs: its session is
    // built, and holds its grant. And an agent without them.
    let created = rig
        .change(
            &host,
            "create-1",
            create_of(json!([
                {"name": "chief", "profile": "planner", "first_message": "Begin the day."},
                {"name": "scout", "profile": "worker"},
            ])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    assert!(
        rig.asked("Begin the day.").await,
        "the chief's first message runs"
    );
    let mob = rig.runtime.mob_handle();
    let chief = core_member_name("chief").expect("a member name");
    let session = match mob.identity_entry(&chief) {
        Ok(meerkat_mob::IdentityEntryRead::Entry(view)) => match view.standing {
            meerkat_mob::EntryStanding::Seated(seated) => {
                seated.session_id.expect("the chief has a session")
            }
            _ => panic!("the chief is seated"),
        },
        _ => panic!("the chief is an entry of the mob"),
    };
    assert_eq!(
        mob.member_of_session(&session)
            .await
            .map(|(member, _)| member),
        Some(chief),
        "the session is the chief's"
    );

    // The chief in its own session is admitted by its grant.
    let own = ChangeRequester::agent_session("chief", session.clone());
    let answered = rig
        .change(
            &own,
            "r-1",
            create_of(json!([{"name": "fourth", "profile": "worker"}])),
        )
        .await;
    assert_eq!(answered.token(), "done", "{answered:?}");

    // Attributed to scout, in the chief's session.
    let crossed = ChangeRequester::agent_session("scout", session.clone());
    let refused = rig
        .change(
            &crossed,
            "r-1",
            create_of(json!([{"name": "third", "profile": "worker"}])),
        )
        .await;
    assert_eq!(
        refusal_of(&refused),
        ("invalid_request".to_owned(), None),
        "{refused:?}"
    );
    assert!(rig.agent("third").await.is_none(), "nothing was created");

    // The seam asks again, for a caller that reaches it another way than
    // through the family: the same create committed there is refused the
    // same, and nothing is created; the session's own member is admitted.
    let seam = CoreChangeExecutor::new();
    let profiles: std::collections::BTreeSet<String> = [
        "worker".to_owned(),
        "planner".to_owned(),
        "runner".to_owned(),
    ]
    .into();
    let peers = BTreeMap::new();
    let create_as = |identity: &str, profile: &str, name: &str| {
        let create: CreateAgents =
            serde_json::from_value(json!({"agents": [{"name": name, "profile": "worker"}]}))
                .expect("a create as a surface writes it");
        normalize_create(
            &policy,
            &RequestContext {
                requester: &RequesterFacts::agent(identity, profile, BTreeMap::new()),
                profiles: &profiles,
                peers: &peers,
            },
            RequestEnvelope::default(),
            &create.to_create_specs().expect("the agents of a create"),
        )
        .expect("the create is allowed")
    };
    let request = create_as("scout", "worker", "fifth");
    let operation = OperationId::for_request(&crossed.recorded(), "seam-1").expect("an id");
    let refused = seam
        .commit(ChangeCommit::new(
            &mob,
            &operation,
            &crossed,
            consent_of_plan(&request.plan).expect("the rules allow it"),
            &request.request,
        ))
        .await
        .expect("a typed outcome");
    assert_eq!(
        refusal_of(&refused.outcome),
        ("invalid_request".to_owned(), None),
        "{refused:?}"
    );
    assert!(rig.agent("fifth").await.is_none(), "nothing was created");
    let request = create_as("chief", "planner", "fifth");
    let own = ChangeRequester::agent_session("chief", session);
    let operation = OperationId::for_request(&own.recorded(), "seam-1").expect("an id");
    let admitted = seam
        .commit(ChangeCommit::new(
            &mob,
            &operation,
            &own,
            consent_of_plan(&request.plan).expect("the rules allow it"),
            &request.request,
        ))
        .await
        .expect("a typed outcome");
    assert_eq!(admitted.outcome.token(), "done", "{admitted:?}");
    rig.shutdown().await;
}

/// A person is never asked to decide a call whose attribution is not its
/// session's member: under a rule that needs approval, a create attributed
/// to one agent in the session of another is refused `invalid_request` at
/// once, before anything is held. No decision holds its operation, and
/// nothing is created. The same create by the session's own member is
/// held for a person, as the rule says.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_attributed_to_another_agent_than_its_sessions_member_is_never_held() {
    use meerkat_meta::identity_creation::core_member_name;

    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [
            {"change": ["create"], "requester": {"kind": "host"},
             "target": {"profile": ["worker", "planner"]}, "outcome": {"kind": "allow"}},
            {"change": ["create"],
             "requester": {"kind": "agent", "profile": ["worker", "planner"]},
             "target": {"profile": ["worker"]}, "outcome": approval},
        ]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let host = ChangeRequester::host("ops");
    let created = rig
        .change(
            &host,
            "create-1",
            create_of(json!([
                {"name": "chief", "profile": "planner", "first_message": "Begin the day."},
                {"name": "scout", "profile": "worker"},
            ])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    assert!(
        rig.asked("Begin the day.").await,
        "the chief's first message runs"
    );
    let mob = rig.runtime.mob_handle();
    let chief = core_member_name("chief").expect("a member name");
    let session = match mob.identity_entry(&chief) {
        Ok(meerkat_mob::IdentityEntryRead::Entry(view)) => match view.standing {
            meerkat_mob::EntryStanding::Seated(seated) => {
                seated.session_id.expect("the chief has a session")
            }
            _ => panic!("the chief is seated"),
        },
        _ => panic!("the chief is an entry of the mob"),
    };

    // Attributed to scout, in the chief's session: refused at once.
    let crossed = ChangeRequester::agent_session("scout", session.clone());
    let refused = rig
        .change(
            &crossed,
            "r-1",
            create_of(json!([{"name": "third", "profile": "worker"}])),
        )
        .await;
    assert_eq!(
        refusal_of(&refused),
        ("invalid_request".to_owned(), None),
        "{refused:?}"
    );
    let unheld = rig
        .family()
        .read(
            &mob,
            &host,
            IdentityRead::Operation(
                OperationId::for_request(&crossed.recorded(), "r-1").expect("a request id"),
            ),
        )
        .await;
    assert!(
        matches!(
            unheld,
            Ok(IdentityReadAnswer::Operation(OperationState::Unknown))
        ),
        "no decision holds a refused call: {unheld:?}"
    );
    assert!(rig.agent("third").await.is_none(), "nothing was created");

    // The session's own member, under the same rule, is held for a person.
    let own = ChangeRequester::agent_session("chief", session);
    let held = rig
        .change(
            &own,
            "r-1",
            create_of(json!([{"name": "fourth", "profile": "worker"}])),
        )
        .await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    rig.shutdown().await;
}

/// A person is never asked to decide a call made in a session no member
/// of the mob holds: under a rule that needs approval, an agent's create
/// and its plan in such a session are refused `invalid_request` at once.
/// No decision holds the operation, and nothing is created. The same
/// agent, asked for by its recorded identity, is held for a person, as
/// the rule says.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_call_in_a_session_no_member_holds_is_never_held() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [
            {"change": ["create"],
             "requester": {"kind": "agent", "profile": ["worker", "planner"]},
             "target": {"profile": ["worker"]}, "outcome": approval},
        ]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let mob = rig.runtime.mob_handle();
    let third = || create_of(json!([{"name": "third", "profile": "worker"}]));

    let stray = ChangeRequester::agent_session(PLANNER, meerkat_core::SessionId::new());
    let refused = rig.change(&stray, "r-1", third()).await;
    assert_eq!(
        refusal_of(&refused),
        ("invalid_request".to_owned(), None),
        "{refused:?}"
    );
    let operation = OperationId::for_request(&stray.recorded(), "r-1").expect("a request id");
    let unheld = rig
        .family()
        .read(
            &mob,
            &ChangeRequester::host("ops"),
            IdentityRead::Operation(operation),
        )
        .await;
    assert!(
        matches!(
            unheld,
            Ok(IdentityReadAnswer::Operation(OperationState::Unknown))
        ),
        "no decision holds a refused call: {unheld:?}"
    );
    assert!(rig.agent("third").await.is_none(), "nothing was created");
    let planned = rig
        .family()
        .read(
            &mob,
            &stray,
            IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                OperationId::for_request(&stray.recorded(), "p-1").expect("a request id"),
                third(),
            ))),
        )
        .await
        .expect_err("a call in a session no member holds plans nothing");
    assert_eq!(planned.kind_token(), "invalid_request", "{planned}");

    // The same agent by its recorded identity is held for a person.
    let held = rig
        .change(&ChangeRequester::agent_recorded(PLANNER), "r-2", third())
        .await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    rig.shutdown().await;
}

/// A withdrawal is admitted as a change is. A call attributed to the
/// agent whose change is held, made in another agent's session, withdraws
/// nothing (`invalid_request`); a member private to a person withdraws
/// nothing (`private_requester`); and of the host only its operator
/// withdraws: a host surface that is not the operator is answered
/// `decision_not_found` by the family itself. The change stays held until
/// the agent that asked for it, in its own session, withdraws it; the
/// host's operator withdraws any.
#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawal_is_admitted_as_a_change_is() {
    use meerkat_meta::identity_creation::{WithdrawRequest, core_member_name};

    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    let approval = json!({"kind": "require_approval", "approver": {"id": APPROVERS}});
    let policy = IdentityCreationPolicy::parse(&json!({
        "enabled": true,
        "approval": {"rules": [
            {"change": ["create"], "requester": {"kind": "host"},
             "target": {"profile": ["worker", "planner"]}, "outcome": {"kind": "allow"}},
            {"change": ["create"],
             "requester": {"kind": "agent", "profile": ["worker", "planner"]},
             "target": {"profile": ["worker"]}, "outcome": approval},
        ]},
    }))
    .expect("the policy parses")
    .expect("the policy is enabled");
    assert!(runtime.attach_identity_policy(Arc::new(policy), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let host = ChangeRequester::host("ops");
    let created = rig
        .change(
            &host,
            "create-1",
            create_of(json!([
                {"name": "chief", "profile": "planner", "first_message": "Begin the day."},
                {"name": "second", "profile": "planner", "first_message": "Begin the night."},
            ])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    assert!(rig.asked("Begin the day.").await, "the chief runs");
    assert!(rig.asked("Begin the night.").await, "the second runs");
    let mob = rig.runtime.mob_handle();
    let session_of = |name: &str| {
        let member = core_member_name(name).expect("a member name");
        match mob.identity_entry(&member) {
            Ok(meerkat_mob::IdentityEntryRead::Entry(view)) => match view.standing {
                meerkat_mob::EntryStanding::Seated(seated) => {
                    seated.session_id.expect("the agent has a session")
                }
                _ => panic!("{name} is seated"),
            },
            _ => panic!("{name} is an entry of the mob"),
        }
    };
    let family = rig.family();
    let own = ChangeRequester::agent_session("chief", session_of("chief"));
    let held = rig
        .change(
            &own,
            "r-1",
            create_of(json!([{"name": "third", "profile": "worker"}])),
        )
        .await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    let operation = OperationId::for_request(&own.recorded(), "r-1").expect("a request id");
    let withdraw = |requester: ChangeRequester, operation: OperationId| {
        let family = Arc::clone(&family);
        let mob = mob.clone();
        async move {
            family
                .withdraw(&mob, &requester, WithdrawRequest::new(operation))
                .await
        }
    };

    // Attributed to the chief, in the second agent's session.
    let crossed = ChangeRequester::agent_session("chief", session_of("second"));
    let refused = withdraw(crossed, operation.clone())
        .await
        .expect_err("a call in another agent's session withdraws nothing");
    assert_eq!(
        (refused.kind_token(), &refused.field),
        ("invalid_request", &None),
        "{refused}"
    );
    // A member private to a person.
    let private = ChangeRequester::agent_recorded("chief").private_to_a_person(true);
    let refused = withdraw(private, operation.clone())
        .await
        .expect_err("a private member withdraws nothing");
    assert_eq!(refused.kind_token(), "private_requester", "{refused}");
    // A host surface that is not the host's operator.
    let refused = withdraw(ChangeRequester::host("console"), operation.clone())
        .await
        .expect_err("a host surface that is no operator withdraws nothing");
    assert_eq!(refused.kind_token(), "decision_not_found", "{refused}");
    let still = family
        .read(&mob, &host, IdentityRead::Operation(operation.clone()))
        .await;
    assert!(
        matches!(
            &still,
            Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome)))
                if outcome.token() == "pending_decision"
        ),
        "the change is still held: {still:?}"
    );

    // The agent that asked, in its own session, withdraws it.
    withdraw(own.clone(), operation)
        .await
        .expect("the requester withdraws its own held change");
    // The host's operator withdraws any held change.
    let held = rig
        .change(
            &own,
            "r-2",
            create_of(json!([{"name": "fourth", "profile": "worker"}])),
        )
        .await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    withdraw(
        ChangeRequester::host_operator("rpc"),
        OperationId::for_request(&own.recorded(), "r-2").expect("a request id"),
    )
    .await
    .expect("the host's operator withdraws a held change");
    assert!(rig.agent("third").await.is_none(), "nothing was created");
    assert!(rig.agent("fourth").await.is_none(), "nothing was created");
    rig.shutdown().await;
}

/// An agent reads its own operations only: the family answers another
/// requester's operation to it as one nobody asked, whatever surface the
/// call came through. The host reads every operation.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reads_its_own_operations_only() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let family = rig.family();
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let other = ChangeRequester::agent_recorded(HOST_A);
    let by_host = rig
        .change(
            &host,
            "c-1",
            create_of(json!([{"name": "scout", "profile": "worker"}])),
        )
        .await;
    assert_eq!(by_host.token(), "done", "{by_host:?}");
    let by_planner = rig
        .change(
            &planner,
            "c-1",
            create_of(json!([{"name": "gamma", "profile": "worker"}])),
        )
        .await;
    assert_eq!(by_planner.token(), "done", "{by_planner:?}");
    let of_host = OperationId::for_request(&host.recorded(), "c-1").expect("a request id");
    let of_planner = OperationId::for_request(&planner.recorded(), "c-1").expect("a request id");
    let read = |requester: &ChangeRequester, operation: &OperationId| {
        let family = Arc::clone(&family);
        let mob = mob.clone();
        let requester = requester.clone();
        let operation = operation.clone();
        async move {
            match family
                .read(&mob, &requester, IdentityRead::Operation(operation))
                .await
            {
                Ok(IdentityReadAnswer::Operation(OperationState::Outcome(outcome))) => {
                    outcome.token().to_owned()
                }
                Ok(IdentityReadAnswer::Operation(OperationState::Unknown)) => "unknown".to_owned(),
                other => panic!("an operation read answers a state: {other:?}"),
            }
        }
    };
    assert_eq!(read(&planner, &of_planner).await, "done", "its own");
    assert_eq!(read(&planner, &of_host).await, "unknown", "the host's");
    assert_eq!(
        read(&other, &of_planner).await,
        "unknown",
        "another agent's"
    );
    assert_eq!(read(&host, &of_planner).await, "done", "the host reads any");
    assert_eq!(
        read(&host, &of_host).await,
        "done",
        "the host reads its own"
    );
    rig.shutdown().await;
}

/// The label by which a host says an agent is private to a person.
const PRIVATE_TO: &str = "console.private_to";

/// A host's roster with an agent that is private to a person: the two
/// agents every row has, and `confidant`, whose labels name its person.
/// With `first_message` its first message runs at the launch, so this
/// process builds it; without, it is seated dormant and never built here.
struct RosterWithPrivate {
    first_message: bool,
}

#[async_trait]
impl RosterProvider for RosterWithPrivate {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        let mut confidant = roster_spec("confidant", "worker");
        confidant
            .labels
            .insert(PRIVATE_TO.to_owned(), "person-1".to_owned());
        if self.first_message {
            confidant.initial_message = Some("Keep this between us.".to_owned().into());
        }
        Ok(vec![
            roster_spec(HOST_A, "worker"),
            roster_spec(PLANNER, "planner"),
            confidant,
        ])
    }
}

/// The names a list of the family answers `requester`, archived agents
/// included, in name order.
async fn listed_to(
    family: &Arc<dyn IdentityFamily>,
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
) -> Vec<String> {
    let list: ListAgents = serde_json::from_value(json!({"include_archived": true}))
        .expect("a list as a surface writes it");
    match family.read(mob, requester, IdentityRead::List(list)).await {
        Ok(IdentityReadAnswer::List(page)) => {
            let mut names: Vec<String> = page.agents.into_iter().map(|agent| agent.name).collect();
            names.sort_unstable();
            names
        }
        other => panic!("a list answers a page: {other:?}"),
    }
}

/// The names a directory of the family offers `requester` as peers, in
/// name order.
async fn offered_to(
    family: &Arc<dyn IdentityFamily>,
    mob: &meerkat_mob::MobHandle,
    requester: &ChangeRequester,
) -> Vec<String> {
    match family
        .read(
            mob,
            requester,
            IdentityRead::Directory(ReadDirectory::default()),
        )
        .await
    {
        Ok(IdentityReadAnswer::Directory(page)) => {
            let mut names: Vec<String> = page.peers.into_iter().map(|peer| peer.name).collect();
            names.sort_unstable();
            names
        }
        other => panic!("a directory answers a page: {other:?}"),
    }
}

/// An agent is shown no agent that is private to a person, on any read of
/// the family: it is not listed, the directory does not offer it, a get
/// and a plan of it answer as for a name no agent holds, and it is no peer
/// (`peer_unknown`). The rule is the family's own: the host, and a person
/// whose view of the mob shows the agent, read it as before, and a person
/// whose view does not show it does not.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_shown_no_agent_that_is_private_to_a_person() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch_roster(
        temp.path(),
        &fresh_mob_id(),
        false,
        false,
        Arc::new(RosterWithPrivate {
            first_message: true,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    assert!(
        rig.asked("Keep this between us.").await,
        "the private agent's first message runs"
    );
    let family = rig.family();
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let person = ChangeRequester::human("person-1");
    let everyone = vec![
        "confidant".to_owned(),
        HOST_A.to_owned(),
        PLANNER.to_owned(),
    ];
    let others = vec![HOST_A.to_owned(), PLANNER.to_owned()];
    // The host reads every agent.
    assert_eq!(listed_to(&family, &mob, &host).await, everyone);
    assert_eq!(offered_to(&family, &mob, &host).await, everyone);

    // An agent is shown the others only.
    assert_eq!(listed_to(&family, &mob, &planner).await, others);
    assert_eq!(offered_to(&family, &mob, &planner).await, others);
    let got = family
        .read(
            &mob,
            &planner,
            IdentityRead::Get(GetAgent::new("confidant")),
        )
        .await
        .expect_err("an agent gets no private agent");
    let absent = family
        .read(&mob, &planner, IdentityRead::Get(GetAgent::new("nobody")))
        .await
        .expect_err("a name no agent holds");
    assert_eq!(got.kind_token(), "identity_unknown", "{got}");
    assert_eq!(
        (got.kind_token(), &got.field),
        (absent.kind_token(), &absent.field),
        "nothing tells the two apart"
    );
    let named = rig
        .change(
            &planner,
            "peer-1",
            create_of(json!([{"name": "gamma", "profile": "worker", "peers": ["confidant"]}])),
        )
        .await;
    assert_eq!(
        refusal_of(&named),
        (
            "peer_unknown".to_owned(),
            Some("agents[0].peers[0]".to_owned())
        ),
        "{named:?}"
    );
    assert!(rig.agent("gamma").await.is_none(), "nothing was created");

    // A person whose view of the mob shows the agent reads it, and one
    // whose view does not show it does not: what a view shows is its own.
    let shown = rig
        .runtime
        .identity_family_seen_by(Arc::new(SeesOnly(&["confidant", HOST_A, PLANNER])))
        .expect("the family as a caller that sees every agent");
    assert_eq!(listed_to(&shown, &mob, &person).await, everyone);
    assert_eq!(offered_to(&shown, &mob, &person).await, everyone);
    let hidden = rig
        .runtime
        .identity_family_seen_by(Arc::new(SeesOnly(&[HOST_A, PLANNER])))
        .expect("the family as a caller that sees the two others");
    assert_eq!(listed_to(&hidden, &mob, &person).await, others);
    assert_eq!(offered_to(&hidden, &mob, &person).await, others);
    rig.shutdown().await;
}

/// Who is private to a person is said by the agent's own record, not by
/// what this process happened to build: a private agent that is seated
/// dormant and never ran here is shown to no agent either. It is not
/// listed, the directory does not offer it, it is no peer, and a get, a
/// plan and every kind of change of it answer an agent exactly as a name
/// no agent holds. The host still reads it.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_shown_no_private_agent_that_never_ran() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch_roster(
        temp.path(),
        &fresh_mob_id(),
        false,
        false,
        Arc::new(RosterWithPrivate {
            first_message: false,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let family = rig.family();
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let everyone = vec![
        "confidant".to_owned(),
        HOST_A.to_owned(),
        PLANNER.to_owned(),
    ];
    let others = vec![HOST_A.to_owned(), PLANNER.to_owned()];

    assert_eq!(listed_to(&family, &mob, &host).await, everyone);
    let digest = rig.digest("confidant").await;
    assert!(
        !rig.was_asked("Keep this between us."),
        "the private agent never ran here"
    );

    // The reads.
    assert_eq!(listed_to(&family, &mob, &planner).await, others);
    assert_eq!(offered_to(&family, &mob, &planner).await, others);
    let got = family
        .read(
            &mob,
            &planner,
            IdentityRead::Get(GetAgent::new("confidant")),
        )
        .await
        .expect_err("an agent gets no private agent");
    let absent = family
        .read(&mob, &planner, IdentityRead::Get(GetAgent::new("nobody")))
        .await
        .expect_err("a name no agent holds");
    assert_eq!(got.kind_token(), "identity_unknown", "{got}");
    assert_eq!(
        (got.kind_token(), &got.field),
        (absent.kind_token(), &absent.field),
        "nothing tells the two apart"
    );

    // A peer of a change.
    let named = rig
        .change(
            &planner,
            "peer-1",
            create_of(json!([{"name": "gamma", "profile": "worker", "peers": ["confidant"]}])),
        )
        .await;
    assert_eq!(
        refusal_of(&named),
        (
            "peer_unknown".to_owned(),
            Some("agents[0].peers[0]".to_owned())
        ),
        "{named:?}"
    );

    // A plan and every kind of change of it, as of a name no agent holds.
    let changes = |name: &str| {
        vec![
            (
                "update",
                IdentityChangeSpec::Update(
                    serde_json::from_value(json!({
                        "name": name, "expected_spec_digest": digest.as_str(),
                        "set": {"display_name": "Friend"},
                    }))
                    .expect("an update as a surface writes it"),
                ),
            ),
            (
                "archive",
                IdentityChangeSpec::Archive(agent_ref(name, &digest)),
            ),
            (
                "unarchive",
                IdentityChangeSpec::Unarchive(agent_ref(name, &digest)),
            ),
            (
                "remove",
                IdentityChangeSpec::Remove(agent_ref(name, &digest)),
            ),
            ("adopt", IdentityChangeSpec::Adopt(agent_ref(name, &digest))),
        ]
    };
    for ((kind, private), (_, unheld)) in changes("confidant").into_iter().zip(changes("nobody")) {
        let planned = family
            .read(
                &mob,
                &planner,
                IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                    OperationId::for_request(&planner.recorded(), &format!("plan-{kind}"))
                        .expect("a request id"),
                    private.clone(),
                ))),
            )
            .await
            .expect_err("an agent plans no change of a private agent");
        assert_eq!(
            planned.kind_token(),
            "identity_unknown",
            "{kind}: {planned}"
        );
        let refused = rig.change(&planner, &format!("c-{kind}"), private).await;
        let absent = rig.change(&planner, &format!("n-{kind}"), unheld).await;
        assert_eq!(
            refusal_of(&refused).0,
            "identity_unknown",
            "{kind}: {refused:?}"
        );
        assert_eq!(
            refusal_of(&refused),
            refusal_of(&absent),
            "{kind}: nothing tells the two apart"
        );
    }
    assert_eq!(
        rig.digest("confidant").await,
        digest,
        "nothing changed the private agent"
    );
    rig.shutdown().await;
}

/// The requester's side of the same rule: a private agent that is seated
/// dormant and never ran here asks for no change and plans none. Its own
/// record says whom it is private to; nothing this process built has to.
/// An agent private to no one is admitted on the same launch.
#[tokio::test(flavor = "multi_thread")]
async fn a_private_agent_that_never_ran_asks_for_no_change() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch_roster(
        temp.path(),
        &fresh_mob_id(),
        false,
        false,
        Arc::new(RosterWithPrivate {
            first_message: false,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let mut rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let confidant = ChangeRequester::agent_recorded("confidant");
    let gamma = || create_of(json!([{"name": "gamma", "profile": "worker"}]));
    let refused = rig.change(&confidant, "r-1", gamma()).await;
    assert_eq!(
        refusal_of(&refused),
        ("private_requester".to_owned(), None),
        "{refused:?}"
    );
    assert!(rig.agent("gamma").await.is_none(), "nothing was created");
    let planned = rig
        .family()
        .read(
            &rig.runtime.mob_handle(),
            &confidant,
            IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                OperationId::for_request(&confidant.recorded(), "r-2").expect("a request id"),
                gamma(),
            ))),
        )
        .await
        .expect_err("a private agent plans no change");
    assert_eq!(planned.kind_token(), "private_requester", "{planned}");
    assert!(
        !rig.was_asked("Keep this between us."),
        "the private agent never ran here"
    );

    // An agent that is private to no one is admitted: the refusal was
    // about whom the requester is private to.
    let created = rig
        .change(&ChangeRequester::agent_recorded(PLANNER), "r-1", gamma())
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    rig.shutdown().await;
}

/// Who asked for an agent is shown to an agent only while the asker's own
/// record can be read and shows it: once the asker is removed, its record
/// says nothing any more, so an agent is not told its name. The host
/// reads who asked as before.
#[tokio::test(flavor = "multi_thread")]
async fn who_asked_for_an_agent_is_not_shown_to_an_agent_once_the_asker_cannot_be_read() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch(temp.path(), false).await;
    let changes = json!(["create", "archive", "remove"]);
    let rule = |requester: Value| {
        json!({"change": changes, "requester": requester,
               "target": {"profile": ["worker", "planner"]}, "outcome": {"kind": "allow"}})
    };
    let policy = Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "approval": {"rules": [
                rule(json!({"kind": "host"})),
                rule(json!({"kind": "agent", "profile": ["planner"]})),
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    );
    assert!(runtime.attach_identity_policy(policy, IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let family = rig.family();
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let made = rig
        .change(
            &host,
            "maker-1",
            create_of(json!([{"name": "maker", "profile": "planner"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let created = rig
        .change(
            &ChangeRequester::agent_recorded("maker"),
            "scout-1",
            create_of(json!([{"name": "scout", "profile": "worker"}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    let asked_by = |requester: ChangeRequester| {
        let family = Arc::clone(&family);
        let mob = mob.clone();
        async move {
            match family
                .read(&mob, &requester, IdentityRead::Get(GetAgent::new("scout")))
                .await
            {
                Ok(IdentityReadAnswer::Get(record)) => {
                    record.agent.provenance.map(|asked| asked.requester)
                }
                other => panic!("a get answers one agent: {other:?}"),
            }
        }
    };
    assert_eq!(
        asked_by(planner.clone()).await.as_deref(),
        Some("maker"),
        "an agent that is shown the asker reads who asked"
    );

    let archived = rig
        .change(
            &host,
            "maker-2",
            IdentityChangeSpec::Archive(agent_ref("maker", &rig.digest("maker").await)),
        )
        .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    let removed = rig
        .change(
            &host,
            "maker-3",
            IdentityChangeSpec::Remove(agent_ref("maker", &rig.digest("maker").await)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");
    assert!(rig.agent("maker").await.is_none(), "the asker is removed");

    assert_eq!(
        asked_by(planner).await,
        None,
        "an agent is not told an asker whose record cannot be read"
    );
    assert_eq!(
        asked_by(host).await.as_deref(),
        Some("maker"),
        "the host reads who asked"
    );
    rig.shutdown().await;
}

/// No change of the family adds or removes the label that says an agent
/// is private to a person: it is the host's own, and what an agent is
/// shown goes by it. A create that carries it, an update that sets it and
/// an update that removes it are each refused `reserved_key`, also for an
/// agent that was adopted with the label, and the agent stays hidden from
/// agents.
#[tokio::test(flavor = "multi_thread")]
async fn no_change_adds_or_removes_the_label_that_says_an_agent_is_private() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch_roster(
        temp.path(),
        &fresh_mob_id(),
        false,
        false,
        Arc::new(RosterWithPrivate {
            first_message: false,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let family = rig.family();
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    let reserved = |outcome: &IdentityOutcome| refusal_of(outcome).0 == "reserved_key";
    let update = |name: &str, digest: &Sha256Digest, set: Value| {
        IdentityChangeSpec::Update(
            serde_json::from_value(json!({
                "name": name, "expected_spec_digest": digest.as_str(), "set": set,
            }))
            .expect("an update as a surface writes it"),
        )
    };

    // A create that carries the label.
    let created = rig
        .change(
            &host,
            "c-1",
            create_of(json!([{"name": "gamma", "profile": "worker",
                              "labels": {PRIVATE_TO: "person-2"}}])),
        )
        .await;
    assert!(reserved(&created), "{created:?}");
    assert!(rig.agent("gamma").await.is_none(), "nothing was created");

    // An update that sets it, and one that removes it, on an agent made at
    // run time.
    let made = rig
        .change(
            &host,
            "c-2",
            create_of(json!([{"name": "gamma", "profile": "worker"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let digest = rig.digest("gamma").await;
    let set = rig
        .change(
            &host,
            "u-1",
            update(
                "gamma",
                &digest,
                json!({"labels": {PRIVATE_TO: "person-2"}}),
            ),
        )
        .await;
    assert!(reserved(&set), "{set:?}");
    assert_eq!(rig.digest("gamma").await, digest, "nothing changed gamma");

    // An agent adopted with the label keeps it: no update removes it, and
    // agents are still not shown the agent.
    let adopted = rig
        .change(
            &host,
            "a-1",
            IdentityChangeSpec::Adopt(agent_ref("confidant", &rig.digest("confidant").await)),
        )
        .await;
    assert_eq!(adopted.token(), "done", "{adopted:?}");
    let digest = rig.digest("confidant").await;
    let removed = rig
        .change(
            &host,
            "u-3",
            update("confidant", &digest, json!({"labels_remove": [PRIVATE_TO]})),
        )
        .await;
    assert_eq!(
        refusal_of(&removed),
        (
            "reserved_key".to_owned(),
            Some("set.labels_remove".to_owned())
        ),
        "{removed:?}"
    );
    assert_eq!(
        rig.digest("confidant").await,
        digest,
        "nothing changed the private agent"
    );
    // Naming the label for removal is refused on an agent that does not
    // hold it, too.
    let removed = rig
        .change(
            &host,
            "u-2",
            update(
                "gamma",
                &rig.digest("gamma").await,
                json!({"labels_remove": [PRIVATE_TO]}),
            ),
        )
        .await;
    assert_eq!(
        refusal_of(&removed),
        (
            "reserved_key".to_owned(),
            Some("set.labels_remove".to_owned())
        ),
        "{removed:?}"
    );
    let mut shown = vec!["gamma".to_owned(), HOST_A.to_owned(), PLANNER.to_owned()];
    shown.sort_unstable();
    assert_eq!(
        listed_to(&family, &mob, &planner).await,
        shown,
        "an agent is still not shown the private agent"
    );
    rig.shutdown().await;
}

/// A taken name cannot be created, whoever asks: one namespace holds
/// every name. To a requester that is not shown every agent (an agent; a
/// person whose view of the mob hides some) the refusal says only that the
/// name is taken, with one holder token whatever holds it: an agent it is
/// not shown, an agent it is shown, or a removed agent's name. The host
/// reads what holds the name.
#[tokio::test(flavor = "multi_thread")]
async fn a_taken_name_tells_a_requester_of_limited_sight_nothing_of_its_holder() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, asked, fail_next_session) = launch_roster(
        temp.path(),
        &fresh_mob_id(),
        false,
        false,
        Arc::new(RosterWithPrivate {
            first_message: false,
        }),
    )
    .await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let rig = Rig {
        runtime,
        asked,
        step: Arc::new(RecordingStep::default()),
        fail_next_session,
    };
    let mob = rig.runtime.mob_handle();
    let host = ChangeRequester::host("ops");
    let planner = ChangeRequester::agent_recorded(PLANNER);
    // A removed agent's name.
    let made = rig
        .change(
            &host,
            "t-1",
            create_of(json!([{"name": "former", "profile": "worker"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let archived = rig
        .change(
            &host,
            "t-2",
            IdentityChangeSpec::Archive(agent_ref("former", &rig.digest("former").await)),
        )
        .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    let removed = rig
        .change(
            &host,
            "t-3",
            IdentityChangeSpec::Remove(agent_ref("former", &rig.digest("former").await)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");

    // What a refused create says of the name: the kind and the holder.
    let taken = |outcome: IdentityOutcome| {
        let data = outcome
            .refusal()
            .unwrap_or_else(|| panic!("the create is refused: {outcome:?}"))
            .to_data();
        json!({"kind": data["kind"], "by": data["by"]})
    };
    let create = |name: &str| create_of(json!([{"name": name, "profile": "worker"}]));
    let one = json!({"kind": "name_taken", "by": "identity"});
    // An agent: the private agent it is not shown, an agent it is shown,
    // and the removed name read alike.
    for (request_id, name) in [("n-1", "confidant"), ("n-2", HOST_A), ("n-3", "former")] {
        let refused = rig.change(&planner, request_id, create(name)).await;
        assert_eq!(taken(refused), one, "an agent, under {name}");
    }
    // A person whose view of the mob hides some agents.
    let hidden = rig
        .runtime
        .identity_family_seen_by(Arc::new(SeesOnly(&[HOST_A, PLANNER])))
        .expect("the family as a caller that sees the two others");
    let person = ChangeRequester::human("person-2");
    for (request_id, name) in [("n-1", "confidant"), ("n-2", HOST_A), ("n-3", "former")] {
        let operation_id =
            OperationId::for_request(&person.recorded(), request_id).expect("a request id");
        let refused = hidden
            .change(
                &mob,
                &person,
                IdentityChangeCall::new(operation_id, create(name)),
            )
            .await;
        assert_eq!(
            taken(refused),
            one,
            "a person of limited sight, under {name}"
        );
    }
    // The host reads what holds the name.
    let refused = rig.change(&host, "n-3", create("former")).await;
    assert_eq!(
        taken(refused),
        json!({"kind": "name_taken", "by": "removed"}),
        "the host, under the removed name"
    );
    let refused = rig.change(&host, "n-1", create("confidant")).await;
    assert_eq!(
        taken(refused),
        json!({"kind": "name_taken", "by": "identity"}),
        "the host, under an agent's name"
    );
    rig.shutdown().await;
}

/// A member private to a person asks for no change of agents: the family
/// refuses it `private_requester` before anything is read of its request,
/// for a change and for a plan, and nothing is created.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_private_to_a_person_asks_for_no_change() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let private = ChangeRequester::agent_recorded(PLANNER).private_to_a_person(true);
    let refused = rig
        .change(
            &private,
            "r-1",
            create_of(json!([{"name": "confidant", "profile": "worker"}])),
        )
        .await;
    assert_eq!(
        refusal_of(&refused),
        ("private_requester".to_owned(), None),
        "{refused:?}"
    );
    assert!(
        rig.agent("confidant").await.is_none(),
        "nothing was created"
    );
    // The refusal comes before anything is read, the requester's own
    // record included: a private member whose name no agent holds is
    // refused for being private, not for its name.
    let stranger = ChangeRequester::agent_recorded("nobody").private_to_a_person(true);
    let refused = rig
        .change(
            &stranger,
            "r-1",
            create_of(json!([{"name": "confidant", "profile": "worker"}])),
        )
        .await;
    assert_eq!(
        refusal_of(&refused),
        ("private_requester".to_owned(), None),
        "{refused:?}"
    );

    let operation_id = OperationId::for_request(&private.recorded(), "r-2").unwrap();
    let planned = rig
        .family()
        .read(
            &rig.runtime.mob_handle(),
            &private,
            IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                operation_id,
                create_of(json!([{"name": "confidant", "profile": "worker"}])),
            ))),
        )
        .await
        .expect_err("a private member plans no change");
    assert_eq!(planned.kind_token(), "private_requester", "{planned}");

    // The same member, not private, is admitted: the refusal was about
    // whom it is private to and nothing else.
    let open = ChangeRequester::agent_recorded(PLANNER);
    let created = rig
        .change(
            &open,
            "r-1",
            create_of(json!([{"name": "confidant", "profile": "worker"}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    rig.shutdown().await;
}

/// After an update that changed an agent's instructions the family asks
/// the instruction step with the text before and the text now, and puts its
/// answer on the agent's outcome; an update that names no instructions
/// says nothing of them and asks nothing. A removal tells the step the
/// agent was removed; an archive tells it nothing.
#[tokio::test(flavor = "multi_thread")]
async fn an_instructions_update_asks_the_instruction_step_and_a_removal_tells_it() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let created = rig
        .change(
            &host,
            "create-1",
            create_of(json!([{"name": "scout", "profile": "worker",
                              "instructions": ["Watch the queue."]}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");
    let update = |digest: &Sha256Digest, set: Value| {
        IdentityChangeSpec::Update(
            serde_json::from_value(json!({
                "name": "scout", "expected_spec_digest": digest.as_str(), "set": set,
            }))
            .expect("an update as a surface writes it"),
        )
    };

    let digest = rig.digest("scout").await;
    let updated = rig
        .change(
            &host,
            "update-1",
            update(
                &digest,
                json!({"instructions": ["Watch the queue.", "Report hourly."]}),
            ),
        )
        .await;
    assert_eq!(updated.token(), "done", "{updated:?}");
    assert_eq!(
        updated.agents()[0].instructions,
        Some(InstructionOutcome::AppliesAtNextRun),
        "the step's answer is the agent's instruction outcome: {updated:?}"
    );
    assert_eq!(
        *rig.step.updated.lock().unwrap(),
        [(
            "scout".to_owned(),
            vec!["Watch the queue.".to_owned()],
            vec!["Watch the queue.".to_owned(), "Report hourly.".to_owned()],
        )],
        "asked once, with the text before and the text now"
    );

    let digest = rig.digest("scout").await;
    let renamed = rig
        .change(
            &host,
            "update-2",
            update(&digest, json!({"display_name": "Scout"})),
        )
        .await;
    assert_eq!(
        renamed.agents()[0].instructions,
        None,
        "an update that names no instructions says nothing of them: {renamed:?}"
    );
    assert_eq!(
        rig.step.updated.lock().unwrap().len(),
        1,
        "the step is not asked again"
    );

    let digest = rig.digest("scout").await;
    let archived = rig
        .change(
            &host,
            "archive-1",
            IdentityChangeSpec::Archive(agent_ref("scout", &digest)),
        )
        .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    assert!(
        rig.step.removed.lock().unwrap().is_empty(),
        "an archive tells the step nothing"
    );
    let restored = rig
        .change(
            &host,
            "unarchive-1",
            IdentityChangeSpec::Unarchive(agent_ref("scout", &digest)),
        )
        .await;
    assert_eq!(restored.token(), "done", "{restored:?}");
    let removed = rig
        .change(
            &host,
            "remove-1",
            IdentityChangeSpec::Remove(agent_ref("scout", &digest)),
        )
        .await;
    assert_eq!(removed.token(), "done", "{removed:?}");
    assert_eq!(*rig.step.removed.lock().unwrap(), ["scout".to_owned()]);
    rig.shutdown().await;
}

/// What became of an update's instructions is part of the answer of the
/// commit that made the change. The same operation committed again at the
/// seam is Core's replay: it is answered as committed, states nothing of
/// the instructions, and the step is not asked again. `unchanged` is the
/// answer of an update that names the text the agent's record held before
/// it, and the step is asked nothing for it.
#[tokio::test(flavor = "multi_thread")]
async fn an_update_core_replays_states_nothing_of_its_instructions() {
    use meerkat_meta::identity_creation::{
        ChangeCommit, CoreChangeExecutor, IdentityChangeExecutor, IdentityEntryFacts,
        RequestContext, RequestEnvelope, RequesterFacts, UpdateIdentitySpec, consent_of_plan,
        normalize_update,
    };

    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let created = rig
        .change(
            &host,
            "create-1",
            create_of(json!([{"name": "scout", "profile": "worker",
                              "instructions": ["Watch the queue."]}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");

    let mob = rig.runtime.mob_handle();
    let policy = in_process_policy();
    let facts = RequesterFacts::host("ops");
    let profiles: std::collections::BTreeSet<String> = [
        "worker".to_owned(),
        "planner".to_owned(),
        "runner".to_owned(),
    ]
    .into();
    let peers = BTreeMap::new();
    let step = Arc::new(RecordingStep::default());
    let seam = CoreChangeExecutor::new()
        .with_instruction_step(Arc::clone(&step) as Arc<dyn InstructionStep>);
    let request_of = |digest: &Sha256Digest, set: Value| {
        let spec: UpdateIdentitySpec = serde_json::from_value(json!({
            "identity": "scout", "expected_spec_digest": digest.as_str(), "set": set,
        }))
        .expect("an update");
        normalize_update(
            &policy,
            &RequestContext {
                requester: &facts,
                profiles: &profiles,
                peers: &peers,
            },
            RequestEnvelope::default(),
            &IdentityEntryFacts::new("scout", digest.clone(), Some(1), "worker", BTreeMap::new()),
            &spec,
        )
        .expect("the update is allowed")
    };
    let reported = vec!["Watch the queue.".to_owned(), "Report hourly.".to_owned()];

    // The commit that makes the change answers what became of it.
    let before = rig.digest("scout").await;
    let update = request_of(
        &before,
        json!({"additional_instructions": reported.clone()}),
    );
    let consent = consent_of_plan(&update.plan).expect("the rules allow it");
    let operation = OperationId::for_request(&host.recorded(), "update-1").expect("an id");
    let first = seam
        .commit(ChangeCommit::new(
            &mob,
            &operation,
            &host,
            consent,
            &update.request,
        ))
        .await
        .expect("a typed outcome");
    assert_eq!(first.outcome.token(), "done", "{first:?}");
    assert!(!first.replayed, "{first:?}");
    assert_eq!(
        first.outcome.agents()[0].instructions,
        Some(InstructionOutcome::AppliesAtNextRun),
        "the step's answer: {first:?}"
    );

    // The same operation again is Core's replay: nothing of the
    // instructions, and the step is not asked again.
    let second = seam
        .commit(ChangeCommit::new(
            &mob,
            &operation,
            &host,
            consent,
            &update.request,
        ))
        .await
        .expect("a typed outcome");
    assert_eq!(second.outcome.token(), "done", "{second:?}");
    assert!(
        second.replayed,
        "Core answers the operation's receipt: {second:?}"
    );
    assert_eq!(
        second.outcome.agents()[0].instructions,
        None,
        "a replay states nothing of the instructions: {second:?}"
    );
    assert_eq!(
        step.updated.lock().unwrap().len(),
        1,
        "the step is asked once"
    );

    // Another update that names the text the record holds: `unchanged`.
    let now = rig.digest("scout").await;
    let same = request_of(
        &now,
        json!({"additional_instructions": reported, "display_name": "Scout"}),
    );
    let consent = consent_of_plan(&same.plan).expect("the rules allow it");
    let operation = OperationId::for_request(&host.recorded(), "update-2").expect("an id");
    let third = seam
        .commit(ChangeCommit::new(
            &mob,
            &operation,
            &host,
            consent,
            &same.request,
        ))
        .await
        .expect("a typed outcome");
    assert_eq!(third.outcome.token(), "done", "{third:?}");
    assert_eq!(
        third.outcome.agents()[0].instructions,
        Some(InstructionOutcome::Unchanged),
        "{third:?}"
    );
    assert_eq!(
        step.updated.lock().unwrap().len(),
        1,
        "the step is asked nothing for text the record held"
    );
    rig.shutdown().await;
}

/// The seam itself refuses an adoption when the spec the agent's host
/// configures now is not the one whose digest the request names: an
/// adoption that is carried out after the configuration moved (one a
/// person approved later) is `stale_spec` with the current digest, at
/// `expected_spec_digest`, and nothing is written. With the spec the
/// request read, the same request is adopted.
#[tokio::test(flavor = "multi_thread")]
async fn the_seam_refuses_an_adoption_of_a_spec_that_moved_since_it_was_read() {
    use meerkat_meta::identity_creation::{
        AdoptIdentitySpec, AgentSpecs, ChangeCommit, CoreChangeExecutor, IdentityChangeExecutor,
        IdentityEntryFacts, IdentityRefusalKind, RequestEnvelope, RequesterFacts, consent_of_plan,
        normalize_adopt,
    };

    /// What a host configures for its one agent, as the seam is told.
    struct Configured(DurableAgentSpec);

    #[async_trait]
    impl AgentSpecs for Configured {
        async fn configured_spec(
            &self,
            _mob: &meerkat_mob::MobHandle,
            name: &str,
        ) -> Option<DurableAgentSpec> {
            (self.0.identity.as_str() == name).then(|| self.0.clone())
        }

        fn is_authority_field(&self, _key: &str) -> bool {
            false
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let mob = rig.runtime.mob_handle();
    let policy = in_process_policy();
    let facts = RequesterFacts::host("ops");
    let read = rig.digest(HOST_A).await;
    let adopt = normalize_adopt(
        &policy,
        &facts,
        RequestEnvelope::default(),
        &IdentityEntryFacts::new(HOST_A, read.clone(), None, "worker", BTreeMap::new()),
        &AdoptIdentitySpec::new(HOST_A, read.clone()),
    )
    .expect("the adoption is allowed");
    let consent = consent_of_plan(&adopt.plan).expect("the rules allow it");

    // The configuration moved since the request read it.
    let mut moved = roster_spec(HOST_A, "worker");
    moved.additional_instructions = vec!["Answer briefly.".to_owned()];
    let seam = CoreChangeExecutor::new().with_agent_specs(Arc::new(Configured(moved)));
    let operation = OperationId::for_request(&host.recorded(), "adopt-moved").expect("an id");
    let refused = seam
        .commit(
            ChangeCommit::new(&mob, &operation, &host, consent, &adopt.request)
                .of_configured_target(true),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(
        refusal_of(&refused.outcome),
        (
            "stale_spec".to_owned(),
            Some("expected_spec_digest".to_owned())
        ),
        "{refused:?}"
    );
    let refusal = refused.outcome.refusal().expect("a refusal");
    assert!(
        matches!(
            &refusal.kind,
            IdentityRefusalKind::StaleSpec { current_digest, .. } if current_digest != &read
        ),
        "the refusal names the digest of the spec configured now: {refusal:?}"
    );
    assert_eq!(
        rig.digest(HOST_A).await,
        read,
        "nothing was written: the agent reads as it did"
    );

    // With the spec the request read, the same request is adopted.
    let seam = CoreChangeExecutor::new()
        .with_agent_specs(Arc::new(Configured(roster_spec(HOST_A, "worker"))));
    let operation = OperationId::for_request(&host.recorded(), "adopt-read").expect("an id");
    let adopted = seam
        .commit(
            ChangeCommit::new(&mob, &operation, &host, consent, &adopt.request)
                .of_configured_target(true),
        )
        .await
        .expect("a typed outcome");
    assert_eq!(adopted.outcome.token(), "done", "{adopted:?}");
    rig.shutdown().await;
}

/// A create whose first message does not start still commits: the agent
/// exists, its outcome says its seat is owed, and it has no member. The
/// next change of the family drives the owed seat again, with no restart:
/// the agent is seated and its first message runs once.
#[tokio::test(flavor = "multi_thread")]
async fn a_create_whose_first_message_does_not_start_is_owed_its_seat_and_seated_without_a_restart()
{
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    rig.fail_next_session.armed.store(true, Ordering::SeqCst);
    let created = rig
        .change(
            &host,
            "create-waiter",
            create_of(json!([{"name": "waiter", "profile": "worker",
                              "first_message": "Begin the watch."}])),
        )
        .await;
    assert_eq!(created.token(), "done", "the create committed: {created:?}");
    assert_eq!(
        created.agents()[0].seat,
        Some(AgentSeat::Owed),
        "{created:?}"
    );
    assert!(created.agents()[0].session_id.is_none(), "{created:?}");
    let waiter = rig.agent("waiter").await.expect("the agent exists");
    assert_eq!(
        waiter.agent.readiness,
        AgentReadiness::Unseated,
        "{waiter:?}"
    );
    assert!(
        !rig.was_asked("Begin the watch."),
        "its first message did not start"
    );
    // Its name is taken, and the same request answers the same state.
    let taken = rig
        .change(
            &host,
            "create-waiter-2",
            create_of(json!([{"name": "waiter", "profile": "worker"}])),
        )
        .await;
    assert_eq!(refusal_of(&taken).0, "name_taken", "{taken:?}");

    // That change drove the owed seat again: the agent is seated now, and
    // its first message runs once.
    assert!(
        rig.asked("Begin the watch.").await,
        "its first message runs"
    );
    let waiter = rig.agent("waiter").await.expect("the agent exists");
    assert_ne!(
        waiter.agent.readiness,
        AgentReadiness::Unseated,
        "{waiter:?}"
    );
    let again = rig
        .change(
            &host,
            "create-other",
            create_of(json!([{"name": "other", "profile": "worker"}])),
        )
        .await;
    assert_eq!(again.token(), "done", "{again:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !rig.was_asked("Begin the watch."),
        "it runs once, not at every change"
    );
    rig.shutdown().await;
}

/// A mob whose runtime is governed runs no first message, so a create that
/// gives one is refused before anything is written: nothing is committed
/// and the name stays free. The same agent without a first message is
/// created, dormant.
#[tokio::test(flavor = "multi_thread")]
async fn a_governed_runtime_refuses_a_first_message_and_creates_without_one() {
    let temp = tempfile::tempdir().unwrap();
    let mut rig = boot(temp.path(), true, None).await;
    let host = ChangeRequester::host("ops");
    let refused = rig
        .change(
            &host,
            "create-1",
            create_of(json!([{"name": "plain", "profile": "worker"},
                             {"name": "waiter", "profile": "worker",
                              "first_message": "Begin the watch."}])),
        )
        .await;
    let refusal = refused.refusal().expect("the create is refused").clone();
    assert_eq!(refusal.kind_token(), "unsupported", "{refusal}");
    assert_eq!(
        refusal.field.as_deref(),
        Some("agents[1].first_message"),
        "{refusal}"
    );
    assert_eq!(
        refusal.to_refused()["feature"],
        json!("first_message_in_governed_realm"),
        "{refusal}"
    );
    assert!(!refusal.is_retryable());
    for name in ["plain", "waiter"] {
        assert!(
            rig.agent(name).await.is_none(),
            "{name}: nothing was committed"
        );
    }

    let created = rig
        .change(
            &host,
            "create-2",
            create_of(json!([{"name": "waiter", "profile": "worker"}])),
        )
        .await;
    assert_eq!(created.token(), "done", "the name was free: {created:?}");
    assert_eq!(
        created.agents()[0].seat,
        Some(AgentSeat::Seated),
        "{created:?}"
    );
    let waiter = rig.agent("waiter").await.expect("the agent exists");
    assert_eq!(
        waiter.agent.readiness,
        AgentReadiness::Dormant,
        "{waiter:?}"
    );
    assert!(!rig.was_asked("Begin the watch."), "nothing ran");
    rig.shutdown().await;
}

/// The host's own check runs on the normalized request before anything is
/// committed: a request it refuses answers `validation_refused` with the
/// host's reason, and nothing of it exists. Its consequence lines are in
/// the rendering a plan shows. Only the host holds the mob's changes.
#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_own_check_refuses_a_request_before_it_commits() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, Some(Arc::new(NamingHooks))).await;
    let host = ChangeRequester::host("ops");
    let refused = rig
        .change(
            &host,
            "create-1",
            create_of(json!([{"name": "forbidden", "profile": "worker"}])),
        )
        .await;
    let refusal = refused.refusal().expect("the create is refused").clone();
    assert_eq!(refusal.kind_token(), "validation_refused", "{refusal}");
    assert_eq!(
        refusal.to_refused()["reason"],
        json!("the name forbidden is reserved here"),
        "{refusal}"
    );
    assert!(
        rig.agent("forbidden").await.is_none(),
        "nothing was committed"
    );
    let created = rig
        .change(
            &host,
            "create-2",
            create_of(json!([{"name": "fine", "profile": "worker"}])),
        )
        .await;
    assert_eq!(created.token(), "done", "{created:?}");

    let operation_id = OperationId::for_request(&host.recorded(), "plan-1").unwrap();
    let plan = match rig
        .family()
        .read(
            &rig.runtime.mob_handle(),
            &host,
            IdentityRead::Plan(Box::new(IdentityChangeCall::new(
                operation_id,
                create_of(json!([{"name": "planned", "profile": "worker"}])),
            ))),
        )
        .await
        .expect("the change is planned")
    {
        IdentityReadAnswer::Plan(plan) => plan,
        other => panic!("a plan answers a plan: {other:?}"),
    };
    assert!(
        plan.rendering.contains("This agent can read the ledger."),
        "the host's line is in the rendering: {}",
        plan.rendering
    );

    // The hold of the mob's changes is the host's: its operator's, or a
    // verified person's whom the host's surface admitted to it. An agent
    // holds nothing, and neither does a caller a surface could not verify.
    let hold: ChangesHoldRequest = serde_json::from_value(json!({"held": true})).unwrap();
    for (who, requester) in [
        ("an agent", ChangeRequester::agent_recorded(PLANNER)),
        ("an unverified caller", ChangeRequester::host("console")),
    ] {
        let denied = rig
            .family()
            .changes_hold(&rig.runtime.mob_handle(), &requester, hold.clone())
            .await
            .expect_err("it holds nothing");
        assert_eq!(denied.kind_token(), "change_denied", "{who}: {denied}");
    }
    for (who, requester) in [
        ("a verified person", ChangeRequester::human("person-1")),
        ("the host's operator", ChangeRequester::host_operator("ops")),
    ] {
        let held = rig
            .family()
            .changes_hold(&rig.runtime.mob_handle(), &requester, hold.clone())
            .await
            .unwrap_or_else(|refusal| panic!("{who} holds the changes: {refusal}"));
        assert_eq!(serde_json::to_value(held).unwrap(), json!({"held": true}));
    }
    rig.shutdown().await;
}

// ---------------------------------------------------------------------------
// A move to another profile
// ---------------------------------------------------------------------------

/// A policy that lets the stdio host create agents of either profile and
/// move an agent between them.
fn profile_policy() -> Value {
    json!({
        "enabled": true,
        "approval": {"rules": [{
            "change": ["create", "profile"],
            "requester": {"kind": "host", "surface": "rpc"},
            "target": {"profile": ["worker", "reviewer"]},
            "outcome": {"kind": "allow"},
        }]},
    })
}

/// An update of an agent's profile moves the agent to that profile on the
/// same conversation: its record and its member name the new profile, its
/// session is the one it had, and its next turn runs there. A rule that
/// names only the profile the agent has does not admit the move: an update
/// is judged on the agent as it is and as the update leaves it.
#[test]
fn a_profile_update_moves_an_agent_to_the_profile_on_the_same_conversation() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched(scratch.path(), Some(profile_policy()));
    gateway.create("create-1", json!([{"name": "scout", "profile": "worker"}]));
    gateway.turn("scout", "remember the number 41");
    let before = gateway.status("scout");
    assert_eq!(before["profile"], json!("worker"), "{before:#}");
    let digest = gateway.digest("scout");

    let moved = gateway.ok(
        "meta/identity/update",
        json!({"request_id": "move-1", "name": "scout", "expected_spec_digest": digest,
               "set": {"profile": "reviewer"}}),
    );
    assert_eq!(moved["outcome"], json!("done"), "{moved:#}");
    assert_eq!(
        outcome_agent(&moved, "scout")["spec_revision"],
        json!(2),
        "{moved:#}"
    );
    assert_eq!(gateway.get("scout")["profile"], json!("reviewer"));
    gateway.turn("scout", "which number did I give you?");
    let after = gateway.status("scout");
    assert_eq!(
        after["profile"],
        json!("reviewer"),
        "its member runs the profile: {after:#}"
    );
    assert_eq!(
        after["session_id"], before["session_id"],
        "on the same conversation"
    );
    drop(gateway);

    // Under a rule that names the profile `worker` alone the same move is
    // denied: the agent as the update leaves it is of a profile no rule
    // names.
    let other = tempfile::tempdir().unwrap();
    let mut policy = worker_policy();
    policy["approval"]["rules"][0]["change"] = json!(["create", "profile"]);
    let mut gateway = Gateway::launched(other.path(), Some(policy));
    gateway.create("create-1", json!([{"name": "scout", "profile": "worker"}]));
    let digest = gateway.digest("scout");
    let denied = gateway.refused(
        "meta/identity/update",
        json!({"request_id": "move-1", "name": "scout", "expected_spec_digest": digest,
               "set": {"profile": "reviewer"}}),
    );
    assert_eq!(denied["kind"], json!("change_denied"), "{denied:#}");
    assert_eq!(denied["change"], json!("profile"), "{denied:#}");
    assert_eq!(
        gateway.get("scout")["profile"],
        json!("worker"),
        "nothing moved"
    );
}

/// A caller that sees every name, and no record of the profile it names.
struct SeesNoRecordOf(&'static str);

impl PeerVisibility for SeesNoRecordOf {
    fn sees(&self, _name: &str) -> bool {
        true
    }

    fn sees_record(&self, _name: &str, profile: &str, _labels: &BTreeMap<String, String>) -> bool {
        profile != self.0
    }
}

/// A caller is shown an agent as the agent's own record reads to it: an
/// agent whose name the caller's view admits and whose record it refuses
/// is in no list and no directory of the caller's, and a get of it answers
/// as for a name no agent holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_is_shown_no_agent_whose_record_its_view_refuses() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) = launch(temp.path(), false).await;
    assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
    let whole = runtime.identity_family().expect("the family");
    let narrow = runtime
        .identity_family_seen_by(Arc::new(SeesNoRecordOf("planner")))
        .expect("the family as a caller that sees no record of one profile");
    let mob = runtime.mob_handle();
    let host = ChangeRequester::host("ops");

    let everyone = listed_to(&whole, &mob, &host).await;
    assert!(
        everyone.iter().any(|name| name == PLANNER) && everyone.iter().any(|name| name == HOST_A),
        "{everyone:?}"
    );
    let others: Vec<String> = everyone
        .iter()
        .filter(|name| name.as_str() != PLANNER)
        .cloned()
        .collect();
    assert_eq!(listed_to(&narrow, &mob, &host).await, others);
    let offered = offered_to(&narrow, &mob, &host).await;
    assert!(
        offered.iter().all(|name| name != PLANNER) && offered.iter().any(|name| name == HOST_A),
        "{offered:?}"
    );
    let got = narrow
        .read(&mob, &host, IdentityRead::Get(GetAgent::new(PLANNER)))
        .await
        .expect_err("a get of an agent whose record the view refuses");
    let absent = narrow
        .read(&mob, &host, IdentityRead::Get(GetAgent::new("nobody")))
        .await
        .expect_err("a name no agent holds");
    assert_eq!(
        (got.kind_token(), &got.field),
        (absent.kind_token(), &absent.field),
        "nothing tells the two apart"
    );
    // The twin: an agent whose record the view admits is read.
    narrow
        .read(&mob, &host, IdentityRead::Get(GetAgent::new(HOST_A)))
        .await
        .expect("a get of an agent the view shows");
    let _ = runtime.shutdown().await;
}

// ---------------------------------------------------------------------------
// An archive of an agent whose session still owns mobs. A mob an agent
// creates with its own `mob_create` is owned by the agent's session and ends
// with that session's archive: it is removed with its store at its next
// load, at the latest the next start of the host, and an unarchive does not
// bring it back. So the family refuses the archive of an agent while its
// session owns such a mob, `owns_mobs`, and writes nothing; the agent
// destroys its mobs first.
// ---------------------------------------------------------------------------

/// The host turn marker of the rows whose agent uses its own mob tools: a
/// request whose transcript holds it is the asking agent's.
const OWN_TOOLS_TURN: &str = "USE-YOUR-OWN-MOB-TOOLS";
/// The member an agent of these rows seats in the mob it creates.
const OWNED_WORKER: &str = "child-worker";
/// The agent of these rows that has the mob tools.
const MAKER: &str = "maker-a";

/// One queued call of [`OwnToolsModel`]: its id, the tool and its arguments.
type OwnToolsCall = (String, &'static str, Value);

/// A scripted model: on a request whose transcript holds [`OWN_TOOLS_TURN`]
/// it makes, once each and in order, the queued calls whose id the
/// transcript does not hold yet, and it records every tool result a
/// transcript holds.
#[derive(Clone, Default)]
struct OwnToolsModel {
    script: Arc<Mutex<Vec<OwnToolsCall>>>,
    tool_results: Arc<Mutex<BTreeMap<String, (bool, String)>>>,
}

impl OwnToolsModel {
    fn queue(&self, id: &str, tool: &'static str, args: Value) {
        self.script
            .lock()
            .unwrap()
            .push((id.to_string(), tool, args));
    }

    /// The recorded result of the call `id`: whether it was an error, and
    /// its text.
    fn result(&self, id: &str) -> (bool, String) {
        self.tool_results
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_else(|| panic!("the call {id} has a recorded result"))
    }
}

impl meerkat_client::LlmClient for OwnToolsModel {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let transcript = serde_json::to_string(&request.messages).unwrap_or_default();
        {
            let mut recorded = self.tool_results.lock().unwrap();
            for message in &request.messages {
                if let Message::ToolResults { results, .. } = message {
                    for result in results {
                        recorded.insert(
                            result.tool_use_id.clone(),
                            (result.is_error, result.text_content()),
                        );
                    }
                }
            }
        }
        let call = if transcript.contains(OWN_TOOLS_TURN) {
            self.script
                .lock()
                .unwrap()
                .iter()
                .find(|(id, _, _)| !transcript.contains(id.as_str()))
                .cloned()
        } else {
            None
        };
        let [usage, done] = llm_usage::usage_then_done(
            request,
            meerkat::Provider::OpenAI,
            if call.is_some() {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
        );
        Box::pin(async_stream::stream! {
            match call {
                Some((id, name, args)) => {
                    yield Ok(LlmEvent::ToolCallComplete {
                        id,
                        name: name.to_string(),
                        args,
                        meta: None,
                    });
                }
                None => {
                    yield Ok(LlmEvent::TextDelta { delta: "ok".to_string(), meta: None });
                }
            }
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The policy of these rows: the host, a person and an agent of the profile
/// `planner` are allowed every change of an agent of the profiles `worker`
/// and `planner`.
fn owning_policy() -> Arc<IdentityCreationPolicy> {
    let rule = |requester: Value| {
        json!({"change": ["create", "descriptive", "archive", "remove"],
               "requester": requester,
               "target": {"profile": ["worker", "planner"]},
               "outcome": {"kind": "allow"}})
    };
    Arc::new(
        IdentityCreationPolicy::parse(&json!({
            "enabled": true,
            "peers": {"default": "allow"},
            "approval": {"rules": [
                rule(json!({"kind": "host"})),
                rule(json!({"kind": "human"})),
                rule(json!({"kind": "agent", "profile": ["planner"]})),
            ]},
        }))
        .expect("the policy parses")
        .expect("the policy is enabled"),
    )
}

/// The gateway's runtime composition on `state`, as the mob `mob_id`, whose
/// members run on `model`, with [`owning_policy`] attached.
async fn launch_owning(state: &Path, mob_id: &str, model: OwnToolsModel) -> UnifiedRuntime {
    let runtime = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(in_process_definition(mob_id))
            .persistent_state(state)
            .continuity_from_state_dir(state)
            .await
            .expect("open the state-dir identity substrate")
            .roster_provider(Arc::new(InProcessRoster))
            .identity_runtime_instance_id("meta-identity-methods")
            .comms(true)
            .default_llm_client(Arc::new(model))
            .build(),
    )
    .await
    .expect("build the gateway-shaped UnifiedRuntime");
    assert!(
        runtime.attach_identity_policy(owning_policy(), IdentityFamilyOptions::new()),
        "the runtime serves identities and takes the policy"
    );
    runtime
}

/// One change of `runtime`'s family, as `requester`'s request `request_id`.
async fn family_change(
    runtime: &UnifiedRuntime,
    requester: &ChangeRequester,
    request_id: &str,
    change: IdentityChangeSpec,
) -> IdentityOutcome {
    let operation_id =
        OperationId::for_request(&requester.recorded(), request_id).expect("a request id");
    runtime
        .identity_family()
        .expect("the family is attached")
        .change(
            &runtime.mob_handle(),
            requester,
            IdentityChangeCall::new(operation_id, change),
        )
        .await
}

/// The agent `name` in full, as the host reads it.
async fn family_agent(runtime: &UnifiedRuntime, name: &str) -> AgentRecord {
    match runtime
        .identity_family()
        .expect("the family is attached")
        .read(
            &runtime.mob_handle(),
            &ChangeRequester::host("ops"),
            IdentityRead::Get(GetAgent::new(name)),
        )
        .await
    {
        Ok(IdentityReadAnswer::Get(record)) => *record,
        other => panic!("a get of {name} answers one agent: {other:?}"),
    }
}

/// The host creates the agent `name` of the profile `profile`.
async fn host_creates(runtime: &UnifiedRuntime, name: &str, profile: &str) {
    let made = family_change(
        runtime,
        &ChangeRequester::host("ops"),
        &format!("create-{name}"),
        create_of(json!([{"name": name, "profile": profile}])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
}

/// The archive of the agent `name`, against the spec it holds now.
async fn archive_of(runtime: &UnifiedRuntime, name: &str) -> IdentityChangeSpec {
    IdentityChangeSpec::Archive(agent_ref(
        name,
        &family_agent(runtime, name).await.agent.spec_digest,
    ))
}

/// The refusal of `outcome`, as every surface writes it.
fn refused_data(outcome: &IdentityOutcome) -> Value {
    outcome
        .refusal()
        .unwrap_or_else(|| panic!("the change is refused: {outcome:?}"))
        .to_refused()
}

/// One turn of `who` that makes `calls` through its own tools, in order, and
/// answers each call's recorded result: whether it was an error, and its
/// text. `stage` makes the call ids unique.
async fn own_tools_turn(
    runtime: &UnifiedRuntime,
    model: &OwnToolsModel,
    who: &str,
    stage: &str,
    calls: Vec<(&'static str, Value)>,
) -> Vec<(bool, String)> {
    let ids: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(n, (tool, _))| format!("own-{stage}-{n}-{tool}"))
        .collect();
    for (id, (tool, args)) in ids.iter().zip(calls) {
        model.queue(id, tool, args);
    }
    runtime
        .identity_runtime()
        .expect("identity runtime")
        .send_awaiting_commit(
            &AgentIdentity::parse(who).unwrap(),
            &meerkat_core::ContentInput::Text(format!("{OWN_TOOLS_TURN} {stage}")),
        )
        .await
        .unwrap_or_else(|error| panic!("{who}'s turn at {stage} commits: {error}"));
    ids.iter().map(|id| model.result(id)).collect()
}

/// `who` creates the mob `child` with its own `mob_create` and seats
/// [`OWNED_WORKER`] in it with its own `mob_spawn_member`.
async fn creates_a_mob_with_its_own_tool(
    runtime: &UnifiedRuntime,
    model: &OwnToolsModel,
    who: &str,
    child: &str,
) {
    let answers = own_tools_turn(
        runtime,
        model,
        who,
        &format!("create-{child}"),
        vec![
            (
                "mob_create",
                json!({ "definition": {
                    "id": child,
                    "profiles": { "worker": {
                        "model": "gpt-5.5",
                        "runtime_mode": "turn_driven",
                        "tools": { "comms": true }
                    } }
                } }),
            ),
            (
                "mob_spawn_member",
                json!({ "mob_id": child, "profile": "worker", "member_id": OWNED_WORKER }),
            ),
        ],
    )
    .await;
    for (is_error, text) in &answers {
        assert!(
            !is_error,
            "{who} creates {child} and seats its worker: {text}"
        );
    }
}

/// `who` destroys `child` with its own `mob_destroy`, and the host no longer
/// manages the mob.
async fn destroys_its_mob_with_its_own_tool(
    runtime: &UnifiedRuntime,
    model: &OwnToolsModel,
    who: &str,
    child: &str,
) {
    let answers = own_tools_turn(
        runtime,
        model,
        who,
        &format!("destroy-{child}"),
        vec![("mob_destroy", json!({ "mob_id": child }))],
    )
    .await;
    assert!(
        !answers[0].0,
        "{who} destroys the mob it created: {:?}",
        answers[0]
    );
    assert_eq!(
        hosted_members(runtime, child).await,
        None,
        "the destroyed mob is no longer hosted"
    );
}

/// The members of the mob `child` when the host manages it, `None` when it
/// does not.
async fn hosted_members(runtime: &UnifiedRuntime, child: &str) -> Option<Vec<String>> {
    let mobs = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state");
    match mobs.handle_for(&meerkat_mob::MobId::from(child)).await {
        Ok(handle) => Some(
            handle
                .list_members()
                .await
                .iter()
                .map(|member| member.agent_identity.to_string())
                .collect(),
        ),
        Err(_) => None,
    }
}

/// The session `who` runs on and the generation of its member.
async fn seat_of(
    runtime: &UnifiedRuntime,
    who: &str,
) -> (meerkat_core::types::SessionId, meerkat_mob::Generation) {
    let status = runtime
        .identity_runtime()
        .expect("identity runtime")
        .status(&AgentIdentity::parse(who).unwrap())
        .await
        .expect("the identity's status");
    (
        status.session_id.expect("the identity runs on a session"),
        status
            .generation
            .expect("the identity's member has a generation"),
    )
}

/// What the host's start reads of the session `session`: the observation
/// that decides whether the mobs the session owns are resumed or removed.
async fn session_observed(
    runtime: &UnifiedRuntime,
    session: &meerkat_core::types::SessionId,
) -> String {
    let observed = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state")
        .session_service()
        .observe_live_durable_source(session)
        .await
        .expect("the session is observed");
    match observed {
        meerkat_mob::LiveDurableSourceObservation::Committed { .. } => "committed".to_owned(),
        meerkat_mob::LiveDurableSourceObservation::Archived => "archived".to_owned(),
        other => format!("{other:?}"),
    }
}

/// The host creates the mob `child` for the session `owner`, recorded as an
/// agent's own `mob_create` records it: owned by the session, and ended
/// with the session's archive.
async fn session_owns_a_mob(
    runtime: &UnifiedRuntime,
    owner: &meerkat_core::types::SessionId,
    child: &str,
) {
    let mobs = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state");
    mob_for_owner(&mobs, owner, child).await;
}

/// [`session_owns_a_mob`], on the agent mob tools' state `mobs`.
async fn mob_for_owner(
    mobs: &meerkat_mob_mcp::MobMcpState,
    owner: &meerkat_core::types::SessionId,
    child: &str,
) {
    let definition = owner_mob_definition(child);
    mobs.mob_create_definition_with_owner_bridge_session(definition, owner.clone(), true, false)
        .await
        .unwrap_or_else(|error| panic!("the mob {child} is created for its owner: {error}"));
}

fn owner_mob_definition(child: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{child}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#
    ))
    .expect("parse the child definition")
}

/// The state of `requester`'s operation `request_id`, as the host reads it.
async fn operation_state(
    runtime: &UnifiedRuntime,
    requester: &ChangeRequester,
    request_id: &str,
) -> OperationState {
    match runtime
        .identity_family()
        .expect("the family is attached")
        .read(
            &runtime.mob_handle(),
            &ChangeRequester::host("ops"),
            IdentityRead::Operation(
                OperationId::for_request(&requester.recorded(), request_id).expect("a request id"),
            ),
        )
        .await
    {
        Ok(IdentityReadAnswer::Operation(state)) => state,
        other => panic!("an operation read answers its state: {other:?}"),
    }
}

/// The child has committed its owner in SQLite. The hosted set still
/// holds the creation attempt when the host requests the identity change.
async fn change_during_owned_mob_publication(remove: bool) {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let child_id = meerkat_mob::MobId::from(child.as_str());
    let model = OwnToolsModel::default();
    let host = ChangeRequester::host("ops");
    let (store, incarnation) = {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        let answers = own_tools_turn(
            &runtime,
            &model,
            MAKER,
            "start-owner",
            vec![("mob_list", json!({}))],
        )
        .await;
        assert!(!answers[0].0, "{answers:?}");
        let seat = seat_of(&runtime, MAKER).await;
        assert_eq!(session_observed(&runtime, &seat.0).await, "committed");
        let record = family_agent(&runtime, MAKER).await;
        let target = agent_ref(MAKER, &record.agent.spec_digest);
        let change = if remove {
            IdentityChangeSpec::Remove(target)
        } else {
            IdentityChangeSpec::Archive(target)
        };
        let mobs = runtime.mob_runtime().agent_mob_mcp_state().unwrap();
        let store = mobs.persistent_mob_store_path(&child_id).unwrap();
        let reached = mobs.hold_create_insertion_for_test();
        let caller = tokio::spawn({
            let creating = Arc::clone(&mobs);
            let owner = seat.0.clone();
            let child = child.clone();
            async move { mob_for_owner(&creating, &owner, &child).await }
        });
        tokio::time::timeout(TURN_BOUND, reached)
            .await
            .expect("the child reaches insertion");
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        let durable = meerkat_mob::MobStorage::read_stored_owner_bridge_binding(&store)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(durable.mob_id, child_id);
        assert!(durable.destroys_at_owner_archive());
        let owner = durable.owner.unwrap();
        assert_eq!(owner.bridge_session_id, seat.0);
        assert!(!owner.implicit_delegation_mob);

        let result = tokio::time::timeout(
            TURN_BOUND,
            family_change(&runtime, &host, "during-publication", change.clone()),
        )
        .await;
        mobs.release_create_insertion_for_test();
        let outcome = result.expect("admission answers without waiting for the parked create");
        let data = refused_data(&outcome);
        assert_eq!(data["kind"], json!("admission_unsettled"), "{data:#}");
        assert_eq!(data["retryable"], json!(true), "{data:#}");
        assert_eq!(data["correlation"], json!("owned_mobs"), "{data:#}");
        assert!(
            data["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains(&child)
                    && detail.contains("creation is still in progress")),
            "{data:#}"
        );
        assert!(matches!(
            operation_state(&runtime, &host, "during-publication").await,
            OperationState::Unknown
        ));
        assert_eq!(family_agent(&runtime, MAKER).await, record);
        assert_eq!(seat_of(&runtime, MAKER).await, seat);
        assert_eq!(session_observed(&runtime, &seat.0).await, "committed");

        let incarnation = tokio::time::timeout(TURN_BOUND, async {
            loop {
                match mobs.handle_for(&child_id).await {
                    Ok(handle) => break handle.incarnation(),
                    Err(meerkat_mob::MobError::MobNotFound(_)) => tokio::task::yield_now().await,
                    Err(error) => panic!("the child must publish: {error}"),
                }
            }
        })
        .await
        .expect("the state publishes the child after cancellation");
        let retry = family_change(&runtime, &host, "during-publication", change).await;
        let data = refused_data(&retry);
        assert_eq!(data["kind"], json!("owns_mobs"), "{data:#}");
        assert_eq!(data["mobs"], json!([child]), "{data:#}");
        drop(mobs);
        let shutdown = runtime.shutdown().await;
        custody_wait::teardown_settled(&shutdown);
        (store, incarnation)
    };

    custody_wait::predecessor_custody_released(temp.path()).await;
    let restarted = launch_owning(temp.path(), &mob_id, model).await;
    let mobs = restarted.mob_runtime().agent_mob_mcp_state().unwrap();
    assert_eq!(
        mobs.handle_for(&child_id)
            .await
            .expect("child survived restart")
            .incarnation(),
        incarnation
    );
    assert!(store.is_file());
    let _ = restarted.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_during_owned_mob_publication_refuses_without_writing() {
    change_during_owned_mob_publication(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removal_during_owned_mob_publication_refuses_without_writing() {
    change_during_owned_mob_publication(true).await;
}

/// Neither a helper mob nor one created to outlive its owner blocks
/// archive, even between the durable write and publication.
#[tokio::test(flavor = "multi_thread")]
async fn archive_during_owned_mob_publication_keeps_the_exemptions() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let runtime = launch_owning(temp.path(), &mob_id, OwnToolsModel::default()).await;
    let host = ChangeRequester::host("ops");
    let mobs = runtime.mob_runtime().agent_mob_mcp_state().unwrap();
    for (name, implicit) in [("helper-owner", true), ("kept-owner", false)] {
        host_creates(&runtime, name, "worker").await;
        let session = seat_of(&runtime, name).await.0;
        let archive = archive_of(&runtime, name).await;
        let reached = mobs.hold_create_insertion_for_test();
        let creating = Arc::clone(&mobs);
        let child = format!("{mob_id}-kept");
        let caller = tokio::spawn(async move {
            if implicit {
                creating
                    .get_or_create_implicit_mob_for_bridge_session(&session.to_string(), "gpt-5.5")
                    .await
            } else {
                creating
                    .mob_create_definition_with_owner_bridge_session(
                        owner_mob_definition(&child),
                        session,
                        false,
                        false,
                    )
                    .await
            }
        });
        tokio::time::timeout(TURN_BOUND, reached)
            .await
            .expect("the create reaches insertion");
        let result = tokio::time::timeout(
            TURN_BOUND,
            family_change(&runtime, &host, &format!("archive-{name}"), archive),
        )
        .await;
        mobs.release_create_insertion_for_test();
        let archived = result.expect("the exempt create does not hold the archive");
        assert_eq!(archived.token(), "done", "{archived:?}");
        caller.await.unwrap().expect("the create publishes");
    }
    drop(mobs);
    let _ = runtime.shutdown().await;
}

/// An agent created at run time creates a mob with its own tool and seats a
/// member in it. The host's archive of the agent is refused `owns_mobs`,
/// about `name`, with the mob named, and nothing is written: the agent's
/// record, its seat, its session and the mob with its member read as before,
/// no operation is recorded, and the agent's next turn still lists the mob.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_of_an_agent_that_still_owns_a_mob_is_refused_and_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    let host = ChangeRequester::host("ops");
    host_creates(&runtime, MAKER, "planner").await;
    creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;

    let record = family_agent(&runtime, MAKER).await;
    let seat = seat_of(&runtime, MAKER).await;
    assert_eq!(session_observed(&runtime, &seat.0).await, "committed");
    assert_eq!(
        hosted_members(&runtime, &child).await,
        Some(vec![OWNED_WORKER.to_owned()])
    );

    let archive = archive_of(&runtime, MAKER).await;
    let refused = family_change(&runtime, &host, "archive-1", archive).await;
    let data = refused_data(&refused);
    assert_eq!(data["kind"], json!("owns_mobs"), "{data:#}");
    assert_eq!(data["field"], json!("name"), "{data:#}");
    assert_eq!(data["count"], json!(1), "{data:#}");
    assert_eq!(data["mobs"], json!([child]), "{data:#}");
    assert_eq!(data["retryable"], json!(false), "{data:#}");
    let detail = data["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("destroy") && detail.contains("Nothing was changed"),
        "the refusal says what to do: {data:#}"
    );

    // Nothing was written: each is read as it was before the archive.
    assert_eq!(
        family_agent(&runtime, MAKER).await,
        record,
        "the agent's record is as it was"
    );
    assert!(!record.agent.archived, "the agent is not archived");
    assert_eq!(
        seat_of(&runtime, MAKER).await,
        seat,
        "the agent's seat is as it was"
    );
    assert_eq!(
        session_observed(&runtime, &seat.0).await,
        "committed",
        "the agent's session is not archived"
    );
    assert_eq!(
        hosted_members(&runtime, &child).await,
        Some(vec![OWNED_WORKER.to_owned()]),
        "the mob is hosted with its member"
    );
    assert!(
        matches!(
            operation_state(&runtime, &host, "archive-1").await,
            OperationState::Unknown
        ),
        "no operation is recorded for the refused archive"
    );
    let answers = own_tools_turn(
        &runtime,
        &model,
        MAKER,
        "after-refusal",
        vec![("mob_list", json!({}))],
    )
    .await;
    assert!(
        !answers[0].0 && answers[0].1.contains(&child),
        "the agent runs on, and lists the mob it created: {answers:?}"
    );
    assert_eq!(
        seat_of(&runtime, MAKER).await.0,
        seat.0,
        "on its conversation"
    );
    let _ = runtime.shutdown().await;
}

/// An agent that owns no mob is archived as before: one that has the mob
/// tools and never created a mob, and one without them. Each archive
/// answers `done`, and the agent reads archived.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_owns_no_mob_is_archived_as_before() {
    let temp = tempfile::tempdir().unwrap();
    let model = OwnToolsModel::default();
    let runtime = launch_owning(temp.path(), &fresh_mob_id(), model.clone()).await;
    let host = ChangeRequester::host("ops");
    host_creates(&runtime, MAKER, "planner").await;
    host_creates(&runtime, "scout", "worker").await;
    // The agent with the mob tools has run, and lists no mob.
    let answers = own_tools_turn(
        &runtime,
        &model,
        MAKER,
        "lists",
        vec![("mob_list", json!({}))],
    )
    .await;
    assert!(!answers[0].0, "{answers:?}");

    for name in [MAKER, "scout"] {
        let archive = archive_of(&runtime, name).await;
        let archived = family_change(&runtime, &host, &format!("archive-{name}"), archive).await;
        assert_eq!(archived.token(), "done", "{name}: {archived:?}");
        assert!(
            family_agent(&runtime, name).await.agent.archived,
            "{name} reads archived"
        );
    }
    let _ = runtime.shutdown().await;
}

/// The agent destroys the mob it created with its own tool, and the archive
/// that was refused commits when the same request is asked again. After a
/// restart of the gateway nothing was removed at its start and nothing is
/// held; an unarchive seats the agent again on its conversation at a later
/// generation, and its own tools list no mob.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_destroyed_its_mobs_is_archived_and_is_back_after_a_restart_and_an_unarchive()
{
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    let host = ChangeRequester::host("ops");

    let (before, digest) = {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let before = seat_of(&runtime, MAKER).await;

        let archive = archive_of(&runtime, MAKER).await;
        let refused = family_change(&runtime, &host, "archive-1", archive.clone()).await;
        assert_eq!(
            refused_data(&refused)["kind"],
            json!("owns_mobs"),
            "while the agent owns the mob its archive is refused: {refused:?}"
        );

        destroys_its_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let archived = family_change(&runtime, &host, "archive-1", archive).await;
        assert_eq!(
            archived.token(),
            "done",
            "the same request commits once the agent owns no mob: {archived:?}"
        );
        let record = family_agent(&runtime, MAKER).await;
        assert!(record.agent.archived, "the agent reads archived");
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
        (before, record.agent.spec_digest)
    };
    custody_wait::predecessor_custody_released(temp.path()).await;

    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    let mobs = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state");
    assert_eq!(
        mobs.held_child_mobs().await.expect("the held mobs read"),
        Vec::new(),
        "the start holds no mob"
    );
    assert!(
        mobs.quarantined_mobs()
            .await
            .expect("the quarantined mobs read")
            .is_empty(),
        "the start quarantines no mob"
    );
    assert_eq!(
        hosted_members(&runtime, &child).await,
        None,
        "the mob the agent destroyed stays destroyed"
    );
    let unarchived = family_change(
        &runtime,
        &host,
        "unarchive-1",
        IdentityChangeSpec::Unarchive(agent_ref(MAKER, &digest)),
    )
    .await;
    assert_eq!(unarchived.token(), "done", "{unarchived:?}");
    assert!(
        !family_agent(&runtime, MAKER).await.agent.archived,
        "the agent is back"
    );
    let answers = own_tools_turn(
        &runtime,
        &model,
        MAKER,
        "after-unarchive",
        vec![("mob_list", json!({}))],
    )
    .await;
    assert!(
        !answers[0].0 && !answers[0].1.contains(&child),
        "the unarchived agent runs, and lists no mob: {answers:?}"
    );
    let after = seat_of(&runtime, MAKER).await;
    assert_eq!(after.0, before.0, "on its conversation");
    assert!(after.1 > before.1, "at a later generation: {after:?}");
    let _ = runtime.shutdown().await;
}

/// The other order an archive could harm a mob in is closed with the first:
/// an archive, an unarchive and a turn of the agent before the gateway's
/// next start would leave the mob hosted with nobody managing it. Through
/// the family that order stops at its first step. The archive is refused,
/// so there is nothing to unarchive (`not_archived`), the agent's turn
/// still lists its mob, and after a restart of the gateway the mob is
/// hosted with its member and the agent, on the same seat, still manages
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_archive_leaves_the_agent_managing_its_mob_after_a_turn_and_a_restart() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    let host = ChangeRequester::host("ops");
    let manages = |answers: &[(bool, String)], when: &str| {
        let [list, members] = answers else {
            panic!("two answers: {answers:?}");
        };
        assert!(
            !list.0 && list.1.contains(&child),
            "{when}: the agent lists the mob it created: {list:?}"
        );
        assert!(
            !members.0 && members.1.contains(OWNED_WORKER),
            "{when}: the agent reads the members of the mob it created: {members:?}"
        );
    };
    let reads = || {
        vec![
            ("mob_list", json!({})),
            ("mob_list_members", json!({ "mob_id": child })),
        ]
    };

    let before = {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let before = seat_of(&runtime, MAKER).await;
        let digest = family_agent(&runtime, MAKER).await.agent.spec_digest;

        let archive = IdentityChangeSpec::Archive(agent_ref(MAKER, &digest));
        let refused = family_change(&runtime, &host, "archive-1", archive).await;
        assert_eq!(
            refused_data(&refused)["kind"],
            json!("owns_mobs"),
            "{refused:?}"
        );
        let unarchive = IdentityChangeSpec::Unarchive(agent_ref(MAKER, &digest));
        let nothing = family_change(&runtime, &host, "unarchive-1", unarchive).await;
        assert_eq!(
            refused_data(&nothing)["kind"],
            json!("not_archived"),
            "the agent was never archived: {nothing:?}"
        );
        let answers = own_tools_turn(&runtime, &model, MAKER, "before-restart", reads()).await;
        manages(&answers, "before the restart");
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
        before
    };
    custody_wait::predecessor_custody_released(temp.path()).await;

    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    assert_eq!(
        hosted_members(&runtime, &child).await,
        Some(vec![OWNED_WORKER.to_owned()]),
        "after the restart the mob is hosted with its member"
    );
    let answers = own_tools_turn(&runtime, &model, MAKER, "after-restart", reads()).await;
    manages(&answers, "after the restart");
    assert_eq!(
        seat_of(&runtime, MAKER).await,
        before,
        "the agent runs on the seat it had"
    );
    let _ = runtime.shutdown().await;
}

/// A store the host cannot read holds a mob that may be anybody's. While
/// there is one, no archive is made on a read that left it out, and every
/// answer says so:
///
/// - an agent that owns nothing that was read is refused
///   `admission_unsettled`, also when it has nothing to do with the mob:
///   the answer names the mob and why its owner could not be read, so an
///   operator can act on it. The store here is quarantined as unreadable,
///   which stays until an operator resolves it: the sentence says so, and
///   the typed `retryable` is false with it;
/// - an agent that owns a mob that was read is refused `owns_mobs`, as it
///   is when every mob was read, with the mobs that were read, and the
///   answer adds what the list does not cover and that an operator must
///   resolve it.
///
/// The host is given the names, each with its cause. An agent that asks is
/// told nothing of the mob that could not be read: not that there is one,
/// not how many, not why, and no mob's id anywhere in its answer. The agent
/// that owns nothing reads that the request did not pass and that an
/// operator must act; the agent that owns a mob reads the answer it reads
/// when every mob was read, which always says that its count may be
/// incomplete. Nothing is written.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_while_a_mobs_store_cannot_be_read_is_refused_and_says_what_was_not_read() {
    const BYSTANDER: &str = "bystander-a";
    const OWNER: &str = "owner-b";
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let kept = format!("{mob_id}-kept");
    let model = OwnToolsModel::default();
    let store = {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        host_creates(&runtime, BYSTANDER, "worker").await;
        host_creates(&runtime, OWNER, "worker").await;
        creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let owner_session = seat_of(&runtime, OWNER).await.0;
        session_owns_a_mob(&runtime, &owner_session, &kept).await;
        let store = runtime
            .mob_runtime()
            .agent_mob_mcp_state()
            .expect("the agent mob tools' state")
            .persistent_mob_store_path(&meerkat_mob::MobId::from(child.as_str()))
            .expect("the mob tools keep their mobs under a persistent root");
        assert!(store.exists(), "the mob has a store file: {store:?}");
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
        store
    };
    custody_wait::predecessor_custody_released(temp.path()).await;
    // The store is damaged while the gateway is down.
    for sidecar in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{sidecar}", store.display()));
    }
    std::fs::write(&store, b"not a sqlite database").expect("damage the mob's store");

    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    // A lookup of the mob meets the damaged store, which is quarantined from
    // then on (when the start's own sweep has not met it first).
    let lookup = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state")
        .handle_for(&meerkat_mob::MobId::from(child.as_str()))
        .await
        .map(|_| ());
    assert!(
        matches!(&lookup, Err(meerkat_mob::MobError::MobQuarantined { .. })),
        "the damaged store is quarantined: {lookup:?}"
    );

    let host = ChangeRequester::host("ops");
    let agent = ChangeRequester::agent_recorded(MAKER);
    let named = format!("the mob `{child}` (its store is quarantined: store_unreadable)");
    let not_known = |next: &str| {
        json!({
            "kind": "admission_unsettled",
            "correlation": "owned_mobs",
            "retryable": false,
            "detail": format!(
                "The mobs the agent owns could not all be read or reached, so the agent was \
                 not archived or removed: nothing was changed. {next}"
            ),
        })
    };
    let owns = |mobs: Option<&str>, incomplete: &str| {
        let mut data = json!({
            "kind": "owns_mobs",
            "field": "name",
            "count": 1,
            "retryable": false,
            "detail": format!(
                "The agent still owns mobs it created, and an archive or a removal would \
                 remove them: have the agent destroy its mobs first, or keep the agent. \
                 Nothing was changed. {incomplete}"
            ),
        });
        match mobs {
            Some(mob) => data["mobs"] = json!([mob]),
            // A caller that is not given the list is told, every time, that
            // the count may be incomplete.
            None => data["may_be_incomplete"] = json!(true),
        }
        data
    };
    let asks = [
        (
            BYSTANDER,
            &host,
            "host",
            not_known(&format!(
                "In the way: {named}. An operator must resolve the stores whose quarantine \
                 is other than store_unavailable and the stores this build does not read \
                 before the request can pass: asking it again does not help until then."
            )),
        ),
        (
            BYSTANDER,
            &agent,
            "agent",
            not_known(
                "An operator must act before the request can pass: asking it again does not \
                 help until then.",
            ),
        ),
        (
            OWNER,
            &host,
            "host",
            owns(
                Some(&kept),
                &format!(
                    "The list does not cover 1 other mob that could not be read or reached: \
                     {named}. An operator must resolve the stores whose quarantine is other \
                     than store_unavailable and the stores this build does not read before \
                     the request can pass."
                ),
            ),
        ),
        (
            OWNER,
            &agent,
            "agent",
            owns(
                None,
                "The count may be incomplete: this answer does not say whether other mobs \
                 could not be read or reached.",
            ),
        ),
    ];
    for (who, requester, as_whom, expected) in asks {
        let record = family_agent(&runtime, who).await;
        let seat = seat_of(&runtime, who).await;
        // What the host reads of the agent's session before the ask: an
        // agent that took no turn since the restart has no committed
        // session yet, and its archive would mark it archived.
        let session = session_observed(&runtime, &seat.0).await;
        let archive = archive_of(&runtime, who).await;
        let refused = family_change(
            &runtime,
            requester,
            &format!("archive-{who}-{as_whom}"),
            archive,
        )
        .await;
        let data = refused_data(&refused);
        assert_eq!(
            data, expected,
            "the archive of {who}, asked by the {as_whom}"
        );
        if as_whom == "agent" {
            let written = data.to_string();
            assert!(
                !written.contains(&child) && !written.contains(&kept),
                "an agent's answer names no mob: {written}"
            );
            assert!(
                !written.contains("quarantine") && !written.contains("store_unreadable"),
                "an agent's answer holds no cause of a mob that could not be read: {written}"
            );
        }
        assert_eq!(
            (
                family_agent(&runtime, who).await,
                seat_of(&runtime, who).await,
                session_observed(&runtime, &seat.0).await,
            ),
            (record, seat, session),
            "nothing was written for {who}"
        );
    }
    let _ = runtime.shutdown().await;
}

/// The wire form of the refusal, on the Console's `meta/identity/archive`
/// and `meta/identity/plan` (the handlers the stdio gateway serves too):
/// JSON-RPC error `-32058` whose data is the refusal. An administrator is
/// given the mobs; a signed-in person who may change the agent and does not
/// administer the runtime is told how many they are, and no more.
#[tokio::test(flavor = "multi_thread")]
async fn the_archive_call_answers_owns_mobs_and_names_the_mobs_only_to_an_administrator() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]
"#,
    )
    .await;
    assert!(runtime.attach_identity_policy(owning_policy(), IdentityFamilyOptions::new()));
    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [{"name": "scout", "profile": "worker"}]}),
    )
    .await;
    assert_eq!(console_ok(&made)["outcome"], json!("done"), "{made:#}");
    let child = format!("{}-child", runtime.mob_handle().mob_id());
    let session = seat_of(&runtime, "scout").await.0;
    session_owns_a_mob(&runtime, &session, &child).await;
    let read = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/get",
        json!({"name": "scout"}),
    )
    .await;
    let digest = console_ok(&read)["spec_digest"].clone();
    let archive = |subject: &'static str, request: &'static str| {
        let (app, digest) = (app.clone(), digest.clone());
        async move {
            console_rpc(
                &app,
                Some(subject),
                "meta/identity/archive",
                json!({"request_id": request, "name": "scout", "expected_spec_digest": digest}),
            )
            .await
        }
    };

    // An administrator: the code, and the refusal with the mobs.
    let answer = archive(ROOT, "root-2").await;
    let error = &answer["error"];
    assert_eq!(error["code"], json!(REFUSED), "{answer:#}");
    assert_eq!(error["message"], error["data"]["detail"], "{answer:#}");
    let mut data = error["data"].clone();
    let detail = data
        .as_object_mut()
        .and_then(|data| data.remove("detail"))
        .unwrap_or_default();
    assert_eq!(
        data,
        json!({"kind": "owns_mobs", "count": 1, "mobs": [child], "field": "name",
               "retryable": false}),
        "{answer:#}"
    );
    assert!(
        detail
            .as_str()
            .is_some_and(|detail| !detail.contains(&child)),
        "the sentence names no mob: {detail}"
    );

    // A person who may change the agent: how many, no list, and the word
    // that goes with every count given without its list.
    let answer = archive(ANN, "ann-1").await;
    let mut data = answer["error"]["data"].clone();
    if let Some(data) = data.as_object_mut() {
        data.remove("detail");
    }
    assert_eq!(answer["error"]["code"], json!(REFUSED), "{answer:#}");
    assert_eq!(
        data,
        json!({"kind": "owns_mobs", "count": 1, "may_be_incomplete": true, "field": "name",
               "retryable": false}),
        "{answer:#}"
    );

    // A plan of the archive answers the same refusal.
    let planned = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/plan",
        json!({"change": "archive", "request_id": "root-plan", "name": "scout",
               "expected_spec_digest": digest.clone()}),
    )
    .await;
    assert_eq!(planned["error"]["code"], json!(REFUSED), "{planned:#}");
    assert_eq!(
        planned["error"]["data"]["kind"],
        json!("owns_mobs"),
        "{planned:#}"
    );
    assert_eq!(
        planned["error"]["data"]["mobs"],
        json!([child]),
        "{planned:#}"
    );
    assert!(
        !family_agent(&runtime, "scout").await.agent.archived,
        "nothing was archived"
    );
    let _ = runtime.shutdown().await;
}

/// An archive a person would decide is refused when it is asked, while the
/// agent owns a mob: no decision is held, so nobody is asked to approve an
/// archive that could only be refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_that_needs_approval_is_not_held_while_the_agent_owns_mobs() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let host = ChangeRequester::host("ops");
    let made = family_change(
        &runtime,
        &host,
        "create-1",
        create_of(json!([{"name": "worker-a", "profile": "worker"}])),
    )
    .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let child = format!("{}-child", runtime.mob_handle().mob_id());
    let session = seat_of(&runtime, "worker-a").await.0;
    session_owns_a_mob(&runtime, &session, &child).await;

    let archive = archive_of(&runtime, "worker-a").await;
    let refused = family_change(&runtime, &host, "archive-1", archive.clone()).await;
    assert_eq!(
        refused_data(&refused)["kind"],
        json!("owns_mobs"),
        "{refused:?}"
    );
    assert!(
        matches!(
            operation_state(&runtime, &host, "archive-1").await,
            OperationState::Unknown
        ),
        "no decision is held for the refused archive"
    );

    // The twin: once the mob is destroyed, the same archive is held for
    // its decision.
    runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state")
        .mob_destroy(&meerkat_mob::MobId::from(child.as_str()))
        .await
        .expect("the host destroys the mob");
    let held = family_change(&runtime, &host, "archive-1", archive).await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    let _ = runtime.shutdown().await;
}

/// The guard counts the mobs an agent can destroy. The mob the agent's
/// `delegate` helpers run in is the session's own too, and the agent has no
/// tool that destroys it: it holds no work the agent keeps, and it is made
/// again at the agent's next delegation. An agent whose session owns only
/// that mob is archived as before.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_session_owns_only_its_delegation_mob_is_archived() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let made = rig
        .change(
            &host,
            "r-1",
            create_of(json!([{"name": "scout", "profile": "worker"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let session = seat_of(&rig.runtime, "scout").await.0;
    let mobs = rig
        .runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state");
    let delegation = mobs
        .get_or_create_implicit_mob_for_bridge_session(&session.to_string(), "gpt-5.5")
        .await
        .expect("the session's delegation mob");
    assert!(
        mobs.is_implicit_mob(&delegation).await,
        "the mob is the session's delegation mob"
    );

    let digest = rig.digest("scout").await;
    let archived = rig
        .change(
            &host,
            "r-2",
            IdentityChangeSpec::Archive(agent_ref("scout", &digest)),
        )
        .await;
    assert_eq!(archived.token(), "done", "{archived:?}");
    rig.shutdown().await;
}

/// The stated limit: the guard is the family's. A host that archives an
/// agent through Core's own call is not refused, and the mob the agent
/// created ends as an archived session's mobs end: it stays hosted in the
/// same process, and at the gateway's next start it is removed with its
/// store. An unarchive seats the agent again and does not bring the mob
/// back.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_through_core_is_not_refused_and_the_agents_mob_ends_at_the_next_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    let allow = || {
        meerkat_mob::IdentityChangeConsentInput::Policy(meerkat_mob::IdentityPolicyOutcome::Allow)
    };
    let operation = |name: &str| {
        meerkat_mob::IdentityOperation::new(
            name,
            meerkat_core::approval::decision::Sha256Digest::of(name.as_bytes()).as_str(),
        )
    };
    {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let archived = runtime
            .mob_handle()
            .archive_identity(
                meerkat_mob::IdentityArchiveChange::new(
                    operation("core-archive"),
                    meerkat_mob::IdentityChangeRequesterInput::host("console"),
                    MAKER,
                ),
                allow(),
            )
            .await;
        assert!(
            matches!(
                archived,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "Core's archive commits: {archived:?}"
        );
        assert_eq!(
            hosted_members(&runtime, &child).await,
            Some(vec![OWNED_WORKER.to_owned()]),
            "in the same process the mob is still hosted with its member"
        );
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
    }
    custody_wait::predecessor_custody_released(temp.path()).await;

    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    assert_eq!(
        hosted_members(&runtime, &child).await,
        None,
        "after the archive and a restart the mob is gone"
    );
    let unarchived = runtime
        .mob_handle()
        .unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(
                operation("core-unarchive"),
                meerkat_mob::IdentityChangeRequesterInput::host("console"),
                MAKER,
            ),
            allow(),
        )
        .await;
    assert!(
        matches!(
            unarchived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core's unarchive commits: {unarchived:?}"
    );
    assert_eq!(
        hosted_members(&runtime, &child).await,
        None,
        "the unarchive does not bring the mob back"
    );
    let _ = runtime.shutdown().await;
}

/// What the row below hands the seam in place of the launch's own answer:
/// it says the session owns no mob and, as it answers, creates one for the
/// session, as a run of the agent that is still going would after the
/// guard's read.
struct CreatesAMobAfterTheRead {
    mobs: Arc<meerkat_mob_mcp::MobMcpState>,
    child: String,
}

#[async_trait]
impl meerkat_meta::identity_creation::OwnedMobs for CreatesAMobAfterTheRead {
    async fn ending_with_archive_of(
        &self,
        session: &meerkat_core::types::SessionId,
    ) -> Result<Vec<meerkat_mob::MobId>, meerkat_mob::MobError> {
        mob_for_owner(&self.mobs, session, &self.child).await;
        Ok(Vec::new())
    }
}

/// The other stated limit: the guard's read and Core's commit are two
/// steps. A mob the agent creates after the read, in a run still going when
/// the archive commits, is not seen: the archive commits, the mob stays
/// hosted in the same process, and at the gateway's next start it is
/// removed, as the mobs of any archived session are.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_the_agent_creates_after_the_archives_check_is_not_seen() {
    use meerkat_meta::identity_creation::{
        ChangeCommit, CoreChangeExecutor, IdentityChangeExecutor, IdentityEntryFacts,
        RequestEnvelope, RequesterFacts, consent_of_plan, normalize_archive,
    };

    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let host = ChangeRequester::host("ops");
    {
        let (runtime, _asked, _fail_next_session) =
            launch_with(temp.path(), &mob_id, false, false).await;
        assert!(runtime.attach_identity_policy(in_process_policy(), IdentityFamilyOptions::new()));
        host_creates(&runtime, "scout", "worker").await;
        let digest = family_agent(&runtime, "scout").await.agent.spec_digest;
        let archive = normalize_archive(
            &in_process_policy(),
            &RequesterFacts::host("ops"),
            RequestEnvelope::default(),
            &IdentityEntryFacts::new("scout", digest.clone(), Some(1), "worker", BTreeMap::new()),
            &agent_ref("scout", &digest).to_archive(),
        )
        .expect("the archive is allowed");
        let seam = CoreChangeExecutor::new().with_owned_mobs(Arc::new(CreatesAMobAfterTheRead {
            mobs: runtime
                .mob_runtime()
                .agent_mob_mcp_state()
                .expect("the agent mob tools' state"),
            child: child.clone(),
        }));
        let operation = OperationId::for_request(&host.recorded(), "archive-1").expect("an id");
        let archived = seam
            .commit(ChangeCommit::new(
                &runtime.mob_handle(),
                &operation,
                &host,
                consent_of_plan(&archive.plan).expect("the rules allow it"),
                &archive.request,
            ))
            .await
            .expect("a typed outcome");
        assert_eq!(
            archived.outcome.token(),
            "done",
            "the archive commits: the mob was created after the read: {archived:?}"
        );
        assert_eq!(
            hosted_members(&runtime, &child).await,
            Some(Vec::new()),
            "in the same process the mob is hosted"
        );
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
    }
    custody_wait::predecessor_custody_released(temp.path()).await;

    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &mob_id, false, false).await;
    assert_eq!(
        hosted_members(&runtime, &child).await,
        None,
        "after a restart the mob is gone"
    );
    let _ = runtime.shutdown().await;
}

// ---------------------------------------------------------------------------
// A removal retires the agent's member as an archive does, so the mobs the
// agent's session owns end with it the same way. The family refuses a
// removal of an agent that still owns mobs as it refuses its archive.
// ---------------------------------------------------------------------------

/// The removal of the agent `name`, against the spec it holds now.
async fn removal_of(runtime: &UnifiedRuntime, name: &str) -> IdentityChangeSpec {
    IdentityChangeSpec::Remove(agent_ref(
        name,
        &family_agent(runtime, name).await.agent.spec_digest,
    ))
}

/// Whether an agent holds the name `name`, as the host reads it.
async fn agent_exists(runtime: &UnifiedRuntime, name: &str) -> bool {
    runtime
        .identity_family()
        .expect("the family is attached")
        .read(
            &runtime.mob_handle(),
            &ChangeRequester::host("ops"),
            IdentityRead::Get(GetAgent::new(name)),
        )
        .await
        .is_ok()
}

/// An agent created at run time creates a mob with its own tool. The host's
/// removal of the agent is refused `owns_mobs`, about `name`, with the mob
/// named, and nothing is written: the agent's record, its seat and the mob
/// with its member read as before, and no operation is recorded. Once the
/// agent has destroyed its mob with its own tool, the same request removes
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_of_an_agent_that_still_owns_a_mob_is_refused_and_writes_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    let host = ChangeRequester::host("ops");
    host_creates(&runtime, MAKER, "planner").await;
    creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
    let record = family_agent(&runtime, MAKER).await;
    let seat = seat_of(&runtime, MAKER).await;

    let removal = removal_of(&runtime, MAKER).await;
    let refused = family_change(&runtime, &host, "remove-1", removal.clone()).await;
    let mut data = refused_data(&refused);
    let detail = data
        .as_object_mut()
        .and_then(|data| data.remove("detail"))
        .unwrap_or_default();
    assert_eq!(
        data,
        json!({"kind": "owns_mobs", "count": 1, "mobs": [child], "field": "name",
               "retryable": false}),
        "{refused:?}"
    );
    assert!(
        detail.as_str().is_some_and(
            |detail| detail.contains("destroy") && detail.contains("Nothing was changed")
        ),
        "the refusal says what to do: {detail}"
    );
    assert_eq!(
        family_agent(&runtime, MAKER).await,
        record,
        "the agent's record is as it was"
    );
    assert_eq!(
        seat_of(&runtime, MAKER).await,
        seat,
        "the agent's seat is as it was"
    );
    assert_eq!(
        hosted_members(&runtime, &child).await,
        Some(vec![OWNED_WORKER.to_owned()]),
        "the mob is hosted with its member"
    );
    assert!(
        matches!(
            operation_state(&runtime, &host, "remove-1").await,
            OperationState::Unknown
        ),
        "no operation is recorded for the refused removal"
    );

    destroys_its_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
    let removed = family_change(&runtime, &host, "remove-1", removal).await;
    assert_eq!(
        removed.token(),
        "done",
        "the same request commits once the agent owns no mob: {removed:?}"
    );
    assert!(!agent_exists(&runtime, MAKER).await, "the agent is removed");
    let _ = runtime.shutdown().await;
}

/// The wire form of a refused removal, on the Console's
/// `meta/identity/remove` and `meta/identity/plan`: JSON-RPC error `-32058`
/// whose data is the refusal. An administrator is given the mobs; a
/// signed-in person who may remove the agent and does not administer the
/// runtime is told how many they are, and no more, on the call and on its
/// plan.
#[tokio::test(flavor = "multi_thread")]
async fn the_remove_call_answers_owns_mobs_and_names_the_mobs_only_to_an_administrator() {
    const ROOT: &str = "root@example.org";
    const ANN: &str = "ann@example.org";
    let temp = tempfile::tempdir().unwrap();
    let (runtime, app) = console_under(
        temp.path(),
        r#"
enabled = true
admins = ["root@example.org"]

[[rules]]
id = "works"
actions = ["agent.identity.create", "agent.view", "agent.identity.manage", "agent.identity.remove"]
"#,
    )
    .await;
    assert!(runtime.attach_identity_policy(owning_policy(), IdentityFamilyOptions::new()));
    let made = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/create",
        json!({"request_id": "root-1", "agents": [{"name": "scout", "profile": "worker"}]}),
    )
    .await;
    assert_eq!(console_ok(&made)["outcome"], json!("done"), "{made:#}");
    let child = format!("{}-child", runtime.mob_handle().mob_id());
    let session = seat_of(&runtime, "scout").await.0;
    session_owns_a_mob(&runtime, &session, &child).await;
    let read = console_rpc(
        &app,
        Some(ROOT),
        "meta/identity/get",
        json!({"name": "scout"}),
    )
    .await;
    let digest = console_ok(&read)["spec_digest"].clone();
    let ask = |subject: &'static str, method: &'static str, request: &'static str| {
        let (app, digest) = (app.clone(), digest.clone());
        async move {
            let mut params =
                json!({"request_id": request, "name": "scout", "expected_spec_digest": digest});
            if method == "meta/identity/plan" {
                params["change"] = json!("remove");
            }
            let answer = console_rpc(&app, Some(subject), method, params).await;
            assert_eq!(answer["error"]["code"], json!(REFUSED), "{answer:#}");
            let mut data = answer["error"]["data"].clone();
            if let Some(data) = data.as_object_mut() {
                data.remove("detail");
            }
            data
        }
    };
    let listed = json!({"kind": "owns_mobs", "count": 1, "mobs": [child], "field": "name",
                        "retryable": false});
    let counted = json!({"kind": "owns_mobs", "count": 1, "may_be_incomplete": true,
                         "field": "name", "retryable": false});
    assert_eq!(
        ask(ROOT, "meta/identity/remove", "root-2").await,
        listed,
        "an administrator's removal"
    );
    assert_eq!(
        ask(ROOT, "meta/identity/plan", "root-plan").await,
        listed,
        "an administrator's plan"
    );
    assert_eq!(
        ask(ANN, "meta/identity/remove", "ann-1").await,
        counted,
        "a person's removal"
    );
    assert_eq!(
        ask(ANN, "meta/identity/plan", "ann-plan").await,
        counted,
        "a person's plan"
    );
    assert!(agent_exists(&runtime, "scout").await, "nothing was removed");
    let _ = runtime.shutdown().await;
}

/// A removal a person would decide is refused when it is asked, while the
/// agent owns a mob: no decision is held. Once the mob is destroyed the
/// same removal is held for its decision.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_that_needs_approval_is_not_held_while_the_agent_owns_mobs() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let host = ChangeRequester::host("ops");
    host_creates(&runtime, "worker-a", "worker").await;
    let child = format!("{}-child", runtime.mob_handle().mob_id());
    let session = seat_of(&runtime, "worker-a").await.0;
    session_owns_a_mob(&runtime, &session, &child).await;

    let removal = removal_of(&runtime, "worker-a").await;
    let refused = family_change(&runtime, &host, "remove-1", removal.clone()).await;
    assert_eq!(
        refused_data(&refused)["kind"],
        json!("owns_mobs"),
        "{refused:?}"
    );
    assert!(
        matches!(
            operation_state(&runtime, &host, "remove-1").await,
            OperationState::Unknown
        ),
        "no decision is held for the refused removal"
    );
    runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the agent mob tools' state")
        .mob_destroy(&meerkat_mob::MobId::from(child.as_str()))
        .await
        .expect("the host destroys the mob");
    let held = family_change(&runtime, &host, "remove-1", removal).await;
    assert_eq!(held.token(), "pending_decision", "{held:?}");
    let _ = runtime.shutdown().await;
}

/// The person the approver map names approves the decision `decision_id`,
/// after a host channel showed it to its approvers.
async fn approve(runtime: &UnifiedRuntime, decision_id: &str) {
    use meerkat_core::approval::decision::{
        ApproverId, DecisionId, DecisionReference, PresentationAudience, PresentationRecord,
    };

    let owner = runtime.durable_decisions().owner().clone();
    let row = owner
        .get(&DecisionId::new(decision_id).expect("a decision id"))
        .expect("the decision is read");
    owner
        .present(
            &row.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: ApproverId::new(APPROVERS).expect("approver"),
                },
                &row.descriptor.rendering,
                None,
                DecisionReference::new("chat:owners").expect("channel"),
                DecisionReference::new(format!("message-{}", now_ms())).expect("message"),
                now_ms(),
            ),
        )
        .expect("present");
    struct NoNotices;
    #[async_trait]
    impl meerkat_meta::DecisionNoticeSink for NoNotices {
        async fn deliver(&self, _line: String) -> bool {
            true
        }
    }
    let connection = meerkat_meta::StdioDecisionConnection::new(
        runtime.durable_decisions().realm(),
        Arc::new(NoNotices) as Arc<dyn meerkat_meta::DecisionNoticeSink>,
    );
    let line =
        json!({"jsonrpc": "2.0", "id": "decide", "method": "meta/decisions/decide", "params": {
            "decision_id": decision_id,
            "approve": true,
            "presented_digest": row.descriptor.subject_digest.to_string(),
            "attestation": {
                "ingress": "chat",
                "subject": OWNER,
                "scope": "chat-session-1",
                "event_ref": format!("chat:event:{decision_id}"),
                "observed_at_ms": now_ms(),
            },
        }})
        .to_string();
    let answer: Value = serde_json::from_str(
        &connection
            .handle_line(runtime, &line)
            .await
            .expect("a decision method answers"),
    )
    .expect("answer JSON");
    assert!(answer["error"].is_null(), "{answer:#}");
}

/// An archive and a removal that were held while their agents owned no mob,
/// and are approved after each agent's session came to own one, are refused
/// when they are carried out: neither agent is archived or removed, and
/// each operation reads back as a decision that ended, whose sentence names
/// `owns_mobs`.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_archive_or_removal_is_refused_when_carried_out_while_the_agent_owns_mobs() {
    let temp = tempfile::tempdir().unwrap();
    let (runtime, _asked, _fail_next_session) =
        launch_with(temp.path(), &fresh_mob_id(), false, true).await;
    assert!(runtime.attach_identity_policy(held_policy(), IdentityFamilyOptions::new()));
    let host = ChangeRequester::host("ops");
    host_creates(&runtime, "worker-a", "worker").await;
    host_creates(&runtime, "worker-b", "worker").await;

    let archive = archive_of(&runtime, "worker-a").await;
    let removal = removal_of(&runtime, "worker-b").await;
    let held_archive = family_change(&runtime, &host, "archive-1", archive).await;
    let held_removal = family_change(&runtime, &host, "remove-1", removal).await;
    for held in [&held_archive, &held_removal] {
        assert_eq!(held.token(), "pending_decision", "{held:?}");
    }

    // Each agent's session comes to own a mob while its change waits.
    for name in ["worker-a", "worker-b"] {
        let child = format!("{}-{name}-child", runtime.mob_handle().mob_id());
        let session = seat_of(&runtime, name).await.0;
        session_owns_a_mob(&runtime, &session, &child).await;
    }
    approve(&runtime, &decision_of(&held_archive)).await;
    approve(&runtime, &decision_of(&held_removal)).await;

    for request in ["archive-1", "remove-1"] {
        let deadline = std::time::Instant::now() + TURN_BOUND;
        let ended = loop {
            match operation_state(&runtime, &host, request).await {
                OperationState::Outcome(outcome) if outcome.token() != "pending_decision" => {
                    break outcome;
                }
                _ => {}
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{request}: the approved change was not carried out"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let data = refused_data(&ended);
        assert_eq!(
            data["kind"],
            json!("decision_closed"),
            "{request}: {data:#}"
        );
        assert!(
            data["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("owns_mobs")),
            "{request}: the sentence names why it was refused: {data:#}"
        );
        assert!(
            data.get("mobs").is_none() && data.get("count").is_none(),
            "{request}: the closed decision names no mob and no number: {data:#}"
        );
    }
    assert!(
        !family_agent(&runtime, "worker-a").await.agent.archived,
        "the agent is not archived"
    );
    assert!(
        agent_exists(&runtime, "worker-b").await,
        "the agent is not removed"
    );
    let _ = runtime.shutdown().await;
}

/// The stated limit holds for a removal too: a host that removes an agent
/// through Core's own call is not refused, and the mob the agent created
/// stays hosted in the same process and is removed at the gateway's next
/// start.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_through_core_is_not_refused_and_the_agents_mob_ends_at_the_next_start() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = OwnToolsModel::default();
    {
        let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
        host_creates(&runtime, MAKER, "planner").await;
        creates_a_mob_with_its_own_tool(&runtime, &model, MAKER, &child).await;
        let removed = runtime
            .mob_handle()
            .remove_identity(
                meerkat_mob::IdentityRemoval::new(
                    meerkat_mob::IdentityOperation::new(
                        "core-remove",
                        meerkat_core::approval::decision::Sha256Digest::of(b"core-remove").as_str(),
                    ),
                    meerkat_mob::IdentityChangeRequesterInput::host("console"),
                    MAKER,
                ),
                meerkat_mob::IdentityChangeConsentInput::Policy(
                    meerkat_mob::IdentityPolicyOutcome::Allow,
                ),
            )
            .await;
        assert!(
            matches!(
                removed,
                Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
            ),
            "Core's removal commits: {removed:?}"
        );
        assert_eq!(
            hosted_members(&runtime, &child).await,
            Some(vec![OWNED_WORKER.to_owned()]),
            "in the same process the mob is still hosted with its member"
        );
        let report = runtime.shutdown().await;
        // The next launch reopens this state directory in this process: the
        // teardown is read settled, and the launch waits for the custody.
        custody_wait::teardown_settled(&report);
    }
    custody_wait::predecessor_custody_released(temp.path()).await;

    let runtime = launch_owning(temp.path(), &mob_id, model.clone()).await;
    assert_eq!(
        hosted_members(&runtime, &child).await,
        None,
        "after the removal and a restart the mob is gone"
    );
    let _ = runtime.shutdown().await;
}

/// The grant is judged first. An agent whose grant does not admit a change
/// of the agent it names is answered what it is answered for an agent that
/// owns no mob, for an archive and for a removal: never `owns_mobs`, and no
/// number of mobs.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_grant_does_not_admit_the_change_is_not_told_of_the_mobs() {
    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    // An agent of a profile without the mob tools holds no spawn grant; the
    // rows' rules still let it ask.
    let ungranted = ChangeRequester::agent_recorded(HOST_A);
    for name in ["plain", "owner"] {
        let made = rig
            .change(
                &host,
                &format!("create-{name}"),
                create_of(json!([{"name": name, "profile": "worker"}])),
            )
            .await;
        assert_eq!(made.token(), "done", "{made:?}");
    }
    let child = format!("{}-child", rig.runtime.mob_handle().mob_id());
    let session = seat_of(&rig.runtime, "owner").await.0;
    session_owns_a_mob(&rig.runtime, &session, &child).await;

    for change in ["archive", "remove"] {
        let ask = |name: &'static str| {
            let rig = &rig;
            let ungranted = ungranted.clone();
            async move {
                let agent = agent_ref(name, &rig.digest(name).await);
                let spec = if change == "archive" {
                    IdentityChangeSpec::Archive(agent)
                } else {
                    IdentityChangeSpec::Remove(agent)
                };
                let outcome = rig
                    .change(&ungranted, &format!("{change}-{name}"), spec)
                    .await;
                let mut data = refused_data(&outcome);
                if let Some(data) = data.as_object_mut() {
                    data.remove("detail");
                }
                data
            }
        };
        let plain = ask("plain").await;
        let owner = ask("owner").await;
        assert_ne!(
            plain["kind"],
            json!("owns_mobs"),
            "{change}: the grant refuses the agent: {plain:#}"
        );
        assert_eq!(
            owner, plain,
            "{change}: the same answer whether or not the agent owns a mob"
        );
    }
    rig.shutdown().await;
}

/// What the row below hands the seam in place of the launch's own answer:
/// the hosted mobs cannot be read.
struct UnreadableMobs;

#[async_trait]
impl meerkat_meta::identity_creation::OwnedMobs for UnreadableMobs {
    async fn ending_with_archive_of(
        &self,
        _session: &meerkat_core::types::SessionId,
    ) -> Result<Vec<meerkat_mob::MobId>, meerkat_mob::MobError> {
        Err(meerkat_mob::MobError::Internal(
            "failed to read persistent mob root '/host/private/mobs'".to_owned(),
        ))
    }
}

/// The check fails closed. When the launch cannot say which mobs it hosts,
/// an archive and a removal are not made: the seam ends with no outcome and
/// the agent stands as it was.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_or_removal_is_not_made_when_the_hosted_mobs_cannot_be_read() {
    use meerkat_meta::identity_creation::{
        ChangeCommit, CoreChangeExecutor, IdentityChangeExecutor, IdentityEntryFacts,
        RequestEnvelope, RequesterFacts, consent_of_plan, normalize_archive, normalize_remove,
    };

    let temp = tempfile::tempdir().unwrap();
    let rig = boot(temp.path(), false, None).await;
    let host = ChangeRequester::host("ops");
    let made = rig
        .change(
            &host,
            "create-1",
            create_of(json!([{"name": "scout", "profile": "worker"}])),
        )
        .await;
    assert_eq!(made.token(), "done", "{made:?}");
    let digest = rig.digest("scout").await;
    let policy = in_process_policy();
    let facts = RequesterFacts::host("ops");
    let entry =
        IdentityEntryFacts::new("scout", digest.clone(), Some(1), "worker", BTreeMap::new());
    let archive = normalize_archive(
        &policy,
        &facts,
        RequestEnvelope::default(),
        &entry,
        &agent_ref("scout", &digest).to_archive(),
    )
    .expect("the archive is allowed");
    let removal = normalize_remove(
        &policy,
        &facts,
        RequestEnvelope::default(),
        &entry,
        &agent_ref("scout", &digest).to_remove(),
    )
    .expect("the removal is allowed");
    let seam = CoreChangeExecutor::new().with_owned_mobs(Arc::new(UnreadableMobs));
    let mob = rig.runtime.mob_handle();
    for (request_id, normalized) in [("archive-1", &archive), ("remove-1", &removal)] {
        let operation = OperationId::for_request(&host.recorded(), request_id).expect("an id");
        let answered = seam
            .commit(ChangeCommit::new(
                &mob,
                &operation,
                &host,
                consent_of_plan(&normalized.plan).expect("the rules allow it"),
                &normalized.request,
            ))
            .await;
        assert!(
            answered.is_err(),
            "{request_id}: the change is not made: {answered:?}"
        );
    }
    let record = rig.agent("scout").await.expect("the agent stands");
    assert!(!record.agent.archived, "the agent is not archived");
    rig.shutdown().await;
}

/// The stdio host reads an agent's tools: every family once, with what
/// the profile says, what is stored, what the next build mounts and which
/// switches a change may store. An agent its host configures is changed
/// in configuration, and the read says so; a profile alone is read for a
/// new agent, and the read says what the host's policy gives a change of
/// its tools: nothing while no rule names the tools class, and, where a
/// rule names it, that the host may change them, with no refusal. The
/// profiles of this mob switch on neither the shell nor image generation,
/// so its host composes neither and the read says they are not offered. No
/// read of the first launch wakes an agent.
///
/// Each unit also lists its family's tools as entries, which the row
/// asserts for themselves beside the unit's own members. Where the host's
/// policy gives the host no change of tools, every entry refuses its
/// adding and its handing back as the page refuses the whole
/// (`access_denied`, the token for a refusal that is no reason token of
/// its own). Where a rule names the tools class, each entry answers for
/// its own tool: one the profile gives has nothing to add, one of a family
/// with no table is not added by itself, a built-in tool can be added, and
/// each can be handed back.
#[test]
fn the_host_reads_an_agents_tools_and_wakes_nothing() {
    let scratch = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_keyless(scratch.path(), Some(worker_policy()));
    let by_id = |page: &Value| -> serde_json::Map<String, Value> {
        page["units"]
            .as_array()
            .expect("units")
            .iter()
            .map(|unit| (unit["id"].as_str().expect("id").to_owned(), unit.clone()))
            .collect()
    };
    // A unit's own members, with its entries set apart: the entries are
    // asserted for themselves.
    let own_members = |unit: &Value| -> Value {
        let mut unit = unit.clone();
        unit.as_object_mut().expect("a unit").remove("entries");
        unit
    };
    // The entries of a unit: every tool of the family, one entry each.
    let entries_of = |unit: &Value| -> Vec<Value> {
        unit["entries"]
            .as_array()
            .expect("the unit's entries")
            .clone()
    };
    // The entry of the tool `tool` in a page, whichever unit lists it.
    let entry_in = |page: &Value, tool: &str| -> Value {
        page["units"]
            .as_array()
            .expect("units")
            .iter()
            .flat_map(|unit| unit["entries"].as_array().expect("entries").iter())
            .find(|entry| entry["name"] == json!(tool))
            .unwrap_or_else(|| panic!("no entry of {tool}: {page:#}"))
            .clone()
    };
    // The same native summaries on a profile and a dormant agent, regardless
    // of who can edit the entries. No patch grammar or model instructions.
    let assert_descriptions = |page: &Value| {
        for (name, summary) in [
            ("task_create", "Create a new task in the project task list"),
            ("datetime", "Get the current date and time."),
            (
                "apply_patch",
                "Apply a patch that adds, deletes, updates, or moves files.",
            ),
            ("no_action", "End this turn without acting."),
        ] {
            assert_eq!(
                entry_in(page, name)["description"].as_str(),
                Some(summary),
                "{name}"
            );
        }
    };
    let refused = json!({"allowed": false, "reason": "access_denied"});
    let allowed = json!({"allowed": true});

    let of_the_profile = gateway.ok("meta/identity/tools", json!({"profile": "worker"}));
    assert_descriptions(&of_the_profile);
    assert_eq!(of_the_profile["profile"], json!("worker"));
    assert!(
        of_the_profile.get("spec_digest").is_none(),
        "{of_the_profile:#}"
    );
    assert_eq!(of_the_profile["can_change"], json!(false));
    assert_eq!(
        of_the_profile["change_refusal"],
        json!({"kind": "change_denied", "change": "tools"}),
        "no rule of the policy names the tools class: {of_the_profile:#}"
    );
    let units = by_id(&of_the_profile);
    assert_eq!(units.len(), 8, "{of_the_profile:#}");
    assert_eq!(
        of_the_profile["units"].as_array().map(Vec::len),
        Some(units.len()),
        "every family once: {of_the_profile:#}"
    );
    assert_eq!(
        own_members(&units["comms"]),
        json!({
            "kind": "family",
            "id": "comms",
            "preset": "on",
            "resolved": {"state": "on"},
            "switchable": {"enable": false, "disable": false, "reason": "always_on"},
        })
    );
    assert_eq!(
        own_members(&units["memory"]),
        json!({
            "kind": "family",
            "id": "memory",
            "preset": "off",
            "resolved": {"state": "off"},
            "switchable": {"enable": true, "disable": false, "reason": "not_removed_per_agent"},
        })
    );
    for family in ["shell", "image_generation"] {
        assert_eq!(
            own_members(&units[family]),
            json!({
                "kind": "family",
                "id": family,
                "preset": "off",
                "resolved": {"state": "off", "lock": "not_offered_by_host"},
                "switchable": {"enable": false, "disable": false, "reason": "not_offered_by_host"},
            }),
            "{family}"
        );
    }
    for (family, grant) in [
        ("workgraph", "workgraph_namespace"),
        ("mob", "spawn_profiles"),
    ] {
        assert_eq!(
            units[family]["switchable"],
            json!({"enable": false, "disable": false, "reason": "grants_authority"}),
            "{family}"
        );
        assert_eq!(units[family]["grants"], json!([grant]), "{family}");
    }
    // No unit's disable is storable.
    for (family, unit) in &units {
        assert_eq!(
            unit["switchable"]["disable"],
            json!(false),
            "{family}: {unit:#}"
        );
    }
    // Every unit lists its family's tools as entries: the tool's name as
    // its title, what the profile gives for it, and nothing stored, since
    // a profile alone names no agent. No rule of this policy gives the
    // host a change of tools, so each entry refuses its adding and its
    // handing back as the page refuses the whole.
    for (family, unit) in &units {
        for entry in entries_of(unit) {
            assert_eq!(entry["title"], entry["name"], "{family}: {entry:#}");
            assert_eq!(entry["profile"], unit["preset"], "{family}: {entry:#}");
            assert!(entry.get("stored").is_none(), "{family}: {entry:#}");
            if family == "builtins" {
                assert!(
                    entry["description"].as_str().is_some_and(|s| !s.is_empty()),
                    "missing native description for {}",
                    entry["name"]
                );
            } else {
                assert!(entry.get("description").is_none(), "{family}: {entry:#}");
            }
            assert_eq!(entry["add"], refused, "{family}: {entry:#}");
            assert_eq!(entry["hand_back"], refused, "{family}: {entry:#}");
        }
    }
    assert_eq!(
        entry_in(&of_the_profile, "send_message"),
        json!({
            "name": "send_message",
            "title": "send_message",
            "profile": "on",
            "add": refused,
            "hand_back": refused,
        }),
        "a tool of the comms family: {of_the_profile:#}"
    );
    assert!(
        entries_of(&units["comms"])
            .iter()
            .any(|entry| entry["name"] == json!("send_message")),
        "the comms unit lists its own tools: {of_the_profile:#}"
    );
    assert!(
        entries_of(&units["builtins"])
            .iter()
            .any(|entry| entry["name"] == json!("datetime")),
        "the built-in unit lists its own tools: {of_the_profile:#}"
    );

    // An agent its host configures.
    let record = gateway.get(HOST_A);
    let of_the_agent = gateway.ok("meta/identity/tools", json!({"name": HOST_A}));
    assert_descriptions(&of_the_agent);
    assert_eq!(of_the_agent["profile"], json!("worker"));
    assert_eq!(
        of_the_agent["spec_digest"], record["spec_digest"],
        "one digest"
    );
    assert!(
        of_the_agent.get("spec_revision").is_none(),
        "{of_the_agent:#}"
    );
    assert_eq!(of_the_agent["can_change"], json!(false));
    assert_eq!(
        of_the_agent["change_refusal"],
        json!({"kind": "owner_read_only"}),
        "{of_the_agent:#}"
    );
    for (family, unit) in by_id(&of_the_agent) {
        assert_eq!(unit["override"], json!("inherit"), "{family}: {unit:#}");
        assert_ne!(
            unit["active"]["source"],
            json!("live"),
            "{family}: {unit:#}"
        );
        assert_ne!(unit["usable"]["state"], json!("yes"), "{family}: {unit:#}");
        assert_eq!(unit["preset"], units[&family]["preset"], "{family}");
        assert_eq!(unit["resolved"], units[&family]["resolved"], "{family}");
        assert_eq!(unit["switchable"], units[&family]["switchable"], "{family}");
        // An agent its host configures is changed in configuration: no
        // entry of it can be added or handed back here.
        for entry in entries_of(&unit) {
            assert!(entry.get("stored").is_none(), "{family}: {entry:#}");
            assert_eq!(entry["add"], refused, "{family}: {entry:#}");
            assert_eq!(entry["hand_back"], refused, "{family}: {entry:#}");
        }
    }
    assert!(
        !of_the_agent.to_string().contains("null"),
        "{of_the_agent:#}"
    );

    // The read's own refusals.
    let nobody = gateway.refused("meta/identity/tools", json!({"name": "nobody"}));
    assert_eq!(nobody["kind"], json!("identity_unknown"), "{nobody:#}");
    assert_eq!(nobody["field"], json!("name"), "{nobody:#}");
    let no_profile = gateway.refused("meta/identity/tools", json!({"profile": "nope"}));
    assert_eq!(
        no_profile["kind"],
        json!("profile_unknown"),
        "{no_profile:#}"
    );
    assert_eq!(no_profile["field"], json!("profile"), "{no_profile:#}");
    let neither = gateway.refused("meta/identity/tools", json!({}));
    assert_eq!(neither["kind"], json!("invalid_request"), "{neither:#}");
    assert_eq!(neither["field"], json!("name"), "{neither:#}");
    let unknown_member = gateway.refused("meta/identity/tools", json!({"identity": HOST_A}));
    assert_eq!(
        unknown_member["kind"],
        json!("invalid_request"),
        "{unknown_member:#}"
    );

    let after = gateway.listed(json!({}));
    for name in [HOST_A, DESK, REVIEWER] {
        assert_eq!(
            named(&after, name)["readiness"],
            json!("dormant"),
            "no read woke {name}: {after:?}"
        );
    }
    drop(gateway);

    // Under a policy whose rule names the tools class, the host's change
    // is admitted by the rules, and nothing else stands in its way: the
    // read says the host may change them, and carries no refusal.
    let mut policy = worker_policy();
    tools_ruled_as_the_first_rule(&mut policy);
    let second = tempfile::tempdir().unwrap();
    let mut gateway = Gateway::launched_keyless(second.path(), Some(policy));
    let admitted = gateway.ok("meta/identity/tools", json!({"profile": "worker"}));
    assert_descriptions(&admitted);
    assert_eq!(admitted["can_change"], json!(true), "{admitted:#}");
    assert!(admitted.get("change_refusal").is_none(), "{admitted:#}");
    assert_eq!(admitted["access_configured"], json!(true), "{admitted:#}");
    assert_eq!(admitted["removal"], json!("not_supported"), "{admitted:#}");
    // The host may change these tools, and each entry answers for its own
    // tool: one the profile gives has nothing to add; one of a family
    // with no table is not added by itself; a built-in tool can be added;
    // each can be handed back.
    assert_eq!(
        entry_in(&admitted, "send_message"),
        json!({
            "name": "send_message",
            "title": "send_message",
            "profile": "on",
            "add": {"allowed": false, "reason": "tool_given_by_profile"},
            "hand_back": allowed,
        }),
        "{admitted:#}"
    );
    assert_eq!(
        entry_in(&admitted, "memory_search")["add"],
        json!({"allowed": false, "reason": "tool_family_has_no_table"}),
        "{admitted:#}"
    );
    assert_eq!(
        entry_in(&admitted, "datetime")["add"],
        allowed,
        "{admitted:#}"
    );
    for tool in ["memory_search", "datetime"] {
        assert_eq!(
            entry_in(&admitted, tool)["hand_back"],
            allowed,
            "{tool}: {admitted:#}"
        );
    }
    // The profile no rule names keeps the denial, on the page and on
    // every entry.
    let denied = gateway.ok("meta/identity/tools", json!({"profile": "reviewer"}));
    assert_eq!(
        denied["change_refusal"]["kind"],
        json!("change_denied"),
        "{denied:#}"
    );
    for (family, unit) in by_id(&denied) {
        for entry in entries_of(&unit) {
            assert_eq!(entry["add"], refused, "{family}: {entry:#}");
            assert_eq!(entry["hand_back"], refused, "{family}: {entry:#}");
        }
    }
}

/// One agent's single added tool reaches its next turn in the same
/// session, without the rest of its family. The hand-back takes it
/// away on the next turn. Neither save sends work. A sibling on the
/// same profile keeps its own tools through both changes.
///
/// The reads are those of the row before this one: READBACK, the family's
/// read of each agent's tools (`meta/identity/tools`), here with the
/// family's entries, one per tool; and THE SESSION'S OWN LIST, the tools
/// the member's next model request carries
/// (`meta/identity/resolved_tools`). The family's tools are named by the
/// read's own entries, so "no other tool of the family" is judged against
/// every tool the read lists. Neither read is a call of a tool. This row
/// opens no socket and hands its child no address; it prints whether it
/// found the loopback interface alone, and refuses to run otherwise when
/// [`REQUIRE_LOOPBACK_ONLY`] is set.
#[test]
fn a_single_added_tool_reaches_the_targets_next_build_without_its_family_and_never_the_sibling() {
    const FAMILY: &str = "builtins";
    const TARGET: &str = "target";
    const SIBLING: &str = "sibling";
    /// The tool added: a harmless tool of the family. It reads the clock.
    const ADDED: &str = "datetime";
    // The doctor's count is of stored agent choices, not of tools active in a session.
    fn assert_saved_choices(gateway: &mut Gateway, state: &Path, expected: usize) {
        use meerkat_core::storage_diagnostics::{FindingSeverity, StorageDiagnosis};
        let answer = gateway.ok("meta/storage/doctor", json!({"state_dir": state}));
        let diagnosis: StorageDiagnosis = serde_json::from_value(answer["diagnosis"].clone())
            .expect("storage doctor returned a diagnosis");
        let own = state.join("event_log.sqlite3");
        let mut findings = diagnosis.findings.iter().filter(|f| {
            f.code == meerkat_store::doctor::FINDING_IDENTITY_TOOL_CHOICES
                && f.path.as_deref() == Some(own.as_path())
        });
        let finding = findings.next().expect("a census for the launch mob store");
        assert!(findings.next().is_none(), "one census for that store");
        assert_eq!(finding.severity, FindingSeverity::Info);
        assert_eq!(
            finding.message,
            format!(
                "{expected} identity-store row(s) of this mob store hold a tool choice of their own (0 unreadable, for which that is not known)"
            )
        );
    }
    // READBACK: the family's unit of an agent's tools.
    fn unit(gateway: &mut Gateway, name: &str) -> Value {
        gateway.ok("meta/identity/tools", json!({"name": name}))["units"]
            .as_array()
            .expect("units")
            .iter()
            .find(|unit| unit["id"] == json!(FAMILY))
            .expect("the family's unit")
            .clone()
    }
    // The entry of one tool in a unit.
    fn entry(unit: &Value, tool: &str) -> Value {
        unit["entries"]
            .as_array()
            .expect("the unit's entries")
            .iter()
            .find(|entry| entry["name"] == json!(tool))
            .expect("the tool's entry")
            .clone()
    }
    // The family's tools the member has mounted, as the unit names them.
    fn mounted(unit: &Value) -> Vec<String> {
        unit.get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .map(|tool| tool.as_str().expect("a tool name").to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }
    // THE SESSION'S OWN LIST: the names the next model request carries.
    fn offered(gateway: &mut Gateway, name: &str) -> Vec<String> {
        let answer = gateway.ok("meta/identity/resolved_tools", json!({"identity": name}));
        assert_eq!(answer["tools_source"], json!("live"), "{name}: {answer:#}");
        answer["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool.as_str().expect("a tool name").to_owned())
            .collect()
    }
    // What stays the same for the sibling whether or not it is built anew:
    // its record, the family's unit and every other family's stored and
    // resolved members.
    fn sibling_record(gateway: &mut Gateway) -> Value {
        let units = gateway.ok("meta/identity/tools", json!({"name": SIBLING}))["units"].clone();
        let stored: Vec<Value> = units
            .as_array()
            .expect("units")
            .iter()
            .map(|unit| {
                json!({
                    "id": unit["id"],
                    "override": unit["override"],
                    "resolved": unit["resolved"],
                    "entries": unit["entries"],
                })
            })
            .collect();
        json!({
            "spec_digest": gateway.get(SIBLING)["spec_digest"],
            "tool_overrides": gateway.get(SIBLING).get("tool_overrides"),
            "units": stored,
        })
    }
    // One change of the agent `name` at the digest its record has.
    fn change(
        gateway: &mut Gateway,
        name: &str,
        method: &str,
        request_id: &str,
        set: Option<Value>,
    ) {
        let mut params = json!({
            "request_id": request_id,
            "name": name,
            "expected_spec_digest": gateway.digest(name),
        });
        if let Some(set) = set {
            params["set"] = set;
        }
        let answer = gateway.ok(method, params);
        let outcome = answer["outcome"].clone();
        assert_eq!(outcome, json!("done"), "{method} {request_id}: {answer:#}");
    }
    // The next build of `name`: archived, unarchived, and given a turn.
    fn built_anew(gateway: &mut Gateway, name: &str, step: &str) {
        change(
            gateway,
            name,
            "meta/identity/archive",
            &format!("{step}-archive"),
            None,
        );
        change(
            gateway,
            name,
            "meta/identity/unarchive",
            &format!("{step}-unarchive"),
            None,
        );
        gateway.turn(name, "a word after the rebuild");
    }
    observe_isolation("single-tool");
    let scratch = tempfile::tempdir().unwrap();
    let mob_config = format!(
        "{MOB_CONFIG}\n[profiles.kit]\nmodel = \"gpt-5.5\"\nexternal_addressable = true\n\
         runtime_mode = \"turn_driven\"\n\n[profiles.kit.tools]\ncomms = true\n"
    );
    let mut policy = worker_policy();
    policy["approval"]["rules"][0]["target"]["profile"]
        .as_array_mut()
        .expect("the rule's profiles")
        .push(json!("kit"));
    tools_ruled_as_the_first_rule(&mut policy);

    // The child holds no provider key: its environment is these names.
    let mut gateway = Gateway::start_keyless(scratch.path());
    #[cfg(target_os = "linux")]
    assert_eq!(
        gateway.environment_names(),
        ["HOME", "PATH", "XDG_CONFIG_HOME", "XDG_STATE_HOME"],
        "the child's environment, by name"
    );
    let init = gateway.init_mob(&scratch.path().join("state"), &mob_config, Some(policy));
    assert!(
        init["error"].is_null() && init["result"]["contract_version"].is_string(),
        "a gateway with no provider key is launched: {init:#}"
    );
    let live = |state: &str| json!({"state": state, "source": "live"});

    gateway.create(
        "create-1",
        json!([
            {"name": TARGET, "profile": "kit"},
            {"name": SIBLING, "profile": "kit"},
        ]),
    );
    gateway.turn(TARGET, "a first word");
    gateway.turn(SIBLING, "a first word");

    // Before any change: neither agent has a tool of the family. The
    // family's tools are the read's own entries.
    let before = unit(&mut gateway, TARGET);
    let family: Vec<String> = before["entries"]
        .as_array()
        .expect("the family's entries")
        .iter()
        .map(|entry| entry["name"].as_str().expect("a tool name").to_owned())
        .collect();
    assert!(
        family.iter().any(|tool| tool == ADDED) && family.len() > 1,
        "the family holds the added tool and others beside it: {family:?}"
    );
    let others_of = |offered: &[String]| -> Vec<String> {
        family
            .iter()
            .filter(|tool| tool.as_str() != ADDED && offered.contains(tool))
            .cloned()
            .collect()
    };
    let none_of_the_family = |offered: &[String]| !family.iter().any(|tool| offered.contains(tool));
    assert_eq!(before["override"], json!("inherit"), "{before:#}");
    assert_eq!(before["active"], live("off"), "{before:#}");
    assert!(before.get("tools").is_none(), "{before:#}");
    assert_eq!(
        entry(&before, ADDED),
        json!({
            "name": ADDED,
            "title": ADDED,
            "description": "Get the current date and time.",
            "profile": "off",
            "active": live("off"),
            "usable": {"state":"no"},
            "add": {"allowed": true},
            "hand_back": {"allowed": true},
        }),
        "the host may add the tool, and nothing is stored: {before:#}"
    );
    assert_eq!(
        unit(&mut gateway, SIBLING),
        before,
        "the two agents start alike"
    );
    assert!(none_of_the_family(&offered(&mut gateway, TARGET)));
    assert!(none_of_the_family(&offered(&mut gateway, SIBLING)));
    let sibling = sibling_record(&mut gateway);
    let sibling_session = gateway.status(SIBLING)["session_id"].clone();
    let state = scratch.path().join("state");
    assert_saved_choices(&mut gateway, &state, 0);

    let session = gateway.status(TARGET)["session_id"].clone();
    assert!(session.is_string());
    // The save records the one tool and leaves the idle member dormant.
    change(
        &mut gateway,
        TARGET,
        "meta/identity/update",
        "add-1",
        Some(json!({"tool_overrides": {"tools": [ADDED]}})),
    );
    assert_eq!(
        gateway.get(TARGET)["tool_overrides"],
        json!({"tools": [ADDED]}),
        "the record holds the one tool and no family"
    );
    let added = unit(&mut gateway, TARGET);
    assert_eq!(added["override"], json!("inherit"), "{added:#}");
    assert_eq!(entry(&added, ADDED)["stored"], json!("add"), "{added:#}");
    assert_eq!(
        entry(&added, ADDED)["add"],
        json!({"allowed": false}),
        "a tool the record holds is not added again: {added:#}"
    );
    for tool in family.iter().filter(|tool| tool.as_str() != ADDED) {
        assert!(
            entry(&added, tool).get("stored").is_none(),
            "{tool} is not stored: {added:#}"
        );
    }
    assert_ne!(added["active"]["source"], "live", "{added:#}");
    assert_eq!(gateway.status(TARGET)["session_id"], session);
    assert_eq!(sibling_record(&mut gateway), sibling, "after the add");
    assert_saved_choices(&mut gateway, &state, 1);

    // Normal delivery takes the choice. No archive, reload or explicit wake.
    gateway.turn(TARGET, "after add");
    assert_eq!(gateway.status(TARGET)["session_id"], session);
    let on = unit(&mut gateway, TARGET);
    assert_eq!(on["active"], live("on"), "{on:#}");
    assert_eq!(on["usable"]["state"], json!("yes"), "{on:#}");
    assert_eq!(
        mounted(&on),
        [ADDED],
        "the member has mounted the added tool alone: {on:#}"
    );
    let target_offered = offered(&mut gateway, TARGET);
    assert!(
        target_offered.iter().any(|tool| tool == ADDED),
        "the added tool reaches the target's next build: {target_offered:?}"
    );
    assert_eq!(
        others_of(&target_offered),
        Vec::<String>::new(),
        "no other tool of the family reaches it: {target_offered:?}"
    );
    // The sibling, never built since: none of the family, the same
    // session.
    assert!(none_of_the_family(&offered(&mut gateway, SIBLING)));
    assert_eq!(gateway.status(SIBLING)["session_id"], sibling_session);
    assert_eq!(
        sibling_record(&mut gateway),
        sibling,
        "after the target's rebuild"
    );

    // THE SIBLING'S NEXT BUILD: it never gets the tool.
    built_anew(&mut gateway, SIBLING, "sibling");
    let sibling_built = unit(&mut gateway, SIBLING);
    assert_eq!(sibling_built["active"], live("off"), "{sibling_built:#}");
    assert!(sibling_built.get("tools").is_none(), "{sibling_built:#}");
    assert!(
        entry(&sibling_built, ADDED).get("stored").is_none(),
        "{sibling_built:#}"
    );
    assert!(none_of_the_family(&offered(&mut gateway, SIBLING)));
    assert!(
        gateway.get(SIBLING).get("tool_overrides").is_none(),
        "the sibling's record holds no tool"
    );
    // The target keeps its tool while the sibling is built.
    assert!(
        offered(&mut gateway, TARGET)
            .iter()
            .any(|tool| tool == ADDED)
    );

    // Returning the tool leaves the session in place.
    change(
        &mut gateway,
        TARGET,
        "meta/identity/update",
        "hand-back-1",
        Some(json!({"tool_overrides": {}})),
    );
    assert!(
        gateway.get(TARGET).get("tool_overrides").is_none(),
        "the record holds no tool again"
    );
    let handed_back = unit(&mut gateway, TARGET);
    assert!(
        entry(&handed_back, ADDED).get("stored").is_none(),
        "{handed_back:#}"
    );
    assert_ne!(handed_back["active"]["source"], "live", "{handed_back:#}");
    assert_eq!(gateway.status(TARGET)["session_id"], session);
    assert_saved_choices(&mut gateway, &state, 0);

    gateway.turn(TARGET, "after hand-back");
    assert_eq!(gateway.status(TARGET)["session_id"], session);
    let back = unit(&mut gateway, TARGET);
    assert_eq!(back, before, "the target is as it was before the add");
    assert!(none_of_the_family(&offered(&mut gateway, TARGET)));
    assert!(none_of_the_family(&offered(&mut gateway, SIBLING)));
}

// ---- A scripted loopback model, for the outcome of a real tool call ----

/// The model alias the outcome row's profiles run on.
const OUTCOME_MODEL: &str = "identity-methods-outcome";
/// The tool the scripted model calls: of the built-in family, read-only,
/// and for an agent with no tasks its answer is the empty list, which
/// depends on neither the clock nor the host.
const OUTCOME_TOOL: &str = "task_list";
/// A second tool of the built-in family, which the scripted model calls
/// in a marked turn whose tag starts with [`OUTCOME_OTHER_PREFIX`]: it
/// reads the clock.
const OUTCOME_OTHER_TOOL: &str = "datetime";
/// The start of the tag of a marked turn in which the scripted model
/// calls [`OUTCOME_OTHER_TOOL`] in place of [`OUTCOME_TOOL`].
const OUTCOME_OTHER_PREFIX: &str = "other-";
/// The mark of a turn in which the scripted model makes its one call.
const OUTCOME_MARK: &str = "OUTCOME-";

/// The tool the scripted model calls in the marked turn tagged `tag`.
fn outcome_tool(tag: &str) -> &'static str {
    if tag.starts_with(OUTCOME_OTHER_PREFIX) {
        OUTCOME_OTHER_TOOL
    } else {
        OUTCOME_TOOL
    }
}

/// One request the loopback model was sent: its target, the names of
/// its headers, lower case and sorted, and its body.
#[derive(Clone)]
struct ModelRequest {
    target: String,
    header_names: Vec<String>,
    body: Value,
}

/// The header names this client is expected to send the model, sorted: a
/// header beyond them, a credential among them, fails the outcome row.
const MODEL_REQUEST_HEADERS: [&str; 4] = ["accept", "content-length", "content-type", "host"];

fn chat_text(message: &Value) -> String {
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

/// Where the newest marked turn of a request starts among its messages,
/// and that turn's tag.
fn outcome_turn(body: &Value) -> Option<(usize, String)> {
    let messages = body["messages"].as_array()?;
    let at = messages
        .iter()
        .rposition(|message| chat_text(message).contains(OUTCOME_MARK))?;
    let text = chat_text(&messages[at]);
    let tag: String = text[text.rfind(OUTCOME_MARK)? + OUTCOME_MARK.len()..]
        .chars()
        .take_while(|character| character.is_ascii_alphanumeric() || *character == '-')
        .collect();
    (!tag.is_empty()).then_some((at, tag))
}

/// The answers the tool calls of a request's newest marked turn got, as
/// the model is sent them.
fn outcome_answers(body: &Value) -> Vec<String> {
    let Some((at, _)) = outcome_turn(body) else {
        return Vec::new();
    };
    body["messages"]
        .as_array()
        .map(|messages| {
            messages[at + 1..]
                .iter()
                .filter(|message| message["role"] == "tool")
                .map(chat_text)
                .collect()
        })
        .unwrap_or_default()
}

/// The scripted model: in a marked turn it calls one tool once (the tool
/// its tag names, [`outcome_tool`]: [`OUTCOME_TOOL`] unless the tag says
/// the other one), whether or not the request offers that tool, and
/// answers in text once the call's answer came back; any other request it
/// answers in text.
async fn outcome_chat(
    axum::extract::State(requests): axum::extract::State<Arc<Mutex<Vec<ModelRequest>>>>,
    target: axum::http::Uri,
    headers: axum::http::HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let turn = outcome_turn(&body);
    let calls_now = turn.is_some() && outcome_answers(&body).is_empty();
    let tool = turn.map_or(OUTCOME_TOOL, |(_, tag)| outcome_tool(&tag));
    let step = {
        let mut requests = requests.lock().expect("the model's requests");
        let mut header_names: Vec<String> = headers
            .keys()
            .map(|name| name.as_str().to_ascii_lowercase())
            .collect();
        header_names.sort();
        header_names.dedup();
        requests.push(ModelRequest {
            target: target.to_string(),
            header_names,
            body,
        });
        requests.len()
    };
    let usage = json!({"prompt_tokens": 10, "completion_tokens": 1});
    let (delta, finish) = if calls_now {
        (
            json!({"tool_calls": [{
                "index": 0,
                "id": format!("call-outcome-{step}"),
                "type": "function",
                "function": {"name": tool, "arguments": "{}"},
            }]}),
            "tool_calls",
        )
    } else {
        (json!({"content": "answered"}), "stop")
    };
    let first = json!({"choices": [{"delta": delta}]});
    let done = json!({"choices": [{"finish_reason": finish}], "usage": usage});
    (
        [("content-type", "text/event-stream")],
        format!("data: {first}\n\ndata: {done}\n\ndata: [DONE]\n\n"),
    )
}

/// The loopback model and every request it was sent.
struct LoopbackModel {
    base_url: String,
    requests: Arc<Mutex<Vec<ModelRequest>>>,
}

/// What one scripted call came to, told apart by what the process sent
/// the model, never by inference.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallOutcome {
    /// The tool ran and answered: its answer, as the model was sent it.
    Result { offered: bool, answer: String },
    /// The tool was not available to the agent: the typed answer the model
    /// was sent in the tool's place, by its error code.
    Unavailable { offered: bool, code: String },
    /// The model was sent no request of the turn, so it issued no call.
    NoCallAttempted,
}

impl LoopbackModel {
    fn start() -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::clone(&requests);
        let (sender, address) = mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("the model's runtime");
            runtime.block_on(async move {
                let app = axum::Router::new()
                    .route("/v1/chat/completions", axum::routing::post(outcome_chat))
                    .route("/chat/completions", axum::routing::post(outcome_chat))
                    .with_state(state);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind the loopback model");
                sender
                    .send(listener.local_addr().expect("the model's address"))
                    .expect("report the model's address");
                axum::serve(listener, app)
                    .await
                    .expect("serve the loopback model");
            });
        });
        let address = address
            .recv_timeout(Duration::from_secs(30))
            .expect("the loopback model's address");
        Self {
            base_url: format!("http://{address}"),
            requests,
        }
    }

    fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().expect("the model's requests").clone()
    }

    /// The names of the tools the request that asked the turn `tag` offered
    /// its model, sorted; none when the model was sent no request of it.
    /// No row of this file reads it at present.
    #[allow(dead_code)]
    fn offered(&self, tag: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .requests()
            .iter()
            .find(|request| {
                outcome_turn(&request.body).is_some_and(|(_, found)| found == tag)
                    && outcome_answers(&request.body).is_empty()
            })
            .and_then(|asked| asked.body["tools"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        names.sort();
        names
    }

    /// What the call of the turn `tag` came to.
    fn outcome(&self, tag: &str) -> CallOutcome {
        let of_turn: Vec<ModelRequest> = self
            .requests()
            .into_iter()
            .filter(|request| outcome_turn(&request.body).is_some_and(|(_, found)| found == tag))
            .collect();
        let Some(asked) = of_turn
            .iter()
            .find(|request| outcome_answers(&request.body).is_empty())
        else {
            return CallOutcome::NoCallAttempted;
        };
        let called = outcome_tool(tag);
        let offered = asked.body["tools"].as_array().is_some_and(|tools| {
            tools
                .iter()
                .any(|tool| tool["function"]["name"] == json!(called))
        });
        let Some(answer) = of_turn
            .iter()
            .find_map(|request| outcome_answers(&request.body).into_iter().next())
        else {
            return CallOutcome::NoCallAttempted;
        };
        // A tool's error reaches the model as a typed payload that names
        // its code; anything else is the tool's own answer.
        match serde_json::from_str::<Value>(&answer)
            .ok()
            .and_then(|payload| payload["error"].as_str().map(str::to_owned))
        {
            Some(code) => CallOutcome::Unavailable { offered, code },
            None => CallOutcome::Result { offered, answer },
        }
    }
}

/// The test-only switch of the two process rows: a variable of the test
/// process (never handed to the gateway child). Set, to any value and the
/// empty one included, it makes each of them refuse to run unless its
/// network namespace has the loopback interface alone and no route; a
/// namespace whose devices cannot be read is refused too. Unset, a row
/// runs anywhere and claims no isolation: it prints what it found.
const REQUIRE_LOOPBACK_ONLY: &str = "META_IDENTITY_ROWS_REQUIRE_LOOPBACK_ONLY";

/// Print whether the network namespace of the row `row` has the loopback
/// interface alone and no route, as the row itself reads it, and refuse to
/// run when [`REQUIRE_LOOPBACK_ONLY`] is set and it has not.
fn observe_isolation(row: &str) {
    // `/proc/net` is the calling process's own network namespace; the
    // interfaces are the names before the colon, after two heading lines.
    let found = std::fs::read_to_string("/proc/net/dev")
        .ok()
        .map(|devices| {
            let mut interfaces: Vec<String> = devices
                .lines()
                .skip(2)
                .filter_map(|line| line.split(':').next())
                .map(|name| name.trim().to_owned())
                .collect();
            interfaces.sort();
            let routes = std::fs::read_to_string("/proc/net/route")
                .unwrap_or_default()
                .lines()
                .skip(1)
                .filter(|line| !line.trim().is_empty())
                .count();
            let routes_v6_off_loopback = std::fs::read_to_string("/proc/net/ipv6_route")
                .unwrap_or_default()
                .lines()
                .filter(|line| {
                    line.split_whitespace()
                        .last()
                        .is_some_and(|device| device != "lo")
                })
                .count();
            (interfaces, routes, routes_v6_off_loopback)
        });
    let loopback_only = found
        .as_ref()
        .is_some_and(|(interfaces, routes, routes_v6)| {
            *interfaces == ["lo"] && *routes == 0 && *routes_v6 == 0
        });
    let said = match (&found, loopback_only) {
        (None, _) => "not observed on this platform",
        (Some(_), true) => "yes",
        (Some(_), false) => "no",
    };
    println!("ISOLATION {row}: the loopback interface alone and no route: {said}");
    if std::env::var_os(REQUIRE_LOOPBACK_ONLY).is_some() {
        assert!(
            loopback_only,
            "{REQUIRE_LOOPBACK_ONLY} is set and this row's network namespace is not the \
             loopback interface alone with no route (start it inside one, for example \
             `bwrap --unshare-net`): found {found:?}"
        );
    }
}

/// A member calls a single tool that was added for it, and the call runs
/// the tool; its call of another tool of the same family is refused, and
/// its sibling's call of the added tool is answered as a tool the sibling
/// does not have: the real gateway process, no provider key, on the rig
/// of the row before this one (the scripted model on 127.0.0.1, the same
/// isolation preflight, the same three outcomes told apart by what the
/// process sent the model).
///
/// Target and sibling of one profile, which has no built-in tools. One
/// tool of the built-in family ([`OUTCOME_TOOL`], read-only) is added to
/// the running target's record. Its next ordinary turn uses the tool on
/// the original session. In successive marked turns,
/// the target calls the added tool, which is offered and answers
/// with its own result; the target calls another tool of the family
/// ([`OUTCOME_OTHER_TOOL`]), which is not offered, and the call is refused
/// with the typed code `access_denied` (the build holds the rest of the
/// family back from the member); the sibling calls the added tool and the
/// other one, neither offered, both answered `tool_not_found` (it has
/// none of the family). The tool is handed back and the next turn
/// again receives the missing-tool response, as before
/// the add. Beside the outcomes stands the family's read of the same
/// agent.
#[test]
fn a_member_calls_the_single_tool_added_for_it_and_no_other_of_its_family_nor_does_its_sibling() {
    const FAMILY: &str = "builtins";
    const TARGET: &str = "target";
    const SIBLING: &str = "sibling";
    // The family's unit of an agent's tools, as the family's read has it.
    fn unit(gateway: &mut Gateway, name: &str) -> Value {
        gateway.ok("meta/identity/tools", json!({"name": name}))["units"]
            .as_array()
            .expect("units")
            .iter()
            .find(|unit| unit["id"] == json!(FAMILY))
            .expect("the family's unit")
            .clone()
    }
    // One change of the target at the digest its record has.
    fn change(gateway: &mut Gateway, method: &str, request_id: &str, set: Option<Value>) {
        let mut params = json!({
            "request_id": request_id,
            "name": TARGET,
            "expected_spec_digest": gateway.digest(TARGET),
        });
        if let Some(set) = set {
            params["set"] = set;
        }
        let answer = gateway.ok(method, params);
        let outcome = answer["outcome"].clone();
        assert_eq!(outcome, json!("done"), "{method} {request_id}: {answer:#}");
    }
    // One marked turn of an agent, and what its call came to. The tag
    // says which tool the scripted model calls ([`outcome_tool`]).
    fn called(gateway: &mut Gateway, model: &LoopbackModel, name: &str, tag: &str) -> CallOutcome {
        gateway.turn(name, &format!("{OUTCOME_MARK}{tag} call the tool"));
        model.outcome(tag)
    }
    observe_isolation("single-tool-outcome");

    let scratch = tempfile::tempdir().unwrap();
    let model = LoopbackModel::start();
    let profile = |name: &str| {
        format!(
            "\n[profiles.{name}]\nmodel = \"{OUTCOME_MODEL}\"\nprovider = \"self_hosted\"\n\
             external_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
             [profiles.{name}.tools]\ncomms = true\n"
        )
    };
    let mob_id = "meta-identity-methods-single-tool-outcome";
    let mob_config = format!(
        "[mob]\nid = \"{mob_id}\"\n{}{}{}",
        profile("worker"),
        profile("reviewer"),
        profile("kit"),
    );
    // The host's configuration: the model alias is served by a self-hosted
    // server at the loopback address, bound with no credential.
    let mut host_config = format!(
        "[self_hosted]\ndefault_model = \"{OUTCOME_MODEL}\"\n\n[self_hosted.servers.loop]\n\
         base_url = \"{}\"\n\n[self_hosted.models.\"{OUTCOME_MODEL}\"]\nserver = \"loop\"\n\
         remote_model = \"{OUTCOME_MODEL}\"\ndisplay_name = \"Outcome row model\"\n\
         family = \"{OUTCOME_MODEL}\"\n",
        model.base_url
    );
    for realm in ["global".to_owned(), format!("mob.{mob_id}")] {
        host_config.push_str(&format!(
            "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
             [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
             backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
             provider = \"self_hosted\"\nauth_method = \"none\"\n\
             source = {{ kind = \"platform_default\" }}\n\n\
             [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
             auth_profile = \"loop\"\ndefault_model = \"{OUTCOME_MODEL}\"\n\
             provider_default = true\n"
        ));
    }
    let host_config_path = scratch.path().join("meerkat-config.toml");
    std::fs::write(&host_config_path, host_config).expect("the host's configuration");
    let mut policy = worker_policy();
    policy["approval"]["rules"][0]["target"]["profile"]
        .as_array_mut()
        .expect("the rule's profiles")
        .push(json!("kit"));
    tools_ruled_as_the_first_rule(&mut policy);

    let mut gateway = Gateway::start_keyless(scratch.path());
    #[cfg(target_os = "linux")]
    assert_eq!(
        gateway.environment_names(),
        ["HOME", "PATH", "XDG_CONFIG_HOME", "XDG_STATE_HOME"],
        "the child's environment, by name"
    );
    let init = gateway.init_with(
        &scratch.path().join("state"),
        &mob_config,
        json!({"meerkat_config_path": host_config_path, "identity_creation": policy}),
    );
    assert!(
        init["error"].is_null() && init["result"]["contract_version"].is_string(),
        "a gateway with no provider key is launched on the loopback model: {init:#}"
    );
    let live = |state: &str| json!({"state": state, "source": "live"});
    // The added tool's own answer: offered, and the empty list of an agent
    // that has no tasks.
    let answered = CallOutcome::Result {
        offered: true,
        answer: "[]".to_owned(),
    };
    // A tool the member does not have: not offered, and the typed answer
    // the model is sent in the tool's place.
    let not_there = CallOutcome::Unavailable {
        offered: false,
        code: "tool_not_found".to_owned(),
    };
    // A tool of the family that the record does not add, for a member
    // that has one tool of that family: not offered, and a call of it is
    // refused with the typed code of a tool the member may not call.
    let held_back = CallOutcome::Unavailable {
        offered: false,
        code: "access_denied".to_owned(),
    };

    gateway.create(
        "create-1",
        json!([
            {"name": TARGET, "profile": "kit"},
            {"name": SIBLING, "profile": "kit"},
        ]),
    );

    // BEFORE THE ADD: neither agent has the tool.
    let target_before = called(&mut gateway, &model, TARGET, "before-target");
    let sibling_before = called(&mut gateway, &model, SIBLING, "before-sibling");
    assert_eq!(target_before, not_there);
    assert_eq!(sibling_before, not_there);
    assert_eq!(unit(&mut gateway, TARGET)["active"], live("off"));

    let session = gateway.status(TARGET)["session_id"].clone();
    assert!(session.is_string());
    let sibling_session = gateway.status(SIBLING)["session_id"].clone();
    // The record holds the one tool and no family.
    change(
        &mut gateway,
        "meta/identity/update",
        "add-1",
        Some(json!({"tool_overrides": {"tools": [OUTCOME_TOOL]}})),
    );
    assert_eq!(
        gateway.get(TARGET)["tool_overrides"],
        json!({"tools": [OUTCOME_TOOL]}),
        "the record holds the one tool and no family"
    );
    assert_eq!(model.requests().len(), 4, "the save sent no work");
    // The target calls the added tool: it runs and answers.
    let target_added = called(&mut gateway, &model, TARGET, "added-target");
    // The target calls another tool of the same family: refused.
    let target_other = called(&mut gateway, &model, TARGET, "other-target");
    // The sibling calls the added tool, and the other one: not there.
    let sibling_added = called(&mut gateway, &model, SIBLING, "added-sibling");
    let sibling_other = called(&mut gateway, &model, SIBLING, "other-sibling");
    assert_eq!(target_added, answered, "the added tool runs for the target");
    assert_eq!(
        target_other, held_back,
        "another tool of the family is not offered to the target, and its call is refused"
    );
    assert_eq!(
        sibling_added, not_there,
        "the added tool is no tool of the sibling's"
    );
    assert_eq!(sibling_other, not_there);
    let on = unit(&mut gateway, TARGET);
    assert_eq!(on["active"], live("on"), "{on:#}");
    assert_eq!(
        on["tools"],
        json!([OUTCOME_TOOL]),
        "the member has mounted the added tool alone: {on:#}"
    );
    assert_eq!(unit(&mut gateway, SIBLING)["active"], live("off"));
    assert!(
        gateway.get(SIBLING).get("tool_overrides").is_none(),
        "the sibling's record holds no tool"
    );

    assert_eq!(gateway.status(TARGET)["session_id"], session);
    assert_eq!(gateway.status(SIBLING)["session_id"], sibling_session);
    // The hand-back also takes effect on a normal delivery.
    change(
        &mut gateway,
        "meta/identity/update",
        "hand-back-1",
        Some(json!({"tool_overrides": {}})),
    );
    assert_eq!(model.requests().len(), 12, "the hand-back sent no work");
    let target_back = called(&mut gateway, &model, TARGET, "back-target");
    assert_eq!(target_back, not_there);
    assert_eq!(gateway.status(TARGET)["session_id"], session);
    assert_eq!(gateway.status(SIBLING)["session_id"], sibling_session);
    assert_eq!(unit(&mut gateway, TARGET)["active"], live("off"));

    // Two requests a call, seven calls. Each carries exactly the headers
    // this client is expected to send, so none is a credential, and its
    // target is the one path with no query.
    let requests = model.requests();
    assert_eq!(requests.len(), 14);
    // The same transcript crosses both release boundaries. The sibling's
    // marked prompts never enter this member's context.
    let contains = |index: usize, tag: &str| {
        requests[index].body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .any(|message| chat_text(message).contains(&format!("{OUTCOME_MARK}{tag}")))
    };
    assert!(contains(4, "before-target"));
    assert!(contains(12, "before-target") && contains(12, "added-target"));
    assert!(!contains(12, "before-sibling") && !contains(12, "added-sibling"));
    for request in &requests {
        assert_eq!(
            request.header_names, MODEL_REQUEST_HEADERS,
            "the header names of a request to the model"
        );
        assert_eq!(request.target, "/v1/chat/completions");
    }
    // The table of the seven calls, for the record of a run.
    println!(
        "OUTCOMES\n before the add: target {target_before:?}, sibling {sibling_before:?}\n \
         after the add and the target's build: target calls the added tool {target_added:?}\n \
         target calls another tool of the family {target_other:?}\n sibling calls the added \
         tool {sibling_added:?}, the other {sibling_other:?}\n after the hand-back and the \
         target's build: {target_back:?}\n model requests: {}",
        requests.len()
    );
}

/// The tool family the added tool belongs to.
const MEMBER_CALL_FAMILY: &str = "builtins";

/// The added tool's own answer: offered, and the empty list of an agent
/// that has no tasks.
fn outcome_answered() -> CallOutcome {
    CallOutcome::Result {
        offered: true,
        answer: "[]".to_owned(),
    }
}

/// A tool the member does not have: not offered, and the typed answer the
/// model is sent in the tool's place.
fn outcome_not_there() -> CallOutcome {
    CallOutcome::Unavailable {
        offered: false,
        code: "tool_not_found".to_owned(),
    }
}

/// A tool of the family that the record does not add, for a member that
/// has one tool of that family: not offered, and a call of it is refused
/// with the typed code of a tool the member may not call.
fn outcome_held_back() -> CallOutcome {
    CallOutcome::Unavailable {
        offered: false,
        code: "access_denied".to_owned(),
    }
}

/// What the family's read answers of a unit a built member has in the
/// state `state`.
fn live_state(state: &str) -> Value {
    json!({"state": state, "source": "live"})
}

/// The scene of the single tool's rows: a gateway process with no provider
/// key on a persistent state directory, the scripted model on 127.0.0.1, a
/// mob whose profile `kit` has no built-in tools, and a policy that lets
/// the stdio host create and adopt an agent of that profile and change its
/// tools. The scene keeps what its launch was given, so a row can end the
/// process and start another on the same state.
struct MemberCallScene {
    scratch: tempfile::TempDir,
    model: LoopbackModel,
    mob_config: String,
    runtime_options: Value,
    gateway: Gateway,
    /// The address of the gateway's own HTTP listener, as its launch
    /// answered it.
    http_base_url: String,
}

impl MemberCallScene {
    /// The scene of the row `row`, launched. `more_options` are runtime
    /// options beside the scene's own; `more_roster` are roster entries the
    /// row answers beside the three every row has.
    fn launch(row: &str, more_options: &Value, more_roster: Vec<Value>) -> Self {
        observe_isolation(row);
        let scratch = tempfile::tempdir().unwrap();
        let model = LoopbackModel::start();
        let profile = |name: &str| {
            format!(
                "\n[profiles.{name}]\nmodel = \"{OUTCOME_MODEL}\"\nprovider = \"self_hosted\"\n\
                 external_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
                 [profiles.{name}.tools]\ncomms = true\n"
            )
        };
        let mob_id = format!("meta-identity-methods-{row}");
        let mob_config = format!(
            "[mob]\nid = \"{mob_id}\"\n{}{}{}",
            profile("worker"),
            profile("reviewer"),
            profile("kit"),
        );
        // The host's configuration: the model alias is served by a
        // self-hosted server at the loopback address, bound with no
        // credential.
        let mut host_config = format!(
            "[self_hosted]\ndefault_model = \"{OUTCOME_MODEL}\"\n\n[self_hosted.servers.loop]\n\
             base_url = \"{}\"\n\n[self_hosted.models.\"{OUTCOME_MODEL}\"]\nserver = \"loop\"\n\
             remote_model = \"{OUTCOME_MODEL}\"\ndisplay_name = \"Outcome row model\"\n\
             family = \"{OUTCOME_MODEL}\"\n",
            model.base_url
        );
        for realm in ["global".to_owned(), format!("mob.{mob_id}")] {
            host_config.push_str(&format!(
                "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
                 [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
                 backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
                 provider = \"self_hosted\"\nauth_method = \"none\"\n\
                 source = {{ kind = \"platform_default\" }}\n\n\
                 [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
                 auth_profile = \"loop\"\ndefault_model = \"{OUTCOME_MODEL}\"\n\
                 provider_default = true\n"
            ));
        }
        let host_config_path = scratch.path().join("meerkat-config.toml");
        std::fs::write(&host_config_path, host_config).expect("the host's configuration");
        let mut policy = worker_policy();
        policy["approval"]["rules"][0]["target"]["profile"]
            .as_array_mut()
            .expect("the rule's profiles")
            .push(json!("kit"));
        tools_ruled_as_the_first_rule(&mut policy);
        let mut runtime_options =
            json!({"meerkat_config_path": host_config_path, "identity_creation": policy});
        if let (Some(options), Some(more)) =
            (runtime_options.as_object_mut(), more_options.as_object())
        {
            options.extend(more.clone());
        }
        let (gateway, http_base_url) =
            Self::started(scratch.path(), &mob_config, &runtime_options, more_roster);
        Self {
            scratch,
            model,
            mob_config,
            runtime_options,
            gateway,
            http_base_url,
        }
    }

    /// A gateway process with no provider key, launched on the state under
    /// `scratch`, and the address of its HTTP listener.
    fn started(
        scratch: &Path,
        mob_config: &str,
        runtime_options: &Value,
        more_roster: Vec<Value>,
    ) -> (Gateway, String) {
        let mut gateway = Gateway::start_keyless(scratch);
        gateway.more_roster = more_roster;
        #[cfg(target_os = "linux")]
        assert_eq!(
            gateway.environment_names(),
            ["HOME", "PATH", "XDG_CONFIG_HOME", "XDG_STATE_HOME"],
            "the child's environment, by name"
        );
        let init = gateway.init_with(&scratch.join("state"), mob_config, runtime_options.clone());
        assert!(
            init["error"].is_null() && init["result"]["contract_version"].is_string(),
            "a gateway with no provider key is launched on the loopback model: {init:#}"
        );
        let http_base_url = init["result"]["http_base_url"]
            .as_str()
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_owned();
        (gateway, http_base_url)
    }

    /// A restart of the gateway: its process is ended, and another is
    /// launched on the same state with what the first launch was given.
    /// Nothing of the first process is left but what it stored.
    fn restart(&mut self) {
        // The first process is gone before another opens its state.
        let _ = self.gateway.child.kill();
        let _ = self.gateway.child.wait();
        let more_roster = std::mem::take(&mut self.gateway.more_roster);
        let (gateway, http_base_url) = Self::started(
            self.scratch.path(),
            &self.mob_config,
            &self.runtime_options,
            more_roster,
        );
        self.gateway = gateway;
        self.http_base_url = http_base_url;
    }

    /// The built-in family's unit of an agent's tools, as the family's read
    /// has it.
    fn unit(&mut self, name: &str) -> Value {
        self.gateway
            .ok("meta/identity/tools", json!({"name": name}))["units"]
            .as_array()
            .expect("units")
            .iter()
            .find(|unit| unit["id"] == json!(MEMBER_CALL_FAMILY))
            .expect("the family's unit")
            .clone()
    }

    /// One change of the agent `name` at the digest its record has.
    fn change(&mut self, name: &str, method: &str, request_id: &str, set: Option<Value>) {
        let mut params = json!({
            "request_id": request_id,
            "name": name,
            "expected_spec_digest": self.gateway.digest(name),
        });
        if let Some(set) = set {
            params["set"] = set;
        }
        let answer = self.gateway.ok(method, params);
        let outcome = answer["outcome"].clone();
        assert_eq!(outcome, json!("done"), "{method} {request_id}: {answer:#}");
    }

    /// The one tool ([`OUTCOME_TOOL`]) is added to the record of `name`,
    /// which then holds that tool and no family.
    fn add(&mut self, name: &str, request_id: &str) {
        self.change(
            name,
            "meta/identity/update",
            request_id,
            Some(json!({"tool_overrides": {"tools": [OUTCOME_TOOL]}})),
        );
        assert_eq!(
            self.gateway.get(name)["tool_overrides"],
            json!({"tools": [OUTCOME_TOOL]}),
            "the record of {name} holds the one tool and no family"
        );
    }

    /// The next build of `name`: archived and unarchived; its next turn
    /// builds its member.
    fn rebuilt(&mut self, name: &str, step: &str) {
        self.change(
            name,
            "meta/identity/archive",
            &format!("{step}-archive"),
            None,
        );
        self.change(
            name,
            "meta/identity/unarchive",
            &format!("{step}-unarchive"),
            None,
        );
    }

    /// One marked turn of the agent `name`, and what its call came to. The
    /// tag says which tool the scripted model calls ([`outcome_tool`]).
    fn called(&mut self, name: &str, tag: &str) -> CallOutcome {
        self.gateway
            .turn(name, &format!("{OUTCOME_MARK}{tag} call the tool"));
        self.model.outcome(tag)
    }

    /// One marked turn of the member `member`, which is no agent of the
    /// family (a side chat), and what its call came to. The message is sent
    /// to the member as the host sends one to a member by its id; the row
    /// then waits, within a bound, until the model was sent the call's
    /// answer. No row of this file makes such a turn at present.
    #[allow(dead_code)]
    fn called_by_message(&mut self, member: &str, tag: &str) -> CallOutcome {
        self.gateway.ok(
            "meta/send_message",
            json!({"member_id": member,
                   "message": format!("{OUTCOME_MARK}{tag} call the tool")}),
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            let outcome = self.model.outcome(tag);
            if outcome != CallOutcome::NoCallAttempted || std::time::Instant::now() >= deadline {
                return outcome;
            }
            // A request of the row's own keeps it reading the gateway's
            // lines, so a callback the gateway makes meanwhile is answered.
            self.gateway.ok("meta/capabilities", json!({}));
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// One marked turn of a fork of `source`, and what its call came to:
    /// the host forks `source` into the helper `fork`, built on the profile
    /// `profile` its call names, with the marked turn as its task, and the
    /// answer comes when the fork's run ended. No row of this file makes
    /// such a turn at present.
    #[allow(dead_code)]
    fn called_by_a_fork(
        &mut self,
        source: &str,
        profile: &str,
        fork: &str,
        tag: &str,
    ) -> CallOutcome {
        self.gateway.ok(
            "meta/fork_helper",
            json!({
                "source_member_id": source,
                "agent_identity": fork,
                "task": format!("{OUTCOME_MARK}{tag} call the tool"),
                "result_label": "answer",
                "max_text_bytes": 4096,
                "options": {"role": profile},
            }),
        );
        self.model.outcome(tag)
    }

    /// One request of the Console's own door on the gateway's HTTP
    /// listener, which is on the loopback address: the whole answer.
    fn console(&self, method: &str, params: &Value) -> Value {
        assert!(
            self.http_base_url.starts_with("http://127.0.0.1:"),
            "the gateway's HTTP listener is on the loopback address: {:?}",
            self.http_base_url
        );
        // No proxy: the request goes to the address it names and nowhere
        // else.
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("an HTTP client");
        let response = client
            .post(format!("{}/console/rpc", self.http_base_url))
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .expect("the Console answers the request");
        response.json().expect("the Console answers in JSON")
    }

    /// A side chat `side` of `source`, forked on the Console as a person
    /// forks one. A fork that is answered while the source's last run is
    /// still ending is asked again, within a bound. No row of this file
    /// forks one at present; this is the only caller of the Console request
    /// above.
    #[allow(dead_code)]
    fn side_chat_of(&mut self, source: &str, side: &str) {
        let params = json!({"source_member_id": source, "agent_identity": side});
        let mut forked = Value::Null;
        for _ in 0..100 {
            forked = self.console("meta/fork_member", &params);
            let data = &forked["error"]["data"];
            let not_yet = data["cause"] == json!("running")
                || data["kind"] == json!("fork_source_unavailable");
            if !not_yet {
                break;
            }
            self.gateway.ok("meta/capabilities", json!({}));
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            forked["error"].is_null() && forked["result"].is_object(),
            "the side chat {side} of {source} is forked on the Console: {forked:#}"
        );
    }

    /// Every request the model was sent is one of the two of a call the
    /// row made, and each call made its two: `tags` are the row's calls.
    /// Each request carries exactly the headers this client is expected to
    /// send, so none is a credential, and its target is the one path with
    /// no query.
    fn every_request_is_of_a_call(&self, tags: &[&str]) {
        let requests = self.model.requests();
        let mut by_call: BTreeMap<String, usize> = BTreeMap::new();
        for request in &requests {
            assert_eq!(
                request.header_names, MODEL_REQUEST_HEADERS,
                "the header names of a request to the model"
            );
            assert_eq!(request.target, "/v1/chat/completions");
            let tag = outcome_turn(&request.body).map_or_else(String::new, |(_, tag)| tag);
            *by_call.entry(tag).or_default() += 1;
        }
        let expected: BTreeMap<String, usize> =
            tags.iter().map(|tag| ((*tag).to_owned(), 2)).collect();
        assert_eq!(
            by_call, expected,
            "two requests a call, and no request beside the row's calls"
        );
    }
}

/// The single tool added for one agent is still that agent's after a
/// restart of the gateway: the real gateway process, no provider key, on
/// the scene of the single tool's call row, ended and launched again on the
/// same state.
///
/// Three agents of one profile, which has no built-in tools. The tool
/// ([`OUTCOME_TOOL`]) is added to the record of two of them. `target` is
/// built anew before the restart and calls the tool once, so the process
/// that ends had mounted it. `late` ran once before its add and is not
/// built anew: the restart is its next build. `sibling` is given nothing.
/// After the restart, a marked turn each: `target` and `late` call the
/// added tool, which is offered and answers with its own result; each calls
/// another tool of the family ([`OUTCOME_OTHER_TOOL`]), which is not
/// offered and is refused `access_denied`; `sibling` calls both, neither
/// offered, both answered `tool_not_found`. The records read as before the
/// restart. Then the tool is handed back by `target` and the gateway is
/// restarted again, with no build between: its call is answered as not
/// there.
#[test]
fn a_restart_of_the_gateway_keeps_the_single_added_tool_with_the_agents_it_was_added_for() {
    const TARGET: &str = "target";
    const LATE: &str = "late";
    const SIBLING: &str = "sibling";
    let mut scene = MemberCallScene::launch("single-tool-restart", &json!({}), Vec::new());
    scene.gateway.create(
        "create-1",
        json!([
            {"name": TARGET, "profile": "kit"},
            {"name": LATE, "profile": "kit"},
            {"name": SIBLING, "profile": "kit"},
        ]),
    );

    // BEFORE THE ADD: `late` runs once, so its member is built without the
    // tool.
    let late_before = scene.called(LATE, "before-late");
    assert_eq!(late_before, outcome_not_there());

    // THE ADD, for two agents. The target is built anew and calls the
    // tool; `late` is not built anew.
    scene.add(TARGET, "add-target");
    scene.rebuilt(TARGET, "add-target");
    scene.add(LATE, "add-late");
    let target_built = scene.called(TARGET, "built-target");
    assert_eq!(
        target_built,
        outcome_answered(),
        "the added tool runs for the target before the restart"
    );

    // THE RESTART: another process, on what the first one stored.
    scene.restart();
    for name in [TARGET, LATE] {
        assert_eq!(
            scene.gateway.get(name)["tool_overrides"],
            json!({"tools": [OUTCOME_TOOL]}),
            "the record of {name} holds the one tool after the restart"
        );
    }
    assert!(
        scene.gateway.get(SIBLING).get("tool_overrides").is_none(),
        "the sibling's record holds no tool after the restart"
    );
    let target_added = scene.called(TARGET, "added-target");
    let target_other = scene.called(TARGET, "other-target");
    let late_added = scene.called(LATE, "added-late");
    let late_other = scene.called(LATE, "other-late");
    let sibling_added = scene.called(SIBLING, "added-sibling");
    let sibling_other = scene.called(SIBLING, "other-sibling");
    assert_eq!(
        target_added,
        outcome_answered(),
        "the added tool runs for the target after the restart"
    );
    assert_eq!(
        target_other,
        outcome_held_back(),
        "another tool of the family is still not offered to the target, and its call is refused"
    );
    assert_eq!(
        late_added,
        outcome_answered(),
        "the restart is the next build of an agent whose add was not built before it"
    );
    assert_eq!(late_other, outcome_held_back());
    assert_eq!(
        sibling_added,
        outcome_not_there(),
        "the added tool is no tool of the sibling's after the restart"
    );
    assert_eq!(sibling_other, outcome_not_there());
    for name in [TARGET, LATE] {
        let on = scene.unit(name);
        assert_eq!(on["active"], live_state("on"), "{name}: {on:#}");
        assert_eq!(
            on["tools"],
            json!([OUTCOME_TOOL]),
            "the member of {name} has mounted the added tool alone: {on:#}"
        );
    }
    assert_eq!(scene.unit(SIBLING)["active"], live_state("off"));

    // THE HAND-BACK AND A SECOND RESTART, with no build between: the
    // restart is the target's next build, and the tool is not there.
    scene.change(
        TARGET,
        "meta/identity/update",
        "hand-back-1",
        Some(json!({"tool_overrides": {}})),
    );
    scene.restart();
    let target_back = scene.called(TARGET, "back-target");
    let late_kept = scene.called(LATE, "kept-late");
    assert_eq!(target_back, outcome_not_there());
    assert_eq!(
        late_kept,
        outcome_answered(),
        "the hand-back of one agent takes nothing from the other"
    );
    assert_eq!(scene.unit(TARGET)["active"], live_state("off"));

    scene.every_request_is_of_a_call(&[
        "before-late",
        "built-target",
        "added-target",
        "other-target",
        "added-late",
        "other-late",
        "added-sibling",
        "other-sibling",
        "back-target",
        "kept-late",
    ]);
    // The table of the calls, for the record of a run.
    println!(
        "OUTCOMES\n before the restart: late before its add {late_before:?}, target built with \
         the add {target_built:?}\n after the restart: target calls the added tool \
         {target_added:?}, another of the family {target_other:?}\n late calls the added tool \
         {late_added:?}, another of the family {late_other:?}\n sibling calls the added tool \
         {sibling_added:?}, the other {sibling_other:?}\n after the hand-back and a second \
         restart: target {target_back:?}, late {late_kept:?}"
    );
}
