//! A journal row of a kind added after the last release (0.9.19) is REFUSED
//! by that release's reader. It is not skipped.
//!
//! The case: a host of the last release opens a mob store that a newer host
//! wrote. The newer host's journal can hold a row of a kind the last release
//! never had. One such row is a host's record (`MobJournalRecord`), which
//! this build keeps in the journal beside the mob's events, in the envelope
//! of an event row and in the events' cursor sequence. The last release
//! knows one kind of row, the event, and reads every row as one. These rows
//! show what the older reader does with such a row, what this build's reads
//! do with it, and what the store's own reads do with a row they cannot
//! decode.
//!
//! What is real and what stands in:
//!
//! - The stored bytes are real. This build's store appends the record to a
//!   real SQLite journal, and the row reads the `event_json` column back as
//!   the journal holds it.
//! - The older reader is a frozen copy of its decoding rule
//!   ([`ReleasedMobEventKind`], [`released_reader`]), taken from
//!   `crates/meerkat-mob/src/event.rs` at tag v0.9.19: the enum's tagging
//!   (`#[serde(tag = "type", rename_all = "snake_case")]`, lines 469-470),
//!   every variant name the enum has at that tag and no catch-all; the
//!   stored envelope and its version check (`decode_stored_mob_event`, lines
//!   2455-2482; the version a kind's tag requires, lines 2440-2449; the
//!   version itself, line 253); and the decode of the kind by the enum
//!   (line 2858). The payloads are left out: each variant is an empty struct
//!   variant, which takes any members, because the question is whether the
//!   TAG is known.
//! - Three things the release's decode does are left out of the copy,
//!   because they change nothing for a row whose tag the release does not
//!   know. It refuses an envelope that is not a JSON object (lines
//!   2457-2459): a journal row is one. Between the version check and the
//!   decode it takes replay-only members out of the kind (lines 2483-2857),
//!   each only for a type tag it names, except `bridge_member_ref` and
//!   `placed_spawn_id`, which it takes by name from a kind of any tag: the
//!   rows here hold neither. And it decodes the whole event at line 2858,
//!   where the copy decodes the kind alone: the event's other members are
//!   its cursor, its time and its mob. The first row asserts that the
//!   stored row holds exactly these beside the kind; this build's store
//!   writes them the same way for every kind, and the release's event has
//!   the same three (lines 29-38).
//! - In the store row this build's own store is the reader, and a tag this
//!   build does not know stands in for a kind a later build adds. The store
//!   code it runs is the code the last release has at
//!   `crates/meerkat-mob/src/store/sqlite.rs:11278-11279`: a row that does
//!   not decode fails the read.
//!
//! To redo the frozen list from git objects (it prints the 67 names below,
//! in the enum's order):
//!
//! ```text
//! git show v0.9.19:crates/meerkat-mob/src/event.rs | sed -n '470,1064p' \
//!     | grep -oE '^    [A-Z][A-Za-z0-9]*'
//! ```
//!
//! What a host of the last release does with the store's failed read (it
//! quarantines that one mob and serves the others) is a row of
//! `meerkat-mob-mcp`, where the host is.

#![cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_mob::store::MobStoreError;
use meerkat_mob::{
    InMemoryMobEventStore, MobDefinitionSnapshotReadError, MobEvent, MobEventKind, MobEventStore,
    MobId, MobJournalRecordKind, MobStorage, MobStoredOwnerReadError, NewMobEvent,
    NewMobJournalRecord, SqliteMobStores,
};
use serde::Deserialize;
use serde_json::Value;

/// The stored version the last release writes and requires for every kind
/// that is not an operator instruction (`event.rs:253` at v0.9.19).
const RELEASED_STORED_SCHEMA_VERSION: u64 = 9;

/// The stored version the last release requires for the two operator
/// instruction kinds (`meerkat-core`, `session/operator_instructions.rs:53`
/// at v0.9.19).
const RELEASED_OPERATOR_INSTRUCTION_SCHEMA_VERSION: u64 = 10;

/// The type tags of those two kinds
/// (`crates/meerkat-mob/src/operator_instruction.rs:357-360` at v0.9.19).
const RELEASED_OPERATOR_INSTRUCTION_TYPES: [&str; 2] = [
    "operator_instruction_committed",
    "member_instruction_targets_recorded",
];

/// The last release's `MobEventKind`, as far as its decoding rule for the
/// type tag goes: the same tagging, the same variant names, no catch-all.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ReleasedMobEventKind {
    MobCreated {},
    MobDefinitionUpdated {},
    MobOwnerBridgeSessionBound {},
    MobCompleted {},
    MobDestroying {},
    MobDestroyStorageFinalizing {},
    MobReset {},
    MemberSpawned {},
    MemberRetirementStarted {},
    RemoteMemberRuntimeRetired {},
    RemoteMemberSupervisorRevoked {},
    MemberRetired {},
    RespawnTopologyAbandoned {},
    MemberReset {},
    MemberSessionBindingRecovered {},
    ForkJobTerminal {},
    MemberKickoffUpdated {},
    ObjectiveOwnerBound {},
    ObjectiveConcluded {},
    OperatorInstructionCommitted {},
    MemberInstructionTargetsRecorded {},
    MembersWired {},
    MembersWiredBatch {},
    MembersUnwired {},
    ExternalPeerWired {},
    ExternalPeerUnwired {},
    FlowStarted {},
    FlowCompleted {},
    FlowFailed {},
    FlowCanceled {},
    StepDispatched {},
    StepTargetCompleted {},
    StepTargetFailed {},
    RemoteTurnObligationRecorded {},
    RemoteTurnOutcomeResolved {},
    RemoteTurnOutcomeAcknowledged {},
    RemoteTurnOutcomeDisposed {},
    PlacedCompletionLifecycleQuiesceStarted {},
    MobStopped {},
    PlacedCompletionLifecycleQuiesceEnded {},
    PlacedCompletionObligationRecorded {},
    PlacedCompletionCancellationRequested {},
    PlacedCompletionOutcomeResolved {},
    PlacedCompletionOutcomeClosed {},
    PlacedCompletionOutcomeAcknowledged {},
    PlacedCompletionOutcomeDisposed {},
    PlacedKickoffObligationRecorded {},
    PlacedKickoffOutcomeResolved {},
    PlacedKickoffRejectedNoEffect {},
    PlacedKickoffOutcomeAcknowledged {},
    PlacedKickoffOutcomeDisposed {},
    RemoteMemberReleaseConfirmed {},
    RemoteHostBindStarted {},
    RemoteHostBindConfirmed {},
    RemoteHostBindCompleted {},
    RemoteHostBindAbortedNoEffect {},
    RemoteHostRevokeStarted {},
    RemoteHostRevokeConfirmed {},
    RemoteHostRevokeCompleted {},
    StepCompleted {},
    StepFailed {},
    StepSkipped {},
    TopologyViolation {},
    SupervisorEscalation {},
    SupervisorEscalationFailed {},
    OrchestratorResumeNotificationFailed {},
    OperatorActionRecorded {},
}

/// Why the last release's reader refuses a stored row.
#[derive(Debug, PartialEq)]
enum ReleasedRefusal {
    /// Before the kind is read: the envelope, or its stored version.
    Envelope(String),
    /// The enum does not decode the kind. The text is serde's.
    Kind(String),
}

/// The last release's read of one stored row, down to the kind: the steps of
/// `decode_stored_mob_event` that decide whether a row is read at all.
fn released_reader(bytes: &[u8]) -> Result<ReleasedMobEventKind, ReleasedRefusal> {
    let envelope: Value = serde_json::from_slice(bytes)
        .map_err(|error| ReleasedRefusal::Envelope(error.to_string()))?;
    let schema_version = envelope
        .get("schema_version")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            ReleasedRefusal::Envelope("stored mob event missing schema_version".to_string())
        })?;
    let kind = envelope
        .get("event")
        .and_then(|event| event.get("kind"))
        .cloned()
        .ok_or_else(|| {
            ReleasedRefusal::Envelope("stored mob event missing event payload".to_string())
        })?;
    // The version a row must carry depends on its type tag alone, and a tag
    // the release does not know requires the ordinary one.
    let expected = match kind.get("type").and_then(Value::as_str) {
        Some(tag) if RELEASED_OPERATOR_INSTRUCTION_TYPES.contains(&tag) => {
            RELEASED_OPERATOR_INSTRUCTION_SCHEMA_VERSION
        }
        _ => RELEASED_STORED_SCHEMA_VERSION,
    };
    if schema_version != expected {
        return Err(ReleasedRefusal::Envelope(format!(
            "unsupported stored mob event schema_version={schema_version}; expected {expected}"
        )));
    }
    serde_json::from_value(kind).map_err(|error| ReleasedRefusal::Kind(error.to_string()))
}

/// The `event_json` column of every row of the journal at `path`, in cursor
/// order, exactly as stored.
fn journal_rows(path: &std::path::Path) -> Vec<Vec<u8>> {
    let journal = rusqlite::Connection::open(path).expect("open the journal");
    let mut statement = journal
        .prepare("SELECT event_json FROM mob_events ORDER BY cursor")
        .expect("read the journal");
    statement
        .query_map((), |row| row.get::<_, Vec<u8>>(0))
        .expect("read the journal's rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("every row holds stored bytes")
}

/// Append `kinds` to a new journal through this build's store, and answer
/// the journal's path and its rows as stored.
async fn a_journal_of(
    directory: &std::path::Path,
    mob: &MobId,
    kinds: Vec<MobEventKind>,
) -> (std::path::PathBuf, Vec<Vec<u8>>) {
    let path = directory.join("mob.db");
    let events = SqliteMobStores::open(&path)
        .expect("open the mob store")
        .event_store();
    for kind in kinds {
        events
            .append(NewMobEvent::for_test(mob.clone(), kind))
            .await
            .expect("append the event");
    }
    let rows = journal_rows(&path);
    (path, rows)
}

/// The membership type is known by both readers, but only the newer one
/// knows that a marked message must take the initial member turn path.
#[tokio::test]
async fn first_turn_membership_is_fenced_in_a_disposable_journal() {
    use meerkat_mob::event::MemberSpawnedEvent;
    use meerkat_mob::{
        AgentIdentity, AgentRuntimeId, FenceToken, Generation, MobRuntimeMode, ProfileName,
    };

    let directory = tempfile::tempdir().expect("temporary SQLite store");
    let mob = MobId::from("first-turn-downgrade");
    let member = AgentIdentity::from("member");
    let generation = Generation::new(1);
    let mut membership = MemberSpawnedEvent::new(
        member.clone(),
        generation,
        FenceToken::new(1),
        AgentRuntimeId::new(member, generation),
        ProfileName::from("worker"),
    );
    membership.runtime_mode = MobRuntimeMode::TurnDriven;
    let (path, rows) = a_journal_of(
        directory.path(),
        &mob,
        vec![MobEventKind::MemberSpawned(membership)],
    )
    .await;
    let legacy: Value = serde_json::from_slice(&rows[0]).expect("legacy membership");
    assert_eq!(
        released_reader(&rows[0]),
        Ok(ReleasedMobEventKind::MemberSpawned {})
    );
    let store = SqliteMobStores::open(&path)
        .expect("open store")
        .event_store();
    assert_eq!(
        store
            .replay_all()
            .await
            .expect("read ordinary membership")
            .len(),
        1
    );
    drop(store);

    let mut marked = legacy.clone();
    marked["schema_version"] = 11.into();
    marked["event"]["kind"]["kickoff_as_initial_turn"] = true.into();
    marked["event"]["kind"]["kickoff_prompt"] =
        serde_json::to_value(meerkat_core::types::ContentInput::from("first message"))
            .expect("stored prompt");
    let mut no_prompt = marked.clone();
    no_prompt["event"]["kind"]
        .as_object_mut()
        .expect("kind")
        .remove("kickoff_prompt");
    let mut wrong_mode = marked.clone();
    wrong_mode["event"]["kind"]["runtime_mode"] =
        serde_json::to_value(MobRuntimeMode::AutonomousHost).expect("mode");
    let mut wrong_version = marked.clone();
    wrong_version["schema_version"] = RELEASED_STORED_SCHEMA_VERSION.into();
    for (image, expected_error) in [
        (&marked, None),
        (&no_prompt, Some("missing its first message")),
        (&wrong_mode, Some("requires a turn-driven member")),
        (
            &wrong_version,
            Some("unsupported stored mob event schema_version"),
        ),
    ] {
        {
            let conn = rusqlite::Connection::open(&path).expect("open disposable fixture");
            assert_eq!(
                conn.execute(
                    "UPDATE mob_events SET event_json = ?1 WHERE cursor = 1",
                    [serde_json::to_vec(image).expect("fixture bytes")]
                )
                .expect("install fixture"),
                1
            );
        }
        let stored = journal_rows(&path);
        if image["schema_version"] == 11 {
            assert_eq!(
                released_reader(&stored[0]),
                Err(ReleasedRefusal::Envelope(
                    "unsupported stored mob event schema_version=11; expected 9".to_owned()
                ))
            );
        }
        let events = SqliteMobStores::open(&path)
            .expect("open fixture store")
            .event_store();
        let read = events.replay_all().await;
        match expected_error {
            None => assert_eq!(
                read.expect("current reader accepts initial-turn membership")
                    .len(),
                1
            ),
            Some(why) => assert!(
                matches!(read, Err(MobStoreError::Serialization(ref reason)) if reason.contains(why)),
                "malformed membership must stop replay: {read:?}"
            ),
        }
    }
}

/// A member row that carries a member its reader does not know is read as an
/// ordinary member row: the member is not refused, and the row's schema
/// version is the one every member row has.
///
/// The member is `kickoff_notices`, which a build that knows it writes on
/// the row of a member whose spawn asked that its kickoff be told to no
/// peer (`"kickoff_notices": "off"` beside the kind's other members, and
/// nothing else changed). The row here is a real member row of a SQLite
/// journal with that one member added to its stored bytes.
///
/// Two readers read it. The frozen rule of the last release
/// ([`released_reader`]) takes the envelope and the tag: the version is the
/// released one and the kind is a member row. And this build's store reads
/// the journal: one event, whose public form is the same member row as
/// without the member. At the commit that added this row, the store's read
/// and the event's decode are the last release's own code:
/// `git diff v0.9.22 <that commit> -- crates/meerkat-mob/src/event.rs
/// crates/meerkat-mob/src/store/sqlite.rs` prints nothing. A build that
/// knows the member reads the same row to the same public event, and keeps
/// the member for itself.
#[tokio::test]
async fn a_member_row_with_a_kickoff_notices_member_is_read_as_an_ordinary_member_row() {
    use meerkat_mob::event::MemberSpawnedEvent;
    use meerkat_mob::{AgentIdentity, AgentRuntimeId, FenceToken, Generation, ProfileName};

    let directory = tempfile::tempdir().expect("temporary SQLite store");
    let mob = MobId::from("kickoff-notices-downgrade");
    let member = AgentIdentity::from("member");
    let generation = Generation::new(1);
    let membership = MemberSpawnedEvent::new(
        member.clone(),
        generation,
        FenceToken::new(1),
        AgentRuntimeId::new(member, generation),
        ProfileName::from("worker"),
    );
    let (path, rows) = a_journal_of(
        directory.path(),
        &mob,
        vec![MobEventKind::MemberSpawned(membership)],
    )
    .await;
    let ordinary: Value = serde_json::from_slice(&rows[0]).expect("the stored member row");
    assert_eq!(
        ordinary["event"]["kind"].get("kickoff_notices"),
        None,
        "a member row whose spawn stated nothing holds no such member"
    );
    let read_ordinary = {
        let store = SqliteMobStores::open(&path)
            .expect("open store")
            .event_store();
        store.replay_all().await.expect("read the member row")
    };
    assert_eq!(read_ordinary.len(), 1);

    let mut with_the_member = ordinary.clone();
    with_the_member["event"]["kind"]["kickoff_notices"] = "off".into();
    {
        let journal = rusqlite::Connection::open(&path).expect("open the journal");
        assert_eq!(
            journal
                .execute(
                    "UPDATE mob_events SET event_json = ?1 WHERE cursor = 1",
                    [serde_json::to_vec(&with_the_member).expect("the row's bytes")]
                )
                .expect("store the row with the member"),
            1
        );
    }
    let stored = journal_rows(&path);
    assert_eq!(
        serde_json::from_slice::<Value>(&stored[0]).expect("the stored row")["event"]["kind"]["kickoff_notices"],
        "off",
        "the journal holds the member"
    );
    assert_eq!(
        released_reader(&stored[0]),
        Ok(ReleasedMobEventKind::MemberSpawned {}),
        "the last release's rule takes the envelope and the tag"
    );
    let store = SqliteMobStores::open(&path)
        .expect("open store")
        .event_store();
    let read = store
        .replay_all()
        .await
        .expect("the member row with the member is read");
    assert_eq!(read.len(), 1, "one event, the member row");
    assert_eq!(
        serde_json::to_value(&read[0]).expect("the public event"),
        serde_json::to_value(&read_ordinary[0]).expect("the public event"),
        "read as the same member row as without the member"
    );
}

/// The text serde answers for a tag the released enum does not have.
fn unknown_variant(tag: &str) -> String {
    format!("unknown variant `{tag}`, expected one of ")
}

/// `text` up to a decode error's list of the kinds its reader knows, which
/// is long: the printed lines keep the error and the tag it names.
fn without_the_known_kinds(text: &str) -> &str {
    text.split(", expected one of").next().unwrap_or(text)
}

/// The cursors of `events`, in their order.
fn cursors(events: &[MobEvent]) -> Vec<u64> {
    events.iter().map(|event| event.cursor).collect()
}

/// The stored row of the keep's record (`mob_owner_archive_cleanup_cleared`),
/// which this build's store writes into the journal as a host's record, is
/// refused by the last release's reader at the kind, with serde's
/// unknown-variant error: that reader knows the journal's rows as events
/// only. The rows of two event kinds the release has, in the same journal,
/// are read: the copy does not refuse everything.
///
/// This build reads the same journal: its journal read answers the record,
/// and its event reads (the replay, a poll) answer the two events, pass
/// over the record and do not fail.
#[tokio::test]
async fn the_last_releases_reader_refuses_a_stored_owner_archive_cleanup_cleared_row() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mob = MobId::from("journal-of-a-newer-host");
    let (path, _) = a_journal_of(
        directory.path(),
        &mob,
        vec![MobEventKind::MobCompleted, MobEventKind::MobStopped],
    )
    .await;
    let store = SqliteMobStores::open(&path)
        .expect("open the mob store")
        .event_store();
    let record = store
        .append_record(NewMobJournalRecord::for_test(
            mob.clone(),
            MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    assert_eq!(
        record.cursor, 3,
        "the record takes the journal's next cursor"
    );
    let rows = journal_rows(&path);
    assert_eq!(
        rows.len(),
        3,
        "one stored row for each event and one for the record"
    );

    assert_eq!(
        released_reader(&rows[0]),
        Ok(ReleasedMobEventKind::MobCompleted {}),
        "a kind the last release has is read"
    );
    assert_eq!(
        released_reader(&rows[1]),
        Ok(ReleasedMobEventKind::MobStopped {}),
        "a kind the last release has is read"
    );

    // The stored form of the record, as its own pin in `event.rs` has it:
    // the envelope of the events beside it and a kind that is its type tag
    // alone, at the stored version the last release requires of a tag it
    // does not know. So the version check lets the row through.
    let stored: Value = serde_json::from_slice(&rows[2]).expect("the stored row is JSON");
    assert_eq!(
        stored,
        serde_json::json!({
            "schema_version": RELEASED_STORED_SCHEMA_VERSION,
            "event": {
                "cursor": 3,
                "timestamp": stored["event"]["timestamp"],
                "mob_id": mob.as_str(),
                "kind": { "type": "mob_owner_archive_cleanup_cleared" }
            }
        }),
        "the stored form of the record"
    );

    let refusal = released_reader(&rows[2]).expect_err("the last release does not read the row");
    let ReleasedRefusal::Kind(text) = &refusal else {
        panic!("the row is refused at the kind, not before it: {refusal:?}");
    };
    assert!(
        text.starts_with(&unknown_variant("mob_owner_archive_cleanup_cleared")),
        "the refusal is serde's unknown-variant error: {text}"
    );
    println!("stored row: {}", String::from_utf8_lossy(&rows[2]));
    println!(
        "the last release's reader: REFUSED at the kind: {}",
        without_the_known_kinds(text)
    );

    // This build's reads of the same journal.
    let journal = store
        .replay_journal()
        .await
        .expect("this build reads the journal");
    assert_eq!(
        journal.records,
        vec![record.clone()],
        "the journal read answers the record"
    );
    assert_eq!(cursors(&journal.events), vec![1, 2]);
    let replayed = store
        .replay_all()
        .await
        .expect("the event replay does not fail on the record");
    assert_eq!(
        cursors(&replayed),
        vec![1, 2],
        "the event replay answers no event for the record's row"
    );
    let polled = store
        .poll(0, 10)
        .await
        .expect("a poll does not fail on the record");
    assert_eq!(
        cursors(&polled),
        vec![1, 2],
        "a poll answers no event for the record's row"
    );
    let latest = store.latest_cursor().await.expect("the latest cursor");
    assert_eq!(latest, 3, "the journal's latest cursor is the record's");
    println!(
        "this build: journal read: events at cursors {:?}, record {:?} at cursor {}; \
         replay_all: events at cursors {:?}; poll: events at cursors {:?}; latest cursor {latest}",
        cursors(&journal.events),
        record.kind,
        record.cursor,
        cursors(&replayed),
        cursors(&polled),
    );
}

/// A page of events whose cursor range holds a host's record is still a
/// full page: the limit of a poll counts events. A reader that takes a page
/// shorter than its limit as the journal's end (the handle's catch-up, the
/// resume's later read and the store's own watch all do) is right to.
#[tokio::test]
async fn a_page_whose_range_holds_a_record_still_returns_limit_events() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mob = MobId::from("journal-with-a-record-among-events");
    let (path, _) = a_journal_of(directory.path(), &mob, vec![MobEventKind::MobCompleted]).await;
    let store = SqliteMobStores::open(&path)
        .expect("open the mob store")
        .event_store();
    let record = store
        .append_record(NewMobJournalRecord::for_test(
            mob.clone(),
            MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    for kind in [MobEventKind::MobStopped, MobEventKind::MobCompleted] {
        store
            .append(NewMobEvent::for_test(mob.clone(), kind))
            .await
            .expect("append the event");
    }
    assert_eq!(record.cursor, 2, "the record sits between the events");

    let first = store.poll(0, 2).await.expect("the first page");
    assert_eq!(
        cursors(&first),
        vec![1, 3],
        "a page of two events: the record in its range does not count against the limit"
    );
    let second = store.poll(3, 2).await.expect("the second page");
    assert_eq!(
        cursors(&second),
        vec![4],
        "the page after it is shorter than the limit: the journal holds no further event"
    );
    println!(
        "journal: event 1, record 2, events 3 and 4; poll(after 0, limit 2): events at cursors \
         {:?}; poll(after 3, limit 2): events at cursors {:?}",
        cursors(&first),
        cursors(&second),
    );
}

/// The in-memory store keeps one cursor sequence for events and records: a
/// record takes the journal's next cursor, and the event after it the one
/// after that.
#[tokio::test]
async fn the_in_memory_store_allocates_cursors_across_a_record() {
    let mob = MobId::from("in-memory-journal");
    let store = InMemoryMobEventStore::new();
    let first = store
        .append(NewMobEvent::for_test(
            mob.clone(),
            MobEventKind::MobCompleted,
        ))
        .await
        .expect("append the first event");
    let record = store
        .append_record(NewMobJournalRecord::for_test(
            mob.clone(),
            MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    let second = store
        .append(NewMobEvent::for_test(mob.clone(), MobEventKind::MobStopped))
        .await
        .expect("append the second event");
    assert_eq!(
        (first.cursor, record.cursor, second.cursor),
        (1, 2, 3),
        "one cursor sequence for events and records"
    );

    let journal = store.replay_journal().await.expect("the journal read");
    assert_eq!(cursors(&journal.events), vec![1, 3]);
    assert_eq!(journal.records, vec![record.clone()]);
    let replayed = store.replay_all().await.expect("the event replay");
    assert_eq!(cursors(&replayed), vec![1, 3]);
    let polled = store
        .poll(1, 10)
        .await
        .expect("a poll past the first event");
    assert_eq!(cursors(&polled), vec![3], "the poll passes over the record");
    let latest = store.latest_cursor().await.expect("the latest cursor");
    assert_eq!(latest, 3);
    println!(
        "in-memory journal: event at cursor {}, record at cursor {}, event at cursor {}; \
         replay_all: events at cursors {:?}; latest cursor {latest}",
        first.cursor,
        record.cursor,
        second.cursor,
        cursors(&replayed),
    );
}

/// A journal that holds one row of a kind the reading build does not know
/// fails every read that reaches that row, with the store's serialization
/// error: `replay_all`, which the load of a mob uses, and `poll`. The row is
/// not skipped, and a read that ends before the row still answers.
#[tokio::test]
async fn a_journal_row_of_an_unknown_kind_fails_every_store_read_that_reaches_it() {
    const UNKNOWN_KIND: &str = "kind_this_build_does_not_know";

    let directory = tempfile::tempdir().expect("tempdir");
    let mob = MobId::from("journal-with-an-unknown-kind");
    let (path, rows) = a_journal_of(
        directory.path(),
        &mob,
        vec![MobEventKind::MobCompleted, MobEventKind::MobStopped],
    )
    .await;
    assert_eq!(rows.len(), 2);
    let first: Value = serde_json::from_slice(&rows[0]).expect("the stored row is JSON");
    assert_eq!(
        first["event"]["cursor"], 1,
        "the journal's first cursor is 1, so a poll after cursor 0 starts at its first row"
    );

    // One more row, as a newer host's append leaves it: the next cursor, the
    // envelope and stored version of the row before it, and a kind whose
    // type tag this build does not know.
    let journal = rusqlite::Connection::open(&path).expect("open the journal");
    let cursor: i64 = journal
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = 'next_cursor'",
            (),
            |row| row.get(0),
        )
        .expect("the journal's next cursor");
    let mut row: Value = serde_json::from_slice(&rows[1]).expect("the stored row is JSON");
    row["event"]["cursor"] = Value::from(cursor);
    row["event"]["kind"] = serde_json::json!({ "type": UNKNOWN_KIND });
    journal
        .execute(
            "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
            (
                cursor,
                mob.as_str(),
                serde_json::to_vec(&row).expect("encode the row"),
            ),
        )
        .expect("append the row of the unknown kind");
    journal
        .execute(
            "UPDATE mob_event_meta SET value = ?1 WHERE key = 'next_cursor'",
            (cursor + 1,),
        )
        .expect("advance the journal's cursor");
    drop(journal);

    let events = SqliteMobStores::open(&path)
        .expect("the store itself opens")
        .event_store();

    let replay = events
        .replay_all()
        .await
        .expect_err("a replay of the whole journal reaches the row");
    let MobStoreError::Serialization(text) = &replay else {
        panic!("the replay fails as a serialization error: {replay:?}");
    };
    assert!(
        text.starts_with(&unknown_variant(UNKNOWN_KIND)),
        "the store's error is the decode's unknown-variant error: {text}"
    );
    println!(
        "replay_all: FAILED, not skipped: {}",
        without_the_known_kinds(&replay.to_string())
    );

    let poll = events
        .poll(0, 10)
        .await
        .expect_err("a poll that reaches the row fails too");
    assert!(
        matches!(&poll, MobStoreError::Serialization(text) if text.starts_with(&unknown_variant(UNKNOWN_KIND))),
        "the poll fails as the replay does: {poll:?}"
    );
    println!(
        "poll past the row: FAILED, not skipped: {}",
        without_the_known_kinds(&poll.to_string())
    );

    let before = events
        .poll(0, 2)
        .await
        .expect("a poll that ends before the row answers");
    assert_eq!(
        before.len(),
        2,
        "the two rows before the unknown kind are read"
    );
    println!("poll that ends before the row: {} events", before.len());
}

/// How far past the journal's next cursor the row of the unknown kind is
/// written: its cursor is then not its place in the journal.
const CURSOR_GAP: i64 = 4;

/// A journal of `mob` under `directory` with two rows this build reads and,
/// after them, one row of the kind `unknown_kind`, as a newer host's append
/// leaves it: the envelope and stored version of the row before it, a kind
/// whose type tag this build does not know, and a cursor that leaves a gap
/// of [`CURSOR_GAP`] after the rows before it (a journal's cursors only
/// grow; they need not be consecutive). Answers the journal's path and the
/// cursor of that row.
async fn a_journal_that_ends_in_a_row_of_an_unknown_kind(
    directory: &std::path::Path,
    mob: &MobId,
    unknown_kind: &str,
) -> (std::path::PathBuf, i64) {
    let (path, rows) = a_journal_of(
        directory,
        mob,
        vec![MobEventKind::MobCompleted, MobEventKind::MobStopped],
    )
    .await;
    assert_eq!(rows.len(), 2);
    let journal = rusqlite::Connection::open(&path).expect("open the journal");
    let next_cursor: i64 = journal
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = 'next_cursor'",
            (),
            |row| row.get(0),
        )
        .expect("the journal's next cursor");
    let cursor = next_cursor + CURSOR_GAP;
    let mut row: Value = serde_json::from_slice(&rows[1]).expect("the stored row is JSON");
    row["event"]["cursor"] = Value::from(cursor);
    row["event"]["kind"] = serde_json::json!({ "type": unknown_kind });
    journal
        .execute(
            "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
            (
                cursor,
                mob.as_str(),
                serde_json::to_vec(&row).expect("encode the row"),
            ),
        )
        .expect("append the row of the unknown kind");
    journal
        .execute(
            "UPDATE mob_event_meta SET value = ?1 WHERE key = 'next_cursor'",
            (cursor + 1,),
        )
        .expect("advance the journal's cursor");
    (path, cursor)
}

/// A read that one journal row stops says which row it was: the store's
/// error keeps the decode's own text first and ends with the row's cursor,
/// for the replay a mob's load makes, for a poll, and for the store's own
/// reads of the whole journal with no running mob (the definition read and
/// the owner read). The row is the journal's third and its cursor is 7, so
/// an error that named the row's place would not pass. A start that fails
/// on a journal, or keeps a mob aside for it, carries that text as its
/// cause, so the row is found without reading the journal by hand.
#[tokio::test]
async fn a_journal_row_that_does_not_decode_is_named_by_its_cursor() {
    const UNKNOWN_KIND: &str = "kind_this_build_does_not_know";

    let directory = tempfile::tempdir().expect("tempdir");
    let mob = MobId::from("journal-with-a-named-row");
    let (path, cursor) =
        a_journal_that_ends_in_a_row_of_an_unknown_kind(directory.path(), &mob, UNKNOWN_KIND).await;
    assert_eq!(
        cursor, 7,
        "the row of the unknown kind is the journal's third row, and its cursor is not 3"
    );
    let named = format!(" (journal row at cursor {cursor})");

    let events = SqliteMobStores::open(&path)
        .expect("the store itself opens")
        .event_store();
    let replay = events
        .replay_all()
        .await
        .expect_err("a replay of the whole journal reaches the row");
    let poll = events
        .poll(0, 10)
        .await
        .expect_err("a poll that reaches the row fails too");
    let definition = match MobStorage::read_definition_snapshot(&path).await {
        Err(MobDefinitionSnapshotReadError::Read(error)) => error,
        Err(other) => panic!("the definition read fails as a read of the store: {other}"),
        Ok(_) => panic!("the definition read reaches the row"),
    };
    let owner = match MobStorage::read_stored_owner_bridge_binding(&path).await {
        Err(MobStoredOwnerReadError::Read(error)) => error,
        Err(other) => panic!("the owner read fails as a read of the store: {other}"),
        Ok(_) => panic!("the owner read reaches the row"),
    };
    for (read, error) in [
        ("replay_all", &replay),
        ("poll", &poll),
        ("read_definition_snapshot", &definition),
        ("read_stored_owner_bridge_binding", &owner),
    ] {
        let MobStoreError::Serialization(text) = error else {
            panic!("{read} fails as a serialization error: {error:?}");
        };
        assert!(
            text.starts_with(&unknown_variant(UNKNOWN_KIND)),
            "{read}: the decode's own text comes first: {text}"
        );
        assert!(
            text.ends_with(&named),
            "{read}: the error ends with the cursor of the row that stopped it: {text}"
        );
    }
}

/// The stored row of a record of a member's operation owner
/// (`member_operation_owner_recorded`), for each word it can say, as this
/// build's journal holds it on disk: the last release's reader refuses it at
/// the kind, as it refuses the keep's record, so a host stepped back to that
/// release quarantines that mob's store and keeps it.
///
/// The literals are the stored bytes the mob crate's own codec row pins
/// (`test_stored_member_operation_owner_record_byte_literals`); this row
/// reads them with the frozen copy of the last release's reader.
#[test]
fn the_last_releases_reader_refuses_a_stored_member_operation_owner_record_row() {
    for word in ["owner_ended", "released", "owner_end_not_applied"] {
        let stored = format!(
            r#"{{"event":{{"cursor":7,"kind":{{"agent_identity":"worker","operation_owner_member_session_id":"01a232e4-3e5b-7309-92aa-e1d78035fd7b","record":"{word}","type":"member_operation_owner_recorded"}},"mob_id":"test-mob","timestamp":"2026-01-02T03:04:05Z"}},"schema_version":9}}"#
        );
        let refusal = released_reader(stored.as_bytes())
            .expect_err("the last release's reader refuses the record's row");
        let ReleasedRefusal::Kind(text) = &refusal else {
            panic!("the row is refused at its kind, not before: {refusal:?}");
        };
        println!(
            "a record that says {word}: the last release's reader answers REFUSED: {}",
            without_the_known_kinds(text)
        );
        assert!(
            text.starts_with(&unknown_variant("member_operation_owner_recorded")),
            "the refusal names the record's type tag: {text}"
        );
    }
}
