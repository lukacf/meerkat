//! What a settled verdict says, what settles none, and the verdicts a store
//! held open on records that were retired before.

use super::*;
use crate::memory::records::MemoryRecord;
use crate::memory::verdicts::{ReadResolution, VerdictResolution};

const ORCHARD: &str = "orchard";

fn orchard() -> Result<AgentIdentity, Box<dyn Error>> {
    AgentIdentity::parse(ORCHARD)
        .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")).into())
}

fn orchard_scope() -> MemoryScope {
    MemoryScope::Identity {
        realm: TEAM.to_string(),
        identity: ORCHARD.to_string(),
    }
}

/// Every verdict of the realm, the settled ones too, by run and revision.
fn rows(store: &SqliteAgentMemoryStore) -> Result<Vec<DreamAuditVerdict>, Box<dyn Error>> {
    Ok(store.verdict_rows_in_tests(TEAM)?)
}

/// The verdict the run `run_id` queued on `revision`.
fn row_of(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    revision: &str,
) -> Result<DreamAuditVerdict, Box<dyn Error>> {
    rows(store)?
        .into_iter()
        .find(|row| row.run_id == run_id && row.record_id == revision)
        .ok_or_else(|| format!("no verdict of {run_id} on {revision}").into())
}

async fn stored(
    store: &SqliteAgentMemoryStore,
    revision: &str,
) -> Result<MemoryRecord, Box<dyn Error>> {
    store
        .record_by_id(TEAM, revision)
        .await?
        .ok_or_else(|| format!("no stored revision {revision}").into())
}

/// A verdict as a writer that settles none leaves it: open, whatever has
/// become of the revision it judges.
fn left_open(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    revision: &str,
    judged_at_ms: u64,
) -> Result<(), Box<dyn Error>> {
    let conn = store.realm_connection(TEAM)?;
    let guard = conn
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.execute(
        "INSERT INTO dream_audit_verdicts (run_id, record_id, verdict, rationale, created_at_ms) \
         VALUES (?1, ?2, 'dead_weight', 'no reply depended on it', ?3)",
        params![run_id, revision, judged_at_ms as i64],
    )?;
    Ok(())
}

/// The store at `dir` as the launch that speaks for its composition opens
/// it: told so before a realm is opened.
fn opened_by_the_launch_that_speaks(
    dir: &std::path::Path,
) -> Result<SqliteAgentMemoryStore, Box<dyn Error>> {
    let store = SqliteAgentMemoryStore::open(dir)?;
    store.serve_a_launch(true);
    Ok(store)
}

/// A settled verdict says what happened to the revision it judged, who did
/// it and when: the time the record itself was changed.
#[tokio::test]
async fn a_settled_verdict_names_what_happened_and_who() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let watering = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    let seeds = store
        .remember(
            TEAM,
            &gardener()?,
            note("Seed order", "Seeds are ordered in February."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str(), seeds.as_str()]).await?;

    store
        .edit_authored(
            &scope,
            &watering,
            MemoryRecordEdit {
                body: Some("The beds are watered on Fridays.".to_string()),
                ..MemoryRecordEdit::default()
            },
            gardener_author(),
        )
        .await?;
    let replaced = stored(&store, &watering).await?;
    let RecordStatus::Superseded { by } = &replaced.status else {
        return Err(format!("the edit replaced the revision: {:?}", replaced.status).into());
    };
    let settled = row_of(&store, "dream-1", &watering)?;
    assert_eq!(
        ReadResolution::of_verdict(&settled),
        Some(ReadResolution::Typed(VerdictResolution::Superseded {
            successor: Some(by.clone()),
            resolved_by: Some(gardener_author()),
        }))
    );
    assert_eq!(settled.resolved_at_ms, Some(replaced.updated_at_ms));

    let by_a_person = MemoryAuthor::Operator {
        principal: Some("reviewer@example.test".to_string()),
    };
    store
        .forget_by(TEAM, &gardener()?, &seeds, by_a_person.clone())
        .await?;
    let forgotten = stored(&store, &seeds).await?;
    assert_eq!(forgotten.status, RecordStatus::Tombstoned);
    let settled = row_of(&store, "dream-1", &seeds)?;
    assert_eq!(
        ReadResolution::of_verdict(&settled),
        Some(ReadResolution::Typed(VerdictResolution::Tombstoned {
            resolved_by: Some(by_a_person),
        }))
    );
    assert_eq!(settled.resolved_at_ms, Some(forgotten.updated_at_ms));
    Ok(())
}

/// A change the store refuses settles nothing: a forget and an update that
/// name the record from another scope, and a batch the validator rejects
/// whole.
#[tokio::test]
async fn a_refused_change_settles_nothing() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let watering = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;
    let before = rows(&store)?;

    assert!(!store.forget(TEAM, &orchard()?, &watering).await?.deleted);
    assert!(
        store
            .supersede(
                &orchard_scope(),
                &watering,
                fact("Watering day", "The trees are watered on Fridays."),
            )
            .await
            .is_err()
    );
    let rejected = store
        .stage(StagedMutationBatch {
            kind: StagedBatchKind::FreshWrite,
            realm: TEAM.to_string(),
            author: MemoryAuthor::Steward {
                run_id: "dream-2".to_string(),
            },
            ops: vec![
                StagedOp::Tombstone {
                    id: watering.clone(),
                    rationale: None,
                },
                StagedOp::Tombstone {
                    id: "mem-no-such-record".to_string(),
                    rationale: None,
                },
            ],
        })
        .await;
    assert!(rejected.is_err(), "{rejected:?}");

    assert_eq!(rows(&store)?, before);
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &watering)]
    );
    Ok(())
}

/// The settle is part of the transaction that changes the record: a step
/// that retires records and then ends without committing leaves their
/// verdicts open, as it leaves the records.
#[tokio::test]
async fn a_step_that_ends_early_leaves_its_verdicts_open_with_its_records()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let watering = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    let pruning = store
        .remember(
            TEAM,
            &orchard()?,
            note("Pruning month", "The trees are pruned in January."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str(), pruning.as_str()]).await?;
    let before = rows(&store)?;

    // The names are taken in order: the first one's records are retired in
    // the step's transaction before the second one ends the step.
    let names = BTreeSet::from([GARDENER.to_string(), ORCHARD.to_string()]);
    let ended = store.set_plain_names_aside_blocking(
        TEAM,
        "allotment",
        &names,
        now_ms() + 60_000,
        &mut |name| {
            if name == ORCHARD {
                return Err(AgentMemoryError::Io("the step ended here".to_string()));
            }
            Ok(())
        },
    );
    assert!(ended.is_err(), "{ended:?}");

    assert_eq!(
        stored(&store, &watering).await?.status,
        RecordStatus::Active
    );
    assert_eq!(rows(&store)?, before);
    Ok(())
}

/// A verdict queued on a revision that was retired before it was queued is
/// stored settled: the open list never names it. Nobody is named as the
/// resolver, and the time is the verdict's own.
#[tokio::test]
async fn a_verdict_saved_on_a_retired_revision_is_stored_settled() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let watering = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    let rewritten = store
        .supersede(
            &gardener_scope(),
            &watering,
            fact("Watering day", "The beds are watered on Fridays."),
        )
        .await?;

    judged_dead_weight(&store, "dream-1", &[watering.as_str(), rewritten.as_str()]).await?;

    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &rewritten)]
    );
    let settled = row_of(&store, "dream-1", &watering)?;
    assert_eq!(
        ReadResolution::of_verdict(&settled),
        Some(ReadResolution::Typed(VerdictResolution::Superseded {
            successor: Some(rewritten),
            resolved_by: None,
        }))
    );
    assert_eq!(settled.resolved_at_ms, Some(settled.created_at_ms));
    Ok(())
}

/// A store that holds open verdicts on records that were retired before
/// (as a writer that settles none leaves them) has them settled when its
/// realm is opened by the store of the launch that speaks for the
/// composition: what happened from the record's status, the time from the
/// record, nobody named. A verdict on a record that is still active stays
/// open, and a second such open changes nothing.
#[tokio::test]
async fn the_open_of_a_realm_settles_the_verdicts_of_records_retired_before()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let (forgotten, replaced, successor, active) = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let mut revisions = Vec::new();
        for (title, body) in [
            ("Watering day", "The beds are watered on Tuesdays."),
            ("Seed order", "Seeds are ordered in February."),
            ("Compost turn", "The compost is turned every second week."),
        ] {
            revisions.push(
                store
                    .remember(TEAM, &gardener()?, note(title, body))
                    .await?
                    .memory_id,
            );
        }
        let [forgotten, replaced, active] = revisions.as_slice() else {
            return Err("three records were written".into());
        };
        assert!(store.forget(TEAM, &gardener()?, forgotten).await?.deleted);
        let successor = store
            .supersede(
                &gardener_scope(),
                replaced,
                fact("Seed order", "Seeds are ordered in March."),
            )
            .await?;
        // Queued long before the records were retired, and one queued on a
        // revision that was gone already.
        left_open(&store, "dream-1", forgotten, 1)?;
        left_open(&store, "dream-1", replaced, 1)?;
        left_open(&store, "dream-1", active, 1)?;
        left_open(&store, "dream-2", forgotten, u64::MAX / 4)?;
        assert_eq!(open_verdicts(&store).await?.len(), 4);
        (
            forgotten.clone(),
            replaced.clone(),
            successor,
            active.clone(),
        )
    };

    let store = opened_by_the_launch_that_speaks(dir.path())?;
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &active)]
    );
    let of_the_forgotten = row_of(&store, "dream-1", &forgotten)?;
    assert_eq!(
        ReadResolution::of_verdict(&of_the_forgotten),
        Some(ReadResolution::Typed(VerdictResolution::Tombstoned {
            resolved_by: None,
        }))
    );
    assert_eq!(
        of_the_forgotten.resolved_at_ms,
        Some(stored(&store, &forgotten).await?.updated_at_ms)
    );
    let of_the_replaced = row_of(&store, "dream-1", &replaced)?;
    assert_eq!(
        ReadResolution::of_verdict(&of_the_replaced),
        Some(ReadResolution::Typed(VerdictResolution::Superseded {
            successor: Some(successor),
            resolved_by: None,
        }))
    );
    assert_eq!(
        of_the_replaced.resolved_at_ms,
        Some(stored(&store, &replaced).await?.updated_at_ms)
    );
    // The verdict that came after the record was gone is settled at its
    // own time.
    let queued_later = row_of(&store, "dream-2", &forgotten)?;
    assert_eq!(
        queued_later.resolved_at_ms,
        Some(queued_later.created_at_ms)
    );
    let after_the_first_open = rows(&store)?;
    drop(store);

    let store = opened_by_the_launch_that_speaks(dir.path())?;
    assert_eq!(rows(&store)?, after_the_first_open);
    let again =
        store.with_realm_conn(TEAM, |conn| audit_verdicts::settle_retired(conn, None, 100))?;
    assert_eq!(
        again,
        audit_verdicts::SettledRetired {
            settled: 0,
            more: false
        }
    );
    Ok(())
}

/// A candidate launch certifies and changes nothing: the store that serves
/// one settles no verdict when it opens a realm. It counts the verdicts
/// that the open of the launch which speaks for the composition would
/// settle and leaves every row as it is. What a store was told holds for
/// its clones and for the stores it makes for the mobs its launch hosts,
/// and a store nothing told serves no launch that speaks for a composition.
/// The store of the launch that does then settles them at its open, and an
/// open after that changes nothing.
#[tokio::test]
async fn a_candidate_launchs_store_settles_no_verdict_at_its_open() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let (forgotten, active, as_it_was_left) = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let forgotten = store
            .remember(
                TEAM,
                &gardener()?,
                note("Watering day", "The beds are watered on Tuesdays."),
            )
            .await?
            .memory_id;
        let active = store
            .remember(
                TEAM,
                &gardener()?,
                note("Seed order", "Seeds are ordered in February."),
            )
            .await?
            .memory_id;
        assert!(store.forget(TEAM, &gardener()?, &forgotten).await?.deleted);
        left_open(&store, "dream-1", &forgotten, 1)?;
        left_open(&store, "dream-1", &active, 1)?;
        let as_it_was_left = rows(&store)?;
        (forgotten, active, as_it_was_left)
    };

    // The candidate launch's store opens the realm: one verdict stands on a
    // record that was forgotten before, and no row is changed.
    let of_the_candidate = SqliteAgentMemoryStore::open(dir.path())?;
    of_the_candidate.serve_a_launch(false);
    assert_eq!(rows(&of_the_candidate)?, as_it_was_left);
    assert_eq!(open_verdicts(&of_the_candidate).await?.len(), 2);
    let left = of_the_candidate.with_realm_conn(TEAM, |conn| {
        audit_verdicts::leave_retired_at_open(conn, TEAM)
    })?;
    assert_eq!(
        left, 1,
        "the one verdict the open of the launch that speaks for the composition would settle"
    );
    assert_eq!(rows(&of_the_candidate)?, as_it_was_left);
    // A clone of the value, and the store it makes for a mob its launch
    // hosts, serve the launch it serves, whichever it is told.
    let a_clone = of_the_candidate.clone();
    let of_a_hosted_mob = of_the_candidate.of_hosted_mob(
        &meerkat_mob::MobId::from("allotment"),
        meerkat_core::service::MobIncarnationId::mint(),
    )?;
    for speaks in [true, false] {
        of_the_candidate.serve_a_launch(speaks);
        assert_eq!(
            a_clone.speaks_for_composition.load(Ordering::SeqCst),
            speaks
        );
        assert_eq!(
            of_a_hosted_mob
                .speaks_for_composition
                .load(Ordering::SeqCst),
            speaks
        );
    }
    drop(of_a_hosted_mob);
    drop(a_clone);
    drop(of_the_candidate);
    // A store nothing told serves no launch that speaks for a composition.
    let elsewhere = tempfile::tempdir()?;
    let untold = SqliteAgentMemoryStore::open(elsewhere.path())?;
    assert!(!untold.speaks_for_composition.load(Ordering::SeqCst));
    drop(untold);

    // The store of the launch that speaks for the composition settles the
    // one at its open and leaves the verdict on the active record open.
    let store = opened_by_the_launch_that_speaks(dir.path())?;
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &active)]
    );
    assert_eq!(
        ReadResolution::of_verdict(&row_of(&store, "dream-1", &forgotten)?),
        Some(ReadResolution::Typed(VerdictResolution::Tombstoned {
            resolved_by: None,
        }))
    );
    let after_the_authoritative_open = rows(&store)?;
    drop(store);

    // An open after that changes nothing, whichever launch it serves.
    let again = SqliteAgentMemoryStore::open(dir.path())?;
    again.serve_a_launch(false);
    assert_eq!(rows(&again)?, after_the_authoritative_open);
    let left = again.with_realm_conn(TEAM, |conn| {
        audit_verdicts::leave_retired_at_open(conn, TEAM)
    })?;
    assert_eq!(left, 0);
    Ok(())
}

/// Each launch tells the bundled store it serves whether it speaks for its
/// composition, before a realm is opened through it: the stdio gateway
/// where it opens its store, ahead of everything it composes over it, and
/// the builder before its runtime is built, for the store it opens and for
/// a store its host handed to it. Read from the two launches' sources.
#[test]
fn each_launch_tells_its_memory_store_whether_it_speaks_for_its_composition() {
    let source_of = |file: &str| -> String {
        let path = format!("{}/{file}", env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(&path)
            .unwrap_or_default()
            .split_whitespace()
            .collect()
    };

    let gateway = source_of("src/rpc_gateway.rs");
    let opened = gateway.find("crate::SqliteAgentMemoryStore::open(&agent_memory.path)");
    let told = gateway.find(
        "store.serve_a_launch(gateway_options.composition_authority.speaks_for_composition()",
    );
    // The statement that follows the open: nothing is composed over the
    // store between the two.
    assert!(
        matches!(
            (opened, told),
            (Some(opened), Some(told)) if opened < told && told - opened < 1_000
        ),
        "the gateway tells its store what the launch is where it opens it: opened at \
         {opened:?}, told at {told:?}"
    );

    let builder = source_of("src/unified_runtime/builder.rs");
    let said = builder.find(
        "letspeaks_for_composition=mob_spec.composition_authority\
         .speaks_for_composition();",
    );
    // The store its host handed to `agent_memory()`, then the store the
    // build opened or a storage provider's agent memory is.
    let told_the_given = builder.find(
        "self.agent_memory_provider.as_ref().and_then(|provider|provider.as_bundled_store())\
         {store.serve_a_launch(speaks_for_composition);}",
    );
    let told_its_own = builder.find(
        "ifletSome(store)=bundled_memory_store.as_ref()\
         {store.serve_a_launch(speaks_for_composition);",
    );
    let built = builder.find("UnifiedRuntime::bootstrap_for_the_builder(");
    assert!(
        matches!(
            (said, told_the_given, told_its_own, built),
            (Some(said), Some(given), Some(own), Some(built))
                if said < given && given < own && own < built
        ),
        "the builder tells each bundled store it serves what the launch is before its runtime \
         is built: said at {said:?}, the given store told at {told_the_given:?}, its own at \
         {told_its_own:?}, built at {built:?}"
    );
}

/// The settle of what was retired before is bounded: a call settles at most
/// its bound, the oldest first, says that more remain, and later calls
/// settle the rest.
#[tokio::test]
async fn the_settle_of_what_was_retired_before_is_bounded() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let mut retired = Vec::new();
    for at in 1..=5_u64 {
        let revision = store
            .remember(
                TEAM,
                &gardener()?,
                note(
                    &format!("Bed {at}"),
                    &format!("Bed {at} is sown in spring."),
                ),
            )
            .await?
            .memory_id;
        assert!(store.forget(TEAM, &gardener()?, &revision).await?.deleted);
        left_open(&store, "dream-1", &revision, at)?;
        retired.push(revision);
    }

    let first =
        store.with_realm_conn(TEAM, |conn| audit_verdicts::settle_retired(conn, None, 2))?;
    assert_eq!(
        first,
        audit_verdicts::SettledRetired {
            settled: 2,
            more: true
        }
    );
    assert_eq!(
        open_verdicts(&store).await?,
        retired[2..]
            .iter()
            .map(|revision| verdict("dream-1", revision))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        "the two that were queued first are settled"
    );

    let rest =
        store.with_realm_conn(TEAM, |conn| audit_verdicts::settle_retired(conn, None, 10))?;
    assert_eq!(
        rest,
        audit_verdicts::SettledRetired {
            settled: 3,
            more: false
        }
    );
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// While nobody acts on a record, nothing changes its verdicts: reads,
/// recalls, injections, another record's write and a new open of the store
/// leave every verdict on a record that is still active as it was.
#[tokio::test]
async fn nobody_acting_changes_no_verdict_on_a_record_that_is_still_active()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let before = {
        let store = SqliteAgentMemoryStore::open(dir.path())?;
        let watering = store
            .remember(
                TEAM,
                &gardener()?,
                note("Watering day", "The beds are watered on Tuesdays."),
            )
            .await?
            .memory_id;
        judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;
        judged_dead_weight(&store, "dream-2", &[watering.as_str()]).await?;
        let before = rows(&store)?;
        assert!(before.iter().all(|row| row.resolved_at_ms.is_none()));

        store
            .recall(AgentMemoryRecallRequest {
                identity: gardener()?,
                realm: TEAM.to_string(),
                query_text: None,
                query_terms: Vec::new(),
                selection: crate::identity_first::agent_memory::AgentMemorySelection::Always,
                max_entries: 8,
            })
            .await?;
        store
            .manifest(&[gardener_scope()], ManifestTier::Full)
            .await?;
        store.open_dream_audit_verdicts(TEAM, 16).await?;
        store.open_verdicts(&gardener_scope(), None, 16).await?;
        store
            .mark_usage(TEAM, std::slice::from_ref(&watering), UsageEvent::Injected)
            .await?;
        store
            .log_injections(
                TEAM,
                &[InjectionLogEntry {
                    record_id: watering.clone(),
                    identity: GARDENER.to_string(),
                    session_key: Some("session-1".to_string()),
                    surface: InjectionSurface::Turn,
                    at_ms: now_ms(),
                }],
            )
            .await?;
        store
            .remember(
                TEAM,
                &gardener()?,
                note("Seed order", "Seeds are ordered in February."),
            )
            .await?;
        assert_eq!(rows(&store)?, before);
        before
    };

    // The open that settles what was retired before changes nothing here.
    let store = opened_by_the_launch_that_speaks(dir.path())?;
    assert_eq!(rows(&store)?, before);
    Ok(())
}

/// A store that holds settled verdicts is the store a release before could
/// open: the schema version is the one it wrote, and the list of open
/// verdicts it reads names the open ones and no settled one.
#[tokio::test]
async fn a_store_with_settled_verdicts_keeps_its_version_and_its_open_list()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let mut revisions = Vec::new();
    for (title, body) in [
        ("Watering day", "The beds are watered on Tuesdays."),
        ("Seed order", "Seeds are ordered in February."),
        ("Compost turn", "The compost is turned every second week."),
    ] {
        revisions.push(
            store
                .remember(TEAM, &gardener()?, note(title, body))
                .await?
                .memory_id,
        );
    }
    let [kept, forgotten, open] = revisions.as_slice() else {
        return Err("three records were written".into());
    };
    judged_dead_weight(
        &store,
        "dream-1",
        &[kept.as_str(), forgotten.as_str(), open.as_str()],
    )
    .await?;
    store
        .keep_record(
            &gardener_scope(),
            kept,
            "still how the beds are watered",
            gardener_author(),
        )
        .await?
        .ok_or("the record is the gardener's")?;
    assert!(store.forget(TEAM, &gardener()?, forgotten).await?.deleted);

    let listed = store.open_dream_audit_verdicts(TEAM, 16).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].record_id, *open);
    assert_eq!(listed[0].resolved_at_ms, None);
    assert_eq!(listed[0].resolution, None);
    let conn = store.realm_connection(TEAM)?;
    let guard = conn
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(
        meerkat_sqlite::domain_version(&guard, "meta-memory")?,
        Some(3)
    );
    Ok(())
}

/// The free text the store's earlier resolving call writes is kept as it
/// is and read back untyped: it is never taken for an outcome, and a
/// revision it settled is not a kept one.
#[tokio::test]
async fn a_free_text_resolution_is_read_back_untyped() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let watering = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;

    assert_eq!(
        store
            .resolve_dream_audit_verdicts(TEAM, &watering, "retired")
            .await?,
        1
    );

    let settled = row_of(&store, "dream-1", &watering)?;
    assert_eq!(settled.resolution.as_deref(), Some("retired"));
    assert_eq!(
        ReadResolution::of_verdict(&settled),
        Some(ReadResolution::Untyped("retired".to_string()))
    );
    assert!(open_verdicts(&store).await?.is_empty());
    assert!(
        store
            .kept_revisions(TEAM, std::slice::from_ref(&watering))
            .await?
            .is_empty()
    );
    Ok(())
}
