//! Judgment-plane capability traits (M4 de-weld).
//!
//! The full judgment plane — the §10.1 taint firewall controls, the Steward's
//! dream read/write surface, and the console Memory panel's read API — used
//! to be inherent methods on the bundled [`SqliteAgentMemoryStore`]; every
//! consumer (StewardEngine, `memory_wiring`, the console panel, the builder)
//! was welded to that concrete type. These traits promote that surface so the
//! plane runs against ANY provider that advertises the capability, with the
//! bundled store as just one implementor — the same shape the Distiller
//! (`AgentMemoryProvider` + `TombstoneSource`) and the RecallCoordinator
//! (`SelectedRecordFetch`) already have.
//!
//! Discovery is by capability accessor on [`AgentMemoryProvider`]
//! (`as_taintable`, `as_steward_store`, `as_memory_panel_store`,
//! `as_selected_record_fetch`, `as_tombstone_source`), replacing the deleted
//! `as_sqlite_store()` downcast — the provider trait no longer names its own
//! implementation.
//!
//! Trait cut, deliberately layered:
//! - [`TaintableStore`] stands alone: firewall wiring happens before any
//!   engine exists and is required even when no engine is enabled.
//! - [`StewardStore`] extends [`StagedMemoryStore`] (the dream stages and
//!   commits batches) and [`TombstoneSource`] (the orient phase renders
//!   recent tombstones).
//! - [`MemoryPanelStore`] extends [`StewardStore`]: seven of the panel's
//!   fifteen reads are steward reads, and everything the panel renders
//!   (dream runs, promotions, proposals, harvests) is judgment-plane output
//!   — a provider that can serve the panel can serve the steward. The
//!   supertrait keeps the shared methods defined exactly once instead of
//!   duplicating names across two traits on the same implementor.
//!
//! All row types here are plain portable data (no SQLite types leak).
//!
//! [`SqliteAgentMemoryStore`]: crate::memory::sqlite_store::SqliteAgentMemoryStore
//! [`AgentMemoryProvider`]: crate::identity_first::agent_memory::AgentMemoryProvider
//! [`SelectedRecordFetch`]: crate::memory::factory_handle::SelectedRecordFetch

use std::sync::Arc;

use async_trait::async_trait;

use crate::identity_first::agent_memory::AgentMemoryError;
use crate::memory::distiller::TombstoneSource;
use crate::memory::events::MemoryEventSink;
use crate::memory::records::{
    InjectionLogEntry, MemoryAuthor, MemoryId, MemoryRecord, MemoryScope, NewMemoryRecord,
    ProposalId,
};
use crate::memory::review::{
    QuarantineReviewError, QuarantineReviewOutcome, QuarantineReviewRequest,
};
use crate::memory::staged::{CommitReceipt, StageToken, StagedMemoryStore};
use crate::memory::taint::LlmWriteGate;

// ---------------------------------------------------------------------------
// Evidence resolution (re-homed from sqlite_store.rs)
// ---------------------------------------------------------------------------

/// §10.2 P3: whether an [`EvidenceRef`] resolves against the persistent
/// session store (session exists; a cited range lies within the persisted
/// transcript). The semantic endorsement half of an `agent_verified` retier
/// is the dream's judgment (recorded in the op rationale); this is the
/// mechanical half.
///
/// [`EvidenceRef`]: crate::memory::records::EvidenceRef
pub trait EvidenceRefResolver: Send + Sync {
    fn resolves(&self, evidence: &crate::memory::records::EvidenceRef) -> Result<(), String>;
}

// ---------------------------------------------------------------------------
// Firewall control surface (§10.1)
// ---------------------------------------------------------------------------

/// The §10.1 taint-firewall control surface: install the LLM write gate, the
/// evidence-ref resolver, and the timeline event sink on a store. The
/// `*_if_absent` variants are load-bearing for the classic builder path,
/// which must never clobber a gate or sink an embedder installed before
/// handing the store over.
pub trait TaintableStore: Send + Sync {
    /// Install the §10.1 LLM write gate. Wiring installs it at startup,
    /// before any member can dispatch a write.
    fn set_llm_write_gate(&self, gate: Arc<dyn LlmWriteGate>);

    /// Install the §10.1 gate only when none is present. Returns whether
    /// this call installed the gate.
    fn set_llm_write_gate_if_absent(&self, gate: Arc<dyn LlmWriteGate>) -> bool;

    /// Install the §10.2 evidence-ref resolver. The steward wiring installs
    /// it at startup; from then on every staged retier to `agent_verified`
    /// must cite evidence that resolves against the session store.
    fn set_evidence_resolver(&self, resolver: Arc<dyn EvidenceRefResolver>);

    /// Wire the §9.3 timeline sink for quarantined-write events.
    fn set_event_sink(&self, sink: Arc<dyn MemoryEventSink>);

    /// Wire the §9.3 sink only when none is present. Returns whether this
    /// call installed the sink.
    fn set_event_sink_if_absent(&self, sink: Arc<dyn MemoryEventSink>) -> bool;
}

// ---------------------------------------------------------------------------
// Steward read/write rows (§8.5)
// ---------------------------------------------------------------------------

/// Per-scope store overview row for the dream's orient phase (§8.5) and
/// the P3b console Memory panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeOverview {
    pub scope: MemoryScope,
    pub active: u64,
    pub quarantined: u64,
    pub superseded: u64,
    pub tombstoned: u64,
    pub body_bytes: u64,
}

/// One pending (or held) mob/operator-scope proposal awaiting a dream
/// verdict (§8.5 promotion).
#[derive(Debug, Clone, PartialEq)]
pub struct PendingProposal {
    pub proposal_id: ProposalId,
    pub scope: MemoryScope,
    pub record: NewMemoryRecord,
    pub author: MemoryAuthor,
    pub status: String,
    pub created_at_ms: u64,
    /// §10.1 propose-time taint fact: `Some(reason)` when the write gate
    /// would have quarantined this author at propose time. A plain steward
    /// "accept" on a tainted proposal downgrades to an operator gate.
    pub taint: Option<String>,
}

/// One retired identity awaiting an exit-interview harvest (§8.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingHarvest {
    pub identity: String,
    pub session_key: Option<String>,
    pub cause: String,
    pub retired_at_ms: u64,
}

/// Gated promotions unresolved after this long are expired and their stage
/// tokens discarded: the backstop for a gate whose decision or timeout this
/// store never saw (gating entries live in process memory and do not
/// survive a restart). The steward's dream applies it to every pending
/// promotion; a quarantine review applies it to the promotion of the record
/// it decides, so a persisted orphan blocks review only until it expires,
/// whether or not a steward runs.
pub const GATED_PROMOTION_EXPIRY_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// One gated quarantine-promotion (§10.2): the staged batch commits only on
/// gating approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPromotion {
    pub pending_id: String,
    pub stage_token: String,
    pub record_id: MemoryId,
    pub scope_kind: String,
    pub scope_key: String,
    pub rationale: Option<String>,
    pub status: String,
    pub created_at_ms: u64,
}

/// The prefix of the ids `propose` mints. A gated promotion whose
/// `record_id` carries it was made from a proposal; any other was made from
/// a record.
pub(crate) const PROPOSAL_ID_PREFIX: &str = "prop-";

/// What [`StewardStore::commit_gated_promotion`] did for the promotion that
/// waits on a gate.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GatedPromotionCommit {
    /// This call applied the promotion's staged batch, resolved the
    /// proposal it was made from (where it was made from one) as accepted
    /// and settled the promotion committed.
    Committed(CommitReceipt),
    /// The store shows that the promotion's staged batch was applied before
    /// this call and the promotion was left waiting (a process ended in
    /// between). This call resolved the proposal and settled the promotion
    /// committed, and applied nothing. `memory_ids` are the records the
    /// batch wrote, in op order.
    AlreadyApplied { memory_ids: Vec<MemoryId> },
    /// No promotion waits on the gate: none was staged under it, or it was
    /// settled before. Nothing was written.
    NotPending,
}

/// What [`StewardStore::end_gated_promotion`] did for the promotion that
/// waits on a gate that ended with no approval.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GatedPromotionEnd {
    /// This call discarded the promotion's staged batch and settled the
    /// promotion as it was asked to (`denied` or `expired`).
    Ended,
    /// The store shows that the promotion's staged batch was applied before
    /// this call and the promotion was left waiting (a process ended in
    /// between). A promotion that is published stays published: this call
    /// resolved the proposal it was made from (where it was made from one)
    /// as accepted and settled the promotion committed, and discarded
    /// nothing. `memory_ids` are the records the batch wrote, in op order.
    AlreadyApplied { memory_ids: Vec<MemoryId> },
    /// No promotion waits on the gate: none was staged under it, or it was
    /// settled before. Nothing was written.
    NotPending,
}

/// One persisted dream run (§8.5): the durable verdict sheet — phases,
/// verdict counters, and skips as `DreamRun::detail()` JSON — written by the
/// steward at the end of every pipeline run (one row per partition run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedDreamRun {
    pub run_id: String,
    pub partition_label: String,
    pub started_at_ms: u64,
    pub completed_at_ms: u64,
    pub ops_committed: u64,
    /// `DreamRun::detail()` JSON text (phases, verdicts, skips).
    pub detail: String,
}

/// One usage-audit verdict awaiting (or holding) operator review — the
/// "memories you might want to correct" queue (§16 Q6). `resolved_at_ms`
/// NULL = open. `resolution` is what settled it, as text:
/// [`crate::memory::verdicts::ReadResolution::of_verdict`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DreamAuditVerdict {
    pub run_id: String,
    pub record_id: String,
    pub verdict: String,
    pub rationale: String,
    pub created_at_ms: u64,
    pub resolved_at_ms: Option<u64>,
    pub resolution: Option<String>,
}

// ---------------------------------------------------------------------------
// Steward capability (§8.5)
// ---------------------------------------------------------------------------

/// The Steward's dream read/write surface (§8.5): orient aggregates, the
/// proposal/quarantine/harvest queues, gated-promotion bookkeeping, and the
/// durable dream ledger. [`StagedMemoryStore`] supplies stage/commit (and
/// through it the provider recall/manifest surface); [`TombstoneSource`]
/// supplies the orient phase's recent-tombstone render.
#[async_trait]
pub trait StewardStore: StagedMemoryStore + TombstoneSource {
    /// The per-scope retention floors this store warns against (§7.3);
    /// rendered into the dream's orient overview as floor pressure.
    fn scope_floors(&self) -> (usize, usize);

    /// Per-scope counts and byte totals for a realm — the orient phase's
    /// one cheap aggregate.
    async fn scope_overview(&self, realm: &str) -> Result<Vec<ScopeOverview>, AgentMemoryError>;

    /// Count one load-bearing verdict on the exact revision in `scope`.
    /// Check the realm, scope and non-tombstoned row at the write. Return
    /// `false` if that row no longer exists there. A provider with only
    /// unscoped usage marking cannot safely make this write.
    async fn mark_judged_useful_in_scope(
        &self,
        _scope: &MemoryScope,
        _id: &str,
    ) -> Result<bool, AgentMemoryError> {
        Err(AgentMemoryError::Unsupported(
            "provider does not support scope-bound usage marking".to_string(),
        ))
    }

    /// Pending/held proposals, oldest first (§8.5 promotion queue).
    async fn pending_proposals(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<PendingProposal>, AgentMemoryError>;

    /// Record a dream verdict on a proposal: `accepted`, `rejected`, or
    /// `held` (held stays in the pending queue for the next dream).
    async fn set_proposal_status(
        &self,
        realm: &str,
        proposal_id: &str,
        status: &str,
    ) -> Result<(), AgentMemoryError>;

    /// Quarantined records, newest first — the dream's review queue (§8.5).
    /// The steward is the one stage that reads these bodies wholesale; the
    /// caller renders them defanged.
    async fn quarantined_records(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<MemoryRecord>, AgentMemoryError>;

    /// The quarantine review transaction (§8.5 quarantine review, §10.1
    /// "until steward/operator review"): decide one quarantined record in
    /// the request's scope, atomically, through the staged validator.
    /// Releases follow [`crate::memory::review`]; repeating a decision
    /// returns the `Already*` outcome without writing; anything that cannot
    /// be decided is a typed refusal.
    async fn review_quarantined(
        &self,
        request: QuarantineReviewRequest,
    ) -> Result<QuarantineReviewOutcome, QuarantineReviewError>;

    /// Records by id, any status — the gather phase's bounded body fetch.
    /// Missing ids are skipped (the model may cite stale ids).
    async fn records_by_ids(
        &self,
        realm: &str,
        ids: &[String],
    ) -> Result<Vec<MemoryRecord>, AgentMemoryError>;

    /// Most recently updated records in a realm, any scope, active or
    /// quarantined — the gather phase filters (e.g. recent distillates by
    /// author) host-side.
    async fn recent_records(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<MemoryRecord>, AgentMemoryError>;

    /// Newest-first injection-ledger rows for a realm (§9.2). Read surface
    /// for the steward's usage audit and the console Memory panel.
    async fn injection_log(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<InjectionLogEntry>, AgentMemoryError>;

    /// Record a retired identity for the next dream's exit-interview
    /// harvest (§8.5). Idempotent per (identity, retired_at_ms).
    async fn record_pending_harvest(
        &self,
        realm: &str,
        identity: &str,
        session_key: Option<&str>,
        cause: &str,
    ) -> Result<(), AgentMemoryError>;

    /// [`Self::record_pending_harvest`] keyed by `retired_at_ms`, the
    /// wall-clock time the retirement's step was asked (or, for a retirement
    /// no step asked for, the time Core journaled it): a step whose side
    /// effects run again (after a restart) records its harvest once. The
    /// default records it at the store's own clock, as
    /// [`Self::record_pending_harvest`] does, so a repeat records it again.
    async fn record_pending_harvest_at(
        &self,
        realm: &str,
        identity: &str,
        session_key: Option<&str>,
        cause: &str,
        retired_at_ms: u64,
    ) -> Result<(), AgentMemoryError> {
        let _ = retired_at_ms;
        self.record_pending_harvest(realm, identity, session_key, cause)
            .await
    }

    /// Pending exit-interview harvests, oldest first.
    async fn pending_harvests(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<PendingHarvest>, AgentMemoryError>;

    /// Mark one exit-interview harvest done.
    async fn mark_harvest_complete(
        &self,
        realm: &str,
        identity: &str,
        retired_at_ms: u64,
    ) -> Result<(), AgentMemoryError>;

    /// Record that `identity`, retired at `retired_at_ms` from session
    /// `session_key`, was private to a person (its roster labels named a
    /// private owner, [`crate::access::PRIVATE_TO_LABEL`]): no exit interview
    /// harvests it, and every later dream keeps its memory out
    /// ([`Self::private_retired_identities`]). A pending harvest of the same
    /// retirement is settled so. Idempotent per (identity, `retired_at_ms`).
    /// The default settles a pending harvest as harvested and remembers
    /// nothing more, for a store without the record.
    async fn record_private_retirement(
        &self,
        realm: &str,
        identity: &str,
        session_key: Option<&str>,
        cause: &str,
        retired_at_ms: u64,
    ) -> Result<(), AgentMemoryError> {
        let _ = (session_key, cause);
        self.mark_harvest_complete(realm, identity, retired_at_ms)
            .await
    }

    /// The identities [`Self::record_private_retirement`] recorded. The
    /// default, for a store without the record, knows none.
    async fn private_retired_identities(
        &self,
        realm: &str,
    ) -> Result<std::collections::BTreeSet<String>, AgentMemoryError> {
        let _ = realm;
        Ok(std::collections::BTreeSet::new())
    }

    /// Record a gated quarantine-promotion: gating `pending_id` → staged
    /// batch token (§10.2). Only a gating approval commits the token.
    async fn record_pending_promotion(
        &self,
        realm: &str,
        promotion: PendingPromotion,
    ) -> Result<(), AgentMemoryError>;

    /// Look up a still-pending gated promotion by its gating pending id.
    async fn pending_promotion_by_id(
        &self,
        realm: &str,
        pending_id: &str,
    ) -> Result<Option<PendingPromotion>, AgentMemoryError>;

    /// All still-pending gated promotions (dream-start reconciliation).
    async fn pending_promotions(
        &self,
        realm: &str,
    ) -> Result<Vec<PendingPromotion>, AgentMemoryError>;

    /// Resolve a still-pending gated promotion: `committed`, `denied`, or
    /// `expired`. Returns whether this call resolved it. A promotion already
    /// resolved (an expiry, or an operator's tombstone that invalidated it)
    /// keeps its state: a late resolution never overwrites or revives it.
    async fn resolve_pending_promotion(
        &self,
        realm: &str,
        pending_id: &str,
        status: &str,
    ) -> Result<bool, AgentMemoryError>;

    /// Re-key a still-pending gated promotion after a gating escalation
    /// minted a successor pending entry. Returns whether it was re-keyed; a
    /// resolved promotion is never re-keyed back into the pending set.
    async fn rekey_pending_promotion(
        &self,
        realm: &str,
        old_pending_id: &str,
        new_pending_id: &str,
    ) -> Result<bool, AgentMemoryError>;

    /// Apply the approval of the gated promotion that waits on
    /// `pending_id`: commit its staged batch, resolve the proposal it was
    /// made from (where it was made from one) as `accepted`, and settle the
    /// promotion `committed`. The three writes are one decision.
    ///
    /// The bundled store makes them one transaction, so that all of them
    /// are written or none, and tells a batch that was applied before this
    /// call apart by what the batch's own transaction left
    /// ([`GatedPromotionCommit::AlreadyApplied`]).
    ///
    /// This default makes the three existing calls one after the other:
    /// the batch, then the proposal, then the promotion. A store that keeps
    /// it applies the batch or not as its [`StagedMemoryStore::commit`]
    /// does; once the batch is applied, a later call that fails is logged
    /// and does not undo it. A process that ends after the batch and before
    /// the proposal's resolution leaves the proposal open behind a batch
    /// this default cannot recognise afterwards; one that ends after the
    /// proposal's resolution leaves a promotion that still waits, and no
    /// open proposal.
    ///
    /// An error means the approval was not applied: the batch is as it was
    /// before the call.
    async fn commit_gated_promotion(
        &self,
        realm: &str,
        pending_id: &str,
    ) -> Result<GatedPromotionCommit, AgentMemoryError> {
        let Some(promotion) = self.pending_promotion_by_id(realm, pending_id).await? else {
            return Ok(GatedPromotionCommit::NotPending);
        };
        let receipt = self
            .commit(StageToken {
                realm: realm.to_string(),
                token: promotion.stage_token.clone(),
            })
            .await?;
        if promotion.record_id.starts_with(PROPOSAL_ID_PREFIX)
            && let Err(error) = self
                .set_proposal_status(realm, &promotion.record_id, "accepted")
                .await
        {
            tracing::warn!(
                pending_id,
                proposal_id = %promotion.record_id,
                %error,
                "agent memory: a gated promotion was committed and its proposal could not be \
                 resolved"
            );
        }
        if let Err(error) = self
            .resolve_pending_promotion(realm, pending_id, "committed")
            .await
        {
            tracing::warn!(
                pending_id,
                %error,
                "agent memory: a gated promotion was committed and could not be settled"
            );
        }
        Ok(GatedPromotionCommit::Committed(receipt))
    }

    /// End the gated promotion that waits on `pending_id` where its gate
    /// ended with no approval: discard its staged batch and settle the
    /// promotion `status` (`denied` or `expired`). The two writes are one
    /// decision.
    ///
    /// A promotion whose batch was applied is published, whatever became of
    /// its gate afterwards. The bundled store makes the look-up and the
    /// writes one transaction, tells a batch that was applied before this
    /// call apart by what the batch's own transaction left, as
    /// [`Self::commit_gated_promotion`] does, and settles such a promotion
    /// committed ([`GatedPromotionEnd::AlreadyApplied`]).
    ///
    /// This default makes the two existing calls one after the other: the
    /// discard, then the settlement. A store that keeps it cannot recognise
    /// an applied batch here, and settles the promotion as it was asked to.
    async fn end_gated_promotion(
        &self,
        realm: &str,
        pending_id: &str,
        status: &str,
    ) -> Result<GatedPromotionEnd, AgentMemoryError> {
        let Some(promotion) = self.pending_promotion_by_id(realm, pending_id).await? else {
            return Ok(GatedPromotionEnd::NotPending);
        };
        if let Err(error) = self
            .discard_stage(StageToken {
                realm: realm.to_string(),
                token: promotion.stage_token.clone(),
            })
            .await
        {
            tracing::warn!(
                pending_id,
                %error,
                "agent memory: the staged batch of a gated promotion could not be discarded"
            );
        }
        if self
            .resolve_pending_promotion(realm, pending_id, status)
            .await?
        {
            Ok(GatedPromotionEnd::Ended)
        } else {
            Ok(GatedPromotionEnd::NotPending)
        }
    }

    /// Discard a staged-but-uncommitted batch (denied/expired gated
    /// promotions; §8.5 crash semantics keep this safe — an unapplied stage
    /// row is never visible).
    async fn discard_stage(&self, token: StageToken) -> Result<(), AgentMemoryError>;

    /// Persist one completed dream run (idempotent on run_id).
    async fn save_dream_run(
        &self,
        realm: &str,
        run: PersistedDreamRun,
    ) -> Result<(), AgentMemoryError>;

    /// Record the usage-audit verdicts of one dream run. Only non-clean
    /// verdicts belong here (the review queue); load-bearing records are
    /// counted in the run detail, not queued.
    ///
    /// A verdict stays open until the revision it judges is superseded or
    /// tombstoned, or its record's keeper answers that the record is kept
    /// ([`crate::memory::verdicts`]). A store settles a verdict in the write
    /// that retires its revision, and stores a verdict on a revision that
    /// was retired before as settled.
    async fn save_dream_audit_verdicts(
        &self,
        realm: &str,
        run_id: &str,
        verdicts: Vec<(String, String, String)>,
    ) -> Result<(), AgentMemoryError>;

    /// The revisions among `revisions` whose keeper answered that the
    /// record is kept: each carries a settled usage-audit verdict whose
    /// resolution is a keep ([`crate::memory::verdicts::VerdictResolution`]).
    /// The usage audit does not judge such a revision again: the answer
    /// stands while that revision is the record's content, and a record
    /// that is rewritten is a new revision. The default, for a store that
    /// keeps no such answer, names none.
    async fn kept_revisions(
        &self,
        realm: &str,
        revisions: &[String],
    ) -> Result<std::collections::BTreeSet<String>, AgentMemoryError> {
        let _ = (realm, revisions);
        Ok(std::collections::BTreeSet::new())
    }
}

// ---------------------------------------------------------------------------
// Console Memory panel rows and capability (§9.3, P3b)
// ---------------------------------------------------------------------------

/// One page of panel records: strictly-descending `(updated_at_ms,
/// memory_id)` keyset pagination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelRecordsPage {
    pub records: Vec<MemoryRecord>,
    /// Pass back as `cursor` to continue; `None` when exhausted. It names the
    /// page's last row, so it lies strictly past the cursor the page was read
    /// with, in the descending `(updated_at_ms, memory_id)` order. The
    /// console's record listing refuses a page whose cursor does not.
    pub next_cursor: Option<(u64, String)>,
}

/// One steward dream run reconstructed from its audit rows (every committed
/// op records its `Steward { run_id }` author in the audit `detail`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DreamRunAudit {
    pub run_id: String,
    pub first_op_at_ms: u64,
    pub last_op_at_ms: u64,
    pub ops: u64,
    /// op kind → count (create/supersede/tombstone/retier/set_rank).
    pub op_kinds: std::collections::BTreeMap<String, u64>,
    /// Ops that landed quarantined at the write seam.
    pub quarantined_ops: u64,
    /// Bounded sample of touched record ids, newest first.
    pub memory_ids: Vec<String>,
    /// Bounded sample of op rationales, newest first.
    pub rationales: Vec<String>,
}

/// The console Memory panel's read API (§9.3): the ten read-only
/// `meta/memory/panel/*` RPCs. Seven of the panel's reads are steward
/// reads (overview, proposals, quarantine, promotions, harvests, injection
/// ledger, scope floors) — the [`StewardStore`] supertrait carries those;
/// this trait adds the panel-only listing, lineage, and dream-ledger reads.
/// Everything the panel renders is judgment-plane output, so requiring the
/// steward surface is the honest capability bar, not an over-ask.
#[async_trait]
pub trait MemoryPanelStore: StewardStore {
    /// Realms with store state (panel realm picker).
    async fn panel_realms(&self) -> Result<Vec<String>, AgentMemoryError>;

    /// One record by id, any status.
    async fn record_by_id(
        &self,
        realm: &str,
        memory_id: &str,
    ) -> Result<Option<MemoryRecord>, AgentMemoryError>;

    /// Panel record listing: optional scope/status filters, newest-updated
    /// first, keyset cursor. Any status is visible here — the panel is an
    /// inspection surface and renders status explicitly.
    ///
    /// The page holds at most `limit` rows, each strictly past `cursor` in the
    /// descending `(updated_at_ms, memory_id)` order, and a `next_cursor` that
    /// names the last of them when more follow, so it too lies strictly past
    /// `cursor`. The console's record listing reads on from `next_cursor` and
    /// refuses a page whose cursor does not move past the one it gave.
    async fn records_page(
        &self,
        realm: &str,
        scope_kind: Option<&str>,
        scope_key: Option<&str>,
        status_kind: Option<&str>,
        limit: usize,
        cursor: Option<(u64, String)>,
    ) -> Result<PanelRecordsPage, AgentMemoryError>;

    /// Supersede lineage around one record, oldest first: ancestors via the
    /// `supersedes` pointer, the record itself, then committed successors
    /// via the `Superseded { by }` status link. When the tip has no
    /// committed successor, records *claiming* to supersede it (e.g. a
    /// quarantined supersede that left the prior active, §10.1) are
    /// appended without recursing — claims are visible but never extend
    /// the walk. Bounded by `max_len`, cycle-safe.
    async fn supersede_chain(
        &self,
        realm: &str,
        memory_id: &str,
        max_len: usize,
    ) -> Result<Vec<MemoryRecord>, AgentMemoryError>;

    /// Newest-first injection-ledger rows for one record (panel usage view).
    async fn injection_log_for_record(
        &self,
        realm: &str,
        record_id: &str,
        limit: usize,
    ) -> Result<Vec<InjectionLogEntry>, AgentMemoryError>;

    /// Persisted dream runs, newest first.
    async fn dream_runs(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<PersistedDreamRun>, AgentMemoryError>;

    /// Open (unresolved) audit verdicts, newest first — the operator review
    /// queue. One row per (run, record); the console dedups by record.
    /// A verdict on a record that was forgotten or purged since is not
    /// listed: the queue is of records somebody might still correct, and
    /// `limit` counts only those.
    async fn open_dream_audit_verdicts(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<DreamAuditVerdict>, AgentMemoryError>;

    /// The verdicts a keep settled on revisions that are still active, the
    /// newest keep first, at most `limit` of them: what a person reads to
    /// see which verdicts were answered, by whom and why. Each row carries
    /// `resolved_at_ms` (when it was kept) and `resolution`, the stored form
    /// of a [`crate::memory::verdicts::VerdictResolution::Kept`]; the
    /// console lists the rows whose resolution reads as one
    /// ([`crate::memory::verdicts::ReadResolution`]) and no other.
    ///
    /// A store answers no verdict of a revision that was rewritten or
    /// forgotten since, so none of a record whose content was purged. The
    /// default answers none: a store that records no keep has none to list.
    async fn kept_dream_audit_verdicts(
        &self,
        realm: &str,
        limit: usize,
    ) -> Result<Vec<DreamAuditVerdict>, AgentMemoryError> {
        let _ = (realm, limit);
        Ok(Vec::new())
    }

    /// Dream-run summaries reconstructed from steward audit rows, newest
    /// run first. Bounded scan; runs older than the scan window fall off
    /// the panel, which is acceptable for a history summary surface.
    async fn dream_history(
        &self,
        realm: &str,
        max_runs: usize,
    ) -> Result<Vec<DreamRunAudit>, AgentMemoryError>;

    /// Whether `realm` holds quarantined content: a quarantined record, or a
    /// tombstoned one that was ever quarantined. The panel shows such
    /// content only to `memory.quarantine.review`, and while any exists it
    /// lists the realm's dream history, which can describe it, only to that
    /// grant. The default answers `true`, so a store that cannot tell keeps
    /// the history to reviewers.
    async fn holds_quarantine_evidence(&self, _realm: &str) -> Result<bool, AgentMemoryError> {
        Ok(true)
    }

    /// Every memory scope `realm` names: each scope that holds a record (in
    /// any status), a proposal or a gated promotion, and the identity of each
    /// recorded harvest. A steward dream's history can name any of them (a
    /// harvest phase names its identity, a skip names a proposal), so the
    /// panel lists a realm's dream history only to a caller who may read
    /// every one. The default lists the scopes
    /// [`StewardStore::scope_overview`] reports, which aggregates every
    /// record; a store should answer from its indexes and name the proposal,
    /// promotion and harvest scopes too.
    async fn realm_scopes(&self, realm: &str) -> Result<Vec<MemoryScope>, AgentMemoryError> {
        Ok(self
            .scope_overview(realm)
            .await?
            .into_iter()
            .map(|row| row.scope)
            .collect())
    }

    /// The scope of each proposal among `ids` that `realm` holds, in any
    /// status, by proposal id; ids that name no proposal are left out. A
    /// gated promotion names its source by id, and the source of one the
    /// steward made from a proposal is that proposal. The default resolves
    /// none, so a store that cannot tell withholds such a promotion from
    /// every caller under access control.
    async fn proposal_scopes(
        &self,
        _realm: &str,
        _ids: &[String],
    ) -> Result<Vec<(String, MemoryScope)>, AgentMemoryError> {
        Ok(Vec::new())
    }
}
