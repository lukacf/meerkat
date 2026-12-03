//! The console gateway's registry resume key and three launch settings.
//!
//! A launch of `meta_gateway` with `--resume-from-registry` is answered by a
//! live gateway whose registry key equals the launch's own, and starts
//! nothing. A live gateway keeps three settings from the launch that started
//! it: the scoped tool grants' maximum lifetime (`tool_grants`), the mob
//! announcement settings (`mob_announcements`) and the identity substrate
//! switch (`identity_first`). Each joins the key, so a launch that names
//! another value is not answered by that gateway.
//!
//! Each row starts real gateways over one workspace: a launch with the live
//! gateway's own settings is answered `resumed` at its address, and a launch
//! that differs in the one setting goes on to its own start and ends at the
//! state directory the live gateway holds. No provider key reaches a
//! gateway: the mob's one profile is turn-driven on a self-hosted model
//! whose server nothing dials.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The mob of the rows' `config/mob.toml`.
const MOB_ID: &str = "resume-key-settings";

/// The model of that mob's one profile: a self-hosted alias the host config
/// defines, so the mob needs no provider key.
const MODEL: &str = "resume-key-settings-model";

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

/// How long a gateway may take to answer its init, and a live one its
/// health read. A hang detector, never a latency measurement.
const ANSWERS_WITHIN: Duration = Duration::from_mins(2);

/// A workspace whose mob needs no provider key: `config/mob.toml` with one
/// turn-driven profile on [`MODEL`], and the host config that defines that
/// model on a closed loopback port.
fn workspace() -> TempDir {
    let workspace = TempDir::new().expect("workspace");
    let config = workspace.path().join("config");
    std::fs::create_dir_all(&config).expect("config dir");
    std::fs::write(
        config.join("mob.toml"),
        format!(
            "[mob]\nid = \"{MOB_ID}\"\n\n[profiles.default]\nmodel = \"{MODEL}\"\n\
             provider = \"self_hosted\"\nruntime_mode = \"turn_driven\"\n\
             peer_description = \"resume key rows\"\n"
        ),
    )
    .expect("mob.toml");
    let mut host = format!(
        "[self_hosted]\ndefault_model = \"{MODEL}\"\n\n[self_hosted.servers.loop]\n\
         base_url = \"http://127.0.0.1:9\"\n\n[self_hosted.models.\"{MODEL}\"]\n\
         server = \"loop\"\nremote_model = \"{MODEL}\"\n\
         display_name = \"Resume key rows model\"\nfamily = \"{MODEL}\"\n"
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
    std::fs::write(workspace.path().join("host-config.toml"), host).expect("host config");
    workspace
}

/// One start of `meta_gateway` over a workspace of [`workspace`], with its
/// init answer whole. The process is kept, with its stdin, until this is
/// dropped.
struct Launch {
    child: Child,
    _stdin: ChildStdin,
    /// The init answer: a result or an error.
    answer: Value,
}

impl Launch {
    /// Start a persistent gateway on `workspace` with `settings` beside the
    /// workspace's own init members. `resume` starts it with
    /// `--resume-from-registry`.
    fn start(workspace: &Path, settings: &Value, resume: bool) -> Self {
        let mut params = json!({
            "workspace_root": workspace,
            "store_path": workspace.join("store"),
            "persistent_sessions": true,
            "meerkat_config_path": workspace.join("host-config.toml"),
        });
        for (key, value) in settings.as_object().expect("launch settings") {
            params[key.as_str()] = value.clone();
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
        if resume {
            command.arg("--resume-from-registry");
        }
        command
            .current_dir(workspace)
            .env("XDG_STATE_HOME", workspace.join("xdg-state"))
            .env("XDG_CONFIG_HOME", workspace.join("xdg-config"))
            .env("RUST_LOG", "error")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for name in PROVIDER_KEY_VARIABLES {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn meta_gateway");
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
        let mut launch = Self {
            child,
            _stdin: stdin,
            answer: Value::Null,
        };
        let line = rx.recv_timeout(ANSWERS_WITHIN).expect("an init answer");
        launch.answer = serde_json::from_str(line.trim())
            .unwrap_or_else(|error| panic!("init answer {line:?}: {error}"));
        launch
    }

    /// `launch_state` of the init answer: `created` for a gateway that
    /// started, `resumed` for a launch answered from the registry, nothing
    /// for a refused init.
    fn launch_state(&self) -> Option<&str> {
        self.answer["result"]["launch_state"].as_str()
    }

    /// The address the init answer names.
    fn http_base_url(&self) -> &str {
        self.answer["result"]["http_base_url"]
            .as_str()
            .unwrap_or_else(|| panic!("an HTTP base URL: {}", self.answer))
    }

    /// Wait until the gateway's listener answers the health read, the read
    /// a later launch judges a registry entry by.
    fn answers_health(&self) {
        let url = format!("{}/healthz", self.http_base_url().trim_end_matches('/'));
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(1))
            .build()
            .expect("HTTP client");
        let started = Instant::now();
        while !client
            .get(&url)
            .send()
            .is_ok_and(|response| response.status().is_success())
        {
            assert!(
                started.elapsed() < ANSWERS_WITHIN,
                "the live gateway answers its health read at {url}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Over a live gateway started with `live`, a launch with the resume flag
/// and the same settings is answered from the registry with the live
/// gateway's address, and a launch with the flag and `other` is not: it goes
/// on to its own start and ends at the state directory the live gateway
/// holds.
fn a_resumed_launch_is_answered_only_for_the_same(setting: &str, live: &Value, other: &Value) {
    let workspace = workspace();
    let gateway = Launch::start(workspace.path(), live, false);
    assert_eq!(
        gateway.launch_state(),
        Some("created"),
        "{setting}: the first launch with {live} starts a gateway: {}",
        gateway.answer
    );
    gateway.answers_health();

    let same = Launch::start(workspace.path(), live, true);
    assert_eq!(
        (same.launch_state(), same.http_base_url()),
        (Some("resumed"), gateway.http_base_url()),
        "{setting}: a launch with the live gateway's own settings {live} is answered from the \
         registry: {}",
        same.answer
    );

    let differing = Launch::start(workspace.path(), other, true);
    assert_eq!(
        (
            differing.launch_state(),
            differing.answer["error"]["code"].as_i64()
        ),
        (None, Some(meerkat_meta::STORAGE_RESOLUTION_CODE)),
        "{setting}: a launch with {other} is not answered by a gateway started with {live}; it \
         ends at the state directory that gateway holds: {}",
        differing.answer
    );
}

/// Both directions of one setting: the live gateway without it and the
/// launch with it, then the live gateway with it and the launch without.
fn the_setting_separates_resumed_launches(setting: &str, named: &Value) {
    let plain = json!({});
    a_resumed_launch_is_answered_only_for_the_same(setting, &plain, named);
    a_resumed_launch_is_answered_only_for_the_same(setting, named, &plain);
}

/// A launch that names another maximum lifetime for scoped tool grants is
/// not answered by a gateway that issues grants under the default one, nor
/// the other way round.
#[test]
fn a_resumed_launch_is_answered_only_by_a_gateway_with_the_same_tool_grant_maximum() {
    the_setting_separates_resumed_launches(
        "tool_grants",
        &json!({ "tool_grants": { "max_lifetime_ms": 3_600_000 } }),
    );
}

/// A launch that turns mob announcements on is not answered by a gateway
/// started without them, nor the other way round.
#[test]
fn a_resumed_launch_is_answered_only_by_a_gateway_with_the_same_mob_announcements() {
    the_setting_separates_resumed_launches(
        "mob_announcements",
        &json!({ "mob_announcements": { "enabled": true } }),
    );
}

/// A launch that turns the identity substrate off is not answered by a
/// gateway started with it, nor the other way round.
#[test]
fn a_resumed_launch_is_answered_only_by_a_gateway_with_the_same_identity_substrate() {
    the_setting_separates_resumed_launches("identity_first", &json!({ "identity_first": false }));
}
