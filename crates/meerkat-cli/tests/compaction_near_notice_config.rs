//! The near-compaction switch with `rkat config`, through the built
//! binary (`[compaction] near_notice`).
//!
//! `rkat config patch` takes the key, the realm's document on disk holds
//! it, and `rkat config get` hands it back. A realm that states nothing
//! holds no such key.
//!
//! Hermeticity: `HOME`, the XDG roots and the state root are in a temporary
//! directory, and no provider key reaches the process.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::Value;

struct Roots {
    _temp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    state: PathBuf,
}

fn roots() -> Roots {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let project = temp.path().join("project");
    let state = temp.path().join("state");
    for directory in [&home, &project, &state] {
        std::fs::create_dir_all(directory).unwrap();
    }
    Roots {
        _temp: temp,
        home,
        project,
        state,
    }
}

impl Roots {
    /// One `rkat` process with `args` on the realm `team` of this state
    /// root, which must succeed: its standard output.
    fn rkat(&self, args: &[&str]) -> String {
        let binary = std::env::var_os("CARGO_BIN_EXE_rkat")
            .map(PathBuf::from)
            .expect("Cargo or Nextest must provide the runtime rkat binary path");
        let mut command = Command::new(binary);
        command
            .arg("--state-root")
            .arg(&self.state)
            .arg("--context-root")
            .arg(&self.project)
            .arg("--user-config-root")
            .arg(&self.home)
            .args(["--realm", "team"])
            .args(args)
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("RKAT_TEST_CLIENT", "1")
            .stdin(Stdio::null());
        for name in [
            "RKAT_ANTHROPIC_API_KEY",
            "ANTHROPIC_API_KEY",
            "RKAT_OPENAI_API_KEY",
            "OPENAI_API_KEY",
            "RKAT_GEMINI_API_KEY",
            "GEMINI_API_KEY",
        ] {
            command.env_remove(name);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "rkat {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The realm's configuration as `rkat config get` prints it.
    fn config(&self) -> Value {
        let printed = self.rkat(&["config", "get", "--format", "json"]);
        serde_json::from_str(&printed)
            .unwrap_or_else(|error| panic!("`rkat config get` prints JSON ({error}): {printed}"))
    }
}

#[test]
fn config_patch_takes_the_near_compaction_switch_and_config_get_hands_it_back() {
    let roots = roots();

    // A write of another key, so that the realm's document exists and
    // states nothing about the notice.
    roots.rkat(&["config", "patch", "--json", r#"{"max_tokens": 1234}"#]);
    let unstated = roots.config();
    assert_eq!(
        unstated["compaction"].get("near_notice"),
        None,
        "a realm that states nothing holds no switch: {}",
        unstated["compaction"]
    );

    for stated in [false, true] {
        let patch = format!(r#"{{"compaction": {{"near_notice": {stated}}}}}"#);
        roots.rkat(&["config", "patch", "--json", &patch]);
        let read = roots.config();
        assert_eq!(
            read["compaction"]["near_notice"],
            Value::Bool(stated),
            "a read hands the switch back: {}",
            read["compaction"]
        );
        let document = std::fs::read_to_string(roots.state.join("team").join("config.toml"))
            .expect("the realm's document is on disk");
        assert!(
            document.contains(&format!("near_notice = {stated}")),
            "the realm's document holds the switch: {document}"
        );
    }
}
