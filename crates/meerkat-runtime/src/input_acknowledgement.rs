//! Typed answer of an input acknowledgement
//! ([`crate::MeerkatMachine::acknowledge_input`]).
//!
//! The member of a session acknowledges an input a run of the session took:
//! an arrival it was told of, an urgent operator notice. It names the input
//! by the id the turn showed, so the acknowledgement needs no other read.
//! An urgent operator notice a turn showed at least once stays
//! acknowledgeable while it waits again after a failed run; an ordinary
//! input a failed run returned to the queue answers "not told" until a
//! run takes it again.
//! MeerkatMachine decides the answer in one transition (`AcknowledgeInput`)
//! and holds the fact as one set of acknowledged input ids; the stored input
//! row keeps the time. A transport receipt is not an acknowledgement: only
//! the receiving session's member sets this fact.

use chrono::{DateTime, Utc};
use meerkat_core::lifecycle::InputId;

/// Result of [`crate::MeerkatMachine::acknowledge_input`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputAcknowledgement {
    /// A run of the session had taken the input, or the input is an urgent
    /// operator notice a turn already showed, and this call acknowledged
    /// it.
    Acknowledged {
        input_id: InputId,
        acknowledged_at: DateTime<Utc>,
    },
    /// The input was already acknowledged. Nothing was touched; the time is
    /// the first acknowledgement's.
    AlreadyAcknowledged {
        input_id: InputId,
        acknowledged_at: DateTime<Utc>,
    },
    /// No run of the session holds the input: it waits in the queue (not
    /// yet taken, or returned there by a failed run and waiting again),
    /// or it ended without running. Nothing was touched. Never the answer
    /// for an urgent operator notice a turn showed at least once.
    NotTold { input_id: InputId },
    /// The input can no longer be acknowledged here: its row has left the
    /// live machine without an acknowledgement (its turn ended), or the
    /// runtime that holds it is not serving (not started, or ended).
    /// Nothing was written.
    Closed { input_id: InputId },
}

impl InputAcknowledgement {
    /// The input this answer is about.
    #[must_use]
    pub fn input_id(&self) -> &InputId {
        match self {
            Self::Acknowledged { input_id, .. }
            | Self::AlreadyAcknowledged { input_id, .. }
            | Self::NotTold { input_id }
            | Self::Closed { input_id } => input_id,
        }
    }

    /// Whether the input stands acknowledged after this call.
    #[must_use]
    pub fn acknowledged(&self) -> bool {
        matches!(
            self,
            Self::Acknowledged { .. } | Self::AlreadyAcknowledged { .. }
        )
    }
}
