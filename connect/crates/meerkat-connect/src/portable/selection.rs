//! Persist one destination's selection of a reviewed `team.json`.
//!
//! The trusted host retains the immutable files and supplies approvals scoped
//! to the destination, expected revision and exact file digest. A stored digest
//! identifies which file to retrieve. It cannot authorize a change.
//!
//! Readiness checks must be read-only and cover the entire team, including
//! destination policy, models, bindings and review support. They can lose a
//! race. Fence old builds and enforce live permissions separately. These
//! methods neither start a runtime nor change any grants.

use super::{PortableTeam, PortableTeamError};
use serde::{Deserialize, Serialize};
use toolkit_store::{
    AdmissionOutcome, AdmissionRequest, RecordData, StoreError, StoreKey, StoredRecord,
    ToolkitStore, Transition,
};
use uuid::Uuid;

/// SHA-256 over the original bytes, encoded as 64 lowercase hex digits.
/// Parse the independently reviewed value with [`ContentDigest::parse`].
pub use toolkit_package::ContentDigest;

const SCHEMA: &str = "portable-team-selection";

/// A point-in-time snapshot. Every change, including rollback, advances the
/// revision and gives the destination a new review generation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamSelection {
    pub revision: u64,
    /// Identifies this activation. Portable read-only teams keep proposals
    /// session-local. For hosts with durable decisions, also bind their review
    /// generation to the current principal, policy, session and bindings.
    pub generation: Uuid,
    pub active: ContentDigest,
    pub previous: Option<ContentDigest>,
}

#[derive(Debug, thiserror::Error)]
pub enum SelectionError {
    #[error("invalid destination realm or project")]
    InvalidScope,
    #[error("destination storage is unavailable or lacks durable revision checks")]
    Storage(#[source] StoreError),
    #[error("invalid stored team selection")]
    InvalidRecord,
    #[error("the destination selection changed or its revision does not match")]
    Conflict,
    #[error("the supplied team does not match the approved digest")]
    DigestMismatch,
    #[error("the approved team is already active")]
    AlreadyActive,
    #[error("the approved team is not the previous selection")]
    NotPrevious,
    #[error("the approved team is not the current selection")]
    NotCurrent,
    #[error(transparent)]
    Team(#[from] PortableTeamError),
    #[error("destination readiness was not confirmed for the entire team")]
    NotReady,
    #[error("selection write outcome is unknown, reconcile with the destination before retrying")]
    OutcomeUnknown,
}

impl SelectionError {
    fn write(error: StoreError) -> Self {
        match error {
            StoreError::Conflict | StoreError::AdmissionConflict | StoreError::AlreadyExists => {
                Self::Conflict
            }
            _ => Self::OutcomeUnknown,
        }
    }
}

/// One host-selected project and realm in a trusted durable store. Keep the
/// same store across restarts. If a write is interrupted or its outcome is
/// unknown, let outstanding writes settle and inspect [`Self::current`].
pub struct TeamSelector<'a> {
    store: &'a dyn ToolkitStore,
    key: StoreKey,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    destination: StoreKey,
    selection: TeamSelection,
}

enum Change {
    Activate(Option<u64>),
    Rollback(u64),
}

impl<'a> TeamSelector<'a> {
    pub fn new(
        store: &'a dyn ToolkitStore,
        realm: &str,
        project: &str,
    ) -> Result<Self, SelectionError> {
        let key = StoreKey {
            realm: realm.to_owned(),
            owner: SCHEMA.to_owned(),
            id: project.to_owned(),
        };
        key.validate().map_err(|_| SelectionError::InvalidScope)?;
        store
            .capabilities()
            .require_durable_contract()
            .map_err(SelectionError::Storage)?;
        Ok(Self { store, key })
    }

    fn encode(&self, selection: &TeamSelection) -> Result<RecordData, SelectionError> {
        let receipt = Receipt {
            destination: self.key.clone(),
            selection: selection.clone(),
        };
        Ok(RecordData {
            schema: SCHEMA.to_owned(),
            version: 1,
            body: serde_json::to_value(receipt).map_err(|_| SelectionError::InvalidRecord)?,
        })
    }

    fn decode(&self, record: StoredRecord) -> Result<TeamSelection, SelectionError> {
        let receipt: Receipt = serde_json::from_value(record.data.body.clone())
            .map_err(|_| SelectionError::InvalidRecord)?;
        let s = receipt.selection;
        if record.key != self.key
            || record.revision == 0
            || record.revision != s.revision
            || s.generation.is_nil()
            || (s.revision == 1) != s.previous.is_none()
            || s.previous.as_ref() == Some(&s.active)
            || record.data != self.encode(&s)?
            || record
                .data
                .digest()
                .map_err(|_| SelectionError::InvalidRecord)?
                != record.content_digest
        {
            return Err(SelectionError::InvalidRecord);
        }
        Ok(s)
    }

    /// Observe the selection without resolving any artifacts or permissions.
    pub async fn current(&self) -> Result<Option<TeamSelection>, SelectionError> {
        self.store
            .get(&self.key)
            .await
            .map_err(SelectionError::Storage)?
            .map(|record| self.decode(record))
            .transpose()
    }

    async fn validate(
        &self,
        approved: &ContentDigest,
        bytes: &[u8],
        ready: impl AsyncFnOnce(&PortableTeam) -> bool,
    ) -> Result<PortableTeam, SelectionError> {
        if &ContentDigest::of_bytes(bytes) != approved {
            return Err(SelectionError::DigestMismatch);
        }
        let team = PortableTeam::parse(&self.key.id, bytes)?;
        if !ready(&team).await {
            return Err(SelectionError::NotReady);
        }
        Ok(team)
    }

    /// Recheck the current file and destination on restart, retaining the
    /// generation only if the same selection is still current after validation.
    pub async fn recover(
        &self,
        expected_revision: u64,
        approved: &ContentDigest,
        bytes: &[u8],
        ready: impl AsyncFnOnce(&PortableTeam) -> bool,
    ) -> Result<(TeamSelection, PortableTeam), SelectionError> {
        let current = self.current().await?.ok_or(SelectionError::Conflict)?;
        if current.revision != expected_revision {
            return Err(SelectionError::Conflict);
        }
        if &current.active != approved {
            return Err(SelectionError::NotCurrent);
        }
        let team = self.validate(approved, bytes, ready).await?;
        if self.current().await?.as_ref() != Some(&current) {
            return Err(SelectionError::Conflict);
        }
        Ok((current, team))
    }

    /// Create only if absent with `None`, or replace exactly the revision
    /// reviewed by the host. Keep both files available until the next change.
    pub async fn activate(
        &self,
        expected_revision: Option<u64>,
        approved: &ContentDigest,
        bytes: &[u8],
        ready: impl AsyncFnOnce(&PortableTeam) -> bool,
    ) -> Result<TeamSelection, SelectionError> {
        self.change(Change::Activate(expected_revision), approved, bytes, ready)
            .await
    }

    /// Swap the current and previous files with fresh destination approval
    /// and readiness. No earlier review decisions are restored.
    pub async fn rollback(
        &self,
        expected_revision: u64,
        approved: &ContentDigest,
        bytes: &[u8],
        ready: impl AsyncFnOnce(&PortableTeam) -> bool,
    ) -> Result<TeamSelection, SelectionError> {
        self.change(Change::Rollback(expected_revision), approved, bytes, ready)
            .await
    }

    async fn change(
        &self,
        change: Change,
        approved: &ContentDigest,
        bytes: &[u8],
        ready: impl AsyncFnOnce(&PortableTeam) -> bool,
    ) -> Result<TeamSelection, SelectionError> {
        let prior = self.current().await?;
        let expected = match change {
            Change::Activate(revision) => revision,
            Change::Rollback(revision) => Some(revision),
        };
        if prior.as_ref().map(|s| s.revision) != expected {
            return Err(SelectionError::Conflict);
        }
        if let Some(s) = &prior {
            if matches!(change, Change::Rollback(_)) && s.previous.as_ref() != Some(approved) {
                return Err(SelectionError::NotPrevious);
            }
            if &s.active == approved {
                return Err(SelectionError::AlreadyActive);
            }
        }
        self.validate(approved, bytes, ready).await?;
        let next = TeamSelection {
            revision: expected
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(SelectionError::InvalidRecord)?,
            generation: Uuid::new_v4(),
            active: approved.clone(),
            previous: prior.as_ref().map(|s| s.active.clone()),
        };
        let data = self.encode(&next)?;
        let record = if let Some(s) = prior {
            self.store
                .compare_and_swap(Transition {
                    key: self.key.clone(),
                    expected_revision: s.revision,
                    expected_digest: Some(
                        self.encode(&s)?.digest().map_err(SelectionError::Storage)?,
                    ),
                    claim: None,
                    data,
                    events: vec![],
                    effects: vec![],
                })
                .await
                .map_err(SelectionError::write)?
        } else {
            let request = AdmissionRequest {
                key: self.key.clone(),
                admission_key: self.key.id.clone(),
                data,
                events: vec![],
                effects: vec![],
            };
            match self
                .store
                .admit(request)
                .await
                .map_err(SelectionError::write)?
            {
                AdmissionOutcome::Created(record) => record,
                AdmissionOutcome::Existing(_) => return Err(SelectionError::Conflict),
            }
        };
        if self.decode(record).ok().as_ref() != Some(&next) {
            return Err(SelectionError::OutcomeUnknown);
        }
        Ok(next)
    }
}
