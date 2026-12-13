//! Storage of the responsibility register: the one commit, its answers,
//! the reads, and the in-memory store.
//!
//! Every register input is ONE call of [`WorkRegisterStore::commit_step`],
//! which writes the responsibility, the records the step made (a delegated
//! child, a proposal, rulings), the key's receipt and the ledger entry
//! together or not at all. An input that stands on a host's answer is
//! committed inside the host's hold of that answer
//! ([`WorkRegisterCommitHold`]): the store runs the hold inside its write
//! boundary, and the hold runs the step only while the answer still
//! stands.
//!
//! A register store is the store of ONE WorkGraph: the work a step stands
//! on ([`WorkRegisterHeldWork`]) is an item of that graph, and the store
//! reads it inside the step's own write boundary, so a claim that moved
//! since the service looked is seen by the commit and cannot move between
//! that read and the write. The SQLite store keeps the register in the
//! WorkGraph's own file (`register_store_sqlite.rs`); the in-memory store
//! is made beside the in-memory WorkGraph store whose items it reads
//! ([`MemoryWorkRegisterStore::beside`]).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::WorkGraphError;
use crate::order::WorkOrderParty;
use crate::order_service::{WorkOrderHoldAnswer, holds_item};
use crate::register::{
    WorkProposal, WorkProposalId, WorkRegisterEvent, WorkRegisterReceipt, WorkResponsibility,
    WorkResponsibilityId, WorkResponsibilityState, WorkRuling, WorkRulingId,
};
use crate::store::{MemoryWorkGraphStore, WorkGraphStore, item_key};
use crate::types::{WorkAdmissionKey, WorkItemId, WorkNamespace, WorkOwnerKey};

/// A piece of work a step stands on being held: the item, and the owner
/// that must hold it when the step commits.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkRegisterHeldWork {
    /// The item of the WorkGraph.
    pub work: WorkItemId,
    /// The owner that must hold it (its claim, in progress, its lease not
    /// run out) at the commit.
    pub holder: WorkOwnerKey,
}

impl WorkRegisterHeldWork {
    /// `work`, held by `holder`.
    pub const fn new(work: WorkItemId, holder: WorkOwnerKey) -> Self {
        Self { work, holder }
    }
}

/// One step of the register, as the store commits it.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WorkRegisterStepCommit {
    /// The party whose key this is. A key is its caller's: two callers
    /// that choose the same key text never meet each other's input.
    pub caller: WorkOrderParty,
    /// The receipt the key is recorded with.
    pub receipt: WorkRegisterReceipt,
    /// The responsibility as the step leaves it.
    pub responsibility: WorkResponsibility,
    /// The version the stored responsibility must be at; `None` where the
    /// step creates it: no responsibility may then stand for its work.
    pub expected_version: Option<u64>,
    /// The work the step stands on being held, each by its owner: read
    /// inside the commit, from the WorkGraph this register belongs to.
    pub held_work: Vec<WorkRegisterHeldWork>,
    /// The item audience of the caller of this step. A store-only step
    /// made directly by the host has no caller's reach to apply.
    pub item_reader: Option<crate::WorkGraphAudienceGrant>,
    /// A delegated child the step creates. No responsibility may stand
    /// for its work.
    pub child: Option<WorkResponsibility>,
    /// A proposal the step writes: a new one, or one with a new answer or
    /// its ruling.
    pub proposal: Option<WorkProposal>,
    /// The rulings the step writes: a new one, and the one it replaced as
    /// it stands after the replacement.
    pub rulings: Vec<WorkRuling>,
    /// The ledger entry; the store sets its `seq`.
    pub event: WorkRegisterEvent,
}

impl WorkRegisterStepCommit {
    /// Check the caller's item audience before exposing a version, judging
    /// a holder, or writing the register. A proposal or ruling that refers
    /// to several items is not permission to read any of them.
    pub fn check_item_reader(
        &self,
        mut gives: impl FnMut(
            &WorkItemId,
            &crate::WorkGraphAudienceGrant,
        ) -> Result<bool, WorkGraphError>,
    ) -> Result<(), WorkGraphError> {
        let Some(reader) = self.item_reader.as_ref() else {
            return Ok(());
        };
        if reader.reads_every_audience() {
            return Ok(());
        }
        let items = std::iter::once(&self.responsibility.work)
            .chain(self.child.iter().map(|child| &child.work))
            .chain(self.held_work.iter().map(|held| &held.work))
            .chain(self.proposal.iter().flat_map(|proposal| &proposal.affects))
            .chain(self.rulings.iter().flat_map(|ruling| &ruling.affects));
        for id in items {
            if !gives(id, reader)? {
                return Err(WorkGraphError::not_found(
                    self.responsibility.realm_id.clone(),
                    self.responsibility.namespace.clone(),
                    id.clone(),
                ));
            }
        }
        Ok(())
    }
}

/// What the store answered to one step.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum WorkRegisterStepOutcome {
    /// Everything of the step was written.
    Committed,
    /// The caller's key is already recorded, with this receipt. Nothing
    /// was written.
    KeyRecorded(WorkRegisterReceipt),
    /// The stored responsibility is not at the expected version; it is
    /// given as it stands (`None` where there is none). Nothing was
    /// written.
    VersionMoved(Option<WorkResponsibility>),
    /// A responsibility already stands for a piece of work the step would
    /// open one for. Nothing was written.
    WorkTaken(WorkItemId),
    /// A piece of work the step stands on is not held by its owner at the
    /// commit: there is no such item, or its claim is another owner's, was
    /// released or ran out. Nothing was written.
    WorkNotHeld(WorkItemId),
}

/// A host's answers, held across one register step.
pub trait WorkRegisterCommitHold: Send + Sync {
    /// Invoke `commit` exactly once while every held answer still stands,
    /// and say so; or say why not without invoking it. A store calls this
    /// ONCE for one step, inside its write boundary.
    fn commit_while_current(&self, commit: &mut dyn FnMut()) -> WorkOrderHoldAnswer;
}

/// What a store answered to a step committed inside a hold.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum WorkRegisterHeldStepOutcome {
    /// The hold ran the step; this is the step's own outcome.
    Step(WorkRegisterStepOutcome),
    /// A held answer no longer stands. Nothing was written.
    NotCurrent,
    /// The host could not hold its answers across the write and read no
    /// change of one. Nothing was written.
    CouldNotHold,
}

/// The part of a proposal's original admission needed to verify its source.
/// This is a read of the existing keyed input, not a second stored record.
/// Neither the key nor any other part of the receipt is a citation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkProposalCommitment {
    /// The responsibility version immediately after the proposal committed.
    pub responsibility_version: u64,
    /// The digest of the input as admitted, not of a later answer or ruling.
    pub request_digest: String,
}

impl WorkProposalCommitment {
    /// Project only a matching proposal step. The store must also match the
    /// realm, namespace and caller under which the receipt was committed.
    pub fn from_receipt(
        receipt: &WorkRegisterReceipt,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Option<Self> {
        (receipt.step == crate::WorkRegisterStep::Propose
            && &receipt.responsibility_id == responsibility
            && receipt.proposal_id.as_ref() == Some(proposal))
        .then(|| Self {
            responsibility_version: receipt.responsibility_version,
            request_digest: receipt.identity.request_digest.clone(),
        })
    }

    pub(crate) fn ambiguous() -> WorkGraphError {
        WorkGraphError::Store("multiple admissions for one proposal".to_string())
    }
}

/// The storage of the responsibility register.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkRegisterStore: Send + Sync {
    /// The store's clock.
    async fn register_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError>;

    /// Commit ONE step, atomically, or write nothing. Inside the write
    /// boundary, in this order: the caller's key (already recorded:
    /// [`WorkRegisterStepOutcome::KeyRecorded`]); the responsibility's
    /// version ([`WorkRegisterStepOutcome::VersionMoved`]); the work the
    /// step stands on being held, read from the WorkGraph's items
    /// ([`WorkRegisterStepOutcome::WorkNotHeld`]); the work of every
    /// responsibility the step creates
    /// ([`WorkRegisterStepOutcome::WorkTaken`]). Then everything is
    /// written. With `hold`, the checks and the write run inside it, and
    /// only where it invokes them.
    async fn commit_step(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError>;

    /// One responsibility by id; `None` when there is none.
    async fn responsibility(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError>;

    /// The responsibility that stands for `work`; `None` when none does.
    async fn responsibility_for_work(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError>;

    /// The responsibilities delegated directly under `parent`, oldest
    /// first.
    async fn delegated_under(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent: &WorkResponsibilityId,
    ) -> Result<Vec<WorkResponsibility>, WorkGraphError>;

    /// One proposal by id; `None` when there is none.
    async fn proposal(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkProposalId,
    ) -> Result<Option<WorkProposal>, WorkGraphError>;

    /// The proposals made on `responsibility`, oldest first.
    async fn proposals_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkProposal>, WorkGraphError>;

    /// One ruling by id; `None` when there is none.
    async fn ruling(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkRulingId,
    ) -> Result<Option<WorkRuling>, WorkGraphError>;

    /// The rulings made on `responsibility`, oldest first, the superseded
    /// ones included.
    async fn rulings_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkRuling>, WorkGraphError>;

    /// The receipt recorded with `caller`'s `key`; `None` when the key is
    /// not recorded.
    async fn register_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkRegisterReceipt>, WorkGraphError>;

    /// Read the original `Propose` admission for this caller, responsibility
    /// and proposal, without returning its retry key. Return `None` for no
    /// match, an error for more than one. A backend without this lookup
    /// cannot verify a citation from the proposal's words alone.
    async fn proposal_commitment(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _proposer: &WorkOrderParty,
        _responsibility: &WorkResponsibilityId,
        _proposal: &WorkProposalId,
    ) -> Result<Option<WorkProposalCommitment>, WorkGraphError> {
        Err(WorkGraphError::UnsupportedBackend(
            "register proposal commitment lookup".to_string(),
        ))
    }

    /// The ledger of one realm and namespace, in commit order.
    async fn register_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError>;
}

type Scope = (String, WorkNamespace);

#[derive(Default)]
struct MemoryRegisterState {
    responsibilities: BTreeMap<(Scope, WorkResponsibilityId), WorkResponsibility>,
    // Insertion order of the responsibilities, for "oldest first".
    responsibility_order: Vec<(Scope, WorkResponsibilityId)>,
    proposals: BTreeMap<(Scope, WorkProposalId), WorkProposal>,
    proposal_order: Vec<(Scope, WorkProposalId)>,
    rulings: BTreeMap<(Scope, WorkRulingId), WorkRuling>,
    ruling_order: Vec<(Scope, WorkRulingId)>,
    // Keyed by the caller's canonical party key.
    keys: BTreeMap<(Scope, String, WorkAdmissionKey), WorkRegisterReceipt>,
    events: Vec<WorkRegisterEvent>,
}

impl MemoryRegisterState {
    fn standing_for(&self, scope: &Scope, work: &WorkItemId) -> Option<&WorkResponsibility> {
        self.responsibilities
            .iter()
            .find(|((stored_scope, _), responsibility)| {
                stored_scope == scope
                    && &responsibility.work == work
                    && responsibility.state == WorkResponsibilityState::Held
            })
            .map(|(_, responsibility)| responsibility)
    }

    /// One step. `holds` reads the WorkGraph's items: whether a piece of
    /// work is held by its owner now.
    fn commit(
        &mut self,
        step: WorkRegisterStepCommit,
        holds: &dyn Fn(&Scope, &WorkRegisterHeldWork) -> bool,
    ) -> WorkRegisterStepOutcome {
        let scope: Scope = (
            step.responsibility.realm_id.clone(),
            step.responsibility.namespace.clone(),
        );
        let key = (
            scope.clone(),
            step.caller.canonical(),
            step.receipt.identity.key.clone(),
        );
        if let Some(recorded) = self.keys.get(&key) {
            return WorkRegisterStepOutcome::KeyRecorded(recorded.clone());
        }
        let id = (scope.clone(), step.responsibility.id.clone());
        let stored = self.responsibilities.get(&id);
        match (step.expected_version, stored) {
            (None, None) => {}
            (Some(expected), Some(stored)) if stored.version == expected => {}
            (_, stored) => return WorkRegisterStepOutcome::VersionMoved(stored.cloned()),
        }
        if let Some(not_held) = step.held_work.iter().find(|held| !holds(&scope, held)) {
            return WorkRegisterStepOutcome::WorkNotHeld(not_held.work.clone());
        }
        if step.expected_version.is_none()
            && self
                .standing_for(&scope, &step.responsibility.work)
                .is_some()
        {
            return WorkRegisterStepOutcome::WorkTaken(step.responsibility.work);
        }
        if let Some(child) = &step.child {
            let child_id = (scope.clone(), child.id.clone());
            if self.responsibilities.contains_key(&child_id)
                || self.standing_for(&scope, &child.work).is_some()
                || child.work == step.responsibility.work
            {
                return WorkRegisterStepOutcome::WorkTaken(child.work.clone());
            }
        }
        if !self.responsibilities.contains_key(&id) {
            self.responsibility_order.push(id.clone());
        }
        self.responsibilities.insert(id, step.responsibility);
        if let Some(child) = step.child {
            let child_id = (scope.clone(), child.id.clone());
            self.responsibility_order.push(child_id.clone());
            self.responsibilities.insert(child_id, child);
        }
        if let Some(proposal) = step.proposal {
            let proposal_id = (scope.clone(), proposal.id.clone());
            if !self.proposals.contains_key(&proposal_id) {
                self.proposal_order.push(proposal_id.clone());
            }
            self.proposals.insert(proposal_id, proposal);
        }
        for ruling in step.rulings {
            let ruling_id = (scope.clone(), ruling.id.clone());
            if !self.rulings.contains_key(&ruling_id) {
                self.ruling_order.push(ruling_id.clone());
            }
            self.rulings.insert(ruling_id, ruling);
        }
        self.keys.insert(key, step.receipt);
        let mut event = step.event;
        event.seq = self.events.len() as u64 + 1;
        self.events.push(event);
        WorkRegisterStepOutcome::Committed
    }
}

/// The register in memory, beside the in-memory WorkGraph store it
/// belongs to: for tests and for hosts that keep nothing.
pub struct MemoryWorkRegisterStore {
    graph: Arc<MemoryWorkGraphStore>,
    state: Mutex<MemoryRegisterState>,
}

impl MemoryWorkRegisterStore {
    /// An empty register of the WorkGraph kept in `graph`. A step commits
    /// while that store's items cannot change, so the work a step stands
    /// on is read inside the commit.
    pub fn beside(graph: Arc<MemoryWorkGraphStore>) -> Self {
        Self {
            graph,
            state: Mutex::new(MemoryRegisterState::default()),
        }
    }

    // The state holds plain values only, so a writer that panicked left
    // nothing half-written that a later reader could not read.
    fn state(&self) -> MutexGuard<'_, MemoryRegisterState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn scope_of(realm_id: &str, namespace: &WorkNamespace) -> Scope {
    (realm_id.to_string(), namespace.clone())
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkRegisterStore for MemoryWorkRegisterStore {
    async fn register_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.graph.get_store_time_utc().await
    }

    async fn commit_step(
        &self,
        step: WorkRegisterStepCommit,
        hold: Option<&dyn WorkRegisterCommitHold>,
    ) -> Result<WorkRegisterHeldStepOutcome, WorkGraphError> {
        // How far the store's time is ahead of this host's clock. The
        // instant itself is read where the step is committed, under the
        // guard and inside a hold that runs it: a lease is judged at the
        // instant of the commit, not at the instant the step was handed
        // over, so a claim whose lease ran out while the step waited for
        // the guard or for its hold is not held.
        let ahead = self.graph.get_store_time_utc().await? - Utc::now();
        // The WorkGraph's items cannot change while this guard is held: a
        // writer of that store waits for it. It is taken before the
        // register's own lock and held to the end of the step.
        let graph = self.graph.inner.read().await;
        let holds = |scope: &Scope, held: &WorkRegisterHeldWork| {
            let now = Utc::now() + ahead;
            graph
                .items
                .get(&item_key(&scope.0, &scope.1, &held.work))
                .is_some_and(|item| holds_item(item, &held.holder, now))
        };
        let mut state = self.state();
        let mut commit = |step: WorkRegisterStepCommit| -> Result<_, WorkGraphError> {
            step.check_item_reader(|id, reader| {
                Ok(graph.gives_item(
                    &step.responsibility.realm_id,
                    &step.responsibility.namespace,
                    id,
                    reader,
                ))
            })?;
            Ok(WorkRegisterHeldStepOutcome::Step(
                state.commit(step, &holds),
            ))
        };
        let Some(hold) = hold else {
            return commit(step);
        };
        let mut step = Some(step);
        let mut outcome = None;
        let held = hold.commit_while_current(&mut || {
            if let Some(step) = step.take() {
                outcome = Some(commit(step));
            }
        });
        // A declined hold observes no items. A hold that ran reports the
        // actual write or refusal, whatever the host answered afterward.
        match (outcome, held) {
            (Some(result), _) => result,
            (None, WorkOrderHoldAnswer::CouldNotHold) => {
                Ok(WorkRegisterHeldStepOutcome::CouldNotHold)
            }
            (None, _) => Ok(WorkRegisterHeldStepOutcome::NotCurrent),
        }
    }

    async fn responsibility(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkResponsibilityId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        Ok(self
            .state()
            .responsibilities
            .get(&(scope_of(realm_id, namespace), id.clone()))
            .cloned())
    }

    async fn responsibility_for_work(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        work: &WorkItemId,
    ) -> Result<Option<WorkResponsibility>, WorkGraphError> {
        Ok(self
            .state()
            .standing_for(&scope_of(realm_id, namespace), work)
            .cloned())
    }

    async fn delegated_under(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent: &WorkResponsibilityId,
    ) -> Result<Vec<WorkResponsibility>, WorkGraphError> {
        let scope = scope_of(realm_id, namespace);
        let state = self.state();
        Ok(state
            .responsibility_order
            .iter()
            .filter(|(stored_scope, _)| stored_scope == &scope)
            .filter_map(|id| state.responsibilities.get(id))
            .filter(|responsibility| responsibility.parent.as_ref() == Some(parent))
            .cloned()
            .collect())
    }

    async fn proposal(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkProposalId,
    ) -> Result<Option<WorkProposal>, WorkGraphError> {
        Ok(self
            .state()
            .proposals
            .get(&(scope_of(realm_id, namespace), id.clone()))
            .cloned())
    }

    async fn proposals_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkProposal>, WorkGraphError> {
        let scope = scope_of(realm_id, namespace);
        let state = self.state();
        Ok(state
            .proposal_order
            .iter()
            .filter(|(stored_scope, _)| stored_scope == &scope)
            .filter_map(|id| state.proposals.get(id))
            .filter(|proposal| &proposal.responsibility == responsibility)
            .cloned()
            .collect())
    }

    async fn ruling(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkRulingId,
    ) -> Result<Option<WorkRuling>, WorkGraphError> {
        Ok(self
            .state()
            .rulings
            .get(&(scope_of(realm_id, namespace), id.clone()))
            .cloned())
    }

    async fn rulings_of(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        responsibility: &WorkResponsibilityId,
    ) -> Result<Vec<WorkRuling>, WorkGraphError> {
        let scope = scope_of(realm_id, namespace);
        let state = self.state();
        Ok(state
            .ruling_order
            .iter()
            .filter(|(stored_scope, _)| stored_scope == &scope)
            .filter_map(|id| state.rulings.get(id))
            .filter(|ruling| &ruling.responsibility == responsibility)
            .cloned()
            .collect())
    }

    async fn register_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkRegisterReceipt>, WorkGraphError> {
        Ok(self
            .state()
            .keys
            .get(&(
                scope_of(realm_id, namespace),
                caller.canonical(),
                key.clone(),
            ))
            .cloned())
    }

    async fn proposal_commitment(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        proposer: &WorkOrderParty,
        responsibility: &WorkResponsibilityId,
        proposal: &WorkProposalId,
    ) -> Result<Option<WorkProposalCommitment>, WorkGraphError> {
        let scope = scope_of(realm_id, namespace);
        let caller = proposer.canonical();
        let state = self.state();
        let mut matches = state
            .keys
            .iter()
            .filter(|((stored_scope, party, _), _)| stored_scope == &scope && party == &caller)
            .filter_map(|(_, receipt)| {
                WorkProposalCommitment::from_receipt(receipt, responsibility, proposal)
            });
        let first = matches.next();
        if matches.next().is_some() {
            return Err(WorkProposalCommitment::ambiguous());
        }
        Ok(first)
    }

    async fn register_events(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkRegisterEvent>, WorkGraphError> {
        Ok(self
            .state()
            .events
            .iter()
            .filter(|event| event.realm_id == realm_id && &event.namespace == namespace)
            .cloned()
            .collect())
    }
}
