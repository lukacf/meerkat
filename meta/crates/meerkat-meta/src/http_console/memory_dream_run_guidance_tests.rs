//! The Console's dream run read hands a run's detail on as the run recorded
//! it: the guidance a dream ran under reaches the panel through that read,
//! and a run without guidance has no such entry.

#![allow(clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};

use super::*;
use crate::memory::SqliteAgentMemoryStore;
use crate::memory::capabilities::{MemoryPanelStore, PersistedDreamRun, StewardStore};

const REALM: &str = "default";

fn sheet(run_id: &str, completed_at_ms: u64, detail: &Value) -> PersistedDreamRun {
    PersistedDreamRun {
        run_id: run_id.to_string(),
        partition_label: "realm".to_string(),
        started_at_ms: completed_at_ms - 1,
        completed_at_ms,
        ops_committed: 1,
        detail: detail.to_string(),
    }
}

#[tokio::test]
async fn the_dream_run_read_returns_the_guidance_a_run_recorded() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = SqliteAgentMemoryStore::open(dir.path()).expect("store");
    let guided = json!({
        "phases": [["consolidate", "1 ops"]],
        "skips": [],
        "verdicts": [],
        "guidance": { "version": "sha256:0f1e2d3c", "bytes": 41 },
    });
    let plain = json!({
        "phases": [["consolidate", "1 ops"]],
        "skips": [],
        "verdicts": [],
    });
    store
        .save_dream_run(REALM, sheet("run-plain", 10, &plain))
        .await
        .expect("save the run without guidance");
    store
        .save_dream_run(REALM, sheet("run-guided", 20, &guided))
        .await
        .expect("save the run under guidance");

    let panel: &dyn MemoryPanelStore = &store;
    let response = handle_memory_panel_dream_runs(
        Some(panel),
        MemoryPanelCaller::own(None),
        &json!({ "realm": REALM }),
        json!("dream-runs"),
    )
    .await;

    let runs = response["result"]["runs"]
        .as_array()
        .unwrap_or_else(|| panic!("no runs in {response}"));
    let listed: Vec<(&str, &Value)> = runs
        .iter()
        .map(|run| (run["run_id"].as_str().unwrap_or_default(), &run["detail"]))
        .collect();
    assert_eq!(
        listed,
        vec![("run-guided", &guided), ("run-plain", &plain)],
        "each run's detail is the one it recorded, newest first"
    );
    assert_eq!(
        runs[0]["detail"]["guidance"],
        json!({ "version": "sha256:0f1e2d3c", "bytes": 41 })
    );
    assert!(
        runs[1]["detail"].get("guidance").is_none(),
        "a run without guidance names none: {}",
        runs[1]["detail"]
    );
}
