//! `rkat workgraph waits` on the real binary: how the waits of a realm and
//! their wakes stand, read from the realm's own store by a process that
//! runs no host.
//!
//! A wait is opened by an agent with the `workgraph_wait` tool. When it
//! ends it owes its waiter a wake, and a host delivers it. Whether a wake
//! is still owed can be read with the tool `workgraph_wait_status`, with
//! the JSON-RPC method `workgraph/waits`, and with this command.
//!
//! The row seeds a realm through the library (an item and two waits, one of
//! them past its deadline with nobody to deliver its wake), and then reads
//! it with the command.
//!
//! Hermeticity: `HOME`, the XDG roots, the context root and the state root
//! are in a temporary directory. The three providers' key variables, with
//! and without the `RKAT_` prefix, are not passed on; the command calls no
//! provider.

#![cfg(all(feature = "session-store", feature = "workgraph"))]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

const REALM: &str = "waits-read";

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
    for dir in [&home, &project, &state] {
        std::fs::create_dir_all(dir).unwrap();
    }
    Roots {
        _temp: temp,
        home,
        project,
        state,
    }
}

impl Roots {
    /// One `rkat` process on the realm of this state root, run to its end.
    fn rkat(&self, args: &[&str]) -> Output {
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
            .args(["--realm", REALM])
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
        command.output().unwrap()
    }

    /// `rkat workgraph waits <args> --json`, answered as its JSON.
    fn waits(&self, args: &[&str]) -> Value {
        let mut full = vec!["workgraph", "waits"];
        full.extend_from_slice(args);
        full.push("--json");
        let output = self.rkat(&full);
        assert!(
            output.status.success(),
            "{}",
            report("rkat workgraph waits", &output)
        );
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", report("rkat workgraph waits", &output)))
    }

    /// `rkat workgraph waits <args>` that is refused, answered as what it
    /// wrote to its error stream.
    fn refused_waits(&self, args: &[&str]) -> String {
        let mut full = vec!["workgraph", "waits"];
        full.extend_from_slice(args);
        let output = self.rkat(&full);
        assert!(
            !output.status.success(),
            "{}",
            report("rkat workgraph waits (to be refused)", &output)
        );
        String::from_utf8_lossy(&output.stderr).into_owned()
    }
}

fn report(step: &str, output: &Output) -> String {
    format!(
        "{step}: exit {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn rows(answer: &Value) -> &Vec<Value> {
    answer["waits"].as_array().expect("the waits of the answer")
}

/// What the realm holds after the seed: the ids of its two waits, oldest
/// first, and of their waiters.
struct Seeded {
    wait_ids: [String; 2],
    waiters: [String; 2],
}

/// An item with a title, a wait of one session on it whose deadline has
/// passed with nobody to deliver its wake, and a later wait of another
/// session that still waits. Written through the library to the realm the
/// command opened, and released before the command reads it again.
async fn seed(roots: &Roots) -> Seeded {
    let (_manifest, persistence) =
        meerkat::open_realm_persistence_in(&roots.state, REALM, None, None)
            .await
            .expect("the realm the command made opens");
    let store = persistence.workgraph_store();
    let service = meerkat::WorkGraphService::with_scope(
        std::sync::Arc::clone(&store),
        REALM,
        meerkat::WorkNamespace::default(),
    );
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        &service,
        "workgraph_create",
        &json!({ "title": "an item with a title no row repeats" }),
    )
    .await
    .expect("the item is created");
    let waiters = [
        meerkat_core::SessionId::new().to_string(),
        meerkat_core::SessionId::new().to_string(),
    ];
    let now = chrono::Utc::now();
    let mut opened = Vec::new();
    for (waiter, hours) in waiters.iter().zip([1, 2]) {
        let request: meerkat::OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": created["item"]["id"],
            "until": "closed",
            "deadline_at": (now + chrono::Duration::hours(hours)).to_rfc3339(),
            "waiter": { "kind": "session", "session_id": waiter },
        }))
        .expect("wait request");
        opened.push(service.open_wait(request).await.expect("open the wait"));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    // The first wait's deadline passes: an observation past it ends that
    // wait and leaves its waiter's wake owed. No host delivers here.
    let sweep = meerkat::WorkWaitHost::new(store)
        .observe_due(opened[0].deadline_at + chrono::Duration::seconds(1), 10)
        .await
        .expect("the observation past the first deadline");
    assert_eq!(sweep.ended, 1, "{sweep:?}");
    Seeded {
        wait_ids: [opened[0].wait_id.to_string(), opened[1].wait_id.to_string()],
        waiters,
    }
}

/// `rkat workgraph waits` lists, newest first, the waits that still wait and
/// the waits that owe a wake, each with the wait's own facts and nothing
/// else: no waiter, no realm, no text of the item. `--owed` keeps the waits
/// that owe a wake, `--session` the waits of one session, `--wait` reads one
/// wait. A wait id that names nothing is refused, and so, in the same words,
/// is a wait asked for under another session. Without `--json` the answer is
/// one line per wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rkat_workgraph_waits_reads_how_the_realms_waits_stand() {
    let roots = roots();
    // The realm is made by the command's own opening of it.
    let listed = roots.rkat(&["workgraph", "list", "--json"]);
    assert!(
        listed.status.success(),
        "{}",
        report("rkat workgraph list", &listed)
    );
    let seeded = seed(&roots).await;
    let [timed_out, waiting] = &seeded.wait_ids;

    let all = roots.waits(&[]);
    let all_rows = rows(&all);
    assert_eq!(all_rows.len(), 2, "both waits of the realm: {all}");
    assert_eq!(
        all_rows[0]["wait_id"],
        json!(waiting),
        "newest first: {all}"
    );
    assert_eq!(
        all_rows[1]["wait_id"],
        json!(timed_out),
        "newest first: {all}"
    );
    assert_eq!(all["truncated"], json!(false), "{all}");
    assert_eq!(all_rows[0]["state"], json!("waiting"), "{all}");
    assert_eq!(all_rows[0]["waiter_wake"], json!("not_owed"), "{all}");
    assert!(all_rows[0].get("ended_at").is_none(), "{all}");
    assert_eq!(all_rows[1]["state"], json!("timed_out"), "{all}");
    assert_eq!(all_rows[1]["waiter_wake"], json!("owed"), "{all}");
    assert!(all_rows[1]["ended_at"].is_string(), "{all}");
    let mut keys: Vec<&str> = all_rows[1]
        .as_object()
        .expect("a row is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "created_at",
            "deadline_at",
            "ended_at",
            "item_id",
            "owner_wake",
            "state",
            "until",
            "wait_id",
            "waiter_wake",
        ],
        "a row holds the wait's own facts and nothing else: {all}"
    );
    let text = all.to_string();
    assert!(
        !text.contains(&seeded.waiters[0])
            && !text.contains(&seeded.waiters[1])
            && !text.contains("no row repeats")
            && !text.contains(REALM),
        "no waiter, no realm and no text of the item: {text}"
    );

    let owed = roots.waits(&["--owed"]);
    assert_eq!(rows(&owed).len(), 1, "{owed}");
    assert_eq!(rows(&owed)[0]["wait_id"], json!(timed_out), "{owed}");

    let of_second = roots.waits(&["--session", &seeded.waiters[1]]);
    assert_eq!(rows(&of_second).len(), 1, "{of_second}");
    assert_eq!(
        rows(&of_second)[0]["wait_id"],
        json!(waiting),
        "{of_second}"
    );

    let one = roots.waits(&["--wait", timed_out]);
    assert_eq!(rows(&one).len(), 1, "{one}");
    assert_eq!(rows(&one)[0]["wait_id"], json!(timed_out), "{one}");

    let unknown = "wait-that-names-nothing";
    let of_unknown = roots.refused_waits(&["--wait", unknown]);
    assert!(
        of_unknown.contains("is not known"),
        "a wait id that names nothing is refused in words: {of_unknown}"
    );
    let of_another = roots.refused_waits(&["--wait", timed_out, "--session", &seeded.waiters[1]]);
    assert_eq!(
        of_another.replace(timed_out.as_str(), "ID"),
        of_unknown.replace(unknown, "ID"),
        "another session's wait is refused in the words of a wait that does not exist"
    );

    let plain = roots.rkat(&["workgraph", "waits"]);
    assert!(
        plain.status.success(),
        "{}",
        report("rkat workgraph waits (text)", &plain)
    );
    let plain = String::from_utf8_lossy(&plain.stdout).into_owned();
    let owed_line = plain
        .lines()
        .find(|line| line.contains(timed_out.as_str()))
        .unwrap_or_else(|| panic!("a line for the timed-out wait: {plain}"));
    assert!(
        owed_line.contains("timed_out") && owed_line.contains("owed"),
        "the line says how the wait and its waiter's wake stand: {owed_line}"
    );
    assert!(
        !plain.contains(&seeded.waiters[0]) && !plain.contains("no row repeats"),
        "no waiter and no text of the item: {plain}"
    );
}
