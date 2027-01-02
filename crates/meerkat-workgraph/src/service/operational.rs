//! A read-only overlay on one audience-filtered WorkGraph snapshot.
//! The item machine answers eligibility. Only a fresh reading of a current
//! attempt's target runtime can establish a pending or running execution.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

mod policy;

use super::{ItemTargetsRead, MAX_COLLECTION_LIMIT, NamespaceGraphIndex};
use crate::machine::datetime_to_millis;
use crate::{
    ChildJoinDisposition, WorkExecutionBinding, WorkExecutionBindingFilter, WorkExecutionBindingId,
    WorkExecutionLifecycleEffect, WorkExecutionMachine, WorkExecutionTarget, WorkGraphError,
    WorkGraphMachine, WorkGraphService, WorkGraphSnapshot, WorkGraphSnapshotFilter,
    WorkGraphSnapshotView, WorkItem, WorkItemId, WorkItemRef, WorkOwnerKey, WorkStatus,
};

/// An in-process host's read of an already admitted target, under the
/// reader's own access rules. Do not start, reconcile or wake a run here.
/// Read the status of a live task once, under the caller's authority.
/// Terminal, unavailable and unreadable runs all yield None.
/// A binding, a claim and the ability to read either grant no runtime access.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkRuntimeReader: Send + Sync {
    async fn observe(&self, binding: &WorkExecutionBinding) -> Option<WorkRuntimeObservation>;
}

/// A single status read of a confirmed live task. An accepted delivery or
/// a pending record on disk alone cannot establish either state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkRuntimeObservation {
    Queued(WorkRunObservation),
    Running(WorkRunObservation),
}

impl WorkRuntimeObservation {
    fn run(&self) -> &WorkRunObservation {
        match self {
            Self::Queued(run) | Self::Running(run) => run,
        }
    }
}

/// One point-in-time observation of a bound flow. It attributes execution to
/// the run. Neither the claimant nor any individual member is its implied actor.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkRunObservation {
    pub work_ref: WorkItemRef,
    pub binding_id: WorkExecutionBindingId,
    pub binding_revision: u64,
    pub mob_id: String,
    pub flow_id: String,
    pub run_id: String,
    pub flow_config_digest: String,
    pub observed_at: DateTime<Utc>,
}

impl WorkRunObservation {
    /// A host calls this with the fields of the actual Mob run after it has
    /// checked visibility and live task status. Verify the definition,
    /// identity and inputs without copying any activation data into the result.
    #[must_use]
    pub fn from_mob_flow(
        binding: &WorkExecutionBinding,
        mob_id: &str,
        flow_id: &str,
        run_id: &str,
        flow_definition_digest: Option<&str>,
        activation_params: &serde_json::Value,
    ) -> Option<Self> {
        let WorkExecutionTarget::MobFlow {
            activation_params: expected,
            ..
        } = &binding.target;
        if expected != activation_params {
            return None;
        }
        let observation = Self {
            work_ref: binding.work_ref.clone(),
            binding_id: binding.binding_id.clone(),
            binding_revision: binding.machine_state.revision,
            mob_id: mob_id.to_owned(),
            flow_id: flow_id.to_owned(),
            run_id: run_id.to_owned(),
            flow_config_digest: flow_definition_digest?.to_owned(),
            observed_at: Utc::now(),
        };
        observation.matches(binding).then_some(observation)
    }

    fn matches(&self, binding: &WorkExecutionBinding) -> bool {
        let WorkExecutionTarget::MobFlow {
            mob_id,
            flow_id,
            run_id,
            flow_config_digest,
            ..
        } = &binding.target;
        self.work_ref == binding.work_ref
            && self.binding_id == binding.binding_id
            && self.binding_revision == binding.machine_state.revision
            && self.mob_id == *mob_id
            && self.flow_id == *flow_id
            && self.run_id == *run_id
            && self.flow_config_digest == *flow_config_digest
    }
}

/// Claim state at the snapshot's store time. The original owner key, claim
/// instant and deadline are on the corresponding snapshot item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkClaimState {
    Unclaimed,
    Indefinite,
    Leased,
    Expired,
}

/// Visible constraints on claiming the item, possibly several at once.
/// A wait registered by another reader on this item does not block it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkWaitReason {
    Blocked,
    UnresolvedBlocker(WorkItemId),
    ChildJoin,
    DueAt(DateTime<Utc>),
    NotBefore(DateTime<Utc>),
    SnoozedUntil(DateTime<Utc>),
}

/// A display state, never a claim or execution admission decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOperationalState {
    Ready,
    /// A live task observed pending for the current attempt.
    Queued,
    Executing,
    Waiting,
    Deferred,
    Terminal,
    /// Includes a live claim without attributable execution or a visible
    /// wait, and an ineligible item whose reason is not visible on this page.
    Unknown,
}

/// A row is keyed by the full work reference and the observed item revision.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOperationalRow {
    pub work_ref: WorkItemRef,
    pub revision: u64,
    pub state: WorkOperationalState,
    pub claim: WorkClaimState,
    /// Only for grouping visible claims. The original key remains on the item
    /// and is the only key that can represent the claim in an operation.
    pub display_holder: Option<WorkOwnerKey>,
    /// Latest visible distinct evidence retained in this claim, or on the
    /// unclaimed ready item itself. It does not identify an executing actor.
    pub last_progress_at: Option<DateTime<Utc>>,
    /// Whether the configured interval passed without substantive progress.
    /// Unknown when disabled, not applicable or the evidence is unavailable.
    pub stale: Option<bool>,
    /// The snapshot's machine verdict, even if a live task was also observed.
    pub ready: bool,
    /// Only reasons visible on this page. An empty list does not prove eligibility.
    pub waiting_on: Vec<WorkWaitReason>,
    /// A pending task is neither active execution nor a next-ready item.
    pub queued: Option<WorkRunObservation>,
    /// When both observations are absent, runtime activity is unknown.
    pub running: Option<WorkRunObservation>,
}

impl WorkOperationalRow {
    /// Active requires a fresh observation for the current binding.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.running.is_some()
    }
}

/// A bounded page, preserving the snapshot's order, scope, cursor and history
/// options. Runtime samples each carry their own later observation time.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct WorkOperationalPage {
    pub snapshot: WorkGraphSnapshot,
    pub rows: Vec<WorkOperationalRow>,
}

impl WorkOperationalPage {
    /// Runs observed executing on this page, preserving snapshot order.
    pub fn active(&self) -> impl Iterator<Item = &WorkOperationalRow> {
        self.rows.iter().filter(|row| row.is_active())
    }

    /// Items whose configured period without progress was reached.
    pub fn stale(&self) -> impl Iterator<Item = &WorkOperationalRow> {
        self.rows.iter().filter(|row| row.stale == Some(true))
    }

    /// The next ready item on this page by priority, recent evidence and then
    /// the normal ready order (creation time and item id),
    /// omitting items observed queued or executing. A claim still requires a fresh CAS.
    #[must_use]
    pub fn next_ready(&self) -> Option<&WorkItem> {
        self.snapshot
            .items
            .iter()
            .zip(&self.rows)
            .filter(|(_, row)| row.state == WorkOperationalState::Ready)
            .min_by(|(a, a_row), (b, b_row)| {
                b.priority
                    .cmp(&a.priority)
                    .then_with(|| b_row.last_progress_at.cmp(&a_row.last_progress_at))
                    .then_with(|| crate::read_page::ready_order(a, b))
            })
            .map(|(item, _)| item)
    }

    fn from_snapshot(snapshot: WorkGraphSnapshot) -> Result<Self, WorkGraphError> {
        let ready: BTreeSet<_> = snapshot.ready_item_ids.iter().collect();
        let graph = NamespaceGraphIndex::new(&snapshot.items, &snapshot.edges);
        let now = datetime_to_millis(snapshot.captured_at);
        let mut rows = Vec::with_capacity(snapshot.items.len());
        for item in &snapshot.items {
            let claim = match &item.claim {
                None => WorkClaimState::Unclaimed,
                Some(claim) => match claim.lease_expires_at {
                    None => WorkClaimState::Indefinite,
                    Some(at) if datetime_to_millis(at) <= now => WorkClaimState::Expired,
                    Some(_) => WorkClaimState::Leased,
                },
            };
            let ready = ready.contains(&item.id);
            let mut waiting_on = Vec::new();
            let state = if WorkGraphMachine::classify_terminality(item)? {
                WorkOperationalState::Terminal
            } else if ready {
                WorkOperationalState::Ready
            } else {
                if item.status == WorkStatus::Blocked {
                    waiting_on.push(WorkWaitReason::Blocked);
                }
                // The full namespace decided readiness. Never fill a missing
                // endpoint from a store read outside the caller's page.
                for id in graph
                    .blockers_by_blocked
                    .get(&item.id)
                    .into_iter()
                    .flatten()
                {
                    if let Some(blocker) = graph.items_by_id.get(id)
                        && !WorkGraphMachine::classify_blocker_satisfied(item, Some(blocker))?
                    {
                        waiting_on.push(WorkWaitReason::UnresolvedBlocker(blocker.id.clone()));
                    }
                }
                if graph.child_join_disposition(item)? != ChildJoinDisposition::Satisfied {
                    waiting_on.push(WorkWaitReason::ChildJoin);
                }
                let waiting = !waiting_on.is_empty();
                let future = |at: &DateTime<Utc>| datetime_to_millis(*at) > now;
                waiting_on.extend(item.due_at.filter(future).map(WorkWaitReason::DueAt));
                waiting_on.extend(
                    item.not_before
                        .filter(future)
                        .map(WorkWaitReason::NotBefore),
                );
                waiting_on.extend(
                    item.snoozed_until
                        .filter(future)
                        .map(WorkWaitReason::SnoozedUntil),
                );
                if waiting {
                    WorkOperationalState::Waiting
                } else if !waiting_on.is_empty() {
                    WorkOperationalState::Deferred
                } else {
                    WorkOperationalState::Unknown
                }
            };
            rows.push(WorkOperationalRow {
                work_ref: WorkItemRef {
                    realm_id: item.realm_id.clone(),
                    namespace: item.namespace.clone(),
                    item_id: item.id.clone(),
                },
                revision: item.revision,
                state,
                claim,
                display_holder: item.claim.as_ref().map(|c| c.owner.key.clone()),
                last_progress_at: None,
                stale: None,
                ready,
                waiting_on,
                queued: None,
                running: None,
            });
        }
        Ok(Self { snapshot, rows })
    }
}

/// History totals for the same reader and observation as the working set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[non_exhaustive]
pub struct WorkFinishedCounts {
    /// Completed, cancelled and failed items.
    pub total: usize,
    /// Failed items included in the total.
    pub failed: usize,
}

/// One operational page with any history counts known from that same read.
#[derive(Debug)]
#[non_exhaustive]
pub struct WorkOperationalSnapshot {
    pub snapshot: WorkGraphSnapshotView,
    pub rows: Vec<WorkOperationalRow>,
    pub finished_counts: Option<WorkFinishedCounts>,
}

impl WorkGraphService {
    /// Read one normal snapshot page and optionally observe its current runs.
    /// A binding read is bounded to the service's collection limit. A row
    /// outside that window receives no activity attribution. Both the initial
    /// read and the recheck use the service's audience-filtered current heads.
    pub async fn operational_page(
        &self,
        filter: WorkGraphSnapshotFilter,
        runtime: Option<&dyn WorkRuntimeReader>,
    ) -> Result<WorkOperationalPage, WorkGraphError> {
        self.observe_operations(self.snapshot(filter).await?, runtime)
            .await
    }

    /// As [Self::snapshot_views] with one operational row for each item, in
    /// the same order. Targets, eligibility and items share the same snapshot.
    pub async fn operational_snapshot_views(
        &self,
        filter: WorkGraphSnapshotFilter,
        runtime: Option<&dyn WorkRuntimeReader>,
    ) -> Result<(WorkGraphSnapshotView, Vec<WorkOperationalRow>), WorkGraphError> {
        let page = self
            .read_operational_snapshot(filter, runtime, false)
            .await?;
        Ok((page.snapshot, page.rows))
    }

    /// As [Self::operational_snapshot_views], with audience-scoped totals
    /// on unfiltered, nonempty-limit working-set reads at their anchor.
    pub async fn operational_snapshot_with_counts(
        &self,
        filter: WorkGraphSnapshotFilter,
        runtime: Option<&dyn WorkRuntimeReader>,
    ) -> Result<WorkOperationalSnapshot, WorkGraphError> {
        self.read_operational_snapshot(filter, runtime, true).await
    }

    async fn read_operational_snapshot(
        &self,
        filter: WorkGraphSnapshotFilter,
        runtime: Option<&dyn WorkRuntimeReader>,
        with_counts: bool,
    ) -> Result<WorkOperationalSnapshot, WorkGraphError> {
        let mut read = self
            .read_snapshot(filter, ItemTargetsRead::WithItems)
            .await?;
        // A judged reader's first mark precedes the namespace read. If
        // its visible ledger moved, the totals cannot be attributed to
        // the anchor. Keep the original mark and cursor for recovery.
        if with_counts && read.finished_counts.is_some() && read.separate_reader_mark {
            let snapshot = &mut read.snapshot;
            let namespace = snapshot
                .namespace
                .as_ref()
                .unwrap_or(&self.default_namespace);
            let after = self
                .ledger_high_water_mark(&snapshot.realm_id, namespace)
                .await?;
            if after != snapshot.event_high_water_mark {
                read.finished_counts = None;
                snapshot.changed_since_anchor = Some(true);
            }
        }
        let page = self.observe_operations(read.snapshot, runtime).await?;
        Ok(WorkOperationalSnapshot {
            snapshot: WorkGraphSnapshotView::new(page.snapshot, read.targets),
            rows: page.rows,
            finished_counts: read.finished_counts,
        })
    }

    async fn observe_operations(
        &self,
        snapshot: WorkGraphSnapshot,
        runtime: Option<&dyn WorkRuntimeReader>,
    ) -> Result<WorkOperationalPage, WorkGraphError> {
        let mut page = WorkOperationalPage::from_snapshot(snapshot)?;
        if let Some(runtime) = runtime {
            self.observe_runtime(&mut page, runtime).await;
        }
        self.observe_holders(&mut page).await;
        self.observe_progress(&mut page).await;
        Ok(page)
    }

    async fn observe_runtime(
        &self,
        page: &mut WorkOperationalPage,
        runtime: &dyn WorkRuntimeReader,
    ) {
        if page
            .rows
            .iter()
            .all(|row| row.state == WorkOperationalState::Terminal)
        {
            return;
        }
        let filter = WorkExecutionBindingFilter {
            realm_id: Some(page.snapshot.realm_id.clone()),
            namespace: page.snapshot.namespace.clone(),
            current_only: true,
            limit: Some(MAX_COLLECTION_LIMIT),
            ..Default::default()
        };
        let initial = self.current_attempts(filter.clone()).await;
        let mut observed = Vec::new();
        for (index, row) in page.rows.iter().enumerate() {
            if row.state == WorkOperationalState::Terminal {
                continue;
            }
            let Some(Some(binding)) = initial.get(&row.work_ref.item_id) else {
                continue;
            };
            // FlowLaunchAccepted can represent either pending or running.
            // Recovering the obligation alone cannot establish activity.
            if binding.work_ref != row.work_ref
                || !matches!(
                    WorkExecutionMachine::recover_effect(binding),
                    Ok(WorkExecutionLifecycleEffect::FlowLaunchAccepted { .. })
                )
            {
                continue;
            }
            let started = Utc::now();
            if let Some(sample) = runtime.observe(binding).await
                && (started..=Utc::now()).contains(&sample.run().observed_at)
                && sample.run().matches(binding)
            {
                observed.push((index, binding, sample));
            }
        }
        if !observed.is_empty() {
            let current = self.current_attempts(filter).await;
            for (index, binding, sample) in observed {
                let row = &mut page.rows[index];
                let work = &row.work_ref;
                if current.get(&work.item_id).and_then(Option::as_ref) == Some(binding)
                    && self
                        .get(
                            Some(work.realm_id.clone()),
                            Some(work.namespace.clone()),
                            work.item_id.clone(),
                        )
                        .await
                        .is_ok_and(|item| item == page.snapshot.items[index])
                {
                    match sample {
                        WorkRuntimeObservation::Queued(run) => {
                            row.state = WorkOperationalState::Queued;
                            row.queued = Some(run);
                        }
                        WorkRuntimeObservation::Running(run) => {
                            row.state = WorkOperationalState::Executing;
                            row.running = Some(run);
                        }
                    }
                }
            }
        }
    }

    // A missing or ambiguous head, or an unreadable execution source, gives
    // the same outward result as no runtime observation.
    async fn current_attempts(
        &self,
        filter: WorkExecutionBindingFilter,
    ) -> BTreeMap<WorkItemId, Option<WorkExecutionBinding>> {
        let mut heads = BTreeMap::new();
        for binding in self.execution_bindings(filter).await.unwrap_or_default() {
            heads
                .entry(binding.work_ref.item_id.clone())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(binding));
        }
        heads
    }
}

#[cfg(test)]
mod tests;
