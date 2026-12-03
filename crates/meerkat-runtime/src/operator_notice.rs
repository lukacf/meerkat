//! Urgent operator notices: a host operator's prompt that its member's next
//! turn takes before every other queued input, and that the operator can
//! read as told and as acknowledged.
//!
//! A notice is admitted only through the host's notice entries
//! ([`crate::MeerkatMachine::accept_operator_notice_with_completion`] and
//! its siblings), which take the mark
//! ([`crate::input::OperatorNoticeMark`]) as a typed argument: no input
//! carries it, so no input read from a wire, a store or a tool can make
//! itself a notice. MeerkatMachine owns the notice's phase (pending, told);
//! the stored input row keeps the fact and the clock reading of the step
//! ([`OperatorNoticeState`]), and the stored prompt is an ordinary prompt
//! whose first injected context is the notice's line, which the runtime
//! writes at admission (`stored_notice_input`, private to this crate).
//! Told means a turn of the member showed the notice at least once: a run
//! applied it, or the member acknowledged it inside its turn. It never goes
//! back: a notice whose turn then fails waits again, still told, keeps its
//! place ahead of the other queued inputs, and is shown again.
//! The member acknowledges a notice as it acknowledges any input a run of
//! its session took ([`crate::input_acknowledgement`]), by the notice's
//! input id, which the turn that tells it of the notice shows.

use chrono::{DateTime, Utc};
use meerkat_core::types::ContentInput;
use serde::{Deserialize, Serialize};

use crate::input::{Input, InputDurability, InputOrigin};

/// Refuse an urgent operator notice where it is not the host's to send: an
/// input that is not a prompt, a prompt whose origin is neither the operator
/// nor the system (the origin a keyed host send is delivered with; a peer's,
/// a flow's and an external origin are refused), a prompt with steer
/// handling (an urgent notice is for the member's next turn; an operator who
/// wants the running turn steers without the mark), a prompt with a
/// supersession key (a later input of the same scope would end the notice
/// untold), and a prompt that is not durable (a restart discards an
/// ephemeral input of a session that has a store, and neither the session
/// nor a stored row would then hold a notice its member was shown).
pub(crate) fn validate_notice_input(input: &Input) -> Result<(), String> {
    if !matches!(input, Input::Prompt(_)) {
        return Err("an urgent operator notice is a prompt".to_string());
    }
    if !matches!(
        input.header().source,
        InputOrigin::Operator | InputOrigin::System
    ) {
        return Err(
            "the operator's notice mark is refused on a prompt whose origin is not the host's"
                .to_string(),
        );
    }
    if input.header().supersession_key.is_some() {
        return Err(
            "an urgent operator notice is never replaced and cannot carry a supersession \
             key"
            .to_string(),
        );
    }
    if input.header().durability != InputDurability::Durable {
        return Err(
            "an urgent operator notice is kept until its member was told: its prompt must be \
             durable"
                .to_string(),
        );
    }
    if input.handling_mode() == Some(meerkat_core::types::HandlingMode::Steer) {
        return Err(
            "an urgent operator notice is delivered at the member's next turn and cannot be \
             sent with steer handling"
                .to_string(),
        );
    }
    Ok(())
}

/// The lines the runtime shows before an urgent operator notice's own text:
/// that it is an urgent notice of the operator, and its id under the label a
/// peer delivery is shown with, so the member acknowledges it by that id.
pub(crate) fn notice_header(input_id: &meerkat_core::lifecycle::InputId) -> String {
    format!(
        "Urgent notice from the operator. Read it before your other work and acknowledge \
         it.\nDelivery ID: {input_id}"
    )
}

/// The input an urgent operator notice is stored and shown as: the prompt
/// the host sent, with the notice's line ([`notice_header`]) as its first
/// injected context. Every projection of the stored input then shows the
/// line first, at admission and after a recovery alike, with no second
/// record to read. The replay identity of the notice is bound over the
/// prompt as the host sent it, before this line: the line holds the input's
/// id, which is not part of what a retry repeats.
pub(crate) fn stored_notice_input(input: &Input) -> Input {
    let mut stored = input.clone();
    if let Input::Prompt(prompt) = &mut stored {
        prompt
            .injected_context
            .insert(0, ContentInput::Text(notice_header(&prompt.header.id)));
    }
    stored
}

/// The notice facts of an urgent operator notice, kept on its input's stored
/// row. Present only on an input admitted as such a notice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorNoticeState {
    /// When the member was first told of the notice: the run that shows it
    /// applied it (an ordinary turn does when it completes), or the member
    /// acknowledged it inside its turn. Absent until one of the two: a
    /// turn that is showing the notice, and one that failed before it
    /// applied or was acknowledged, leave it absent. Kept when the turn in
    /// which it was acknowledged fails and the notice waits again: told
    /// means at least once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_at: Option<DateTime<Utc>>,
}
