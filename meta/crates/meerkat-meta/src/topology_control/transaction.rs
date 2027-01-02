//! Journal payloads contain the operation id, request fingerprint, authority
//! revisions and preimages. The generated machine decides their phase and
//! the next legal effect. No terminal receipt can be built from an
//! intermediate effect.
pub(super) use super::transaction_machine::TransactionEffect as Effect;
use super::transaction_machine::{
    TopologyTransactionMachineAuthority as Owner, TopologyTransactionMachineMutator,
    TopologyTransactionMachineState as State, TransactionInput as Input, TransactionPhase as Phase,
};
use super::{
    TopologyAction, TopologyControlError as Error, TopologyEndpoint, TopologyMutation,
    TopologyOperationStatus as Status,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EndpointBinding {
    pub(crate) member: String,
    /// Identity-first runtime id as read under the lifecycle authority.
    /// Classic members carry only their concrete roster key.
    pub(crate) incarnation: Option<String>,
}

/// Both bindings are returned together by the successful locked primitive.
/// A failed or interrupted call produces no proof for either endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PairReceipt {
    pub(crate) action: TopologyAction,
    // Logical names before alias resolution, followed by the roster
    // bindings actually used under both lifecycle authorities.
    pub(crate) first_target: TopologyEndpoint,
    pub(crate) second_target: TopologyEndpoint,
    pub(crate) first: EndpointBinding,
    pub(crate) second: EndpointBinding,
}

impl PairReceipt {
    pub(super) fn confirms(&self, operation: &TopologyMutation) -> bool {
        let valid = |end: &EndpointBinding| {
            !end.member.is_empty() && end.incarnation.as_deref().is_none_or(|id| !id.is_empty())
        };
        let edge = &operation.edge;
        self.action == operation.action
            && ((self.first_target == edge.a && self.second_target == edge.b)
                || (self.first_target == edge.b && self.second_target == edge.a))
            && valid(&self.first)
            && valid(&self.second)
    }

    pub(super) fn reconnect(mut removed: Self, restored: Self) -> Result<Self, Error> {
        if removed.action != TopologyAction::Disconnect
            || restored.action != TopologyAction::Connect
        {
            return Err(invalid_transition());
        }
        removed.action = TopologyAction::Connect;
        if removed != restored {
            return Err(Error::Actuator("a member changed during reconnect".into()));
        }
        removed.action = TopologyAction::Reconnect;
        Ok(removed)
    }
}

/// A local reconnect has two Core effects. Once the first succeeds, the
/// transaction owes the old connection even if the second fails. Retain
/// that observation across a change of member binding and its replan.
#[derive(Default)]
pub(crate) struct LocalReconnect {
    removed_connection: bool,
}

impl LocalReconnect {
    pub(crate) async fn run<E>(
        &mut self,
        connected: bool,
        any_half: bool,
        unwire: impl std::future::Future<Output = Result<(), E>>,
        wire: impl std::future::Future<Output = Result<(), E>>,
    ) -> Result<(), E> {
        if any_half {
            unwire.await?;
            self.removed_connection |= connected;
        }
        wire.await
    }

    /// Record a successful removal for the transaction's reverse-order
    /// undo. Return the connection observed before and after the attempt.
    pub(super) fn record_failure(
        self,
        edge: super::DesiredPeerEdge,
        before: bool,
        undo: &mut Vec<(super::DesiredPeerEdge, bool)>,
    ) -> (bool, bool) {
        if self.removed_connection {
            undo.push((edge, true));
            (true, false)
        } else {
            (before, before)
        }
    }
}

pub(super) enum Journal {
    Apply,
    Undo,
    Commit,
}

pub(super) struct Transaction(Owner);

pub(super) fn invalid_transition() -> Error {
    Error::Persistence("topology journal and actuator evidence disagree".to_owned())
}

pub(super) fn terminal(effect: Effect) -> Result<Status, Error> {
    match effect {
        Effect::ReportApplied => Ok(Status::Applied),
        Effect::ReportRollback => Ok(Status::RolledBack),
        Effect::NoChange => Ok(Status::Noop),
        _ => Err(invalid_transition()),
    }
}

impl Transaction {
    fn apply(&mut self, input: Input) -> Result<Effect, Error> {
        let [effect] = <[_; 1]>::try_from(
            self.0
                .apply(input)
                .map_err(|_| invalid_transition())?
                .into_effects(),
        )
        .map_err(|_| invalid_transition())?;
        Ok(effect)
    }

    pub(super) fn plan(paired: bool, changed: bool) -> Result<(Self, Effect), Error> {
        let mut owner = Self(Owner::new());
        let effect = owner.apply(Input::Plan { paired, changed })?;
        Ok((owner, effect))
    }

    pub(super) fn recovery(journal: Journal, paired: bool) -> Result<(Self, Effect), Error> {
        // The committed marker in a v1 coordinator journal was itself
        // written only after both endpoints succeeded. Recovery always
        // re-actuates it before reporting completion in this incarnation.
        let state = State {
            transaction_phase: match journal {
                Journal::Apply => Phase::Applying,
                Journal::Undo => Phase::RollingBack,
                Journal::Commit => Phase::Committed,
            },
            bilateral: paired,
            both_observed: matches!(journal, Journal::Commit),
        };
        let mut owner = Self(Owner::recover_from_state(state).map_err(|_| invalid_transition())?);
        let action = owner.apply(Input::Restart)?;
        Ok((owner, action))
    }

    pub(super) fn local_result(&mut self, ok: bool) -> Result<Effect, Error> {
        self.apply(Input::Actuated {
            left: ok,
            right: false,
        })
    }

    pub(super) fn pair_result(
        &mut self,
        expected: &[TopologyMutation],
        observations: &[PairReceipt],
    ) -> Result<Effect, Error> {
        let complete = !expected.is_empty()
            && observations.len() == expected.len()
            && observations
                .iter()
                .zip(expected)
                .all(|(proof, op)| proof.confirms(op));
        // A successful call provides both observations or neither. Partial
        // evidence never authorizes a global commit.
        self.apply(Input::Actuated {
            left: complete,
            right: complete,
        })
    }

    /// CommitBoth was persisted, including the ordered receipts and both
    /// authorities' intent changes. Only now may the result be reported.
    pub(super) fn journal_committed(&mut self) -> Result<Status, Error> {
        terminal(self.apply(Input::JournalCommitted)?)
    }

    /// Pair recovery uses the same bilateral primitive. A partial failure
    /// leaves the journal open regardless of how many edges succeeded.
    pub(super) fn reconciled(&mut self, complete: bool) -> Result<Effect, Error> {
        self.apply(Input::Reconciled {
            left: complete,
            right: complete,
        })
    }
}
