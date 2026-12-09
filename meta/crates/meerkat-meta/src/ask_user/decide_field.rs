//! A `meta/gating/decide` request that is at fault in one of its fields.
//!
//! A decide of an open question set ([`super`]) or of an open alert
//! ([`super::alerts`]) that is not taken because of one field of the
//! request is refused as invalid params, with its sentence, and names that
//! field as typed data ([`DecideFieldInvalid::data`]): the kind
//! [`DECISION_FIELD_INVALID_KIND`], the field ([`DecideField`]) and the rule
//! it breaks ([`DecideFieldReason`]). Nothing is recorded on the decision for
//! such a request (the Console's audit log lists the refused request, as it
//! lists every refused change) and the decision stays as it was held, so
//! the same decision takes the corrected request.
//!
//! A route answers so only for a decision that was open when the route read
//! it, and only to a caller it lets decide. A decision that is no longer
//! open, and a caller who may not decide, are answered before any field of
//! the request is read, and their refusals name none. A fault that is not
//! one field's (a rule this build does not know, evidence that cannot be
//! built) keeps its sentence and names no field: it is never guessed.

use meerkat_core::approval::decision::Sha256Digest;
use meerkat_core::ask_user::AskUserInvalid;
use serde::Serialize;
use serde_json::{Value, json};

use crate::rpc::JsonRpcError;

/// The `data.kind` of a refusal that names one field of a decide request.
pub(crate) const DECISION_FIELD_INVALID_KIND: &str = "decision_field_invalid";

/// JSON-RPC invalid params.
const INVALID_PARAMS: i64 = -32602;

/// The field of a `meta/gating/decide` request a refusal names, tagged by
/// its `name`. Closed: a field is added here with the wire's documentation
/// and both SDKs' vocabularies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "name", rename_all = "snake_case")]
pub(crate) enum DecideField {
    /// `decision`.
    Decision,
    /// `presented_digest`.
    PresentedDigest,
    /// `answers`, the list as a whole.
    Answers,
    /// The entry of `answers` that answers the question `question_id`, as
    /// the request names it.
    Answer { question_id: String },
    /// `approver_id`, which the stdio host's request carries.
    ApproverId,
    /// `reason`, which the stdio host's request may carry.
    Reason,
}

/// The rule the named field breaks. Closed, as [`DecideField`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DecideFieldReason {
    /// The request does not carry the field.
    Required,
    /// The field's value is not of the form the field takes.
    Malformed,
    /// The decision does not take the field, or not this value of it.
    NotAccepted,
    /// The answers answer no question.
    NoAnswers,
    /// The answer names a question the set does not have.
    UnknownQuestion,
    /// The question is answered twice.
    RepeatedQuestion,
    /// The answer says `unanswered`: a skipped question is left out.
    UnansweredGiven,
    /// The answer names a choice its question does not have.
    UnknownChoice,
    /// A written answer to a question that accepts none.
    FreeTextNotAllowed,
    /// A written answer that is empty once trimmed.
    EmptyFreeText,
    /// A written answer longer than its bound.
    FreeTextTooLong,
}

/// One field of a decide request that an open decision does not take as it
/// is: the field, the rule it breaks, and the sentence that says so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecideFieldInvalid {
    field: DecideField,
    reason: DecideFieldReason,
    sentence: String,
}

impl DecideFieldInvalid {
    /// `field` breaks the rule `reason`, in the words of `sentence`.
    pub(crate) fn new(
        field: DecideField,
        reason: DecideFieldReason,
        sentence: impl Into<String>,
    ) -> Self {
        Self {
            field,
            reason,
            sentence: sentence.into(),
        }
    }

    /// The field of `answers` the rule `error` names, when the rule is one
    /// of a person's answers. `None` for every other rule (one of a
    /// question set or of a timeout, or one this build does not know): it
    /// names no field of an answer.
    pub(crate) fn of_answers(error: &AskUserInvalid) -> Option<Self> {
        let (field, reason) = match error {
            AskUserInvalid::NoAnswers => (DecideField::Answers, DecideFieldReason::NoAnswers),
            AskUserInvalid::UnknownQuestion { question_id } => {
                (answer_to(question_id), DecideFieldReason::UnknownQuestion)
            }
            AskUserInvalid::RepeatedQuestion { question_id } => {
                (answer_to(question_id), DecideFieldReason::RepeatedQuestion)
            }
            AskUserInvalid::UnansweredGiven { question_id } => {
                (answer_to(question_id), DecideFieldReason::UnansweredGiven)
            }
            AskUserInvalid::UnknownChoice { question_id, .. } => {
                (answer_to(question_id), DecideFieldReason::UnknownChoice)
            }
            AskUserInvalid::FreeTextNotAllowed { question_id } => (
                answer_to(question_id),
                DecideFieldReason::FreeTextNotAllowed,
            ),
            AskUserInvalid::EmptyFreeText { question_id } => {
                (answer_to(question_id), DecideFieldReason::EmptyFreeText)
            }
            AskUserInvalid::FreeTextTooLong { question_id, .. } => {
                (answer_to(question_id), DecideFieldReason::FreeTextTooLong)
            }
            _ => return None,
        };
        Some(Self::new(field, reason, error.to_string()))
    }

    /// The sentence that says what is wrong with the field.
    pub(crate) fn sentence(&self) -> &str {
        &self.sentence
    }

    /// The typed `data` of the refusal: the kind, the field and the rule.
    pub(crate) fn data(&self) -> Value {
        json!({
            "kind": DECISION_FIELD_INVALID_KIND,
            "field": self.field,
            "reason": self.reason,
        })
    }

    /// The JSON-RPC error of the refusal: invalid params with `message`,
    /// the route's own form of the sentence, and the typed data.
    pub(crate) fn rpc_error(&self, message: impl Into<String>) -> JsonRpcError {
        JsonRpcError {
            code: INVALID_PARAMS,
            message: message.into(),
            data: Some(self.data()),
        }
    }
}

/// The entry of `answers` for the question `question_id`.
fn answer_to(question_id: &str) -> DecideField {
    DecideField::Answer {
        question_id: question_id.to_owned(),
    }
}

/// Why a request carries no usable `name`: `required` when the field is
/// absent (or null), `malformed` when it carries a value the field does not
/// take.
pub(crate) fn absent_or_malformed(params: &Value, name: &str) -> DecideFieldReason {
    match params.get(name) {
        None | Some(Value::Null) => DecideFieldReason::Required,
        Some(_) => DecideFieldReason::Malformed,
    }
}

/// The digest a decide request presents: its `presented_digest`, the
/// `subject_digest` of `what` (the question set, the alert) as it was shown.
///
/// # Errors
/// The field, when the request carries no digest, a value that is no
/// string, or a string that is no digest. The sentence says which: a
/// value that is no string is not read as a missing one.
pub(crate) fn presented_digest(
    params: &Value,
    what: &str,
) -> Result<Sha256Digest, DecideFieldInvalid> {
    let Some(digest) = params.get("presented_digest").and_then(Value::as_str) else {
        let reason = absent_or_malformed(params, "presented_digest");
        let fault = if reason == DecideFieldReason::Malformed {
            "must be a string"
        } else {
            "required"
        };
        return Err(DecideFieldInvalid::new(
            DecideField::PresentedDigest,
            reason,
            format!("presented_digest {fault}: the subject_digest of the {what} as it was shown"),
        ));
    };
    Sha256Digest::new(digest).map_err(|error| {
        DecideFieldInvalid::new(
            DecideField::PresentedDigest,
            DecideFieldReason::Malformed,
            format!("invalid presented_digest: {error}"),
        )
    })
}
