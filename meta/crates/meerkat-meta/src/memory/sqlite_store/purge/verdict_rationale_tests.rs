//! A purge and the usage-audit verdicts on the records it blanks.
//!
//! The memory steward's usage audit keeps a rationale, in its own words,
//! for each record it judged dead weight. The words are about the record
//! and can restate it, so a purge blanks them with the record's text: for
//! the record it names and for every earlier version that record replaced.
//! The verdict rows stay, and so does the rationale of a verdict on any
//! other record. Where the record's keeper answered a verdict with a keep,
//! the purge blanks the keeper's reason with the steward's words.

use std::error::Error;

use crate::identity_first::agent_memory::AgentMemoryProvider;
use crate::memory::capabilities::StewardStore;
use crate::memory::records::{MemoryAuthor, MemoryKind, MemoryScope, NewMemoryRecord};
use crate::memory::sqlite_store::SqliteAgentMemoryStore;
use crate::memory::verdicts::{ReadResolution, VerdictResolution};

type RowResult = Result<(), Box<dyn Error>>;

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
async fn remembered(
    store: &SqliteAgentMemoryStore,
    title: &str,
    body: &str,
) -> Result<String, Box<dyn Error>> {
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

/// One verdict row as the realm file holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct VerdictRow {
    run_id: String,
    record_id: String,
    verdict: String,
    rationale: String,
    created_at_ms: i64,
    open: bool,
}

/// Every verdict row of the realm file, by run and record.
fn verdict_rows(store: &SqliteAgentMemoryStore) -> Result<Vec<VerdictRow>, Box<dyn Error>> {
    let conn = rusqlite::Connection::open_with_flags(
        store.path_for_realm(REALM),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut stmt = conn.prepare(
        "SELECT run_id, record_id, verdict, rationale, created_at_ms, resolved_at_ms IS NULL \
         FROM dream_audit_verdicts ORDER BY run_id, record_id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(VerdictRow {
                run_id: row.get(0)?,
                record_id: row.get(1)?,
                verdict: row.get(2)?,
                rationale: row.get(3)?,
                created_at_ms: row.get(4)?,
                open: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Put the words `rationale` back on the verdict on `record`, as a release
/// whose purge blanked no verdict rationale left them.
fn leave_the_rationale(store: &SqliteAgentMemoryStore, record: &str, rationale: &str) -> RowResult {
    let conn = rusqlite::Connection::open(store.path_for_realm(REALM))?;
    let changed = conn.execute(
        "UPDATE dream_audit_verdicts SET rationale = ?1 WHERE record_id = ?2",
        rusqlite::params![rationale, record],
    )?;
    assert_eq!(changed, 1, "one verdict stands on {record}");
    Ok(())
}

/// A purge blanks the rationale of the verdicts on the record it names and
/// on the earlier version that record replaced: no column of the realm file
/// holds the words afterwards. The verdict rows stay as they were in every
/// other column, and the verdict on another record keeps its rationale.
#[tokio::test]
async fn a_purge_blanks_the_rationale_of_the_verdicts_on_the_record_and_on_the_versions_it_replaced()
-> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let first = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    judged_dead_weight(&store, "dream-1", &first, WORDS_ABOUT_THE_DOOR).await?;
    let second = store
        .supersede_authored(
            &porter(),
            &first,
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
        &second,
        "Still unused: the side door and its word kestrel.",
    )
    .await?;
    let kept = remembered(&store, "Bin day", "The bins go out on Thursday.").await?;
    judged_dead_weight(&store, "dream-2", &kept, "No reply leaned on the bin day.").await?;
    assert!(
        store
            .forget_authored(&porter(), &second, by_the_porter())
            .await?
            .deleted
    );
    let before = verdict_rows(&store)?;
    assert_eq!(before.len(), 3, "{before:#?}");

    let purge = store
        .purge_authored(&porter(), &second, MemoryAuthor::Application)
        .await?;

    assert_eq!(purge.purged_ids, vec![second.clone(), first.clone()]);
    assert_eq!(
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
        Vec::<String>::new(),
        "no column of the realm file holds the purged record's words"
    );
    let expected: Vec<VerdictRow> = before
        .iter()
        .map(|row| VerdictRow {
            rationale: if row.record_id == kept {
                row.rationale.clone()
            } else {
                String::new()
            },
            ..row.clone()
        })
        .collect();
    assert_eq!(verdict_rows(&store)?, expected);
    Ok(())
}

/// A purge by a release that blanked no verdict rationale left the
/// steward's words about the purged record in the realm file. A later purge
/// blanks them: a second purge of the same record, which changes no record
/// and answers that, and a purge of any other record of the realm.
#[tokio::test]
async fn a_purge_blanks_the_rationale_an_earlier_purge_left_in_its_realm() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let door = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    judged_dead_weight(&store, "dream-1", &door, WORDS_ABOUT_THE_DOOR).await?;
    assert!(
        store
            .forget_authored(&porter(), &door, by_the_porter())
            .await?
            .deleted
    );
    assert!(
        store
            .purge_authored(&porter(), &door, MemoryAuthor::Application)
            .await?
            .purged
    );
    let left = vec!["dream_audit_verdicts.rationale".to_string()];

    leave_the_rationale(&store, &door, WORDS_ABOUT_THE_DOOR)?;
    assert_eq!(store.columns_holding_in_tests(REALM, DOOR_CODE)?, left);
    let again = store
        .purge_authored(&porter(), &door, MemoryAuthor::Application)
        .await?;
    assert!(!again.purged, "{again:?}");
    assert_eq!(
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
        Vec::<String>::new(),
        "a second purge of the record blanks what the first left"
    );

    leave_the_rationale(&store, &door, WORDS_ABOUT_THE_DOOR)?;
    assert_eq!(store.columns_holding_in_tests(REALM, DOOR_CODE)?, left);
    let bins = remembered(&store, "Bin day", "The bins go out on Thursday.").await?;
    assert!(
        store
            .forget_authored(&porter(), &bins, by_the_porter())
            .await?
            .deleted
    );
    assert!(
        store
            .purge_authored(&porter(), &bins, MemoryAuthor::Application)
            .await?
            .purged
    );
    assert_eq!(
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
        Vec::<String>::new(),
        "a purge of another record of the realm blanks what an earlier purge left"
    );
    Ok(())
}

/// A purge blanks both texts about a record whose verdict its keeper
/// answered with a keep: the steward's rationale and the keeper's reason,
/// each of which can restate the record. The verdict's row stays, kept by
/// its keeper.
#[tokio::test]
async fn a_purge_blanks_the_rationale_and_the_reason_of_a_kept_verdict() -> RowResult {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let door = remembered(
        &store,
        "Side door",
        "The side door opens with the word kestrel.",
    )
    .await?;
    judged_dead_weight(&store, "dream-1", &door, WORDS_ABOUT_THE_DOOR).await?;
    let keep = store
        .keep_record(
            &porter(),
            &door,
            "The night shift still opens the side door with the word kestrel.",
            by_the_porter(),
        )
        .await?
        .ok_or("the record is the porter's")?;
    assert_eq!(keep.settled, 1, "the keep settled the one verdict");
    assert!(
        store
            .forget_authored(&porter(), &door, by_the_porter())
            .await?
            .deleted
    );
    let holding = store.columns_holding_in_tests(REALM, DOOR_CODE)?;
    for column in [
        "dream_audit_verdicts.rationale",
        "dream_audit_verdicts.resolution",
    ] {
        assert!(
            holding.iter().any(|held| held == column),
            "before the purge {column} holds the words: {holding:?}"
        );
    }

    assert!(
        store
            .purge_authored(&porter(), &door, MemoryAuthor::Application)
            .await?
            .purged
    );

    assert_eq!(
        store.columns_holding_in_tests(REALM, DOOR_CODE)?,
        Vec::<String>::new(),
        "no column of the realm file holds the steward's words or the keeper's"
    );
    let rows = store.verdict_rows_in_tests(REALM)?;
    let kept: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row.record_id.as_str(),
                row.rationale.as_str(),
                ReadResolution::of_verdict(row),
            )
        })
        .collect();
    assert_eq!(
        kept,
        vec![(
            door.as_str(),
            "",
            Some(ReadResolution::Typed(VerdictResolution::Kept {
                reason: String::new(),
                resolved_by: by_the_porter(),
            })),
        )],
        "the verdict's row stays, kept by its keeper, without either text"
    );
    Ok(())
}
