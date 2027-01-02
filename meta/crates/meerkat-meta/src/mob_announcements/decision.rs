//! Hydrate the generated owner from one versioned record. Payloads stay
//! outside the state space. Only the returned effect may move items, create
//! a successor, schedule handling or authorize a native call.
use super::batch_machine::{
    AnnouncementBatchMachineAuthority as Authority, AnnouncementBatchMachineMutator,
    AnnouncementBatchMachineState as State, BatchEffect as Effect, BatchInput as Input,
    BatchPhase as Phase,
};
use super::types::*;

/// Everything a store must commit for one observed batch event.
/// Perform native I/O only after the transaction succeeds.
#[derive(Debug)]
#[non_exhaustive]
pub struct Decision<'a> {
    pub next: BatchState,
    pub items: Obligations<'a>,
    pub gaps: GapDisposition,
    /// Start late observation at the commit time. This never reopens the batch.
    pub schedule_late_read: bool,
    pub after: AfterCommit,
}

/// What happens to gaps carried by the predecessor and items it never delivered.
#[derive(Debug, PartialEq, Eq)]
pub enum GapDisposition {
    /// No extra movement. A transfer carries its own gap and deferral lists.
    Unchanged,
    Carry,
    CarryAndReport(GapReason),
}

/// Apply to every outstanding item under this batch ID within the transaction.
#[derive(Debug)]
pub enum Obligations<'a> {
    Retain,
    Settle(Settlement),
    Release,
    Transfer(&'a SuccessorBatch),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Dispatch {
    Prepare,
    PrepareReplay,
    Cancel,
    Expire,
    Unverified,
    Quiet,
    Pause,
    NextRound,
}

fn malformed() -> AnnouncementStoreError {
    AnnouncementStoreError::Invalid("invalid batch evidence or generated disposition".into())
}

impl Batch {
    fn phase(&self) -> Phase {
        if self.needs_peer_recovery() {
            Phase::PeerSubmitting
        } else {
            self.state.phase(self.route == MemberRoute::Peer)
        }
    }

    pub(super) fn dispatch(&self, input: Input) -> Result<Dispatch> {
        Ok(
            match self
                .state
                .step(self.phase(), input)
                .ok_or_else(malformed)?
                .1
            {
                Effect::Prepare => Dispatch::Prepare,
                Effect::PrepareReplay => Dispatch::PrepareReplay,
                Effect::CancelDue => Dispatch::Cancel,
                Effect::ExpiryDue => Dispatch::Expire,
                Effect::UnverifiedDue => Dispatch::Unverified,
                Effect::WaitForQuiet => Dispatch::Quiet,
                Effect::Sleep => Dispatch::Pause,
                Effect::NextRound => Dispatch::NextRound,
                _ => return Err(malformed()),
            },
        )
    }

    /// The writer must recover from the full record. A state tag alone does
    /// not identify the authority that can rule out a native effect.
    /// All callbacks read inside this batch's writer transaction. Check
    /// the current route and source grants on the active row being counted.
    pub fn decide<'a>(
        &self,
        event: &'a BatchEvent,
        still_owed: impl FnOnce() -> Result<bool>,
        mut subscription: impl FnMut(&SubscriptionId) -> Result<Option<Subscription>>,
        mut permitted: impl FnMut(&Subscription, &BatchItem) -> Result<bool>,
    ) -> Result<Decision<'a>> {
        // Every submitted item must still have a registration that can
        // deliver it. A seal includes paused duplicates of an active row
        // so that resuming the duplicate never delivers the item twice.
        let peer_send = self.route == MemberRoute::Peer
            && matches!(
                event,
                BatchEvent::BeginSubmit(_) | BatchEvent::RetryNotCommitted(_)
            );
        let mut active = std::collections::BTreeMap::new();
        let mut items = std::collections::BTreeMap::new();
        if peer_send {
            for item in &self.items {
                let id = &item.subscription_id;
                let row = match active.entry(id) {
                    std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(match subscription(id)? {
                            Some(row)
                                if row.id == *id
                                    && row.member == self.member
                                    && matches!(
                                        super::registration::interest(&row)?,
                                        super::registration::Interest::Active
                                    ) =>
                            {
                                Some(row)
                            }
                            _ => None,
                        })
                    }
                };
                let covered = items.entry((&item.mob_id, item.sequence)).or_insert(false);
                if let Some(row) = row.as_ref() {
                    *covered |= permitted(row, item)?;
                }
            }
        }
        let covered = !items.is_empty() && items.values().all(|item| *item);
        let all_active = active.values().all(Option::is_some);
        self.state
            .decide_for(Some(self), event, still_owed, covered, all_active)
    }
}

impl BatchState {
    fn phase(&self, peer: bool) -> Phase {
        match self {
            Self::Sealed => Phase::Sealed,
            Self::Submitting { .. } if peer => Phase::PeerSubmitting,
            Self::Submitting { .. } => Phase::Submitting,
            Self::Committed { .. } => Phase::Committed,
            Self::Delivered { .. } => Phase::Delivered,
            Self::Refused { .. } => Phase::Refused,
            Self::Stranded { .. } => Phase::Stranded,
            Self::Cancelled => Phase::Cancelled,
            Self::Blocked { .. } => Phase::Blocked,
            Self::Expired => Phase::Expired,
            Self::ExpiredUnverified { .. } => Phase::Unverified,
            Self::CommittedUnconfirmed { .. } => Phase::Unconfirmed,
        }
    }

    fn step(&self, phase: Phase, input: Input) -> Option<(Phase, Effect)> {
        let mut owner = Authority::recover_from_state(State {
            batch_phase: phase,
            owes: BatchStateTag::UNSETTLED.contains(&self.tag()),
            // No transition accepts a stranded predecessor.
            successor_owes: false,
        })
        .ok()?;
        let [effect] = <[_; 1]>::try_from(owner.apply(input).ok()?.into_effects()).ok()?;
        Some((owner.state().batch_phase, effect))
    }

    pub(super) fn check_late(&self) -> Result<()> {
        match self.step(self.phase(false), Input::Late) {
            Some((phase, Effect::Note)) if phase == self.phase(false) => Ok(()),
            _ => Err(malformed()),
        }
    }

    /// Preview the local transition. Writers must use [`Batch::decide`].
    /// The callback asks whether any subscription still requires delivery.
    /// It is invoked only for a proposed transfer with matching evidence.
    pub fn decide<'a>(
        &self,
        event: &'a BatchEvent,
        still_owed: impl FnOnce() -> Result<bool>,
    ) -> Result<Decision<'a>> {
        self.decide_for(None, event, still_owed, false, false)
    }

    fn decide_for<'a>(
        &self,
        record: Option<&Batch>,
        event: &'a BatchEvent,
        still_owed: impl FnOnce() -> Result<bool>,
        covered: bool,
        all_active: bool,
    ) -> Result<Decision<'a>> {
        use BatchEvent as Event;
        use Obligations::{Release, Retain, Settle, Transfer};
        let observation = match event {
            Event::PendingConflict { receipt }
            | Event::NativeApplied { receipt, .. }
            | Event::NativeStranded { receipt, .. }
            | Event::NativeRefused {
                receipt: Some(receipt),
                ..
            } => Some(receipt),
            _ => None,
        };
        let (same_id, same_digest) = match (self, observation) {
            (Self::Committed { receipt }, Some(other)) => (
                receipt.delivery_id == other.delivery_id,
                receipt.submission_digest == other.submission_digest,
            ),
            _ => (false, false),
        };
        let peer = record.is_some_and(|batch| batch.route == MemberRoute::Peer);
        let recovered = record.map_or_else(|| self.phase(false), Batch::phase);
        let input = match event {
            Event::BeginSubmit(_) if peer => Input::BeginPeer { covered },
            Event::BeginSubmit(_) => Input::Begin,
            Event::ResumeEvidence if peer && matches!(self, Self::Sealed) => Input::ResumePeer,
            Event::ResumeEvidence => Input::Resume,
            Event::RetryNotCommitted(_) if peer && matches!(self, Self::Submitting { .. }) => {
                Input::ReplayPeer {
                    all_active,
                    covered,
                }
            }
            Event::RetryNotCommitted(_) => Input::Retry,
            Event::Cancel => Input::Cancel,
            Event::CancelNotCommitted => Input::CancelAbsent,
            Event::Release => Input::Release,
            Event::ReleaseNotCommitted => Input::ReleaseAbsent,
            Event::Expire => Input::Expire,
            Event::ExpireNotCommitted => Input::ExpireAbsent,
            Event::ExpireUnverified => Input::LostCommit,
            Event::ExpireUnconfirmed => Input::LostAdmission,
            Event::PeerSubmitRefused(refusal) => Input::RefusedPeer {
                sole_request: record.is_some_and(|batch| refusal.is_sole_request(batch)),
            },
            Event::SubmitRefused => Input::Reopen,
            Event::NativeCommitted { .. } => Input::Commit,
            Event::NativeApplied { .. } => Input::Admit {
                same_id,
                same_digest,
            },
            Event::PendingConflict { .. } => Input::PendingConflict {
                same_id,
                same_digest,
            },
            Event::NativeRefused {
                receipt: Some(_), ..
            } => Input::Refuse {
                same_id,
                same_digest,
            },
            Event::NativeRefused { receipt: None, .. } => Input::UnconfirmedRefusal { peer },
            Event::PeerMemberGone { request, .. } | Event::PeerSubmitBlocked { request, .. } => {
                Input::PeerRequestEnded {
                    sole_request: record.is_some_and(|batch| request.is_sole_request(batch)),
                    blocked: matches!(event, Event::PeerSubmitBlocked { .. }),
                }
            }
            Event::NativeStranded { successor, .. } => Input::Strand {
                same_id,
                same_digest,
                // A lost submission reply can make the stranding receipt
                // our first evidence. Only a prior commit requires a match.
                successor: successor.is_some()
                    && (matches!(self, Self::Submitting { .. }) || (same_id && same_digest))
                    && still_owed()?,
            },
            Event::Block { .. } => Input::Contradiction { peer },
        };
        let (phase, effect) = self.step(recovered, input).ok_or_else(|| {
            AnnouncementStoreError::IllegalTransition {
                from: self.tag(),
                event: event.tag(),
            }
        })?;
        use AfterCommit::{AuditAdmission, Observe, Submit};
        let (next, items, after) = match (&effect, event) {
            (Effect::BlockItems, _) => {
                let cause = match (event, self, observation) {
                    (Event::Block { cause } | Event::PeerSubmitBlocked { cause, .. }, ..) => {
                        cause.clone()
                    }
                    (_, Self::Committed { receipt }, Some(other)) => {
                        other_delivery_cause(receipt, other)
                    }
                    (_, Self::Committed { .. }, None) => "no receipt for a committed batch".into(),
                    _ => return Err(malformed()),
                };
                (
                    Self::Blocked { cause },
                    Settle(Settlement::Blocked),
                    Observe,
                )
            }
            (Effect::Submit, _) | (Effect::Watch, Event::ResumeEvidence) => {
                let attempt = match self {
                    Self::Submitting { attempt } => attempt.saturating_add(1),
                    _ => 1,
                };
                (
                    Self::Submitting { attempt },
                    Retain,
                    if effect == Effect::Submit {
                        Submit
                    } else {
                        Observe
                    },
                )
            }
            (Effect::Watch, Event::NativeCommitted { receipt }) => (
                Self::Committed {
                    receipt: receipt.clone(),
                },
                Retain,
                Observe,
            ),
            (
                Effect::Watch,
                Event::PeerSubmitRefused(_)
                | Event::PeerSubmitBlocked { .. }
                | Event::PeerMemberGone { .. }
                | Event::RetryNotCommitted(_),
            ) => (self.clone(), Retain, Observe),
            (Effect::Reopened, _) => (Self::Sealed, Retain, Observe),
            (Effect::CancelItems, _) => (Self::Cancelled, Settle(Settlement::Cancelled), Observe),
            (Effect::ReleaseItems, _) => (Self::Cancelled, Release, Observe),
            (Effect::ExpireItems, _) => (Self::Expired, Settle(Settlement::Expired), Observe),
            (Effect::MissingCommit, _) => (
                Self::ExpiredUnverified { late: None },
                Settle(Settlement::DeliveryNotConfirmed),
                Observe,
            ),
            (Effect::MissingAdmission, _) => {
                let Self::Committed { receipt } = self else {
                    return Err(malformed());
                };
                (
                    Self::CommittedUnconfirmed {
                        receipt: receipt.clone(),
                        late: None,
                    },
                    Settle(Settlement::AdmissionNotConfirmed),
                    Observe,
                )
            }
            (
                Effect::AdmitItems,
                Event::NativeApplied {
                    receipt,
                    session_id,
                    input_id,
                },
            ) => (
                Self::Delivered {
                    receipt: receipt.clone(),
                    session_id: session_id.clone(),
                    input_id: input_id.clone(),
                },
                Settle(Settlement::Delivered),
                AuditAdmission,
            ),
            (Effect::RefuseItems, Event::PeerMemberGone { reason, .. }) if peer => (
                Self::Refused {
                    receipt: None,
                    reason: reason.clone(),
                },
                Settle(Settlement::Refused),
                Observe,
            ),
            (Effect::RefuseItems, Event::NativeRefused { receipt, reason }) => (
                Self::Refused {
                    receipt: receipt.clone(),
                    reason: reason.clone(),
                },
                Settle(Settlement::Refused),
                Observe,
            ),
            (Effect::StrandItems, Event::NativeStranded { receipt, .. }) => (
                Self::Stranded {
                    receipt: receipt.clone(),
                },
                Settle(Settlement::Stranded),
                Observe,
            ),
            (
                Effect::Transfer,
                Event::NativeStranded {
                    receipt,
                    successor: Some(child),
                },
            ) => (
                Self::Stranded {
                    receipt: receipt.clone(),
                },
                Transfer(child),
                Observe,
            ),
            _ => return Err(malformed()),
        };
        if next.phase(peer) != phase {
            return Err(malformed());
        }
        use GapDisposition::{Carry, CarryAndReport, Unchanged};
        let (gaps, schedule_late_read) = match items {
            Settle(Settlement::Expired) => (CarryAndReport(GapReason::Expired), false),
            Settle(Settlement::DeliveryNotConfirmed) => {
                (CarryAndReport(GapReason::DeliveryNotConfirmed), true)
            }
            Settle(Settlement::AdmissionNotConfirmed) => {
                (CarryAndReport(GapReason::AdmissionNotConfirmed), true)
            }
            Settle(
                Settlement::Refused
                | Settlement::Stranded
                | Settlement::Cancelled
                | Settlement::Blocked,
            )
            | Release => (Carry, false),
            Settle(Settlement::Delivered) | Transfer(_) | Retain => (Unchanged, false),
        };
        Ok(Decision {
            next,
            items,
            gaps,
            schedule_late_read,
            after,
        })
    }
}
