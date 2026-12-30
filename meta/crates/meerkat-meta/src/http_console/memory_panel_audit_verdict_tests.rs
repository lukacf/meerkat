//! The Memory panel's list of open usage-audit verdicts
//! (`meta/memory/panel/audit_verdicts`) and records that were retired.
//!
//! The list is the queue of records somebody might want to correct. A
//! rewrite or a forget settles the verdicts on the version it retires, so
//! the list no longer holds them. A verdict that nothing settled can still
//! stand open on a retired version: a release that settled none left such
//! verdicts, and a store whose open settles none (a candidate launch's, a
//! store its host opened for itself) reads them as they are. The list
//! leaves out such a verdict when its record was forgotten or purged. The
//! verdict's row and the steward's words in it stay in the realm file until
//! the record is purged, as the forgotten record's own text does; a purge
//! blanks the words.
//!
//! Two cases at the edge of that. An unsettled verdict on an earlier
//! version of a forgotten record, one an update replaced, is listed until a
//! purge blanks that version too. And a verdict that a dream saves on a
//! record after its purge is stored without its words, and is not listed.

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

/// What only the door note and the steward's words about it hold. It is a
/// word and no number: a record's id holds a time in digits, and a number
/// could turn up inside one.
const DOOR_CODE: &str = "kestrel";

/// The steward's words about the door note.
const WORDS_ABOUT_THE_DOOR: &str =
    "No reply leaned on the note that the side door opens with the word kestrel.";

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

/// The one verdict on `record` stands open, whatever became of the record:
/// as a release that settled no verdict left it, and as a store whose open
/// settles none reads it.
fn left_open(store: &SqliteAgentMemoryStore, record: &str) -> RowResult {
    let conn = rusqlite::Connection::open(store.path_for_realm(REALM))?;
    let changed = conn.execute(
        "UPDATE dream_audit_verdicts SET resolved_at_ms = NULL, resolution = NULL \
         WHERE record_id = ?1",
        rusqlite::params![record],
    )?;
    assert_eq!(changed, 1, "one verdict stands on {record}");
    Ok(())
}

/// A rewrite and a forget settle the verdicts on the version they retire,
/// so the list no longer holds them. Where nothing settled such a verdict,
/// the list still leaves out the one on a forgotten record, and holds the
/// one on a version that an update replaced until it is settled. Forgetting
/// erases nothing: the forgotten record's text and the steward's words
/// about it are still in the realm file.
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
    let gone = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    judged_dead_weight(&store, "dream-1", &gone, WORDS_ABOUT_THE_DOOR).await?;
    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([kept.clone(), draft.clone(), gone.clone()])
    );

    store
        .supersede_authored(
            &porter(),
            &draft,
            note("Key rack", "The spare key hangs by the back stairs."),
            by_the_porter(),
        )
        .await?;
    assert!(
        store
            .forget_authored(&porter(), &gone, by_the_porter())
            .await?
            .deleted
    );

    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([kept.clone()]),
        "the rewrite and the forget settled the verdicts on the versions they retired"
    );

    left_open(&store, &draft)?;
    left_open(&store, &gone)?;

    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([kept, draft]),
        "of the verdicts that nothing settled, the one on the forgotten record is not listed"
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

/// A record that has a verdict is forgotten and purged: no column of the
/// realm file holds the steward's words about it, and the list has no row
/// for it, also where nothing settled the verdict.
#[tokio::test]
async fn a_purged_records_verdict_is_not_listed_and_no_column_holds_its_words() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let gone = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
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
    left_open(&store, &gone)?;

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

/// Open verdicts on forgotten records take no place in the list: a list of
/// two is the two newest verdicts on records that are still current,
/// however many newer verdicts stand open on records that were forgotten
/// since.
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
        ("Side door", "The side door opens with the word kestrel."),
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
        left_open(&store, &record)?;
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

/// Where nothing settled the verdicts, the one on an earlier version of a
/// forgotten record, a version an update replaced, is listed with its
/// rationale: that version was replaced, not forgotten, and still holds its
/// text. A purge blanks that version too, and then its verdict leaves the
/// list and no column of the realm file holds the steward's words about
/// either version.
#[tokio::test]
async fn an_unsettled_verdict_on_an_earlier_version_is_listed_until_a_purge_blanks_that_version()
-> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let earlier = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    judged_dead_weight(&store, "dream-1", &earlier, WORDS_ABOUT_THE_DOOR).await?;
    let current = store
        .supersede_authored(
            &porter(),
            &earlier,
            note(
                "Side door",
                "Since March the side door opens with the word kestrel.",
            ),
            by_the_porter(),
        )
        .await?
        .memory_id;
    judged_dead_weight(
        &store,
        "dream-2",
        &current,
        "Still unused: the side door and its word kestrel.",
    )
    .await?;
    assert_eq!(
        records_listed(&store).await?,
        BTreeSet::from([current.clone()]),
        "the update settled the verdict on the version it replaced"
    );
    assert!(
        store
            .forget_authored(&porter(), &current, by_the_porter())
            .await?
            .deleted
    );

    left_open(&store, &earlier)?;
    left_open(&store, &current)?;

    assert_eq!(
        listed(&store, None).await?,
        vec![(earlier.clone(), WORDS_ABOUT_THE_DOOR.to_string())],
        "the list holds the verdict on the earlier version, with its rationale, and not the \
         verdict on the forgotten version"
    );

    let purge = store
        .purge_authored(&porter(), &current, MemoryAuthor::Application)
        .await?;

    assert_eq!(purge.purged_ids, vec![current, earlier]);
    let after = (
        listed(&store, None).await?,
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
    );
    assert_eq!(
        after,
        (Vec::new(), Vec::new()),
        "the rows the list has, and the columns of the realm file that hold the words about \
         either version"
    );
    Ok(())
}

/// A dream that was under way when a record was purged saves its verdict on
/// the purged record afterwards, in words written from what it read before
/// the purge. The verdict's row is stored without those words: the list
/// does not show it, and no column of the realm file holds the words. A
/// verdict of the same save on a record that was forgotten and not purged
/// keeps its words in the file, as that record keeps its text, and one on a
/// record that is still current is listed with its words.
#[tokio::test]
async fn a_verdict_a_dream_saves_on_a_purged_record_is_stored_without_its_words() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let purged = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    let forgotten = remembered(&store, "Back gate", "The back gate sticks in winter.").await?;
    let current = remembered(&store, "Bin day", "The bins go out on Thursday.").await?;
    for record in [&purged, &forgotten] {
        assert!(
            store
                .forget_authored(&porter(), record, by_the_porter())
                .await?
                .deleted
        );
    }
    assert!(
        store
            .purge_authored(&porter(), &purged, MemoryAuthor::Application)
            .await?
            .purged
    );

    let judged = |record: &str, rationale: &str| {
        (
            record.to_string(),
            "dead_weight".to_string(),
            rationale.to_string(),
        )
    };
    store
        .save_dream_audit_verdicts(
            REALM,
            "dream-1",
            vec![
                judged(&purged, WORDS_ABOUT_THE_DOOR),
                judged(&forgotten, "Nobody asked about the gate since spring."),
                judged(&current, "No reply leaned on the bin day."),
            ],
        )
        .await?;

    assert_eq!(
        listed(&store, None).await?,
        vec![(current, "No reply leaned on the bin day.".to_string())],
        "the list holds the verdict on the record that is still current, with its words"
    );
    let verdict_columns_holding = |text: &str| -> RowResult<Vec<String>> {
        Ok(store
            .columns_holding_in_tests(REALM, text)?
            .into_iter()
            .filter(|column| column.starts_with("dream_audit_verdicts."))
            .collect())
    };
    assert_eq!(
        verdict_columns_holding(&purged)?,
        vec!["dream_audit_verdicts.record_id".to_string()],
        "the verdict on the purged record is stored"
    );
    assert_eq!(
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
        Vec::<String>::new(),
        "no column of the realm file holds the words about the purged record"
    );
    assert_eq!(
        verdict_columns_holding("since spring")?,
        vec!["dream_audit_verdicts.rationale".to_string()],
        "the words about the record that was forgotten and not purged are stored"
    );
    Ok(())
}
