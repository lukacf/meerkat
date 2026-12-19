//! The store of a candidate launch. A candidate launch runs on the
//! directory of the authoritative launch and is to change nothing in it:
//! its store makes no directory and no realm file, and writes to no realm
//! file that is there.

use super::*;

/// Every file under `dir` by its path below it, with its bytes. The
/// sidecar files of a SQLite file in WAL mode (`-shm`, `-wal`) are left
/// out: every connection that opens the file makes or rewrites them, a
/// reader's too, and a row one of them holds shows as a row of its table.
fn files_under(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, below: &str, found: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if below.is_empty() {
                name.clone()
            } else {
                format!("{below}/{name}")
            };
            if entry.path().is_dir() {
                walk(&entry.path(), &path, found);
            } else if !name.ends_with("-shm") && !name.ends_with("-wal") {
                found.insert(path, fs::read(entry.path()).unwrap_or_default());
            }
        }
    }
    let mut found = std::collections::BTreeMap::new();
    walk(dir, "", &mut found);
    found
}

/// The names of the files [`files_under`] finds.
fn names_under(dir: &Path) -> Vec<String> {
    files_under(dir).into_keys().collect()
}

/// A batch that creates one record of the test identity in `realm`.
fn one_create(realm: &str, title: &str) -> Result<StagedMutationBatch, Box<dyn Error>> {
    Ok(StagedMutationBatch {
        kind: StagedBatchKind::FreshWrite,
        realm: realm.to_string(),
        author: MemoryAuthor::Application,
        ops: vec![StagedOp::Create {
            id: None,
            scope: identity_scope(realm)?,
            record: payload(title, &format!("{title} body")),
            trust: TrustTier::AgentObserved,
            derived_from: Vec::new(),
            rationale: None,
            created_at_ms: None,
            updated_at_ms: None,
        }],
    })
}

/// A realm as a launch that speaks for its composition leaves it, with
/// what the next open of such a launch would act on: one record it keeps,
/// one staged batch older than the day a staged batch is kept, and one
/// memory file of an earlier release that no open has imported. Answers
/// the kept record's id and the memory file's path.
async fn realm_with_work_for_the_next_open(
    root: &Path,
    realm: &str,
) -> Result<(MemoryId, PathBuf), Box<dyn Error>> {
    let id = identity()?;
    let kept = {
        let speaking = SqliteAgentMemoryStore::open(root)?;
        let kept = speaking
            .remember(
                realm,
                &id,
                new_memory("Desk hours", "The desk answers until six."),
            )
            .await?;
        speaking
            .stage(one_create(realm, "Staged long ago")?)
            .await?;
        let conn = speaking.realm_connection(realm)?;
        let guard = conn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.execute(
            "UPDATE stage SET created_at_ms = created_at_ms - ?1",
            params![(STAGE_GC_MAX_AGE_MS + 60_000) as i64],
        )?;
        kept.memory_id
    };
    let file = write_markdown_import_fixture(
        root,
        realm,
        &id,
        &[AgentMemoryRecord {
            memory_id: "mem-kept-in-a-file".to_string(),
            title: "Kept in a file".to_string(),
            body: "An earlier release kept this in a file.".to_string(),
            tags: Vec::new(),
            created_at_ms: 101,
            updated_at_ms: 102,
        }],
    )?;
    Ok((kept, file))
}

/// The rows of `table` in the dump of a realm file, without the table's
/// definition.
fn rows_of(tables: &std::collections::BTreeMap<String, Vec<String>>, table: &str) -> usize {
    tables
        .get(table)
        .map_or(0, |lines| lines.len().saturating_sub(1))
}

#[tokio::test]
async fn a_candidate_launchs_store_over_no_directory_answers_empty_and_makes_nothing()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("agent-memory");
    let id = identity()?;

    let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(&root)?;
    assert!(
        candidate
            .recall(recall_all(id.clone(), "team"))
            .await?
            .is_empty(),
        "a realm with no file is answered as an empty realm"
    );
    assert!(
        candidate
            .manifest(&[identity_scope("team")?], ManifestTier::Full)
            .await?
            .is_empty(),
        "and so is its manifest"
    );
    let written = candidate
        .remember("team", &id, new_memory("A fact", "Its body"))
        .await;
    assert!(
        written.is_err(),
        "a write through the store of a candidate launch is refused: {written:?}"
    );
    assert!(
        candidate.recall(recall_all(id, "team")).await?.is_empty(),
        "the refused write left the realm empty"
    );
    drop(candidate);

    assert!(
        !root.exists() && names_under(dir.path()).is_empty(),
        "the store of a candidate launch made nothing: {:?}",
        names_under(dir.path())
    );
    Ok(())
}

#[tokio::test]
async fn a_candidate_launchs_open_of_a_realm_changes_nothing_in_it() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = identity()?;
    let (kept, file) = realm_with_work_for_the_next_open(root, "team").await?;
    let realm_file = root.join("team.sqlite3");
    let tables_before = crate::test_store_dump::every_table_of(&realm_file)?;
    let files_before = files_under(root);
    let staged_before = rows_of(&tables_before, "stage");
    assert!(
        staged_before > 0 && file.exists(),
        "the realm holds an aged staged batch ({staged_before}) and a memory file no open has \
         imported"
    );

    let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(root)?;
    let recalled: Vec<MemoryId> = candidate
        .recall(recall_all(id.clone(), "team"))
        .await?
        .into_iter()
        .map(|record| record.memory_id)
        .collect();
    assert_eq!(
        recalled,
        [kept.clone()],
        "a candidate's recall answers the record the realm holds, and none from the memory file"
    );
    assert_eq!(
        candidate
            .manifest(&[identity_scope("team")?], ManifestTier::Full)
            .await?
            .len(),
        1,
        "and its manifest lists that one record"
    );
    // The count a recall leaves on each record it answers, and the row an
    // injection leaves in the ledger: neither is written, neither fails its
    // caller, and each is counted for the realm's census line.
    candidate
        .mark_usage(
            "team",
            std::slice::from_ref(&kept),
            UsageEvent::ExplicitRecall,
        )
        .await?;
    candidate
        .log_injections(
            "team",
            &[crate::memory::records::InjectionLogEntry {
                record_id: kept.clone(),
                identity: id.as_str().to_string(),
                session_key: None,
                surface: crate::memory::records::InjectionSurface::Build,
                at_ms: 1,
            }],
        )
        .await?;
    assert_eq!(
        candidate.left_by_a_candidate_launch("team"),
        LeftByACandidateLaunch {
            staged_batches: staged_before as u64,
            memory_files: 1,
            usage_marks: 1,
            injections: 1,
        },
        "what the candidate's store left to the authoritative launch, by kind"
    );
    let written = candidate
        .remember("team", &id, new_memory("Another fact", "Another body"))
        .await;
    assert!(
        written.is_err(),
        "any other write through the store of a candidate launch is refused: {written:?}"
    );
    drop(candidate);

    assert_eq!(
        tables_before,
        crate::test_store_dump::every_table_of(&realm_file)?,
        "every row of every table of the realm is as it was: no staged batch deleted, no \
         record imported, no recall counted"
    );
    assert_eq!(
        names_under(root),
        files_before.keys().cloned().collect::<Vec<_>>(),
        "no file was made, renamed or removed"
    );
    assert!(
        files_before == files_under(root),
        "and every file holds the bytes it held"
    );

    // The same realm at the open of a launch that speaks: it does what the
    // candidate left to it.
    let speaking = SqliteAgentMemoryStore::open(root)?;
    let mut recalled: Vec<MemoryId> = speaking
        .recall(recall_all(id, "team"))
        .await?
        .into_iter()
        .map(|record| record.memory_id)
        .collect();
    recalled.sort();
    let mut expected = vec![kept, "mem-kept-in-a-file".to_string()];
    expected.sort();
    assert_eq!(
        recalled, expected,
        "the launch that speaks imports the memory file"
    );
    drop(speaking);
    assert!(
        !file.exists(),
        "and gives the imported file its new name: {:?}",
        names_under(root)
    );
    assert_eq!(
        rows_of(
            &crate::test_store_dump::every_table_of(&realm_file)?,
            "stage"
        ),
        0,
        "and deletes the aged staged batch"
    );
    Ok(())
}

#[tokio::test]
async fn a_store_told_that_it_serves_a_candidate_launch_changes_nothing_either()
-> Result<(), Box<dyn Error>> {
    // A store its host opened and handed to a launch is told which launch
    // it serves after it was opened.
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let (kept, _file) = realm_with_work_for_the_next_open(root, "team").await?;
    let realm_file = root.join("team.sqlite3");
    let tables_before = crate::test_store_dump::every_table_of(&realm_file)?;
    let files_before = files_under(root);

    let told = SqliteAgentMemoryStore::open(root)?;
    told.serve_a_launch(false);
    let recalled = told.recall(recall_all(identity()?, "team")).await?;
    assert_eq!(
        recalled
            .iter()
            .map(|record| record.memory_id.as_str())
            .collect::<Vec<_>>(),
        [kept.as_str()]
    );
    drop(told);

    assert_eq!(
        tables_before,
        crate::test_store_dump::every_table_of(&realm_file)?,
        "the open of a store told that it serves a candidate launch changed no row"
    );
    assert!(
        files_before == files_under(root),
        "and no file: {:?}",
        names_under(root)
    );
    Ok(())
}

/// A store its host opened, and wrote through, before a launch told it
/// what it serves holds connections that take writes. Told that it serves
/// a candidate launch, it forgets them, and so does the store it made for
/// a hosted mob: each realm is opened again at its next use, as a
/// candidate's, and takes no write from then on.
#[tokio::test]
async fn a_store_told_after_it_opened_a_realm_takes_no_write_from_then_on()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = identity()?;

    // The host's own open and use, before any launch: its writes land.
    let store = SqliteAgentMemoryStore::open(root)?;
    let kept = store
        .remember(
            "team",
            &id,
            new_memory("Desk hours", "The desk answers until six."),
        )
        .await?
        .memory_id;
    let of_the_mob = store.of_hosted_mob_in_tests(&meerkat_mob::MobId::from("second"))?;
    let kept_by_the_mob = of_the_mob
        .remember("mob.second", &id, new_memory("A fact", "Its body"))
        .await?
        .memory_id;
    let realm_file = store.path_for_realm("team");
    let realm_file_of_the_mob = of_the_mob.path_for_realm("mob.second");

    store.serve_a_launch(false);
    let tables_before = crate::test_store_dump::every_table_of(&realm_file)?;
    let tables_of_the_mob_before = crate::test_store_dump::every_table_of(&realm_file_of_the_mob)?;
    let files_before = files_under(root);

    for (value, realm, held) in [
        (&store, "team", &kept),
        (&of_the_mob, "mob.second", &kept_by_the_mob),
    ] {
        let recalled: Vec<MemoryId> = value
            .recall(recall_all(id.clone(), realm))
            .await?
            .into_iter()
            .map(|record| record.memory_id)
            .collect();
        assert_eq!(
            recalled,
            [held.clone()],
            "{realm}: the realm is read as it was"
        );
        let written = value
            .remember(realm, &id, new_memory("Another fact", "Another body"))
            .await;
        assert!(
            written.is_err(),
            "{realm}: a write is refused in a realm the store opened before it was told that \
             it serves a candidate launch: {written:?}"
        );
    }
    drop(of_the_mob);
    drop(store);

    assert_eq!(
        tables_before,
        crate::test_store_dump::every_table_of(&realm_file)?,
        "every row of every table of the launch's realm is as it was"
    );
    assert_eq!(
        tables_of_the_mob_before,
        crate::test_store_dump::every_table_of(&realm_file_of_the_mob)?,
        "and of the hosted mob's realm"
    );
    assert!(
        files_before == files_under(root),
        "and no file was made or changed: {:?}",
        names_under(root)
    );
    Ok(())
}

/// Review-by times under the store of a candidate launch. The times are a
/// side table in the realm file, made by the first write of a time. A
/// candidate's store reads them as every store does, so a record past its
/// time comes last in its recall too. It sets, moves and clears none: each
/// is a write, and is refused as every write through it is. And its open of
/// a realm file whose side storage is of a later version than this build
/// knows says so once in the log, as every open does.
#[tokio::test]
async fn a_candidate_launchs_store_reads_review_by_times_and_writes_none()
-> Result<(), Box<dyn Error>> {
    use crate::identity_first::agent_memory::{RecordReviewBy, ReviewByOutcome};

    /// A time that has passed, and one that has not.
    const PAST: u64 = 1_000;
    const FUTURE: u64 = 4_102_444_800_000;

    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let id = identity()?;
    let scope = identity_scope("team")?;
    let realm_file = root.join("team.sqlite3");
    let ids = |records: Vec<AgentMemoryRecord>| -> Vec<MemoryId> {
        records.into_iter().map(|record| record.memory_id).collect()
    };

    // The launch that speaks leaves two records, the newer one past its
    // time: its own recall answers that one last.
    let (older, newer) = {
        let speaking = SqliteAgentMemoryStore::open(root)?;
        let older = speaking
            .remember(
                "team",
                &id,
                new_memory("Desk hours", "The desk answers until six."),
            )
            .await?
            .memory_id;
        let newer = speaking
            .remember(
                "team",
                &id,
                new_memory("Desk phone", "The desk answers on 4411."),
            )
            .await?
            .memory_id;
        // The order of the two never rests on the clock.
        speaking.with_realm_conn("team", |conn| {
            for (at_ms, memory_id) in [(1_000_i64, &older), (2_000, &newer)] {
                conn.execute(
                    "UPDATE records SET created_at_ms = ?1, updated_at_ms = ?1 \
                     WHERE memory_id = ?2",
                    params![at_ms, memory_id],
                )
                .map_err(sql_err)?;
            }
            Ok(())
        })?;
        let set = speaking
            .set_review_by(&scope, &newer, Some(PAST), MemoryAuthor::Application)
            .await?;
        assert!(matches!(set, ReviewByOutcome::Set { .. }), "{set:?}");
        assert_eq!(
            ids(speaking.recall(recall_all(id.clone(), "team")).await?),
            [older.clone(), newer.clone()],
            "for the launch that speaks, the record past its time comes last"
        );
        (older, newer)
    };
    let tables_before = crate::test_store_dump::every_table_of(&realm_file)?;
    let files_before = files_under(root);

    let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(root)?;
    assert_eq!(
        ids(candidate.recall(recall_all(id.clone(), "team")).await?),
        [older.clone(), newer.clone()],
        "a candidate's recall reads the times: the same order"
    );
    assert_eq!(
        candidate
            .review_by_of(&scope)
            .await?
            .iter()
            .map(|time| (time.record_id.as_str(), time.review_by_ms))
            .collect::<Vec<_>>(),
        [(newer.as_str(), PAST)],
        "and its read of the times answers the one that is set"
    );
    for (memory_id, time, what) in [
        (&older, Some(FUTURE), "a set"),
        (&newer, Some(FUTURE), "a move"),
        (&newer, None, "a clear"),
    ] {
        let written = candidate
            .set_review_by(&scope, memory_id, time, MemoryAuthor::Application)
            .await;
        assert!(
            written.is_err(),
            "{what} of a time through the store of a candidate launch is refused: {written:?}"
        );
    }
    drop(candidate);
    assert_eq!(
        tables_before,
        crate::test_store_dump::every_table_of(&realm_file)?,
        "every row of every table of the realm is as it was"
    );
    assert!(
        files_before == files_under(root),
        "and no file was made or changed: {:?}",
        names_under(root)
    );

    // A later release's step on the side storage: a column this build does
    // not know, and the ledger row at that release's version.
    {
        let speaking = SqliteAgentMemoryStore::open(root)?;
        speaking.with_realm_conn("team", |conn| {
            conn.execute_batch(
                "ALTER TABLE memory_review_by ADD COLUMN reviewed_by TEXT; \
                 UPDATE meerkat_schema SET version = 2 WHERE domain = 'meta-memory-review-by';",
            )
            .map_err(sql_err)?;
            Ok(())
        })?;
    }
    // A candidate's store opens the realm file, and a second operation of
    // the same store opens nothing.
    let (opened, log) = crate::test_diagnostics::capture_warnings(async {
        let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(root)?;
        candidate.with_realm_conn("team", |_| Ok(()))?;
        candidate.with_realm_conn("team", |_| Ok(()))?;
        Ok::<_, AgentMemoryError>(candidate)
    })
    .await;
    let candidate = opened?;
    assert_eq!(
        candidate.review_by_of(&scope).await?,
        Vec::<RecordReviewBy>::new(),
        "no time is read from a storage of a later version"
    );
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

#[tokio::test]
async fn a_candidate_launchs_store_finishes_no_release_an_earlier_start_left()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let left = root
        .join(HOSTED_MOBS_DIR)
        .join(format!("mob-second{RELEASED_SUFFIX}"));
    fs::create_dir_all(&left)?;
    fs::write(left.join("team.sqlite3"), b"what the release left")?;
    let files_before = files_under(root);

    let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(root)?;
    candidate.finish_releases_of_hosted_mobs();
    assert!(
        files_before == files_under(root),
        "a candidate launch removes nothing a release left: {:?}",
        names_under(root)
    );

    // The start of a launch that speaks removes it.
    let speaking = SqliteAgentMemoryStore::open(root)?;
    speaking.finish_releases_of_hosted_mobs();
    assert!(
        !left.exists(),
        "the launch that speaks finishes the release: {:?}",
        names_under(root)
    );
    Ok(())
}

#[tokio::test]
async fn the_store_a_candidate_launch_makes_for_a_hosted_mob_makes_no_directory()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("agent-memory");
    let id = identity()?;
    let candidate = SqliteAgentMemoryStore::open_for_candidate_launch(&root)?;
    let of_the_mob = candidate.of_hosted_mob_in_tests(&meerkat_mob::MobId::from("second"))?;

    assert!(
        of_the_mob
            .recall(recall_all(id.clone(), "mob.second"))
            .await?
            .is_empty(),
        "a hosted mob with no memory yet is answered as empty"
    );
    let written = of_the_mob
        .remember("mob.second", &id, new_memory("A fact", "Its body"))
        .await;
    assert!(
        written.is_err(),
        "a write through a hosted mob's store on a candidate launch is refused: {written:?}"
    );
    drop(of_the_mob);
    drop(candidate);

    assert!(
        !root.exists() && names_under(dir.path()).is_empty(),
        "nothing was made for the hosted mob: {:?}",
        names_under(dir.path())
    );
    Ok(())
}
