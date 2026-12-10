//! Alerts on the Console: the `meta/gating/alerts` read, and the branch of
//! `meta/gating/decide` whose `pending_id` names an alert
//! (`crate::ask_user::alerts`).
//!
//! An alert is its raising member's, exactly as a question set is its
//! asking member's ([`super::question_sets`]), and this module applies that
//! module's rules to it, check for check.
//!
//! The read lists the open alerts whose raising member the caller may see,
//! by the rule the `meta/gating/pending` read applies to an entry's origin
//! ([`gating_origin_visible`]): an alert of a member private to someone
//! else is not listed, and a caller who may see none reads an empty list,
//! with no count of what is not shown.
//!
//! The decide keeps, in order, every check of an approval's decide. The
//! arm refuses a request that names an approver before it branches. Then:
//! an alert the read would not list to the caller is not this branch's to
//! answer: the arm goes on as for an id that is not pending, so the caller
//! cannot tell such an alert from an id that names nothing. For an alert
//! the caller may see, the caller must be a verified person
//! ([`ConsoleApprovalDecider`], `approver_unauthenticated`). An alert that
//! is no longer open is then answered with the decision's own refusal
//! (`not_open`), before any field of the request is read. An open alert
//! takes one decision, `approve` with the presented digest and nothing
//! else: that is the acknowledgement. `reject`, `deny` and `escalate`
//! decide nothing, and neither does a request that carries `answers` or
//! lacks its digest: each is invalid params that name the field at fault,
//! typed ([`crate::ask_user::decide_field`]), the alert is as it was held,
//! and it takes the corrected request. A request on another digest than
//! the alert's is refused before anything is recorded for it
//! (`subject_changed`, typed, in the form the decision methods give it).
//! The acknowledgement is then handed to the
//! decision owner ([`crate::ask_user::alerts::acknowledge_alert`]) as one
//! attested human decision: person authenticated, in the login it was made
//! in, on the ingress `console`, at the time this route observed it. The
//! checks an approval's decide makes under the access fence are the
//! eligibility the owner checks when the decision commits
//! ([`FencedPerson`]), with the fence held through that call. A person who
//! is no longer shown the raising member then is answered as at the start:
//! as for an id that is not pending.
//!
//! What the route records is the person's own act. That the Console listed
//! or drew an alert is recorded nowhere and reaches no agent.

use std::sync::OnceLock;

use meerkat_core::approval::ApprovalAssurance;
use meerkat_core::approval::consent::AuthenticatedApprover;
use meerkat_core::approval::decision::{DecisionIngress, DecisionReference};
use meerkat_runtime::decision::{DecisionClock, SystemDecisionClock};

use super::question_sets::{
    FencedPerson, Ineligible, field_invalid, internal_error, requested_decision,
};
use super::*;
use crate::ask_user::alerts::{
    AlertAcknowledge, AlertRefusal, HeldAlert, acknowledge_alert, acknowledgement_request,
    alerts_result, held_alert, open_alerts,
};
use crate::ask_user::decide_field::{DecideField, DecideFieldInvalid, DecideFieldReason};
use crate::ask_user::{CONSOLE_CHANNEL, QuestionSetEvent, refused_answer};
use crate::durable_decisions::{DecisionEventBinding, RuntimeDecisions};

/// `meta/gating/alerts`: the open alerts of the runtime's members the
/// caller may see, soonest deadline first.
pub(super) fn list(
    runtime: &MobRuntime,
    access_view: Option<&AccessView>,
    response_id: Value,
) -> Value {
    // A caller who cannot be told yet whose an alert is asks again,
    // whatever alerts are open.
    if gating_origins_not_read(access_view) {
        return response_value(response_id, None, Some(gating_origins_not_read_error()));
    }
    let alerts = match runtime.ask_user_slot().decisions() {
        Some(decisions) => open_alerts(&decisions),
        None => Ok(Vec::new()),
    };
    match alerts {
        Ok(alerts) => response_value(
            response_id,
            Some(alerts_result(alerts.iter().filter(|alert| {
                gating_origin_visible(access_view, alert.asker(), Some(alert.created_at_ms()))
            }))),
            None,
        ),
        Err(error) => internal_error(
            response_id,
            format!("the alerts could not be read: {error}"),
        ),
    }
}

/// The alert `pending_id` names in the runtime's durable decisions, when it
/// names one. Any other id, a decision of another kind included, is not
/// this branch's.
pub(super) fn named(
    runtime: &MobRuntime,
    pending_id: &str,
) -> Option<(RuntimeDecisions, HeldAlert)> {
    let decisions = runtime.ask_user_slot().decisions()?;
    let alert = held_alert(&decisions, pending_id)?;
    Some((decisions, alert))
}

/// `meta/gating/decide` for the alert `alert`, after the arm refused a
/// request that names an approver: see the module documentation. `None`
/// for an alert that is not the caller's to know of: the arm then answers
/// the request as it answers an id that is not pending.
#[allow(clippy::too_many_arguments)]
pub(super) async fn decide(
    decisions: RuntimeDecisions,
    alert: HeldAlert,
    params: &Value,
    response_id: Value,
    access: Option<&AccessController>,
    access_view: Option<&AccessView>,
    governance: &ConsoleSendGovernance,
    authenticated_principal: Option<&str>,
    absent: &ConsoleAbsentNames,
) -> Option<Value> {
    // The raising member is judged by the read's own rule: an alert the
    // read does not list to the caller is not one it decides by its id. (A
    // caller who cannot be told yet whose an alert is was answered by the
    // arm before it came here.)
    if !gating_origin_visible(access_view, alert.asker(), Some(alert.created_at_ms())) {
        return None;
    }
    let Some(decider) =
        ConsoleApprovalDecider::of(governance, authenticated_principal, access_view, absent)
    else {
        return Some(approver_unauthenticated_rpc_error(response_id));
    };
    // An alert that is no longer open takes no acknowledgement, so no
    // correction either: the decision's own refusal, before any field is
    // read.
    if let Some(refusal) = alert.not_open() {
        return Some(refused_answer(&response_id, alert.decision_id(), refusal));
    }
    // An alert takes `approve` and no other decision.
    let not_taken = |sentence: &str| {
        DecideFieldInvalid::new(
            DecideField::Decision,
            DecideFieldReason::NotAccepted,
            sentence,
        )
    };
    match requested_decision(params) {
        Ok(GatingDecision::Approve) => {}
        Ok(GatingDecision::Reject) => {
            return Some(field_invalid(
                response_id,
                &not_taken("an alert cannot be rejected: it is acknowledged with approve"),
            ));
        }
        Ok(GatingDecision::Escalate) => {
            return Some(field_invalid(
                response_id,
                &not_taken("an alert cannot be escalated"),
            ));
        }
        Err(invalid) => return Some(field_invalid(response_id, &invalid)),
    }
    let presented_digest = match acknowledgement_request(params) {
        Ok(digest) => digest,
        Err(invalid) => return Some(field_invalid(response_id, &invalid)),
    };
    // A request the alert would not take is refused before anything is
    // recorded for it.
    if let Some(refusal) = alert.refuses(&presented_digest) {
        return Some(refusal_answer(response_id, &alert, refusal, None));
    }
    // The person, authenticated in the login the request was made in.
    let approver = decider
        .human
        .principal()
        .map_err(|error| error.to_string())
        .and_then(|principal| {
            AuthenticatedApprover::new(principal, ApprovalAssurance::PersonAuthenticated)
                .map_err(|error| error.to_string())
        });
    let approver = match approver {
        Ok(approver) => approver.with_authentication_scope(decider.human.authentication_scope()),
        Err(_) => return Some(approver_unauthenticated_rpc_error(response_id)),
    };
    let observed_at_ms = match SystemDecisionClock.now_ms() {
        Ok(now_ms) => now_ms,
        Err(error) => return Some(internal_error(response_id, error.to_string())),
    };
    let event = DecisionIngress::new(CONSOLE_CHANNEL).and_then(|ingress| {
        Ok((
            ingress,
            DecisionReference::new(format!("meta-console:{}", uuid::Uuid::new_v4()))?,
        ))
    });
    let (ingress, event_ref) = match event {
        Ok(event) => event,
        Err(error) => return Some(internal_error(response_id, error.to_string())),
    };
    // The event is bound to its decision durably before the decide input.
    match decisions
        .bind_event(&ingress, &event_ref, alert.decision_id())
        .await
    {
        Ok(DecisionEventBinding::Own) => {}
        Ok(DecisionEventBinding::Another) => {
            return Some(internal_error(
                response_id,
                "the decision event was used by another decision".to_owned(),
            ));
        }
        Err(error) => {
            return Some(internal_error(
                response_id,
                format!("the decision event could not be recorded: {error}"),
            ));
        }
    }
    // Test hook: the decide waits here, after the route's last await and
    // before the acknowledgement is handed over.
    #[cfg(test)]
    console_decide_holds::pass(alert.decision_id().as_str()).await;
    let acknowledge = AlertAcknowledge {
        decision_id: alert.decision_id().clone(),
        presented_digest,
        attested: QuestionSetEvent {
            approver,
            channel: CONSOLE_CHANNEL,
            event_ref,
            observed_at_ms,
            reason: None,
        },
    };
    // The access fence is held through the hand-off: the owner checks the
    // person again when the decision commits.
    let fence = access.map(|controller| {
        controller.decision_fence(
            Some(&decider.principal),
            access_view.and_then(AccessView::private_owner_key),
        )
    });
    let eligibility = FencedPerson {
        decider: &decider,
        fence: fence.as_ref(),
        access_view,
        asker: alert.asker(),
        asked_at_ms: alert.created_at_ms(),
        ineligible: OnceLock::new(),
    };
    let acknowledged = acknowledge_alert(&decisions, acknowledge, &eligibility);
    let ineligible = eligibility.ineligible.into_inner();
    drop(fence);
    match (acknowledged, ineligible) {
        (Ok(acknowledged), _) => Some(response_value(response_id, Some(acknowledged.wire()), None)),
        // The alert is no longer the person's to know of.
        (Err(AlertRefusal::NotEligible), Some(Ineligible::Hidden)) => None,
        (Err(refusal), Some(Ineligible::Refused(fenced))) => {
            Some(refusal_answer(response_id, &alert, refusal, Some(fenced)))
        }
        (Err(refusal), _) => Some(refusal_answer(response_id, &alert, refusal, None)),
    }
}

/// The answer to an acknowledgement of `alert` that was not taken. The
/// decision's own refusals are typed, in the form the decision methods give
/// them; a person who was not eligible when the decision committed gets the
/// refusal of the check that failed (`fenced`), as an approval's decide
/// answers it.
fn refusal_answer(
    response_id: Value,
    alert: &HeldAlert,
    refusal: AlertRefusal,
    fenced: Option<ConsoleDecideRefusal>,
) -> Value {
    match (refusal, fenced) {
        (AlertRefusal::NotEligible, Some(fenced)) => fenced.into_rpc_error(response_id),
        (AlertRefusal::NotEligible, None) => refused_answer(
            &response_id,
            alert.decision_id(),
            meerkat_runtime::decision::DecisionRefusal::NotEligible,
        ),
        (AlertRefusal::Refused(refusal), _) => {
            refused_answer(&response_id, alert.decision_id(), refusal)
        }
        // The read found the alert a moment ago: it is no longer one this
        // route decides.
        (AlertRefusal::NotAnAlert, _) => refused_answer(
            &response_id,
            alert.decision_id(),
            meerkat_runtime::decision::DecisionRefusal::NotOpen,
        ),
        (AlertRefusal::Invalid(message), _) => invalid_params(response_id, message),
        (AlertRefusal::Failed(error), _) => internal_error(
            response_id,
            format!("the alert could not be acknowledged: {error}"),
        ),
    }
}
