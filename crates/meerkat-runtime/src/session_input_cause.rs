//! What one input of a session answers and what it replaced, by typed ids.
//!
//! A peer message can say which delivery it answers (its sender's signed
//! `in_reply_to`), and an input can end superseded by a later one: the
//! machine records on the ended input which input took its place. A sender's
//! brief, its latest word on a topic, ends the same sender's earlier unread
//! brief on that topic that way. This module reads both facts back for one
//! input, from the rows the session's inputs read already gives
//! ([`SessionInputsRead`]): no content is read and nothing is parsed.
//!
//! The read changes nothing and decides nothing. It is computed from the
//! rows of the read it is given: `replaces` names only rows of that read,
//! and `replaced_by` is the asked row's own recorded outcome, which that
//! row already carries. So a surface that shows a caller only some of a
//! session's rows computes the cause over those rows and tells the caller
//! nothing the rows it was shown do not hold. Whether a caller may see a
//! session's inputs is the surface's decision, as for the rows themselves.

use meerkat_core::interaction::InteractionId;
use meerkat_core::lifecycle::InputId;

use crate::input_state::InputTerminalOutcome;
use crate::session_inputs::{SessionInputRow, SessionInputsRead};

/// What one input answers and what it replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionInputCause {
    /// The input asked about.
    pub input_id: InputId,
    /// The delivery a peer message says it answers, by the id its sender
    /// signed. `None` for an input that names none, and once the ledger no
    /// longer holds the input itself (a terminal commit retires it): the
    /// row then cannot say. [`SessionInputsRead::cause_of`] always leaves it
    /// `None`, because a row holds no content; the runtime's read fills it.
    pub answers: Option<InteractionId>,
    /// The inputs that ended superseded by this one, oldest end first, as
    /// far as the read holds their rows.
    pub replaces: Vec<InputId>,
    /// The input that took this one's place, when this one ended superseded:
    /// the asked row's own recorded outcome, named whether or not the read
    /// holds a row of that input.
    pub replaced_by: Option<InputId>,
    /// Whether `replaces` is the whole answer: `false` when the ledger holds
    /// ended inputs beyond the rows of the read, among which an input this
    /// one replaced may be. An empty `replaces` then means "not known", not
    /// "none".
    pub replaces_is_complete: bool,
}

impl SessionInputsRead {
    /// The cause of the input `input_id`, from the rows of this read. `None`
    /// when the read holds no row of that id.
    pub fn cause_of(&self, input_id: &InputId) -> Option<SessionInputCause> {
        let rows = || {
            self.waiting
                .iter()
                .chain(&self.running)
                .chain(&self.ended_tail)
        };
        let asked = rows().find(|row| &row.input_id == input_id)?;
        let superseded_by = |row: &SessionInputRow| match &row.terminal_outcome {
            Some(InputTerminalOutcome::Superseded { superseded_by }) => Some(superseded_by.clone()),
            _ => None,
        };
        Some(SessionInputCause {
            input_id: input_id.clone(),
            answers: None,
            replaces: self
                .ended_tail
                .iter()
                .filter(|row| superseded_by(row).as_ref() == Some(input_id))
                .map(|row| row.input_id.clone())
                .collect(),
            replaced_by: superseded_by(asked),
            replaces_is_complete: self.ended_beyond_tail == 0,
        })
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::input_state::InputLifecycleState;
    use crate::terminal_status::TerminalWitnessSource;
    use chrono::{Duration, Utc};

    fn id(n: u128) -> InputId {
        InputId::from_uuid(uuid::Uuid::from_u128(n))
    }

    /// A row admitted `n` seconds after a fixed clock.
    fn row(n: u128, phase: InputLifecycleState, superseded_by: Option<u128>) -> SessionInputRow {
        let at = Utc::now() + Duration::seconds(i64::try_from(n).unwrap());
        let mut row = SessionInputRow::new(id(n), phase, at);
        row.admission_sequence = Some(u64::try_from(n).unwrap());
        row.terminal_outcome = superseded_by.map(|by| InputTerminalOutcome::Superseded {
            superseded_by: id(by),
        });
        row
    }

    /// Three briefs in a row, each replacing the one before, and one input
    /// beside them: an input names what ended superseded by it and what took
    /// its own place, and nothing else. An id the read holds no row of has
    /// no cause.
    #[test]
    fn a_cause_names_what_an_input_replaced_and_what_took_its_place() {
        let read = SessionInputsRead::from_rows(
            TerminalWitnessSource::LiveRuntime,
            vec![
                row(1, InputLifecycleState::Superseded, Some(2)),
                row(2, InputLifecycleState::Superseded, Some(3)),
                row(3, InputLifecycleState::Queued, None),
                row(4, InputLifecycleState::Queued, None),
            ],
            8,
        );
        let cause = |n| read.cause_of(&id(n)).expect("a row of the read");

        assert_eq!(
            (cause(3).replaces, cause(3).replaced_by),
            (vec![id(2)], None)
        );
        assert_eq!(
            (cause(2).replaces, cause(2).replaced_by),
            (vec![id(1)], Some(id(3)))
        );
        assert_eq!(
            (cause(1).replaces, cause(1).replaced_by),
            (Vec::new(), Some(id(2)))
        );
        assert_eq!(
            (cause(4).replaces, cause(4).replaced_by),
            (Vec::new(), None)
        );
        assert!(cause(3).replaces_is_complete);
        assert_eq!(cause(3).answers, None, "a row holds no content");
        assert_eq!(read.cause_of(&id(9)), None);
    }

    /// The rows a surface left out of the read are not named: the cause is
    /// computed from the read's rows alone. With ended rows beyond the tail
    /// the answer says that it may be incomplete, and names no row it does
    /// not hold.
    #[test]
    fn a_cause_names_only_rows_of_its_read_and_says_when_it_is_incomplete() {
        let rows = || {
            vec![
                row(1, InputLifecycleState::Superseded, Some(3)),
                row(2, InputLifecycleState::Superseded, Some(3)),
                row(3, InputLifecycleState::Queued, None),
            ]
        };
        let whole = SessionInputsRead::from_rows(TerminalWitnessSource::LiveRuntime, rows(), 8);
        assert_eq!(
            whole.cause_of(&id(3)).expect("a row").replaces,
            vec![id(1), id(2)]
        );

        // A read over fewer rows: the row a surface left out is not named.
        let shown: Vec<SessionInputRow> = rows()
            .into_iter()
            .filter(|row| row.input_id != id(1))
            .collect();
        let filtered = SessionInputsRead::from_rows(TerminalWitnessSource::LiveRuntime, shown, 8);
        let cause = filtered.cause_of(&id(3)).expect("a row");
        assert_eq!(cause.replaces, vec![id(2)]);
        assert_eq!(filtered.cause_of(&id(1)), None);

        // A tail of one ended row: the older ended row is beyond it.
        let short = SessionInputsRead::from_rows(TerminalWitnessSource::LiveRuntime, rows(), 1);
        let cause = short.cause_of(&id(3)).expect("a row");
        assert_eq!(cause.replaces, vec![id(2)]);
        assert!(!cause.replaces_is_complete);
    }
}
