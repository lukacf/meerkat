//! Question sets on the stdio gating methods: `meta/gating/questions`, and
//! the branch of `meta/gating/decide` whose `pending_id` names a question
//! set (`crate::ask_user`).
//!
//! The host reads every open set, as it reads every pending approval. A
//! decide is the host's: `approver_id` is required as for every
//! `meta/gating/decide` and names who the host vouches for; the decision is
//! recorded as the host operator's, device trusted, on the ingress `host`,
//! and the host is eligible as the stdio gating decide trusts its host.
//!
//! A set that is no longer open is answered with the decision's own refusal
//! (`not_open`) before any field of the request is read. A request for an
//! open set that is at fault in one field is invalid params that name the
//! field, typed (`crate::ask_user::decide_field`): the set is as it was
//! held and takes the host's corrected request.

use meerkat_core::approval::ApprovalAssurance;
use meerkat_core::approval::consent::{
    AuthenticatedApprover, ConsentEligibility, ConsentIneligible,
};
use meerkat_core::approval::decision::{DecisionId, DecisionReference};
use meerkat_runtime::decision::{DecisionClock, DecisionRefusal, SystemDecisionClock};

use super::*;
use crate::ask_user::decide_field::{
    DecideField, DecideFieldInvalid, DecideFieldReason, absent_or_malformed,
};
use crate::ask_user::{
    HOST_CHANNEL, HeldQuestionSet, QuestionSetChoice, QuestionSetDecide, QuestionSetEvent,
    QuestionSetRefusal, answer_question_set, held_question_set, open_question_sets,
    question_set_request, question_sets_result,
};
use crate::durable_decisions::RuntimeDecisions;
use crate::runtime::GatingDecision;

/// The host's own eligibility: the stdio gating decide trusts its host.
pub(super) struct HostEligible;

impl ConsentEligibility for HostEligible {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

pub(super) fn answered(response_id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: Some(result),
        error: None,
    }
}

pub(super) fn refused(
    response_id: Value,
    code: i64,
    message: impl Into<String>,
) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(JsonRpcError {
            code,
            message: message.into(),
            data: None,
        }),
    }
}

pub(super) fn invalid(response_id: Value, message: impl std::fmt::Display) -> JsonRpcResponse {
    refused(response_id, -32602, format!("Invalid params: {message}"))
}

/// The answer to a decide of an open decision that is at fault in one
/// field: invalid params with the field's sentence, and the field as typed
/// data.
pub(super) fn field_invalid(response_id: Value, invalid: &DecideFieldInvalid) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: JSONRPC_VERSION.to_string(),
        id: response_id,
        result: None,
        error: Some(invalid.rpc_error(format!("Invalid params: {}", invalid.sentence()))),
    }
}

/// The answer to a host's decide of an open question set or alert whose
/// request could not be read as a gating decide's ([`parse_gating_decide_params`]):
/// the field the failure names, typed, or the gating decide's own answer
/// where it names none.
pub(super) fn unread_request(
    response_id: Value,
    params: &Value,
    err: GatingParamsError,
) -> JsonRpcResponse {
    let field = match &err {
        GatingParamsError::ApproverIdRequired => Some((
            DecideField::ApproverId,
            absent_or_malformed(params, "approver_id"),
        )),
        GatingParamsError::DecisionRequired => Some((
            DecideField::Decision,
            absent_or_malformed(params, "decision"),
        )),
        GatingParamsError::UnknownDecision(_) => {
            Some((DecideField::Decision, DecideFieldReason::NotAccepted))
        }
        GatingParamsError::ReasonMustBeString => {
            Some((DecideField::Reason, DecideFieldReason::Malformed))
        }
        _ => None,
    };
    match field {
        Some((field, reason)) => field_invalid(
            response_id,
            &DecideFieldInvalid::new(field, reason, err.message()),
        ),
        None => JsonRpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: response_id,
            result: None,
            error: Some(gating_decide_rpc_error(err)),
        },
    }
}

/// `meta/gating/questions` for the host: every open question set of
/// `decisions`, soonest deadline first; none for a runtime that holds none.
pub(crate) fn gating_questions_response(
    decisions: Option<&RuntimeDecisions>,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    if let Err(err) = parse_gating_pending_params(params) {
        return invalid(response_id, err.message());
    }
    let sets = match decisions {
        Some(decisions) => open_question_sets(decisions),
        None => Ok(Vec::new()),
    };
    match sets {
        Ok(sets) => answered(response_id, question_sets_result(&sets)),
        Err(error) => refused(
            response_id,
            -32603,
            format!("the question sets could not be read: {error}"),
        ),
    }
}

/// The question set the `pending_id` of a decide's `params` names in the
/// durable decisions `slot` was filled with (the host's: the slot is the
/// process's, whatever mob a request names), when it names one.
fn named_question_set(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
) -> Option<(RuntimeDecisions, HeldQuestionSet)> {
    let pending_id = params.get("pending_id").and_then(Value::as_str)?.trim();
    let decisions = slot.decisions()?;
    let set = held_question_set(&decisions, pending_id)?;
    Some((decisions, set))
}

/// Whether a `meta/gating/decide` with `params` names a question set. Any
/// other id, a decision of another kind included, is the gating owner's to
/// answer, as an unknown pending id.
pub(crate) fn gating_decide_names_question_set(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
) -> bool {
    named_question_set(slot, params).is_some()
}

/// `meta/gating/decide` for a question set, as the host: `approve` with
/// `answers` answers it, `reject` or `deny` dismisses it.
pub(crate) fn gating_decide_question_set(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let Some((decisions, set)) = named_question_set(slot, params) else {
        return invalid(response_id, "pending_id names no question set");
    };
    // A set that is no longer open takes no decision, so no correction
    // either: the decision's own refusal, before any field is read.
    if let Some(refusal) = set.not_open() {
        return refused_by_decision(response_id, set.decision_id(), refusal);
    }
    // The request is read as every gating decide is: `approver_id` is
    // required, and what it lacks is the field its refusal names.
    let request = match parse_gating_decide_params(params) {
        Ok(request) => request,
        Err(err) => return unread_request(response_id, params, err),
    };
    let choice = match request.decision {
        GatingDecision::Approve => QuestionSetChoice::Answer,
        GatingDecision::Reject => QuestionSetChoice::Dismiss,
        GatingDecision::Escalate => {
            return field_invalid(
                response_id,
                &DecideFieldInvalid::new(
                    DecideField::Decision,
                    DecideFieldReason::NotAccepted,
                    "a question set cannot be escalated",
                ),
            );
        }
    };
    let (verdict, presented_digest) = match question_set_request(choice, params) {
        Ok(request) => request,
        Err(field) => return field_invalid(response_id, &field),
    };
    let operator = decisions
        .realm()
        .ok_or_else(|| "the runtime names no realm".to_owned())
        .and_then(crate::durable_decisions::local_operator_principal)
        .and_then(|principal| {
            AuthenticatedApprover::new(principal, ApprovalAssurance::DeviceTrusted)
                .map_err(|error| error.to_string())
        });
    let approver = match operator {
        Ok(approver) => approver,
        Err(error) => {
            return refused(
                response_id,
                -32603,
                format!("the host cannot be named as the decider: {error}"),
            );
        }
    };
    let observed_at_ms = match SystemDecisionClock.now_ms() {
        Ok(now_ms) => now_ms,
        Err(error) => return refused(response_id, -32603, error.to_string()),
    };
    let event_ref = match DecisionReference::new(format!("meta-gating:{}", uuid::Uuid::new_v4())) {
        Ok(event_ref) => event_ref,
        Err(error) => return refused(response_id, -32603, error.to_string()),
    };
    // Who the host vouches for is kept with the evidence, with the reason
    // the host gave, if any.
    let vouched = format!("the host answered for {}", request.approver_id);
    let reason = match request.reason {
        Some(reason) => format!("{vouched}: {reason}"),
        None => vouched,
    };
    let decide = QuestionSetDecide {
        decision_id: set.decision_id().clone(),
        verdict,
        presented_digest,
        attested: QuestionSetEvent {
            approver,
            channel: HOST_CHANNEL,
            event_ref,
            observed_at_ms,
            reason: Some(reason),
        },
    };
    match answer_question_set(&decisions, decide, &HostEligible) {
        Ok(decided) => answered(response_id, decided.wire()),
        Err(QuestionSetRefusal::Field(field)) => field_invalid(response_id, &field),
        Err(QuestionSetRefusal::Invalid(message)) => invalid(response_id, message),
        Err(QuestionSetRefusal::Refused(refusal)) => {
            refused_by_decision(response_id, set.decision_id(), refusal)
        }
        Err(QuestionSetRefusal::NotEligible) => {
            refused_by_decision(response_id, set.decision_id(), DecisionRefusal::NotEligible)
        }
        // The read found the set a moment ago: it is no longer one this
        // route decides.
        Err(QuestionSetRefusal::NotAQuestionSet) => {
            refused_by_decision(response_id, set.decision_id(), DecisionRefusal::NotOpen)
        }
        Err(QuestionSetRefusal::Failed(error)) => refused(
            response_id,
            -32603,
            format!("the question set could not be decided: {error}"),
        ),
    }
}

/// The decision's own refusal of a decide, in the typed form the decision
/// methods give it (`data.kind = "decision_refused"` with the refusal).
pub(super) fn refused_by_decision(
    response_id: Value,
    decision_id: &DecisionId,
    refusal: DecisionRefusal,
) -> JsonRpcResponse {
    let answer = crate::ask_user::refused_answer(&response_id, decision_id, refusal);
    serde_json::from_value(answer).unwrap_or_else(|error| {
        refused(
            response_id,
            -32603,
            format!("the decision's refusal could not be encoded: {error}"),
        )
    })
}
