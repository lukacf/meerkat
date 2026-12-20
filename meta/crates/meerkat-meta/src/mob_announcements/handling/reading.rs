//! A body-free, typed observation of an admitted input. Only the peer
//! transport goes through JSON. An unknown terminal fact is distinct from
//! no terminal fact. Core's receipt read can also be temporarily unavailable.

use meerkat_core::lifecycle::InputId;
use meerkat_runtime::{
    CompletionClass, InputAbandonReason as Reason, InputLifecycleState as Phase,
    InputTerminalOutcome as End, terminal_status::InputTerminalReceiptObservation,
};
use serde_json::{Value, json};

use super::machine::HandlingInput as Input;

#[derive(Clone, Copy, Debug)]
enum Receipt {
    Without,
    Pending,
    Unavailable,
    Known(CompletionClass),
    Unknown,
}

/// Evidence returned by a native delivery host. Construct from the native
/// read, or decode the existing peer frame at the transport boundary.
#[derive(Clone, Debug)]
pub struct InputReading {
    phase: Option<Phase>,
    terminal: Result<Option<End>, ()>,
    receipt: Receipt,
}

impl InputReading {
    /// Carry one body-free receipt observation. Only Core can distinguish
    /// an unfinished receipt from a terminal that will never have one.
    pub fn from_runtime(read: InputTerminalReceiptObservation) -> Self {
        use InputTerminalReceiptObservation as Observation;
        match read {
            Observation::Pending {
                phase, terminal, ..
            } => Self {
                phase: Some(phase),
                terminal: Ok(terminal),
                receipt: Receipt::Pending,
            },
            Observation::TerminalWithoutReceipt { terminal, .. } => {
                Self::ended(terminal, Receipt::Without)
            }
            Observation::Finalized(summary) => {
                Self::ended(summary.terminal().clone(), Receipt::Known(summary.class()))
            }
            _ => Self::unsupported(),
        }
    }

    fn ended(terminal: End, receipt: Receipt) -> Self {
        Self {
            phase: None,
            terminal: Ok(Some(terminal)),
            receipt,
        }
    }

    /// The peer can supply newer evidence. Never convert an unknown outcome
    /// into a missing one, even beside a successful receipt.
    pub fn from_peer(frame: Value) -> Self {
        let Value::Object(mut fields) = frame else {
            return Self::unsupported();
        };
        if fields.contains_key("unavailable") {
            return Self::unavailable();
        }
        let phase = fields
            .remove("phase")
            .and_then(|v| serde_json::from_value(v).ok());
        let terminal = match fields.remove("terminal_outcome") {
            None | Some(Value::Null) => Ok(None),
            // The peer contract requires a tagged object. Serde also
            // accepts positional arrays for internally tagged variants.
            Some(value @ Value::Object(_)) => serde_json::from_value::<End>(value)
                .map(Some)
                .map_err(|_| ()),
            Some(_) => Err(()),
        };
        let receipt = match fields.remove("completion") {
            // The peer contract pairs a terminal with an explicit null
            // when no receipt can follow. Neither a phase nor an absent
            // field proves that pair. The owner bounds further reads.
            Some(Value::Null) if matches!(terminal, Ok(Some(_))) => Receipt::Without,
            None | Some(Value::Null) => match &terminal {
                Ok(end) if end.is_some() || phase.is_some() => Receipt::Pending,
                _ => Receipt::Unknown,
            },
            Some(Value::Object(error)) if error.contains_key("unavailable") => Receipt::Unavailable,
            // The peer supplies one type tag. Serde can also decode
            // unit variants from objects, which are not completion tags.
            Some(value @ Value::String(_)) => {
                serde_json::from_value(value).map_or(Receipt::Unknown, Receipt::Known)
            }
            Some(_) => Receipt::Unknown,
        };
        Self {
            phase,
            terminal,
            receipt,
        }
    }

    pub(in crate::mob_announcements) fn unavailable() -> Self {
        Self {
            phase: None,
            terminal: Ok(None),
            receipt: Receipt::Unavailable,
        }
    }

    pub(in crate::mob_announcements) fn unsupported() -> Self {
        Self {
            phase: None,
            terminal: Err(()),
            receipt: Receipt::Unknown,
        }
    }

    /// One presentation for the peer and delivery inspection. The
    /// handling owner never reads back a frame to recover a local fact.
    pub(in crate::mob_announcements) fn into_frame(self) -> Value {
        let Ok(terminal) = self.terminal else {
            return json!({"terminal_outcome":{"outcome_type":"unknown"}});
        };
        // The frame includes a phase for presentation.
        // Core already returned the exact terminal in both final shapes.
        let phase = self.phase.or_else(|| match terminal.as_ref()? {
            End::Consumed => Some(Phase::Consumed),
            End::Superseded { .. } => Some(Phase::Superseded),
            End::Coalesced { .. } => Some(Phase::Coalesced),
            End::Abandoned { .. } => Some(Phase::Abandoned),
            _ => None,
        });
        let completion = match self.receipt {
            Receipt::Without => Value::Null,
            Receipt::Pending if terminal.is_none() => Value::Null,
            Receipt::Pending => json!({"unavailable":"receipt pending"}),
            Receipt::Known(class) => json!(class),
            Receipt::Unknown => json!("unknown"),
            Receipt::Unavailable => json!({"unavailable":"receipt unavailable"}),
        };
        json!({"phase":phase, "terminal_outcome":terminal, "completion":completion})
    }

    /// Preserve the typed absorber until the host's input lookup boundary.
    pub(super) fn absorber(&self) -> Option<&InputId> {
        match &self.terminal {
            Ok(Some(
                End::Superseded { superseded_by: id } | End::Coalesced { aggregate_id: id },
            )) => Some(id),
            _ => None,
        }
    }

    /// Project observations, without deciding a handling or item action.
    /// The optional stable cause label is only carried into the record if
    /// the machine requests one. No transition ever reads the label.
    pub(super) fn evidence(&self) -> (Input, Option<&'static str>) {
        let (end, cause) = match &self.terminal {
            Err(()) | Ok(None) => (Input::Unsupported, None),
            Ok(Some(End::Consumed)) => (Input::Consumed, None),
            Ok(Some(End::Superseded { .. } | End::Coalesced { .. })) => (Input::Absorbed, None),
            Ok(Some(End::Abandoned { reason })) => match reason {
                Reason::Retired => (Input::Retired, Some("retired")),
                Reason::Stopped => (Input::Stopped, Some("stopped")),
                Reason::Destroyed => (Input::Destroyed, Some("destroyed")),
                Reason::Cancelled => (Input::Cancelled, Some("cancelled")),
                Reason::MaxAttemptsExhausted { .. } => {
                    (Input::Exhausted, Some("max_attempts_exhausted"))
                }
                Reason::NeverExecuted => (Input::NeverExecuted, Some("never_executed")),
                Reason::RequeueExpired => (Input::RequeueExpired, Some("requeue_expired")),
                Reason::Reset => (Input::Reset, Some("reset")),
                Reason::ToolProcessInterrupted => (
                    Input::ToolProcessInterrupted,
                    Some("tool_process_interrupted"),
                ),
                Reason::ResumeRefused => (Input::ResumeRefused, Some("resume_refused")),
                Reason::ResumedRunFailed => (Input::ResumedRunFailed, Some("resumed_run_failed")),
                _ => (Input::Unsupported, None),
            },
            Ok(Some(_)) => (Input::Unsupported, None),
        };
        let opaque = matches!(end, Input::Unsupported) && !matches!(self.terminal, Ok(None));
        let resumed = matches!(end, Input::ResumedRunFailed);
        match self.receipt {
            Receipt::Without => (end, cause),
            Receipt::Pending => (Input::PendingReceipt, None),
            Receipt::Unavailable => (Input::Unavailable, None),
            Receipt::Unknown => (Input::Unsupported, None),
            Receipt::Known(class) => match class {
                CompletionClass::Completed | CompletionClass::CompletedWithoutResult => {
                    (Input::Success { opaque, resumed }, None)
                }
                CompletionClass::CallbackPending => (Input::CallbackPending, None),
                CompletionClass::OutcomeUnknown => (Input::OutcomeUnknown, Some("outcome_unknown")),
                CompletionClass::Cancelled => {
                    (Input::Failure { opaque, resumed }, Some("cancelled"))
                }
                CompletionClass::Abandoned => {
                    (Input::Failure { opaque, resumed }, Some("abandoned"))
                }
                CompletionClass::AbandonedWithError => (
                    Input::Failure { opaque, resumed },
                    Some("abandoned_with_error"),
                ),
                CompletionClass::CompletedWithFinalizationFailure => (
                    Input::Failure { opaque, resumed },
                    Some("completed_with_finalization_failure"),
                ),
                CompletionClass::RuntimeTerminated => (
                    Input::Failure { opaque, resumed },
                    Some("runtime_terminated"),
                ),
                _ => (Input::Unsupported, None),
            },
        }
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::unwrap_used)]
mod reading_tests {
    use super::super::{HandlingProbe, HandlingRead, Probe};
    use super::*;

    fn classify(input: &InputReading) -> Probe {
        let probe = |reading: &InputReading| {
            HandlingProbe::begin(false, false, 42)
                .unwrap()
                .observe(reading)
                .unwrap()
        };
        let local = probe(input);
        let wire = InputReading::from_peer(input.clone().into_frame());
        assert_eq!(probe(&wire), local, "peer projection drifted for {input:?}");
        local
    }

    fn input_id(n: u128) -> InputId {
        InputId(uuid::Uuid::from_u128(n))
    }

    #[test]
    fn an_ended_input_is_read_again_until_its_receipt_is_final() {
        for (phase, terminal) in [
            (Phase::Accepted, None),
            (Phase::Queued, None),
            (Phase::Staged, None),
            (Phase::Applied, None),
            (Phase::AppliedPendingConsumption, None),
            (Phase::Consumed, Some(End::Consumed)),
            (
                Phase::Abandoned,
                Some(End::Abandoned {
                    reason: Reason::ResumedRunFailed,
                }),
            ),
        ] {
            let reading = InputReading::from_runtime(InputTerminalReceiptObservation::Pending {
                input_id: input_id(1),
                phase,
                terminal,
                last_run_id: None,
                attempt_count: 1,
            });
            assert_eq!(
                classify(&reading),
                Probe::Record(HandlingRead::Again {
                    next_read_at_ms: 42
                }),
                "{reading:?}"
            );
        }
        assert_eq!(
            classify(&InputReading::unavailable()),
            Probe::Record(HandlingRead::Again {
                next_read_at_ms: 42
            }),
        );
    }

    #[test]
    fn an_end_without_a_receipt_is_read_by_its_outcome() {
        let read = |terminal| {
            classify(&InputReading::from_runtime(
                InputTerminalReceiptObservation::TerminalWithoutReceipt {
                    input_id: input_id(1),
                    terminal,
                    last_run_id: None,
                    attempt_count: 0,
                },
            ))
        };
        assert_eq!(
            read(End::Consumed),
            Probe::Record(HandlingRead::HandledUnverified)
        );
        assert_eq!(
            read(End::Superseded {
                superseded_by: input_id(2)
            }),
            Probe::Follow(input_id(2))
        );
        assert_eq!(
            read(End::Coalesced {
                aggregate_id: input_id(3)
            }),
            Probe::Follow(input_id(3))
        );
        assert_eq!(
            read(End::Abandoned {
                reason: Reason::RequeueExpired
            }),
            Probe::Record(HandlingRead::Unhandled {
                cause: "requeue_expired".into(),
                held: false
            })
        );
    }

    #[test]
    fn body_free_classes_and_peer_frames_reach_the_same_owner() {
        use CompletionClass as C;
        let observe =
            |terminal, class: C| classify(&InputReading::ended(terminal, Receipt::Known(class)));
        for (class, tag) in [
            (C::Completed, "completed"),
            (C::CompletedWithoutResult, "completed_without_result"),
            (C::Cancelled, "cancelled"),
            (C::Abandoned, "abandoned"),
            (C::AbandonedWithError, "abandoned_with_error"),
            (
                C::CompletedWithFinalizationFailure,
                "completed_with_finalization_failure",
            ),
            (C::RuntimeTerminated, "runtime_terminated"),
            (C::OutcomeUnknown, "outcome_unknown"),
            (C::CallbackPending, "callback_pending"),
        ] {
            let reading = InputReading::ended(End::Consumed, Receipt::Known(class));
            let frame = reading.clone().into_frame();
            assert_eq!(frame["completion"], tag);
            assert_eq!(frame["phase"], "consumed");
            let peer = InputReading::from_peer(json!({
                "phase": "consumed",
                "terminal_outcome": {"outcome_type": "consumed"},
                "completion": tag,
            }));
            assert_eq!(classify(&reading), classify(&peer));
        }
        let batch = InputReading::from_peer(json!({
            "phase":"consumed", "completion":"callback_batch_pending"
        }));
        assert_eq!(classify(&batch), observe(End::Consumed, C::CallbackPending));
        assert_eq!(
            observe(End::Consumed, C::CompletedWithoutResult),
            Probe::Record(HandlingRead::Handled)
        );
        assert_eq!(
            observe(
                End::Abandoned {
                    reason: Reason::ResumedRunFailed
                },
                C::AbandonedWithError
            ),
            Probe::Record(HandlingRead::Unhandled {
                cause: "abandoned_with_error".into(),
                held: true
            })
        );
    }

    #[test]
    fn a_peer_cannot_supply_a_completion_class_as_an_object() {
        for completion in [
            json!({"completed": null}),
            json!({"callback_batch_pending": null}),
            json!(["completed"]),
            json!("unrecognized_completion"),
        ] {
            let frame = json!({
                "phase": "consumed",
                "terminal_outcome": {"outcome_type": "consumed"},
                "completion": completion,
            });
            assert_eq!(
                classify(&InputReading::from_peer(frame)),
                Probe::Record(HandlingRead::Unknown),
            );
        }
    }

    #[test]
    fn a_peer_terminal_outcome_requires_a_tagged_object() {
        for completion in [json!("completed"), Value::Null] {
            for terminal in [json!(["consumed"]), json!("consumed"), json!(true)] {
                let frame = json!({
                    "phase": "consumed",
                    "terminal_outcome": terminal,
                    "completion": completion,
                });
                assert_eq!(
                    classify(&InputReading::from_peer(frame)),
                    Probe::Record(HandlingRead::Unknown),
                );
            }
        }
    }

    #[test]
    fn a_phase_cannot_attest_the_absence_of_a_receipt() {
        for frame in [
            json!({"phase": "consumed"}),
            json!({"phase": "consumed", "completion": null}),
            json!({"phase": "consumed", "terminal_outcome": {"outcome_type": "consumed"}}),
            json!({"phase": "superseded", "terminal_outcome": {
                "outcome_type": "superseded", "superseded_by": input_id(3)
            }}),
        ] {
            let input = InputReading::from_peer(frame);
            assert_eq!(
                classify(&input),
                Probe::Record(HandlingRead::Again {
                    next_read_at_ms: 42
                })
            );
            assert_eq!(
                HandlingProbe::begin(true, true, 42)
                    .unwrap()
                    .observe(&input)
                    .unwrap(),
                Probe::Record(HandlingRead::Unknown)
            );
        }
        assert_eq!(
            classify(&InputReading::from_peer(json!({"phase":"future"}))),
            Probe::Record(HandlingRead::Unknown)
        );
    }
}
