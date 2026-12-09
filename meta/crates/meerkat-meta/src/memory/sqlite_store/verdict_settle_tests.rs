//! What becomes of the steward's open usage-audit verdicts on a record when
//! the record is rewritten or forgotten.
//!
//! A verdict judges one revision of a record. Once that revision is
//! superseded or tombstoned, by whichever caller, the verdict is settled in
//! the transaction that changed the record, and the list of open verdicts
//! no longer names it.

use std::collections::BTreeSet;
use std::error::Error;

use super::*;

mod launches;
mod review;
mod settled;

const TEAM: &str = "team";
const GARDENER: &str = "gardener";

fn gardener() -> Result<AgentIdentity, Box<dyn Error>> {
    AgentIdentity::parse(GARDENER)
        .map_err(|err| std::io::Error::other(format!("the identity should parse: {err}")).into())
}

fn gardener_scope() -> MemoryScope {
    MemoryScope::Identity {
        realm: TEAM.to_string(),
        identity: GARDENER.to_string(),
    }
}

fn gardener_author() -> MemoryAuthor {
    MemoryAuthor::Agent {
        identity: GARDENER.to_string(),
    }
}

fn note(title: &str, body: &str) -> NewAgentMemory {
    NewAgentMemory {
        title: title.to_string(),
        body: body.to_string(),
        tags: Vec::new(),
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

/// Holds every fresh write of an agent for review, as the write of a session
/// that has read untrusted content is held.
struct HoldsAgentWrites;

impl LlmWriteGate for HoldsAgentWrites {
    fn quarantine_reason(
        &self,
        author: &MemoryAuthor,
        kind: StagedBatchKind,
        _evidence: &[crate::memory::records::EvidenceRef],
    ) -> Option<String> {
        (matches!(author, MemoryAuthor::Agent { .. }) && kind == StagedBatchKind::FreshWrite)
            .then(|| "the session read untrusted content".to_string())
    }
}

/// One dream run's dead-weight verdicts on `revisions`.
async fn judged_dead_weight(
    store: &SqliteAgentMemoryStore,
    run_id: &str,
    revisions: &[&str],
) -> Result<(), Box<dyn Error>> {
    store
        .save_dream_audit_verdicts(
            TEAM,
            run_id,
            revisions
                .iter()
                .map(|revision| {
                    (
                        (*revision).to_string(),
                        "dead_weight".to_string(),
                        "no reply depended on it".to_string(),
                    )
                })
                .collect(),
        )
        .await?;
    Ok(())
}

/// The open verdicts of the realm, each as its run and the revision it
/// judges, in a fixed order. They are read from the realm file's rows and
/// not from the panel's open list: that list leaves out an open verdict on
/// a record that was forgotten or purged, and these rows are about which
/// verdicts are open.
async fn open_verdicts(
    store: &SqliteAgentMemoryStore,
) -> Result<Vec<(String, String)>, Box<dyn Error>> {
    let mut open: Vec<(String, String)> = store
        .verdict_rows_in_tests(TEAM)?
        .into_iter()
        .filter(|verdict| verdict.resolved_at_ms.is_none())
        .map(|verdict| (verdict.run_id, verdict.record_id))
        .collect();
    open.sort();
    Ok(open)
}

fn verdict(run_id: &str, revision: &str) -> (String, String) {
    (run_id.to_string(), revision.to_string())
}

/// A forget settles every open verdict on the record it retires, whoever
/// asked for it: the application's call and a person's alike. A verdict on
/// another record stays open.
#[tokio::test]
async fn a_forget_settles_the_open_verdicts_of_its_record() -> Result<(), Box<dyn Error>> {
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
    let seeds = store
        .remember(
            TEAM,
            &gardener()?,
            note("Seed order", "Seeds are ordered in February."),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str(), seeds.as_str()]).await?;
    // A later dream judges one of them again: one row per run and record.
    judged_dead_weight(&store, "dream-2", &[watering.as_str()]).await?;
    assert_eq!(open_verdicts(&store).await?.len(), 3);

    assert!(store.forget(TEAM, &gardener()?, &watering).await?.deleted);
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &seeds)],
        "both runs' verdicts on the forgotten record are settled, and no other"
    );

    let by_a_person = MemoryAuthor::Operator {
        principal: Some("reviewer@example.test".to_string()),
    };
    assert!(
        store
            .forget_by(TEAM, &gardener()?, &seeds, by_a_person)
            .await?
            .deleted
    );
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// An update settles the verdict on the revision it replaces. The new
/// revision was judged by nobody and has none.
#[tokio::test]
async fn an_update_settles_the_open_verdicts_of_the_revision_it_replaces()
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
    judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;

    let rewritten = store
        .supersede(
            &gardener_scope(),
            &watering,
            fact("Watering day", "The beds are watered on Fridays."),
        )
        .await?;

    assert_ne!(rewritten, watering);
    assert!(
        open_verdicts(&store).await?.is_empty(),
        "the verdict judged the text that was replaced"
    );
    Ok(())
}

/// The member's own edit and its own forget settle the verdicts on the
/// record they change.
#[tokio::test]
async fn a_members_edit_and_forget_settle_the_verdicts_of_their_record()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let scope = gardener_scope();
    let watering = store
        .remember_authored(
            &scope,
            fact("Watering day", "The beds are watered on Tuesdays."),
            gardener_author(),
        )
        .await?
        .memory_id;
    let seeds = store
        .remember_authored(
            &scope,
            fact("Seed order", "Seeds are ordered in February."),
            gardener_author(),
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
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &seeds)],
        "the edit settles the verdict of the record it rewrote"
    );

    assert!(
        store
            .forget_record_authored(&scope, &seeds, gardener_author())
            .await?
            .deleted
    );
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// A committed batch, the steward's own included, settles the verdicts on
/// what it supersedes and on what it tombstones. Staging settles nothing.
#[tokio::test]
async fn a_committed_batch_settles_the_verdicts_of_what_it_supersedes_and_tombstones()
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
    let [watering, seeds, compost] = revisions.as_slice() else {
        return Err("three records were written".into());
    };
    judged_dead_weight(
        &store,
        "dream-1",
        &[watering.as_str(), seeds.as_str(), compost.as_str()],
    )
    .await?;

    let token = store
        .stage(StagedMutationBatch {
            kind: StagedBatchKind::FreshWrite,
            realm: TEAM.to_string(),
            author: MemoryAuthor::Steward {
                run_id: "dream-2".to_string(),
            },
            ops: vec![
                StagedOp::Supersede {
                    id: None,
                    prior: watering.clone(),
                    record: fact("Watering day", "The beds are watered on Fridays."),
                    trust: TrustTier::AgentObserved,
                    derived_from: Vec::new(),
                    rationale: Some("reworded".to_string()),
                },
                StagedOp::Tombstone {
                    id: seeds.clone(),
                    rationale: Some("lapsed".to_string()),
                },
            ],
        })
        .await?;
    assert_eq!(
        open_verdicts(&store).await?.len(),
        3,
        "a staged batch has changed no record yet"
    );

    store.commit(token).await?;

    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", compost)]
    );
    Ok(())
}

/// An edit that is held for review leaves the record as it was, and its
/// verdict open. The release that makes the edit the record's content
/// settles it.
#[tokio::test]
async fn a_held_edit_leaves_the_verdict_open_and_its_release_settles_it()
-> Result<(), Box<dyn Error>> {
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
    judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;
    store.set_llm_write_gate(Arc::new(HoldsAgentWrites));

    let (title, body) = ("Watering day", "The beds are watered on Fridays.");
    let held = store
        .supersede_authored(&scope, &watering, fact(title, body), gardener_author())
        .await?;
    assert!(matches!(held.status, RecordStatus::Quarantined { .. }));
    assert_eq!(
        open_verdicts(&store).await?,
        vec![verdict("dream-1", &watering)],
        "the record is unchanged while its edit is held"
    );

    let outcome = store
        .review_quarantined(QuarantineReviewRequest {
            scope,
            memory_id: held.memory_id,
            decision: QuarantineDecision::Release,
            expected_content_hash: content_hash(title, body),
            reviewer: QuarantineReviewer::Operator {
                principal: Some("reviewer@example.test".to_string()),
            },
            rationale: None,
        })
        .await?;
    assert!(
        matches!(outcome, QuarantineReviewOutcome::Released { .. }),
        "{outcome:?}"
    );
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}

/// The step that sets the notes of a name aside retires them, and settles
/// their verdicts with them.
#[tokio::test]
async fn a_set_aside_settles_the_verdicts_of_the_records_it_retires() -> Result<(), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    let store = SqliteAgentMemoryStore::open(dir.path())?;
    let watering = store
        .remember_authored(
            &gardener_scope(),
            fact("Watering day", "The beds are watered on Tuesdays."),
            gardener_author(),
        )
        .await?
        .memory_id;
    judged_dead_weight(&store, "dream-1", &[watering.as_str()]).await?;

    let outcome = store
        .set_plain_names_aside(
            TEAM,
            "allotment",
            BTreeSet::from([GARDENER.to_string()]),
            now_ms() + 60_000,
        )
        .await?;

    assert_eq!(
        outcome,
        SetAsideOutcome::Done {
            names: 1,
            records: 1
        }
    );
    assert!(open_verdicts(&store).await?.is_empty());
    Ok(())
}
