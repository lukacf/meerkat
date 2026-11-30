//! An agent's declaration that it takes no action.
//!
//! A woken agent that looked at what woke it and rightly did nothing ends its
//! turn by declaring so, with a reason from a closed set. The declaration is
//! typed data from end to end: the agent gives it as the arguments of the
//! `no_action` tool, the turn's owning machine records it on the open turn,
//! and the run's result and terminal events carry it beside an ordinary
//! completion. Nothing here is read from the model's prose.

use serde::{Deserialize, Serialize};

/// Name of the builtin tool an agent calls to end its turn without acting.
pub const NO_ACTION_TOOL_NAME: &str = "no_action";

/// Why an agent declared that it takes no action. A closed set.
///
/// The reason is what the agent declared, not a finding of the runtime: a
/// turn that called other tools before it declared still carries the reason,
/// and the run's tool-call count says what else ran.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoActionReason {
    /// What woke the agent needs nothing done.
    NothingToDo,
    /// What it asks for has been done already.
    AlreadyDone,
    /// It is not addressed to this agent.
    NotAddressedToMe,
    /// It waits on someone or something else before this agent can act.
    WaitingOnAnother,
    /// Something newer has replaced it.
    Superseded,
}

impl NoActionReason {
    /// Every reason, in declaration order.
    pub const ALL: [Self; 5] = [
        Self::NothingToDo,
        Self::AlreadyDone,
        Self::NotAddressedToMe,
        Self::WaitingOnAnother,
        Self::Superseded,
    ];

    /// The stable snake_case word, equal to the serialized form.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NothingToDo => "nothing_to_do",
            Self::AlreadyDone => "already_done",
            Self::NotAddressedToMe => "not_addressed_to_me",
            Self::WaitingOnAnother => "waiting_on_another",
            Self::Superseded => "superseded",
        }
    }

    /// The reason a stable word names, if it names one.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.as_str() == word)
    }
}

impl std::fmt::Display for NoActionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The declaration a completed run carries when its agent ended the turn by
/// declaring no action.
///
/// It sits beside a completed terminal and never replaces it: a reader that
/// does not know the member still reads a completion.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoActionDeclaration {
    /// The reason the agent declared.
    pub reason: NoActionReason,
}

impl NoActionDeclaration {
    #[must_use]
    pub const fn new(reason: NoActionReason) -> Self {
        Self { reason }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_serializes_as_its_stable_word() {
        for reason in NoActionReason::ALL {
            assert_eq!(
                serde_json::to_value(reason).unwrap(),
                serde_json::Value::String(reason.as_str().to_string())
            );
            assert_eq!(NoActionReason::from_word(reason.as_str()), Some(reason));
        }
        assert_eq!(NoActionReason::from_word("did_nothing"), None);
    }

    #[test]
    fn an_unknown_reason_word_is_refused() {
        let refused = serde_json::from_value::<NoActionReason>(serde_json::json!("did_nothing"));
        assert!(refused.is_err(), "the reason set is closed");
    }

    #[test]
    fn a_declaration_is_one_object_with_its_reason() {
        let declaration = NoActionDeclaration::new(NoActionReason::Superseded);
        assert_eq!(
            serde_json::to_value(declaration).unwrap(),
            serde_json::json!({"reason": "superseded"})
        );
    }
}
