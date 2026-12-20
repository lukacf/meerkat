//! What became of a delivered batch's turn. Admission says nothing about
//! what the member's agent did with the input; the input's own terminal
//! receipt does, and its terminal outcome and abandon reason when it has no
//! receipt. Meta reads them and never decides them: a batch's handling
//! moves only on that native evidence, from pending to one final state, and
//! an operator's remedy changes only what the batch still holds.

use serde::{Deserialize, Serialize};

use super::types::{AnnouncementStoreError, Result};

/// The most automatic redeliveries of one owed item. Past them, an item
/// whose turn ends unhandled again is held for an operator.
pub const MAX_REDELIVERIES: u32 = 2;

/// How many inputs a superseded or coalesced input is followed through to
/// the input that absorbed it.
pub(crate) const MAX_FOLLOW: u64 = 4;

/// A delivered batch's handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HandlingState {
    /// The turn has not ended yet, its receipt waits on a callback, or the
    /// input could not be read yet.
    Pending,
    /// The receipt says the turn completed.
    Handled,
    /// The input was consumed and no receipt says how: a failed run never
    /// passes for a handled one.
    HandledUnverified,
    /// The turn ended before completing: the receipt, or the abandon reason
    /// when there is none, says why.
    Unhandled,
    /// What became of the turn can no longer be learned in time, or the
    /// evidence names a case this Meta does not know.
    Unknown,
}

impl HandlingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Handled => "handled",
            Self::HandledUnverified => "handled_unverified",
            Self::Unhandled => "unhandled",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            "pending" => Self::Pending,
            "handled" => Self::Handled,
            "handled_unverified" => Self::HandledUnverified,
            "unhandled" => Self::Unhandled,
            "unknown" => Self::Unknown,
            other => {
                return Err(AnnouncementStoreError::Storage(format!(
                    "unknown handling state {other}"
                )));
            }
        })
    }

    /// Whether no later read moves it.
    pub fn is_final(self) -> bool {
        self != Self::Pending
    }
}

impl std::fmt::Display for HandlingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A delivered batch's handling as Meta read it, and what it did about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BatchHandling {
    pub state: HandlingState,
    /// Why the turn did not complete: the receipt's completion type, or
    /// the abandon reason when there is no receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Items of the batch owed again, with a notice, for the member's next
    /// batch.
    #[serde(default)]
    pub redelivered: u32,
    /// Items of the batch held now for an operator.
    #[serde(default)]
    pub held: u32,
    /// Held items an operator settled as handled.
    #[serde(default)]
    pub dismissed: u32,
    /// When it was last read, or decided.
    pub read_at_ms: u64,
}

impl BatchHandling {
    /// The handling of a batch just admitted: nothing read yet.
    pub(crate) fn pending(now_ms: u64) -> Self {
        Self {
            state: HandlingState::Pending,
            cause: None,
            redelivered: 0,
            held: 0,
            dismissed: 0,
            read_at_ms: now_ms,
        }
    }

    /// Whether an operator's remedy applies: an unhandled batch that holds
    /// items.
    pub(crate) fn holds_items(&self) -> bool {
        self.state == HandlingState::Unhandled && self.held > 0
    }
}

/// What a handling read records for a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "read", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HandlingRead {
    /// Not final yet, or not readable now: read again then.
    Again {
        next_read_at_ms: u64,
    },
    Handled,
    HandledUnverified,
    /// The turn ended before completing. `held`: a cause a replay could
    /// mislead on (a reset, an interrupted tool process, a refused resume),
    /// kept for an operator whatever the policy says.
    Unhandled {
        cause: String,
        held: bool,
    },
    Unknown,
}

mod machine;
mod reading;

use super::sources::UnhandledPolicy;
use machine::{
    AnnouncementHandlingMachineAuthority as Authority, AnnouncementHandlingMachineMutator,
    AnnouncementHandlingMachineState as State, HandlingEffect as Effect, HandlingInput as Input,
    HandlingPhase as Phase,
};
use meerkat_core::lifecycle::InputId;
pub use reading::InputReading;

fn malformed() -> AnnouncementStoreError {
    AnnouncementStoreError::Invalid(
        "inconsistent announcement handling evidence or disposition".into(),
    )
}

fn handling_step(owner: &mut Authority, input: Input) -> Result<Effect> {
    let [effect] = <[_; 1]>::try_from(owner.apply(input).map_err(|_| malformed())?.into_effects())
        .map_err(|_| malformed())?;
    Ok(effect)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Probe {
    Follow(InputId),
    Record(HandlingRead),
}

/// Keep the same owner across all the native reads for one proposal.
/// The observation supplies evidence. Only the owner can issue another lookup.
pub(super) struct HandlingProbe {
    owner: Authority,
    expired: bool,
    next_read_at_ms: u64,
}

impl HandlingProbe {
    pub(super) fn begin(peer: bool, expired: bool, next_read_at_ms: u64) -> Result<Self> {
        let mut owner = Authority::new();
        if handling_step(
            &mut owner,
            Input::BeginProbe {
                peer,
                limit: MAX_FOLLOW,
            },
        )? != Effect::Read
        {
            return Err(malformed());
        }
        Ok(Self {
            owner,
            expired,
            next_read_at_ms,
        })
    }

    pub(super) fn observe(&mut self, reading: &InputReading) -> Result<Probe> {
        let (evidence, cause) = reading.evidence();
        let effect = match handling_step(&mut self.owner, evidence)? {
            Effect::Wait => handling_step(
                &mut self.owner,
                Input::Recheck {
                    expired: self.expired,
                },
            )?,
            effect => effect,
        };
        Ok(Probe::Record(match effect {
            Effect::Follow => {
                return Ok(Probe::Follow(
                    reading.absorber().ok_or_else(malformed)?.clone(),
                ));
            }
            Effect::Repeat => HandlingRead::Again {
                next_read_at_ms: self.next_read_at_ms,
            },
            Effect::Confirmed => HandlingRead::Handled,
            Effect::Unverified => HandlingRead::HandledUnverified,
            Effect::Opaque => HandlingRead::Unknown,
            Effect::Failed | Effect::HeldFailure => HandlingRead::Unhandled {
                cause: cause.ok_or_else(malformed)?.to_owned(),
                held: effect == Effect::HeldFailure,
            },
            _ => return Err(malformed()),
        }))
    }
}

/// The durable update and index change must be committed together.
pub struct HandlingDecision {
    pub record: BatchHandling,
    pub next_read_at_ms: Option<u64>,
}

/// Facts read in the settlement transaction for one delivered item.
#[non_exhaustive]
pub enum ItemEvidence {
    NoLongerOwed,
    NotRetained,
    Retained {
        policy: UnhandledPolicy,
        redeliveries: u32,
    },
}

/// The only permitted movement for this item. A store that cannot
/// realize the decision must roll back the settlement transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ItemDisposition {
    Leave,
    RecordGap,
    Hold,
    Requeue,
}

/// A capability local to this settlement transaction. There is no constructor
/// for a previously committed failure.
pub struct OutstandingItems<'a> {
    owner: &'a mut Authority,
}

impl OutstandingItems<'_> {
    pub fn decide(&mut self, evidence: ItemEvidence) -> Result<ItemDisposition> {
        let input = match evidence {
            ItemEvidence::NoLongerOwed => Input::Gone,
            ItemEvidence::NotRetained => Input::NotRetained,
            ItemEvidence::Retained {
                policy,
                redeliveries,
            } => match policy {
                UnhandledPolicy::Report => Input::Report,
                UnhandledPolicy::Hold => Input::Hold,
                UnhandledPolicy::Redeliver => Input::Redeliver {
                    count: u64::from(redeliveries),
                    limit: u64::from(MAX_REDELIVERIES),
                },
            },
        };
        match handling_step(self.owner, input)? {
            Effect::Skip => Ok(ItemDisposition::Leave),
            Effect::Gap => Ok(ItemDisposition::RecordGap),
            Effect::HoldItem => Ok(ItemDisposition::Hold),
            Effect::Requeue => Ok(ItemDisposition::Requeue),
            _ => Err(malformed()),
        }
    }
}

impl HandlingState {
    fn phase(self) -> Phase {
        match self {
            Self::Pending => Phase::Pending,
            Self::Handled => Phase::Handled,
            Self::HandledUnverified => Phase::Unverified,
            Self::Unhandled => Phase::Unhandled,
            Self::Unknown => Phase::Unknown,
        }
    }
}

impl BatchHandling {
    /// Apply a generated read at the current durable revision in the same
    /// transaction as the item movements. A duplicate returns None. Only
    /// Finish after a successful callback can publish an unhandled result.
    pub fn decide(
        &self,
        read: &HandlingRead,
        now_ms: u64,
        items: impl FnOnce(&str, OutstandingItems<'_>) -> Result<(u32, u32)>,
    ) -> Result<Option<HandlingDecision>> {
        let mut owner = Authority::recover_from_state(State {
            lifecycle_phase: self.state.phase(),
            held_cause: false,
            remaining: 0,
        })
        .map_err(|_| malformed())?;
        match handling_step(&mut owner, Input::BeginCommit)? {
            Effect::Unchanged => return Ok(None),
            Effect::Accept => {}
            _ => return Err(malformed()),
        }
        let input = match read {
            HandlingRead::Again { .. } => Input::Again,
            HandlingRead::Handled => Input::RecordHandled,
            HandlingRead::HandledUnverified => Input::RecordUnverified,
            HandlingRead::Unhandled { held, .. } => Input::RecordFailure { held: *held },
            HandlingRead::Unknown => Input::RecordUnknown,
        };
        let mut record = self.clone();
        let mut next_read_at_ms = None;
        record.read_at_ms = now_ms;
        match (handling_step(&mut owner, input)?, read) {
            (
                Effect::Schedule,
                HandlingRead::Again {
                    next_read_at_ms: at,
                },
            ) => next_read_at_ms = Some(*at),
            (Effect::InspectItems, HandlingRead::Unhandled { cause, .. }) => {
                let (redelivered, held) = items(cause, OutstandingItems { owner: &mut owner })?;
                if handling_step(&mut owner, Input::Finish)? != Effect::Save {
                    return Err(malformed());
                }
                record.cause = Some(cause.clone());
                record.redelivered = redelivered;
                record.held = held;
            }
            (Effect::Save, _) => {}
            _ => return Err(malformed()),
        }
        record.state = match owner.state().lifecycle_phase {
            Phase::Pending => HandlingState::Pending,
            Phase::Handled => HandlingState::Handled,
            Phase::Unverified => HandlingState::HandledUnverified,
            Phase::Unhandled => HandlingState::Unhandled,
            Phase::Unknown => HandlingState::Unknown,
            _ => return Err(malformed()),
        };
        Ok(Some(HandlingDecision {
            record,
            next_read_at_ms,
        }))
    }
}

/// Display labels for the durable record. These never choose a retry.
pub(crate) fn ended(cause: &str) -> &'static str {
    match cause {
        "abandoned_with_error" => "with an error",
        "abandoned" => "abandoned",
        "cancelled" => "cancelled",
        "runtime_terminated" => "when its runtime stopped",
        "completed_with_finalization_failure" => "with a failure to finish",
        "retired" => "when its member retired",
        "destroyed" => "when its member was destroyed",
        "stopped" => "stopped",
        "never_executed" => "without running",
        "max_attempts_exhausted" => "after its last attempt",
        "reset" => "in a reset",
        "tool_process_interrupted" => "with a tool process interrupted",
        "requeue_expired" => "when a stop kept it past its requeue max age",
        "resume_refused" => "when its resume after a restart was refused",
        "resumed_run_failed" => "when its resumed run failed",
        "outcome_unknown" => "with an outcome a recovery could not confirm",
        _ => "early",
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[expect(
        clippy::panic,
        reason = "An extra lookup fails this single-read test fixture"
    )]
    fn classify(wire: &Value) -> HandlingRead {
        let Probe::Record(read) = HandlingProbe::begin(false, false, 42)
            .unwrap()
            .observe(&InputReading::from_peer(wire.clone()))
            .unwrap()
        else {
            panic!("unexpected lookup")
        };
        read
    }

    fn reading(phase: &str, outcome: Value, completion: Value) -> Value {
        json!({ "phase": phase, "terminal_outcome": outcome, "completion": completion })
    }

    /// The receipt decides first; the outcome and the abandon reason only
    /// without one; a superseded or coalesced input follows its absorber;
    /// a read that did not answer is read again.
    #[test]
    fn a_reading_is_classified_by_its_receipt_first() {
        let consumed = json!({ "outcome_type": "consumed" });
        assert_eq!(
            classify(&reading("consumed", consumed.clone(), json!("completed"))),
            HandlingRead::Handled
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                consumed.clone(),
                json!("abandoned_with_error")
            )),
            HandlingRead::Unhandled {
                cause: "abandoned_with_error".into(),
                held: false
            }
        );
        assert_eq!(
            classify(&reading("consumed", consumed.clone(), Value::Null)),
            HandlingRead::HandledUnverified
        );
        assert_eq!(
            classify(&reading("queued", Value::Null, Value::Null)),
            HandlingRead::Again {
                next_read_at_ms: 42
            }
        );
        assert_eq!(
            classify(&reading(
                "abandoned",
                json!({ "outcome_type": "abandoned", "reason": "reset" }),
                Value::Null
            )),
            HandlingRead::Unhandled {
                cause: "reset".into(),
                held: true
            }
        );
        assert_eq!(
            classify(&reading(
                "abandoned",
                json!({ "outcome_type": "abandoned",
                        "reason": { "max_attempts_exhausted": { "attempts": 3 } } }),
                Value::Null
            )),
            HandlingRead::Unhandled {
                cause: "max_attempts_exhausted".into(),
                held: false
            }
        );
        let absorbed = reading(
            "superseded",
            json!({"outcome_type":"superseded","superseded_by":"00000000-0000-0000-0000-000000000002"}),
            Value::Null,
        );
        let typed = InputReading::from_peer(absorbed);
        let mut local = HandlingProbe::begin(false, false, 42).unwrap();
        for _ in 0..MAX_FOLLOW {
            assert_eq!(
                local.observe(&typed).unwrap(),
                Probe::Follow(InputId(uuid::Uuid::from_u128(2)))
            );
        }
        assert_eq!(
            local.observe(&typed).unwrap(),
            Probe::Record(HandlingRead::Unknown)
        );
        assert!(local.observe(&typed).is_err());
        let mut peer = HandlingProbe::begin(true, false, 42).unwrap();
        assert_eq!(
            peer.observe(&typed).unwrap(),
            Probe::Record(HandlingRead::Unknown)
        );
        assert_eq!(
            classify(&reading(
                "superseded",
                json!({"outcome_type":"superseded","superseded_by":"not-an-input"}),
                Value::Null
            )),
            HandlingRead::Unknown
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                consumed.clone(),
                json!({ "unavailable": "the receipt store is busy" })
            )),
            HandlingRead::Again {
                next_read_at_ms: 42
            }
        );
        assert_eq!(
            classify(&json!({ "unavailable": "no runtime" })),
            HandlingRead::Again {
                next_read_at_ms: 42
            }
        );
        assert_eq!(
            classify(&reading("consumed", consumed, json!("a_new_kind"))),
            HandlingRead::Unknown
        );
    }

    /// A turn a graceful stop kept for the next start that never finished
    /// is unhandled: one kept past the stop's requeue max age is owed again,
    /// and one settled instead of resumed is held for an operator.
    #[test]
    fn a_kept_turn_that_never_finished_is_unhandled() {
        let abandoned = |reason: &str| json!({ "outcome_type": "abandoned", "reason": reason });
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("requeue_expired"),
                Value::Null
            )),
            HandlingRead::Unhandled {
                cause: "requeue_expired".into(),
                held: false
            }
        );
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("resume_refused"),
                Value::Null
            )),
            HandlingRead::Unhandled {
                cause: "resume_refused".into(),
                held: true
            }
        );
        assert_ne!(
            ended("requeue_expired"),
            ended("a cause this Meta does not know")
        );
        assert_ne!(
            ended("resume_refused"),
            ended("a cause this Meta does not know")
        );
    }

    /// A receipt whose outcome a recovery could not confirm is held for an
    /// operator, as a refused resume is: it is neither handled nor
    /// redelivered.
    #[test]
    fn an_unknown_outcome_is_held_for_an_operator() {
        let consumed = json!({ "outcome_type": "consumed" });
        assert_eq!(
            classify(&reading("consumed", consumed, json!("outcome_unknown"))),
            HandlingRead::Unhandled {
                cause: "outcome_unknown".into(),
                held: true
            }
        );
        assert_ne!(
            ended("outcome_unknown"),
            ended("a cause this Meta does not know")
        );
    }

    /// The five receipts that say a turn ended before completing.
    const FAILURE_RECEIPTS: [&str; 5] = [
        "abandoned_with_error",
        "abandoned",
        "cancelled",
        "runtime_terminated",
        "completed_with_finalization_failure",
    ];

    /// An input abandoned for `reason`.
    fn abandoned(reason: &str) -> Value {
        json!({ "outcome_type": "abandoned", "reason": reason })
    }

    /// An input whose run failed when it was resumed carries the reason
    /// `resumed_run_failed`, and its run's failure receipt stays. Such an
    /// item is held for an operator with the receipt present: the receipt
    /// still says how the turn ended, and the reason says the turn may have
    /// run, so a replay could mislead.
    #[test]
    fn a_failed_resumed_run_is_held_with_its_receipt_present() {
        for receipt in FAILURE_RECEIPTS {
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    abandoned("resumed_run_failed"),
                    json!(receipt)
                )),
                HandlingRead::Unhandled {
                    cause: receipt.into(),
                    held: true
                },
                "{receipt}"
            );
        }
    }

    /// The control beside it: a failure receipt without that reason reads as
    /// it always did, owed again unless a policy holds it. That is so for an
    /// input its run consumed and for an input abandoned for any reason the
    /// runtime's enum has today: none of them changes its meaning.
    #[test]
    fn an_ordinary_failed_receipt_is_owed_again_as_before() {
        let consumed = json!({ "outcome_type": "consumed" });
        // Every abandon reason of the runtime's enum, as it serializes: a
        // unit reason is its name, a reason with fields its one key.
        let known_reasons = [
            json!("retired"),
            json!("reset"),
            json!("stopped"),
            json!("destroyed"),
            json!("cancelled"),
            json!({ "max_attempts_exhausted": { "attempts": 3 } }),
            json!("never_executed"),
            json!("tool_process_interrupted"),
            json!("requeue_expired"),
            json!("resume_refused"),
        ];
        for receipt in FAILURE_RECEIPTS {
            assert_eq!(
                classify(&reading("consumed", consumed.clone(), json!(receipt))),
                HandlingRead::Unhandled {
                    cause: receipt.into(),
                    held: false
                },
                "consumed, {receipt}"
            );
            for reason in &known_reasons {
                assert_eq!(
                    classify(&reading(
                        "abandoned",
                        json!({ "outcome_type": "abandoned", "reason": reason }),
                        json!(receipt)
                    )),
                    HandlingRead::Unhandled {
                        cause: receipt.into(),
                        held: false
                    },
                    "{reason}, {receipt}"
                );
            }
        }
    }

    /// Without a receipt the reason alone decides, as for every abandon
    /// reason: held, and named by the reason.
    #[test]
    fn a_failed_resumed_run_without_a_receipt_is_held_by_its_reason() {
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("resumed_run_failed"),
                Value::Null
            )),
            HandlingRead::Unhandled {
                cause: "resumed_run_failed".into(),
                held: true
            }
        );
    }

    /// The notice of an operator's redelivery names a turn that ended for
    /// this cause in words of its own, not as a cause this Meta does not
    /// know.
    #[test]
    fn a_failed_resumed_run_has_notice_words_of_its_own() {
        assert_ne!(
            ended("resumed_run_failed"),
            ended("a cause this Meta does not know")
        );
    }

    /// A receipt that says the turn completed beside a reason that says its
    /// resumed run failed: the two contradict each other, and the reading
    /// is unknown. It never passes for handled and is never owed again.
    #[test]
    fn a_completed_receipt_beside_a_failed_resumed_run_is_unknown() {
        for receipt in ["completed", "completed_without_result"] {
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    abandoned("resumed_run_failed"),
                    json!(receipt)
                )),
                HandlingRead::Unknown,
                "{receipt}"
            );
        }
    }

    /// An abandon reason this Meta does not know is read closed, beside a
    /// failure receipt and without one: unknown, which is final, owes
    /// nothing again and never passes for handled. The known reasons are
    /// the runtime's enum and `resumed_run_failed`.
    #[test]
    fn an_abandon_reason_this_meta_does_not_know_beside_a_failure_receipt_is_unknown() {
        for receipt in FAILURE_RECEIPTS {
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    abandoned("a_reason_of_a_later_runtime"),
                    json!(receipt)
                )),
                HandlingRead::Unknown,
                "{receipt}"
            );
        }
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("a_reason_of_a_later_runtime"),
                Value::Null
            )),
            HandlingRead::Unknown
        );
    }

    /// A reason this Meta does not know is a typed fact it does not have,
    /// so the reading is unknown beside a receipt that says the turn
    /// completed, as it is beside one that says the turn failed. A receipt
    /// that still waits on a callback is not final, and is read again.
    #[test]
    fn an_abandon_reason_this_meta_does_not_know_beside_a_completed_receipt_is_unknown() {
        for receipt in ["completed", "completed_without_result"] {
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    abandoned("a_reason_of_a_later_runtime"),
                    json!(receipt)
                )),
                HandlingRead::Unknown,
                "{receipt}"
            );
        }
        for receipt in ["callback_pending", "callback_batch_pending"] {
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    abandoned("a_reason_of_a_later_runtime"),
                    json!(receipt)
                )),
                HandlingRead::Again {
                    next_read_at_ms: 42
                },
                "{receipt}"
            );
        }
        // An abandon with no reason to read is a reason this Meta does not
        // know.
        assert_eq!(
            classify(&reading(
                "abandoned",
                json!({ "outcome_type": "abandoned" }),
                json!("completed")
            )),
            HandlingRead::Unknown
        );
    }

    /// A receipt that says the run's outcome is unknown holds its item
    /// whatever the abandon reason beside it, a reason this Meta does not
    /// know included: the hold comes from the receipt's own fact.
    #[test]
    fn an_unknown_outcome_is_held_beside_an_abandon_reason_this_meta_does_not_know() {
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("a_reason_of_a_later_runtime"),
                json!("outcome_unknown")
            )),
            HandlingRead::Unhandled {
                cause: "outcome_unknown".into(),
                held: true
            }
        );
    }

    /// The control beside it: every abandon reason the runtime's enum has
    /// today reads by its receipt as it always did, beside a receipt that
    /// says the turn completed and beside one whose outcome a recovery
    /// could not confirm.
    #[test]
    fn a_final_receipt_beside_a_known_abandon_reason_reads_as_before() {
        let known_reasons = [
            json!("retired"),
            json!("reset"),
            json!("stopped"),
            json!("destroyed"),
            json!("cancelled"),
            json!({ "max_attempts_exhausted": { "attempts": 3 } }),
            json!("never_executed"),
            json!("tool_process_interrupted"),
            json!("requeue_expired"),
            json!("resume_refused"),
        ];
        for reason in &known_reasons {
            let outcome = json!({ "outcome_type": "abandoned", "reason": reason });
            for receipt in ["completed", "completed_without_result"] {
                assert_eq!(
                    classify(&reading("abandoned", outcome.clone(), json!(receipt))),
                    HandlingRead::Handled,
                    "{reason}, {receipt}"
                );
            }
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    outcome.clone(),
                    json!("outcome_unknown")
                )),
                HandlingRead::Unhandled {
                    cause: "outcome_unknown".into(),
                    held: true
                },
                "{reason}, outcome_unknown"
            );
        }
    }

    /// An outcome type this Meta does not know is a typed fact it cannot
    /// classify, as an abandon reason it does not know is: no receipt that
    /// says how the turn ended is read beside it, and without a receipt the
    /// reading is unknown too. A receipt that says the run's outcome is
    /// unknown still holds the item, and a receipt that waits on a callback
    /// is read again.
    #[test]
    fn an_outcome_type_this_meta_does_not_know_is_unknown_beside_a_receipt() {
        let outcome = json!({ "outcome_type": "an_outcome_of_a_later_runtime" });
        for receipt in ["completed", "completed_without_result"] {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!(receipt))),
                HandlingRead::Unknown,
                "{receipt}"
            );
        }
        for receipt in FAILURE_RECEIPTS {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!(receipt))),
                HandlingRead::Unknown,
                "{receipt}"
            );
        }
        assert_eq!(
            classify(&reading("consumed", outcome.clone(), Value::Null)),
            HandlingRead::Unknown,
            "without a receipt"
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                outcome.clone(),
                json!("outcome_unknown")
            )),
            HandlingRead::Unhandled {
                cause: "outcome_unknown".into(),
                held: true
            }
        );
        for receipt in ["callback_pending", "callback_batch_pending"] {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!(receipt))),
                HandlingRead::Again {
                    next_read_at_ms: 42
                },
                "{receipt}"
            );
        }
    }

    /// The control beside it: the outcome types the runtime has today
    /// beside a receipt read by that receipt, as before. (An abandoned
    /// outcome reads with its reason: the rows above.)
    #[test]
    fn a_receipt_beside_a_known_outcome_type_reads_as_before() {
        let known = [
            json!({ "outcome_type": "consumed" }),
            json!({ "outcome_type": "superseded", "superseded_by": "00000000-0000-0000-0000-000000000002" }),
            json!({ "outcome_type": "coalesced", "aggregate_id": "00000000-0000-0000-0000-000000000002" }),
        ];
        for outcome in &known {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!("completed"))),
                HandlingRead::Handled,
                "{outcome}"
            );
            assert_eq!(
                classify(&reading(
                    "consumed",
                    outcome.clone(),
                    json!("abandoned_with_error")
                )),
                HandlingRead::Unhandled {
                    cause: "abandoned_with_error".into(),
                    held: false
                },
                "{outcome}"
            );
        }
        // An outcome that is not there names no type: the receipt reads it.
        assert_eq!(
            classify(&reading("consumed", Value::Null, json!("completed"))),
            HandlingRead::Handled
        );
    }

    /// An outcome that is there and names no type this Meta can read is a
    /// typed fact it does not have, as an abandon without a reason to read
    /// is: the reading is unknown beside a receipt that says how the turn
    /// ended, and without a receipt. A receipt that says the run's outcome
    /// is unknown still holds the item, and a receipt that waits on a
    /// callback is read again.
    #[test]
    fn an_outcome_that_names_no_type_is_unknown() {
        let untyped = [
            json!({}),
            json!({ "outcome_type": 7 }),
            json!({ "superseded_by": "00000000-0000-0000-0000-000000000002" }),
            json!("consumed"),
        ];
        for outcome in &untyped {
            for receipt in ["completed", "abandoned_with_error"] {
                assert_eq!(
                    classify(&reading("consumed", outcome.clone(), json!(receipt))),
                    HandlingRead::Unknown,
                    "{outcome}, {receipt}"
                );
            }
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), Value::Null)),
                HandlingRead::Unknown,
                "{outcome}, without a receipt"
            );
            assert_eq!(
                classify(&reading(
                    "consumed",
                    outcome.clone(),
                    json!("outcome_unknown")
                )),
                HandlingRead::Unhandled {
                    cause: "outcome_unknown".into(),
                    held: true
                },
                "{outcome}, outcome_unknown"
            );
            assert_eq!(
                classify(&reading(
                    "consumed",
                    outcome.clone(),
                    json!("callback_pending")
                )),
                HandlingRead::Again {
                    next_read_at_ms: 42
                },
                "{outcome}, callback_pending"
            );
        }
    }

    /// Only a pending handling moves, and a final read settles it.
    #[test]
    #[expect(
        clippy::panic,
        reason = "Invoking either forbidden item callback must fail the test"
    )]
    fn a_final_handling_is_never_read_again() {
        let pending = BatchHandling::pending(1);
        let again = pending
            .decide(
                &HandlingRead::Again {
                    next_read_at_ms: 10,
                },
                5,
                |_, _| panic!("retry must not move any items"),
            )
            .unwrap()
            .unwrap()
            .record;
        assert_eq!(again.state, HandlingState::Pending);
        assert_eq!(again.read_at_ms, 5);
        let unhandled = again
            .decide(
                &HandlingRead::Unhandled {
                    cause: "cancelled".into(),
                    held: false,
                },
                6,
                |_, _| Ok((1, 0)),
            )
            .unwrap()
            .unwrap()
            .record;
        assert_eq!(unhandled.state, HandlingState::Unhandled);
        assert_eq!(unhandled.cause.as_deref(), Some("cancelled"));
        assert!(
            unhandled
                .decide(&HandlingRead::Handled, 7, |_, _| panic!(
                    "duplicate cannot move items"
                ))
                .unwrap()
                .is_none()
        );
        assert_eq!(unhandled.redelivered, 1);
        assert!(
            pending
                .decide(
                    &HandlingRead::Unhandled {
                        cause: "cancelled".into(),
                        held: false
                    },
                    8,
                    |_, _| Err(AnnouncementStoreError::Storage("interrupted".to_owned()))
                )
                .is_err()
        );
        assert_eq!(pending.state, HandlingState::Pending);
    }
}
