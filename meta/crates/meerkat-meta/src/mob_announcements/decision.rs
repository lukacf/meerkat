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
    Cancel,
    Expire,
    Quiet,
    Pause,
    NextRound,
}

fn malformed() -> AnnouncementStoreError {
    AnnouncementStoreError::Invalid("invalid batch evidence or generated disposition".into())
}

impl BatchState {
    fn phase(&self) -> Phase {
        match self {
            Self::Sealed => Phase::Sealed,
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

    fn step(&self, input: Input) -> Option<(Phase, Effect)> {
        let mut owner = Authority::recover_from_state(State {
            batch_phase: self.phase(),
            owes: BatchStateTag::UNSETTLED.contains(&self.tag()),
            // No transition accepts a stranded predecessor.
            successor_owes: false,
        })
        .ok()?;
        let [effect] = <[_; 1]>::try_from(owner.apply(input).ok()?.into_effects()).ok()?;
        Some((owner.state().batch_phase, effect))
    }

    pub(super) fn check_late(&self) -> Result<()> {
        match self.step(Input::Late) {
            Some((phase, Effect::Note)) if phase == self.phase() => Ok(()),
            _ => Err(malformed()),
        }
    }

    pub(super) fn dispatch(&self, input: Input) -> Result<Dispatch> {
        Ok(match self.step(input).ok_or_else(malformed)?.1 {
            Effect::Prepare => Dispatch::Prepare,
            Effect::CancelDue => Dispatch::Cancel,
            Effect::ExpiryDue => Dispatch::Expire,
            Effect::WaitForQuiet => Dispatch::Quiet,
            Effect::Sleep => Dispatch::Pause,
            Effect::NextRound => Dispatch::NextRound,
            _ => return Err(malformed()),
        })
    }

    /// Decide under the store's writer fence after checking the exact version.
    /// The callback asks whether any subscription still requires delivery.
    /// It is invoked only for a proposed transfer with matching evidence.
    pub fn decide<'a>(
        &self,
        event: &'a BatchEvent,
        still_owed: impl FnOnce() -> Result<bool>,
    ) -> Result<Decision<'a>> {
        use BatchEvent as Event;
        use Obligations::{Release, Retain, Settle, Transfer};
        let observation = match event {
            Event::NativeApplied { receipt, .. }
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
        let input = match event {
            Event::BeginSubmit => Input::Begin,
            Event::ResumeEvidence => Input::Resume,
            Event::RetryNotCommitted => Input::Retry,
            Event::Cancel => Input::Cancel,
            Event::CancelNotCommitted => Input::CancelAbsent,
            Event::Release => Input::Release,
            Event::ReleaseNotCommitted => Input::ReleaseAbsent,
            Event::Expire => Input::Expire,
            Event::ExpireNotCommitted => Input::ExpireAbsent,
            Event::ExpireUnverified => Input::LostCommit,
            Event::ExpireUnconfirmed => Input::LostAdmission,
            Event::SubmitRefused => Input::Reopen,
            Event::NativeCommitted { .. } => Input::Commit,
            Event::NativeApplied { .. } => Input::Admit {
                same_id,
                same_digest,
            },
            Event::NativeRefused { .. } => Input::Refuse {
                same_id,
                same_digest,
            },
            Event::NativeStranded { successor, .. } => Input::Strand {
                same_id,
                same_digest,
                // A lost submission reply can make the stranding receipt
                // our first evidence. Only a prior commit requires a match.
                successor: successor.is_some()
                    && (matches!(self, Self::Submitting { .. }) || (same_id && same_digest))
                    && still_owed()?,
            },
            Event::Block { .. } => Input::Contradiction,
        };
        let (phase, effect) =
            self.step(input)
                .ok_or_else(|| AnnouncementStoreError::IllegalTransition {
                    from: self.tag(),
                    event: event.tag(),
                })?;
        use AfterCommit::{AuditAdmission, Observe, Submit};
        let (next, items, after) = match (&effect, event) {
            (Effect::BlockItems, _) => {
                let cause = match (event, self, observation) {
                    (Event::Block { cause }, ..) => cause.clone(),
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
        if next.phase() != phase {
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
            after,
            gaps,
            schedule_late_read,
        })
    }
}
