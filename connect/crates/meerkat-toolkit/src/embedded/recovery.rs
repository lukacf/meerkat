//! Persist only the proposal and the host's acknowledgment. Never restore a
//! published catalog, credential, business result or permission from storage.

use super::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use toolkit_package::canonical_json;
use toolkit_store::{
    AdmissionRequest, RecordData, StoreError, StoreKey, StoredRecord, ToolkitStore, Transition,
};

const SCHEMA: &str = "embedded-read-review";

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error("a reviewed plan and a stable non-nil host generation are required")]
    InvalidScope,
    #[error("the stored review does not match this plan, session or binding")]
    Mismatch,
    #[error("the host cannot confirm the recorded binding revision")]
    StaleRevision,
    #[error("review storage is unavailable or its outcome is uncertain")]
    Storage(#[from] StoreError),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    scope: String,
    definition: String,
    proposal: PendingRead,
    decision: Option<ReviewDecision>,
}

fn digest(value: &impl Serialize) -> Result<String, RecoveryError> {
    let bytes = canonical_json(value).map_err(|_| RecoveryError::Mismatch)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

impl Receipt {
    fn data(&self) -> Result<RecordData, RecoveryError> {
        Ok(RecordData {
            schema: SCHEMA.to_owned(),
            version: 1,
            body: serde_json::to_value(self).map_err(|_| RecoveryError::Mismatch)?,
        })
    }
}

pub(super) struct Journal {
    store: Arc<dyn ToolkitStore>,
    realm: String,
    session: SessionId,
    namespace: String,
}

impl Journal {
    fn key(&self, access: &ServiceAccess) -> Result<StoreKey, RecoveryError> {
        Ok(StoreKey {
            realm: self.realm.clone(),
            owner: SCHEMA.to_owned(),
            id: digest(&(&self.namespace, access))?,
        })
    }

    fn decode(
        &self,
        entry: &Entry,
        access: &ServiceAccess,
        record: &StoredRecord,
    ) -> Result<Receipt, RecoveryError> {
        let Exposure::Review(purpose) = &entry.exposure else {
            return Err(RecoveryError::InvalidScope);
        };
        let receipt: Receipt = serde_json::from_value(record.data.body.clone())
            .map_err(|_| RecoveryError::Mismatch)?;
        let p = &receipt.proposal;
        if record.key != self.key(access)?
            || receipt.scope != record.key.id
            || record.data != receipt.data()?
            || record.content_digest != record.data.digest()?
            || record.revision != if receipt.decision.is_some() { 2 } else { 1 }
            || receipt.definition != digest(entry.definition.as_ref())?
            || p.session != self.session
            || &p.access != access
            || &p.purpose != purpose
            || p.call_id.is_empty()
            || p.request_id.is_nil()
        {
            return Err(RecoveryError::Mismatch);
        }
        Ok(receipt)
    }

    // Concurrent admissions or reads can finish out of order. A local
    // terminal decision never goes backwards, nor does an actual catalog poll.
    fn project(entry: &Entry, receipt: Receipt) -> Result<Slot, RecoveryError> {
        let p = Arc::new(receipt.proposal);
        let next = match receipt.decision {
            None => Slot::Pending(p),
            Some(ReviewDecision::Deny) => Slot::Denied(p),
            // A revision can rotate while the decision is committing.
            // Retire the local proposal even when we cannot stage its tool.
            Some(ReviewDecision::Approve { revision })
                if entry.owner.current_revision() != Some(revision) =>
            {
                Slot::Stale(p)
            }
            Some(ReviewDecision::Approve { revision }) => Slot::Bound(
                Projection {
                    id: p.request_id,
                    revision,
                    published: false,
                },
                Some(p),
            ),
        };
        let mut slot = entry
            .projection
            .lock()
            .map_err(|_| RecoveryError::Mismatch)?;
        if let Some(old) = slot.as_ref() {
            if old.receipt().0 != next.receipt().0 {
                return Err(RecoveryError::Mismatch);
            }
            if matches!(old, Slot::Stale(_)) {
                return Err(RecoveryError::StaleRevision);
            }
            if !matches!(old, Slot::Pending(_)) && !matches!(&next, Slot::Stale(_)) {
                return Ok(old.clone());
            }
        }
        *slot = Some(next.clone());
        if matches!(next, Slot::Stale(_)) {
            return Err(RecoveryError::StaleRevision);
        }
        Ok(next)
    }

    pub(super) async fn request(
        &self,
        entry: &Entry,
        access: ServiceAccess,
        call_id: &str,
        caller: &ToolDispatchContext,
    ) -> Result<Option<Slot>, RecoveryError> {
        let Exposure::Review(purpose) = &entry.exposure else {
            return Err(RecoveryError::InvalidScope);
        };
        if call_id.is_empty() {
            return Ok(None);
        }
        let key = self.key(&access)?;
        let record = if let Some(record) = self.store.get(&key).await? {
            record
        } else {
            let data = Receipt {
                scope: key.id.clone(),
                definition: digest(entry.definition.as_ref())?,
                proposal: PendingRead {
                    call_id: call_id.to_owned(),
                    session: self.session.clone(),
                    access: access.clone(),
                    purpose: purpose.clone(),
                    request_id: Uuid::new_v4(),
                    requester: caller.requester().cloned(),
                    run_id: caller.run_id().cloned(),
                    round: caller.round(),
                },
                decision: None,
            }
            .data()?;
            let request = AdmissionRequest {
                key: key.clone(),
                admission_key: key.id.clone(),
                data,
                events: vec![],
                effects: vec![],
            };
            match self.store.admit(request).await {
                Ok(outcome) => outcome.record().clone(),
                Err(StoreError::AdmissionConflict | StoreError::AlreadyExists) => {
                    self.store.get(&key).await?.ok_or(RecoveryError::Mismatch)?
                }
                Err(error) => return Err(error.into()),
            }
        };
        let receipt = self.decode(entry, &access, &record)?;
        if receipt.proposal.requester.as_ref() != caller.requester() || !entry.owner.permits(caller)
        {
            return Ok(None);
        }
        Ok(Some(Self::project(entry, receipt)?))
    }
}

impl EmbeddedConnect {
    /// Enable durable operator requests on a freshly resolved read plan.
    /// Use the same trusted store on restart. The host must fence old builds,
    /// revalidate policy and supply a stable generation per deployment, session
    /// incarnation, principal, policy and account selection. Rotate it when any
    /// of those changes. Each scope has one final outcome per generation.
    /// Keep live authority checks in PreparedRead, including on restored calls.
    pub async fn with_review_store(
        mut self,
        store: Arc<dyn ToolkitStore>,
        realm: &str,
        generation: Uuid,
    ) -> Result<Self, RecoveryError> {
        let identity = self
            .plan_identity
            .as_ref()
            .ok_or(RecoveryError::InvalidScope)?;
        if generation.is_nil() || self.reviews.is_some() {
            return Err(RecoveryError::InvalidScope);
        }
        store.capabilities().require_durable_contract()?;
        let journal = Journal {
            store,
            realm: realm.to_owned(),
            session: self.session.clone(),
            namespace: digest(&(realm, identity, &self.session, generation))?,
        };
        for (access, entry) in &self.entries {
            if !matches!(entry.exposure, Exposure::Review(_)) {
                continue;
            }
            if entry
                .projection
                .lock()
                .map_err(|_| RecoveryError::Mismatch)?
                .is_some()
            {
                return Err(RecoveryError::InvalidScope);
            }
            let key = journal.key(access)?;
            key.validate()?;
            if let Some(record) = journal.store.get(&key).await? {
                Journal::project(entry, journal.decode(entry, access, &record)?)?;
            }
        }
        self.reviews = Some(journal);
        Ok(self)
    }

    /// Record an existing host decision exactly once before staging anything.
    /// On an uncertain write, reopen on the same store and reconcile. Never
    /// repeat an external operation to find out whether approval succeeded.
    pub async fn settle_persisted_review(
        &self,
        pending: &PendingRead,
        decision: ReviewDecision,
    ) -> Result<bool, RecoveryError> {
        let journal = self.reviews.as_ref().ok_or(RecoveryError::InvalidScope)?;
        let Some(entry) = self.entries.get(&pending.access) else {
            return Ok(false);
        };
        let Some(Slot::Pending(original)) = entry.snapshot() else {
            return Ok(false);
        };
        if original.as_ref() != pending {
            return Ok(false);
        }
        let key = journal.key(&pending.access)?;
        let record = journal
            .store
            .get(&key)
            .await?
            .ok_or(RecoveryError::Mismatch)?;
        let mut receipt = journal.decode(entry, &pending.access, &record)?;
        if &receipt.proposal != pending {
            return Ok(false);
        }
        if receipt.decision.is_some() {
            Journal::project(entry, receipt)?;
            return Ok(false);
        }
        if let ReviewDecision::Approve { revision } = decision
            && entry.owner.current_revision() != Some(revision)
        {
            return Ok(false);
        }
        receipt.decision = Some(decision);
        let transition = Transition {
            key: key.clone(),
            expected_revision: record.revision,
            expected_digest: Some(record.content_digest),
            claim: None,
            data: receipt.data()?,
            events: vec![],
            effects: vec![],
        };
        let (winner, committed) = match journal.store.compare_and_swap(transition).await {
            Ok(stored) => (true, stored),
            Err(StoreError::Conflict) => (
                false,
                journal
                    .store
                    .get(&key)
                    .await?
                    .ok_or(RecoveryError::Mismatch)?,
            ),
            Err(error) => return Err(error.into()),
        };
        let actual = journal.decode(entry, &pending.access, &committed)?;
        if actual.decision.is_none()
            || &actual.proposal != pending
            || winner && actual.decision != Some(decision)
        {
            return Err(RecoveryError::Mismatch);
        }
        Journal::project(entry, actual)?;
        Ok(winner)
    }
}
