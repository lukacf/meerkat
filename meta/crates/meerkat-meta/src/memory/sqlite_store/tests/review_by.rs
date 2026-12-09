//! Review-by times in the bundled store: where they are kept, what a store
//! that never set one does, what a time does to the order of a recall and
//! of a manifest, and what an edit, a forget and a purge do to a time.

use super::*;
use crate::identity_first::agent_memory::{RecordReviewBy, ReviewByOutcome};

const REALM: &str = "team";

/// A time that has passed, and one that has not.
const PAST: u64 = 1_000;
const FUTURE: u64 = 4_102_444_800_000;

fn desk() -> MemoryScope {
    MemoryScope::Identity {
        realm: REALM.to_string(),
        identity: "identity:desk".to_string(),
    }
}

fn ledger() -> MemoryScope {
    MemoryScope::Identity {
        realm: REALM.to_string(),
        identity: "identity:ledger".to_string(),
    }
}

/// The member whose own scope [`desk`] is.
fn member() -> MemoryAuthor {
    MemoryAuthor::Agent {
        identity: "identity:desk".to_string(),
    }
}

fn fact(title: &str, body: &str) -> NewMemoryRecord {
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

/// A record of `scope` written by the host, created and updated at `at_ms`
/// so that the order of two records never rests on the clock.
async fn remembered(
    store: &SqliteAgentMemoryStore,
    scope: &MemoryScope,
    title: &str,
    body: &str,
    at_ms: u64,
) -> Result<MemoryId, Box<dyn Error>> {
    let receipt = store
        .remember_authored(scope, fact(title, body), MemoryAuthor::Application)
        .await?;
    assert_eq!(receipt.status, RecordStatus::Active);
    let id = receipt.memory_id.clone();
    store.with_realm_conn(REALM, |conn| {
        conn.execute(
            "UPDATE records SET created_at_ms = ?1, updated_at_ms = ?1 WHERE memory_id = ?2",
            params![at_ms as i64, id],
        )
        .map_err(sql_err)?;
        Ok(())
    })?;
    Ok(receipt.memory_id)
}

/// Three records of [`desk`], the first the newest: a recall that selects
/// the newest records answers them in this order.
async fn three_records(store: &SqliteAgentMemoryStore) -> Result<[MemoryId; 3], Box<dyn Error>> {
    let newest = remembered(
        store,
        &desk(),
        "Harbour office",
        "The harbour office opens at nine.",
        3_000,
    )
    .await?;
    let middle = remembered(
        store,
        &desk(),
        "Harbour ferry",
        "The harbour ferry leaves at ten.",
        2_000,
    )
    .await?;
    let oldest = remembered(
        store,
        &desk(),
        "Harbour crane",
        "The harbour crane is serviced in May.",
        1_000,
    )
    .await?;
    Ok([newest, middle, oldest])
}

fn recall_request(
    query: Option<&str>,
    max_entries: usize,
) -> Result<AgentMemoryRecallRequest, Box<dyn Error>> {
    Ok(AgentMemoryRecallRequest {
        identity: AgentIdentity::parse("identity:desk")?,
        realm: REALM.to_string(),
        query_text: query.map(str::to_string),
        query_terms: Vec::new(),
        selection: if query.is_some() {
            AgentMemorySelection::Contextual
        } else {
            AgentMemorySelection::Always
        },
        max_entries,
    })
}

/// The ids a recall of [`desk`] answers, in its order.
async fn recalled(
    store: &SqliteAgentMemoryStore,
    query: Option<&str>,
    max_entries: usize,
) -> Result<Vec<MemoryId>, Box<dyn Error>> {
    Ok(store
        .recall_in_scope(&desk(), recall_request(query, max_entries)?)
        .await?
        .into_iter()
        .map(|record| record.memory_id)
        .collect())
}

/// The ids a manifest of [`desk`] lists, in its order.
async fn listed(
    store: &SqliteAgentMemoryStore,
    tier: ManifestTier,
) -> Result<Vec<MemoryId>, Box<dyn Error>> {
    Ok(store
        .manifest(&[desk()], tier)
        .await?
        .into_iter()
        .map(|meta| meta.id)
        .collect())
}

/// The names of a realm file's tables and indexes, and the rows of its
/// schema ledger as `(domain, version)`.
type CatalogAndLedger = (Vec<String>, Vec<(String, i64)>);

/// A row of the side table as it is stored:
/// `(record_id, revision_id, review_by_ms)`.
type SideRow = (String, String, i64);

/// The names of the tables and indexes of the realm file that are not
/// SQLite's own, and the rows of its schema ledger.
fn catalog_and_ledger(store: &SqliteAgentMemoryStore) -> Result<CatalogAndLedger, Box<dyn Error>> {
    Ok(store.with_realm_conn(REALM, |conn| {
        let mut names: Vec<String> = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT name FROM sqlite_master \
                     WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
                )
                .map_err(sql_err)?;
            let rows = stmt.query_map([], |row| row.get(0)).map_err(sql_err)?;
            for row in rows {
                names.push(row.map_err(sql_err)?);
            }
        }
        let mut ledger: Vec<(String, i64)> = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
                .map_err(sql_err)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(sql_err)?;
            for row in rows {
                ledger.push(row.map_err(sql_err)?);
            }
        }
        Ok((names, ledger))
    })?)
}

/// The rows of the side table as `(record_id, revision_id, review_by_ms)`,
/// read as they are stored. Only for a file that holds the table.
fn side_rows(store: &SqliteAgentMemoryStore) -> Result<Vec<SideRow>, Box<dyn Error>> {
    Ok(store.with_realm_conn(REALM, |conn| {
        let mut stmt = conn
            .prepare(
                "SELECT record_id, revision_id, review_by_ms FROM memory_review_by \
                 ORDER BY record_id",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)
    })?)
}

/// What `set_review_by` set, when it set something.
fn set(outcome: ReviewByOutcome) -> Result<(MemoryId, Option<u64>), Box<dyn Error>> {
    match outcome {
        ReviewByOutcome::Set {
            record_id,
            review_by_ms,
        } => Ok((record_id, review_by_ms)),
        other => Err(format!("the time was not set: {other:?}").into()),
    }
}

/// The names of the files of the store's directory.
fn files_of(dir: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let mut names: Vec<String> = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<Result<_, _>>()?;
    names.sort();
    Ok(names)
}

/// A store this build wrote with no time set, opened again and read by
/// this build, is byte for byte the file it was, and its directory holds no
/// file it did not hold.
///
/// What this row does not show: that the first open of a file an earlier
/// release wrote leaves that file as it was. The file here is written by
/// this build, so whatever its open makes is in the file before the bytes
/// are read for the comparison: a build whose open made the side storage
/// would pass this row. The row over a store that release wrote is
/// `opening_and_reading_a_released_store_leaves_its_file_byte_for_byte`.
/// That an open and a read make no side storage is also held by
/// `a_store_that_never_set_a_time_creates_no_side_storage_and_answers_as_before`,
/// which reads the catalog and the ledger of such a store.
#[tokio::test]
async fn opening_again_and_reading_a_store_without_times_leaves_its_file_byte_for_byte()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let (realm_file, [newest, middle, oldest]) = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let ids = three_records(&store).await?;
        (store.path_for_realm(REALM), ids)
    };
    let written = fs::read(&realm_file)?;
    let files = files_of(dir.path())?;

    {
        let reader = SqliteAgentMemoryStore::open(dir.path())?;
        assert_eq!(
            recalled(&reader, None, 8).await?,
            vec![newest.clone(), middle.clone(), oldest.clone()]
        );
        assert_eq!(recalled(&reader, Some("harbour ferry"), 8).await?.len(), 3);
        assert_eq!(listed(&reader, ManifestTier::Full).await?.len(), 3);
        assert_eq!(listed(&reader, ManifestTier::WorkingSet(4)).await?.len(), 3);
        assert!(reader.read_whole(&desk(), &newest).await?.is_some());
        assert_eq!(
            reader.review_by_of(&desk()).await?,
            Vec::<RecordReviewBy>::new()
        );
    }

    assert_eq!(files_of(dir.path())?, files, "no file was made");
    assert!(
        fs::read(&realm_file)? == written,
        "the realm file differs from the file that was written"
    );
    Ok(())
}

/// The realm database of the release before review-by times, as its
/// published stdio gateway wrote it: three records of one identity, the
/// first of them edited once. This is the dump of that database in the form
/// Python's `sqlite3` module gives (`Connection.iterdump()`), taken from a
/// copy of the realm file and its write-ahead log. The file was in WAL mode
/// with pages of 4096 bytes, and its user version, application id,
/// auto-vacuum mode and encoding were SQLite's defaults.
///
/// Provenance: the `rpc_gateway` binary of Meerkat Meta 0.9.21 for
/// `x86_64-unknown-linux-gnu`
/// (sha256 `e80deef8a5d66d54d1a2f72fa77c1d9962697736bd203b40869e0f4389af4dde`),
/// started on an empty state directory and driven through the Python SDK:
/// `remember_agent_memory` three times, then `update_agent_memory` on the
/// first record. Dumped by Python's `sqlite3` module over SQLite 3.53.1.
const RELEASED_REALM_DUMP: &str = r#"
BEGIN TRANSACTION;
CREATE TABLE audit (
    audit_id      INTEGER PRIMARY KEY AUTOINCREMENT,
    stage_token   TEXT NOT NULL,
    op_index      INTEGER NOT NULL,
    op_kind       TEXT NOT NULL,
    memory_id     TEXT,
    detail        TEXT NOT NULL,
    applied_at_ms INTEGER NOT NULL
);
INSERT INTO "audit" VALUES(1,'set-aside-first-start/review-by-two-builds',0,'set_aside_summary',NULL,'{"author":{"author":"application"},"mob":"review-by-two-builds","names":0,"op":"set_aside_summary","records":0}',1796767197337);
INSERT INTO "audit" VALUES(2,'direct-1796767197387192013-a3dc4-0',0,'create','mem-1796767197387230281-a3dc4-0-873bcdb963c0d8a3','{"author":{"author":"application"},"op":"create","quarantined":null,"rationale":null}',1796767197387);
INSERT INTO "audit" VALUES(3,'direct-1796767197391772985-a3dc4-1',0,'create','mem-1796767197391831542-a3dc4-1-cc39624cdc3d9298','{"author":{"author":"application"},"op":"create","quarantined":null,"rationale":null}',1796767197391);
INSERT INTO "audit" VALUES(4,'direct-1796767197396913205-a3dc4-2',0,'create','mem-1796767197396955128-a3dc4-2-9ae02a10388dea30','{"author":{"author":"application"},"op":"create","quarantined":null,"rationale":null}',1796767197396);
INSERT INTO "audit" VALUES(5,'direct-1796767197401259294-a3dc4-3',0,'supersede','mem-1796767197401359064-a3dc4-3-bde3cfcc39822934','{"author":{"author":"application"},"op":"supersede","quarantined":null,"rationale":null}',1796767197401);
CREATE TABLE dream_audit_verdicts (
    run_id         TEXT NOT NULL,
    record_id      TEXT NOT NULL,
    verdict        TEXT NOT NULL,
    rationale      TEXT NOT NULL,
    created_at_ms  INTEGER NOT NULL,
    resolved_at_ms INTEGER,
    resolution     TEXT,
    PRIMARY KEY (run_id, record_id)
);
CREATE TABLE dream_runs (
    run_id          TEXT PRIMARY KEY,
    partition_label TEXT NOT NULL DEFAULT 'realm',
    started_at_ms   INTEGER NOT NULL,
    completed_at_ms INTEGER NOT NULL,
    ops_committed   INTEGER NOT NULL,
    detail          TEXT NOT NULL
);
CREATE TABLE injections (
    injection_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    record_id     TEXT NOT NULL,
    identity      TEXT NOT NULL,
    session_key   TEXT,
    surface       TEXT NOT NULL,
    at_ms         INTEGER NOT NULL
);
CREATE TABLE meerkat_schema (
    domain TEXT PRIMARY KEY,
    version INTEGER NOT NULL
);
INSERT INTO "meerkat_schema" VALUES('meta-memory',3);
CREATE TABLE pending_harvests (
    identity      TEXT NOT NULL,
    session_key   TEXT,
    cause         TEXT NOT NULL,
    retired_at_ms INTEGER NOT NULL,
    status        TEXT NOT NULL DEFAULT 'pending',
    PRIMARY KEY (identity, retired_at_ms)
);
CREATE TABLE pending_promotions (
    pending_id     TEXT PRIMARY KEY,
    stage_token    TEXT NOT NULL,
    record_id      TEXT NOT NULL,
    scope_kind     TEXT NOT NULL,
    scope_key      TEXT NOT NULL,
    rationale      TEXT,
    status         TEXT NOT NULL DEFAULT 'pending',
    created_at_ms  INTEGER NOT NULL,
    resolved_at_ms INTEGER
);
CREATE TABLE proposals (
    proposal_id   TEXT PRIMARY KEY,
    scope_kind    TEXT NOT NULL,
    scope_key     TEXT NOT NULL,
    record        TEXT NOT NULL,
    author        TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'pending',
    created_at_ms INTEGER NOT NULL,
    -- §10.1: quarantine decision captured AT PROPOSE TIME (the taint
    -- tracker is in-memory and session-sticky; re-deriving at dream time
    -- both under- and over-quarantines). NULL = clean at propose time.
    taint         TEXT
);
CREATE TABLE records (
    memory_id       TEXT PRIMARY KEY,
    scope_kind      TEXT NOT NULL,
    scope_key       TEXT NOT NULL,
    kind            TEXT NOT NULL,
    title           TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    body            TEXT NOT NULL,
    tags            TEXT NOT NULL DEFAULT '[]',
    provenance      TEXT NOT NULL,
    trust           TEXT NOT NULL,
    status_kind     TEXT NOT NULL,
    status_detail   TEXT,
    supersedes      TEXT,
    derived_from    TEXT NOT NULL DEFAULT '[]',
    working_set_rank INTEGER,
    rank_set_at_ms  INTEGER,
    content_hash    TEXT NOT NULL,
    created_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL,
    usage_stats     TEXT NOT NULL DEFAULT '{}',
    tombstoned_at_ms INTEGER,
    -- §10.2 durable taint marker: 1 when the record landed quarantined or
    -- descends from a record that did. Survives the tombstone that a
    -- quarantine release applies to the origin (which erases the
    -- `quarantined` status), so the transitive ceiling holds forever.
    ever_quarantined INTEGER NOT NULL DEFAULT 0
);
INSERT INTO "records" VALUES('mem-1796767197387230281-a3dc4-0-873bcdb963c0d8a3','identity','identity:harbour-desk','fact','Harbour crane','','The harbour crane is serviced in May.','[]','{"evidence":[],"author":{"author":"application"}}','agent_observed','superseded','mem-1796767197401359064-a3dc4-3-bde3cfcc39822934',NULL,'[]',NULL,NULL,'96ec8b82303284ff1a4b7c2ef37d14cd9818b6f95b335c13c4c75810a45882d1',1796767197387,1796767197401,'{"injected_count":0,"explicit_recall_count":0,"judged_useful_count":0}',NULL,0);
INSERT INTO "records" VALUES('mem-1796767197391831542-a3dc4-1-cc39624cdc3d9298','identity','identity:harbour-desk','fact','Harbour ferry','','The harbour ferry leaves at ten.','[]','{"evidence":[],"author":{"author":"application"}}','agent_observed','active',NULL,NULL,'[]',NULL,NULL,'dbd515c48a5ab2132d8b5e519c406765f9f90a2c4c047aca3e0f1cd7537c2009',1796767197391,1796767197391,'{"injected_count":0,"explicit_recall_count":0,"judged_useful_count":0}',NULL,0);
INSERT INTO "records" VALUES('mem-1796767197396955128-a3dc4-2-9ae02a10388dea30','identity','identity:harbour-desk','fact','Harbour office','','The harbour office opens at nine.','[]','{"evidence":[],"author":{"author":"application"}}','agent_observed','active',NULL,NULL,'[]',NULL,NULL,'280e200892f0750d18e21b2aed9f5bb5118afc5b26272349758c679af34dfcfc',1796767197396,1796767197396,'{"injected_count":0,"explicit_recall_count":0,"judged_useful_count":0}',NULL,0);
INSERT INTO "records" VALUES('mem-1796767197401359064-a3dc4-3-bde3cfcc39822934','identity','identity:harbour-desk','fact','Harbour crane','','The harbour crane is serviced in June.','[]','{"evidence":[],"author":{"author":"application"}}','agent_observed','active',NULL,'mem-1796767197387230281-a3dc4-0-873bcdb963c0d8a3','[]',NULL,NULL,'7e52481e894299f0bd35b8a4fe5fd5fae0c9b5abb3964d3e1dd72b14ac1d55af',1796767197401,1796767197401,'{"injected_count":0,"explicit_recall_count":0,"judged_useful_count":0}',NULL,0);
CREATE TABLE stage (
    token         TEXT PRIMARY KEY,
    batch         TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX records_scope_idx
    ON records(scope_kind, scope_key, status_kind);
CREATE INDEX records_scope_hash_idx
    ON records(scope_kind, scope_key, content_hash);
CREATE INDEX injections_record_idx
    ON injections(record_id, at_ms);
CREATE INDEX dream_runs_completed
    ON dream_runs(completed_at_ms DESC);
CREATE INDEX dream_audit_verdicts_open
    ON dream_audit_verdicts(record_id, resolved_at_ms);
DELETE FROM "sqlite_sequence";
INSERT INTO "sqlite_sequence" VALUES('audit',5);
COMMIT;
"#;

/// The realm and the identity of [`RELEASED_REALM_DUMP`].
const RELEASED_REALM: &str = "default";
const RELEASED_IDENTITY: &str = "identity:harbour-desk";

/// The store directory of that release in `dir`: the realm file with every
/// object and row of [`RELEASED_REALM_DUMP`], in WAL mode with its log
/// merged, and the lock file that release keeps beside it. The pages are
/// laid out by this build's SQLite; what they hold is the release's.
///
/// The release's gateway leaves its log beside the realm file when it shuts
/// down: the file this dump was taken from stood at 4,096 bytes beside a
/// log of 218,392. The fixture merges the log, so that a close cannot
/// change the realm file by merging it.
fn released_store_dir(dir: &Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let realm_file = dir.join(format!("{RELEASED_REALM}.sqlite3"));
    {
        let conn = rusqlite::Connection::open(&realm_file)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        assert_eq!(mode, "wal");
        conn.execute_batch(RELEASED_REALM_DUMP)?;
    }
    fs::write(dir.join(format!("{RELEASED_REALM}.sqlite3.mfence")), b"")?;
    Ok(realm_file)
}

/// A store of the release before review-by times, opened and read by this
/// build, is byte for byte the file it was, and its directory holds no file
/// it did not hold. So a build that only opens and reads a directory that
/// release still runs from leaves that release its store.
///
/// The store is not written by this build: it holds what the published
/// gateway of that release wrote ([`RELEASED_REALM_DUMP`]). So a build in
/// which this open made the side storage, or changed anything else in the
/// file, fails here. That the comparison sees the side storage is shown at
/// the end: the first stored time makes it, and the file is then another.
///
/// The open is that of a store no launch has told what it serves, which is
/// the open a candidate launch's store makes: it settles no usage-audit
/// verdict as it opens. The store of the launch that speaks for its
/// composition (`serve_a_launch(true)`) settles them at its open, and no
/// row here opens a released store that way.
#[tokio::test]
async fn opening_and_reading_a_released_store_leaves_its_file_byte_for_byte()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let realm_file = released_store_dir(dir.path())?;
    let written = fs::read(&realm_file)?;
    let files = files_of(dir.path())?;
    assert_eq!(
        files,
        vec![
            format!("{RELEASED_REALM}.sqlite3"),
            format!("{RELEASED_REALM}.sqlite3.mfence"),
        ],
        "the realm file with its log merged, and the lock file"
    );
    let scope = MemoryScope::Identity {
        realm: RELEASED_REALM.to_string(),
        identity: RELEASED_IDENTITY.to_string(),
    };
    let request = AgentMemoryRecallRequest {
        identity: AgentIdentity::parse(RELEASED_IDENTITY)?,
        realm: RELEASED_REALM.to_string(),
        query_text: None,
        query_terms: Vec::new(),
        selection: AgentMemorySelection::Always,
        max_entries: 8,
    };

    let crane = {
        let reader = SqliteAgentMemoryStore::open(dir.path())?;
        assert_eq!(reader.path_for_realm(RELEASED_REALM), realm_file);
        let recalled = reader.recall_in_scope(&scope, request.clone()).await?;
        assert_eq!(
            recalled
                .iter()
                .map(|record| (record.title.as_str(), record.body.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("Harbour crane", "The harbour crane is serviced in June."),
                ("Harbour office", "The harbour office opens at nine."),
                ("Harbour ferry", "The harbour ferry leaves at ten."),
            ],
            "the release's records, the one it edited last first"
        );
        assert_eq!(
            reader
                .manifest(std::slice::from_ref(&scope), ManifestTier::Full)
                .await?
                .len(),
            3
        );
        assert_eq!(
            reader
                .manifest(std::slice::from_ref(&scope), ManifestTier::WorkingSet(4))
                .await?
                .len(),
            3
        );
        assert!(
            reader
                .read_whole(&scope, &recalled[0].memory_id)
                .await?
                .is_some()
        );
        assert_eq!(
            reader.review_by_of(&scope).await?,
            Vec::<RecordReviewBy>::new()
        );
        recalled[0].memory_id.clone()
    };

    assert_eq!(files_of(dir.path())?, files, "no file was made");
    assert!(
        fs::read(&realm_file)? == written,
        "the realm file differs from the file the release left"
    );

    // The comparison is one the side storage fails: the first stored time
    // makes it, and the file is no longer the release's.
    {
        let writer = SqliteAgentMemoryStore::open(dir.path())?;
        set(writer
            .set_review_by(&scope, &crane, Some(FUTURE), MemoryAuthor::Application)
            .await?)?;
    }
    assert!(
        fs::read(&realm_file)? != written,
        "a file that holds the side storage is told from the release's"
    );
    Ok(())
}

/// A store in which no time was ever set is the file the release before
/// review-by times wrote: opening it, recalling, listing and asking for the
/// times create no table and no ledger row, and the answers are, byte for
/// byte, the records in the order they always had. A call that sets nothing
/// (a clear, a refusal, a time the write gate holds) creates nothing either.
#[tokio::test]
async fn a_store_that_never_set_a_time_creates_no_side_storage_and_answers_as_before()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    let before = catalog_and_ledger(&store)?;
    assert_eq!(
        before.1,
        vec![("meta-memory".to_string(), 3)],
        "the ledger of a store without times names the memory domain alone"
    );

    let recall = store
        .recall_in_scope(&desk(), recall_request(None, 8)?)
        .await?;
    assert_eq!(
        serde_json::to_string(&recall)?,
        format!(
            "[{{\"memory_id\":\"{newest}\",\"title\":\"Harbour office\",\"body\":\"The harbour \
             office opens at nine.\",\"tags\":[],\"created_at_ms\":3000,\"updated_at_ms\":3000}},\
             {{\"memory_id\":\"{middle}\",\"title\":\"Harbour ferry\",\"body\":\"The harbour \
             ferry leaves at ten.\",\"tags\":[],\"created_at_ms\":2000,\"updated_at_ms\":2000}},\
             {{\"memory_id\":\"{oldest}\",\"title\":\"Harbour crane\",\"body\":\"The harbour \
             crane is serviced in May.\",\"tags\":[],\"created_at_ms\":1000,\"updated_at_ms\":1000}}]"
        )
    );
    assert_eq!(
        recalled(&store, Some("harbour ferry"), 8).await?,
        vec![middle.clone(), newest.clone(), oldest.clone()],
        "the record that matches both words first, then the newer of the others"
    );
    assert_eq!(
        listed(&store, ManifestTier::Full).await?,
        vec![newest.clone(), middle.clone(), oldest.clone()]
    );
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(1)).await?,
        vec![newest.clone(), middle.clone()]
    );
    assert_eq!(
        store.review_by_of(&desk()).await?,
        Vec::<RecordReviewBy>::new()
    );

    // A clear where no time was ever set clears nothing and makes nothing.
    assert_eq!(
        set(store
            .set_review_by(&desk(), &newest, None, MemoryAuthor::Application)
            .await?)?,
        (newest.clone(), None)
    );
    // A refusal makes nothing.
    assert!(
        store
            .set_review_by(&ledger(), &newest, Some(PAST), MemoryAuthor::Application)
            .await
            .is_err()
    );
    // A time the write gate holds makes nothing.
    store.set_llm_write_gate(Arc::new(AlwaysQuarantine));
    assert!(matches!(
        store
            .set_review_by(&desk(), &newest, Some(PAST), member())
            .await?,
        ReviewByOutcome::Held { .. }
    ));

    assert_eq!(
        catalog_and_ledger(&store)?,
        before,
        "no table, no index and no ledger row was made"
    );
    Ok(())
}

/// The first time that is set makes the side storage: one table and one
/// ledger row, beside the memory domain's and apart from it. The table's
/// name is none of the names the memory domain owns, nothing in the file is
/// a trigger, and the table holds no foreign key.
#[tokio::test]
async fn the_first_time_that_is_set_makes_the_side_storage_apart_from_the_memory_tables()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, _, _] = three_records(&store).await?;
    let (before, _) = catalog_and_ledger(&store)?;

    set(store
        .set_review_by(&desk(), &newest, Some(FUTURE), MemoryAuthor::Application)
        .await?)?;

    let (after, ledger) = catalog_and_ledger(&store)?;
    let made: Vec<&String> = after.iter().filter(|name| !before.contains(name)).collect();
    assert_eq!(made, vec!["memory_review_by"], "one table and nothing else");
    assert_eq!(
        ledger,
        vec![
            ("meta-memory".to_string(), 3),
            ("meta-memory-review-by".to_string(), 1),
        ]
    );
    assert_eq!(
        META_MEMORY_DOMAIN.owned_objects.len(),
        14,
        "the memory domain owns the fourteen objects it was released with"
    );
    for made in &made {
        assert!(
            META_MEMORY_DOMAIN
                .owned_objects
                .iter()
                .all(|released| released.name != made.as_str()),
            "'{made}' is a name of the memory domain"
        );
    }
    store.with_realm_conn(REALM, |conn| {
        let triggers: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'trigger'",
                [],
                |row| row.get(0),
            )
            .map_err(sql_err)?;
        assert_eq!(
            triggers, 0,
            "no trigger touches a memory table or the ledger"
        );
        let foreign_keys: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_foreign_key_list('memory_review_by')",
                [],
                |row| row.get(0),
            )
            .map_err(sql_err)?;
        assert_eq!(
            foreign_keys, 0,
            "the side table holds no key into a memory table"
        );
        Ok(())
    })?;
    Ok(())
}

/// A realm file that holds the side storage is opened by the release
/// before review-by times, which never looks at it. That release's open of
/// a realm file is the memory domain's check, and it is run here with the
/// domain as it was released: this change leaves the domain's definition
/// alone, which the row pins by its version and the names of its fourteen
/// objects. The check reads the ledger row of its own name and the objects
/// of its own names only. A store opened on the directory again reads its
/// records and its times. It is the released open's own statements, not a
/// run of the released binary.
#[tokio::test]
async fn a_file_with_the_side_storage_passes_the_memory_domains_checks_and_opens_again()
-> Result<(), Box<dyn Error>> {
    assert_eq!(META_MEMORY_DOMAIN.name, "meta-memory");
    assert_eq!(
        META_MEMORY_DOMAIN
            .migrations
            .iter()
            .map(|migration| migration.version)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(
        META_MEMORY_DOMAIN
            .owned_objects
            .iter()
            .map(|object| object.name)
            .collect::<Vec<_>>(),
        vec![
            "records",
            "records_scope_idx",
            "records_scope_hash_idx",
            "proposals",
            "audit",
            "stage",
            "injections",
            "injections_record_idx",
            "pending_harvests",
            "pending_promotions",
            "dream_runs",
            "dream_runs_completed",
            "dream_audit_verdicts",
            "dream_audit_verdicts_open",
        ]
    );
    let dir = tempfile::tempdir()?;
    let [newest, middle, oldest] = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let ids = three_records(&store).await?;
        set(store
            .set_review_by(&desk(), &ids[0], Some(PAST), MemoryAuthor::Application)
            .await?)?;
        store.with_realm_conn(REALM, |conn| {
            assert_eq!(
                meerkat_sqlite::preflight_domain_version(conn, &META_MEMORY_DOMAIN)
                    .map_err(sqlite_store_err)?,
                Some(3)
            );
            meerkat_sqlite::apply_domain_migrations(conn, &META_MEMORY_DOMAIN)
                .map_err(sqlite_store_err)?;
            Ok(())
        })?;
        ids
    };

    let reopened = SqliteAgentMemoryStore::open(dir.path())?;
    assert_eq!(
        recalled(&reopened, None, 8).await?,
        vec![middle, oldest, newest.clone()],
        "the records, the one past its time last"
    );
    let times = reopened.review_by_of(&desk()).await?;
    assert_eq!(times.len(), 1);
    assert_eq!(times[0].record_id, newest);
    assert_eq!(times[0].review_by_ms, PAST);
    Ok(())
}

/// A time is set, moved and cleared, and a read names the record, its
/// active revision, the time and who set it.
#[tokio::test]
async fn a_time_is_set_moved_and_cleared() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, _] = three_records(&store).await?;

    assert_eq!(
        set(store
            .set_review_by(&desk(), &newest, Some(FUTURE), member())
            .await?)?,
        (newest.clone(), Some(FUTURE))
    );
    let times = store.review_by_of(&desk()).await?;
    assert_eq!(times.len(), 1);
    assert_eq!(times[0].record_id, newest);
    assert_eq!(times[0].revision_id, newest);
    assert_eq!(times[0].review_by_ms, FUTURE);
    assert_eq!(times[0].set_by, member());
    assert!(times[0].set_at_ms > 0);

    // Moved by another author: one row still, with the new time and author.
    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;
    set(store
        .set_review_by(&desk(), &middle, Some(FUTURE), MemoryAuthor::Application)
        .await?)?;
    let times = store.review_by_of(&desk()).await?;
    let mut expected = vec![(newest.clone(), PAST), (middle.clone(), FUTURE)];
    expected.sort();
    assert_eq!(
        times
            .iter()
            .map(|time| (time.record_id.clone(), time.review_by_ms))
            .collect::<Vec<_>>(),
        expected,
        "in the order of the records' ids"
    );
    assert!(
        times
            .iter()
            .all(|time| time.set_by == MemoryAuthor::Application)
    );

    // Cleared: the row is gone, the other stays.
    assert_eq!(
        set(store
            .set_review_by(&desk(), &newest, None, MemoryAuthor::Application)
            .await?)?,
        (newest, None)
    );
    assert_eq!(
        side_rows(&store)?,
        vec![(middle.clone(), middle, FUTURE as i64)]
    );
    Ok(())
}

/// A record whose time has passed is recalled after the others, in the
/// order the others and it would have had; it is still recalled where the
/// recall has room for it, and it is the first to fall out where it has
/// not. A time that has not passed changes nothing.
#[tokio::test]
async fn a_record_past_its_time_is_recalled_after_the_others() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    let in_order = vec![newest.clone(), middle.clone(), oldest.clone()];

    set(store
        .set_review_by(&desk(), &oldest, Some(FUTURE), MemoryAuthor::Application)
        .await?)?;
    assert_eq!(
        recalled(&store, None, 8).await?,
        in_order,
        "a time that has not passed moves nothing"
    );

    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;
    assert_eq!(
        recalled(&store, None, 8).await?,
        vec![middle.clone(), oldest.clone(), newest.clone()]
    );
    assert_eq!(
        recalled(&store, None, 2).await?,
        vec![middle.clone(), oldest.clone()],
        "the record past its time is the one a short recall leaves out"
    );
    // By a query: the record past its time matches best and still comes
    // last. On a store without times the same query answers the ferry
    // record first.
    set(store
        .set_review_by(&desk(), &middle, Some(PAST), MemoryAuthor::Application)
        .await?)?;
    set(store
        .set_review_by(&desk(), &newest, None, MemoryAuthor::Application)
        .await?)?;
    assert_eq!(
        recalled(&store, Some("harbour ferry"), 8).await?,
        vec![newest.clone(), oldest.clone(), middle.clone()]
    );
    // The whole records a member's recall reads come in the same order.
    let whole: Vec<MemoryId> = store
        .recall_whole(&desk(), recall_request(None, 8)?)
        .await?
        .into_iter()
        .map(|whole| whole.record.id)
        .collect();
    assert_eq!(whole, vec![newest, oldest, middle]);
    Ok(())
}

/// A manifest lists a record whose time has passed after the others: the
/// full tier keeps every row, and the working set, which is bounded, lets
/// such a record fall out first. A rank does not keep it in front.
#[tokio::test]
async fn a_record_past_its_time_is_listed_after_the_others() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;

    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;
    assert_eq!(
        listed(&store, ManifestTier::Full).await?,
        vec![middle.clone(), oldest.clone(), newest.clone()]
    );
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(1)).await?,
        vec![middle.clone(), oldest.clone()],
        "two rows at most: the record past its time is the one left out"
    );
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(2)).await?,
        vec![middle.clone(), oldest.clone(), newest.clone()],
        "with room for it, it is listed, last"
    );

    // Ranked first of all, and ranked after its last change: without a time
    // it would come first in both tiers.
    store.with_realm_conn(REALM, |conn| {
        conn.execute(
            "UPDATE records SET working_set_rank = 1, rank_set_at_ms = 9000 WHERE memory_id = ?1",
            params![newest],
        )
        .map_err(sql_err)?;
        Ok(())
    })?;
    assert_eq!(
        listed(&store, ManifestTier::Full).await?,
        vec![middle.clone(), oldest.clone(), newest.clone()]
    );
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(2)).await?,
        vec![middle.clone(), oldest.clone(), newest.clone()]
    );
    set(store
        .set_review_by(&desk(), &newest, None, MemoryAuthor::Application)
        .await?)?;
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(2)).await?,
        vec![newest, middle, oldest],
        "without its time the ranked record comes first"
    );
    Ok(())
}

/// A time belongs to the record, not to one revision: after an edit the
/// time is the edited record's, and a read names the new active revision.
#[tokio::test]
async fn a_time_stays_with_its_record_across_an_edit() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;

    let edited = store
        .edit_authored(
            &desk(),
            &newest,
            MemoryRecordEdit {
                title: Some("Harbour office hours".to_string()),
                ..MemoryRecordEdit::default()
            },
            MemoryAuthor::Application,
        )
        .await?;
    assert_eq!(edited.memory_id, newest, "the record keeps its id");
    let active = store
        .read_whole(&desk(), &newest)
        .await?
        .ok_or("the edited record")?
        .record
        .id;
    assert_ne!(active, newest, "the edit stored a new revision");

    let times = store.review_by_of(&desk()).await?;
    assert_eq!(times.len(), 1);
    assert_eq!(times[0].record_id, newest);
    assert_eq!(times[0].revision_id, active);
    assert_eq!(times[0].review_by_ms, PAST);
    assert_eq!(
        recalled(&store, None, 8).await?,
        vec![middle, oldest, active],
        "the edited record is the newest and still comes last"
    );
    Ok(())
}

/// The same for an edit by a release that knows nothing of times. Its edit
/// is written here as that release writes one: a new row that supersedes
/// the active one, and the active row marked superseded by it. It never
/// touches the side table.
#[tokio::test]
async fn a_time_stays_with_its_record_across_an_edit_by_a_release_without_times()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;

    let second = "mem-second-revision".to_string();
    let third = "mem-third-revision".to_string();
    store.with_realm_conn(REALM, |conn| {
        for (prior, revision, at_ms) in [(&newest, &second, 4_000_i64), (&second, &third, 5_000_i64)] {
            conn.execute(
                &format!(
                    "INSERT INTO records ({RECORD_COLUMNS}) \
                     SELECT ?2, scope_kind, scope_key, kind, title, description, body || ' Edited.', \
                     tags, provenance, trust, 'active', NULL, ?1, derived_from, working_set_rank, \
                     rank_set_at_ms, content_hash || ?2, created_at_ms, ?3, usage_stats, NULL, \
                     ever_quarantined FROM records WHERE memory_id = ?1"
                ),
                params![prior, revision, at_ms],
            )
            .map_err(sql_err)?;
            conn.execute(
                "UPDATE records SET status_kind = 'superseded', status_detail = ?2 \
                 WHERE memory_id = ?1",
                params![prior, revision],
            )
            .map_err(sql_err)?;
        }
        Ok(())
    })?;
    assert_eq!(
        side_rows(&store)?,
        vec![(newest.clone(), newest.clone(), PAST as i64)],
        "the row still names the revision the time was set on"
    );

    let times = store.review_by_of(&desk()).await?;
    assert_eq!(times.len(), 1);
    assert_eq!(times[0].record_id, newest);
    assert_eq!(times[0].revision_id, third, "two edits later");
    assert_eq!(
        recalled(&store, None, 8).await?,
        vec![middle, oldest, third]
    );
    Ok(())
}

/// A record that is forgotten loses its time, by its record id or by the id
/// of its active revision. A forget of an earlier revision by that
/// revision's own id withdraws that revision only: the record keeps its
/// time, though the row's pointer now names a withdrawn revision.
#[tokio::test]
async fn a_forgotten_record_loses_its_time_and_a_withdrawn_revision_does_not_take_it()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    for id in [&newest, &middle, &oldest] {
        set(store
            .set_review_by(&desk(), id, Some(PAST), MemoryAuthor::Application)
            .await?)?;
    }

    assert!(
        store
            .forget_record_authored(&desk(), &newest, member())
            .await?
            .deleted
    );
    assert!(
        store
            .forget_authored(&desk(), &middle, member())
            .await?
            .deleted
    );
    assert_eq!(
        side_rows(&store)?,
        vec![(oldest.clone(), oldest.clone(), PAST as i64)],
        "the two forgotten records hold no time"
    );

    // An edit, then a forget of the earlier revision by its own id.
    store
        .edit_authored(
            &desk(),
            &oldest,
            MemoryRecordEdit {
                title: Some("Harbour crane service".to_string()),
                ..MemoryRecordEdit::default()
            },
            MemoryAuthor::Application,
        )
        .await?;
    let active = store
        .read_whole(&desk(), &oldest)
        .await?
        .ok_or("the edited record")?
        .record
        .id;
    assert!(
        store
            .forget_authored(&desk(), &oldest, member())
            .await?
            .deleted
    );
    assert_eq!(
        store
            .records_by_ids(REALM, std::slice::from_ref(&oldest))
            .await?
            .remove(0)
            .status,
        RecordStatus::Tombstoned,
        "the earlier revision is withdrawn"
    );
    let times = store.review_by_of(&desk()).await?;
    assert_eq!(times.len(), 1, "the record keeps its time");
    assert_eq!(times[0].record_id, oldest);
    assert_eq!(times[0].revision_id, active);
    Ok(())
}

/// A release that knows nothing of times forgets a record and leaves its
/// row. No read answers that row, and a purge of the record drops it.
#[tokio::test]
async fn a_row_left_by_a_forget_without_times_is_answered_by_no_read_and_dropped_by_a_purge()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, oldest] = three_records(&store).await?;
    set(store
        .set_review_by(&desk(), &newest, Some(PAST), MemoryAuthor::Application)
        .await?)?;
    // The forget of that release: the row is tombstoned and nothing else.
    store.with_realm_conn(REALM, |conn| {
        conn.execute(
            "UPDATE records SET status_kind = 'tombstoned', status_detail = NULL, \
             tombstoned_at_ms = 6000 WHERE memory_id = ?1",
            params![newest],
        )
        .map_err(sql_err)?;
        Ok(())
    })?;
    assert_eq!(side_rows(&store)?.len(), 1, "the row is left");

    assert_eq!(
        store.review_by_of(&desk()).await?,
        Vec::<RecordReviewBy>::new()
    );
    assert_eq!(recalled(&store, None, 8).await?, vec![middle, oldest]);

    let purged = store
        .purge_authored(&desk(), &newest, MemoryAuthor::Application)
        .await?;
    assert!(purged.purged);
    assert_eq!(side_rows(&store)?, Vec::new(), "the purge drops the row");
    Ok(())
}

/// A time is set only through the scope that holds the record. A record of
/// another scope is refused in the words an id no record has is refused in,
/// whether or not that record holds a time, so a call learns neither that
/// it exists nor that it is dated; and a scope is read no time of another.
#[tokio::test]
async fn a_time_is_set_and_read_only_through_the_scope_that_holds_the_record()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, _, _] = three_records(&store).await?;
    let foreign = remembered(
        &store,
        &ledger(),
        "Ledger close",
        "The ledger closes on Friday.",
        7_000,
    )
    .await?;
    let dated = remembered(
        &store,
        &ledger(),
        "Ledger audit",
        "The ledger is audited in March.",
        8_000,
    )
    .await?;
    set(store
        .set_review_by(&ledger(), &dated, Some(PAST), MemoryAuthor::Application)
        .await?)?;

    let mut refusals = Vec::new();
    for (id, time) in [
        (foreign.as_str(), Some(PAST)),
        (dated.as_str(), Some(FUTURE)),
        (dated.as_str(), None),
        ("mem-no-such-record", Some(PAST)),
        ("mem-no-such-record", None),
    ] {
        let refusal = store
            .set_review_by(&desk(), id, time, member())
            .await
            .expect_err("no record of the scope")
            .to_string();
        refusals.push(refusal.replace(id, "ID"));
    }
    refusals.dedup();
    assert_eq!(
        refusals.len(),
        1,
        "one refusal for all of them: {refusals:?}"
    );
    assert_eq!(
        side_rows(&store)?,
        vec![(dated.clone(), dated.clone(), PAST as i64)],
        "the dated record of the other scope keeps its time"
    );

    set(store
        .set_review_by(&desk(), &newest, Some(FUTURE), member())
        .await?)?;
    let of_desk = store.review_by_of(&desk()).await?;
    assert_eq!(
        of_desk
            .iter()
            .map(|time| time.record_id.clone())
            .collect::<Vec<_>>(),
        vec![newest]
    );
    let of_ledger = store.review_by_of(&ledger()).await?;
    assert_eq!(
        of_ledger
            .iter()
            .map(|time| time.record_id.clone())
            .collect::<Vec<_>>(),
        vec![dated]
    );
    Ok(())
}

/// Where the write gate would hold a record the author wrote now, the
/// author's time is not set, moved or cleared. The answer is the gate's
/// reason and nothing else, whatever the call names: its own record, a
/// record of another scope, or an id no record has. An author that is no
/// model is not held.
#[tokio::test]
async fn the_write_gate_holds_a_models_time_and_no_other_authors() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let [newest, middle, _] = three_records(&store).await?;
    let foreign = remembered(
        &store,
        &ledger(),
        "Ledger close",
        "The ledger closes on Friday.",
        7_000,
    )
    .await?;
    set(store
        .set_review_by(&desk(), &newest, Some(FUTURE), member())
        .await?)?;
    store.set_llm_write_gate(Arc::new(AlwaysQuarantine));

    let no_record = "mem-no-such-record".to_string();
    for (id, time) in [
        (&middle, Some(PAST)),
        (&newest, Some(PAST)),
        (&newest, None),
        (&foreign, Some(PAST)),
        (&no_record, Some(PAST)),
    ] {
        assert_eq!(
            store.set_review_by(&desk(), id, time, member()).await?,
            ReviewByOutcome::Held {
                reason: "session tainted by web tool 'web_search'".to_string(),
            },
            "one answer, for '{id}' as for every other id"
        );
    }
    assert_eq!(
        side_rows(&store)?,
        vec![(newest.clone(), newest.clone(), FUTURE as i64)],
        "nothing was set, moved or cleared"
    );

    for author in [
        MemoryAuthor::Application,
        MemoryAuthor::Operator { principal: None },
    ] {
        set(store
            .set_review_by(&desk(), &middle, Some(PAST), author)
            .await?)?;
    }
    assert_eq!(side_rows(&store)?.len(), 2);
    Ok(())
}

/// A record that is held for review has no active revision and takes no
/// time until it is released.
#[tokio::test]
async fn a_record_held_for_review_takes_no_time() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    store.set_llm_write_gate(Arc::new(AlwaysQuarantine));
    let held = store
        .remember_authored(
            &desk(),
            fact("Harbour rumour", "The harbour moves in June."),
            member(),
        )
        .await?;
    assert!(matches!(held.status, RecordStatus::Quarantined { .. }));

    let refusal = store
        .set_review_by(
            &desk(),
            &held.memory_id,
            Some(PAST),
            MemoryAuthor::Application,
        )
        .await
        .expect_err("a held record")
        .to_string();
    assert!(refusal.contains("held for review"), "{refusal}");
    let (catalog, _) = catalog_and_ledger(&store)?;
    assert!(!catalog.iter().any(|name| name == "memory_review_by"));
    Ok(())
}

/// A side storage of a later version than this build knows is what a step
/// back from a later release leaves. Memory goes on working: the times are
/// not read, so a recall and a manifest (which the memory index is made
/// from) answer the order they had before review-by times, as a release
/// before them does with such a file. An open of the realm file says so
/// once, with both versions. No time is written: a set, a move and a clear
/// are answered, typed, that the storage is of a later version, whoever
/// asks and whatever id they name. A forget and a purge do what that
/// earlier release does: the record is forgotten and purged, and the side
/// table is not touched.
#[tokio::test]
async fn a_side_storage_of_a_later_version_is_read_as_no_times_and_takes_no_write()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let [newest, middle, oldest] = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let ids = three_records(&store).await?;
        set(store
            .set_review_by(&desk(), &ids[0], Some(PAST), MemoryAuthor::Application)
            .await?)?;
        assert_eq!(
            recalled(&store, None, 8).await?,
            vec![ids[1].clone(), ids[2].clone(), ids[0].clone()],
            "while this build reads the time, the record past it comes last"
        );
        // The later release's step: a column this build does not know, and
        // the ledger row at that release's version.
        store.with_realm_conn(REALM, |conn| {
            conn.execute_batch(
                "ALTER TABLE memory_review_by ADD COLUMN reviewed_by TEXT; \
                 UPDATE meerkat_schema SET version = 2 WHERE domain = 'meta-memory-review-by';",
            )
            .map_err(sql_err)?;
            Ok(())
        })?;
        ids
    };

    // A fresh store opens the realm file, and a second operation of the
    // same store opens nothing. What the open says is read at the end.
    let (opened, log) = crate::test_diagnostics::capture_warnings(async {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        store.with_realm_conn(REALM, |_| Ok(()))?;
        store.with_realm_conn(REALM, |_| Ok(()))?;
        Ok::<_, AgentMemoryError>(store)
    })
    .await;
    let store = opened?;

    // Reads: no times, and the order from before review-by times.
    let in_order = vec![newest.clone(), middle.clone(), oldest.clone()];
    assert_eq!(
        store.review_by_of(&desk()).await?,
        Vec::<RecordReviewBy>::new()
    );
    assert_eq!(recalled(&store, None, 8).await?, in_order);
    assert_eq!(
        recalled(&store, Some("harbour ferry"), 8).await?,
        vec![middle.clone(), newest.clone(), oldest.clone()]
    );
    assert_eq!(listed(&store, ManifestTier::Full).await?, in_order);
    assert_eq!(
        listed(&store, ManifestTier::WorkingSet(1)).await?,
        vec![newest.clone(), middle.clone()]
    );
    let whole: Vec<MemoryId> = store
        .recall_whole(&desk(), recall_request(None, 8)?)
        .await?
        .into_iter()
        .map(|whole| whole.record.id)
        .collect();
    assert_eq!(whole, in_order);

    // Writes of a time: one typed answer, for every author and every id.
    let stored = side_rows(&store)?;
    assert_eq!(stored.len(), 1, "the time the later release kept");
    let no_record = "mem-no-such-record".to_string();
    for author in [MemoryAuthor::Application, member()] {
        for (id, time) in [
            (&newest, Some(FUTURE)),
            (&newest, None),
            (&middle, Some(PAST)),
            (&no_record, Some(PAST)),
        ] {
            assert_eq!(
                store
                    .set_review_by(&desk(), id, time, author.clone())
                    .await?,
                ReviewByOutcome::LaterStorage {
                    stored_version: 2,
                    known_version: 1,
                },
                "one answer, for '{id}' as for every other id"
            );
        }
    }
    assert_eq!(
        side_rows(&store)?,
        stored,
        "nothing was set, moved or cleared"
    );
    assert_eq!(
        catalog_and_ledger(&store)?.1,
        vec![
            ("meta-memory".to_string(), 3),
            ("meta-memory-review-by".to_string(), 2),
        ],
        "the ledger row is as the later release left it"
    );

    // A forget and a purge: as a release before review-by times does them.
    assert!(
        store
            .forget_record_authored(&desk(), &newest, member())
            .await?
            .deleted
    );
    assert!(
        store
            .purge_authored(&desk(), &newest, MemoryAuthor::Application)
            .await?
            .purged
    );
    assert_eq!(side_rows(&store)?, stored, "the side table is not touched");
    assert_eq!(recalled(&store, None, 8).await?, vec![middle, oldest]);

    // The open said it once, with both versions.
    let said: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("review-by"))
        .collect();
    assert_eq!(said.len(), 1, "one line for the open: {log}");
    assert!(
        said[0].contains("stored_version=2") && said[0].contains("known_version=1"),
        "the line names both versions: {log}"
    );
    Ok(())
}
