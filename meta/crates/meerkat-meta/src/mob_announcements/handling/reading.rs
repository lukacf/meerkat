//! A body-free, typed observation of an admitted input. Only the peer
//! transport goes through JSON. An unknown terminal fact is distinct from
//! no terminal fact. Core's receipt read can also be temporarily unavailable.

use meerkat_core::lifecycle::InputId;
use meerkat_runtime::{
    CompletionOutcome, InputAbandonReason as Reason, InputLifecycleState as Phase,
    InputTerminalOutcome as End, RuntimeDriverError,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::machine::HandlingInput as Input;

/// The completion tag on the existing peer protocol. Project directly from
/// Core's typed outcome, without materializing a result or callback body.
/// Retain the distinct batch callback tag on the wire.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Tag {
    Completed,
    CompletedWithoutResult,
    CallbackPending,
    CallbackBatchPending,
    Cancelled,
    Abandoned,
    AbandonedWithError,
    CompletedWithFinalizationFailure,
    RuntimeTerminated,
    OutcomeUnknown,
}

impl From<&CompletionOutcome> for Tag {
    fn from(outcome: &CompletionOutcome) -> Self {
        use CompletionOutcome as C;
        match outcome {
            C::Completed(_) => Self::Completed,
            C::CompletedWithoutResult => Self::CompletedWithoutResult,
            C::CallbackPending { .. } => Self::CallbackPending,
            C::CallbackBatchPending { .. } => Self::CallbackBatchPending,
            C::Cancelled => Self::Cancelled,
            C::Abandoned { .. } => Self::Abandoned,
            C::AbandonedWithError { .. } => Self::AbandonedWithError,
            C::CompletedWithFinalizationFailure { .. } => Self::CompletedWithFinalizationFailure,
            C::RuntimeTerminated { .. } => Self::RuntimeTerminated,
            C::OutcomeUnknown { .. } => Self::OutcomeUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Receipt {
    Without,
    Unavailable,
    Known(Tag),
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
    pub fn from_runtime(
        phase: Phase,
        terminal: Option<End>,
        completion: Result<Option<CompletionOutcome>, RuntimeDriverError>,
    ) -> Self {
        let receipt = match completion {
            Ok(Some(outcome)) => Receipt::Known(Tag::from(&outcome)),
            // A terminal input can be committed a moment before its receipt.
            Ok(None)
                if terminal.is_some()
                    || matches!(
                        phase,
                        Phase::Consumed | Phase::Superseded | Phase::Coalesced | Phase::Abandoned
                    ) =>
            {
                Receipt::Unavailable
            }
            Ok(None) | Err(RuntimeDriverError::InputTerminalWithoutReceipt { .. }) => {
                Receipt::Without
            }
            Err(_) => Receipt::Unavailable,
        };
        Self {
            phase: Some(phase),
            terminal: Ok(terminal),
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
            Some(value) => serde_json::from_value::<End>(value)
                .map(Some)
                .map_err(|_| ()),
        };
        let receipt = match fields.remove("completion") {
            None | Some(Value::Null) => Receipt::Without,
            Some(Value::Object(error)) if error.contains_key("unavailable") => Receipt::Unavailable,
            Some(value) => serde_json::from_value(value).map_or(Receipt::Unknown, Receipt::Known),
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

    pub(in crate::mob_announcements) fn into_peer_frame(self) -> Value {
        let Ok(terminal) = self.terminal else {
            return json!({"unavailable":"unknown input outcome"});
        };
        let completion = match self.receipt {
            Receipt::Without => Value::Null,
            Receipt::Known(tag) => json!(tag),
            Receipt::Unknown | Receipt::Unavailable => json!({"unavailable":"receipt unavailable"}),
        };
        json!({"phase":self.phase, "terminal_outcome":terminal, "completion":completion})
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
            Err(()) => (Input::Unsupported, None),
            Ok(None) => match self.phase {
                Some(Phase::Consumed) => (Input::Consumed, None),
                Some(
                    Phase::Accepted
                    | Phase::Queued
                    | Phase::Staged
                    | Phase::Applied
                    | Phase::AppliedPendingConsumption,
                ) => (Input::Active, None),
                _ => (Input::Unsupported, None),
            },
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
            Receipt::Unavailable => (Input::Unavailable, None),
            Receipt::Unknown => (Input::Unsupported, None),
            Receipt::Known(tag) => match tag {
                Tag::Completed | Tag::CompletedWithoutResult => {
                    (Input::Success { opaque, resumed }, None)
                }
                Tag::CallbackPending | Tag::CallbackBatchPending => (Input::CallbackPending, None),
                Tag::OutcomeUnknown => (Input::OutcomeUnknown, Some("outcome_unknown")),
                Tag::Cancelled => (Input::Failure { opaque, resumed }, Some("cancelled")),
                Tag::Abandoned => (Input::Failure { opaque, resumed }, Some("abandoned")),
                Tag::AbandonedWithError => (
                    Input::Failure { opaque, resumed },
                    Some("abandoned_with_error"),
                ),
                Tag::CompletedWithFinalizationFailure => (
                    Input::Failure { opaque, resumed },
                    Some("completed_with_finalization_failure"),
                ),
                Tag::RuntimeTerminated => (
                    Input::Failure { opaque, resumed },
                    Some("runtime_terminated"),
                ),
            },
        }
    }
}
