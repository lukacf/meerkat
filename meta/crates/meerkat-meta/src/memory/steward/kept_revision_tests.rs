//! The usage audit and a revision whose keeper answered that it is kept.
//!
//! A keep stands for as long as the revision it answered for is the record's
//! content: the audit leaves that revision out, and judges the record again
//! once it is rewritten.

use std::sync::Mutex;

use futures::stream;
use meerkat_client::types::LlmStream;

use super::*;
use crate::identity_first::agent_memory::AgentMemoryProvider;
use crate::memory::capabilities::MemoryPanelStore;
use crate::memory::distiller::{DistillerError, TranscriptSlice};
use crate::memory::records::{InjectionLogEntry, InjectionSurface};
use crate::memory::sqlite_store::SqliteAgentMemoryStore;
use crate::memory::staged::StagedMemoryStore;

const REALM: &str = "team";
const GARDENER: &str = "gardener";

/// A model that answers each prompt with the next reply it was given.
struct Replies(Mutex<Vec<String>>);

#[async_trait]
impl LlmClient for Replies {
    fn stream<'a>(&'a self, _request: &'a LlmRequest) -> LlmStream<'a> {
        let reply = {
            let mut replies = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if replies.is_empty() {
                "{}".to_string()
            } else {
                replies.remove(0)
            }
        };
        Box::pin(stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: reply,
                meta: None,
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

struct Handle(Arc<Replies>);

#[async_trait]
impl StewardClientHandle for Handle {
    async fn client(&self) -> Result<Arc<dyn LlmClient>, StewardError> {
        Ok(self.0.clone())
    }

    fn invalidate(&self) {}
}

/// No session has a transcript: the audit judges on what the model answers.
struct NoTranscripts;

#[async_trait]
impl TranscriptSource for NoTranscripts {
    async fn read(
        &self,
        _session_key: &str,
        _from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        Ok(None)
    }
}

fn scope() -> MemoryScope {
    MemoryScope::Identity {
        realm: REALM.to_string(),
        identity: GARDENER.to_string(),
    }
}

fn fact(body: &str) -> NewMemoryRecord {
    NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: "Watering day".to_string(),
        description: String::new(),
        body: body.to_string(),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    }
}

/// One batch of the application's: `op` applied.
async fn applied(
    store: &SqliteAgentMemoryStore,
    op: StagedOp,
) -> Result<(), Box<dyn std::error::Error>> {
    let token = store
        .stage(StagedMutationBatch {
            kind: StagedBatchKind::FreshWrite,
            realm: REALM.to_string(),
            author: MemoryAuthor::Application,
            ops: vec![op],
        })
        .await?;
    store.commit(token).await?;
    Ok(())
}

fn gather() -> String {
    serde_json::json!({"requests": []}).to_string()
}

fn consolidate() -> String {
    serde_json::json!({
        "ops": [], "proposal_verdicts": [], "quarantine_verdicts": [],
        "open_loop_escalations": [], "contradictions": [], "working_set": []
    })
    .to_string()
}

fn dead_weight(revision: &str) -> String {
    serde_json::json!([
        {"record_id": revision, "verdict": "dead_weight", "rationale": "never referenced"}
    ])
    .to_string()
}

/// The revision is put into a turn, a dream runs, and the row answers what
/// the dream's usage audit says of itself and the revisions an open verdict
/// then stands on.
async fn dreamt_after_a_turn_with(
    engine: &Arc<StewardEngine>,
    store: &SqliteAgentMemoryStore,
    revision: &str,
    at_ms: u64,
) -> Result<(String, Vec<String>), Box<dyn std::error::Error>> {
    store
        .log_injections(
            REALM,
            &[InjectionLogEntry {
                record_id: revision.to_string(),
                identity: GARDENER.to_string(),
                session_key: Some("session-1".to_string()),
                surface: InjectionSurface::Turn,
                at_ms,
            }],
        )
        .await?;
    engine.note_session_completed();
    let run = match engine.dream_now().await {
        DreamOutcome::Completed(run) => run,
        skipped => return Err(format!("the dream completes: {skipped:?}").into()),
    };
    let audit = run
        .phases
        .iter()
        .find(|(phase, _)| phase == "usage_audit")
        .map(|(_, detail)| detail.clone())
        .unwrap_or_default();
    let open = store
        .open_dream_audit_verdicts(REALM, 16)
        .await?
        .into_iter()
        .map(|verdict| verdict.record_id)
        .collect();
    Ok((audit, open))
}

/// A revision its keeper answered as kept is left out of the usage audit
/// while it is the record's content: the next dream asks the model nothing
/// about it and queues nothing. Once the record is rewritten, its new
/// revision is judged like any other.
#[tokio::test]
async fn the_usage_audit_leaves_a_kept_revision_out_until_its_record_is_rewritten()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = Arc::new(SqliteAgentMemoryStore::open(dir.path())?);
    // The second dream is given no usage reply: a usage call there would
    // take its consolidate reply, and the dream would not complete.
    let replies = Arc::new(Replies(Mutex::new(vec![
        gather(),
        dead_weight("mem-a"),
        consolidate(),
        gather(),
        consolidate(),
        gather(),
        dead_weight("mem-a-2"),
        consolidate(),
    ])));
    let engine = Arc::new(StewardEngine::new(
        StewardProfile::embedded_default(),
        StewardConfig {
            enabled: true,
            min_signals: 1,
            ..StewardConfig::default()
        },
        Arc::new(Handle(replies)),
        store.clone(),
        Arc::new(NoTranscripts),
        REALM,
    ));
    applied(
        &store,
        StagedOp::Create {
            id: Some("mem-a".to_string()),
            scope: scope(),
            record: fact("The beds are watered on Tuesdays."),
            trust: TrustTier::AgentObserved,
            derived_from: Vec::new(),
            rationale: None,
            created_at_ms: None,
            updated_at_ms: None,
        },
    )
    .await?;

    let (audit, open) = dreamt_after_a_turn_with(&engine, &store, "mem-a", 1).await?;
    assert!(audit.contains("1 dead weight"), "{audit}");
    assert_eq!(open, ["mem-a"]);

    let kept = store
        .keep_record(
            &scope(),
            "mem-a",
            "still how the beds are watered",
            MemoryAuthor::Application,
        )
        .await?;
    assert_eq!(kept.map(|receipt| receipt.settled), Some(1));

    let (audit, open) = dreamt_after_a_turn_with(&engine, &store, "mem-a", 2).await?;
    assert!(audit.contains("answered as kept"), "{audit}");
    assert!(
        open.is_empty(),
        "nothing is queued on the kept revision: {open:?}"
    );

    applied(
        &store,
        StagedOp::Supersede {
            id: Some("mem-a-2".to_string()),
            prior: "mem-a".to_string(),
            record: fact("The beds are watered on Fridays."),
            trust: TrustTier::AgentObserved,
            derived_from: Vec::new(),
            rationale: None,
        },
    )
    .await?;

    let (audit, open) = dreamt_after_a_turn_with(&engine, &store, "mem-a-2", 3).await?;
    assert!(audit.contains("1 dead weight"), "{audit}");
    assert_eq!(open, ["mem-a-2"], "the rewritten record is judged again");
    Ok(())
}
