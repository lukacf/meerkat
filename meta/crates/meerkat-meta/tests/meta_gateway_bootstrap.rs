#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

//! Regression: the DEFAULT (ephemeral) `meta_gateway` bootstrap path failed
//! closed on the very first `meta/init` in every shipped 0.7.x binary. It
//! attached an explicit runtime adapter that did NOT share the session service's
//! runtime persistence authority, which meerkat 0.7 rejects with
//! `failed to bootstrap local runtime` (the `with_session_runtime_adapter` call
//! that `rpc_gateway` already had was missing). `persistent_sessions` defaults
//! off, so this is what every gateway launch hit — yet no test ever spawned
//! `meta_gateway`, so it shipped broken (0.7.5, 0.7.6).
//!
//! These tests drive a real `meta/init` for BOTH session modes and assert the
//! local runtime bootstraps. No API keys are needed — bootstrap runs before any
//! provider call. The mob is the gateway's built-in fallback definition (the bug
//! is independent of the mob), so an empty workspace is sufficient.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

/// Spawn the real `meta_gateway` binary, send one `meta/init` (with the
/// gateway's actual `InitParams` field names), and assert the local runtime
/// bootstraps (an init `result`, not an `error`). The read happens on a worker
/// thread bounded by `recv_timeout` so a bootstrap hang can't wedge the suite.
fn assert_bootstraps(persistent_sessions: bool) {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let mut params = serde_json::Map::new();
    params.insert(
        "workspace_root".into(),
        json!(workspace.path().to_string_lossy()),
    );
    params.insert(
        "store_path".into(),
        json!(store.path().join("store").to_string_lossy()),
    );
    if persistent_sessions {
        params.insert("persistent_sessions".into(), json!(true));
    }
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": Value::Object(params),
    });

    let mut child = Command::new(bin)
        .current_dir(workspace.path())
        // Dummy provider secrets: an empty workspace boots the fallback mob whose
        // agent's LLM client is CREATED at bootstrap (it needs a secret present)
        // but never CALLED, so placeholders suffice and the test stays
        // key-independent / CI-safe.
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        // Isolate the gateway's state dir (peer keys) into this test's temp
        // workspace: the default ~/.local/state/meerkat-meta is shared
        // across concurrent test processes on CI runners and intermittently
        // fails the peer-key load/mint (a recurring CI flake).
        .env("XDG_STATE_HOME", workspace.path().join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });

    let line = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("meta_gateway did not answer meta/init within 45s (bootstrap hung?)");

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    let resp: Value = serde_json::from_str(line.trim())
        .unwrap_or_else(|e| panic!("non-JSON init response {:?}: {}", line, e));
    // Boot evidence requires a usable gateway, including any failure surfaced
    // before or after the canonical runtime-owner check.
    assert!(
        resp.get("error").is_none() && resp["result"]["http_base_url"].is_string(),
        "meta_gateway failed to bootstrap a local runtime (persistent_sessions={}): {}",
        persistent_sessions,
        resp
    );
}

/// The default mode — this is the path that broke in 0.7.5/0.7.6.
#[test]
fn meta_gateway_bootstraps_ephemeral_runtime() {
    assert_bootstraps(false);
}

/// The persistent-sessions mode also goes through `with_session_runtime_adapter`.
#[test]
fn meta_gateway_bootstraps_persistent_runtime() {
    assert_bootstraps(true);
}

/// One Meta runtime per state directory: a second `meta_gateway` on a store
/// a running gateway holds refuses `meta/init` typed (STORAGE_RESOLUTION,
/// -32014) before it opens any store, and the store boots again once the
/// first gateway has exited. The refused gateway gets its own workspace and
/// gateway home, so the store directory is the only thing it shares with the
/// first. The third start is from the first's workspace again.
#[test]
fn meta_gateway_refuses_a_store_another_gateway_holds() {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let store = TempDir::new().expect("store tempdir");
    let first_workspace = TempDir::new().expect("first workspace tempdir");
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": {
            "workspace_root": first_workspace.path().to_string_lossy(),
            "store_path": store.path().join("store").to_string_lossy(),
            "persistent_sessions": true,
        },
    });
    let mut first = Command::new(bin)
        .current_dir(first_workspace.path())
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        .env("XDG_STATE_HOME", first_workspace.path().join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the first meta_gateway");
    let mut stdin = first.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");
    let stdout = first.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("the first meta_gateway did not answer meta/init within 45s");
    let ready: Value = serde_json::from_str(line.trim())
        .unwrap_or_else(|e| panic!("non-JSON init response {:?}: {}", line, e));
    assert!(
        ready.get("error").is_none() && ready["result"]["http_base_url"].is_string(),
        "the first meta_gateway must boot: {ready}"
    );

    let second_workspace = TempDir::new().expect("second workspace tempdir");
    let refused = init_once_in(
        second_workspace.path(),
        store.path(),
        json!({ "persistent_sessions": true }),
        Duration::from_secs(45),
    );
    assert_eq!(refused["error"]["code"], -32014, "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("is in use by another Meta runtime"),
        "{message}"
    );

    drop(stdin);
    let _ = first.kill();
    let _ = first.wait();

    let again = init_once_in(
        first_workspace.path(),
        store.path(),
        json!({ "persistent_sessions": true }),
        Duration::from_secs(45),
    );
    assert!(
        again.get("error").is_none() && again["result"]["http_base_url"].is_string(),
        "the store must boot again once the first gateway has exited: {again}"
    );
}

/// Keep the actual HTTP host alive through a clean stop. Hard-kill is only an
/// unwind guard; a successful test must observe graceful cleanup and MobStopped.
#[cfg(unix)]
struct RestartGateway {
    child: std::process::Child,
    _stdin: std::process::ChildStdin,
    stderr: Option<std::thread::JoinHandle<Vec<u8>>>,
    http_base_url: String,
    bearer: Option<String>,
}

#[cfg(unix)]
impl RestartGateway {
    fn start(workspace: &Path, store: &Path, identity_first: bool, voice: bool) -> Self {
        let mut params = json!({
            "workspace_root": workspace,
            "store_path": store,
            "persistent_sessions": true,
            "identity_first": identity_first,
        });
        if identity_first {
            // Turn-driven: the alpha profile names no runtime mode, and a
            // fresh AutonomousHost seat owes its kickoff turn, so it is built
            // at its seat and runs that turn, a model request this gateway
            // would send to the real provider with the fixture's dummy key.
            params["identity_roster"] = json!([{
                "identity": "personal:alice", "profile": "alpha",
                "runtime_mode_override": "turn_driven"
            }]);
        }
        let bearer = voice.then(|| {
            params["auth_config"] = json!({
                "provider": "jwt", "shared_secret": "test-console-signing-key",
                "email_allowlist": ["voice@example.com"]
            });
            params["console_voice"] = json!({
                "principal": "voice@example.com", "realm": "voice",
                "auth_binding": {"realm": "voice", "binding": "openai"},
                "voice": "marin"
            });
            jsonwebtoken::encode(
                &jsonwebtoken::Header::default(),
                &json!({
                    "iss": "http://127.0.0.1/meta-gateway",
                    "aud": "persistent-gateway", "sub": "voice@example.com",
                    "email": "voice@example.com",
                    "exp": chrono::Utc::now().timestamp() + 600,
                }),
                &jsonwebtoken::EncodingKey::from_secret(b"test-console-signing-key"),
            )
            .expect("sign console token")
        });
        let mut child = Command::new(env!("CARGO_BIN_EXE_meta_gateway"))
            .current_dir(workspace)
            .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
            .env("OPENAI_API_KEY", "sk-regression-test")
            .env("XDG_STATE_HOME", workspace.join("xdg-state"))
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn persistent HTTP gateway");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let mut stderr = child.stderr.take().expect("gateway stderr");
        let stderr = std::thread::spawn(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            let _ = stderr.read_to_end(&mut bytes);
            bytes
        });
        let mut gateway = Self {
            child,
            _stdin: stdin,
            stderr: Some(stderr),
            http_base_url: String::new(),
            bearer,
        };
        writeln!(
            gateway._stdin,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "meta/init", "params": params
            })
        )
        .expect("write persistent init");
        gateway._stdin.flush().expect("flush persistent init");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx
            .recv_timeout(Duration::from_secs(45))
            .expect("persistent init timeout");
        let response: Value = serde_json::from_str(&line).expect("persistent init JSON");
        assert!(
            response.get("error").is_none(),
            "persistent init failed: {response}"
        );
        assert_eq!(response["result"]["launch_state"], "created", "{response}");
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .expect("HTTP base URL")
            .to_owned();
        gateway
    }

    fn rpc(&self, method: &str, params: Value) -> Value {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP client");
        let mut request = client
            .post(format!("{}/console/rpc", self.http_base_url))
            .json(&json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params}));
        if let Some(bearer) = &self.bearer {
            request = request.bearer_auth(bearer);
        }
        let response: Value = request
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

    fn stop(mut self) {
        assert!(
            Command::new("kill")
                .args(["-TERM", &self.child.id().to_string()])
                .status()
                .expect("signal gateway")
                .success()
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("gateway exit status") {
                break status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "graceful shutdown timed out"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let bytes = self
            .stderr
            .take()
            .expect("stderr task")
            .join()
            .expect("stderr drain");
        let stderr = String::from_utf8_lossy(&bytes);
        assert!(status.success(), "gateway exit {status}: {stderr}");
        assert!(
            stderr.contains("meta_gateway shutdown complete; exiting"),
            "{stderr}"
        );
    }
}

#[cfg(unix)]
impl Drop for RestartGateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking()
            && let Some(stderr) = self.stderr.take()
            && let Ok(bytes) = stderr.join()
        {
            eprintln!(
                "persistent HTTP gateway stderr: {}",
                String::from_utf8_lossy(&bytes)
            );
        }
    }
}

#[cfg(unix)]
fn assert_persistent_http_restart(identity_first: bool, voice: bool) {
    let workspace = TempDir::new().expect("restart workspace");
    let store = workspace.path().join("store");
    let layout = meerkat_meta::storage_layout::MetaStorageLayout::standalone_from_store_path(
        &store,
        workspace.path().join("xdg-state"),
    );
    let mut first_binding = None;
    for boot in 1..=2 {
        let gateway = RestartGateway::start(workspace.path(), &store, identity_first, voice);
        // HTTP status reads the actual MobMachine state, not module activity.
        assert_eq!(gateway.rpc("meta/status", json!({}))["running"], true);
        let fallback = gateway.rpc("meta/member_status", json!({"member_id": "alpha"}));
        assert!(fallback["current_session_id"].is_string(), "{fallback}");
        let binding = if identity_first {
            let identity = gateway.rpc(
                "meta/status_identity",
                json!({"identity": "personal:alice"}),
            );
            assert_eq!(identity["state"], "active", "{identity}");
            assert!(identity["session_id"].is_string(), "{identity}");
            assert!(identity["agent_runtime_id"].is_string(), "{identity}");
            let member = gateway.rpc(
                "meta/member_status",
                json!({
                    "member_id": identity["agent_runtime_id"]
                }),
            );
            assert_eq!(member["current_session_id"], identity["session_id"]);
            json!([identity["agent_runtime_id"], identity["session_id"]])
        } else {
            fallback["current_session_id"].clone()
        };
        if let Some(first) = &first_binding {
            assert_eq!(
                &binding, first,
                "second boot must preserve the real session binding"
            );
        } else {
            first_binding = Some(binding);
        }
        // Exercise the activated owner without any provider call. A successful
        // status projection alone would not establish that membership works.
        // The worker is turn-driven: the worker profile names no runtime mode,
        // and a fresh AutonomousHost member owes a kickoff turn, which runs
        // when it is made, a model request to the real provider.
        let worker = format!("restart-worker-{boot}");
        gateway.rpc(
            "meta/ensure_member",
            json!({
                "role": "worker", "agent_identity": worker, "plane": "worker",
                "runtime_mode": "turn_driven"
            }),
        );
        let member = gateway.rpc("meta/member_status", json!({"member_id": worker}));
        assert!(member["current_session_id"].is_string(), "{member}");
        gateway.stop();

        // Each boot must start from a genuinely persisted Stopped mob. Inspect
        // the stored event envelope, not a shutdown log or a mocked state.
        let db = rusqlite::Connection::open_with_flags(
            layout.event_log_db(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("durable mob event log");
        let stopped: u32 = db.query_row(
            "SELECT COUNT(*) FROM mob_events WHERE json_extract(CAST(event_json AS TEXT), '$.event.kind.type') = 'mob_stopped'",
            [], |row| row.get(0),
        ).expect("count durable stop events");
        assert_eq!(
            stopped, boot,
            "each clean shutdown must persist exactly one MobStopped"
        );
    }
}

#[cfg(unix)]
#[test]
fn persistent_http_restarts_classic_without_voice() {
    assert_persistent_http_restart(false, false);
}

#[cfg(unix)]
#[test]
fn persistent_http_restarts_identity_without_voice() {
    assert_persistent_http_restart(true, false);
}

/// A console-gateway state directory `storage-migrate-native` converted:
/// the identity's session is in Core's session store, Core's mob store is
/// gone (0.9.3 kept the mob journal in memory), and the first-boot
/// manifest's `Resume` row names that session. The gateway's first roster
/// compile carries the row out: the identity resumes the session and the
/// manifest is removed. A gateway that never reads the manifest wakes the
/// identity fresh on a new session, and the migrated one stays unbound.
#[cfg(unix)]
#[test]
fn persistent_http_first_boot_carries_out_a_migrated_resume_row() {
    let workspace = TempDir::new().expect("first-boot workspace");
    let store = workspace.path().join("store");
    let alice = json!({"identity": "personal:alice"});

    let gateway = RestartGateway::start(workspace.path(), &store, true, false);
    let written = gateway.rpc("meta/status_identity", alice.clone());
    let session = written["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("alice has a session: {written}"))
        .to_owned();
    // alice is turn-driven (RestartGateway::start), so the roster pass seats
    // her without building her: an AutonomousHost seat owes its kickoff turn
    // and would be built there to run it. The warm builds her member, so
    // Core's session store holds her session, as a session the migration
    // converts does.
    let warmed = gateway.rpc("meta/identity/warm", alice.clone());
    assert_eq!(warmed["session_id"], json!(session), "{warmed}");
    gateway.stop();

    let layout = meerkat_meta::storage_layout::MetaStorageLayout::standalone_from_store_path(
        &store,
        workspace.path().join("xdg-state"),
    );
    let mob_store = layout
        .event_log_db()
        .file_name()
        .and_then(|name| name.to_str())
        .expect("the mob store has a file name")
        .to_owned();
    let mut removed = 0;
    for entry in std::fs::read_dir(layout.state_dir()).expect("read the state directory") {
        let entry = entry.expect("a state entry");
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&mob_store))
        {
            std::fs::remove_file(entry.path()).expect("remove the mob store");
            removed += 1;
        }
    }
    assert!(removed > 0, "the persistent launch kept no mob store");
    meerkat_meta::identity_first::FirstBootManifest::write_new(
        layout.state_dir(),
        vec![meerkat_meta::identity_first::FirstBootRow::Resume {
            identity: meerkat_meta::identity_first::AgentIdentity::parse("personal:alice")
                .expect("the identity parses"),
            session: meerkat_core::types::SessionId::parse(&session)
                .expect("the session id parses"),
        }],
    )
    .expect("storage-migrate-native writes the first-boot manifest");

    let gateway = RestartGateway::start(workspace.path(), &store, true, false);
    let carried = gateway.rpc("meta/status_identity", alice);
    assert_eq!(carried["state"], "active", "{carried}");
    assert_eq!(
        carried["session_id"],
        json!(session),
        "the first boot resumes the session the migration names: {carried}"
    );
    assert!(
        !meerkat_meta::identity_first::FirstBootManifest::path(layout.state_dir()).exists(),
        "the manifest is removed once its last row is carried out"
    );
    gateway.stop();
}

#[cfg(all(unix, feature = "openai-live"))]
#[test]
fn persistent_http_restarts_classic_with_voice() {
    assert_persistent_http_restart(false, true);
}

#[cfg(all(unix, feature = "openai-live"))]
#[test]
fn persistent_http_restarts_identity_with_voice() {
    assert_persistent_http_restart(true, true);
}

/// Every file and directory under `root`, by its path from `root`, a
/// directory with a trailing slash.
#[cfg(unix)]
fn tree(root: &Path) -> std::collections::BTreeSet<String> {
    fn walk(root: &Path, dir: &Path, out: &mut std::collections::BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("read the directory") {
            let path = entry.expect("directory entry").path();
            let name = path
                .strip_prefix(root)
                .expect("a path under the root")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(format!("{name}/"));
                walk(root, &path, out);
            } else {
                out.insert(name);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// A fresh launch of the console gateway over a state directory that is
/// served and then stopped leaves exactly these files in it. Two things
/// vary from run to run and are named by their kind: the write-ahead
/// sidecars of the SQLite stores (`-wal`, `-shm`), which a stop may or may
/// not leave, are not listed, and the hosting lock carries the launch's id.
#[cfg(unix)]
#[test]
fn a_fresh_persistent_console_launch_leaves_exactly_these_files() {
    let workspace = TempDir::new().expect("workspace");
    let store = workspace.path().join("store");
    RestartGateway::start(workspace.path(), &store, false, false).stop();
    let left: std::collections::BTreeSet<String> = tree(&store)
        .into_iter()
        .filter(|name| !name.ends_with("-wal") && !name.ends_with("-shm"))
        .map(|name| {
            if name.starts_with("meta/hosting/") && name.ends_with(".lock") {
                "meta/hosting/<launch>.lock".to_string()
            } else {
                name
            }
        })
        .collect();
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
        "meta/hosting/",
        "meta/hosting/<launch>.lock",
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
    assert_eq!(left, expected);
}

/// A launch store that passes the check of the state directory before
/// startup and cannot then be opened fails the launch with this answer: no
/// request id, the internal error code, and the text of the store's own
/// error. The store here is the one a first launch left, made read-only: the
/// check reads it, and opening it for the launch's mob has to write. The
/// row runs in every ordinary run. As root the permission does not bind and
/// the store opens all the same, so there the row says that it was not
/// exercised and asserts nothing.
#[cfg(unix)]
#[test]
fn a_launch_store_that_cannot_be_opened_fails_the_launch_with_its_code_and_text() {
    use std::os::unix::fs::PermissionsExt;
    let workspace = TempDir::new().expect("workspace");
    let store = workspace.path().join("store");
    let layout = meerkat_meta::storage_layout::MetaStorageLayout::standalone_from_store_path(
        &store,
        workspace.path().join("xdg-state"),
    );
    RestartGateway::start(workspace.path(), &store, false, false).stop();
    std::fs::set_permissions(
        layout.event_log_db(),
        std::fs::Permissions::from_mode(0o444),
    )
    .expect("a read-only store");
    if std::fs::OpenOptions::new()
        .write(true)
        .open(layout.event_log_db())
        .is_ok()
    {
        eprintln!("NOT EXERCISED: running as root");
        return;
    }

    let refused = init_at(
        workspace.path(),
        &store,
        json!({ "persistent_sessions": true, "identity_first": false }),
        Duration::from_secs(45),
    );
    assert_eq!(
        refused,
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32603,
                "message": "storage error: Internal error: attempt to write a readonly database",
            },
        }),
    );
}

/// Both gateway binaries must self-identify via `--version` (name + version),
/// so operators can tell which of the two they have without hashing the file —
/// the gap that turned a mislabeled binary into a multi-day investigation.
#[test]
fn gateways_report_name_and_version() {
    for (bin, needle) in [
        (env!("CARGO_BIN_EXE_meta_gateway"), "meta_gateway"),
        (env!("CARGO_BIN_EXE_rpc_gateway"), "rpc_gateway"),
    ] {
        let out = Command::new(bin)
            .arg("--version")
            .output()
            .expect("run --version");
        assert!(out.status.success(), "{needle} --version exited non-zero");
        let stdout = String::from_utf8_lossy(&out.stdout);
        // Assert the ACTUAL crate version, not just "some digit", so this test
        // catches a stale/wrong baked-in version (the BUILD.bazel drift class).
        assert!(
            stdout.contains(needle) && stdout.contains(env!("CARGO_PKG_VERSION")),
            "{needle} --version did not print name + version {}: {stdout:?}",
            env!("CARGO_PKG_VERSION")
        );
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

/// Both gateway binaries embed the MCP Apps sandbox proxy that the stock
/// Console needs on an origin of its own, so a released binary is enough to
/// run it. `--write-mcp-apps-sandbox <dir>` writes the proxy in the layout
/// `node mcp-apps-sandbox.cjs` loads, byte for byte the console sources the
/// binary was built from, lists each file with its SHA-256, and exits before
/// it reads an init request.
#[test]
fn gateways_write_the_mcp_apps_sandbox_they_embed_byte_for_byte() {
    let console = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../console");
    let files = ["mcp-apps-sandbox.cjs", "src/mcp-apps/sandbox.js"];
    let sources = files
        .iter()
        .map(|file| std::fs::read(console.join(file)).expect("console sandbox source"))
        .collect::<Vec<_>>();
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    let mut stderr = Vec::new();
    for (bin, name) in [
        (env!("CARGO_BIN_EXE_meta_gateway"), "meta_gateway"),
        (env!("CARGO_BIN_EXE_rpc_gateway"), "rpc_gateway"),
    ] {
        let dir = TempDir::new().expect("sandbox tempdir");
        let target = dir.path().join("mcp-apps-sandbox");
        let out = Command::new(bin)
            .arg("--write-mcp-apps-sandbox")
            .arg(&target)
            .stdin(Stdio::null())
            .output()
            .expect("run --write-mcp-apps-sandbox");
        actual.push((
            name,
            out.status.code(),
            files
                .iter()
                .map(|file| {
                    std::fs::read(target.join(file))
                        .ok()
                        .map(|bytes| sha256_hex(&bytes))
                })
                .collect::<Vec<_>>(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ));
        expected.push((
            name,
            Some(0),
            sources
                .iter()
                .map(|bytes| Some(sha256_hex(bytes)))
                .collect::<Vec<_>>(),
            files
                .iter()
                .zip(&sources)
                .map(|(file, bytes)| {
                    format!("{}  {}\n", sha256_hex(bytes), target.join(file).display())
                })
                .collect::<Vec<_>>()
                .concat(),
        ));
        stderr.push(format!("{name}: {}", String::from_utf8_lossy(&out.stderr)));
    }
    assert_eq!(actual, expected, "gateway stderr:\n{}", stderr.join("\n"));
}

/// `meta_gateway` is the console/HTTP gateway, not the SDK's stdin-RPC gateway
/// (that is `rpc_gateway`). If the SDK — which drives a gateway by sending
/// JSON-RPC over stdin — is misconfigured to spawn `meta_gateway`, init still
/// succeeds (one stdin line), but the *next* RPC must get a clear error instead
/// of an infinite hang. This is the regression test for a downstream app's reconcile
/// "deadlock": before the fail-loud guard, `meta_gateway` read only the init
/// line and then served HTTP forever, silently ignoring `reconcile_identity`.
#[test]
fn meta_gateway_rejects_post_init_stdin_rpc_loudly() {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "meta/init",
        "params": {
            "workspace_root": workspace.path().to_string_lossy(),
            "store_path": store.path().join("store").to_string_lossy(),
        }
    });
    let reconcile =
        json!({ "jsonrpc": "2.0", "id": 2, "method": "meta/reconcile_identity", "params": {} });

    let mut child = Command::new(bin)
        .current_dir(workspace.path())
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        // Isolated state dir (peer keys) — see the sibling spawn above; the
        // shared ~/.local/state default is a recurring CI peer-key flake.
        .env("XDG_STATE_HOME", workspace.path().join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush init");
    let init_resp = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("no init response within 45s");
    let init_v: Value = serde_json::from_str(init_resp.trim())
        .unwrap_or_else(|e| panic!("non-JSON init response {init_resp:?}: {e}"));
    assert!(
        init_v.get("result").is_some(),
        "init did not return a result (cannot exercise the post-init guard): {init_resp}"
    );

    writeln!(stdin, "{}", serde_json::to_string(&reconcile).unwrap()).expect("write reconcile");
    stdin.flush().expect("flush reconcile");
    let reconcile_resp = rx.recv_timeout(Duration::from_secs(20)).expect(
        "meta_gateway did not answer a post-init stdin RPC within 20s — the silent-hang regressed",
    );

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    let v: Value = serde_json::from_str(reconcile_resp.trim())
        .unwrap_or_else(|e| panic!("non-JSON reconcile response {reconcile_resp:?}: {e}"));
    let msg = v
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or("");
    assert!(
        msg.contains("rpc_gateway"),
        "post-init stdin RPC must fail loudly and point at rpc_gateway, got: {reconcile_resp}"
    );
}

/// Downstream ask K2 root cause on this binary: `meta_gateway` had no
/// tracing subscriber, so every WARN/ERROR in the process — runtime
/// failures, console internal-error logs, the schedule claim watchdog's
/// stall diagnosis — was silently dropped. Pin that the binary emits
/// tracing on stderr: with RUST_LOG=info the bootstrap path logs at least
/// one INFO line.
#[test]
fn meta_gateway_emits_tracing_on_stderr() {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": {
            "workspace_root": workspace.path().to_string_lossy(),
            "store_path": store.path().join("store").to_string_lossy(),
        },
    });

    let mut child = Command::new(bin)
        .current_dir(workspace.path())
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        .env("XDG_STATE_HOME", workspace.path().join("xdg-state"))
        .env("RUST_LOG", "info")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    // Drain stderr CONCURRENTLY from spawn. Leaving the pipe unread until
    // after init deadlocks under kernel pipe-buffer pressure: when the
    // machine-wide pipe pool is exhausted (macOS degrades fresh pipes to
    // 512-byte buffers; observed with ~1.5k pipes leaked by a co-located
    // agent), the gateway's ~576 bytes of bootstrap tracing overflow the
    // buffer and its 4th stderr write blocks BEFORE the init response is
    // printed — the test then times out on stdout with an almost-empty pipe.
    let stderr_pipe = child.stderr.take().expect("stderr");
    let stderr_drain = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        use std::io::Read;
        let mut reader = stderr_pipe;
        let _ = reader.read_to_end(&mut buffer);
        buffer
    });

    // Wait for the init response so bootstrap tracing has happened.
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let _init_response = rx
        .recv_timeout(Duration::from_mins(1))
        .expect("gateway responded to init");

    let _ = stdin;
    let _ = child.kill();
    let _ = child.wait().expect("gateway exit");
    let stderr_bytes = stderr_drain.join().expect("stderr drain thread");
    let stderr = String::from_utf8_lossy(&stderr_bytes);
    assert!(
        stderr.contains("INFO") || stderr.contains("WARN"),
        "meta_gateway must emit tracing on stderr (RUST_LOG=info); \
         got stderr: {stderr:?}"
    );
}

/// Doctrine default-on: a plain init (no identity_first param) boots the
/// gateway with the durable-identity substrate (continuity store + leases +
/// identity console surface) constructed from the existing store paths.
/// `identity_first: false` remains as a one-release opt-out (tested below).
#[test]
fn meta_gateway_bootstraps_identity_first_runtime() {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": {
            "workspace_root": workspace.path().to_string_lossy(),
            "store_path": store.path().join("store").to_string_lossy(),
            "persistent_sessions": true,
            // Turn-driven: a fresh AutonomousHost seat owes its kickoff turn,
            // which runs at its seat, a model request to the real provider.
            "identity_roster": [{
                "identity": "personal:alice",
                "profile": "alpha",
                "runtime_mode_override": "turn_driven",
            }],
        },
    });

    let mut child = Command::new(bin)
        .current_dir(workspace.path())
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        .env("XDG_STATE_HOME", workspace.path().join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(90))
        .expect("gateway responded to identity-first init");
    let _ = child.kill();
    let _ = child.wait();
    let response: Value = serde_json::from_str(line.trim()).expect("init response json");
    assert!(
        response.get("error").is_none(),
        "identity-first init must succeed: {response}"
    );
    assert!(
        response["result"]["http_base_url"].is_string(),
        "init response carries the http base url: {response}"
    );
    // The identity substrate is durable: the canonical continuity store
    // exists in the store dir (M2 spelling on a fresh dir; a legacy
    // `continuity.db` would keep being used where it lies instead).
    let continuity = store.path().join("store").join("continuity.sqlite3");
    assert!(
        continuity.exists(),
        "identity-first boot must create {}",
        continuity.display()
    );
}

/// The one-release opt-out: `identity_first: false` boots the pure mob-plane
/// gateway — no continuity store is created.
#[test]
fn meta_gateway_identity_first_opt_out_skips_the_substrate() {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": {
            "workspace_root": workspace.path().to_string_lossy(),
            "store_path": store.path().join("store").to_string_lossy(),
            "identity_first": false,
        },
    });

    let mut child = Command::new(bin)
        .current_dir(workspace.path())
        .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
        .env("OPENAI_API_KEY", "sk-regression-test")
        .env("XDG_STATE_HOME", workspace.path().join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_mins(1))
        .expect("gateway responded to opt-out init");
    let _ = child.kill();
    let _ = child.wait();
    let response: Value = serde_json::from_str(line.trim()).expect("init response json");
    assert!(
        response.get("error").is_none(),
        "opt-out init must succeed: {response}"
    );
    for name in ["continuity.sqlite3", "continuity.db"] {
        let continuity = store.path().join("store").join(name);
        assert!(
            !continuity.exists(),
            "identity_first: false must not create {}",
            continuity.display()
        );
    }
}

/// Spawn the real binary, send one `meta/init` whose params are `extra`
/// plus a fresh workspace and store, and return the first stdout line as
/// JSON (a `result` or an `error`).
fn init_once(extra: Value, timeout: Duration) -> Value {
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");
    init_once_in(workspace.path(), store.path(), extra, timeout)
}

/// [`init_once`] against caller-owned directories, so a test can inspect what
/// the boot left (or did not leave) on disk. `store_path` is `<store>/store`.
fn init_once_in(workspace: &Path, store: &Path, extra: Value, timeout: Duration) -> Value {
    init_at(workspace, &store.join("store"), extra, timeout)
}

/// [`init_once_in`] with the `store_path` given exactly.
fn init_at(workspace: &Path, store_path: &Path, extra: Value, timeout: Duration) -> Value {
    init_child(
        workspace,
        store_path,
        extra,
        timeout,
        ProviderKeys::SuiteDummies,
    )
}

/// [`init_at`] with no provider key in the gateway's environment at all.
fn keyless_init_at(workspace: &Path, store_path: &Path, extra: Value, timeout: Duration) -> Value {
    init_child(workspace, store_path, extra, timeout, ProviderKeys::Removed)
}

/// Which provider key variables the gateway an init helper starts sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderKeys {
    /// The suite's two dummy secrets: a client that is created at bootstrap
    /// and never called finds a secret present.
    SuiteDummies,
    /// None: every provider key variable is removed, so nothing can call a
    /// provider and a start that needs a secret says so.
    Removed,
}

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

/// One `meta/init` to a fresh `meta_gateway` process whose environment
/// carries `keys`; the first stdout line as JSON. The gateway home is the
/// workspace's own (`<workspace>/xdg-state`).
fn init_child(
    workspace: &Path,
    store_path: &Path,
    extra: Value,
    timeout: Duration,
    keys: ProviderKeys,
) -> Value {
    init_child_at_home(
        workspace,
        store_path,
        &workspace.join("xdg-state"),
        extra,
        timeout,
        keys,
    )
}

/// [`init_child`] with the gateway home (`XDG_STATE_HOME`) given, so that
/// starts from two workspaces can share one, as one operator's launches do.
fn init_child_at_home(
    workspace: &Path,
    store_path: &Path,
    home: &Path,
    extra: Value,
    timeout: Duration,
    keys: ProviderKeys,
) -> Value {
    let bin = env!("CARGO_BIN_EXE_meta_gateway");

    let mut params = match extra {
        Value::Object(map) => map,
        other => panic!("init params must be a JSON object, got {other}"),
    };
    params.insert("workspace_root".into(), json!(workspace.to_string_lossy()));
    params.insert("store_path".into(), json!(store_path.to_string_lossy()));
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": Value::Object(params),
    });

    let mut command = Command::new(bin);
    command
        .current_dir(workspace)
        .env("XDG_STATE_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match keys {
        ProviderKeys::SuiteDummies => {
            command
                .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
                .env("OPENAI_API_KEY", "sk-regression-test");
        }
        ProviderKeys::Removed => {
            for name in PROVIDER_KEY_VARIABLES {
                command.env_remove(name);
            }
        }
    }
    let mut child = command.spawn().expect("spawn meta_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(timeout)
        .expect("meta_gateway did not answer meta/init in time");
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    serde_json::from_str(line.trim())
        .unwrap_or_else(|e| panic!("non-JSON init response {:?}: {}", line, e))
}

/// A `[self_hosted.models]` alias whose server is not declared: parses, fails
/// meerkat's `Config::validate`, and must be refused at init by path on both
/// binaries instead of killing the first member build.
const DANGLING_HOST_CONFIG: &str =
    "[self_hosted.models.gemma-4-31b]\nserver = \"nowhere\"\nremote_model = \"gemma4:31b\"\n";

/// A non-loopback `http_listen` without `allow_remote` is refused at init,
/// before bootstrap: the reply is a `-32602` error ON THE REQUEST ID that
/// names the address and the acknowledgement, not a bootstrapped runtime
/// bound to every interface and not an "internal error" with a null id.
#[test]
fn meta_gateway_refuses_a_non_loopback_http_listen_without_allow_remote() {
    let response = init_once(
        json!({ "http_listen": "0.0.0.0:0" }),
        Duration::from_secs(45),
    );
    assert!(
        response.get("result").is_none(),
        "a wildcard bind must not succeed without allow_remote: {response}"
    );
    assert_eq!(response["id"], json!(1), "{response}");
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("0.0.0.0:0"), "{response}");
    assert!(message.contains("allow_remote"), "{response}");
}

/// `http_listen` makes a fixed port possible, so a port another process holds
/// is a realistic init failure. It must be answered before any bootstrap:
/// `-32603` on the request id naming the address, and nothing under the store
/// path (the identity substrate, session store and schedule executor lease
/// all live there and none may have been touched).
#[test]
fn meta_gateway_refuses_a_taken_fixed_port_at_init_without_bootstrapping() {
    let holder = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a loopback port");
    let taken = holder.local_addr().expect("held address");
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");

    let response = init_once_in(
        workspace.path(),
        store.path(),
        json!({ "http_listen": taken.to_string() }),
        Duration::from_secs(45),
    );

    assert!(
        response.get("result").is_none(),
        "a taken port must not produce a runtime: {response}"
    );
    assert_eq!(response["id"], json!(1), "{response}");
    assert_eq!(response["error"]["code"], json!(-32603), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains(&taken.to_string()), "{response}");
    assert!(message.contains("failed to bind"), "{response}");
    let store_dir = store.path().join("store");
    assert!(
        !store_dir.exists(),
        "a refused bind must not have bootstrapped anything under {}",
        store_dir.display()
    );
    drop(holder);
}

/// The host config is validated with meerkat's own rules at init: a dangling
/// server reference is `-32602` on the request id naming the file, on this
/// binary too.
#[test]
fn meta_gateway_refuses_a_host_config_that_does_not_validate_by_path() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = TempDir::new().expect("store tempdir");
    let config = workspace.path().join("dangling.toml");
    std::fs::write(&config, DANGLING_HOST_CONFIG).expect("write host config");

    let response = init_once_in(
        workspace.path(),
        store.path(),
        json!({ "meerkat_config_path": config.to_string_lossy() }),
        Duration::from_secs(45),
    );

    assert!(response.get("result").is_none(), "{response}");
    assert_eq!(response["id"], json!(1), "{response}");
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("meerkat_config_path"), "{response}");
    assert!(message.contains("dangling.toml"), "{response}");
    assert!(message.contains("references unknown server"), "{response}");
}

/// With the acknowledgement the wildcard bind succeeds. `http_base_url` is
/// the same-host loopback form with the kernel-assigned port (never `:0`),
/// and the advertised base rides beside it with its trailing slash dropped.
#[test]
fn meta_gateway_binds_a_non_loopback_http_listen_with_allow_remote() {
    let response = init_once(
        json!({
            "http_listen": "0.0.0.0:0",
            "allow_remote": true,
            "http_public_base_url": "https://mob.example.com/"
        }),
        Duration::from_secs(90),
    );
    assert!(
        response.get("error").is_none(),
        "an acknowledged wildcard bind must succeed: {response}"
    );
    let base = response["result"]["http_base_url"]
        .as_str()
        .unwrap_or_default();
    assert!(base.starts_with("http://127.0.0.1:"), "{response}");
    assert!(!base.ends_with(":0"), "{response}");
    assert_eq!(
        response["result"]["http_public_base_url"],
        json!("https://mob.example.com"),
        "{response}"
    );
}

const RPC_MOB_CONFIG: &str =
    "[mob]\nid = \"http-exposure-test\"\n\n[profiles.default]\nmodel = \"gpt-5.5\"\n";

/// The same two facts on the SDK gateway: spawn `rpc_gateway --persistent`,
/// send one `meta/init` carrying `runtime_options`, return the reply.
fn rpc_init_once(runtime_options: Value, timeout: Duration) -> Value {
    let workspace = TempDir::new().expect("workspace tempdir");
    rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG,
        json!({}),
        runtime_options,
        timeout,
    )
}

/// [`rpc_init_once`] with the mob definition text, extra TOP-LEVEL init
/// params (`top_level`, an object) and the workspace under the test's control.
fn rpc_init_in(
    workspace: &Path,
    mob_config: &str,
    top_level: Value,
    runtime_options: Value,
    timeout: Duration,
) -> Value {
    rpc_init_child(
        workspace,
        mob_config,
        top_level,
        runtime_options,
        timeout,
        ProviderKeys::SuiteDummies,
    )
}

/// [`rpc_init_in`] with the provider key variables the gateway sees given.
fn rpc_init_child(
    workspace: &Path,
    mob_config: &str,
    top_level: Value,
    runtime_options: Value,
    timeout: Duration,
    keys: ProviderKeys,
) -> Value {
    let bin = env!("CARGO_BIN_EXE_rpc_gateway");
    let mut params = match top_level {
        Value::Object(map) => map,
        other => panic!("top-level init params must be a JSON object, got {other}"),
    };
    params.insert("mob_config".into(), json!(mob_config));
    params.insert("runtime_options".into(), runtime_options);
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": Value::Object(params),
    });

    let mut command = Command::new(bin);
    command
        .arg("--persistent")
        .current_dir(workspace)
        .env("XDG_STATE_HOME", workspace.join("xdg-state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    match keys {
        ProviderKeys::SuiteDummies => {
            command
                .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
                .env("OPENAI_API_KEY", "sk-regression-test");
        }
        ProviderKeys::Removed => {
            for name in PROVIDER_KEY_VARIABLES {
                command.env_remove(name);
            }
        }
    }
    let mut child = command.spawn().expect("spawn rpc_gateway");

    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).expect("write init");
    stdin.flush().expect("flush");

    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(timeout)
        .expect("rpc_gateway did not answer meta/init in time");
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    serde_json::from_str(line.trim())
        .unwrap_or_else(|e| panic!("non-JSON init response {:?}: {}", line, e))
}

/// `rpc_gateway`: a port another process holds is refused at init, before
/// any bootstrap: `-32603` on the request id naming the address, and the
/// declared `persistent_state` directory was never created (the session
/// store, identity substrate and schedule executor lease all live there).
#[test]
fn rpc_gateway_refuses_a_taken_fixed_port_at_init_without_bootstrapping() {
    let holder = std::net::TcpListener::bind("127.0.0.1:0").expect("hold a loopback port");
    let taken = holder.local_addr().expect("held address");
    let workspace = TempDir::new().expect("workspace tempdir");
    let state = workspace.path().join("state");

    let response = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG,
        json!({ "persistent_state": state.to_string_lossy() }),
        json!({ "http_listen": taken.to_string() }),
        Duration::from_secs(45),
    );

    assert!(
        response.get("result").is_none(),
        "a taken port must not produce a runtime: {response}"
    );
    assert_eq!(response["id"], json!(1), "{response}");
    assert_eq!(response["error"]["code"], json!(-32603), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains(&taken.to_string()), "{response}");
    assert!(message.contains("failed to bind"), "{response}");
    assert!(
        !state.exists(),
        "a refused bind must not have bootstrapped anything under {}",
        state.display()
    );
    drop(holder);
}

/// `RPC_MOB_CONFIG` with the default profile's model pin moved: a composition
/// change an operator could make between restarts.
const RPC_MOB_CONFIG_REPINNED: &str =
    "[mob]\nid = \"http-exposure-test\"\n\n[profiles.default]\nmodel = \"gpt-5.4\"\n";

/// The data of a composition provenance refusal, after asserting the reply is
/// that refusal on the request id: code `-32019`, not the generic `-32603`.
fn composition_refusal(response: &Value) -> &Value {
    assert!(
        response.get("result").is_none(),
        "a refused composition must not produce a runtime: {response}"
    );
    assert_eq!(response["id"], json!(1), "{response}");
    assert_eq!(
        response["error"]["code"],
        json!(meerkat_meta::COMPOSITION_PROVENANCE_CODE),
        "{response}"
    );
    assert_eq!(meerkat_meta::COMPOSITION_PROVENANCE_CODE, -32019);
    &response["error"]["data"]
}

/// `rpc_gateway`: a composition provenance refusal at init is its own typed
/// code with the refusal as data, so an SDK can show the diverged fields
/// without parsing the message. A persistent state is created, then booted
/// with a moved model pin: authoritatively (refused as `divergent`) and as a
/// candidate (refused as `candidate_divergent`).
#[test]
fn rpc_gateway_refuses_a_diverged_composition_with_a_typed_code_and_its_fields() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let state = workspace.path().join("state");
    let top_level = json!({ "persistent_state": state.to_string_lossy() });

    let created = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG,
        top_level.clone(),
        json!({}),
        Duration::from_secs(90),
    );
    assert!(
        created.get("result").is_some(),
        "the first boot creates: {created}"
    );

    let authoritative = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG_REPINNED,
        top_level.clone(),
        json!({}),
        Duration::from_secs(45),
    );
    let data = composition_refusal(&authoritative);
    assert_eq!(data["kind"], json!("divergent"), "{authoritative}");
    let fields = data["fields"].as_array().expect("fields is a list");
    assert!(
        fields.iter().any(|field| field
            .as_str()
            .is_some_and(|f| f.starts_with("profiles.default"))),
        "the diverged field paths: {authoritative}"
    );
    assert!(data["manifest"].is_string(), "{authoritative}");
    assert!(
        authoritative["error"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("Runtime bootstrap failed: ")),
        "the message is unchanged: {authoritative}"
    );

    let candidate = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG_REPINNED,
        top_level,
        json!({ "mob_composition": { "authority": "candidate" } }),
        Duration::from_secs(45),
    );
    let data = composition_refusal(&candidate);
    assert_eq!(data["kind"], json!("candidate_divergent"), "{candidate}");
    let fields = data["fields"].as_array().expect("fields is a list");
    assert!(
        fields.iter().any(|field| field
            .as_str()
            .is_some_and(|f| f.starts_with("profiles.default"))),
        "the diverged field paths: {candidate}"
    );
}

/// Write `workspace`'s `config/mob.toml`.
fn write_mob_toml(workspace: &Path, text: &str) {
    let config = workspace.join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(config.join("mob.toml"), text).expect("mob.toml");
}

/// The mob of the keyless rows' `config/mob.toml`.
const KEYLESS_MOB_ID: &str = "init-refusal-test";

/// The model of that mob's one profile: a self-hosted alias the host config
/// of [`write_keyless_host_config`] defines, so the mob needs no provider
/// key.
const KEYLESS_MODEL: &str = "init-refusal-test-model";

/// A `config/mob.toml` that needs no provider key: the mob
/// [`KEYLESS_MOB_ID`] with one turn-driven profile on [`KEYLESS_MODEL`].
/// `mob_keys` is appended to the `[mob]` table and `peer_description` is the
/// profile's (the field the composition rows move between two starts).
fn keyless_mob_toml(mob_keys: &str, peer_description: &str) -> String {
    format!(
        "[mob]\nid = \"{KEYLESS_MOB_ID}\"\n{mob_keys}\n[profiles.default]\n\
         model = \"{KEYLESS_MODEL}\"\nprovider = \"self_hosted\"\n\
         runtime_mode = \"turn_driven\"\npeer_description = \"{peer_description}\"\n"
    )
}

/// Write the host config [`keyless_mob_toml`] needs to
/// `<workspace>/host-config.toml` and return its path (the
/// `meerkat_config_path` of the start). The self-hosted server's address is
/// a closed loopback port: the profile is turn-driven and no row sends a
/// turn, so nothing dials it.
fn write_keyless_host_config(workspace: &Path) -> std::path::PathBuf {
    let mut host = format!(
        "[self_hosted]\ndefault_model = \"{KEYLESS_MODEL}\"\n\n[self_hosted.servers.loop]\n\
         base_url = \"http://127.0.0.1:9\"\n\n[self_hosted.models.\"{KEYLESS_MODEL}\"]\n\
         server = \"loop\"\nremote_model = \"{KEYLESS_MODEL}\"\n\
         display_name = \"Init refusal test model\"\nfamily = \"{KEYLESS_MODEL}\"\n"
    );
    for realm in ["global".to_string(), format!("mob.{KEYLESS_MOB_ID}")] {
        host.push_str(&format!(
            "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
             [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
             backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
             provider = \"self_hosted\"\nauth_method = \"none\"\n\
             source = {{ kind = \"platform_default\" }}\n\n\
             [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
             auth_profile = \"loop\"\ndefault_model = \"{KEYLESS_MODEL}\"\n\
             provider_default = true\n"
        ));
    }
    let host_config = workspace.join("host-config.toml");
    std::fs::write(&host_config, host).expect("host config");
    host_config
}

/// The composition manifest of the state directory a persistent
/// `meta_gateway` keeps at `store_path`: the file beside its mob event log.
fn composition_manifest(store_path: &Path) -> std::path::PathBuf {
    let layout = meerkat_meta::storage_layout::MetaStorageLayout::standalone_from_store_path(
        store_path,
        store_path.join("no-gateway-home"),
    );
    meerkat_meta::mob_composition_manifest::manifest_path(&layout.event_log_db())
}

/// A keyless start of the built-in default mob that got past the bootstrap
/// (so past the composition judgement): not a composition refusal, and
/// stopped where the fallback `alpha` member's client needs a provider
/// secret. It is what a keyless start can show of a default mob that is
/// served; with a secret present the same start answers with a runtime.
fn assert_stopped_for_the_missing_secret(answer: &Value) {
    assert!(
        answer.get("result").is_none(),
        "a keyless default mob cannot build its alpha member: {answer}"
    );
    assert_ne!(
        answer["error"]["code"],
        json!(meerkat_meta::COMPOSITION_PROVENANCE_CODE),
        "the start must be past the composition judgement: {answer}"
    );
    let message = answer["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("failed to spawn fallback alpha meerkat")
            && message.contains("kind=missing_secret"),
        "the start must stop at the alpha member's missing secret: {answer}"
    );
}

/// Create the built-in default mob's persistent state at `store_path` from
/// `workspace`; the mob id the state directory records (its composition
/// manifest's `definition.id`).
///
/// With the suite's dummy secrets the start answers with a runtime of that
/// id. Without any key the bootstrap still creates the mob and records it,
/// and the start then stops at the fallback `alpha` member
/// ([`assert_stopped_for_the_missing_secret`]).
fn create_default_mob(workspace: &Path, store_path: &Path, keys: ProviderKeys) -> String {
    create_default_mob_at_home(workspace, store_path, &workspace.join("xdg-state"), keys)
}

/// [`create_default_mob`] with the gateway home given.
fn create_default_mob_at_home(
    workspace: &Path,
    store_path: &Path,
    home: &Path,
    keys: ProviderKeys,
) -> String {
    let started = init_child_at_home(
        workspace,
        store_path,
        home,
        json!({ "persistent_sessions": true }),
        Duration::from_secs(90),
        keys,
    );
    let manifest = composition_manifest(store_path);
    let bytes = std::fs::read(&manifest).unwrap_or_else(|error| {
        panic!(
            "the creating start records {}: {error}; it answered {started}",
            manifest.display()
        )
    });
    let recorded: Value = serde_json::from_slice(&bytes).expect("the manifest is JSON");
    let id = recorded["definition"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the manifest records the mob id: {recorded}"))
        .to_owned();
    match keys {
        ProviderKeys::SuiteDummies => {
            assert!(started.get("error").is_none(), "{started}");
            assert_eq!(started["result"]["runtime_id"], json!(id), "{started}");
        }
        ProviderKeys::Removed => assert_stopped_for_the_missing_secret(&started),
    }
    id
}

/// `meta_gateway`: a composition provenance refusal at init answers as
/// `rpc_gateway`'s does: on the request id, with code `-32019`, the refusal
/// as data and its reason in the message, not as `-32603` on a null id whose
/// message is the outer "failed to bootstrap local runtime" alone. A
/// persistent state is created from a `config/mob.toml`, then started with
/// the profile's `peer_description` moved. Keyless.
#[test]
fn meta_gateway_refuses_a_diverged_composition_with_a_typed_code_and_its_fields() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = workspace.path().join("store");
    let params = json!({
        "persistent_sessions": true,
        "meerkat_config_path": write_keyless_host_config(workspace.path()),
    });
    write_mob_toml(workspace.path(), &keyless_mob_toml("", "first"));
    let created = keyless_init_at(
        workspace.path(),
        &store,
        params.clone(),
        Duration::from_secs(90),
    );
    assert!(
        created.get("error").is_none() && created["result"]["http_base_url"].is_string(),
        "the first start creates: {created}"
    );

    write_mob_toml(workspace.path(), &keyless_mob_toml("", "second"));
    let refused = keyless_init_at(workspace.path(), &store, params, Duration::from_secs(45));
    let data = composition_refusal(&refused);
    assert_eq!(data["kind"], json!("divergent"), "{refused}");
    let fields = data["fields"].as_array().expect("fields is a list");
    assert!(
        fields.iter().any(|field| field
            .as_str()
            .is_some_and(|f| f.starts_with("profiles.default"))),
        "the diverged field paths: {refused}"
    );
    assert!(data["manifest"].is_string(), "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("Runtime bootstrap failed: failed to bootstrap mob runtime: ")
            && message.contains("diverges from the canonical definition"),
        "the message is the stdio gateway's, with the reason: {refused}"
    );
}

/// `meta_gateway`: a state directory that holds a mob and no composition
/// manifest is not adopted by a launch that supplies another mob. The
/// built-in default mob is created from one workspace, its manifest is
/// removed, and a second workspace (whose own default carries another id)
/// starts on the same state directory: refused typed, in `id`, on the
/// request id. Keyless: the refusal comes before any member is built.
#[test]
fn meta_gateway_refuses_another_default_mob_without_a_manifest_typed() {
    let first_workspace = TempDir::new().expect("first workspace tempdir");
    let second_workspace = TempDir::new().expect("second workspace tempdir");
    let state = TempDir::new().expect("state tempdir");
    let store = state.path().join("store");
    create_default_mob(first_workspace.path(), &store, ProviderKeys::Removed);
    let manifest = composition_manifest(&store);
    std::fs::remove_file(&manifest)
        .unwrap_or_else(|error| panic!("remove {}: {error}", manifest.display()));

    let refused = keyless_init_at(
        second_workspace.path(),
        &store,
        json!({ "persistent_sessions": true }),
        Duration::from_secs(45),
    );
    let data = composition_refusal(&refused);
    assert_eq!(data["kind"], json!("divergent"), "{refused}");
    assert_eq!(data["fields"], json!(["id"]), "{refused}");
}

/// `meta_gateway`: a composition manifest that is not a manifest refuses the
/// start typed as `malformed`, naming the file: the state directory's mob is
/// not served on a record that cannot be read, and the refusal is not
/// reported as a divergence. On the built-in default mob, from the workspace
/// that created it. Keyless.
#[test]
fn meta_gateway_refuses_a_malformed_manifest_typed() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let state = TempDir::new().expect("state tempdir");
    let store = state.path().join("store");
    create_default_mob(workspace.path(), &store, ProviderKeys::Removed);
    let manifest = composition_manifest(&store);
    std::fs::write(&manifest, b"not a manifest").expect("overwrite the manifest");

    let refused = keyless_init_at(
        workspace.path(),
        &store,
        json!({ "persistent_sessions": true }),
        Duration::from_secs(45),
    );
    let data = composition_refusal(&refused);
    assert_eq!(data["kind"], json!("malformed"), "{refused}");
    assert_eq!(
        data["manifest"],
        json!(manifest.to_string_lossy()),
        "{refused}"
    );
}

/// `meta_gateway`: a bootstrap failure that is not a composition refusal
/// keeps `-32603`, and answers on the request id with its reason in the
/// message. The `config/mob.toml` names an orchestrator profile it does not
/// define, which the mob build refuses. Keyless.
#[test]
fn meta_gateway_answers_an_untyped_bootstrap_failure_on_the_request_id_with_its_reason() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let state = TempDir::new().expect("state tempdir");
    write_mob_toml(
        workspace.path(),
        &keyless_mob_toml("orchestrator = \"nobody\"\n", "first"),
    );
    let failed = keyless_init_at(
        workspace.path(),
        &state.path().join("store"),
        json!({ "meerkat_config_path": write_keyless_host_config(workspace.path()) }),
        Duration::from_secs(45),
    );
    assert!(
        failed.get("result").is_none(),
        "a failed bootstrap must not produce a runtime: {failed}"
    );
    assert_eq!(failed["id"], json!(1), "{failed}");
    assert_eq!(failed["error"]["code"], json!(-32603), "{failed}");
    assert!(failed["error"].get("data").is_none(), "{failed}");
    let message = failed["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.starts_with("Runtime bootstrap failed: ") && message.contains("nobody"),
        "the message carries the reason: {failed}"
    );
}

/// The composition manifest of `store_path`'s state directory, as JSON.
fn read_composition_manifest(store_path: &Path) -> Value {
    let manifest = composition_manifest(store_path);
    let bytes = std::fs::read(&manifest)
        .unwrap_or_else(|error| panic!("read {}: {error}", manifest.display()));
    serde_json::from_slice(&bytes).expect("the manifest is JSON")
}

/// The mob id `store_path`'s state directory records.
fn recorded_mob_id(store_path: &Path) -> String {
    let recorded = read_composition_manifest(store_path);
    recorded["definition"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the manifest records the mob id: {recorded}"))
        .to_owned()
}

/// One state directory and one gateway home, as one operator's launches
/// share them, for rows that start the gateway from more than one workspace.
struct SharedState {
    _root: TempDir,
    store: std::path::PathBuf,
    home: std::path::PathBuf,
}

impl SharedState {
    fn new() -> Self {
        let root = TempDir::new().expect("state tempdir");
        let store = root.path().join("store");
        let home = root.path().join("xdg-state");
        Self {
            _root: root,
            store,
            home,
        }
    }

    /// A persistent start from `workspace` on this state directory, on
    /// whatever definition the workspace supplies (the built-in default mob
    /// when it holds no definition file).
    fn start(&self, workspace: &Path, keys: ProviderKeys) -> Value {
        init_child_at_home(
            workspace,
            &self.store,
            &self.home,
            json!({ "persistent_sessions": true }),
            Duration::from_secs(90),
            keys,
        )
    }
}

/// `answer` is a start that serves the mob `recorded_id` its state directory
/// records. With the suite's dummy secrets: a runtime of that id. Without
/// any key: the start is past the composition judgement and stops where the
/// default mob's alpha member needs a secret
/// ([`assert_stopped_for_the_missing_secret`]), which is as far as a keyless
/// start of the built-in default mob gets on a state directory of its own
/// too.
fn assert_serves_the_recorded_mob(answer: &Value, recorded_id: &str, keys: ProviderKeys) {
    match keys {
        ProviderKeys::SuiteDummies => {
            assert!(answer.get("error").is_none(), "{answer}");
            assert_eq!(
                answer["result"]["runtime_id"],
                json!(recorded_id),
                "{answer}"
            );
        }
        ProviderKeys::Removed => assert_stopped_for_the_missing_secret(answer),
    }
}

/// The built-in default mob's id does not depend on the launch once a state
/// directory holds the mob: created from one workspace, the state directory
/// is started from another (whose own derivation gives another id) and
/// serves the recorded mob, with no definition file and no step.
fn default_mob_takes_the_recorded_id(keys: ProviderKeys) {
    let first_workspace = TempDir::new().expect("first workspace tempdir");
    let second_workspace = TempDir::new().expect("second workspace tempdir");
    let state = SharedState::new();
    let recorded =
        create_default_mob_at_home(first_workspace.path(), &state.store, &state.home, keys);

    let again = state.start(second_workspace.path(), keys);
    assert_serves_the_recorded_mob(&again, &recorded, keys);
    assert_eq!(
        recorded_mob_id(&state.store),
        recorded,
        "the state directory still records its one mob"
    );
}

/// For CI (the suite's dummy secrets): the full answer, a runtime whose
/// `runtime_id` is the recorded id.
#[test]
fn meta_gateway_default_mob_takes_the_id_its_state_directory_records() {
    default_mob_takes_the_recorded_id(ProviderKeys::SuiteDummies);
}

/// The keyless twin: no provider key at all.
#[test]
fn meta_gateway_default_mob_takes_the_id_its_state_directory_records_keyless() {
    default_mob_takes_the_recorded_id(ProviderKeys::Removed);
}

/// The file of the runtime hosts a gateway has paired, beside its signing
/// key.
const TRUST_PAIRINGS_FILE: &str = "runtime-host-pairings.json";

/// A gateway's signing key file.
const TRUST_KEY_FILE: &str = "peer_key.ed25519";

/// The start of the stored key of every document that records a link to
/// another gateway, in a gateway's metadata store.
const TRUST_LINK_ROW_PREFIX: &str = "realm_document/cross_gateway_link/";

/// The local member and the two remote members of the links the row plants.
const TRUST_LINK_MEMBER: &str = "lead";
const TRUST_LINK_PEER_OF_A_LATER_FORM: &str = "another-mob/worker/later";
const TRUST_LINK_PEER_NOT_TEXT: &str = "another-mob/worker/not-text";

/// One of the two gateways, for the row that takes both over the same
/// state: how it is started, and where it keeps what the row plants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrustGateway {
    /// `rpc_gateway --persistent`: the key and the pairing file are in its
    /// state directory.
    Stdio,
    /// `meta_gateway` with persistent sessions: the key and the pairing
    /// file are in its gateway home.
    Http,
}

impl TrustGateway {
    /// The state directory under `root`: where the metadata store is.
    fn state_dir(self, root: &Path) -> std::path::PathBuf {
        root.join("state")
    }

    /// Where this gateway keeps its signing key and its file of paired
    /// runtime hosts, under `root`.
    fn trust_dir(self, root: &Path) -> std::path::PathBuf {
        match self {
            Self::Stdio => self.state_dir(root),
            Self::Http => root.join("xdg-state").join("meerkat-meta"),
        }
    }

    /// One persistent start over `root` with no provider key in the
    /// environment, on the keyless mob; the init answer. The gateway is
    /// killed once it has answered.
    fn start(self, root: &Path) -> Value {
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let host_config = write_keyless_host_config(&workspace);
        let mob = keyless_mob_toml("", "trust");
        match self {
            Self::Stdio => rpc_init_child(
                &workspace,
                &mob,
                json!({ "persistent_state": self.state_dir(root).to_string_lossy() }),
                json!({ "meerkat_config_path": host_config }),
                Duration::from_secs(90),
                ProviderKeys::Removed,
            ),
            Self::Http => {
                write_mob_toml(&workspace, &mob);
                init_child_at_home(
                    &workspace,
                    &self.state_dir(root),
                    &root.join("xdg-state"),
                    json!({ "persistent_sessions": true, "meerkat_config_path": host_config }),
                    Duration::from_secs(90),
                    ProviderKeys::Removed,
                )
            }
        }
    }
}

/// The bytes of a file of paired runtime hosts that holds one record this
/// build reads and one of a later form, whose health status is a word this
/// build does not know; with the later record's host key.
fn paired_hosts_with_a_record_of_a_later_form() -> (Vec<u8>, String) {
    let readable = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let later = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        readable,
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
            "last_health_status": "a_status_this_build_does_not_know",
        }),
    );
    (
        serde_json::to_vec_pretty(&json!({ "hosts": hosts })).expect("encode the pairing file"),
        later,
    )
}

/// The bytes of a file of paired runtime hosts as a later build would leave
/// it: its one record reads in this build and holds a member this build
/// does not know; with that record's host key.
fn paired_hosts_with_a_member_of_a_later_build() -> (Vec<u8>, String) {
    let host = meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64();
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        host.clone(),
        json!({
            "endpoint": "tcp://127.0.0.1:1",
            "host_label": "a host a later build paired",
            "paired_at_unix_secs": 1,
            "pairing_generation": 1,
            "a_member_of_a_later_form": { "anything": true },
        }),
    );
    (
        serde_json::to_vec_pretty(&json!({ "hosts": hosts })).expect("encode the pairing file"),
        host,
    )
}

/// The key of the document that records the link of [`TRUST_LINK_MEMBER`] of
/// the keyless mob to the member `peer_name` of another gateway, as a
/// gateway writes it.
fn trust_link_key(peer_name: &str) -> String {
    format!(
        "cross_gateway_link/{}:{KEYLESS_MOB_ID}/{}:{TRUST_LINK_MEMBER}/{peer_name}",
        KEYLESS_MOB_ID.len(),
        TRUST_LINK_MEMBER.len()
    )
}

/// Write two link documents into the metadata store under `state`, from
/// outside the gateway: one of a later form, which this build does not
/// decode, and one whose value is not text, which the store refuses to
/// read. The store must be one a launch left.
fn write_trust_link_documents(state: &Path) {
    let store = rusqlite::Connection::open(state.join("meta_metadata.sqlite3"))
        .expect("the metadata store the first start left");
    store
        .busy_timeout(Duration::from_secs(10))
        .expect("set a busy timeout");
    for (peer_name, value) in [
        (
            TRUST_LINK_PEER_OF_A_LATER_FORM,
            rusqlite::types::Value::Text(
                json!({ "v": 2, "a_member_this_build_does_not_know": true }).to_string(),
            ),
        ),
        (
            TRUST_LINK_PEER_NOT_TEXT,
            rusqlite::types::Value::Blob(vec![0xff, 0xfe]),
        ),
    ] {
        let written = store
            .execute(
                "INSERT INTO meta_metadata (mob_id, key, value) VALUES ('', ?1, ?2)",
                rusqlite::params![
                    format!("realm_document/{}", trust_link_key(peer_name)),
                    value
                ],
            )
            .expect("write the link document");
        assert_eq!(written, 1, "one document written");
    }
}

/// Every row under the link documents' prefix in the metadata store under
/// `state`, as SQLite stores it: the key's bytes and the value, in key
/// order.
fn trust_link_rows(state: &Path) -> Vec<(Vec<u8>, rusqlite::types::Value)> {
    let store =
        rusqlite::Connection::open(state.join("meta_metadata.sqlite3")).expect("metadata store");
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
            TRUST_LINK_ROW_PREFIX.len(),
            TRUST_LINK_ROW_PREFIX.as_bytes()
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .expect("read the link documents")
    .collect::<Result<Vec<_>, _>>()
    .expect("every row of a link document")
}

/// The kinds of the entries of an init answer's `missing_trust`, in the
/// answer's order; none when the answer carries no such member.
fn missing_trust_kinds(answer: &Value) -> Vec<String> {
    answer["result"]["missing_trust"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["kind"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// What an init answer says of the trust its start is missing, as text,
/// with the gateway's own trust directory written as a placeholder: what
/// the two gateways must answer alike.
fn missing_trust_report(answer: &Value, trust_dir: &Path) -> String {
    json!({
        "missing_trust": answer["result"].get("missing_trust"),
        "missing_trust_error": answer["result"].get("missing_trust_error"),
    })
    .to_string()
    .replace(&trust_dir.display().to_string(), "<trust directory>")
}

/// Both gateways say the same of the trust a start is missing. The stdio
/// gateway and `meta_gateway` are each taken over state prepared the same
/// way, and their init answers are compared with each gateway's own
/// directory written as a placeholder.
///
/// First start: the state is created, and nothing is reported. Then the
/// signing key is removed and two link documents are planted, one of a later
/// form and one the store refuses to read: the start mints a key and says
/// so, names the link it cannot read, and says that one link was not read.
/// Then a file of paired runtime hosts with a record of a later form is
/// written: the start names the file and that record, and the link as
/// before. Last, a pairing file whose one record reads and holds a member
/// this build does not know: the start names that record with the member's
/// name, and the link as before. The pairing files and the link documents
/// are left byte for byte.
#[test]
fn both_gateways_say_the_same_of_the_trust_a_start_is_missing() {
    let (pairings, later_host) = paired_hosts_with_a_record_of_a_later_form();
    let (kept_pairings, host_with_members) = paired_hosts_with_a_member_of_a_later_build();
    let mut reports = Vec::new();
    for gateway in [TrustGateway::Stdio, TrustGateway::Http] {
        let root = TempDir::new().expect("root tempdir");
        let trust_dir = gateway.trust_dir(root.path());
        let state_dir = gateway.state_dir(root.path());

        let created = gateway.start(root.path());
        assert!(
            created.get("error").is_none() && created["result"]["http_base_url"].is_string(),
            "{gateway:?}: the first start creates: {created}"
        );
        assert!(
            created["result"].get("missing_trust").is_none()
                && created["result"].get("missing_trust_error").is_none(),
            "{gateway:?}: a first start over empty directories is missing nothing: {created}"
        );

        let key = trust_dir.join(TRUST_KEY_FILE);
        let first_key = std::fs::read(&key).unwrap_or_else(|error| {
            panic!(
                "{gateway:?}: the first start left its signing key at {}: {error}",
                key.display()
            )
        });
        std::fs::remove_file(&key).expect("remove the signing key");
        write_trust_link_documents(&state_dir);
        let links = trust_link_rows(&state_dir);
        assert_eq!(links.len(), 2, "{gateway:?}: the two documents: {links:?}");

        let minted = gateway.start(root.path());
        assert_eq!(
            missing_trust_kinds(&minted),
            [
                "gateway_key_minted_over_existing_state",
                "cross_gateway_link_unreadable"
            ],
            "{gateway:?}: the start says that it minted its key over a directory in use and \
             names the link it cannot read: {minted}"
        );
        let entries = &minted["result"]["missing_trust"];
        assert_eq!(
            entries[0]["path"],
            json!(key.display().to_string()),
            "{gateway:?}: {minted}"
        );
        assert_eq!(
            entries[1]["key"],
            json!(trust_link_key(TRUST_LINK_PEER_OF_A_LATER_FORM)),
            "{gateway:?}: {minted}"
        );
        assert_eq!(
            entries[1]["mob_id"],
            json!(KEYLESS_MOB_ID),
            "{gateway:?}: {minted}"
        );
        assert_eq!(
            entries[1]["member"],
            json!(TRUST_LINK_MEMBER),
            "{gateway:?}: {minted}"
        );
        assert_eq!(
            entries[1]["peer_name"],
            json!(TRUST_LINK_PEER_OF_A_LATER_FORM),
            "{gateway:?}: {minted}"
        );
        assert!(
            minted["result"]["missing_trust_error"]
                .as_str()
                .is_some_and(|text| text.contains("could not be read: 1")),
            "{gateway:?}: the start says that one link document was not read: {minted}"
        );
        assert_ne!(
            std::fs::read(&key).expect("the start minted a key"),
            first_key,
            "{gateway:?}: the key is a new one"
        );

        let file = trust_dir.join(TRUST_PAIRINGS_FILE);
        std::fs::write(&file, &pairings).expect("write the pairing file");
        let unpaired = gateway.start(root.path());
        assert_eq!(
            missing_trust_kinds(&unpaired),
            [
                "runtime_host_pairings_unreadable",
                "runtime_host_pairing_unreadable",
                "cross_gateway_link_unreadable"
            ],
            "{gateway:?}: the start names the pairing file, its one record and the link, and no \
             key, which the start before it minted: {unpaired}"
        );
        let entries = &unpaired["result"]["missing_trust"];
        assert_eq!(
            entries[0]["path"],
            json!(file.display().to_string()),
            "{gateway:?}: {unpaired}"
        );
        assert_eq!(
            entries[1]["host_key"],
            json!(later_host),
            "{gateway:?}: {unpaired}"
        );
        assert_eq!(
            std::fs::read(&file).expect("the pairing file"),
            pairings,
            "{gateway:?}: the start left the pairing file byte for byte"
        );
        assert_eq!(
            trust_link_rows(&state_dir),
            links,
            "{gateway:?}: the starts left the link documents byte for byte"
        );

        std::fs::write(&file, &kept_pairings).expect("write the pairing file a later build left");
        let kept = gateway.start(root.path());
        assert_eq!(
            missing_trust_kinds(&kept),
            [
                "runtime_host_pairing_members_unknown",
                "cross_gateway_link_unreadable"
            ],
            "{gateway:?}: the start names the record that holds a member this build does not \
             know, and the link as before: {kept}"
        );
        let entries = &kept["result"]["missing_trust"];
        assert_eq!(
            entries[0]["host_key"],
            json!(host_with_members),
            "{gateway:?}: {kept}"
        );
        assert_eq!(
            entries[0]["members"],
            json!(["a_member_of_a_later_form"]),
            "{gateway:?}: {kept}"
        );
        assert_eq!(
            std::fs::read(&file).expect("the pairing file"),
            kept_pairings,
            "{gateway:?}: the start left the pairing file a later build wrote byte for byte"
        );
        reports.push((
            missing_trust_report(&minted, &trust_dir),
            missing_trust_report(&unpaired, &trust_dir),
            missing_trust_report(&kept, &trust_dir),
        ));
    }
    assert_eq!(
        reports[0].0, reports[1].0,
        "after a minted key the two gateways answer alike (the stdio gateway's first)"
    );
    assert_eq!(
        reports[0].1, reports[1].1,
        "over a pairing file with a record of a later form the two gateways answer alike"
    );
    assert_eq!(
        reports[0].2, reports[1].2,
        "over a pairing file with a member of a later build the two gateways answer alike"
    );
}

/// `meta_gateway` counts the trust its start is missing in its health
/// summary and warns of it at ready, as the stdio gateway does. Its start
/// mints a key over a state directory in use and meets one link it cannot
/// read and one its store refuses to read; the gateway is kept alive. Its
/// `/healthz` JSON summary counts the two entries, names neither, and keeps
/// its `status`; the plain answer stays `ok`. Its stderr, with no log
/// filter set, carries one warning with each kind and its count and nothing
/// of a path or a name, and one warning for the read its store refused.
#[test]
fn meta_gateway_counts_the_missing_trust_in_its_health_summary_and_warns_at_ready() {
    let gateway = TrustGateway::Http;
    let root = TempDir::new().expect("root tempdir");
    let trust_dir = gateway.trust_dir(root.path());
    let state_dir = gateway.state_dir(root.path());
    let created = gateway.start(root.path());
    assert!(
        created.get("error").is_none() && created["result"]["http_base_url"].is_string(),
        "the first start creates: {created}"
    );
    std::fs::remove_file(trust_dir.join(TRUST_KEY_FILE)).expect("remove the signing key");
    write_trust_link_documents(&state_dir);

    let workspace = root.path().join("workspace");
    let host_config = write_keyless_host_config(&workspace);
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/init",
        "params": {
            "workspace_root": workspace.to_string_lossy(),
            "store_path": state_dir.to_string_lossy(),
            "persistent_sessions": true,
            "meerkat_config_path": host_config,
        },
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
    command
        .current_dir(&workspace)
        .env("XDG_STATE_HOME", root.path().join("xdg-state"))
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in PROVIDER_KEY_VARIABLES {
        command.env_remove(name);
    }
    let mut child = command.spawn().expect("spawn meta_gateway");
    let mut stdin = child.stdin.take().expect("stdin");
    writeln!(stdin, "{init}").expect("write init");
    stdin.flush().expect("flush");
    let stderr_pipe = child.stderr.take().expect("stderr");
    let stderr_drain = std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buffer = Vec::new();
        let mut reader = stderr_pipe;
        let _ = reader.read_to_end(&mut buffer);
        buffer
    });
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(Duration::from_secs(90))
        .expect("meta_gateway did not answer meta/init in time");
    let answer: Value = serde_json::from_str(line.trim()).expect("the init answer is JSON");
    let base = answer["result"]["http_base_url"]
        .as_str()
        .unwrap_or_else(|| panic!("an HTTP base URL: {answer}"))
        .to_string();
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("HTTP client");
    let health: Value = client
        .get(format!("{base}/healthz"))
        .header("accept", "application/json")
        .send()
        .expect("the health summary")
        .error_for_status()
        .expect("the health summary's status")
        .json()
        .expect("the health summary is JSON");
    let plain = client
        .get(format!("{base}/healthz"))
        .send()
        .expect("the liveness answer")
        .text()
        .expect("the liveness answer's text");
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let stderr = String::from_utf8_lossy(&stderr_drain.join().expect("stderr drain")).to_string();
    let of_entries: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("the start found trust it is missing"))
        .collect();
    let of_a_refused_read: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("link documents could not be read at ready"))
        .collect();

    assert_eq!(
        missing_trust_kinds(&answer),
        [
            "gateway_key_minted_over_existing_state",
            "cross_gateway_link_unreadable"
        ],
        "the init answer names the minted key and the link: {answer}"
    );
    assert_eq!(
        health["missing_trust_count"], 2,
        "the health summary counts the two entries: {health}"
    );
    assert_eq!(
        health["status"], "ok",
        "the summary's status is not changed for it: {health}"
    );
    assert!(
        !health.to_string().contains(TRUST_LINK_PEER_OF_A_LATER_FORM)
            && !health.to_string().contains(TRUST_KEY_FILE)
            && health.get("missing_trust").is_none(),
        "the health summary names nothing: {health}"
    );
    assert_eq!(plain, "ok", "the plain liveness answer");
    assert_eq!(
        of_entries.len(),
        1,
        "one warning of entries on meta_gateway's stderr: {of_entries:?}"
    );
    assert!(
        of_entries[0].contains("gateway_key_minted_over_existing_state=1")
            && of_entries[0].contains("cross_gateway_link_unreadable=1")
            && !of_entries[0].contains(TRUST_LINK_PEER_OF_A_LATER_FORM)
            && !of_entries[0].contains(TRUST_KEY_FILE),
        "the warning carries kinds and counts only: {of_entries:?}"
    );
    assert_eq!(
        of_a_refused_read.len(),
        1,
        "one warning of the read the store refused: {of_a_refused_read:?}"
    );
}

/// The keys of a composition manifest as the released gateways write it
/// (0.9.15 and 0.9.16 alike), sorted.
const RELEASED_MANIFEST_KEYS: [&str; 5] = [
    "created_by_authority",
    "created_by_meta",
    "definition",
    "legacy_synthesized_profile_normalization",
    "manifest_version",
];

/// An id of the form the released gateways gave the built-in default mob
/// (`tux-` and eight hex digits of the launch's fingerprint), which no
/// derivation of this build computes for the rows' launches.
const EARLIER_RELEASE_MOB_ID: &str = "tux-0915f1d0";

/// A state directory that holds the built-in default mob as an earlier
/// release recorded it: its manifest and mob event log carry the default
/// definition under [`EARLIER_RELEASE_MOB_ID`], and the manifest names
/// `created_by_meta` as its creator. Written by this test through the
/// gateway itself: the default definition is taken from a scratch state
/// directory's manifest, given that id, and started once as
/// `<workspace>/definition.json`, which is then removed. `workspace` is left
/// without a definition file.
fn state_recorded_by_an_earlier_release(
    workspace: &Path,
    state: &SharedState,
    created_by_meta: &str,
    keys: ProviderKeys,
) {
    let scratch_workspace = TempDir::new().expect("scratch workspace tempdir");
    let scratch = SharedState::new();
    create_default_mob_at_home(
        scratch_workspace.path(),
        &scratch.store,
        &scratch.home,
        keys,
    );
    let mut definition = read_composition_manifest(&scratch.store)["definition"].clone();
    definition["id"] = json!(EARLIER_RELEASE_MOB_ID);

    let definition_json = workspace.join("definition.json");
    std::fs::write(&definition_json, definition.to_string()).expect("definition.json");
    let created = state.start(workspace, keys);
    assert!(created.get("error").is_none(), "{created}");
    assert_eq!(
        created["result"]["runtime_id"],
        json!(EARLIER_RELEASE_MOB_ID),
        "the fixture's creating start: {created}"
    );
    std::fs::remove_file(&definition_json).expect("remove definition.json");

    let mut recorded = read_composition_manifest(&state.store);
    let mut keys_written: Vec<&str> = recorded
        .as_object()
        .expect("the manifest is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys_written.sort_unstable();
    assert_eq!(
        keys_written, RELEASED_MANIFEST_KEYS,
        "the manifest has the released shape"
    );
    recorded["created_by_meta"] = json!(created_by_meta);
    std::fs::write(
        composition_manifest(&state.store),
        serde_json::to_vec_pretty(&recorded).expect("manifest bytes"),
    )
    .expect("write the manifest");
}

/// A start on the built-in default mob takes over a state directory an
/// earlier release recorded, without a step: for 0.9.15 and for 0.9.16, the
/// start with no definition file serves the mob under the id that release
/// gave it.
fn default_mob_starts_on_state_recorded_by_an_earlier_release(keys: ProviderKeys) {
    for created_by_meta in ["0.9.15", "0.9.16"] {
        let workspace = TempDir::new().expect("workspace tempdir");
        let state = SharedState::new();
        state_recorded_by_an_earlier_release(workspace.path(), &state, created_by_meta, keys);

        let started = state.start(workspace.path(), keys);
        assert_serves_the_recorded_mob(&started, EARLIER_RELEASE_MOB_ID, keys);
        assert_eq!(
            recorded_mob_id(&state.store),
            EARLIER_RELEASE_MOB_ID,
            "state recorded by {created_by_meta} keeps its mob"
        );
    }
}

/// For CI (the suite's dummy secrets): the full answer.
#[test]
fn meta_gateway_default_mob_starts_on_state_recorded_by_an_earlier_release() {
    default_mob_starts_on_state_recorded_by_an_earlier_release(ProviderKeys::SuiteDummies);
}

/// The keyless twin: no provider key at all.
#[test]
fn meta_gateway_default_mob_starts_on_state_recorded_by_an_earlier_release_keyless() {
    default_mob_starts_on_state_recorded_by_an_earlier_release(ProviderKeys::Removed);
}

/// The built-in default mob's state directory, and a second workspace that
/// was given the 0.9.16 upgrade step: the manifest's `definition` copied to
/// `<workspace>/definition.json`. The recorded id and that file's path.
fn default_mob_with_the_definition_json_step(
    first_workspace: &Path,
    second_workspace: &Path,
    state: &SharedState,
    keys: ProviderKeys,
) -> (String, std::path::PathBuf) {
    let recorded = create_default_mob_at_home(first_workspace, &state.store, &state.home, keys);
    let definition = read_composition_manifest(&state.store)["definition"].clone();
    let definition_json = second_workspace.join("definition.json");
    std::fs::write(&definition_json, definition.to_string()).expect("definition.json");
    (recorded, definition_json)
}

/// The 0.9.16 upgrade step keeps working: a workspace given the manifest's
/// `definition` as `definition.json` starts on the state directory and
/// serves the recorded mob. Keyless, with the full answer: a start on a
/// definition file builds no default member.
#[test]
fn meta_gateway_keeps_starting_on_a_definition_json_copied_from_the_manifest() {
    let first_workspace = TempDir::new().expect("first workspace tempdir");
    let second_workspace = TempDir::new().expect("second workspace tempdir");
    let state = SharedState::new();
    let (recorded, _definition_json) = default_mob_with_the_definition_json_step(
        first_workspace.path(),
        second_workspace.path(),
        &state,
        ProviderKeys::Removed,
    );

    let started = state.start(second_workspace.path(), ProviderKeys::Removed);
    assert!(started.get("error").is_none(), "{started}");
    assert_eq!(
        started["result"]["runtime_id"],
        json!(recorded),
        "{started}"
    );
}

/// The 0.9.16 upgrade step is no longer needed: after a start on the copied
/// `definition.json`, the file is removed again and the same workspace
/// still starts on the state directory, on the built-in default, and serves
/// the recorded mob.
fn default_mob_starts_after_the_definition_json_is_removed(keys: ProviderKeys) {
    let first_workspace = TempDir::new().expect("first workspace tempdir");
    let second_workspace = TempDir::new().expect("second workspace tempdir");
    let state = SharedState::new();
    let (recorded, definition_json) = default_mob_with_the_definition_json_step(
        first_workspace.path(),
        second_workspace.path(),
        &state,
        keys,
    );
    let with_the_file = state.start(second_workspace.path(), keys);
    assert_eq!(
        with_the_file["result"]["runtime_id"],
        json!(recorded),
        "{with_the_file}"
    );
    std::fs::remove_file(&definition_json).expect("remove definition.json");

    let started = state.start(second_workspace.path(), keys);
    assert_serves_the_recorded_mob(&started, &recorded, keys);
}

/// For CI (the suite's dummy secrets): the full answer.
#[test]
fn meta_gateway_default_mob_starts_after_the_definition_json_is_removed() {
    default_mob_starts_after_the_definition_json_is_removed(ProviderKeys::SuiteDummies);
}

/// The keyless twin: no provider key at all.
#[test]
fn meta_gateway_default_mob_starts_after_the_definition_json_is_removed_keyless() {
    default_mob_starts_after_the_definition_json_is_removed(ProviderKeys::Removed);
}

/// `rpc_gateway`: the four exposure/config options live inside
/// `runtime_options` here; the top-level shape (meta_gateway's) is refused
/// with `-32602` naming their home, never bound to loopback in silence.
#[test]
fn rpc_gateway_refuses_top_level_exposure_options_by_naming_runtime_options() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let response = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG,
        json!({ "http_listen": "0.0.0.0:8080", "allow_remote": true }),
        json!({}),
        Duration::from_secs(45),
    );
    assert!(response.get("result").is_none(), "{response}");
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("runtime_options.http_listen"),
        "{response}"
    );
    assert!(
        message.contains("runtime_options.allow_remote"),
        "{response}"
    );
}

/// `rpc_gateway`: a `[self_hosted]` table in `mob_config` is refused at init
/// with `-32602` pointing at `meerkat_config_path`, not dropped by the
/// definition parser.
#[test]
fn rpc_gateway_refuses_host_config_tables_in_mob_config() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let mob_config = format!(
        "{RPC_MOB_CONFIG}\n[self_hosted.servers.local]\nbase_url = \"http://127.0.0.1:11434\"\n"
    );
    let response = rpc_init_in(
        workspace.path(),
        &mob_config,
        json!({}),
        json!({}),
        Duration::from_secs(45),
    );
    assert!(response.get("result").is_none(), "{response}");
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("[self_hosted]"), "{response}");
    assert!(message.contains("meerkat_config_path"), "{response}");
}

/// `rpc_gateway`: a host config that parses but fails meerkat's own
/// `Config::validate` (dangling server reference) is `-32602` at init naming
/// the option and the file, the fail-late class the ingress exists to remove.
#[test]
fn rpc_gateway_refuses_a_host_config_that_does_not_validate_by_path() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let config = workspace.path().join("dangling.toml");
    std::fs::write(&config, DANGLING_HOST_CONFIG).expect("write host config");
    let response = rpc_init_in(
        workspace.path(),
        RPC_MOB_CONFIG,
        json!({}),
        json!({ "meerkat_config_path": config.to_string_lossy() }),
        Duration::from_secs(45),
    );
    assert!(response.get("result").is_none(), "{response}");
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("runtime_options.meerkat_config_path"),
        "{response}"
    );
    assert!(message.contains("dangling.toml"), "{response}");
    assert!(message.contains("references unknown server"), "{response}");
}

/// `rpc_gateway`: a non-loopback `runtime_options.http_listen` with neither
/// enforced console auth nor `allow_remote` is a `-32602` init refusal that
/// names the address and the acknowledgement. `console_require_app_auth =
/// false` (the common local opt-out) does not open the gate either.
#[test]
fn rpc_gateway_refuses_a_non_loopback_http_listen_without_allow_remote() {
    let response = rpc_init_once(
        json!({ "http_listen": "0.0.0.0:0", "console_require_app_auth": false }),
        Duration::from_secs(45),
    );
    assert!(
        response.get("result").is_none(),
        "a wildcard bind must not succeed without allow_remote: {response}"
    );
    assert_eq!(response["error"]["code"], json!(-32602), "{response}");
    let message = response["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("0.0.0.0:0"), "{response}");
    assert!(message.contains("allow_remote"), "{response}");
}

/// `rpc_gateway`: with the acknowledgement the wildcard bind succeeds, the
/// reported `http_base_url` is the same-host loopback form with the real
/// port, and `http_public_base_url` echoes the declared base normalised.
#[test]
fn rpc_gateway_binds_a_non_loopback_http_listen_with_allow_remote() {
    let response = rpc_init_once(
        json!({
            "http_listen": "0.0.0.0:0",
            "allow_remote": true,
            "http_public_base_url": "https://mob.example.com/",
            "console_require_app_auth": false
        }),
        Duration::from_secs(90),
    );
    assert!(
        response.get("error").is_none(),
        "an acknowledged wildcard bind must succeed: {response}"
    );
    let base = response["result"]["http_base_url"]
        .as_str()
        .unwrap_or_default();
    assert!(base.starts_with("http://127.0.0.1:"), "{response}");
    assert!(!base.ends_with(":0"), "{response}");
    assert_eq!(
        response["result"]["http_public_base_url"],
        json!("https://mob.example.com"),
        "{response}"
    );
}

/// The default launch on both binaries is byte-for-byte what every earlier
/// release reported: a loopback `http_base_url` and, new but inert, a null
/// `http_public_base_url`.
#[test]
fn both_gateways_default_to_a_loopback_bind_with_no_advertised_base() {
    let rpc = rpc_init_once(json!({}), Duration::from_secs(90));
    assert!(rpc.get("error").is_none(), "{rpc}");
    let base = rpc["result"]["http_base_url"].as_str().unwrap_or_default();
    assert!(base.starts_with("http://127.0.0.1:"), "{rpc}");
    assert!(rpc["result"]["http_public_base_url"].is_null(), "{rpc}");

    let console = init_once(json!({}), Duration::from_secs(90));
    assert!(console.get("error").is_none(), "{console}");
    let base = console["result"]["http_base_url"]
        .as_str()
        .unwrap_or_default();
    assert!(base.starts_with("http://127.0.0.1:"), "{console}");
    assert!(
        console["result"]["http_public_base_url"].is_null(),
        "{console}"
    );
}

/// Names directly under `dir`.
fn dir_entries(dir: &Path) -> std::collections::BTreeSet<String> {
    std::fs::read_dir(dir)
        .expect("read the directory")
        .map(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// `meta_gateway`: a `store_path` naming a separate session database is
/// refused typed (-32014) before any store opens, whether or not the file
/// exists. Sessions live in `runtime.sqlite` under the state directory, so
/// the refusal names the file, the state directory and the remedy steps in
/// order, and leaves the directory as it found it. Control: the same
/// directory passed as `store_path` starts.
#[test]
fn meta_gateway_refuses_a_session_database_store_path_before_any_store_opens() {
    for exists in [true, false] {
        let workspace = TempDir::new().expect("workspace tempdir");
        let state = TempDir::new().expect("state tempdir");
        let state_dir = std::fs::canonicalize(state.path()).expect("canonical state dir");
        let file = state_dir.join("my-sessions.db");
        if exists {
            std::fs::write(&file, b"not opened").expect("write the named file");
        }
        let before = dir_entries(&state_dir);
        let refused = init_at(
            workspace.path(),
            &file,
            json!({ "persistent_sessions": true }),
            Duration::from_secs(45),
        );
        assert!(refused.get("result").is_none(), "{refused}");
        assert_eq!(
            refused["error"]["code"],
            json!(meerkat_meta::STORAGE_RESOLUTION_CODE),
            "{refused}"
        );
        let message = refused["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(&file.display().to_string()), "{message}");
        assert!(
            message.contains(&state_dir.display().to_string()),
            "{message}"
        );
        assert!(message.contains("runtime.sqlite"), "{message}");
        let import = message
            .find("meta_gateway storage-migrate --state-dir")
            .unwrap_or_else(|| panic!("the import step is missing: {message}"));
        let native = message
            .find("meta_gateway storage-migrate-native --state-dir")
            .unwrap_or_else(|| panic!("the native migration step is missing: {message}"));
        assert!(import < native, "{message}");
        assert_eq!(
            dir_entries(&state_dir),
            before,
            "the refusal created or removed files (file exists: {exists})"
        );
        if exists {
            assert_eq!(
                std::fs::read(&file).expect("read the named file"),
                b"not opened",
                "the refusal opened the named file"
            );
        } else {
            let started = init_at(
                workspace.path(),
                &state_dir,
                json!({ "persistent_sessions": true }),
                Duration::from_secs(45),
            );
            assert!(
                started.get("error").is_none() && started["result"]["http_base_url"].is_string(),
                "the state directory itself must start: {started}"
            );
        }
    }
}

/// A meta_gateway on its own workspace whose `config/mob.toml` names the mob
/// `mob_id` and the roster's member `personal:alice`, launched with the
/// persistent identity-first init plus `overrides` and the flags `args`.
#[cfg(unix)]
struct ComposedGateway {
    child: std::process::Child,
    _stdin: std::process::ChildStdin,
    http_base_url: String,
    init: Value,
}

#[cfg(unix)]
impl ComposedGateway {
    /// `Err` carries the init answer of a gateway that refused to start.
    fn launch(
        workspace: &Path,
        mob_id: &str,
        overrides: Value,
        args: &[&str],
    ) -> Result<Self, Value> {
        Self::launch_with_tools(workspace, mob_id, "comms = true\n", overrides, args)
    }

    /// [`Self::launch`] with `tools` as the `alpha` profile's tools table.
    fn launch_with_tools(
        workspace: &Path,
        mob_id: &str,
        tools: &str,
        overrides: Value,
        args: &[&str],
    ) -> Result<Self, Value> {
        let config = workspace.join("config");
        std::fs::create_dir_all(&config).expect("config dir");
        // The profile is turn-driven: a fresh AutonomousHost seat (alice's)
        // owes its kickoff turn, which runs at its seat, a model request this
        // gateway would send to the real provider with the fixture's dummy
        // key.
        std::fs::write(
            config.join("mob.toml"),
            format!(
                "[mob]\nid = \"{mob_id}\"\norchestrator = \"alpha\"\n\n[profiles.alpha]\nmodel = \
                 \"gpt-5.5\"\nexternal_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
                 [profiles.alpha.tools]\n{tools}"
            ),
        )
        .expect("mob.toml");
        let mut params = json!({
            "workspace_root": workspace,
            "store_path": workspace.join("store"),
            "persistent_sessions": true,
            "identity_roster": [{ "identity": "personal:alice", "profile": "alpha" }],
        });
        for (key, value) in overrides.as_object().expect("init overrides") {
            params[key.as_str()] = value.clone();
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_meta_gateway"))
            .args(args)
            .current_dir(workspace)
            .env("ANTHROPIC_API_KEY", "sk-ant-regression-test")
            .env("OPENAI_API_KEY", "sk-regression-test")
            .env("XDG_STATE_HOME", workspace.join("xdg-state"))
            .env("XDG_CONFIG_HOME", workspace.join("xdg-config"))
            .env("RUST_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn meta_gateway");
        let mut stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        writeln!(
            stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "meta/init", "params": params })
        )
        .expect("write init");
        stdin.flush().expect("flush init");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx
            .recv_timeout(Duration::from_mins(1))
            .expect("init answer");
        let mut gateway = Self {
            child,
            _stdin: stdin,
            http_base_url: String::new(),
            init: Value::Null,
        };
        let response: Value = serde_json::from_str(&line).expect("init JSON");
        if response.get("error").is_some() {
            return Err(response);
        }
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .expect("HTTP base URL")
            .to_owned();
        gateway.init = response["result"].clone();
        Ok(gateway)
    }

    /// The console's whole answer to one JSON-RPC call: result or error.
    fn call(&self, method: &str, params: Value) -> Value {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("HTTP client")
            .post(format!("{}/console/rpc", self.http_base_url))
            .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params }))
            .send()
            .expect("HTTP RPC")
            .json()
            .expect("HTTP RPC JSON")
    }
}

#[cfg(unix)]
impl Drop for ComposedGateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// meta_gateway composes mob announcements from its init's
/// `mob_announcements` and serves them on `/console/rpc`: a subscription put
/// there is listed there.
#[cfg(unix)]
#[test]
fn meta_gateway_serves_mob_announcements_on_its_console() {
    let workspace = TempDir::new().expect("workspace");
    let gateway = ComposedGateway::launch(
        workspace.path(),
        "meta-announcing",
        json!({ "mob_announcements": { "enabled": true } }),
        &[],
    )
    .expect("init with mob announcements");
    let member = json!({ "mob_id": "meta-announcing", "identity": "personal:alice" });
    let put = gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "op-1",
            "subscription_id": "sub-1",
            "member": member,
            "topics": ["t"]
        }),
    );
    assert_eq!(put["result"]["subscription"]["state"], "active", "{put}");
    assert_eq!(
        put["result"]["subscription"]["selector"]["mobs"],
        json!(["meta-announcing"]),
        "a subscription that names no mob takes the gateway's own: {put}"
    );
    let listed = gateway.call(
        "meta/mob_announcements/subscriptions/list",
        json!({ "member": member }),
    );
    assert_eq!(
        listed["result"]["subscriptions"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
}

/// meta_gateway takes the host's maximum grant lifetime as its top-level
/// `tool_grants` init param, as rpc_gateway takes
/// `runtime_options.tool_grants`: a 400-day maximum admits a 365-day grant on
/// its console.
#[cfg(unix)]
#[test]
fn meta_gateway_takes_the_maximum_grant_lifetime_at_init() {
    let workspace = TempDir::new().expect("workspace");
    let gateway = ComposedGateway::launch_with_tools(
        workspace.path(),
        "meta-granting",
        "comms = true\nbuiltins = true\ngrant_gated = { tools = [\"datetime\"] }\n",
        json!({ "tool_grants": { "max_lifetime_ms": 400_u64 * 86_400_000 } }),
        &[],
    )
    .expect("init with the maximum grant lifetime");
    let granted = gateway.call(
        "meta/tool_grants/grant",
        json!({
            "identity": "personal:alice",
            "target": { "kind": "tool", "name": "datetime" },
            "duration_ms": 365_u64 * 86_400_000,
        }),
    );
    assert_eq!(granted["result"]["grant"]["status"], "active", "{granted}");
}

/// A maximum grant lifetime that is not a positive whole number of
/// milliseconds within 2^53 - 1 refuses meta_gateway's init, on the init's
/// id and with the typed kind rpc_gateway answers.
#[cfg(unix)]
#[test]
fn meta_gateway_refuses_an_invalid_maximum_grant_lifetime() {
    let workspace = TempDir::new().expect("workspace");
    let refused = ComposedGateway::launch(
        workspace.path(),
        "meta-granting-refused",
        json!({ "tool_grants": { "max_lifetime_ms": 0 } }),
        &[],
    )
    .err()
    .expect("the init is refused");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("tool_grants.max_lifetime_ms"), "{refused}");
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
    assert_eq!(
        refused["error"]["data"]["kind"],
        json!("tool_grant_lifetime_invalid"),
        "{refused}"
    );
    assert_eq!(
        refused["id"],
        json!(1),
        "answered on the init's id: {refused}"
    );
}

/// A read-only console refuses the announcement methods that change state
/// and still answers the reads.
#[cfg(unix)]
#[test]
fn a_read_only_meta_gateway_console_refuses_announcement_changes() {
    let workspace = TempDir::new().expect("workspace");
    let gateway = ComposedGateway::launch(
        workspace.path(),
        "meta-read-only",
        json!({ "mob_announcements": { "enabled": true }, "console_read_only": true }),
        &[],
    )
    .expect("init with mob announcements");
    let put = gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "op-1",
            "subscription_id": "sub-1",
            "member": { "mob_id": "meta-read-only", "identity": "personal:alice" },
            "topics": ["t"]
        }),
    );
    assert_eq!(put["error"]["data"]["kind"], "read_only", "{put}");
    let listed = gateway.call("meta/mob_announcements/subscriptions/list", json!({}));
    assert_eq!(listed["result"]["subscriptions"], json!([]), "{listed}");
}

/// Without `mob_announcements`, meta_gateway answers the family exactly as
/// rpc_gateway does when they are off: the one handler both dispatch to.
#[cfg(unix)]
#[test]
fn meta_gateway_without_mob_announcements_answers_as_rpc_gateway_does() {
    let workspace = TempDir::new().expect("workspace");
    let gateway = ComposedGateway::launch(workspace.path(), "meta-plain", json!({}), &[])
        .expect("init without mob announcements");
    let unavailable = serde_json::to_value(
        meerkat_meta::mob_announcements::rpc::announcements_unavailable_error(),
    )
    .expect("error JSON");
    for method in [
        "meta/mob_announcements/subscriptions/list",
        "meta/mob_announcements/subscriptions/put",
    ] {
        let answer = gateway.call(method, json!({}));
        assert_eq!(answer["error"], unavailable, "{method}: {answer}");
    }
}

/// meta_gateway refuses at init the mob announcements it cannot compose,
/// through the parser and refusals rpc_gateway uses.
#[cfg(unix)]
#[test]
fn meta_gateway_refuses_mob_announcements_it_cannot_compose() {
    for (overrides, refusal) in [
        (
            json!({ "mob_announcements": { "enabled": true }, "identity_first": false }),
            "identity_first: false",
        ),
        (
            json!({ "mob_announcements": { "enabled": true }, "persistent_sessions": false }),
            "persistent_sessions: true",
        ),
        (
            json!({ "mob_announcements": { "enabled": true, "retention_ms": 0 } }),
            "mob_announcements.retention_ms must be at least",
        ),
    ] {
        let workspace = TempDir::new().expect("workspace");
        let Err(answer) =
            ComposedGateway::launch(workspace.path(), "meta-refused", overrides.clone(), &[])
        else {
            panic!("{overrides} must be refused at init");
        };
        assert!(
            answer.to_string().contains(refusal),
            "{overrides}: {answer}"
        );
    }
}

/// meta_gateway's control listener serves keyed inject status reads with the
/// default window: there is no switch that turns it off. A peer granted
/// `inject_status` on a roster member gets a signed answer.
#[cfg(unix)]
#[test]
fn meta_gateway_serves_keyed_inject_status_on_its_control_listener() {
    use meerkat_meta::contact_directory::{ContactEntry, MobTransport};
    use meerkat_meta::runtime::cross_mob_remote::RemoteMobProxy;
    use meerkat_meta::runtime::keyed_inject::KeyedInjectCallOutcome;

    let workspace = TempDir::new().expect("workspace");
    let gateway_home = workspace.path().join("xdg-state").join("meerkat-meta");
    std::fs::create_dir_all(&gateway_home).expect("gateway home");
    let server_keys =
        meerkat_meta::GatewayPeerKeys::load_or_create(&gateway_home).expect("gateway keys");
    let caller = std::sync::Arc::new(meerkat_meta::GatewayPeerKeys::ephemeral());
    std::fs::create_dir_all(workspace.path().join("config")).expect("config dir");
    std::fs::write(
        workspace.path().join("config").join("contacts.toml"),
        format!(
            "[control_grants.peer-gateway]\npubkey = \"{}\"\nverbs = [\"inject_status\"]\nmembers \
             = [\"personal:alice\"]\n",
            caller.pubkey_b64()
        ),
    )
    .expect("contacts.toml");
    let gateway = ComposedGateway::launch(
        workspace.path(),
        "meta-keyed",
        json!({}),
        &["--control-listen", "tcp://127.0.0.1:0"],
    )
    .expect("init with a control listener");
    let address = gateway.init["control_listen_address"]
        .as_str()
        .unwrap_or_else(|| panic!("a bound control listener: {}", gateway.init))
        .to_owned();
    let entry = ContactEntry {
        mob_id: "meta-keyed".to_string(),
        transport: MobTransport::Tcp(
            address
                .strip_prefix("tcp://")
                .expect("tcp listener address")
                .to_string(),
        ),
        pubkey: Some(server_keys.pubkey_bytes()),
        require_signed_control: Some(true),
    };
    let proxy = RemoteMobProxy::from_entry_with_caller(&entry, Some(caller))
        .expect("valid contact")
        .expect("tcp proxy");
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after the epoch")
            .as_millis(),
    )
    .expect("milliseconds fit");
    let outcome = tokio::runtime::Runtime::new()
        .expect("tokio runtime")
        .block_on(proxy.inject_status("personal:alice", "batch-1", false, now_ms))
        .expect("a signed answer");
    assert!(
        matches!(outcome, KeyedInjectCallOutcome::Answered(_)),
        "{outcome:?}"
    );
}

/// meta_gateway takes the ceiling of the member tools in child mobs from
/// its init, with announcements on or off.
#[cfg(unix)]
#[test]
fn meta_gateway_takes_the_member_tools_ceiling_for_child_mobs() {
    for enabled in [true, false] {
        let workspace = TempDir::new().expect("workspace");
        let gateway = ComposedGateway::launch(
            workspace.path(),
            "meta-ceiling",
            json!({ "mob_announcements": { "enabled": enabled, "member_tools_in_child_mobs": true } }),
            &[],
        )
        .unwrap_or_else(|answer| panic!("the ceiling is an option, not a refusal: {answer}"));
        let listed = gateway.call("meta/mob_announcements/subscriptions/list", json!({}));
        if enabled {
            assert_eq!(listed["result"]["subscriptions"], json!([]), "{listed}");
        } else {
            assert_eq!(
                listed["error"]["data"]["kind"], "mob_announcements_unavailable",
                "{listed}"
            );
        }
    }
}

/// `meta_gateway`: an existing directory is the state directory even with a
/// dot in its name (`/srv/meta.d`). It is never read as a session-database
/// override: it starts and holds the runtime store.
#[test]
fn meta_gateway_starts_an_existing_dotted_state_directory() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let root = TempDir::new().expect("root tempdir");
    let dotted = root.path().join("meta.d");
    std::fs::create_dir(&dotted).expect("create the dotted directory");
    let started = init_at(
        workspace.path(),
        &dotted,
        json!({ "persistent_sessions": true }),
        Duration::from_secs(45),
    );
    assert!(
        started.get("error").is_none() && started["result"]["http_base_url"].is_string(),
        "an existing dotted directory must start: {started}"
    );
    assert!(
        dotted.join("runtime.sqlite").is_file(),
        "the dotted directory is the state directory"
    );
}

/// `console_allowed_origins` is a top-level init parameter of meta_gateway,
/// read by the parser of rpc_gateway's
/// `runtime_options.console_allowed_origins`: a value that is no origin
/// refuses the init on its id, names the parameter and the reason, and
/// bootstraps nothing. Keyless.
#[test]
fn meta_gateway_refuses_an_origin_outside_its_form_at_init() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let store = workspace.path().join("store");
    for (origins, reason) in [
        (
            json!(["https://console.example.com/"]),
            "`https://console.example.com/` carries a path; an origin ends after its host and \
             port, without a trailing slash",
        ),
        (
            json!(["*"]),
            "a wildcard (`*`) is not an origin: each origin is listed by name, such as \
             https://console.example.com",
        ),
        (
            json!("https://console.example.com"),
            "must be a list of origin strings",
        ),
    ] {
        let refused = keyless_init_at(
            workspace.path(),
            &store,
            json!({ "console_allowed_origins": origins }),
            Duration::from_secs(45),
        );
        assert!(refused.get("result").is_none(), "{refused}");
        assert_eq!(refused["id"], json!(1), "{refused}");
        assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
        assert_eq!(
            refused["error"]["message"],
            json!(format!("init params: console_allowed_origins: {reason}")),
            "{refused}"
        );
    }
    assert!(
        !store.exists(),
        "a refused init bootstraps nothing under {}",
        store.display()
    );
}

/// A keyless `meta_gateway` that stays up after its init, so that a row can
/// ask its listener: the mob and the host config of the keyless rows
/// ([`keyless_mob_toml`], [`write_keyless_host_config`]), the persistent
/// init plus `overrides`, and no provider key variable in its environment.
#[cfg(unix)]
struct KeylessGateway {
    child: std::process::Child,
    /// Kept open: the gateway serves until its stdin closes.
    stdin: std::process::ChildStdin,
    http_base_url: String,
}

#[cfg(unix)]
impl KeylessGateway {
    /// `Err` carries the init answer of a gateway that refused to start.
    fn launch(workspace: &Path, overrides: Value) -> Result<Self, Value> {
        write_mob_toml(workspace, &keyless_mob_toml("", "a listed gateway"));
        let mut params = json!({
            "workspace_root": workspace,
            "store_path": workspace.join("store"),
            "persistent_sessions": true,
            "meerkat_config_path": write_keyless_host_config(workspace),
        });
        for (key, value) in overrides.as_object().expect("init overrides") {
            params[key.as_str()] = value.clone();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
        command
            .current_dir(workspace)
            .env("XDG_STATE_HOME", workspace.join("xdg-state"))
            .env("XDG_CONFIG_HOME", workspace.join("xdg-config"))
            .env("RUST_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for name in PROVIDER_KEY_VARIABLES {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn meta_gateway");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        // The gateway is held from here on, so a row that fails below does
        // not leave its process behind.
        let mut gateway = Self {
            child,
            stdin,
            http_base_url: String::new(),
        };
        writeln!(
            gateway.stdin,
            "{}",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "meta/init", "params": params })
        )
        .expect("write init");
        gateway.stdin.flush().expect("flush init");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx
            .recv_timeout(Duration::from_secs(90))
            .expect("init answer");
        let response: Value = serde_json::from_str(&line).expect("init JSON");
        if response.get("error").is_some() {
            return Err(response);
        }
        gateway.http_base_url = response["result"]["http_base_url"]
            .as_str()
            .expect("HTTP base URL")
            .to_owned();
        Ok(gateway)
    }
}

#[cfg(unix)]
impl Drop for KeylessGateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// meta_gateway takes `console_allowed_origins` at init and the
/// `[[gateways]]` tables of its `config/console.toml`, and its console acts
/// on both as rpc_gateway's does: the listed origin's preflight is
/// answered, its request is refused while the gateway has no access
/// control, and the experience document carries the listed gateways. A
/// launch that lists neither answers no preflight and serves no list.
/// Keyless: no member is built and no model is asked.
#[cfg(unix)]
#[test]
fn meta_gateway_answers_the_origins_and_serves_the_gateways_its_launch_lists() {
    const LISTED: &str = "https://console.example.com";
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("HTTP client");
    let preflight = |gateway: &KeylessGateway| {
        client
            .request(
                reqwest::Method::OPTIONS,
                format!("{}/console/experience", gateway.http_base_url),
            )
            .header("Origin", LISTED)
            .header("Access-Control-Request-Method", "GET")
            .send()
            .expect("the preflight is answered")
    };
    let allowed = |response: &reqwest::blocking::Response| {
        response
            .headers()
            .get("access-control-allow-origin")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };

    let workspace = TempDir::new().expect("workspace");
    let config = workspace.path().join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(
        config.join("console.toml"),
        "[[gateways]]\nid = \"west\"\nname = \"West region\"\n\
         base_url = \"https://west.example.com\"\n",
    )
    .expect("console.toml");
    let gateway = KeylessGateway::launch(
        workspace.path(),
        json!({ "console_allowed_origins": [LISTED] }),
    )
    .unwrap_or_else(|answer| panic!("the launch lists an origin and a gateway: {answer}"));
    let experience = format!("{}/console/experience", gateway.http_base_url);

    let answered = preflight(&gateway);
    assert_eq!(
        (answered.status().as_u16(), allowed(&answered).as_deref()),
        (204, Some(LISTED))
    );

    let refused = client
        .get(&experience)
        .header("Origin", LISTED)
        .send()
        .expect("the listed page's read is answered");
    assert_eq!(
        (refused.status().as_u16(), allowed(&refused).as_deref()),
        (403, Some(LISTED))
    );
    let refusal: Value = refused.json().expect("a JSON refusal");
    assert_eq!(
        (refusal["error"].as_str(), refusal["reason"].as_str()),
        (Some("remote_reach_refused"), Some("access_control_off")),
        "{refusal}"
    );

    let own = client
        .get(&experience)
        .send()
        .expect("the own page's read is answered");
    assert_eq!((own.status().as_u16(), allowed(&own)), (200, None));
    let document: Value = own.json().expect("an experience document");
    assert_eq!(
        document["gateways"],
        json!([{
            "id": "west",
            "name": "West region",
            "base_url": "https://west.example.com",
        }]),
        "{document}"
    );
    drop(gateway);

    let workspace = TempDir::new().expect("workspace");
    let gateway = KeylessGateway::launch(workspace.path(), json!({}))
        .unwrap_or_else(|answer| panic!("a launch that lists neither starts: {answer}"));
    let unanswered = preflight(&gateway);
    assert_eq!(
        (unanswered.status().as_u16(), allowed(&unanswered)),
        (405, None)
    );
    let document: Value = client
        .get(format!("{}/console/experience", gateway.http_base_url))
        .send()
        .expect("the read is answered")
        .json()
        .expect("an experience document");
    assert_eq!(document.get("gateways"), None, "{document}");
}

/// A `config/console.toml` whose list names the gateway itself, here by the
/// public base URL its launch declares, refuses meta_gateway's init on the
/// request id, with the file and the reason. Keyless.
#[test]
fn meta_gateway_refuses_a_list_of_gateways_that_names_itself() {
    let workspace = TempDir::new().expect("workspace tempdir");
    let config = workspace.path().join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(
        config.join("console.toml"),
        "[[gateways]]\nid = \"here\"\nname = \"This gateway\"\n\
         base_url = \"https://ops.example.com\"\n",
    )
    .expect("console.toml");
    let refused = keyless_init_at(
        workspace.path(),
        &workspace.path().join("store"),
        json!({ "http_public_base_url": "https://ops.example.com" }),
        Duration::from_secs(45),
    );
    assert!(refused.get("result").is_none(), "{refused}");
    assert_eq!(refused["id"], json!(1), "{refused}");
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
    let message = refused["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("console.toml")
            && message.ends_with(
                " is invalid: gateway `here`: base_url `https://ops.example.com` is this \
                 gateway's own origin; the list names the other gateways its Console reads"
            ),
        "{refused}"
    );
}

/// A persistent `meta_gateway` keeps its metadata (the console audit log,
/// the attention list, the gating owner's state, the identity records) and
/// its console log (the console's requests and their answers) in its state
/// directory, so a restart keeps them. Each row starts the real binary twice
/// over one state directory, signed in as one person, its members on a
/// loopback model.
#[cfg(unix)]
mod durable_console_state {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};
    use tempfile::TempDir;

    const MODEL: &str = "durable-console-test";
    const IDENTITY: &str = "agent:specialist";
    const SECRET: &str = "durable-console-signing-key-with-enough-bytes";
    const PERSON_SUBJECT: &str = "durable-person-subject";
    const PERSON_EMAIL: &str = "durable.person@example.com";
    /// The loopback model's answer to every request.
    const ANSWER: &str = "DURABLE-ANSWER 41c7";
    const QUESTION: &str = "DURABLE-QUESTION 9e2b: what does the report say?";
    const IDEMPOTENCY_KEY: &str = "durable-request-1";
    const SETTLE: Duration = Duration::from_mins(2);

    // -- Loopback model -------------------------------------------------------

    /// Every chat-completions request the loopback model answered.
    #[derive(Default)]
    struct ModelLog {
        requests: Vec<Value>,
    }

    async fn chat_completions(
        axum::extract::State(log): axum::extract::State<Arc<Mutex<ModelLog>>>,
        axum::Json(request): axum::Json<Value>,
    ) -> impl axum::response::IntoResponse {
        log.lock().unwrap().requests.push(request);
        let delta = json!({ "choices": [{ "delta": { "content": ANSWER } }] });
        let payload = format!(
            "data: {delta}\n\ndata: {{\"choices\":[{{\"finish_reason\":\"stop\"}}],\
             \"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}\n\ndata: [DONE]\n\n"
        );
        ([("content-type", "text/event-stream")], payload)
    }

    async fn models() -> impl axum::response::IntoResponse {
        axum::Json(json!({ "data": [] }))
    }

    /// Start a loopback chat-completions server that records each request and
    /// answers [`ANSWER`]; its base URL.
    fn start_model(log: Arc<Mutex<ModelLog>>) -> String {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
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
                    .with_state(log);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind the loopback model");
                tx.send(listener.local_addr().expect("model address"))
                    .expect("report the model address");
                axum::serve(listener, app)
                    .await
                    .expect("serve the loopback model");
            });
        });
        let address = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("loopback model address");
        format!("http://{address}")
    }

    fn message_text(message: &Value) -> String {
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

    /// How many requests reached the model as an answer to `text`: the
    /// requests whose last message carries it.
    fn asked(log: &Mutex<ModelLog>, text: &str) -> usize {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| {
                request["messages"]
                    .as_array()
                    .and_then(|messages| messages.last())
                    .is_some_and(|message| message_text(message).contains(text))
            })
            .count()
    }

    // -- Workspace ------------------------------------------------------------

    /// Write `workspace`'s `config/mob.toml` (the mob `mob_id` with one
    /// turn-driven profile on the loopback model at `model_url`) and the host
    /// config that routes that model there; the host config's path.
    fn write_workspace(workspace: &Path, mob_id: &str, model_url: &str) -> PathBuf {
        let config = workspace.join("config");
        std::fs::create_dir_all(&config).expect("config dir");
        std::fs::write(
            config.join("mob.toml"),
            format!(
                "[mob]\nid = \"{mob_id}\"\n\n[profiles.specialist]\nmodel = \"{MODEL}\"\n\
                 provider = \"self_hosted\"\nexternal_addressable = true\n\
                 runtime_mode = \"turn_driven\"\n\n[profiles.specialist.tools]\ncomms = true\n"
            ),
        )
        .expect("mob.toml");
        let mut host = format!(
            "[self_hosted]\ndefault_model = \"{MODEL}\"\n\n[self_hosted.servers.loop]\n\
             base_url = \"{model_url}\"\n\n[self_hosted.models.\"{MODEL}\"]\nserver = \"loop\"\n\
             remote_model = \"{MODEL}\"\ndisplay_name = \"Durable console test model\"\n\
             family = \"{MODEL}\"\n"
        );
        for realm in ["global".to_string(), format!("mob.{mob_id}")] {
            host.push_str(&format!(
                "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
                 [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
                 backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
                 provider = \"self_hosted\"\nauth_method = \"none\"\n\
                 source = {{ kind = \"platform_default\" }}\n\n\
                 [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
                 auth_profile = \"loop\"\ndefault_model = \"{MODEL}\"\nprovider_default = true\n"
            ));
        }
        let host_config = workspace.join("host-config.toml");
        std::fs::write(&host_config, host).expect("host config");
        host_config
    }

    /// The state directory of `workspace`'s launches.
    fn state_dir(workspace: &Path) -> PathBuf {
        workspace.join("store")
    }

    /// A console token of the one person the rows sign in as.
    fn person_token() -> String {
        jsonwebtoken::encode(
            &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
            &json!({
                "iss": "http://127.0.0.1/meta-gateway",
                "aud": "persistent-gateway",
                "sub": PERSON_SUBJECT,
                "email": PERSON_EMAIL,
                "exp": chrono::Utc::now().timestamp() + 3600,
            }),
            &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()),
        )
        .expect("sign the console token")
    }

    /// Poll `condition` until it holds or `deadline` runs out; `false` on
    /// timeout.
    fn eventually(deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        loop {
            if condition() {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    // -- Gateway process ------------------------------------------------------

    /// One persistent `meta_gateway` over `workspace`'s state directory, its
    /// console signed in by a shared secret whose tokens name persons.
    struct Gateway {
        child: Child,
        _stdin: ChildStdin,
        stderr: Option<std::thread::JoinHandle<Vec<u8>>>,
        http_base_url: String,
    }

    impl Gateway {
        fn start(workspace: &Path, host_config: &Path) -> Self {
            let params = json!({
                "workspace_root": workspace,
                "store_path": state_dir(workspace),
                "persistent_sessions": true,
                "meerkat_config_path": host_config,
                "identity_roster": [{ "identity": IDENTITY, "profile": "specialist" }],
                "auth_config": {
                    "provider": "jwt",
                    "shared_secret": SECRET,
                    "accounts": "personal",
                    "email_allowlist": [PERSON_EMAIL],
                },
            });
            let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
            command
                .current_dir(workspace)
                .env("XDG_STATE_HOME", workspace.join("xdg-state"))
                .env("XDG_CONFIG_HOME", workspace.join("xdg-config"))
                .env("RUST_LOG", "info")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            // The members' model is the loopback one: no provider key reaches
            // the gateway, so nothing can call a real provider.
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
            let mut child = command.spawn().expect("spawn meta_gateway");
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
                json!({ "jsonrpc": "2.0", "id": 1, "method": "meta/init", "params": params })
            )
            .expect("write init");
            stdin.flush().expect("flush init");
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
                .recv_timeout(Duration::from_secs(90))
                .expect("meta_gateway answers meta/init");
            let response: Value = serde_json::from_str(&line).expect("init answer JSON");
            assert!(response.get("error").is_none(), "init failed: {response}");
            assert_eq!(response["result"]["launch_state"], "created", "{response}");
            gateway.http_base_url = response["result"]["http_base_url"]
                .as_str()
                .expect("HTTP base URL")
                .trim_end_matches('/')
                .to_owned();
            gateway
        }

        /// `POST {base}{path}` as the holder of `bearer`: the status and the
        /// JSON body.
        fn post(&self, path: &str, bearer: &str, body: &Value) -> (u16, Value) {
            let response = Self::client()
                .post(format!("{}{path}", self.http_base_url))
                .bearer_auth(bearer)
                .json(body)
                .send()
                .expect("HTTP request");
            let status = response.status().as_u16();
            (status, response.json().unwrap_or(Value::Null))
        }

        /// `GET {base}{path}` as the holder of `bearer`: the JSON body of a
        /// successful answer.
        fn get(&self, path: &str, bearer: &str) -> Value {
            Self::client()
                .get(format!("{}{path}", self.http_base_url))
                .bearer_auth(bearer)
                .send()
                .expect("HTTP request")
                .error_for_status()
                .expect("HTTP status")
                .json()
                .expect("HTTP JSON")
        }

        fn client() -> reqwest::blocking::Client {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_mins(1))
                .build()
                .expect("HTTP client")
        }

        /// The result of one console JSON-RPC call as the holder of
        /// `bearer`, which must not fail.
        fn call(&self, bearer: &str, method: &str, params: Value) -> Value {
            let (status, answer) = self.post(
                "/console/rpc",
                bearer,
                &json!({ "jsonrpc": "2.0", "id": 2, "method": method, "params": params }),
            );
            assert!(
                status == 200 && answer.get("error").is_none_or(Value::is_null),
                "{method} failed ({status}): {answer}"
            );
            answer["result"].clone()
        }

        /// Stop the gateway with SIGTERM and wait for its graceful shutdown.
        fn stop(mut self) {
            assert!(
                Command::new("kill")
                    .args(["-TERM", &self.child.id().to_string()])
                    .status()
                    .expect("signal the gateway")
                    .success()
            );
            let deadline = Instant::now() + Duration::from_mins(1);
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
                .expect("stderr reader")
                .join()
                .expect("stderr drain");
            let stderr = String::from_utf8_lossy(&bytes);
            assert!(status.success(), "gateway exit {status}: {stderr}");
            assert!(
                stderr.contains("meta_gateway shutdown complete; exiting"),
                "{stderr}"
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
                eprintln!("meta_gateway stderr: {}", String::from_utf8_lossy(&bytes));
            }
        }
    }

    /// The person's console timeline of the identity.
    fn timeline(gateway: &Gateway, bearer: &str) -> Vec<Value> {
        gateway.call(
            bearer,
            "meta/console/query_timeline",
            json!({ "identity": IDENTITY, "limit": 500 }),
        )["frames"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// How many console sends of [`QUESTION`] and how many answers to it
    /// `frames` hold: the `user_input` frames a console send recorded
    /// (`source.kind` `send`) that carry it, and the completed interactions
    /// that carry [`ANSWER`]. A console started again also shows the
    /// restored session's history (`source.kind` `session_history`), which
    /// repeats the conversation and is no send of its own.
    fn requests_and_answers(frames: &[Value]) -> (usize, usize) {
        let carrying = |frame: &&Value, kind: &str, text: &str| {
            frame["kind"] == kind && frame["payload"].to_string().contains(text)
        };
        (
            frames
                .iter()
                .filter(|frame| {
                    carrying(frame, "user_input", QUESTION) && frame["source"]["kind"] == "send"
                })
                .count(),
            frames
                .iter()
                .filter(|frame| carrying(frame, "interaction_complete", ANSWER))
                .count(),
        )
    }

    /// The pending approvals' ids, as the console lists them.
    fn pending_approvals(gateway: &Gateway, bearer: &str) -> Vec<String> {
        gateway.call(bearer, "meta/gating/pending", json!({}))["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["pending_id"].as_str().map(str::to_owned))
            .collect()
    }

    /// Leave an approval pending in the gating owner's state in the metadata
    /// store of `workspace`'s state directory, as a gating owner writes it
    /// there: its pending id.
    fn leave_pending_approval(workspace: &Path) -> String {
        let mut owner = meerkat_meta::start_meta_runtime(
            meerkat_meta::MetaConfig {
                modules: Vec::new(),
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: "durable-gating".to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Vec::new(),
            Duration::from_secs(5),
        )
        .expect("a gating owner");
        let pending = owner
            .evaluate_gating_action(meerkat_meta::GatingEvaluateRequest {
                action: "deploy release".to_string(),
                actor_id: "specialist".to_string(),
                risk_tier: meerkat_meta::GatingRiskTier::R3,
                rationale: None,
                requested_approver: None,
                approval_recipient: None,
                approval_channel: None,
                approval_timeout_ms: Some(3_600_000),
                entity: None,
                topic: None,
            })
            .pending_id
            .expect("an R3 action waits for approval");
        let state = serde_json::to_string(&owner.gating_state_snapshot()).expect("gating state");
        let _ = owner.shutdown();
        let layout = meerkat_meta::storage_layout::MetaStorageLayout::standalone_from_store_path(
            &state_dir(workspace),
            workspace.join("xdg-state"),
        );
        std::fs::create_dir_all(layout.state_dir()).expect("state dir");
        let metadata = meerkat_meta::SqliteMetadataStore::open(
            layout.metadata_db().expect("the metadata database").path,
        )
        .expect("the state directory's metadata store");
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(meerkat_meta::PersistentMetadataStore::set_realm_document(
                &metadata,
                "gating/state",
                Some(&state),
            ))
            .expect("write the gating state");
        pending
    }

    /// A console request made before a restart is known after it and
    /// answered once: the send is settled delivered, the timeline holds the
    /// request and its answer once, and the same request again (the same
    /// idempotency key) is answered from the first send, without asking the
    /// model again. The identity's tool record a warm wrote before the
    /// restart answers its resolved tools after it, while Core holds the
    /// member Dormant.
    #[test]
    fn a_console_request_and_its_answer_survive_a_restart() {
        let log = Arc::new(Mutex::new(ModelLog::default()));
        let model = start_model(Arc::clone(&log));
        let workspace = TempDir::new().expect("workspace");
        let host_config = write_workspace(workspace.path(), "meta-durable-console", &model);
        let person = person_token();
        let send = json!({
            "identity": IDENTITY,
            "content": QUESTION,
            "origin": "console",
            "idempotency_key": IDEMPOTENCY_KEY,
            "handling_mode": "queue",
        });
        let recover = json!({
            "identity": IDENTITY,
            "origin": "console",
            "idempotency_key": IDEMPOTENCY_KEY,
        });

        let first = Gateway::start(workspace.path(), &host_config);
        let (status, sent) = first.post("/console/send", &person, &send);
        assert_eq!(status, 200, "the request is accepted: {sent}");
        let interaction = sent["interaction_id"]
            .as_str()
            .unwrap_or_else(|| panic!("an accepted request names its interaction: {sent}"))
            .to_owned();
        assert!(
            eventually(SETTLE, || {
                first.post("/console/send/recover", &person, &recover).1["status"] == "delivered"
            }),
            "the request is delivered before the restart"
        );
        assert!(
            eventually(SETTLE, || {
                requests_and_answers(&timeline(&first, &person)) == (1, 1)
            }),
            "the request is answered before the restart: {:#?}",
            timeline(&first, &person)
        );
        assert_eq!(asked(&log, QUESTION), 1, "the model is asked once");
        // A warm writes the identity's tool record, one of the identity
        // records the state directory's metadata store keeps.
        let warmed = first.call(
            &person,
            "meta/identity/warm",
            json!({ "identity": IDENTITY }),
        );
        first.stop();

        let second = Gateway::start(workspace.path(), &host_config);
        // Read before anything wakes the member: Core holds it Dormant, so
        // its resolved tools are the tool record the warm wrote.
        let resolved = second.call(
            &person,
            "meta/identity/resolved_tools",
            json!({ "identity": IDENTITY }),
        );
        let mut recorded = warmed.clone();
        recorded["tools_source"] = json!("recorded");
        assert_eq!(
            resolved, recorded,
            "the tool record written before the restart answers after it (warmed: {warmed})"
        );
        let (status, recovered) = second.post("/console/send/recover", &person, &recover);
        assert_eq!(
            (
                status,
                recovered["status"].clone(),
                recovered["interaction_id"].clone()
            ),
            (200, json!("delivered"), json!(interaction)),
            "the request made before the restart is known after it: {recovered}"
        );
        let frames = timeline(&second, &person);
        assert_eq!(
            requests_and_answers(&frames),
            (1, 1),
            "the timeline holds the request and its answer once after the restart: {frames:#?}"
        );
        let (status, again) = second.post("/console/send", &person, &send);
        assert_eq!(status, 200, "the same request again is answered: {again}");
        assert_eq!(
            again["interaction_id"],
            json!(interaction),
            "the same request again is answered from the first send: {again}"
        );
        assert!(
            !eventually(Duration::from_secs(3), || asked(&log, QUESTION) > 1),
            "the model is not asked again"
        );
        let frames = timeline(&second, &person);
        assert_eq!(
            requests_and_answers(&frames),
            (1, 1),
            "the answer is delivered once: {frames:#?}"
        );
        // The Console offers to send an uncertain request again only over
        // send records that outlive a restart.
        let experience = second.get("/console/experience", &person);
        assert_eq!(experience["send_dedupe"]["durable"], true, "{experience}");
        second.stop();
    }

    /// The metadata a persistent launch keeps survives a restart: an approval
    /// pending in the state directory is pending after the start and after
    /// the next one, the console audit row of a change made before the
    /// restart is read after it, and the gating audit, the console audit and
    /// the attention list report that they are kept across restarts.
    ///
    /// meta_gateway serves no method that opens an approval (its console
    /// decides them only), so the row leaves one in the state directory's
    /// metadata store first, as a gating owner writes its state there.
    #[test]
    fn a_pending_approval_and_the_console_audit_survive_a_restart() {
        let log = Arc::new(Mutex::new(ModelLog::default()));
        let model = start_model(Arc::clone(&log));
        let workspace = TempDir::new().expect("workspace");
        let host_config = write_workspace(workspace.path(), "meta-durable-metadata", &model);
        let pending = leave_pending_approval(workspace.path());
        let person = person_token();

        let first = Gateway::start(workspace.path(), &host_config);
        assert_eq!(
            pending_approvals(&first, &person),
            vec![pending.clone()],
            "the approval pending in the state directory is pending after the start"
        );
        let gating_audit = first.call(&person, "meta/gating/audit", json!({ "limit": 1 }));
        assert_eq!(gating_audit["retention"], "durable", "{gating_audit}");
        first.call(
            &person,
            "meta/mob_labels/set",
            json!({ "labels": { "restart-row": "before" } }),
        );
        // The console writes a change's audit row on the server, at most two
        // seconds after its answer: the restart comes once the row is there.
        let audited = |gateway: &Gateway| {
            gateway.call(&person, "meta/console/audit", json!({ "log": "changes" }))
        };
        assert!(
            eventually(Duration::from_secs(10), || {
                audited(&first)["records"]
                    .to_string()
                    .contains("meta/mob_labels/set")
            }),
            "the change is in the console audit before the restart"
        );
        first.stop();

        let second = Gateway::start(workspace.path(), &host_config);
        assert_eq!(
            pending_approvals(&second, &person),
            vec![pending],
            "the approval is still pending after a restart"
        );
        let audit = audited(&second);
        assert_eq!(audit["retention"], "durable", "{audit}");
        assert!(
            audit["records"].to_string().contains("meta/mob_labels/set"),
            "the change made before the restart is in the console audit after it: {audit}"
        );
        let attention = second.call(&person, "meta/console/attention", json!({}));
        assert_eq!(attention["retention"], "durable", "{attention}");
        assert!(
            log.lock().unwrap().requests.is_empty(),
            "no member was asked anything"
        );
        second.stop();
    }
}
