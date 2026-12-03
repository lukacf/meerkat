//! What a host does with a mob store that holds one row of a kind it does
//! not know, and what a build that knows the kind does with the same row.
//!
//! The case: a mob store written by a newer host is opened by a host of the
//! last release (0.9.19). The newer host's journal can hold a kind of row
//! the last release never had: the last release reads every row of the
//! journal as an event, and this build also keeps a host's records there.
//! These rows print, at the state a host's surfaces call, the smallest
//! observations of that:
//!
//! - AFFECTED: the mob whose journal holds such a row. Its load answers a
//!   quarantine, class `store_unreadable`; a call naming the mob is refused
//!   with that quarantine; and every read of that store that reaches the row
//!   fails (the full replay and the poll), not only the load.
//! - UNAFFECTED: a second mob on the same host whose journal holds no such
//!   row. It loads and serves: its member list answers and a send to its
//!   member is admitted.
//! - RETURN FORWARD, in two halves, because no build can be both hosts.
//!   The first half is in the AFFECTED rows: the host that quarantines the
//!   store leaves it as it found it (the file is there, and the journal
//!   holds the same rows, the last of them the row it could not decode), so
//!   nothing is lost for a build that knows the kind. The second half is a
//!   row of its own: a journal that holds the real row of
//!   `mob_owner_archive_cleanup_cleared`, the record the keep of a mob
//!   writes, read by a build that knows the kind. The mob loads, and it
//!   stands as kept: the load replays the keep's record. The record is in
//!   the journal and is no event: the host's event read of the loaded mob
//!   answers the journal's events and passes over the record's row. That
//!   row steps nowhere: it starts this build over a journal this build
//!   wrote. The creator's session is not archived in it, so that start
//!   would not have ended the mob without the keep either; what the row
//!   shows is that the record is read and replayed.
//!
//! This file holds no row in which a session is archived. What the archive
//! of a creating member's session does to a mob is rowed in
//! `crates/meerkat-mob-mcp/tests/survivor_after_seating_member_retired.rs`.
//!
//! What is real and what stands in:
//!
//! - The stores are real: mobs created and seated through a `MobMcpState`
//!   with persistent storage, each with its own SQLite journal, and a host
//!   started over the same stores after the first process ended.
//! - In the AFFECTED and UNAFFECTED rows THIS build stands in for the host
//!   of the last release, and a type tag this build does not know stands in
//!   for the kinds a later build adds. The row with that tag is added to one
//!   mob's journal as an append by another host leaves it: the journal's
//!   next cursor, the envelope and stored version of a row this build wrote.
//! - In the RETURN FORWARD row this build is the reader that knows the kind,
//!   and the row is the real one: this build's own keep of the mob wrote it.
//!   Its stored form is asserted here, and it is the form that `meerkat-mob`'s
//!   test target `released_reader_refuses_new_stored_event_kinds` feeds to a
//!   frozen copy of the last release's decoding rule, which refuses it. That
//!   target is what ties the real kind to "unknown to the last release's
//!   reader"; no build can be both readers of one row.
//!
//! The chain the AFFECTED row exercises is the one the last release has,
//! read at tag v0.9.19:
//!
//! - `crates/meerkat-mob/src/event.rs:469-470`: the event kind is decoded by
//!   its `type` tag, with no catch-all; `:2440-2449`: a tag the reader does
//!   not know requires the ordinary stored version, so the version check
//!   does not refuse the row first; `:2455`, `:2858`: the stored row's
//!   decode fails at the kind.
//! - `crates/meerkat-mob/src/store/sqlite.rs:11278-11279`: the journal's
//!   replay fails on the first row that does not decode. It does not skip
//!   the row.
//! - `crates/meerkat-mob/src/error.rs:2724`, `:2757`, `:2825-2833`: that
//!   store failure is a storage error, classed `store_unreadable`.
//! - `crates/meerkat-mob-mcp/src/lib.rs:428-433` and
//!   `src/hosted_set.rs:1662-1697`: the host quarantines the one store whose
//!   load failed, under that class, and goes on.
//!
//! The chain is cited piece by piece: each cited place was read at the tag,
//! and the calls between them were not traced there. In this build the rows
//! run the whole path, from the host's start to the journal's decode.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use meerkat_core::{ContentInput, HandlingMode};
use meerkat_mob::{
    MobBackendKind, MobDefinition, MobError, MobEventStore, MobId, MobQuarantineClass,
    MobRuntimeMode, OwnerArchiveCleanupClear, ProfileBinding, ProfileName, SqliteMobStores,
};
use meerkat_mob_mcp::MobMcpState;
use serde_json::Value;
use support::{CouncilFixture, ScriptedTurn};

/// A type tag no build has.
const UNKNOWN_KIND: &str = "kind_this_build_does_not_know";
/// The stored type tag of the event the keep of a mob writes.
const KEEP_KIND: &str = "mob_owner_archive_cleanup_cleared";
/// The stored version of every kind that is not an operator instruction,
/// in the last release and in this build.
const STORED_SCHEMA_VERSION: u64 = 9;
/// The profile every mob here seats its member under.
const ROLE: &str = "participant";
/// The member of the mob whose journal gets the row of the unknown kind.
const AFFECTED_MEMBER: &str = "member-of-the-affected-mob";
/// The member of the mob whose journal is left as it is.
const UNAFFECTED_MEMBER: &str = "member-of-the-unaffected-mob";
/// The member whose session the kept mob is created for.
const CREATOR: &str = "creator-of-the-kept-mob";

/// A definition of `mob` with one profile, whose members a caller outside
/// the mob can send to: the fixture's participant profile, made addressable.
fn definition_of(mob: &MobId) -> MobDefinition {
    let mut profile = support::participant_profile("participant");
    profile.external_addressable = true;
    let mut definition = MobDefinition::explicit(mob.clone());
    definition.profiles.insert(
        ProfileName::from(ROLE),
        ProfileBinding::Inline(Box::new(profile)),
    );
    definition
}

/// Create `mob` on the fixture's host and seat `member` in it.
async fn a_mob_with_a_member(fixture: &CouncilFixture, mob: &MobId, member: &str) {
    fixture
        .state
        .mob_create_definition(definition_of(mob))
        .await
        .expect("create the mob");
    fixture
        .state
        .mob_spawn(
            mob,
            ProfileName::from(ROLE),
            support::identity(member),
            Some(MobRuntimeMode::TurnDriven),
            Some(MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat the mob's member");
}

/// The store file under the fixture's storage root whose journal holds
/// events of `mob`.
fn journal_of(fixture: &CouncilFixture, mob: &MobId) -> PathBuf {
    let stores = fixture.root.join("state").join("mobs");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&stores).expect("the host's mob stores") {
        let path = entry.expect("a store entry").path();
        if path.extension().is_none_or(|extension| extension != "db") {
            continue;
        }
        let Ok(store) = meerkat_sqlite::Connection::open(&path) else {
            continue;
        };
        // A file that is no mob store has no journal table: it holds no
        // event of the mob.
        let events: i64 = store
            .query_row(
                "SELECT COUNT(*) FROM mob_events WHERE mob_id = ?1",
                (mob.as_str(),),
                |row| row.get(0),
            )
            .unwrap_or(0);
        if events > 0 {
            found.push(path);
        }
    }
    assert_eq!(
        found.len(),
        1,
        "one store holds the journal of {mob}: {found:?}"
    );
    found.remove(0)
}

/// One stored row of the journal at `path`: its first (`ASC`) or its last
/// (`DESC`), as stored.
fn journal_row(path: &Path, order: &str) -> Value {
    let journal = meerkat_sqlite::Connection::open(path).expect("open the journal");
    let stored: Vec<u8> = journal
        .query_row(
            &format!("SELECT event_json FROM mob_events ORDER BY cursor {order} LIMIT 1"),
            (),
            |row| row.get(0),
        )
        .expect("the journal's row");
    serde_json::from_slice(&stored).expect("the stored row is JSON")
}

/// The journal at `path` as a later reader finds it: how many rows it holds,
/// and its last row as stored.
fn journal_state(path: &Path) -> (i64, Value) {
    let journal = meerkat_sqlite::Connection::open(path).expect("open the journal");
    let rows: i64 = journal
        .query_row("SELECT COUNT(*) FROM mob_events", (), |row| row.get(0))
        .expect("the journal's row count");
    drop(journal);
    (rows, journal_row(path, "DESC"))
}

/// Add one row to the journal at `path`, as an append by another host
/// leaves it: the journal's next cursor, the envelope and stored version of
/// the journal's first row (the mob's creation, a row this build wrote), and
/// a kind whose type tag is [`UNKNOWN_KIND`]. Answers the row as stored.
fn append_a_row_of_an_unknown_kind(path: &Path, mob: &MobId) -> String {
    let mut row = journal_row(path, "ASC");
    assert_eq!(
        row["event"]["kind"]["type"], "mob_created",
        "the journal's first row is the mob's creation"
    );
    assert_eq!(row["schema_version"], STORED_SCHEMA_VERSION);
    let journal = meerkat_sqlite::Connection::open(path).expect("open the journal");
    let cursor: i64 = journal
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = 'next_cursor'",
            (),
            |row| row.get(0),
        )
        .expect("the journal's next cursor");
    row["event"]["cursor"] = Value::from(cursor);
    row["event"]["kind"] = serde_json::json!({ "type": UNKNOWN_KIND });
    let stored = serde_json::to_vec(&row).expect("encode the row");
    journal
        .execute(
            "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
            (cursor, mob.as_str(), stored.clone()),
        )
        .expect("append the row of the unknown kind");
    journal
        .execute(
            "UPDATE mob_event_meta SET value = ?1 WHERE key = 'next_cursor'",
            (cursor + 1,),
        )
        .expect("advance the journal's cursor");
    String::from_utf8(stored).expect("the row is text")
}

/// `text` up to a decode error's list of the kinds its reader knows, which
/// is long: the printed lines keep the error and the tag it names.
fn without_the_known_kinds(text: &str) -> &str {
    text.split(", expected one of").next().unwrap_or(text)
}

/// What the store's own reads answer for the journal at `path`, with no
/// host running over it: the full replay, and a poll from its start.
async fn store_reads(path: &Path) -> (Result<usize, String>, Result<usize, String>) {
    let events = SqliteMobStores::open(path)
        .expect("the store itself opens")
        .event_store();
    let shown = |error: meerkat_mob::store::MobStoreError| {
        without_the_known_kinds(&error.to_string()).to_string()
    };
    let replay = events
        .replay_all()
        .await
        .map(|events| events.len())
        .map_err(shown);
    let poll = events
        .poll(0, 1000)
        .await
        .map(|events| events.len())
        .map_err(shown);
    (replay, poll)
}

/// How a store read is printed.
fn read_shown(read: &Result<usize, String>) -> String {
    match read {
        Ok(events) => format!("{events} events"),
        Err(error) => format!("FAILED ({error})"),
    }
}

/// A host with two mobs, each seated with one member, whose process has
/// ended, and one row of a kind this build does not know added to the
/// journal of one of them.
struct TwoMobs {
    fixture: CouncilFixture,
    affected: MobId,
    unaffected: MobId,
    /// The store's own reads of each journal, before any host is started
    /// over the stores again.
    affected_reads: (Result<usize, String>, Result<usize, String>),
    unaffected_reads: (Result<usize, String>, Result<usize, String>),
    /// The affected mob's store file, and its journal as the host that is
    /// started next finds it.
    affected_journal: PathBuf,
    affected_found: (i64, Value),
}

async fn two_mobs_one_with_an_unknown_kind_in_its_journal() -> TwoMobs {
    let fixture = CouncilFixture::new_runtime_backed(|_| ScriptedTurn::Text("noted".to_string()));
    let affected = fixture.source_mob_id();
    a_mob_with_a_member(&fixture, &affected, AFFECTED_MEMBER).await;
    let unaffected = MobId::from(format!("unaffected-mob-{}", fixture.scope));
    a_mob_with_a_member(&fixture, &unaffected, UNAFFECTED_MEMBER).await;

    fixture.shut_down_predecessor().await;
    let affected_journal = journal_of(&fixture, &affected);
    let unaffected_journal = journal_of(&fixture, &unaffected);
    assert_ne!(
        affected_journal, unaffected_journal,
        "each mob has a journal of its own"
    );
    let row = append_a_row_of_an_unknown_kind(&affected_journal, &affected);
    println!("row added to the journal of {affected}: {row}");

    let affected_reads = store_reads(&affected_journal).await;
    let unaffected_reads = store_reads(&unaffected_journal).await;
    let affected_found = journal_state(&affected_journal);
    TwoMobs {
        fixture,
        affected,
        unaffected,
        affected_reads,
        unaffected_reads,
        affected_journal,
        affected_found,
    }
}

/// The host's quarantined stores: the mob, its class as the wire says it,
/// and the failure its load met.
async fn quarantined(host: &MobMcpState) -> Vec<(MobId, String, String)> {
    host.quarantined_mobs()
        .await
        .expect("the host's quarantined stores")
        .into_iter()
        .map(|row| (row.mob_id, row.class.to_string(), row.cause.to_string()))
        .collect()
}

/// What the rows assert and print of a started host, whatever its restore
/// policy (`start` says which).
async fn assert_affected_and_unaffected(host: &Arc<MobMcpState>, world: &TwoMobs, start: &str) {
    let TwoMobs {
        affected,
        unaffected,
        ..
    } = world;

    // AFFECTED. A call naming the mob is refused, typed, with its quarantine.
    let refused = host
        .mob_status(affected)
        .await
        .expect_err("a mob whose journal cannot be read is not served");
    let MobError::MobQuarantined { mob_id, class, .. } = &refused else {
        panic!("the call is refused with the mob's quarantine: {refused:?}");
    };
    assert_eq!(mob_id, affected);
    assert_eq!(*class, MobQuarantineClass::StoreUnreadable);

    // The host quarantined that one store, under the wire word
    // `store_unreadable`, for the row it could not decode.
    let rows = quarantined(host).await;
    assert_eq!(
        rows.iter()
            .map(|(mob, class, _)| (mob.clone(), class.as_str()))
            .collect::<Vec<_>>(),
        vec![(affected.clone(), "store_unreadable")],
        "only the affected mob's store is quarantined"
    );
    let cause = &rows[0].2;
    assert!(
        cause.contains(&format!("unknown variant `{UNKNOWN_KIND}`")),
        "the quarantine's cause is the row that did not decode: {cause}"
    );

    // Every read of that store that reaches the row fails with the decode's
    // error: the full replay, and a poll from the journal's start.
    let (replay, poll) = &world.affected_reads;
    for read in [replay, poll] {
        let error = read
            .as_ref()
            .expect_err("a read that reaches the row fails");
        assert!(
            error.contains(&format!("unknown variant `{UNKNOWN_KIND}`")),
            "the read fails at the row that does not decode: {error}"
        );
    }
    // The host that quarantined the store left it as it found it.
    let left = assert_left_as_found(world, "while the host runs");
    println!(
        "affected ({start}): mob {affected}: its load answers a quarantine, class {class:?}, \
         wire word {}; a call naming it is REFUSED: {}; store replay_all: {}; store poll: {}; \
         the store is left as found: the file is there, {left} rows, the last one the row of \
         the unknown kind",
        rows[0].1,
        without_the_known_kinds(&refused.to_string()),
        read_shown(replay),
        read_shown(poll),
    );

    // UNAFFECTED. The other mob is restored and served: its member list
    // answers and a send to its member is admitted. Its store's reads
    // answer.
    let members = host
        .mob_list_members(unaffected)
        .await
        .expect("the unaffected mob's member list answers")
        .iter()
        .map(|member| member.agent_identity.to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        members,
        vec![UNAFFECTED_MEMBER.to_string()],
        "the unaffected mob has the member it was seated with"
    );
    let send = host.mob_member_send(
        unaffected,
        support::identity(UNAFFECTED_MEMBER),
        ContentInput::Text("work after the start".to_string()),
        HandlingMode::Queue,
        None,
    );
    tokio::time::timeout(Duration::from_mins(1), send)
        .await
        .expect("the send answers within the bound")
        .expect("a send to the unaffected mob's member is admitted");
    let (replay, poll) = &world.unaffected_reads;
    assert!(
        replay.is_ok() && poll.is_ok(),
        "the unaffected store's reads answer: {replay:?} {poll:?}"
    );
    println!(
        "unaffected ({start}): mob {unaffected}: it loads and serves: member list {members:?}, \
         a send to {UNAFFECTED_MEMBER} ADMITTED; store replay_all: {}; store poll: {}",
        read_shown(replay),
        read_shown(poll),
    );
}

/// The affected mob's store is as the started host found it: the file is
/// there, and the journal holds the same rows, the last of them the row of
/// the unknown kind. `when` says at which point of the row it is read.
/// Answers the journal's row count.
fn assert_left_as_found(world: &TwoMobs, when: &str) -> i64 {
    assert!(
        world.affected_journal.is_file(),
        "the quarantined store's file is still there ({when})"
    );
    let left = journal_state(&world.affected_journal);
    assert_eq!(
        left, world.affected_found,
        "the host that quarantined the store changed nothing in its journal ({when})"
    );
    assert_eq!(left.1["event"]["kind"]["type"], UNKNOWN_KIND);
    left.0
}

/// Shut down the mobs the started host serves, as the fixture's teardown
/// does for its own state.
async fn shut_down(host: &MobMcpState) {
    for (_, handle) in host.mob_handles_snapshot().await.unwrap_or_default() {
        let _ = handle.shutdown().await;
    }
}

/// A host that restores its mobs at its start: the start reads every store,
/// quarantines the one whose journal holds a kind it does not know, and
/// restores the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_restores_at_its_start_quarantines_only_the_mob_with_the_unknown_kind() {
    let world = two_mobs_one_with_an_unknown_kind_in_its_journal().await;

    let host = world.fixture.restart_state();
    assert_affected_and_unaffected(&host, &world, "the host restores at its start").await;

    shut_down(&host).await;
    // A write to the quarantined store at the host's shutdown would show
    // here.
    assert_left_as_found(&world, "after the host is shut down");
    world.fixture.teardown().await;
}

/// A host that restores its mobs on demand: the load of the affected mob,
/// when a call first names it, reads its journal and quarantines it; the
/// other mob is loaded and served when a call names it.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_restores_on_demand_quarantines_only_the_mob_with_the_unknown_kind() {
    let world = two_mobs_one_with_an_unknown_kind_in_its_journal().await;

    let host = world.fixture.restart_state_on_demand();
    assert_affected_and_unaffected(&host, &world, "the host restores on demand").await;

    shut_down(&host).await;
    // A write to the quarantined store at the host's shutdown would show
    // here.
    assert_left_as_found(&world, "after the host is shut down");
    world.fixture.teardown().await;
}

/// The second half of the return forward: a mob that was kept has the real
/// row of the keep in its journal. A start of a build that knows the kind
/// (this one) loads the mob, quarantines nothing, and the mob stands as
/// kept: the load replays the keep's record. The creator's session is not
/// archived here, so the row shows that the record is read and replayed,
/// not what the record changes at a start.
#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_knows_the_kind_loads_the_kept_mob_and_it_stands_as_kept() {
    let fixture = CouncilFixture::new_runtime_backed(|_| ScriptedTurn::Text("noted".to_string()));
    let creators = fixture.source_mob_id();
    a_mob_with_a_member(&fixture, &creators, CREATOR).await;
    let owner = fixture
        .state
        .handle_for(&creators)
        .await
        .expect("the creator's mob")
        .resolve_bridge_session_id(&support::identity(CREATOR))
        .await
        .expect("the creator's session");

    // A mob created for the member's session, and the host's keep of it.
    let kept = MobId::from(format!("kept-mob-{}", fixture.scope));
    fixture
        .state
        .mob_create_definition_with_owner_bridge_session(definition_of(&kept), owner, true, false)
        .await
        .expect("create the mob for the member's session");
    let handle = fixture
        .state
        .handle_for(&kept)
        .await
        .expect("the created mob");
    let before = handle
        .owner_bridge_session_lifecycle()
        .expect("the mob is bound to its owner session");
    assert!(
        before.destroys_at_owner_archive(),
        "before the keep the mob owes the cleanup: {before:?}"
    );
    assert_eq!(
        handle
            .clear_owner_archive_cleanup()
            .await
            .expect("the keep answers"),
        OwnerArchiveCleanupClear::Cleared,
        "the keep is recorded"
    );
    fixture.shut_down_predecessor().await;

    // The journal's last row is the real row of the kind, in the stored form
    // the last release's reader refuses.
    let row = journal_row(&journal_of(&fixture, &kept), "DESC");
    assert_eq!(
        row["event"]["kind"],
        serde_json::json!({ "type": KEEP_KIND }),
        "the keep's stored kind"
    );
    assert_eq!(
        row["schema_version"], STORED_SCHEMA_VERSION,
        "the keep's stored version"
    );

    // A start of this build, which knows the kind.
    let host = fixture.restart_state();
    let status = host
        .mob_status(&kept)
        .await
        .expect("a build that knows the kind loads the mob");
    assert_eq!(
        quarantined(&host).await,
        Vec::new(),
        "no store is quarantined"
    );
    let after = host
        .handle_for(&kept)
        .await
        .expect("the loaded mob")
        .owner_bridge_session_lifecycle()
        .expect("the mob is still bound to its owner session");
    assert!(
        after.owner_archive_cleanup_cleared,
        "the load replays the keep: {after:?}"
    );
    assert!(
        !after.destroys_at_owner_archive(),
        "the mob stands as kept: {after:?}"
    );
    // The keep is a host's record in the journal, not an event: the host's
    // event read of the loaded mob answers the journal's events and passes
    // over the record's row.
    let keep_cursor = row["event"]["cursor"].as_u64().expect("the keep's cursor");
    let events = host
        .mob_events(&kept, 0, 100_000)
        .await
        .expect("the host's event read answers");
    assert!(
        !events.is_empty() && events.iter().all(|event| event.cursor != keep_cursor),
        "the host's event read answers events and none at the keep's cursor {keep_cursor}"
    );
    println!(
        "return forward: mob {kept}: its journal holds the stored row {{\"type\":\"{KEEP_KIND}\"}} \
         at stored version {}, cursor {keep_cursor}; a start of a build that knows the kind LOADS \
         it ({status:?}), no store quarantined; it stands as kept: \
         owner_archive_cleanup_cleared={}, destroys_at_owner_archive={}; the host's event read \
         answers {} events, none at the keep's cursor",
        row["schema_version"],
        after.owner_archive_cleanup_cleared,
        after.destroys_at_owner_archive(),
        events.len(),
    );

    shut_down(&host).await;
    fixture.teardown().await;
}

/// The stored type tag of a record of a member's operation owner.
const OWNER_RECORD_KIND: &str = "member_operation_owner_recorded";
/// A word of that record no build has.
const UNKNOWN_WORD: &str = "a_word_this_build_does_not_know";
/// The members of the mob whose journal gets records of an operation owner:
/// the one the records are about, and two the journal says nothing of.
const RECORDED_MEMBER: &str = "member-the-record-is-about";
const OTHER_MEMBERS: [&str; 2] = ["member-beside-it-one", "member-beside-it-two"];

/// Add one row with `kind` to the journal at `path`, as an append by
/// another host leaves it: the journal's next cursor and the envelope and
/// stored version of the journal's first row (the mob's creation, a row
/// this build wrote). Answers the row as stored.
fn append_a_row_of_kind(path: &Path, mob: &MobId, kind: Value) -> String {
    let mut row = journal_row(path, "ASC");
    assert_eq!(
        row["event"]["kind"]["type"], "mob_created",
        "the journal's first row is the mob's creation"
    );
    assert_eq!(row["schema_version"], STORED_SCHEMA_VERSION);
    let journal = meerkat_sqlite::Connection::open(path).expect("open the journal");
    let cursor: i64 = journal
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = 'next_cursor'",
            (),
            |row| row.get(0),
        )
        .expect("the journal's next cursor");
    row["event"]["cursor"] = Value::from(cursor);
    row["event"]["kind"] = kind;
    let stored = serde_json::to_vec(&row).expect("encode the row");
    journal
        .execute(
            "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
            (cursor, mob.as_str(), stored.clone()),
        )
        .expect("append the row");
    journal
        .execute(
            "UPDATE mob_event_meta SET value = ?1 WHERE key = 'next_cursor'",
            (cursor + 1,),
        )
        .expect("advance the journal's cursor");
    String::from_utf8(stored).expect("the row is text")
}

/// A mob with three members on a host that then ended, and one record of
/// [`RECORDED_MEMBER`]'s operation owner added to its journal for each of
/// `words`, in order, as another host's appends leave them. Answers the
/// fixture, the mob and its store file.
async fn a_mob_whose_journal_holds_owner_records(
    words: &[&str],
) -> (CouncilFixture, MobId, PathBuf) {
    let fixture = CouncilFixture::new_runtime_backed(|_| ScriptedTurn::Text("noted".to_string()));
    let mob = fixture.source_mob_id();
    a_mob_with_a_member(&fixture, &mob, RECORDED_MEMBER).await;
    for member in OTHER_MEMBERS {
        fixture
            .state
            .mob_spawn(
                &mob,
                ProfileName::from(ROLE),
                support::identity(member),
                Some(MobRuntimeMode::TurnDriven),
                Some(MobBackendKind::Session),
                None,
            )
            .await
            .expect("seat another member");
    }
    fixture.shut_down_predecessor().await;
    let journal = journal_of(&fixture, &mob);
    for word in words {
        let row = append_a_row_of_kind(
            &journal,
            &mob,
            serde_json::json!({
                "type": OWNER_RECORD_KIND,
                "agent_identity": support::identity(RECORDED_MEMBER),
                "record": word,
            }),
        );
        println!("row added to the journal of {mob}: {row}");
    }
    (fixture, mob, journal)
}

/// What one send to `member` of `mob` answers on `host`: "admitted", or the
/// refusal, and whether the refusal is the typed one of a member whose
/// operation owner ended.
async fn send_answer(host: &MobMcpState, mob: &MobId, member: &str) -> (String, bool) {
    let sending = host.mob_member_send(
        mob,
        support::identity(member),
        ContentInput::Text(format!("work for {member}")),
        HandlingMode::Queue,
        None,
    );
    match tokio::time::timeout(Duration::from_mins(1), sending).await {
        Ok(Ok(_)) => ("admitted".to_string(), false),
        Ok(Err(error)) => (
            format!("refused: {error}"),
            matches!(
                error.without_shared_lifecycle_wrapper(),
                MobError::MemberOperationOwnerEnded
            ),
        ),
        Err(_) => ("no answer within the bound".to_string(), false),
    }
}

/// A record of one member's operation owner whose word this build does not
/// know (a later release's word) names the member it is about. The host
/// that starts over that journal holds that one member: a send to it is
/// refused as a member whose operation owner ended, until its host releases
/// it; the mob starts, no store is quarantined, and the members beside it
/// serve.
///
/// No member of this mob is materialized at that start: each is dormant
/// until a send wakes it, and the member the record is about is refused at
/// its wake and stays dormant. The row reads that from the machine after
/// the start and after the sends. It does not cover a start that builds a
/// member held this way.
///
/// RED (before the load read such a record): the row does not decode, and
/// the host quarantines the whole mob as `store_unreadable`.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_with_a_word_this_build_does_not_know_holds_its_member_and_the_mob_starts() {
    use meerkat_mob::machines::mob_machine::MemberMaterializationPhase as Phase;
    let (fixture, mob, _journal) = a_mob_whose_journal_holds_owner_records(&[UNKNOWN_WORD]).await;

    let host = fixture.restart_state();
    let status = host.mob_status(&mob).await;
    let quarantined_stores = quarantined(&host).await;
    // What the machine holds each member materialized as: the member the
    // record is about first, then the two beside it (nothing for a mob that
    // did not load).
    let handle = host.handle_for(&mob).await.ok();
    let residency = || {
        [RECORDED_MEMBER, OTHER_MEMBERS[0], OTHER_MEMBERS[1]].map(|member| {
            handle.as_ref().and_then(|handle| {
                handle.member_materialization_for_test(&support::identity(member))
            })
        })
    };
    let after_the_start = residency();
    let recorded = send_answer(&host, &mob, RECORDED_MEMBER).await;
    let after_the_refused_send = residency();
    let mut others = Vec::new();
    for member in OTHER_MEMBERS {
        others.push(send_answer(&host, &mob, member).await);
    }
    let after_the_sends = residency();
    println!(
        "unknown word, member not released: the mob's status after the start: {} | quarantined \
         stores: {:?} | a send to the member the record is about: {} (typed as \
         member_operation_owner_ended={}) | sends to the two members beside it: {:?} | the three \
         members' materialization after the start {after_the_start:?}, after the refused send \
         {after_the_refused_send:?}, after the sends to the two beside it {after_the_sends:?}",
        match &status {
            Ok(status) => format!("{status:?}"),
            Err(error) => format!("REFUSED: {}", without_the_known_kinds(&error.to_string())),
        },
        quarantined_stores
            .iter()
            .map(|(mob, class, cause)| format!("{mob} {class}: {}", without_the_known_kinds(cause)))
            .collect::<Vec<_>>(),
        recorded.0,
        recorded.1,
        others
            .iter()
            .map(|(answer, _)| answer.as_str())
            .collect::<Vec<_>>()
    );
    drop(handle);
    shut_down(&host).await;

    assert!(status.is_ok(), "the mob starts");
    assert!(quarantined_stores.is_empty(), "no store is quarantined");
    assert_eq!(
        after_the_start,
        [
            Some(Phase::Dormant),
            Some(Phase::Dormant),
            Some(Phase::Dormant)
        ],
        "no member is materialized at the start"
    );
    assert!(
        recorded.1,
        "the member the record is about is refused as one whose operation owner ended: {}",
        recorded.0
    );
    assert_eq!(
        after_the_refused_send,
        [
            Some(Phase::Dormant),
            Some(Phase::Dormant),
            Some(Phase::Dormant)
        ],
        "the refused send materializes nobody: the held member stays dormant"
    );
    assert!(
        others.iter().all(|(answer, _)| answer == "admitted"),
        "the members beside it serve: {others:?}"
    );
    assert_eq!(
        after_the_sends,
        [Some(Phase::Dormant), Some(Phase::Live), Some(Phase::Live)],
        "their sends woke the two beside it; the held member is still dormant"
    );
}

/// The corner of the row above: the journal holds a release of the member
/// from its operation owner, and after it a record about the same member
/// whose word this build does not know. The replay of a mark does not mark
/// a member that holds a recorded release, so the member could not be held:
/// the row is then read as a row that does not decode, and the host
/// quarantines the mob as `store_unreadable`, leaving its store as it found
/// it.
///
/// Guard: the quarantine holds before and after the load read such a
/// record (before it, the row does not decode at all).
#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_word_about_a_released_member_quarantines_the_mob() {
    let (fixture, mob, journal) =
        a_mob_whose_journal_holds_owner_records(&["released", UNKNOWN_WORD]).await;
    let found = journal_state(&journal);

    let host = fixture.restart_state();
    let status = host.mob_status(&mob).await;
    let quarantined_stores = quarantined(&host).await;
    println!(
        "a release, then an unknown word about the same member: the mob's status after the \
         start: {} | quarantined stores: {:?}",
        match &status {
            Ok(status) => format!("LOADED: {status:?}"),
            Err(error) => format!("REFUSED: {}", without_the_known_kinds(&error.to_string())),
        },
        quarantined_stores
            .iter()
            .map(|(mob, class, cause)| format!("{mob} {class}: {}", without_the_known_kinds(cause)))
            .collect::<Vec<_>>()
    );
    shut_down(&host).await;

    assert!(status.is_err(), "a call naming the mob is refused");
    assert_eq!(
        quarantined_stores
            .iter()
            .map(|(mob, class, _)| (mob.clone(), class.as_str()))
            .collect::<Vec<_>>(),
        vec![(mob.clone(), "store_unreadable")],
        "the mob's store is quarantined as unreadable"
    );
    assert_eq!(
        journal_state(&journal),
        found,
        "the host that quarantined the store changed nothing in its journal"
    );
}
