//! Alerts on the stdio gating methods: `meta/gating/alerts`, and the branch
//! of `meta/gating/decide` whose `pending_id` names an alert
//! (`crate::ask_user::alerts`).
//!
//! The host reads every open alert, as it reads every open question set
//! ([`super::question_set_methods`]). A decide is the host's: `approver_id`
//! is required as for every `meta/gating/decide` and names who the host
//! vouches for; the acknowledgement is recorded as the host operator's,
//! device trusted, on the ingress `host`, and the host is eligible as the
//! stdio gating decide trusts its host. An alert that is no longer open is
//! answered with the decision's own refusal (`not_open`) before any field
//! of the request is read. An open alert takes one decision, `approve` with
//! the presented digest: `reject` and `escalate` decide nothing, and
//! neither does a request that carries `answers` or lacks its digest or its
//! approver: each is invalid params that name the field at fault, typed
//! (`crate::ask_user::decide_field`), and the alert takes the host's
//! corrected request.
//! The agent that raised the alert is told that it was acknowledged and
//! when, and never for whom the host vouched.

use meerkat_core::approval::ApprovalAssurance;
use meerkat_core::approval::consent::AuthenticatedApprover;
use meerkat_core::approval::decision::DecisionReference;
use meerkat_runtime::decision::{DecisionClock, DecisionRefusal, SystemDecisionClock};

use super::question_set_methods::{
    HostEligible, answered, field_invalid, invalid, refused, refused_by_decision, unread_request,
};
use super::*;
use crate::ask_user::alerts::{
    AlertAcknowledge, AlertRefusal, HeldAlert, acknowledge_alert, acknowledgement_request,
    alerts_result, held_alert, open_alerts,
};
use crate::ask_user::decide_field::{DecideField, DecideFieldInvalid, DecideFieldReason};
use crate::ask_user::{HOST_CHANNEL, QuestionSetEvent};
use crate::durable_decisions::RuntimeDecisions;
use crate::runtime::GatingDecision;

/// `meta/gating/alerts` for the host: every open alert of `decisions`,
/// soonest deadline first; none for a runtime that holds none.
pub(crate) fn gating_alerts_response(
    decisions: Option<&RuntimeDecisions>,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    if let Err(err) = parse_gating_pending_params(params) {
        return invalid(response_id, err.message());
    }
    let alerts = match decisions {
        Some(decisions) => open_alerts(decisions),
        None => Ok(Vec::new()),
    };
    match alerts {
        Ok(alerts) => answered(response_id, alerts_result(&alerts)),
        Err(error) => refused(
            response_id,
            -32603,
            format!("the alerts could not be read: {error}"),
        ),
    }
}

/// The alert the `pending_id` of a decide's `params` names in the durable
/// decisions `slot` was filled with (the host's: the slot is the process's,
/// whatever mob a request names), when it names one.
fn named_alert(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
) -> Option<(RuntimeDecisions, HeldAlert)> {
    let pending_id = params.get("pending_id").and_then(Value::as_str)?.trim();
    let decisions = slot.decisions()?;
    let alert = held_alert(&decisions, pending_id)?;
    Some((decisions, alert))
}

/// Whether a `meta/gating/decide` with `params` names an alert. Any other
/// id is not this branch's to answer.
pub(crate) fn gating_decide_names_alert(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
) -> bool {
    named_alert(slot, params).is_some()
}

/// `meta/gating/decide` for an alert, as the host: `approve` acknowledges
/// it; every other decision is invalid params that name the field.
pub(crate) fn gating_decide_alert(
    slot: &crate::ask_user::AskUserSlot,
    params: &Value,
    response_id: Value,
) -> JsonRpcResponse {
    let Some((decisions, alert)) = named_alert(slot, params) else {
        return invalid(response_id, "pending_id names no alert");
    };
    // An alert that is no longer open takes no acknowledgement, so no
    // correction either: the decision's own refusal, before any field is
    // read.
    if let Some(refusal) = alert.not_open() {
        return refused_by_decision(response_id, alert.decision_id(), refusal);
    }
    // The request is read as every gating decide is: `approver_id` is
    // required, and what it lacks is the field its refusal names.
    let request = match parse_gating_decide_params(params) {
        Ok(request) => request,
        Err(err) => return unread_request(response_id, params, err),
    };
    // An alert takes `approve` and no other decision.
    let not_taken = |sentence: &str| {
        DecideFieldInvalid::new(
            DecideField::Decision,
            DecideFieldReason::NotAccepted,
            sentence,
        )
    };
    match request.decision {
        GatingDecision::Approve => {}
        GatingDecision::Reject => {
            return field_invalid(
                response_id,
                &not_taken("an alert cannot be rejected: it is acknowledged with approve"),
            );
        }
        GatingDecision::Escalate => {
            return field_invalid(response_id, &not_taken("an alert cannot be escalated"));
        }
    }
    let presented_digest = match acknowledgement_request(params) {
        Ok(digest) => digest,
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
    // the host gave, if any. It stays there: no agent is told it.
    let vouched = format!("the host acknowledged for {}", request.approver_id);
    let reason = match request.reason {
        Some(reason) => format!("{vouched}: {reason}"),
        None => vouched,
    };
    let acknowledge = AlertAcknowledge {
        decision_id: alert.decision_id().clone(),
        presented_digest,
        attested: QuestionSetEvent {
            approver,
            channel: HOST_CHANNEL,
            event_ref,
            observed_at_ms,
            reason: Some(reason),
        },
    };
    match acknowledge_alert(&decisions, acknowledge, &HostEligible) {
        Ok(acknowledged) => answered(response_id, acknowledged.wire()),
        Err(AlertRefusal::Invalid(message)) => invalid(response_id, message),
        Err(AlertRefusal::Refused(refusal)) => {
            refused_by_decision(response_id, alert.decision_id(), refusal)
        }
        Err(AlertRefusal::NotEligible) => refused_by_decision(
            response_id,
            alert.decision_id(),
            DecisionRefusal::NotEligible,
        ),
        // The read found the alert a moment ago: it is no longer one this
        // route decides.
        Err(AlertRefusal::NotAnAlert) => {
            refused_by_decision(response_id, alert.decision_id(), DecisionRefusal::NotOpen)
        }
        Err(AlertRefusal::Failed(error)) => refused(
            response_id,
            -32603,
            format!("the alert could not be acknowledged: {error}"),
        ),
    }
}
