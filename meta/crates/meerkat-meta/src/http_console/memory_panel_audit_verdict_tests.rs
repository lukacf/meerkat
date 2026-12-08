//! The Memory panel's list of open usage-audit verdicts
//! (`meta/memory/panel/audit_verdicts`) and records that were retired.
//!
//! The list is the queue of records somebody might want to correct. A
//! record that was forgotten is no such record, so its verdict leaves the
//! list. The verdict's row and the steward's words in it stay in the realm
//! file until the record is purged, as the forgotten record's own text
//! does; a purge blanks the words.

use std::collections::BTreeSet;
use std::error::Error;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::identity_first::agent_memory::AgentMemoryProvider;
use crate::memory::SqliteAgentMemoryStore;
use crate::memory::capabilities::{MemoryPanelStore, StewardStore};
use crate::memory::records::{MemoryAuthor, MemoryKind, MemoryScope, NewMemoryRecord};

type RowResult<T = ()> = Result<T, Box<dyn Error>>;

const REALM: &str = "team";
const PORTER: &str = "porter";

/// What only the door note and the steward's words about it hold.
const DOOR_CODE: &str = "4711";

/// The steward's words about the door note.
const WORDS_ABOUT_THE_DOOR: &str =
    "No reply leaned on the note that the side door opens with 4711.";

fn porter() -> MemoryScope {
    MemoryScope::Identity {
        realm: REALM.to_string(),
        identity: PORTER.to_string(),
    }
}

fn by_the_porter() -> MemoryAuthor {
    MemoryAuthor::Agent {
        identity: PORTER.to_string(),
    }
}

fn note(title: &str, body: &str) -> NewMemoryRecord {
    NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: title.to_string(),
        description: String::new(),
        body: body.to_string(),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    }
}

/// Store a note of the porter's and answer its id.
async fn remembered(store: &SqliteAgentMemoryStore, title: &str, body: &str) -> RowResult<String> {
    Ok(store
        .remember_authored(&porter(), note(title, body), by_the_porter())
        .await?
        .memory_id)
}

/// The usage audit of the dream `run_id` judges `record` dead weight, in
/// the words `rationale`.
async fn judged_dead_weight(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    record: &str,
    rationale: &str,
) -> RowResult {
    store
        .save_dream_audit_verdicts(
            REALM,
            run_id,
            vec![(
                record.to_string(),
                "dead_weight".to_string(),
                rationale.to_string(),
            )],
        )
        .await?;
    Ok(())
}

/// What `meta/memory/panel/audit_verdicts` lists for the realm: the record
/// and the rationale of each row, in the order the list has them.
async fn listed(
    store: &SqliteAgentMemoryStore,
    limit: Option<usize>,
) -> RowResult<Vec<(String, String)>> {
    let panel: &dyn MemoryPanelStore = store;
    let mut params = json!({ "realm": REALM });
    if let Some(limit) = limit {
        params["limit"] = json!(limit);
    }
    let response = handle_memory_panel_audit_verdicts(
        Some(panel),
        MemoryPanelCaller::own(None),
        &params,
        json!("audit-verdicts"),
    )
    .await;
    let rows = response["result"]["verdicts"]
        .as_array()
        .ok_or_else(|| format!("no verdicts in {response}"))?;
    Ok(rows
        .iter()
        .map(|row| {
            (
                row["record_id"].as_str().unwrap_or_default().to_string(),
                row["rationale"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect())
}

/// The records the list names.
async fn records_listed(store: &SqliteAgentMemoryStore) -> RowResult<BTreeSet<String>> {
    Ok(listed(store, None)
        .await?
        .into_iter()
        .map(|(record, _)| record)
        .collect())
}

/// A verdict on a record that was forgotten is no longer listed. The
/// verdicts on a record that is still current stay listed, and so does the
/// verdict on an earlier version an update replaced. Forgetting erases
/// nothing: the forgotten record's text and the steward's words about it
/// are still in the realm file.
#[tokio::test]
async fn the_open_verdict_list_leaves_out_a_forgotten_record_and_its_row_keeps_the_words()
-> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let kept = remembered(&store, "Bin day", "The bins go out on Thursday.").await?;
    judged_dead_weight(&store, "dream-1", &kept, "No reply leaned on the bin day.").await?;
    let draft = remembered(&store, "Key rack", "The spare key hangs by the stairs.").await?;
    judged_dead_weight(
        &store,
        "dream-1",
        &draft,
        "No reply leaned on the key rack.",
    )
    .await?;
    store
        .supersede_authored(
            &porter(),
            &draft,
            note("Key rack", "The spare key hangs by the back stairs."),
            by_the_porter(),
        )
        .await?;
    let gone = remembered(&store, "Side door", "The side door opens with 4711.").await?;
    judged_dead_weight(&store, "dream-1", &gone, WORDS_ABOUT_THE_DOOR).await?;
    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([kept.clone(), draft.clone(), gone.clone()])
    );

    assert!(
        store
            .forget_authored(&porter(), &gone, by_the_porter())
            .await?
            .deleted
    );

    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([kept, draft]),
        "the verdict on the forgotten record is no longer listed"
    );
    let holding = store.columns_holding_in_tests(REALM, DOOR_CODE)?;
    for column in ["records.body", "dream_audit_verdicts.rationale"] {
        assert!(
            holding.iter().any(|held| held == column),
            "forgetting erases nothing, {column} still holds the words: {holding:?}"
        );
    }
    Ok(())
}

/// A record that has a verdict is forgotten and purged: the list has no row
/// for it, and no column of the realm file holds the steward's words about
/// it.
#[tokio::test]
async fn a_purged_records_verdict_is_not_listed_and_no_column_holds_its_words() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let gone = remembered(&store, "Side door", "The side door opens with 4711.").await?;
    judged_dead_weight(&store, "dream-1", &gone, WORDS_ABOUT_THE_DOOR).await?;
    assert!(
        store
            .forget_authored(&porter(), &gone, by_the_porter())
            .await?
            .deleted
    );

    assert!(
        store
            .purge_authored(&porter(), &gone, MemoryAuthor::Application)
            .await?
            .purged
    );

    let after = (
        listed(&store, None).await?,
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
    );
    assert_eq!(
        after,
        (Vec::new(), Vec::new()),
        "the rows the list has, and the columns of the realm file that hold the purged record's \
         words"
    );
    Ok(())
}

/// Verdicts on forgotten records take no place in the list: a list of two
/// is the two newest verdicts on records that are still current, however
/// many newer verdicts stand on records that were forgotten since.
#[tokio::test]
async fn verdicts_on_forgotten_records_take_no_place_in_the_open_verdict_list() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let mut current = Vec::new();
    for (title, body) in [
        ("Bin day", "The bins go out on Thursday."),
        ("Key rack", "The spare key hangs by the stairs."),
    ] {
        let record = remembered(&store, title, body).await?;
        judged_dead_weight(&store, "dream-1", &record, "No reply leaned on it.").await?;
        tokio::time::sleep(Duration::from_millis(3)).await;
        current.push(record);
    }
    for (title, body) in [
        ("Side door", "The side door opens with 4711."),
        ("Back gate", "The back gate sticks in winter."),
        ("Cellar", "The cellar light is on the left."),
    ] {
        let record = remembered(&store, title, body).await?;
        judged_dead_weight(&store, "dream-2", &record, "No reply leaned on it.").await?;
        tokio::time::sleep(Duration::from_millis(3)).await;
        assert!(
            store
                .forget_authored(&porter(), &record, by_the_porter())
                .await?
                .deleted
        );
    }

    let two: Vec<String> = listed(&store, Some(2))
        .await?
        .into_iter()
        .map(|(record, _)| record)
        .collect();

    current.reverse();
    assert_eq!(
        two, current,
        "the two newest verdicts on records that are still current, newest first"
    );
    Ok(())
}
