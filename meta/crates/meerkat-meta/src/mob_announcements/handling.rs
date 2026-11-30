//! What became of a delivered batch's turn. Admission says nothing about
//! what the member's agent did with the input; the input's own terminal
//! receipt does, and its terminal outcome and abandon reason when it has no
//! receipt. Meta reads them and never decides them: a batch's handling
//! moves only on that native evidence, from pending to one final state, and
//! an operator's remedy changes only what the batch still holds.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::types::{AnnouncementStoreError, Result};

/// The most automatic redeliveries of one owed item. Past them, an item
/// whose turn ends unhandled again is held for an operator.
pub const MAX_REDELIVERIES: u32 = 2;

/// How many inputs a superseded or coalesced input is followed through to
/// the input that absorbed it.
pub(crate) const MAX_FOLLOW: usize = 4;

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

    /// The move one read makes. Only a pending handling moves: a final one
    /// is never read again.
    pub(crate) fn after_read(&self, read: &HandlingRead, now_ms: u64) -> Result<Self> {
        if self.state.is_final() {
            return Err(AnnouncementStoreError::Invalid(format!(
                "a batch whose handling is {} is not read again",
                self.state
            )));
        }
        let mut next = self.clone();
        next.read_at_ms = now_ms;
        match read {
            HandlingRead::Again { .. } => {}
            HandlingRead::Handled => next.state = HandlingState::Handled,
            HandlingRead::HandledUnverified => next.state = HandlingState::HandledUnverified,
            HandlingRead::Unhandled { cause, .. } => {
                next.state = HandlingState::Unhandled;
                next.cause = Some(cause.clone());
            }
            HandlingRead::Unknown => next.state = HandlingState::Unknown,
        }
        Ok(next)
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

/// The abandon reason of an input bound by a resumed run whose resumed
/// dispatch the runtime refused before the session's turn started. The
/// runtime stores the reason on the input and leaves the run's failure
/// receipt as it is. The run had committed at least one round with the
/// input before it failed, so a replay could mislead.
const RESUMED_RUN_FAILED: &str = "resumed_run_failed";

/// Every abandon reason this Meta knows, by the name each serializes
/// under: the runtime's, `resumed_run_failed` among them. An abandoned input
/// whose reason is none of them is read closed, as unknown.
const KNOWN_ABANDON_REASONS: [&str; 11] = [
    "retired",
    "reset",
    "stopped",
    "destroyed",
    "cancelled",
    "max_attempts_exhausted",
    "never_executed",
    "tool_process_interrupted",
    "requeue_expired",
    "resume_refused",
    RESUMED_RUN_FAILED,
];

/// What one reading of an admitted input says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Classified {
    Pending,
    Handled,
    HandledUnverified,
    Unhandled {
        cause: String,
        held: bool,
    },
    /// Superseded or coalesced: the absorbing input's reading decides.
    Follow {
        input_id: String,
    },
    /// The read did not answer: read again.
    Unreadable,
    Unknown,
}

/// Classify one reading `{phase, terminal_outcome, completion}` of an
/// admitted input: the terminal receipt first, the terminal outcome and its
/// abandon reason only when there is no receipt.
///
/// One abandon reason is read beside the receipt too: `resumed_run_failed`.
/// A receipt that says the turn ended before completing still names the
/// cause, and the item is held for an operator whatever the receipt would
/// have decided alone. A receipt that says the turn completed contradicts
/// that reason, and the reading is unknown.
///
/// An abandon reason this Meta does not know is a typed fact it does not
/// have, and so is an outcome type it does not know. No receipt that says
/// how the turn ended is read beside either: the reading is unknown, as it
/// is without a receipt. A receipt that says the run's outcome is unknown
/// holds the item whatever stands beside it, and a receipt that waits on a
/// callback is read again.
pub(crate) fn classify(reading: &Value) -> Classified {
    if reading.get("unavailable").is_some() {
        return Classified::Unreadable;
    }
    let abandon = abandoned_for(reading);
    let failed_on_resume = abandon == Abandoned::For(RESUMED_RUN_FAILED);
    let not_known = abandon == Abandoned::ForAReasonNotKnown || outcome_type_not_known(reading);
    match reading.get("completion") {
        Some(Value::String(completion)) => {
            return match completion.as_str() {
                "completed"
                | "completed_without_result"
                | "abandoned_with_error"
                | "abandoned"
                | "cancelled"
                | "runtime_terminated"
                | "completed_with_finalization_failure"
                    if not_known =>
                {
                    Classified::Unknown
                }
                "completed" | "completed_without_result" if failed_on_resume => Classified::Unknown,
                "completed" | "completed_without_result" => Classified::Handled,
                "abandoned_with_error"
                | "abandoned"
                | "cancelled"
                | "runtime_terminated"
                | "completed_with_finalization_failure" => Classified::Unhandled {
                    cause: completion.clone(),
                    held: failed_on_resume,
                },
                // `outcome_unknown`: a recovery committed the boundary that
                // consumed the input without a receipt, so what its run did
                // for it is not known, and only an operator knows whether its
                // work was done.
                "outcome_unknown" => Classified::Unhandled {
                    cause: completion.clone(),
                    held: true,
                },
                "callback_pending" | "callback_batch_pending" => Classified::Pending,
                _ => Classified::Unknown,
            };
        }
        // The receipt could not be read: what the outcome says alone would
        // decide without it.
        Some(Value::Object(_)) => return Classified::Unreadable,
        _ => {}
    }
    // Without a receipt too: an abandon reason or an outcome type this Meta
    // does not know is not read by the phase.
    if not_known {
        return Classified::Unknown;
    }
    let outcome = reading.get("terminal_outcome");
    match outcome
        .and_then(|outcome| outcome.get("outcome_type"))
        .and_then(Value::as_str)
    {
        Some("consumed") => Classified::HandledUnverified,
        Some("superseded") => follow(outcome.and_then(|outcome| outcome.get("superseded_by"))),
        Some("coalesced") => follow(outcome.and_then(|outcome| outcome.get("aggregate_id"))),
        Some("abandoned") => match outcome
            .and_then(|outcome| outcome.get("reason"))
            .and_then(abandon_reason)
            .as_deref()
        {
            // `requeue_expired`: a graceful stop kept the input for the next
            // start, which found it past the stop's requeue max age and ended
            // it before its turn finished.
            Some(
                cause @ ("retired"
                | "destroyed"
                | "cancelled"
                | "stopped"
                | "never_executed"
                | "max_attempts_exhausted"
                | "requeue_expired"),
            ) => Classified::Unhandled {
                cause: cause.to_string(),
                held: false,
            },
            // `resume_refused`: a turn a restart left open was settled
            // instead of resumed, and only an operator knows whether its
            // work was done.
            // `resumed_run_failed`: the input's run failed when it was
            // resumed, and may have run before that.
            Some(
                cause @ ("reset"
                | "tool_process_interrupted"
                | "resume_refused"
                | RESUMED_RUN_FAILED),
            ) => Classified::Unhandled {
                cause: cause.to_string(),
                held: true,
            },
            _ => Classified::Unknown,
        },
        Some(_) => Classified::Unknown,
        None => match reading.get("phase").and_then(Value::as_str) {
            Some("consumed") => Classified::HandledUnverified,
            Some("abandoned" | "superseded" | "coalesced") | None => Classified::Unknown,
            Some(_) => Classified::Pending,
        },
    }
}

fn follow(input_id: Option<&Value>) -> Classified {
    match input_id.and_then(Value::as_str) {
        Some(input_id) => Classified::Follow {
            input_id: input_id.to_string(),
        },
        None => Classified::Unknown,
    }
}

/// Every outcome type this Meta knows, by the name each serializes under:
/// the runtime's. A reading whose outcome names another, or none this Meta
/// can read, is read closed, as unknown.
const KNOWN_OUTCOME_TYPES: [&str; 4] = ["consumed", "superseded", "coalesced", "abandoned"];

/// Whether a reading's terminal outcome is there and names no outcome type
/// this Meta knows: another type, or none it can read. An outcome that is
/// not there is not one: the receipt and the phase read it.
fn outcome_type_not_known(reading: &Value) -> bool {
    match reading.get("terminal_outcome") {
        None | Some(Value::Null) => false,
        Some(outcome) => !outcome
            .get("outcome_type")
            .and_then(Value::as_str)
            .is_some_and(|outcome_type| KNOWN_OUTCOME_TYPES.contains(&outcome_type)),
    }
}

/// What a reading's terminal outcome says of an abandon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Abandoned {
    /// The input was not abandoned, or its outcome is not there to read.
    Not,
    /// Abandoned for this reason, one of [`KNOWN_ABANDON_REASONS`].
    For(&'static str),
    /// Abandoned for a reason this Meta does not know, or for none it can
    /// read.
    ForAReasonNotKnown,
}

/// The abandon a reading's terminal outcome carries.
fn abandoned_for(reading: &Value) -> Abandoned {
    let Some(outcome) = reading.get("terminal_outcome") else {
        return Abandoned::Not;
    };
    if outcome.get("outcome_type").and_then(Value::as_str) != Some("abandoned") {
        return Abandoned::Not;
    }
    let name = outcome.get("reason").and_then(abandon_reason);
    KNOWN_ABANDON_REASONS
        .into_iter()
        .find(|known| name.as_deref() == Some(*known))
        .map_or(Abandoned::ForAReasonNotKnown, Abandoned::For)
}

/// An abandon reason's name: a unit reason is its string, a reason with
/// fields its one key.
fn abandon_reason(reason: &Value) -> Option<String> {
    match reason {
        Value::String(name) => Some(name.clone()),
        Value::Object(fields) if fields.len() == 1 => fields.keys().next().cloned(),
        _ => None,
    }
}

/// The words a redelivery notice uses for how a turn ended.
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
    use serde_json::json;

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
            Classified::Handled
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                consumed.clone(),
                json!("abandoned_with_error")
            )),
            Classified::Unhandled {
                cause: "abandoned_with_error".into(),
                held: false
            }
        );
        assert_eq!(
            classify(&reading("consumed", consumed.clone(), Value::Null)),
            Classified::HandledUnverified
        );
        assert_eq!(
            classify(&reading("queued", Value::Null, Value::Null)),
            Classified::Pending
        );
        assert_eq!(
            classify(&reading(
                "abandoned",
                json!({ "outcome_type": "abandoned", "reason": "reset" }),
                Value::Null
            )),
            Classified::Unhandled {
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
            Classified::Unhandled {
                cause: "max_attempts_exhausted".into(),
                held: false
            }
        );
        assert_eq!(
            classify(&reading(
                "superseded",
                json!({ "outcome_type": "superseded", "superseded_by": "input-2" }),
                Value::Null
            )),
            Classified::Follow {
                input_id: "input-2".into()
            }
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                consumed.clone(),
                json!({ "unavailable": "the receipt store is busy" })
            )),
            Classified::Unreadable
        );
        assert_eq!(
            classify(&json!({ "unavailable": "no runtime" })),
            Classified::Unreadable
        );
        assert_eq!(
            classify(&reading("consumed", consumed, json!("a_new_kind"))),
            Classified::Unknown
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
            Classified::Unhandled {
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
            Classified::Unhandled {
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
            Classified::Unhandled {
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
                Classified::Unhandled {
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
                Classified::Unhandled {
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
                    Classified::Unhandled {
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
            Classified::Unhandled {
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
                Classified::Unknown,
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
                Classified::Unknown,
                "{receipt}"
            );
        }
        assert_eq!(
            classify(&reading(
                "abandoned",
                abandoned("a_reason_of_a_later_runtime"),
                Value::Null
            )),
            Classified::Unknown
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
                Classified::Unknown,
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
                Classified::Pending,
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
            Classified::Unknown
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
            Classified::Unhandled {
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
                    Classified::Handled,
                    "{reason}, {receipt}"
                );
            }
            assert_eq!(
                classify(&reading(
                    "abandoned",
                    outcome.clone(),
                    json!("outcome_unknown")
                )),
                Classified::Unhandled {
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
                Classified::Unknown,
                "{receipt}"
            );
        }
        for receipt in FAILURE_RECEIPTS {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!(receipt))),
                Classified::Unknown,
                "{receipt}"
            );
        }
        assert_eq!(
            classify(&reading("consumed", outcome.clone(), Value::Null)),
            Classified::Unknown,
            "without a receipt"
        );
        assert_eq!(
            classify(&reading(
                "consumed",
                outcome.clone(),
                json!("outcome_unknown")
            )),
            Classified::Unhandled {
                cause: "outcome_unknown".into(),
                held: true
            }
        );
        for receipt in ["callback_pending", "callback_batch_pending"] {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!(receipt))),
                Classified::Pending,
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
            json!({ "outcome_type": "superseded", "superseded_by": "input-2" }),
            json!({ "outcome_type": "coalesced", "aggregate_id": "input-2" }),
        ];
        for outcome in &known {
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), json!("completed"))),
                Classified::Handled,
                "{outcome}"
            );
            assert_eq!(
                classify(&reading(
                    "consumed",
                    outcome.clone(),
                    json!("abandoned_with_error")
                )),
                Classified::Unhandled {
                    cause: "abandoned_with_error".into(),
                    held: false
                },
                "{outcome}"
            );
        }
        // An outcome that is not there names no type: the receipt reads it.
        assert_eq!(
            classify(&reading("consumed", Value::Null, json!("completed"))),
            Classified::Handled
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
            json!({ "superseded_by": "input-2" }),
            json!("consumed"),
        ];
        for outcome in &untyped {
            for receipt in ["completed", "abandoned_with_error"] {
                assert_eq!(
                    classify(&reading("consumed", outcome.clone(), json!(receipt))),
                    Classified::Unknown,
                    "{outcome}, {receipt}"
                );
            }
            assert_eq!(
                classify(&reading("consumed", outcome.clone(), Value::Null)),
                Classified::Unknown,
                "{outcome}, without a receipt"
            );
            assert_eq!(
                classify(&reading(
                    "consumed",
                    outcome.clone(),
                    json!("outcome_unknown")
                )),
                Classified::Unhandled {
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
                Classified::Pending,
                "{outcome}, callback_pending"
            );
        }
    }

    /// Only a pending handling moves, and a final read settles it.
    #[test]
    fn a_final_handling_is_never_read_again() {
        let pending = BatchHandling::pending(1);
        let again = pending
            .after_read(
                &HandlingRead::Again {
                    next_read_at_ms: 10,
                },
                5,
            )
            .unwrap();
        assert_eq!(again.state, HandlingState::Pending);
        assert_eq!(again.read_at_ms, 5);
        let unhandled = again
            .after_read(
                &HandlingRead::Unhandled {
                    cause: "cancelled".into(),
                    held: false,
                },
                6,
            )
            .unwrap();
        assert_eq!(unhandled.state, HandlingState::Unhandled);
        assert_eq!(unhandled.cause.as_deref(), Some("cancelled"));
        assert!(unhandled.after_read(&HandlingRead::Handled, 7).is_err());
    }
}
