//! A candidate launch runs no WorkGraph start step.
//!
//! A candidate launch boots on the state directory production is then
//! promoted onto, so whatever it writes there, production reads at its next
//! start. The WorkGraph start steps write: the realm migration re-creates
//! goals, and an opted-in host's attention ledger step creates the ledger
//! and records the bindings that have no record. A ledger stays once it is
//! there: every later host of the store, opted in or not, then writes a
//! ledger row with each binding it creates. So a candidate whose
//! configuration opts in must leave the WorkGraph store's file exactly as it
//! was, and the production launch after it must find a store without a
//! ledger.
//!
//! Each launch here is a real process: the shipped `rpc_gateway --persistent`
//! binary over one state directory, driven over stdin JSONL, with
//! `runtime_options.demo_llm` as the model. The store is read between
//! launches, when no process holds it.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use meerkat_meta::storage_layout::MetaStorageLayout;
use serde_json::{Value, json};

#[path = "support/gateway_bin.rs"]
mod gateway_bin;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const MOB_CONFIG: &str = r#"
[mob]
id = "attention-ledger-candidate-process"

[profiles.default]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.default.tools]
comms = true
"#;

/// The roster's two identities: a target takes one active goal, and the row
/// creates two.
const FIRST_IDENTITY: &str = "agent:alice";
const SECOND_IDENTITY: &str = "agent:bob";

/// The host configuration of a host that opted in to the attention ledger.
/// It also names the directory the host keeps the ledger's continuity
/// witness in (`[tools] workgraph_attention_continuity_witness_dir`): one
/// directory outside the state directory, the same for every launch of the
/// row. The path is written as a TOML literal string.
fn opted_in_host_config_text(witness_dir: &Path) -> String {
    let witness_dir = witness_dir.to_str().expect("a UTF-8 witness directory");
    assert!(
        !witness_dir.contains('\''),
        "the witness directory fits a TOML literal string: {witness_dir}"
    );
    format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = '{witness_dir}'\n"
    )
}

/// The names of the entries of `dir`, sorted.
fn entries_of(dir: &Path) -> Vec<String> {
    let mut names = std::fs::read_dir(dir)
        .expect("read the directory")
        .map(|entry| {
            entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    names.sort();
    names
}

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn roster() -> Value {
    json!([FIRST_IDENTITY, SECOND_IDENTITY].map(|identity| json!({
        "identity": identity,
        "profile": "default",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })))
}

/// One `rpc_gateway --persistent` child process, with the reader threads
/// that pump its stdout (the JSONL protocol) and its stderr.
struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
}

impl Gateway {
    fn start(label: &str) -> Self {
        let mut command = gateway_bin::command("rpc_gateway", env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            // The census line of a candidate launch is a WARN; an ambient
            // RUST_LOG must not hide it.
            .env_remove("RUST_LOG")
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
                if sink.len() < 2000 {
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

    /// Whether the child wrote a stderr line holding every one of `needles`,
    /// waiting a moment for the reader thread to catch up with the child.
    fn stderr_has(&self, needles: &[&str]) -> bool {
        let start = Instant::now();
        loop {
            let found = self.stderr.lock().is_ok_and(|lines| {
                lines
                    .iter()
                    .any(|line| needles.iter().all(|needle| line.contains(needle)))
            });
            if found || start.elapsed() >= Duration::from_secs(10) {
                return found;
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Send one request and return its response, answering the roster
    /// callback while waiting.
    fn call(&mut self, id: &str, method: &str, params: Value, deadline: Duration) -> Value {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        let start = Instant::now();
        loop {
            let remaining = deadline.checked_sub(start.elapsed()).unwrap_or_default();
            let Ok(line) = self.lines.recv_timeout(remaining) else {
                panic!(
                    "[{}] no response to {method} within {:?}\n{}",
                    self.label,
                    deadline,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id)
            {
                assert!(
                    message.get("error").is_none(),
                    "[{}] {method} failed: {message}\n{}",
                    self.label,
                    self.stderr_tail()
                );
                return message;
            }
            self.answer_host_callback(&message);
        }
    }

    /// This harness declares one provider, the roster; any other callback
    /// means the init parameters installed a bridge it does not implement.
    fn answer_host_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                self.send(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": roster(),
                }));
            }
            other if other.starts_with("callback/") => {
                panic!("[{}] unexpected host callback {other}", self.label);
            }
            _ => {}
        }
    }

    /// The shutdown handshake, then EOF, then reaping: the process is gone
    /// and holds nothing of the state directory when this returns.
    fn shutdown_and_reap(mut self) {
        let response = self.call("shutdown", "meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let status = self.wait_for_exit(EXIT_TIMEOUT);
        assert!(
            status.success(),
            "[{}] rpc_gateway exited with {status}\n{}",
            self.label,
            self.stderr_tail()
        );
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
                    "[{}] rpc_gateway did not exit within {:?}\n{}",
                    self.label, deadline, tail
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What one launch is: whether it speaks for the composition, and whether
/// its host configuration opts in to the attention ledger.
#[derive(Clone, Copy)]
struct Launch {
    candidate: bool,
    opted_in: bool,
}

const PRODUCTION_OPTED_OUT: Launch = Launch {
    candidate: false,
    opted_in: false,
};
const CANDIDATE_OPTED_IN: Launch = Launch {
    candidate: true,
    opted_in: true,
};
const PRODUCTION_OPTED_IN: Launch = Launch {
    candidate: false,
    opted_in: true,
};

/// Boot a gateway over `state` and complete the init handshake.
fn boot(label: &str, state: &Path, opted_in_host_config: &Path, launch: Launch) -> Gateway {
    let mut gateway = Gateway::start(label);
    let mut runtime_options = json!({
        "demo_llm": true,
        "identity_bootstrap_mode": { "mode": "eager_materialize" }
    });
    if launch.opted_in {
        runtime_options["meerkat_config_path"] = json!(opted_in_host_config);
    }
    if launch.candidate {
        runtime_options["mob_composition"] = json!({ "authority": "candidate" });
    }
    let response = gateway.call(
        "init",
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": MOB_CONFIG,
            "has_roster_provider": true,
            "runtime_options": runtime_options
        }),
        INIT_TIMEOUT,
    );
    assert!(
        response["result"]["contract_version"].is_string(),
        "[{label}] init returned no contract version: {response}"
    );
    gateway
}

/// Create a goal bound to `identity`, and return its binding's id.
fn create_goal(gateway: &mut Gateway, title: &str, identity: &str) -> String {
    let response = gateway.call(
        title,
        "meta/workgraph/goal/create",
        json!({
            "title": title,
            "target": { "kind": "identity", "identity": identity },
        }),
        RPC_TIMEOUT,
    );
    response["result"]["attention"]["binding_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the goal's binding: {response}"))
        .to_string()
}

fn workgraph_db(state: &Path) -> PathBuf {
    MetaStorageLayout::with_injected_roots(state.to_path_buf(), None).workgraph_db()
}

/// The WorkGraph store between two launches, when no process holds it: the
/// database file's bytes once its write-ahead log is folded into it, and
/// every catalog object and row it holds.
///
/// A launch can leave committed pages in the write-ahead log (the last
/// connection to close may be a reader, which folds nothing), so the raw
/// file is not comparable across launches. Folding the log moves pages and
/// changes none: a launch that committed no write leaves the folded file
/// byte for byte.
#[derive(Debug, PartialEq, Eq)]
struct SettledStore {
    database: Vec<u8>,
    content: Vec<String>,
}

fn settled_store(state: &Path) -> SettledStore {
    let path = workgraph_db(state);
    {
        let conn = rusqlite::Connection::open(&path).expect("open the WorkGraph store");
        let (busy, _log, _folded): (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .expect("fold the write-ahead log");
        assert_eq!(busy, 0, "no process holds the store between launches");
    }
    let conn =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the WorkGraph store read-only");
    let mut content = Vec::new();
    let mut tables = Vec::new();
    {
        let mut statement = conn
            .prepare("SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master")
            .expect("prepare");
        let mut rows = statement.query([]).expect("catalog");
        while let Some(row) = rows.next().expect("object") {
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
        let mut statement = conn
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .expect("prepare");
        let columns = statement.column_count();
        let mut rows = statement.query([]).expect("rows");
        while let Some(row) = rows.next().expect("row") {
            let values = (0..columns)
                .map(|column| row.get::<_, rusqlite::types::Value>(column).expect("value"))
                .collect::<Vec<_>>();
            content.push(format!("row|{table}|{values:?}"));
        }
    }
    content.sort();
    drop(conn);
    SettledStore {
        database: std::fs::read(&path).expect("the store's bytes"),
        content,
    }
}

/// The names of the attention ledger's objects in the store's file.
fn ledger_objects(state: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open_with_flags(
        workgraph_db(state),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the WorkGraph store read-only");
    let mut statement = conn
        .prepare(
            "SELECT name FROM sqlite_master
              WHERE name LIKE '%workgraph_attention_weighing%' ORDER BY name",
        )
        .expect("prepare");
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("the file's objects")
        .collect::<Result<Vec<_>, _>>()
        .expect("names")
}

/// The ledger's records by binding id: (binding id, the record's value).
fn ledger_records(state: &Path) -> Vec<(String, String)> {
    let conn = rusqlite::Connection::open_with_flags(
        workgraph_db(state),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the WorkGraph store read-only");
    let mut statement = conn
        .prepare(
            "SELECT binding_id, weighing_json FROM workgraph_attention_weighing
              ORDER BY binding_id",
        )
        .expect("prepare");
    statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .expect("the ledger's rows")
        .map(|row| {
            let (binding_id, weighing_json) = row.expect("a ledger row");
            let weighing: Value = serde_json::from_str(&weighing_json).expect("a record");
            (
                binding_id,
                weighing["record"]
                    .as_str()
                    .unwrap_or_else(|| panic!("the record's value: {weighing}"))
                    .to_string(),
            )
        })
        .collect()
}

/// A CANDIDATE LAUNCH THAT OPTS IN LEAVES THE WORKGRAPH STORE AS IT WAS.
///
/// - Launch A, production, opted out: creates a goal, so the store holds a
///   binding and no ledger.
/// - Launch B, a candidate whose host configuration opts in: it runs no
///   WorkGraph start step and says so in its census. The store holds every
///   object and row it held, and its database file the bytes it held. The
///   directory its configuration names for the continuity witness is still
///   empty.
/// - Launch C, production again, opted out: it creates a second goal, and
///   the creating act writes no ledger row, because there is still no
///   ledger.
/// - Launch D, production with the same opted-in configuration: now the
///   ledger is there and both bindings are recorded unresolved. So the
///   configuration launch B carried does opt a host in, and B's silence is
///   the gate's.
#[test]
fn a_candidate_launch_that_opts_in_leaves_the_workgraph_store_as_it_was() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let witness_dir = tempfile::tempdir().expect("witness dir");
    assert!(
        !witness_dir.path().starts_with(state.path()),
        "the witness directory is outside the state directory"
    );
    let opted_in_host_config = config_dir.path().join("config.toml");
    std::fs::write(
        &opted_in_host_config,
        opted_in_host_config_text(witness_dir.path()),
    )
    .expect("write host config");

    let mut production = boot(
        "a-production",
        state.path(),
        &opted_in_host_config,
        PRODUCTION_OPTED_OUT,
    );
    let first = create_goal(&mut production, "bound before any ledger", FIRST_IDENTITY);
    production.shutdown_and_reap();
    assert_eq!(ledger_objects(state.path()), Vec::<String>::new());
    let before = settled_store(state.path());
    assert!(
        before
            .content
            .iter()
            .any(|line| line.starts_with("row|workgraph_attention|")),
        "the store holds the goal's binding"
    );

    let candidate = boot(
        "b-candidate",
        state.path(),
        &opted_in_host_config,
        CANDIDATE_OPTED_IN,
    );
    assert!(
        candidate.stderr_has(&[
            "candidate launch census",
            "the WorkGraph start steps do not run",
            "OptedIn",
        ]),
        "the candidate's census names the start steps it did not run\n{}",
        candidate.stderr_tail()
    );
    candidate.shutdown_and_reap();
    let after = settled_store(state.path());
    assert_eq!(
        after.content, before.content,
        "the candidate launch changed no object and no row of the WorkGraph store"
    );
    assert!(
        after.database == before.database,
        "the candidate launch left the WorkGraph store's database byte for byte"
    );
    assert_eq!(ledger_objects(state.path()), Vec::<String>::new());
    assert_eq!(
        entries_of(witness_dir.path()),
        Vec::<String>::new(),
        "the candidate launch left the continuity witness directory its configuration names empty"
    );

    let mut production = boot(
        "c-production",
        state.path(),
        &opted_in_host_config,
        PRODUCTION_OPTED_OUT,
    );
    let second = create_goal(
        &mut production,
        "bound after the candidate",
        SECOND_IDENTITY,
    );
    production.shutdown_and_reap();
    assert_eq!(
        ledger_objects(state.path()),
        Vec::<String>::new(),
        "the production launch after the candidate created no ledger and no ledger row"
    );

    let production = boot(
        "d-production-opted-in",
        state.path(),
        &opted_in_host_config,
        PRODUCTION_OPTED_IN,
    );
    production.shutdown_and_reap();
    let mut expected = vec![
        (first, "unresolved".to_string()),
        (second, "unresolved".to_string()),
    ];
    expected.sort();
    assert_eq!(
        ledger_records(state.path()),
        expected,
        "the same configuration, on a launch that speaks for the composition, opts in"
    );
}
