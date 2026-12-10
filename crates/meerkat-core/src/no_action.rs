//! An agent's declaration that it takes no action.
//!
//! A woken agent that looked at what woke it and rightly did nothing ends its
//! turn by declaring so, with a reason. The declaration is typed data from
//! end to end: the agent gives it as the arguments of the `no_action` tool,
//! the turn's owning machine records it on the open turn, and the session
//! keeps one record of it with the run's end ([`NoActionRecord`]). The run
//! itself completes like any other: its result and its terminal events are
//! unchanged and carry nothing of the declaration.
//! Nothing here is read from the model's prose.
//!
//! Two types name a reason, on purpose:
//!
//! - [`KnownNoActionReason`] names the reasons this build's agent can declare
//!   and its turn machine records. It is plumbing between the tool, the loop
//!   and the machine, and is never stored and never sent.
//! - [`NoActionReason`] is what the session's record and the run cursor
//!   carry. It is a vocabulary that may grow: a word this build does not
//!   know, written by another build, is kept as it was written and written
//!   back the same, never refused.

use serde::{Deserialize, Serialize};

/// Name of the builtin tool an agent calls to end its turn without acting.
pub const NO_ACTION_TOOL_NAME: &str = "no_action";

/// A reason this build's agent can declare and its turn machine records:
/// the reasons this build knows. The tool refuses any other word; a later
/// build may know more.
///
/// The reason is what the agent declared, not a finding of the runtime: a
/// turn that called other tools before it declared still carries the reason,
/// and the run's tool-call count says what else ran.
///
/// It has no serialized form: it travels on a tool dispatch's outcome and
/// through the turn-state handle to the machine, and nothing stores or sends
/// it. A sixth word is a new variant here and a longer [`Self::ALL`]: code
/// outside this crate that matches on a reason keeps an arm for a reason
/// it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum KnownNoActionReason {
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

impl KnownNoActionReason {
    /// Every reason this build knows, in declaration order.
    pub const ALL: &[Self] = &[
        Self::NothingToDo,
        Self::AlreadyDone,
        Self::NotAddressedToMe,
        Self::WaitingOnAnother,
        Self::Superseded,
    ];

    /// The stable snake_case word of the reason.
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

    /// The reason a word names, if this build knows the word.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|reason| reason.as_str() == word)
    }
}

impl std::fmt::Display for KnownNoActionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The reason a session records for its agent's declaration: the words this
/// build knows, and a carrier for any other word.
///
/// The vocabulary may grow. A word this build does not know decodes as
/// [`NoActionReason::Unrecognized`] with the word as it was written and is
/// written back the same, so a build that reads a record or a run cursor
/// another build wrote keeps the answer instead of failing it. Whatever the
/// word, the run completed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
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
    /// A word this build does not know, as it was written. Decoding never
    /// builds it around a word this build knows; one built that way by hand
    /// writes the same word as the known variant and is not equal to it.
    Unrecognized(String),
}

impl NoActionReason {
    /// The word as it is written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Unrecognized(word) => word,
            known => match known.known() {
                Some(reason) => reason.as_str(),
                // Unreachable: every variant but `Unrecognized` is known.
                None => "",
            },
        }
    }

    /// The reason as one of the words this build knows, or `None` for a word
    /// it does not know.
    #[must_use]
    pub const fn known(&self) -> Option<KnownNoActionReason> {
        match self {
            Self::NothingToDo => Some(KnownNoActionReason::NothingToDo),
            Self::AlreadyDone => Some(KnownNoActionReason::AlreadyDone),
            Self::NotAddressedToMe => Some(KnownNoActionReason::NotAddressedToMe),
            Self::WaitingOnAnother => Some(KnownNoActionReason::WaitingOnAnother),
            Self::Superseded => Some(KnownNoActionReason::Superseded),
            Self::Unrecognized(_) => None,
        }
    }
}

impl From<KnownNoActionReason> for NoActionReason {
    fn from(reason: KnownNoActionReason) -> Self {
        match reason {
            KnownNoActionReason::NothingToDo => Self::NothingToDo,
            KnownNoActionReason::AlreadyDone => Self::AlreadyDone,
            KnownNoActionReason::NotAddressedToMe => Self::NotAddressedToMe,
            KnownNoActionReason::WaitingOnAnother => Self::WaitingOnAnother,
            KnownNoActionReason::Superseded => Self::Superseded,
        }
    }
}

impl From<String> for NoActionReason {
    fn from(word: String) -> Self {
        match KnownNoActionReason::from_word(&word) {
            Some(reason) => reason.into(),
            None => Self::Unrecognized(word),
        }
    }
}

impl From<NoActionReason> for String {
    fn from(reason: NoActionReason) -> Self {
        match reason {
            NoActionReason::Unrecognized(word) => word,
            known => known.as_str().to_owned(),
        }
    }
}

impl std::fmt::Display for NoActionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// The schema of the vocabulary: the words this build knows, and any other
// string, which a reader keeps as a word it does not know.
#[cfg(feature = "schema")]
impl schemars::JsonSchema for NoActionReason {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "NoActionReason".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let known: Vec<&'static str> = KnownNoActionReason::ALL
            .iter()
            .copied()
            .map(KnownNoActionReason::as_str)
            .collect();
        schemars::json_schema!({
            "description": "Why the agent declared that it takes no action. The vocabulary may grow: a reader keeps a word it does not know.",
            "anyOf": [
                { "type": "string", "enum": known },
                {
                    "type": "string",
                    "description": "A word this version does not know, as it was written."
                }
            ]
        })
    }
}

/// What an agent declared when it ended its turn by declaring no action.
///
/// It stands beside a completed run and never replaces its terminal: the
/// run completed, and this says what the agent concluded.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct NoActionDeclaration {
    /// The reason the agent declared.
    pub reason: NoActionReason,
}

impl NoActionDeclaration {
    /// The declaration of `reason`.
    #[must_use]
    pub fn new(reason: impl Into<NoActionReason>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

/// The record a session keeps of ONE run that ended by declaring no action:
/// which run, by its id, and what its agent declared.
///
/// It is the one place the declaration is kept once the run is over. The
/// run's result and its terminal events are those of any completed run and
/// carry nothing of it; a caller that wants to know asks the session
/// ([`crate::Session::no_action_record`]) and compares [`Self::run_id`]
/// with the run it asks about.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoActionRecord {
    /// The run that ended by declaring.
    pub run_id: crate::lifecycle::RunId,
    /// What its agent declared.
    pub declaration: NoActionDeclaration,
}

impl NoActionRecord {
    /// The record of `run_id` ending with `declaration`.
    #[must_use]
    pub fn new(run_id: crate::lifecycle::RunId, declaration: NoActionDeclaration) -> Self {
        Self {
            run_id,
            declaration,
        }
    }

    /// This record, when it is the record of `run_id`; nothing otherwise.
    ///
    /// A record names one run. A caller that asks how a particular run
    /// ended passes that run here: a record of another run, an earlier one
    /// included, is not an answer for it.
    #[must_use]
    pub fn for_run(self, run_id: &crate::lifecycle::RunId) -> Option<Self> {
        (self.run_id == *run_id).then_some(self)
    }
}

/// Why a declaration was not recorded. The declaring call is answered with
/// one of these, typed, and the turn does not end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NoActionRefusal {
    /// A call of the same batch suspended the turn for an external callback:
    /// the turn is suspended, not ended.
    TurnSuspended,
    /// The run must answer in a required output form (structured output), so
    /// it cannot end without that answer.
    OutputFormRequired,
    /// The call was dispatched outside a round of an agent's turn: there is
    /// no turn round whose end could end the turn.
    NoTurnRound,
    /// The turn's authority does not record a declaration: a host's own
    /// turn-state handle that has no machine field for it.
    NotSupported,
    /// The turn answers a prompt a person or a caller sent: whoever sent it
    /// waits for an answer, so the turn cannot end by declaring no action.
    /// The runtime that started the turn says so
    /// ([`crate::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY`]).
    AnswersOperatorPrompt,
}

impl NoActionRefusal {
    /// The stable word of the refusal.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TurnSuspended => "turn_suspended",
            Self::OutputFormRequired => "output_form_required",
            Self::NoTurnRound => "no_turn_round",
            Self::NotSupported => "not_supported",
            Self::AnswersOperatorPrompt => "answers_operator_prompt",
        }
    }

    /// What the agent is told.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::TurnSuspended => {
                "not recorded: another call of this reply suspended the turn for an external \
                 result, so the turn is suspended, not ended; declare again when it resumes, if \
                 it still holds"
            }
            Self::OutputFormRequired => {
                "not recorded: this run must answer in its required output form, so it cannot \
                 end by declaring no action; give the answer in that form"
            }
            Self::NoTurnRound => {
                "not recorded: this call was not made in a round of a turn, so there is no turn \
                 to end"
            }
            Self::NotSupported => {
                "not recorded: this host's turn authority does not record a declaration of no \
                 action; answer in prose instead"
            }
            Self::AnswersOperatorPrompt => {
                "not recorded: this turn answers a prompt that a person or a caller sent, and \
                 they wait for an answer, so it cannot end by declaring no action; answer the \
                 prompt in prose"
            }
        }
    }

    /// The body of the declaring call's answer.
    #[must_use]
    pub fn answer(self) -> serde_json::Value {
        serde_json::json!({
            "declared": NO_ACTION_TOOL_NAME,
            "recorded": false,
            "refusal": self.as_str(),
            "message": self.message(),
        })
    }
}

/// Refuse a declaration that the path it arrived on cannot record: take the
/// declaration out of the call's outcome and answer the call with the typed
/// refusal, as an error result. Returns whether the call had declared.
///
/// Every owner of a tool call's outcome either hands its declaration to the
/// turn's machine or refuses it here; none drops it and none lets the tool's
/// own answer ("the turn ends") stand for a turn that does not end.
pub(crate) fn refuse_no_action_declaration(
    outcome: &mut crate::ops::ToolDispatchOutcome,
    refusal: NoActionRefusal,
) -> bool {
    if outcome.take_no_action_declaration().is_none() {
        return false;
    }
    let mut refused = crate::types::ToolResult::new(
        outcome.result.tool_use_id.clone(),
        refusal.answer().to_string(),
        true,
    );
    refused.settlement_failures = std::mem::take(&mut outcome.result.settlement_failures);
    outcome.result = refused;
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn every_known_reason_is_carried_as_its_stable_word() {
        for known in KnownNoActionReason::ALL.iter().copied() {
            let carried = NoActionReason::from(known);
            assert_eq!(carried.as_str(), known.as_str());
            assert_eq!(carried.known(), Some(known));
            assert_eq!(
                serde_json::to_value(&carried).unwrap(),
                serde_json::Value::String(known.as_str().to_string())
            );
            assert_eq!(
                serde_json::from_value::<NoActionReason>(serde_json::json!(known.as_str()))
                    .unwrap(),
                carried
            );
            assert_eq!(KnownNoActionReason::from_word(known.as_str()), Some(known));
        }
        assert_eq!(KnownNoActionReason::from_word("did_nothing"), None);
    }

    /// `ALL` is typed by hand, and the tool's offer and the runtime's row
    /// over every reason both read from it. This row walks the variants
    /// from the first: the match has no wildcard arm, so inside this crate
    /// a new variant does not compile until it is given its place in `ALL`
    /// and the reason that follows it, and `ALL` must hold every walked
    /// variant at its place and nothing else.
    ///
    /// The limit: the compiler asks for the new variant's arm, not for
    /// another arm to name it as what follows. A variant that no arm names
    /// is not walked, and this row does not see it missing from `ALL`.
    #[test]
    fn all_holds_every_variant_once_at_its_place() {
        use super::KnownNoActionReason::{
            AlreadyDone, NotAddressedToMe, NothingToDo, Superseded, WaitingOnAnother,
        };
        const fn place_and_next(
            reason: KnownNoActionReason,
        ) -> (usize, Option<KnownNoActionReason>) {
            match reason {
                NothingToDo => (0, Some(AlreadyDone)),
                AlreadyDone => (1, Some(NotAddressedToMe)),
                NotAddressedToMe => (2, Some(WaitingOnAnother)),
                WaitingOnAnother => (3, Some(Superseded)),
                Superseded => (4, None),
            }
        }
        let mut walked = 0;
        let mut at = Some(NothingToDo);
        while let Some(reason) = at {
            let (place, next) = place_and_next(reason);
            assert_eq!(place, walked, "{reason} is walked at its place");
            assert_eq!(
                KnownNoActionReason::ALL.get(place),
                Some(&reason),
                "`ALL` holds {reason} at its place"
            );
            walked += 1;
            at = next;
        }
        assert_eq!(
            walked,
            KnownNoActionReason::ALL.len(),
            "`ALL` holds nothing but the variants"
        );
    }

    /// A word another build wrote is kept as it was written and written back
    /// the same: never a decode failure, never one of the known words.
    #[test]
    fn a_word_this_build_does_not_know_is_kept_and_written_back() {
        let carried: NoActionReason =
            serde_json::from_value(serde_json::json!("deferred_to_owner")).unwrap();
        assert_eq!(
            carried,
            NoActionReason::Unrecognized("deferred_to_owner".to_string())
        );
        assert_eq!(carried.known(), None);
        assert_eq!(carried.as_str(), "deferred_to_owner");
        assert_eq!(
            serde_json::to_value(&carried).unwrap(),
            serde_json::json!("deferred_to_owner")
        );

        let declaration: NoActionDeclaration =
            serde_json::from_value(serde_json::json!({"reason": "deferred_to_owner"})).unwrap();
        assert_eq!(
            serde_json::to_value(&declaration).unwrap(),
            serde_json::json!({"reason": "deferred_to_owner"})
        );
    }

    /// A declaration written with a member this build does not know is read:
    /// the reason is kept and the member is ignored.
    #[test]
    fn a_declaration_with_a_member_this_build_does_not_know_is_read() {
        let declaration: NoActionDeclaration = serde_json::from_value(serde_json::json!({
            "reason": "superseded",
            "superseded_by": "another input"
        }))
        .unwrap();
        assert_eq!(
            declaration,
            NoActionDeclaration::new(KnownNoActionReason::Superseded)
        );
    }

    #[test]
    fn a_refused_declaration_is_taken_out_and_answered_typed() {
        let mut outcome =
            crate::ops::ToolDispatchOutcome::sync_result(crate::types::ToolResult::new(
                "call-1".to_string(),
                r#"{"declared":"no_action","turn":"ends"}"#.to_string(),
                false,
            ))
            .with_no_action_declaration(KnownNoActionReason::NothingToDo);
        assert_eq!(
            outcome.no_action_declaration(),
            Some(KnownNoActionReason::NothingToDo)
        );
        assert!(refuse_no_action_declaration(
            &mut outcome,
            NoActionRefusal::TurnSuspended
        ));
        assert_eq!(outcome.no_action_declaration(), None);
        assert!(outcome.session_effects.is_empty());
        assert!(outcome.result.is_error);
        assert_eq!(outcome.result.tool_use_id, "call-1");
        let body: serde_json::Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(body["recorded"], false);
        assert_eq!(body["refusal"], "turn_suspended");
        assert!(
            body.get("turn").is_none(),
            "a refused declaration ends nothing"
        );

        // A call that declared nothing is left as it is.
        let mut untouched = crate::ops::ToolDispatchOutcome::sync_result(
            crate::types::ToolResult::new("call-2".to_string(), "ok".to_string(), false),
        );
        assert!(!refuse_no_action_declaration(
            &mut untouched,
            NoActionRefusal::NoTurnRound
        ));
        assert!(!untouched.result.is_error);
    }
}
