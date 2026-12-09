//! `meta/identity/launch_preview` through real gateway processes: what the
//! next start of a mob would do with each agent of the launch's roster, read
//! without starting anything.
//!
//! Each launch here is a real process: the shipped `rpc_gateway --persistent`
//! binary over one state directory, driven over stdin JSONL as the stdio
//! host, with `runtime_options.demo_llm` as the model and no provider key.
//! Everything a launch can write lies below the row's own scratch directory
//! (its state directory, its XDG directories and its working directory), and
//! the rows read every store file there while the launch runs, before and
//! after the preview.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "support/gateway_bin.rs"]
mod gateway_bin;
#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const MOB_CONFIG: &str = r#"
[mob]
id = "launch-preview-process"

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

const METHOD: &str = "meta/identity/launch_preview";

/// An agent the next roster lists as the stored one does.
const KEPT: &str = "kept";
/// An agent the next roster moves to another role without a declared
/// migration.
const MOVED: &str = "moved";
/// An agent the next roster moves to another role, with the migration
/// declared.
const MIGRATED: &str = "migrated";
/// An agent the next roster no longer lists.
const DROPPED: &str = "dropped";
/// An agent only the next roster lists.
const NEW: &str = "new";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn roster_entry(identity: &str, profile: &str) -> Value {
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

/// The roster the first, authoritative launch seats.
fn stored_roster() -> Vec<Value> {
    [KEPT, MOVED, MIGRATED, DROPPED]
        .map(|identity| roster_entry(identity, "worker"))
        .to_vec()
}

/// The roster the next launch is given: one agent as stored, two moved to
/// another role, one new, and one of the stored ones left out.
fn next_roster() -> Vec<Value> {
    vec![
        roster_entry(KEPT, "worker"),
        roster_entry(MOVED, "reviewer"),
        roster_entry(MIGRATED, "reviewer"),
        roster_entry(NEW, "worker"),
    ]
}

/// The role migrations the next launch declares: one of the two moves.
fn next_migrations() -> Value {
    json!([{"identity": MIGRATED, "from_role": "worker"}])
}

/// One `rpc_gateway --persistent` child process, with the reader threads
/// that pump its stdout (the JSONL protocol) and its stderr. The row answers
/// the gateway's roster callback with the launch's roster.
struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    roster: Vec<Value>,
    next_id: u64,
}

impl Gateway {
    /// One gateway process whose home, XDG directories and working directory
    /// are below `scratch`, with no provider key in its environment.
    fn start(label: &str, scratch: &Path, roster: Vec<Value>) -> Self {
        let home = scratch.join("home");
        std::fs::create_dir_all(&home).expect("the child's home");
        let mut command = gateway_bin::command("rpc_gateway", env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env("HOME", &home)
            .env("XDG_STATE_HOME", scratch.join("xdg-state"))
            .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
            .current_dir(scratch)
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
            "XAI_API_KEY",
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
        Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            roster,
            next_id: 0,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[gateway stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(60);
        format!(
            "--- [{}] gateway stderr (last {} of {} lines) ---\n{}",
            self.label,
            sink.len() - start,
            sink.len(),
            sink[start..].join("\n")
        )
    }

    /// One request of the stdio host: the whole response. The gateway's
    /// roster callback is answered while waiting.
    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let remaining = deadline.checked_sub(start.elapsed()).unwrap_or_default();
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
            self.answer_host_callback(&message);
        }
    }

    /// One request that must succeed: its result.
    fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params, RPC_TIMEOUT);
        assert!(
            response.get("error").is_none_or(Value::is_null),
            "[{}] {method} failed: {response}\n{}",
            self.label,
            self.stderr_tail()
        );
        response["result"].clone()
    }

    /// This harness declares one provider, the roster.
    fn answer_host_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                let roster = self.roster.clone();
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": roster }));
            }
            other if other.starts_with("callback/") => {
                panic!("[{}] unexpected host callback {other}", self.label);
            }
            _ => {}
        }
    }

    /// The shutdown handshake, then EOF, then reaping: the process is gone
    /// when this returns.
    fn shutdown_and_reap(mut self) {
        let response = self.request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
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
                    "[{}] rpc_gateway did not exit within {deadline:?}\n{tail}",
                    self.label
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// The identity bootstrap once the launch's roster pass is over.
    fn settled_bootstrap(&mut self) -> Value {
        let waited = self.request(
            "meta/wait_identity_bootstrap",
            json!({"target": "startup_ready", "timeout_ms": 120_000}),
            INIT_TIMEOUT,
        );
        assert!(
            waited.get("error").is_none_or(Value::is_null),
            "[{}] the identity bootstrap settles: {waited}\n{}",
            self.label,
            self.stderr_tail()
        );
        self.call("meta/status_identity_bootstrap", json!({}))
    }

    fn status(&mut self, identity: &str) -> Value {
        self.call("meta/status_identity", json!({"identity": identity}))
    }

    fn preview(&mut self) -> Value {
        self.call(METHOD, json!({}))
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What one launch is.
struct Launch {
    label: &'static str,
    candidate: bool,
    roster: Vec<Value>,
    role_migrations: Option<Value>,
}

/// Boot a gateway over the state directory of `scratch` and complete the
/// init handshake.
fn boot(scratch: &Path, launch: Launch) -> Gateway {
    let mut gateway = Gateway::start(launch.label, scratch, launch.roster);
    let mut runtime_options = json!({ "demo_llm": true });
    if launch.candidate {
        runtime_options["mob_composition"] = json!({ "authority": "candidate" });
    }
    let mut params = json!({
        "persistent_state": scratch.join("state"),
        "mob_config": MOB_CONFIG,
        "has_roster_provider": true,
        "runtime_options": runtime_options,
    });
    if let Some(role_migrations) = launch.role_migrations {
        params["role_migrations"] = role_migrations;
    }
    let response = gateway.request("meta/init", params, INIT_TIMEOUT);
    assert!(
        response["result"]["contract_version"].is_string(),
        "[{}] init returned no contract version: {response}\n{}",
        launch.label,
        gateway.stderr_tail()
    );
    gateway
}

// ---------------------------------------------------------------------------
// Every store file below a directory, as it reads now
// ---------------------------------------------------------------------------

/// Whether `name` is one of SQLite's own files beside a database: its
/// write-ahead log, its shared-memory index or its rollback journal. They
/// hold no table of their own; what they hold is read through the database.
fn is_sqlite_sidecar(name: &str) -> bool {
    ["-wal", "-shm", "-journal"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

fn files_below(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
        .map(|entry| entry.expect("a directory entry"))
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let kind = entry.file_type().expect("a file type");
        if kind.is_dir() {
            files_below(&path, found);
        } else if kind.is_file() {
            found.push(path);
        }
    }
}

/// The table that holds the schedule executor's lease: one row, claimed by
/// the schedule firing host of the launch that fires the store's schedules.
const SCHEDULE_EXECUTOR_LEASE: &str = "schedule_executor_lease";

/// Whether `column` of `table` is one its holder moves on a cadence of its
/// own: the expiry of the schedule executor's lease, which a running
/// launch's schedule firing host renews at every tick of its own, at the
/// latest every half lease. A reading leaves the value out, so two readings
/// of a running launch's stores differ only by what something else wrote.
/// Who holds the lease, under which token and since when, is still read.
fn renewed_by_its_holder(table: &str, column: &str) -> bool {
    table == SCHEDULE_EXECUTOR_LEASE && column == "expires_at_ms"
}

/// Whether the file at `path` is a SQLite database, by its header.
fn is_sqlite_database(path: &Path) -> bool {
    let mut head = [0_u8; 16];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && &head == b"SQLite format 3\0"
}

/// Whether a launch holds the schedule executor's lease in a store below
/// `root`.
fn schedule_executor_lease_is_held(root: &Path) -> bool {
    let mut files = Vec::new();
    files_below(root, &mut files);
    files.iter().any(|path| {
        if !is_sqlite_database(path) {
            return false;
        }
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap_or_else(|error| panic!("open {} read-only: {error}", path.display()));
        conn.busy_timeout(Duration::from_secs(30))
            .expect("a busy timeout");
        let holds_the_table: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [SCHEDULE_EXECUTOR_LEASE],
                |row| row.get(0),
            )
            .unwrap_or_else(|error| panic!("read the catalog of {}: {error}", path.display()));
        holds_the_table
            && conn
                .query_row(
                    &format!(
                        "SELECT COUNT(*) FROM \"{SCHEDULE_EXECUTOR_LEASE}\" WHERE owner_id IS NOT NULL"
                    ),
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap_or_else(|error| {
                    panic!(
                        "read the executor lease of {}: {error}",
                        path.display()
                    )
                })
                > 0
    })
}

/// Every catalog object and every row of every table of the SQLite file at
/// `path`, read through a read-only connection, sorted. A value its holder
/// renews on its own cadence ([`renewed_by_its_holder`]) is left out.
fn sqlite_content(path: &Path) -> Vec<String> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap_or_else(|error| panic!("open {} read-only: {error}", path.display()));
    conn.busy_timeout(Duration::from_secs(30))
        .expect("a busy timeout");
    let mut content = Vec::new();
    let mut tables = Vec::new();
    {
        let mut statement = conn
            .prepare("SELECT type, name, tbl_name, COALESCE(sql, '') FROM sqlite_master")
            .unwrap_or_else(|error| panic!("read the catalog of {}: {error}", path.display()));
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
            .unwrap_or_else(|error| panic!("read {table} of {}: {error}", path.display()));
        let names: Vec<String> = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut rows = statement.query([]).expect("rows");
        while let Some(row) = rows.next().expect("row") {
            let values = names
                .iter()
                .enumerate()
                .map(|(column, name)| {
                    let value = row.get::<_, rusqlite::types::Value>(column).expect("value");
                    if renewed_by_its_holder(&table, name) && value != rusqlite::types::Value::Null
                    {
                        rusqlite::types::Value::Text("(renewed by its holder)".to_owned())
                    } else {
                        value
                    }
                })
                .collect::<Vec<_>>();
            content.push(format!("row|{table}|{values:?}"));
        }
    }
    content.sort();
    content
}

/// Every store file below `root`, by its path there: for a SQLite database
/// every catalog object and every row of every table, and for any other
/// file its size and digest. SQLite's own files beside a database are read
/// through it and not listed.
fn stores_as_read(root: &Path) -> BTreeMap<String, Vec<String>> {
    let mut files = Vec::new();
    files_below(root, &mut files);
    let mut stores = BTreeMap::new();
    for path in files {
        let name = path
            .strip_prefix(root)
            .expect("a path below the root")
            .to_string_lossy()
            .into_owned();
        if is_sqlite_sidecar(&name) {
            continue;
        }
        let content = if is_sqlite_database(&path) {
            sqlite_content(&path)
        } else {
            let bytes = std::fs::read(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
            vec![format!(
                "bytes|{}|{:x}",
                bytes.len(),
                Sha256::digest(&bytes)
            )]
        };
        stores.insert(name, content);
    }
    stores
}

/// The stores that hold tables, and how many rows each holds: what a row
/// asserts so that an empty comparison does not pass for a full one.
fn sqlite_rows(stores: &BTreeMap<String, Vec<String>>) -> Vec<(String, usize)> {
    stores
        .iter()
        .filter(|(_, content)| content.iter().any(|line| line.starts_with("catalog|")))
        .map(|(name, content)| {
            (
                name.clone(),
                content
                    .iter()
                    .filter(|line| line.starts_with("row|"))
                    .count(),
            )
        })
        .collect()
}

/// What differs between two readings of the stores, for a failure message.
fn differences(
    before: &BTreeMap<String, Vec<String>>,
    after: &BTreeMap<String, Vec<String>>,
) -> Vec<String> {
    let mut found = Vec::new();
    for name in before.keys().chain(after.keys()) {
        match (before.get(name), after.get(name)) {
            (Some(was), Some(is)) if was == is => {}
            (Some(was), Some(is)) => {
                for line in was.iter().filter(|line| !is.contains(line)) {
                    found.push(format!("{name}: gone: {line}"));
                }
                for line in is.iter().filter(|line| !was.contains(line)) {
                    found.push(format!("{name}: new: {line}"));
                }
            }
            (None, Some(_)) => found.push(format!("{name}: a new file")),
            (Some(_), None) => found.push(format!("{name}: the file is gone")),
            (None, None) => {}
        }
    }
    found.sort();
    found.dedup();
    found
}

/// The entry of `name` in a preview.
fn entry<'a>(preview: &'a Value, name: &str) -> &'a Value {
    preview["identities"]
        .as_array()
        .expect("a preview lists identities")
        .iter()
        .find(|entry| entry["name"] == json!(name))
        .unwrap_or_else(|| panic!("{name} is previewed: {preview:#}"))
}

/// The names a preview lists, in its order.
fn previewed_names(preview: &Value) -> Vec<String> {
    preview["identities"]
        .as_array()
        .expect("a preview lists identities")
        .iter()
        .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
        .collect()
}

/// The words of an entry: what the start would do, why, and where the
/// session stands, and why.
fn words(entry: &Value) -> [&str; 4] {
    [
        entry["change"]["kind"].as_str().unwrap_or_default(),
        entry["change"]["reason"].as_str().unwrap_or_default(),
        entry["session"]["state"].as_str().unwrap_or_default(),
        entry["session"]["reason"].as_str().unwrap_or_default(),
    ]
}

/// The identities a bootstrap status reports deferred, each with its
/// reason.
fn deferred(bootstrap: &Value) -> Vec<(String, String)> {
    let mut deferred: Vec<(String, String)> = bootstrap["deferred"]
        .as_array()
        .map(|deferred| {
            deferred
                .iter()
                .map(|entry| {
                    (
                        entry["identity"].as_str().unwrap_or_default().to_owned(),
                        entry["reason"].as_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    deferred.sort();
    deferred
}

/// A CANDIDATE PREVIEWS A STOPPED MOB'S NEXT START, AND WRITES NOTHING.
///
/// - Launch A, authoritative, seats four agents under the role `worker`,
///   builds the sessions of two of them, and shuts down: the stored mob
///   reads stopped.
/// - Launch B, a candidate, is given the next roster: one agent as stored,
///   one moved to the role `reviewer` with no migration declared, one moved
///   with its migration declared, one new, and one stored agent left out.
///   Its bootstrap status weighs nothing against the stopped mob (every
///   listed identity is deferred `mob_stopped`). The preview says what the
///   start would do with each: keep, change the role (held, or by the
///   declared migration), create; and where each session stands: resumable
///   for a session a build created, fresh for one no build created and for
///   the new agent. The agent the roster left out is not in it. Every store
///   file below the scratch directory reads the same before and after the
///   preview, table by table and row by row; the mob still reads stopped;
///   and the bootstrap status is what it was.
/// - Launch C, authoritative, is given the same roster and migrations: its
///   start does what the preview said. The kept agent is on its session,
///   the migrated one is under its new role on its session, the moved one
///   is held under its old role, and the new one is seated.
///
/// RED: before the method existed the candidate answers it `-32601`.
#[test]
fn a_candidate_previews_a_stopped_mobs_next_start_and_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch dir");

    let mut first = boot(
        scratch.path(),
        Launch {
            label: "a-authoritative",
            candidate: false,
            roster: stored_roster(),
            role_migrations: None,
        },
    );
    first.settled_bootstrap();
    let mut built = BTreeMap::new();
    for identity in [KEPT, MIGRATED] {
        let warmed = first.call("meta/identity/warm", json!({"identity": identity}));
        let session = warmed["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{identity} is built on a session: {warmed}"))
            .to_owned();
        built.insert(identity, session);
    }
    let moved_session = first.status(MOVED)["session_id"].clone();
    assert!(moved_session.is_string(), "{MOVED} is seated on a session");
    first.shutdown_and_reap();

    let mut candidate = boot(
        scratch.path(),
        Launch {
            label: "b-candidate",
            candidate: true,
            roster: next_roster(),
            role_migrations: Some(next_migrations()),
        },
    );
    let bootstrap = candidate.settled_bootstrap();
    let every_listed_identity_unweighed: Vec<(String, String)> = {
        let mut listed: Vec<(String, String)> = [KEPT, MIGRATED, MOVED, NEW]
            .iter()
            .map(|identity| ((*identity).to_owned(), "mob_stopped".to_owned()))
            .collect();
        listed.sort();
        listed
    };
    assert_eq!(
        deferred(&bootstrap),
        every_listed_identity_unweighed,
        "the candidate's bootstrap weighs nothing against the stopped mob: {bootstrap:#}"
    );
    let status = candidate.call("meta/status", json!({}));
    assert!(
        status["mob_state"]
            .as_str()
            .is_some_and(|state| state.contains("Stopped")),
        "the stored mob reads stopped: {status}"
    );

    // Every store file, read while the candidate runs, before the preview.
    let before = stores_as_read(scratch.path());
    let tables = sqlite_rows(&before);
    assert!(
        tables.len() >= 2 && tables.iter().map(|(_, rows)| rows).sum::<usize>() >= 10,
        "the reading covers the launch's stores and their rows: {tables:?}"
    );

    let preview = candidate.preview();
    assert_eq!(
        previewed_names(&preview),
        [KEPT, MIGRATED, MOVED, NEW],
        "the listed agents, in name order, and no stored agent the roster left out \
         ({DROPPED}): {preview:#}"
    );
    assert_eq!(
        words(entry(&preview, KEPT)),
        ["keep", "kept", "resumable", "durable_copy_held"],
        "{preview:#}"
    );
    assert_eq!(
        entry(&preview, KEPT)["role"],
        json!({"stored": "worker", "requested": "worker"})
    );
    assert_eq!(
        words(entry(&preview, MIGRATED)),
        [
            "change_role",
            "role_migrate",
            "resumable",
            "durable_copy_held"
        ],
        "{preview:#}"
    );
    assert_eq!(
        entry(&preview, MIGRATED)["role"],
        json!({"stored": "worker", "requested": "reviewer"})
    );
    assert_eq!(
        words(entry(&preview, MOVED)),
        [
            "change_role",
            "role_migration_held",
            "fresh",
            "session_never_built"
        ],
        "{preview:#}"
    );
    assert_eq!(
        entry(&preview, MOVED)["role"],
        json!({"stored": "worker", "requested": "reviewer"})
    );
    assert_eq!(
        words(entry(&preview, NEW)),
        ["create", "seat_owed", "fresh", "no_stored_session"],
        "{preview:#}"
    );
    assert_eq!(
        entry(&preview, NEW)["role"],
        json!({"requested": "worker"}),
        "the stored mob records no role of an agent it never held"
    );
    for listed in preview["identities"].as_array().expect("identities") {
        for sentence in [&listed["change"]["detail"], &listed["session"]["detail"]] {
            assert!(
                sentence.as_str().is_some_and(|text| !text.is_empty()),
                "each word comes with a sentence a person can read: {listed:#}"
            );
        }
    }
    assert_eq!(
        preview["revision"],
        json!(1),
        "the host is told the revision of the stored definition: {preview:#}"
    );

    // The preview takes no parameter: a roster sent with it is refused, not
    // read as a preview of that roster.
    let refused = candidate.request(METHOD, json!({"roster": next_roster()}), RPC_TIMEOUT);
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused:#}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unsupported parameter: roster")),
        "{refused:#}"
    );

    // Asked again it answers the same, and nothing it read was written.
    assert_eq!(candidate.preview(), preview, "a preview is repeatable");
    let after = stores_as_read(scratch.path());
    let changed = differences(&before, &after);
    assert!(
        changed.is_empty(),
        "the preview wrote to a store of the launch ({} differences):\n{}",
        changed.len(),
        changed.join("\n")
    );
    assert_eq!(sqlite_rows(&after), tables);
    assert_eq!(
        candidate.call("meta/status_identity_bootstrap", json!({})),
        bootstrap,
        "the bootstrap status is what it was"
    );
    let status = candidate.call("meta/status", json!({}));
    assert!(
        status["mob_state"]
            .as_str()
            .is_some_and(|state| state.contains("Stopped")),
        "the mob still reads stopped: {status}"
    );
    candidate.shutdown_and_reap();

    // The authoritative start of the same roster does what the preview said.
    let mut started = boot(
        scratch.path(),
        Launch {
            label: "c-authoritative",
            candidate: false,
            roster: next_roster(),
            role_migrations: Some(next_migrations()),
        },
    );
    started.settled_bootstrap();
    let kept = started.status(KEPT);
    assert_eq!(kept["profile"], json!("worker"), "{kept}");
    assert_eq!(
        kept["session_id"],
        json!(built[KEPT]),
        "kept, on its session: {kept}"
    );
    let migrated = started.status(MIGRATED);
    assert_eq!(migrated["profile"], json!("reviewer"), "{migrated}");
    assert_eq!(
        migrated["session_id"],
        json!(built[MIGRATED]),
        "moved to its new role on its own session: {migrated}"
    );
    let moved = started.status(MOVED);
    assert_eq!(
        moved["wake_refusal"]["remedy"],
        json!("resolve_role_migration"),
        "held under its old role: {moved}"
    );
    assert_eq!(moved["session_id"], moved_session, "{moved}");
    let new = started.status(NEW);
    assert_eq!(new["state"], json!("active"), "seated: {new}");
    assert!(new["session_id"].is_string(), "{new}");
    started.shutdown_and_reap();
}

/// AN AUTHORITATIVE LAUNCH PREVIEWS ITS RUNNING MOB, AND WRITES NOTHING.
///
/// A launch that speaks for its composition has applied its roster: the
/// preview of the running mob says each agent is kept, one on a session a
/// build created and the others on sessions no build created yet. Every
/// store file below the scratch directory reads the same before and after
/// the preview, no agent is built by it, and the mob keeps running.
///
/// A running launch also writes on its own. Its schedule firing host claims
/// the schedule executor's lease at its first tick, a moment after the
/// launch starts and whatever the launch is asked, and renews it at its
/// later ticks. The row waits for that claim before its first reading, and
/// a reading leaves the lease's expiry out ([`renewed_by_its_holder`]): the
/// two readings then differ only by what the preview wrote.
///
/// RED: before the method existed the launch answers it `-32601`.
#[test]
fn an_authoritative_launch_previews_its_running_mob_and_writes_nothing() {
    let scratch = tempfile::tempdir().expect("scratch dir");
    let mut gateway = boot(
        scratch.path(),
        Launch {
            label: "authoritative-running",
            candidate: false,
            roster: stored_roster(),
            role_migrations: None,
        },
    );
    gateway.settled_bootstrap();
    let warmed = gateway.call("meta/identity/warm", json!({"identity": KEPT}));
    assert!(warmed["session_id"].is_string(), "{warmed}");
    let statuses = |gateway: &mut Gateway| {
        [KEPT, MOVED, MIGRATED, DROPPED].map(|identity| gateway.status(identity))
    };
    let seated = statuses(&mut gateway);

    // The launch's own claim of the schedule executor's lease, before the
    // first reading: landing between the two readings it would read as a
    // write of the preview. No preview has been asked for yet, so a claim
    // that only a preview brought about would never come, and the row would
    // fail here.
    let deadline = Instant::now() + RPC_TIMEOUT;
    while !schedule_executor_lease_is_held(scratch.path()) {
        assert!(
            Instant::now() < deadline,
            "the launch's schedule firing host claimed no executor lease within {RPC_TIMEOUT:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    let before = stores_as_read(scratch.path());
    let tables = sqlite_rows(&before);
    assert!(
        tables.len() >= 2 && tables.iter().map(|(_, rows)| rows).sum::<usize>() >= 10,
        "the reading covers the launch's stores and their rows: {tables:?}"
    );

    let preview = gateway.preview();
    assert_eq!(
        previewed_names(&preview),
        [DROPPED, KEPT, MIGRATED, MOVED],
        "{preview:#}"
    );
    assert_eq!(
        words(entry(&preview, KEPT)),
        ["keep", "kept", "resumable", "durable_copy_held"],
        "{preview:#}"
    );
    for identity in [DROPPED, MIGRATED, MOVED] {
        assert_eq!(
            words(entry(&preview, identity)),
            ["keep", "kept", "fresh", "session_never_built"],
            "{identity}: {preview:#}"
        );
    }
    assert_eq!(preview["revision"], json!(1), "{preview:#}");
    assert_eq!(gateway.preview(), preview, "a preview is repeatable");

    let after = stores_as_read(scratch.path());
    let changed = differences(&before, &after);
    assert!(
        changed.is_empty(),
        "the preview wrote to a store of the launch ({} differences):\n{}",
        changed.len(),
        changed.join("\n")
    );
    assert_eq!(sqlite_rows(&after), tables);
    assert_eq!(
        statuses(&mut gateway),
        seated,
        "no agent was built, moved or woken by the preview"
    );
    let status = gateway.call("meta/status", json!({}));
    assert!(
        status["mob_state"]
            .as_str()
            .is_some_and(|state| state.contains("Running")),
        "the mob keeps running: {status}"
    );
    gateway.shutdown_and_reap();
}
