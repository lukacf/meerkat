//! `rkat workgraph events` gives its reader none of the events of an item
//! the reader is not given.
//!
//! The command reads with the CLI's own service value over the realm's
//! WorkGraph store, which the host put in no audience. The row runs the
//! built binary against a state root of its own; the items are written
//! through the library, by a host value over the same store, because no
//! command sets an audience.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::disallowed_methods
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use serde_json::{Value, json};
use tempfile::TempDir;

const REALM: &str = "team";
const CONFIDENTIAL_TITLE: &str = "the acquisition's price";
/// How many more events the row puts on the confidential item between the
/// reader's two reads, and between the reader's two events.
const MORE_CONFIDENTIAL_EVENTS: usize = 9;

fn run_rkat(temp: &TempDir, args: &[&str]) -> Output {
    let binary = std::env::var_os("CARGO_BIN_EXE_rkat")
        .map(PathBuf::from)
        .expect("Cargo or Nextest must provide the rkat binary path");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut command = Command::new(binary);
    command
        .current_dir(&project)
        .env("HOME", temp.path())
        .env("XDG_DATA_HOME", temp.path().join("data"))
        .env("RKAT_TEST_CLIENT", "1")
        .arg("--context-root")
        .arg(&project)
        .args(args);
    command.output().unwrap()
}

/// One `rkat workgraph events --json` of the row's realm.
fn events(temp: &TempDir, state_root: &Path, more: &[&str]) -> Value {
    let mut args = vec![
        "--state-root",
        state_root.to_str().unwrap(),
        "--realm",
        REALM,
        "workgraph",
        "events",
        "--json",
    ];
    args.extend_from_slice(more);
    let output = run_rkat(temp, &args);
    assert!(
        output.status.success(),
        "rkat workgraph events failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "stdout is not JSON ({err})\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn seqs(page: &Value) -> Vec<i64> {
    page["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["seq"].as_i64().expect("a sequence"))
        .collect()
}

async fn retitled(
    host: &meerkat::WorkGraphService,
    item: meerkat::WorkItem,
    title: String,
) -> meerkat::WorkItem {
    let request: meerkat::UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": item.id,
        "expected_revision": item.revision,
        "title": title,
    }))
    .expect("update request");
    host.update(request).await.expect("the write")
}

/// Nothing of a confidential item is in any member of the command's answer,
/// the page's cut and its mark are of what the reader is given, and the
/// answer is byte for byte the same when the confidential item has one
/// event and when it has ten.
///
/// The residual, stated as its own assertion at the end: an event's
/// sequence is its place in the one ledger of the store, so the sequences
/// of two events the reader is given are apart by the places it was not
/// given.
#[tokio::test]
async fn workgraph_events_give_a_reader_outside_an_audience_none_of_its_events() {
    let temp = TempDir::new().unwrap();
    let state_root = temp.path().join("realms");

    // The command's first run makes the realm and its WorkGraph store.
    let empty = events(&temp, &state_root, &[]);
    assert_eq!(empty["events"], json!([]), "{empty}");
    let store_path = state_root.join(REALM).join("workgraph.sqlite3");
    assert!(
        store_path.is_file(),
        "the realm's WorkGraph store is not at {}",
        store_path.display()
    );

    // The host's own value over the same store: it writes the items.
    let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
    let host = meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::SqliteWorkGraphStore::open(&store_path).expect("the realm's store")),
        REALM,
        meerkat::WorkNamespace::default(),
    )
    .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
    // The host opts its store into named audiences before it writes one.
    meerkat::WorkGraphStore::opt_into_named_audiences(host.store().as_ref())
        .await
        .expect("the host's opt-in");
    let public = host
        .create(meerkat::CreateWorkItemRequest {
            title: "the quarter's plan".to_string(),
            ..Default::default()
        })
        .await
        .expect("the public item");
    let mut confidential = host
        .create_with_audience(
            meerkat::CreateWorkItemRequest {
                title: CONFIDENTIAL_TITLE.to_string(),
                labels: std::collections::BTreeSet::from(["price-sensitive".to_string()]),
                ..Default::default()
            },
            finance,
        )
        .await
        .expect("the confidential item");

    // One confidential event, then ten: the same answer, byte for byte.
    let with_one = events(&temp, &state_root, &[]);
    for n in 0..MORE_CONFIDENTIAL_EVENTS {
        confidential = retitled(
            &host,
            confidential,
            format!("{CONFIDENTIAL_TITLE}, revision {n}"),
        )
        .await;
    }
    let with_ten = events(&temp, &state_root, &[]);
    assert_eq!(with_one.to_string(), with_ten.to_string());

    // None of the item's events, and nothing of the item in any member.
    let own = seqs(&with_ten);
    assert_eq!(own.len(), 1, "{with_ten}");
    assert_eq!(
        with_ten["events"][0]["item_id"],
        json!(public.id),
        "{with_ten}"
    );
    let answer = with_ten.to_string();
    for told in [
        confidential.id.as_str(),
        CONFIDENTIAL_TITLE,
        "price-sensitive",
        "finance",
    ] {
        assert!(
            !answer.contains(told),
            "the answer holds {told:?}: {answer}"
        );
    }
    // Count, cut and mark are of what the reader is given.
    assert_eq!(with_ten["truncated"], json!(false), "{with_ten}");
    assert!(with_ten.get("next_after_seq").is_none(), "{with_ten}");
    assert_eq!(
        with_ten["event_high_water_mark"],
        json!(own[0]),
        "{with_ten}"
    );

    // The reader's next event: its page is cut and continued over its own
    // events alone.
    retitled(&host, public, "the quarter's plan, revised".to_string()).await;
    let first = events(&temp, &state_root, &["--limit", "1"]);
    assert_eq!(seqs(&first), vec![own[0]], "{first}");
    assert_eq!(first["truncated"], json!(true), "{first}");
    assert_eq!(first["next_after_seq"], json!(own[0]), "{first}");
    let after = own[0].to_string();
    let second = events(&temp, &state_root, &["--after-seq", &after, "--limit", "1"]);
    let later = seqs(&second);
    assert_eq!(later.len(), 1, "{second}");
    assert_eq!(second["truncated"], json!(false), "{second}");
    assert_eq!(second["event_high_water_mark"], json!(later[0]), "{second}");
    assert!(
        !second.to_string().contains(confidential.id.as_str()),
        "{second}"
    );

    // THE RESIDUAL. The reader's two events are apart by the places of the
    // events it was not given: one confidential create and the writes after
    // it. This is what a sequence still tells; a feed that gives a reader no
    // place in the ledger turns exactly this assertion.
    let withheld = i64::try_from(1 + MORE_CONFIDENTIAL_EVENTS).expect("a count");
    assert_eq!(later[0] - own[0] - 1, withheld);
}
