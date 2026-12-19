//! What a record's keeper reads of the open verdicts of its scope, and its
//! answer that a record is kept.

use super::*;
use crate::memory::records::MemoryRecord;
use crate::memory::verdicts::{
    KeepNotApplied, MAX_KEEP_REASON_BYTES, OpenVerdictCursor, ReadResolution, VerdictResolution,
};

const BAKER: &str = "baker";

fn baker() -> Result<AgentIdentity, Box<dyn Error>> {
    AgentIdentity::parse(BAKER)
        .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")).into())
}

fn baker_scope() -> MemoryScope {
    MemoryScope::Identity {
        realm: TEAM.to_string(),
        identity: BAKER.to_string(),
    }
}

/// `count` records of `identity`, in the order they were written.
async fn written(
    store: &SqliteAgentMemoryStore,
    identity: &AgentIdentity,
    what: &str,
    count: usize,
) -> Result<Vec<String>, Box<dyn Error>> {
    let mut revisions = Vec::with_capacity(count);
    for nth in 0..count {
        revisions.push(
            store
                .remember(
                    TEAM,
                    identity,
                    note(
                        &format!("{what} {nth}"),
                        &format!("{what} {nth} is looked after in its own week."),
                    ),
                )
                .await?
                .memory_id,
        );
    }
    Ok(revisions)
}

/// Every page of the open verdicts of `scope`, read to the end by the
/// cursor each page answers: the revisions in the order they were shown.
async fn read_through(
    store: &SqliteAgentMemoryStore,
    scope: &MemoryScope,
    page_size: usize,
) -> Result<Vec<Vec<String>>, Box<dyn Error>> {
    let mut pages = Vec::new();
    let mut after: Option<OpenVerdictCursor> = None;
    loop {
        let page = store.open_verdicts(scope, after.clone(), page_size).await?;
        pages.push(
            page.records
                .iter()
                .map(|under| under.record.id.clone())
                .collect(),
        );
        match page.next {
            // A cursor is passed back in the text form a caller is given.
            Some(next) => {
                after = Some(
                    OpenVerdictCursor::decode(&next.encode())
                        .ok_or("a cursor's text names the cursor")?,
                );
            }
            None => return Ok(pages),
        }
    }
}

fn row_of(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    revision: &str,
) -> Result<DreamAuditVerdict, Box<dyn Error>> {
    store
        .verdict_rows_in_tests(TEAM)?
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

/// A scope with 300 records, 40 of them under an open dead-weight verdict,
/// is read through in pages: each of the 40 is shown once, the one that has
/// waited longest first, and no record of another scope is shown. A record
/// that is forgotten between two pages is not shown, and moves no other.
#[tokio::test]
async fn open_verdicts_page_through_a_scope_once_each() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 300).await?;
    let loaves = written(&store, &baker()?, "Loaf", 5).await?;
    // Three dreams judge 40 of the gardener's records, and the first one
    // judges three of the baker's.
    let judged: Vec<&str> = beds
        .iter()
        .step_by(7)
        .take(40)
        .map(String::as_str)
        .collect();
    assert_eq!(judged.len(), 40);
    let of_the_baker: Vec<&str> = loaves.iter().take(3).map(String::as_str).collect();
    judged_dead_weight(&store, "dream-1", &judged[..15]).await?;
    judged_dead_weight(&store, "dream-1", &of_the_baker).await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    judged_dead_weight(&store, "dream-2", &judged[10..30]).await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    judged_dead_weight(&store, "dream-3", &judged[30..]).await?;

    let pages = read_through(&store, &gardener_scope(), 16).await?;
    assert_eq!(
        pages.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![16, 16, 8]
    );
    let shown: Vec<String> = pages.into_iter().flatten().collect();
    assert_eq!(
        shown.iter().cloned().collect::<BTreeSet<_>>(),
        judged
            .iter()
            .map(|revision| (*revision).to_string())
            .collect::<BTreeSet<_>>(),
        "each record under an open verdict, and no other"
    );
    assert_eq!(shown.len(), 40, "each of them once");
    // The ones the first dream judged come before the ones only a later
    // dream judged.
    let first_dream: BTreeSet<&str> = judged[..15].iter().copied().collect();
    assert!(
        shown[..15]
            .iter()
            .all(|revision| first_dream.contains(revision.as_str()))
    );

    // Another scope reads its own three, and nothing of the gardener's.
    assert_eq!(
        read_through(&store, &baker_scope(), 16)
            .await?
            .into_iter()
            .flatten()
            .collect::<BTreeSet<_>>(),
        of_the_baker
            .iter()
            .map(|revision| (*revision).to_string())
            .collect::<BTreeSet<_>>()
    );

    // A record that is forgotten after the first page was read is not
    // shown on a later one, and every other record still is, once.
    let first = store.open_verdicts(&gardener_scope(), None, 16).await?;
    let gone = shown[20].clone();
    assert!(store.forget(TEAM, &gardener()?, &gone).await?.deleted);
    let mut again: Vec<String> = first
        .records
        .iter()
        .map(|under| under.record.id.clone())
        .collect();
    let mut after = first.next;
    while let Some(cursor) = after {
        let page = store
            .open_verdicts(&gardener_scope(), Some(cursor), 16)
            .await?;
        again.extend(page.records.iter().map(|under| under.record.id.clone()));
        after = page.next;
    }
    let expected: Vec<String> = shown
        .iter()
        .filter(|revision| **revision != gone)
        .cloned()
        .collect();
    assert_eq!(again, expected);
    Ok(())
}

/// A record under an open verdict is shown whole, under its record id, with
/// when it was first written, how this revision was used and each open
/// verdict on it. Reading it marks no recall.
#[tokio::test]
async fn open_verdicts_carry_the_record_whole_with_its_usage() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let first = store
        .remember_authored(
            &scope,
            NewMemoryRecord {
                kind: MemoryKind::Procedure,
                description: "When the beds are dry".to_string(),
                tags: vec!["beds".to_string()],
                ..fact("Watering day", "The beds are watered on Tuesdays.")
            },
            gardener_author(),
        )
        .await?
        .memory_id;
    let first_written_at_ms = stored(&store, &first).await?.created_at_ms;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    store
        .edit_authored(
            &scope,
            &first,
            MemoryRecordEdit {
                body: Some("The beds are watered on Fridays.".to_string()),
                ..MemoryRecordEdit::default()
            },
            gardener_author(),
        )
        .await?;
    let RecordStatus::Superseded { by: active } = stored(&store, &first).await?.status else {
        return Err("the edit wrote a new revision".into());
    };
    for (surface, at_ms) in [
        (InjectionSurface::Turn, 10),
        (InjectionSurface::Build, 11),
        (InjectionSurface::Turn, 12),
    ] {
        store
            .log_injections(
                TEAM,
                &[InjectionLogEntry {
                    record_id: active.clone(),
                    identity: GARDENER.to_string(),
                    session_key: Some("session-1".to_string()),
                    surface,
                    at_ms,
                }],
            )
            .await?;
        store
            .mark_usage(TEAM, std::slice::from_ref(&active), UsageEvent::Injected)
            .await?;
    }
    store
        .mark_usage(
            TEAM,
            std::slice::from_ref(&active),
            UsageEvent::ExplicitRecall,
        )
        .await?;
    judged_dead_weight(&store, "dream-1", &[active.as_str()]).await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    judged_dead_weight(&store, "dream-2", &[active.as_str()]).await?;

    let page = store.open_verdicts(&scope, None, 16).await?;
    assert_eq!(page.next, None);
    let [under] = page.records.as_slice() else {
        return Err(format!("one record is under a verdict: {:?}", page.records).into());
    };
    assert_eq!(under.record_id, first, "the id that names the record");
    assert_eq!(under.record.id, active, "its active revision");
    assert_eq!(under.first_written_at_ms, first_written_at_ms);
    assert!(under.record.updated_at_ms > first_written_at_ms);
    assert_eq!(under.record.kind, MemoryKind::Procedure);
    assert_eq!(under.record.title, "Watering day");
    assert_eq!(under.record.description, "When the beds are dry");
    assert_eq!(under.record.body, "The beds are watered on Fridays.");
    assert_eq!(under.record.tags, vec!["beds".to_string()]);
    assert_eq!(under.turn_injections, 2);
    let mut without_counters = under.clone();
    without_counters.record.usage = Default::default();
    assert_eq!(
        without_counters.usage_report(),
        serde_json::json!({"status":"unmeasured","turn_injections":2})
    );
    assert_eq!(
        under
            .record
            .usage
            .counts()
            .ok_or("missing counters")?
            .injected_count,
        3
    );
    assert_eq!(
        under
            .record
            .usage
            .counts()
            .ok_or("missing counters")?
            .explicit_recall_count,
        1
    );
    assert_eq!(
        under
            .verdicts
            .iter()
            .map(|verdict| (verdict.run_id.as_str(), verdict.verdict.as_str()))
            .collect::<Vec<_>>(),
        vec![("dream-1", "dead_weight"), ("dream-2", "dead_weight")],
        "each open verdict, the oldest first"
    );
    assert!(
        under
            .verdicts
            .iter()
            .all(|verdict| verdict.rationale == "no reply depended on it")
    );

    // The read is no recall: a second read shows the same counters.
    let again = store.open_verdicts(&scope, None, 16).await?;
    assert_eq!(again.records, page.records);
    Ok(())
}

/// A keep settles every open dead-weight verdict on the record with its
/// reason and who answered, and no verdict on another record. Any id of the
/// record names it.
#[tokio::test]
async fn a_keep_resolves_the_open_verdicts_of_one_record_with_its_reason_and_resolver()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let beds = written(&store, &gardener()?, "Bed", 2).await?;
    let [kept, other] = beds.as_slice() else {
        return Err("two records were written".into());
    };
    judged_dead_weight(&store, "dream-1", &[kept.as_str(), other.as_str()]).await?;
    judged_dead_weight(&store, "dream-2", &[kept.as_str()]).await?;

    let receipt = store
        .keep_record(
            &scope,
            kept,
            "  the bed is still sown each spring  ",
            gardener_author(),
        )
        .await?
        .ok_or("the record is the gardener's")?;

    assert_eq!(receipt.record_id, *kept);
    assert_eq!(receipt.revision_id, *kept);
    assert_eq!(receipt.settled, 2);
    for run_id in ["dream-1", "dream-2"] {
        let settled = row_of(&store, run_id, kept)?;
        assert_eq!(
            ReadResolution::of_verdict(&settled),
            Some(ReadResolution::Typed(VerdictResolution::Kept {
                reason: "the bed is still sown each spring".to_string(),
                resolved_by: gardener_author(),
            }))
        );
        assert!(settled.resolved_at_ms.is_some());
    }
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", other)]
    );
    assert_eq!(
        read_through(&store, &scope, 16).await?,
        vec![vec![other.clone()]]
    );

    // A second keep finds nothing open and changes nothing.
    let before = store.verdict_rows_in_tests(TEAM)?;
    let again = store
        .keep_record(&scope, kept, "another reason", MemoryAuthor::Application)
        .await?
        .ok_or("the record is the gardener's")?;
    assert_eq!(again.settled, 0);
    assert_eq!(store.verdict_rows_in_tests(TEAM)?, before);

    // The record is named by any of its revisions' ids: after an edit, the
    // id of the revision that was replaced keeps the record's active one.
    store
        .edit_authored(
            &scope,
            other,
            MemoryRecordEdit {
                body: Some("Bed 1 is sown in autumn now.".to_string()),
                ..MemoryRecordEdit::default()
            },
            gardener_author(),
        )
        .await?;
    let RecordStatus::Superseded { by: active } = stored(&store, other).await?.status else {
        return Err("the edit wrote a new revision".into());
    };
    judged_dead_weight(&store, "dream-3", &[active.as_str()]).await?;
    let by_the_earlier_id = store
        .keep_record(&scope, other, "sown in autumn", MemoryAuthor::Application)
        .await?
        .ok_or("the record is the gardener's")?;
    assert_eq!(by_the_earlier_id.record_id, *other);
    assert_eq!(by_the_earlier_id.revision_id, active);
    assert_eq!(by_the_earlier_id.settled, 1);
    assert_eq!(
        ReadResolution::of_verdict(&row_of(&store, "dream-3", &active)?),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "sown in autumn".to_string(),
            resolved_by: MemoryAuthor::Application,
        }))
    );
    Ok(())
}

/// A keep that names a record of another scope, an id no record has or a
/// record that was forgotten is answered alike, as naming no record, and
/// settles nothing.
#[tokio::test]
async fn a_keep_of_another_scopes_record_is_answered_as_an_id_no_record_has()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 2).await?;
    let [of_the_gardener, forgotten] = beds.as_slice() else {
        return Err("two records were written".into());
    };
    judged_dead_weight(&store, "dream-1", &[of_the_gardener.as_str()]).await?;
    assert!(store.forget(TEAM, &gardener()?, forgotten).await?.deleted);
    let before = store.verdict_rows_in_tests(TEAM)?;

    let author = MemoryAuthor::Agent {
        identity: BAKER.to_string(),
    };
    for (scope, id) in [
        (baker_scope(), of_the_gardener.as_str()),
        (baker_scope(), "mem-no-such-record"),
        (gardener_scope(), "mem-no-such-record"),
        (gardener_scope(), forgotten.as_str()),
    ] {
        assert_eq!(
            store
                .keep_record(&scope, id, "it is mine to keep", author.clone())
                .await?,
            None,
            "{scope:?} {id}"
        );
    }
    assert_eq!(store.verdict_rows_in_tests(TEAM)?, before);
    assert!(
        read_through(&store, &baker_scope(), 16)
            .await?
            .concat()
            .is_empty()
    );
    Ok(())
}

/// A keep states its reason: an empty one, one past the bound and one that
/// holds a credential are refused, and nothing is settled.
#[tokio::test]
async fn a_keep_states_a_reason_within_its_bound() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 1).await?;
    judged_dead_weight(&store, "dream-1", &[beds[0].as_str()]).await?;
    let before = store.verdict_rows_in_tests(TEAM)?;

    for reason in [
        String::new(),
        "   ".to_string(),
        "x".repeat(MAX_KEEP_REASON_BYTES + 1),
        "the shed log shows AKIAIOSFODNN7EXAMPLE".to_string(),
    ] {
        let refused = store
            .keep_record(&gardener_scope(), &beds[0], &reason, gardener_author())
            .await;
        assert!(
            matches!(refused, Err(AgentMemoryError::InvalidRecord(_))),
            "{refused:?}"
        );
    }
    assert_eq!(store.verdict_rows_in_tests(TEAM)?, before);

    let longest = "x".repeat(MAX_KEEP_REASON_BYTES);
    assert_eq!(
        store
            .keep_record(&gardener_scope(), &beds[0], &longest, gardener_author())
            .await?
            .map(|receipt| receipt.settled),
        Some(1)
    );
    Ok(())
}

/// Only a dead-weight verdict is shown to a keeper and settled by a keep. A
/// verdict of another word stays open through both; the record's forget
/// settles it, as it settles every verdict on the record.
#[tokio::test]
async fn a_verdict_of_another_word_is_neither_shown_nor_kept() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 1).await?;
    let bed = beds[0].as_str();
    store
        .save_dream_audit_verdicts(
            TEAM,
            "dream-1",
            vec![(
                bed.to_string(),
                "needs_a_second_look".to_string(),
                "used once, long ago".to_string(),
            )],
        )
        .await?;

    assert!(
        read_through(&store, &gardener_scope(), 16)
            .await?
            .concat()
            .is_empty()
    );
    assert_eq!(
        store
            .keep_record(
                &gardener_scope(),
                bed,
                "it is still true",
                gardener_author()
            )
            .await?
            .map(|receipt| receipt.settled),
        Some(0)
    );
    assert_eq!(open_verdicts(&store).await?, vec![verdict("dream-1", bed)]);

    assert!(store.forget(TEAM, &gardener()?, bed).await?.deleted);
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// The revisions a keeper kept are named as kept, and no other: not one
/// whose verdict is open, not one that was forgotten.
#[tokio::test]
async fn the_kept_revisions_are_the_ones_a_keep_settled() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 4).await?;
    let [kept, open, forgotten, unjudged] = beds.as_slice() else {
        return Err("four records were written".into());
    };
    judged_dead_weight(
        &store,
        "dream-1",
        &[kept.as_str(), open.as_str(), forgotten.as_str()],
    )
    .await?;
    store
        .keep_record(&gardener_scope(), kept, "still sown", gardener_author())
        .await?
        .ok_or("the record is the gardener's")?;
    assert!(store.forget(TEAM, &gardener()?, forgotten).await?.deleted);

    assert_eq!(
        store.kept_revisions(TEAM, &beds).await?,
        BTreeSet::from([kept.clone()])
    );
    assert!(
        store
            .kept_revisions(TEAM, std::slice::from_ref(unjudged))
            .await?
            .is_empty()
    );
    assert!(store.kept_revisions(TEAM, &[]).await?.is_empty());
    Ok(())
}

/// A purge of a record's content blanks the reason of each keep on the
/// revisions it blanks: a reason can quote its record. Who kept it, and
/// when, stay. The steward's rationale, which can restate the record too,
/// is blanked with it.
#[tokio::test]
async fn a_purge_blanks_the_reason_of_a_keep() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let first = store
        .remember(
            TEAM,
            &gardener()?,
            note("Watering day", "The beds are watered on Tuesdays."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[first.as_str()]).await?;
    store
        .keep_record(
            &scope,
            &first,
            "the beds are watered on Tuesdays, as it says",
            gardener_author(),
        )
        .await?
        .ok_or("the record is the gardener's")?;
    // The record is rewritten, kept again and then forgotten: the purge
    // blanks the forgotten revision and the one it replaced.
    let second = store
        .supersede(
            &scope,
            &first,
            fact("Watering day", "The beds are watered on Fridays."),
        )
        .await?;
    judged_dead_weight(&store, "dream-2", &[second.as_str()]).await?;
    store
        .keep_record(
            &scope,
            &second,
            "Fridays now, since the rota changed",
            MemoryAuthor::Application,
        )
        .await?
        .ok_or("the record is the gardener's")?;
    assert!(store.forget(TEAM, &gardener()?, &second).await?.deleted);
    let before = (
        row_of(&store, "dream-1", &first)?,
        row_of(&store, "dream-2", &second)?,
    );

    let purged = store
        .purge_authored(&scope, &second, MemoryAuthor::Application)
        .await?;
    assert!(purged.purged, "{purged:?}");

    for (row, resolved_by) in [
        (&before.0, gardener_author()),
        (&before.1, MemoryAuthor::Application),
    ] {
        let after = row_of(&store, &row.run_id, &row.record_id)?;
        assert_eq!(
            ReadResolution::of_verdict(&after),
            Some(ReadResolution::Typed(VerdictResolution::Kept {
                reason: String::new(),
                resolved_by,
            }))
        );
        assert_eq!(after.resolved_at_ms, row.resolved_at_ms);
        assert!(!row.rationale.is_empty(), "{row:?}");
        assert_eq!(after.rationale, "");
    }
    Ok(())
}

/// A keep is the keeper's judgment of its own record, and a store that
/// holds what a keeper writes for review does not apply its keep: no
/// verdict is settled, the record stays on the list of open verdicts that a
/// person reads, and its revision is not a kept one. The application's
/// keep, which the store does not hold, is applied.
#[tokio::test]
async fn a_keep_by_a_keeper_whose_writes_are_held_for_review_is_not_applied()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let beds = written(&store, &gardener()?, "Bed", 1).await?;
    let bed = &beds[0];
    judged_dead_weight(&store, "dream-1", &[bed.as_str()]).await?;
    store.set_llm_write_gate(Arc::new(HoldsAgentWrites));
    let before = store.verdict_rows_in_tests(TEAM)?;

    let receipt = store
        .keep_record(
            &scope,
            bed,
            "the bed is still sown each spring",
            gardener_author(),
        )
        .await?
        .ok_or("the record is the gardener's")?;

    assert_eq!(receipt.settled, 0, "the keep settled no verdict");
    assert_eq!(
        receipt.not_applied,
        Some(KeepNotApplied::WritesHeld {
            reason: "the session read untrusted content".to_string(),
        }),
        "the receipt says the keep was not applied, and why the keeper's writes are held"
    );
    assert_eq!(
        (receipt.record_id.as_str(), receipt.revision_id.as_str()),
        (bed.as_str(), bed.as_str()),
        "and names the record and the revision the keep was about"
    );
    assert_eq!(
        store.verdict_rows_in_tests(TEAM)?,
        before,
        "no verdict was changed"
    );
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", bed)],
        "the verdict stays on the list a person reads"
    );
    assert!(
        store
            .kept_revisions(TEAM, std::slice::from_ref(bed))
            .await?
            .is_empty(),
        "the revision is not a kept one"
    );
    // An id that names no record of the keeper's scope is answered as it is
    // for a keeper whose writes are not held: nothing is found.
    assert_eq!(
        store
            .keep_record(
                &scope,
                "mem-no-record-has-this-id",
                "the bed is still sown each spring",
                gardener_author(),
            )
            .await?,
        None
    );

    let receipt = store
        .keep_record(
            &scope,
            bed,
            "the bed is still sown each spring",
            MemoryAuthor::Application,
        )
        .await?
        .ok_or("the record is the gardener's")?;
    assert_eq!(receipt.settled, 1, "the application's keep is applied");
    assert_eq!(receipt.not_applied, None);
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// The kept verdicts a person reads: the verdicts a keep settled on
/// revisions that are still active, the newest keep first and at most the
/// number asked for. A verdict that the rewrite or the forget of its record
/// settled, a kept verdict whose record was rewritten or forgotten since,
/// an open one and one settled with a free text are not among them.
#[tokio::test]
async fn the_kept_verdicts_are_the_ones_a_keep_settled_on_records_still_active()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let beds = written(&store, &gardener()?, "Bed", 7).await?;
    let all: Vec<&str> = beds.iter().map(String::as_str).collect();
    judged_dead_weight(&store, "dream-1", &all).await?;
    let [
        kept_first,
        kept_second,
        kept_then_rewritten,
        kept_then_forgotten,
        forgotten,
        resolved_as_text,
        open,
    ] = beds.as_slice()
    else {
        return Err("seven records were written".into());
    };
    for (bed, reason, keeper) in [
        (kept_first, "sown each spring", gardener_author()),
        (kept_then_rewritten, "sown each spring", gardener_author()),
        (kept_then_forgotten, "sown each spring", gardener_author()),
        (kept_second, "the plan names it", MemoryAuthor::Application),
    ] {
        store
            .keep_record(&scope, bed, reason, keeper)
            .await?
            .ok_or("the record is the gardener's")?;
        // Each keep at a time of its own.
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    }
    store
        .supersede(
            &scope,
            kept_then_rewritten,
            fact("Bed rewritten", "The bed is sown in autumn now."),
        )
        .await?;
    assert!(
        store
            .forget(TEAM, &gardener()?, kept_then_forgotten)
            .await?
            .deleted
    );
    assert!(store.forget(TEAM, &gardener()?, forgotten).await?.deleted);
    assert_eq!(
        store
            .resolve_dream_audit_verdicts(TEAM, resolved_as_text, "retired")
            .await?,
        1
    );

    let kept = store.kept_dream_audit_verdicts(TEAM, 16).await?;
    assert_eq!(
        kept.iter()
            .map(|row| row.record_id.as_str())
            .collect::<Vec<_>>(),
        vec![kept_second.as_str(), kept_first.as_str()],
        "the two kept verdicts of records that are still active, the newest keep first"
    );
    assert_eq!(
        ReadResolution::of_verdict(&kept[0]),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "the plan names it".to_string(),
            resolved_by: MemoryAuthor::Application,
        }))
    );
    assert_eq!(
        ReadResolution::of_verdict(&kept[1]),
        Some(ReadResolution::Typed(VerdictResolution::Kept {
            reason: "sown each spring".to_string(),
            resolved_by: gardener_author(),
        }))
    );
    for row in &kept {
        assert!(row.resolved_at_ms.is_some(), "{row:?}");
        assert_eq!(row.rationale, "no reply depended on it", "{row:?}");
    }
    // At most the number asked for, from the newest keep.
    let newest = store.kept_dream_audit_verdicts(TEAM, 1).await?;
    assert_eq!(newest, kept[..1]);
    // The open list is what it was: the one verdict nothing settled.
    assert_eq!(open_verdicts(&store).await?, vec![verdict("dream-1", open)]);
    Ok(())
}

/// A second save of a run's verdict on a revision leaves what settled the
/// first as it is: a kept verdict stays kept, by its keeper, for its reason
/// and at its time, and is not listed open again. What the verdict says is
/// the second save's.
#[tokio::test]
async fn a_second_save_of_a_runs_verdict_leaves_a_keep_in_place() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let beds = written(&store, &gardener()?, "Bed", 1).await?;
    let bed = &beds[0];
    judged_dead_weight(&store, "dream-1", &[bed.as_str()]).await?;
    store
        .keep_record(
            &gardener_scope(),
            bed,
            "the bed is still sown each spring",
            gardener_author(),
        )
        .await?
        .ok_or("the record is the gardener's")?;
    let kept = row_of(&store, "dream-1", bed)?;
    assert!(kept.resolved_at_ms.is_some());

    store
        .save_dream_audit_verdicts(
            TEAM,
            "dream-1",
            vec![(
                bed.clone(),
                "dead_weight".to_string(),
                "said a second time".to_string(),
            )],
        )
        .await?;

    let after = row_of(&store, "dream-1", bed)?;
    assert_eq!(
        after.resolved_at_ms, kept.resolved_at_ms,
        "the keep's time stands"
    );
    assert_eq!(
        after.resolution, kept.resolution,
        "the keep stands, by its keeper and for its reason"
    );
    assert_eq!(after.rationale, "said a second time");
    assert!(
        open_verdicts(&store).await?.is_empty(),
        "the kept verdict is not open again"
    );
    assert_eq!(
        store
            .kept_revisions(TEAM, std::slice::from_ref(bed))
            .await?,
        BTreeSet::from([bed.clone()]),
        "the revision is still a kept one"
    );
    Ok(())
}
