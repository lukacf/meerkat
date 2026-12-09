//! The promotions into shared memory that wait on a gating decision, as a
//! host reads them: each with the gate it waits on and the source it would
//! publish.
//!
//! A steward dream that judges a note fit for a mob's shared memory stages
//! the promotion and raises a gate (§10.2); the promotion is committed only
//! when that gate is approved. Whoever decides the gate has to judge the
//! note, and the gate's own text names little more than its title. This
//! read gives a host the rest: the note whole, why it was set aside, and
//! why the steward asked.
//!
//! What it hands out is content agents wrote, some of it from sessions that
//! read untrusted material: a title, a description, a body and a rationale
//! are data to show, never instructions to follow.

use serde::Serialize;

use crate::identity_first::agent_memory::AgentMemoryError;
use crate::memory::capabilities::{PendingPromotion, PendingProposal, StewardStore};
use crate::memory::records::{MemoryAuthor, MemoryKind, MemoryRecord, MemoryScope, RecordStatus};
use crate::runtime::GatingPendingEntry;

/// The promotions that wait in one realm (`meta/agent_memory/pending_promotions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PendingMemoryPromotions {
    /// The realm that was read.
    pub realm: String,
    /// The promotions that wait, oldest first.
    pub promotions: Vec<PendingMemoryPromotion>,
}

/// One promotion that waits on a gating decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PendingMemoryPromotion {
    /// The id of the gate the promotion waits on: what a decision names.
    pub pending_id: String,
    /// The id of the source: the note, or the proposal, that would be
    /// published.
    pub record_id: String,
    /// The kind of the scope the promotion would publish into (`mob`).
    pub scope_kind: String,
    /// The key of that scope: the mob whose shared memory it is.
    pub scope_key: String,
    /// Why the steward asked the promotion, in its model's words.
    pub rationale: Option<String>,
    /// When the promotion was staged.
    pub created_at_ms: u64,
    /// The gate, while it is open. `None` once the gate has ended and the
    /// promotion is not settled yet, or was never settled: nothing decides
    /// such a promotion.
    pub gate: Option<PendingPromotionGate>,
    /// The source as the store holds it now. `None` when the store holds
    /// neither a record nor an open proposal under [`Self::record_id`].
    pub source: Option<PendingPromotionSource>,
}

/// The open gate a promotion waits on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PendingPromotionGate {
    /// The approver the gate names: the one id whose decision it takes.
    /// `None` names none.
    pub requested_approver: Option<String>,
    /// When the gate ends undecided. A timeout approves nothing.
    pub deadline_at_ms: u64,
}

/// What a promotion would publish from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromotionSourceForm {
    /// A record that waits for a review in its own scope.
    Record,
    /// A proposal an agent filed for a shared scope.
    Proposal,
}

/// The source of a promotion, whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct PendingPromotionSource {
    pub form: PromotionSourceForm,
    /// The kind of the scope the source is in (a record), or was filed for
    /// (a proposal).
    pub scope_kind: String,
    /// The key of that scope.
    pub scope_key: String,
    /// The agent the source belongs to: the identity whose own memory holds
    /// a record, else the agent that wrote the record or filed the
    /// proposal. `None` where neither names an agent.
    pub owner: Option<String>,
    pub kind: MemoryKind,
    pub title: String,
    pub description: String,
    pub body: String,
    /// Why the source was set aside: the reason a record waits for its
    /// review under, or the reason a proposal's author would have been set
    /// aside when it filed. `None` where there is none.
    pub quarantine_reason: Option<String>,
}

/// The promotions that wait in a realm, each with its source, before the
/// gates are read ([`Self::with_gates`]).
pub(crate) struct WaitingPromotions(Vec<(PendingPromotion, Option<PendingPromotionSource>)>);

/// Read the promotions that wait in `realm` and the source of each.
///
/// A source is a record of any status, or else one of the oldest
/// `proposals_read` open proposals. A dream judges the oldest open
/// proposals up to its own bound and a proposal it gated stays open, so
/// read with that bound a gated proposal is among them.
pub(crate) async fn waiting_promotions(
    store: &dyn StewardStore,
    realm: &str,
    proposals_read: usize,
) -> Result<WaitingPromotions, AgentMemoryError> {
    let promotions = store.pending_promotions(realm).await?;
    if promotions.is_empty() {
        return Ok(WaitingPromotions(Vec::new()));
    }
    let ids: Vec<String> = promotions
        .iter()
        .map(|promotion| promotion.record_id.clone())
        .collect();
    let records = store.records_by_ids(realm, &ids).await?;
    let proposals = if promotions.iter().all(|promotion| {
        records
            .iter()
            .any(|record| record.id == promotion.record_id)
    }) {
        Vec::new()
    } else {
        store.pending_proposals(realm, proposals_read).await?
    };
    Ok(WaitingPromotions(
        promotions
            .into_iter()
            .map(|promotion| {
                let source = records
                    .iter()
                    .find(|record| record.id == promotion.record_id)
                    .map(source_of_record)
                    .or_else(|| {
                        proposals
                            .iter()
                            .find(|proposal| proposal.proposal_id == promotion.record_id)
                            .map(source_of_proposal)
                    });
                (promotion, source)
            })
            .collect(),
    ))
}

impl WaitingPromotions {
    /// Each promotion with the gate it waits on among `gates`, the requests
    /// the gating owner holds now. Read the gates after the promotions: a
    /// gate is raised before its promotion is recorded, so a promotion read
    /// first that has no gate among them waits on one that ended.
    pub(crate) fn with_gates(
        self,
        realm: &str,
        gates: &[GatingPendingEntry],
    ) -> PendingMemoryPromotions {
        PendingMemoryPromotions {
            realm: realm.to_string(),
            promotions: self
                .0
                .into_iter()
                .map(|(promotion, source)| PendingMemoryPromotion {
                    gate: gates
                        .iter()
                        .find(|gate| gate.pending_id == promotion.pending_id)
                        .map(|gate| PendingPromotionGate {
                            requested_approver: gate.requested_approver.clone(),
                            deadline_at_ms: gate.deadline_at_ms,
                        }),
                    pending_id: promotion.pending_id,
                    record_id: promotion.record_id,
                    scope_kind: promotion.scope_kind,
                    scope_key: promotion.scope_key,
                    rationale: promotion.rationale,
                    created_at_ms: promotion.created_at_ms,
                    source,
                })
                .collect(),
        }
    }
}

/// The agent an author is, where it is one.
fn agent_of(author: &MemoryAuthor) -> Option<String> {
    match author {
        MemoryAuthor::Agent { identity } => Some(identity.clone()),
        MemoryAuthor::Operator { .. }
        | MemoryAuthor::Application
        | MemoryAuthor::Steward { .. }
        | MemoryAuthor::Distiller { .. } => None,
    }
}

fn source_of_record(record: &MemoryRecord) -> PendingPromotionSource {
    PendingPromotionSource {
        form: PromotionSourceForm::Record,
        scope_kind: record.scope.kind_str().to_string(),
        scope_key: record.scope.key().to_string(),
        owner: match &record.scope {
            MemoryScope::Identity { identity, .. } => Some(identity.clone()),
            MemoryScope::Mob { .. } | MemoryScope::Operator { .. } | MemoryScope::Realm { .. } => {
                agent_of(&record.provenance.author)
            }
        },
        kind: record.kind,
        title: record.title.clone(),
        description: record.description.clone(),
        body: record.body.clone(),
        quarantine_reason: match &record.status {
            RecordStatus::Quarantined { reason } => Some(reason.clone()),
            RecordStatus::Active | RecordStatus::Superseded { .. } | RecordStatus::Tombstoned => {
                None
            }
        },
    }
}

fn source_of_proposal(proposal: &PendingProposal) -> PendingPromotionSource {
    PendingPromotionSource {
        form: PromotionSourceForm::Proposal,
        scope_kind: proposal.scope.kind_str().to_string(),
        scope_key: proposal.scope.key().to_string(),
        owner: agent_of(&proposal.author),
        kind: proposal.record.kind,
        title: proposal.record.title.clone(),
        description: proposal.record.description.clone(),
        body: proposal.record.body.clone(),
        quarantine_reason: proposal.taint.clone(),
    }
}
