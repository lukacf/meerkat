//! The host's opt-in to the attention weighing ledger, as a typed value.
//!
//! A host states whether it opted in to the attention weighing ledger and
//! where it keeps the ledger's continuity witness. This module carries the
//! two statements, unjudged, to the places that receive them. A host puts
//! them on its service as one value ([`AttentionLedgerHost`],
//! [`WorkGraphService::with_attention_ledger_host`]); from there:
//!
//! - **Host start.** [`AttentionLedgerHost::to_host_start`] is what the
//!   host hands its store once in its start
//!   (`WorkGraphStore::attention_ledger_host_start`).
//! - **Turn start.** [`WorkGraphService::attention_ledger_opt_in`] reads the
//!   value back where a turn start is offered, and where a read says what
//!   the ledger would answer.
//!
//! Nothing here decides anything about a turn from the value: whether a
//! start may happen is `WorkAttentionLifecycleMachine`'s to say.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use crate::SqliteWorkGraphStore;
use crate::{AttentionLedgerHostStart, AttentionWitnessPlace, WorkGraphService};

/// Whether a host opted in to the attention weighing ledger.
///
/// A host fact: read once by the host and handed on as it was read. The
/// default is a host that stated nothing: opted out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AttentionLedgerOptIn {
    /// The host did not opt in.
    #[default]
    OptedOut,
    /// The host opted in.
    OptedIn,
}

impl AttentionLedgerOptIn {
    /// The host's statement as the raw fact the machine takes: `true` when
    /// the host opted in. For the one place a turn-start offer is built,
    /// where the value goes into the offer as it is. It is not a verdict:
    /// whether a start may happen is the machine's to say, from this fact
    /// among others.
    pub const fn is_opted_in(self) -> bool {
        matches!(self, Self::OptedIn)
    }
}

/// What a host states about the attention weighing ledger: what the host
/// puts on its [`WorkGraphService`].
///
/// [`Default`] is a host that stated nothing: opted out, no witness place.
/// [`AttentionLedgerHost::new`] is a host that read its opt-in; a host that
/// named a directory for the continuity witness adds its place with
/// [`AttentionLedgerHost::with_continuity_witness_place`]. The value holds
/// no store: the host start step goes to the store the service was built
/// over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttentionLedgerHost {
    opt_in: AttentionLedgerOptIn,
    witness_place: Option<AttentionWitnessPlace>,
}

impl AttentionLedgerHost {
    /// The host that read `opt_in` from its configuration.
    pub fn new(opt_in: AttentionLedgerOptIn) -> Self {
        Self {
            opt_in,
            witness_place: None,
        }
    }

    /// [`Self::new`], for a host that names the durable store it opened.
    /// The store is not kept: the host start step goes to the store the
    /// service was built over, which must be this one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn of_sqlite_store(
        _store: Arc<SqliteWorkGraphStore>,
        opt_in: AttentionLedgerOptIn,
    ) -> Self {
        Self::new(opt_in)
    }

    /// Add where the host keeps the continuity witness of its store's
    /// ledger, as the host read it. `None` is a host that named no
    /// directory.
    #[must_use]
    pub fn with_continuity_witness_place(mut self, place: Option<AttentionWitnessPlace>) -> Self {
        self.witness_place = place;
        self
    }

    /// The host's opt-in, as it was read.
    pub fn opt_in(&self) -> AttentionLedgerOptIn {
        self.opt_in
    }

    /// Where the host keeps the continuity witness, when it named a
    /// directory.
    pub fn continuity_witness_place(&self) -> Option<&AttentionWitnessPlace> {
        self.witness_place.as_ref()
    }

    /// What this host hands its store in its start: the opt-in as the raw
    /// fact, and the witness place.
    pub fn to_host_start(&self) -> AttentionLedgerHostStart {
        AttentionLedgerHostStart {
            opted_in: self.opt_in.is_opted_in(),
            witness_place: self.witness_place.clone(),
        }
    }
}

impl WorkGraphService {
    /// Put what the host states about the attention weighing ledger on this
    /// service. A service holds the default (opted out, no witness place)
    /// until its host says otherwise. A rescoped copy of this service (see
    /// `meerkat_mob::mob_scoped_workgraph_service`) should carry the value
    /// along with [`Self::attention_ledger_host`].
    #[must_use]
    pub fn with_attention_ledger_host(mut self, host: AttentionLedgerHost) -> Self {
        self.attention_ledger_host = host;
        self
    }

    /// What the host put on this service with
    /// [`Self::with_attention_ledger_host`].
    pub fn attention_ledger_host(&self) -> &AttentionLedgerHost {
        &self.attention_ledger_host
    }

    /// TURN-START SEAM. The host's opt-in to the attention weighing ledger
    /// as the host put it on this service: what the place that offers a
    /// turn start reads and hands on, and what the goal attention status
    /// read hands the store's read.
    pub fn attention_ledger_opt_in(&self) -> AttentionLedgerOptIn {
        self.attention_ledger_host.opt_in
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use crate::{MemoryWorkGraphStore, WorkNamespace};

    #[test]
    fn a_service_holds_what_its_host_stated_and_its_copies_carry_it() {
        let silent = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::default()));
        assert_eq!(
            silent.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
        assert!(!silent.attention_ledger_opt_in().is_opted_in());
        assert_eq!(
            silent.attention_ledger_host(),
            &AttentionLedgerHost::default()
        );
        assert_eq!(
            silent.attention_ledger_host().to_host_start(),
            AttentionLedgerHostStart::default()
        );

        let place = AttentionWitnessPlace {
            state_root: PathBuf::from("/state"),
            directory: PathBuf::from("/witness"),
            store_label: "workgraph".to_string(),
        };
        let stated = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::default()),
            "realm",
            WorkNamespace::default(),
        )
        .with_attention_ledger_host(
            AttentionLedgerHost::new(AttentionLedgerOptIn::OptedIn)
                .with_continuity_witness_place(Some(place.clone())),
        );
        let copy = stated.clone();
        for service in [&stated, &copy] {
            assert!(service.attention_ledger_opt_in().is_opted_in());
            assert_eq!(
                service.attention_ledger_host().opt_in(),
                AttentionLedgerOptIn::OptedIn
            );
            assert_eq!(
                service.attention_ledger_host().continuity_witness_place(),
                Some(&place)
            );
            assert_eq!(
                service.attention_ledger_host().to_host_start(),
                AttentionLedgerHostStart {
                    opted_in: true,
                    witness_place: Some(place.clone()),
                }
            );
        }
    }
}
