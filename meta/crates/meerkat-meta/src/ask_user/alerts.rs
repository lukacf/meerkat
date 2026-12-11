//! Alerts a member raises to a person (`alert_user`).
//!
//! Core owns the tool and its vocabulary (`meerkat_core::alert_user`) and
//! the decision kind that holds a pending alert
//! (`meerkat_runtime::alert_user`, kind `alert_user.alert`): the decision's
//! machine owns the whole lifecycle of an alert, and this module keeps no
//! state of its own. Meta is the host, by the rules of the questions a
//! member asks a person (the parent module), part for part:
//!
//! - **Mount.** The tool is put on a member build where and when
//!   `ask_user` is (`AskUserSlot::mount`), and nowhere else; a profile's
//!   `tools.deny` may name it on every member build.
//! - **Surface.** A call reads the same late-bound surface and passes the
//!   same gates as a question ([`MemberAlertUserHost`]): it answers
//!   `no_human_surface` at once, holding nothing, where a question would,
//!   and otherwise the alert is held and the call answers `raised` with the
//!   alert's id (the decision's id) and its deadline.
//! - **Read.** `open_alerts` lists the open alerts, soonest deadline
//!   first, for `meta/gating/alerts`: a read of its own, so a reader of the
//!   question sets never meets an alert.
//! - **Acknowledge.** `acknowledge_alert` is the one hand-off of a
//!   person's acknowledgement to the decision owner, for the alert branch
//!   of `meta/gating/decide` on the Console and on stdio. An alert takes
//!   one decision: an approval that carries no answer. That approval is the
//!   acknowledgement: who gave it, the digest of what they were shown and
//!   when are the decision's own human evidence. Showing an alert is never
//!   recorded as reading it. A request for an open alert that is at fault
//!   in one field names that field, typed (`decide_field`), as a question
//!   set's does; an alert that is no longer open is answered with the
//!   decision's own refusal before any field is read.
//! - **Notice.** The kind's executor is driven beside the questions'
//!   (`spawn_member_decisions_driver`); the end of an alert reaches the
//!   member that raised it as a keyed send (key [`alert_user_notice_key`])
//!   whose body is the typed result ([`alert_user_result_input`]):
//!   acknowledged with its time, timed out, or withdrawn. The result names
//!   the alert and never who acknowledged it.
//! - **End of the raiser.** When a member private to a person ends, the
//!   open alerts it raised are withdrawn with its open question sets.

use async_trait::async_trait;
use meerkat_core::alert_user::{
    ALERT_USER_RESULT_INPUT, AlertUserHost, AlertUserOutcome, AlertUserRefusal, AlertUserRequest,
    AlertUserResult,
};
use meerkat_core::approval::ApprovalConsentDeliveryState;
use meerkat_core::approval::consent::ConsentEligibility;
use meerkat_core::approval::decision::{
    AttestedDecision, DECISION_PAGE_MAX, DecisionId, DecisionIngress, DecisionListFilter,
    DecisionPhase, DecisionReference, PresentationAudience, PresentationRecord, Sha256Digest,
    StoredDecision,
};
use meerkat_runtime::alert_user::{
    ALERT_USER_ALERT_KIND, AlertUserBody, AlertUserError, AlertUserHold, AlertUserNotice,
    AlertUserNotices, alert_user_alert_kind, alert_user_result_of, attest_alert_user_acknowledged,
    hold_alert_user,
};
use meerkat_runtime::decision::{DecisionError, DecisionRefusal};
use serde::Serialize;
use serde_json::{Value, json};

use super::decide_field::{self, DecideField, DecideFieldInvalid, DecideFieldReason};
use super::{AskUserSlot, MemberKeyedNotices, QuestionSetEvent, asker_requester, is_decision_id};
use crate::durable_decisions::RuntimeDecisions;

/// The boxed `Send` future an `#[async_trait]` method returns. The keyed
/// notices below name it where they write such a method out by hand.
type BoxedSend<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The `kind` of an acknowledged alert in a `meta/gating/decide` result.
pub const ALERT_RESULT_KIND: &str = "alert";

/// The note of a `raised` result where the runtime's Console refuses every
/// caller (it requires sign-in and trusts no signing key). The alert is
/// held there as on any Console, because the program that embeds the
/// gateway can read and acknowledge it, so the outcome stays `raised`; what
/// the raising agent's model reads says who can acknowledge and until when,
/// in place of the stock note. It says that the Console cannot show the
/// alert to a person, never that nobody can acknowledge it, and it names no
/// person.
const RAISED_WHERE_THE_CONSOLE_ADMITS_NOBODY: &str = "The host holds this alert. No person can see it in this host's Console as it is \
     configured: it requires sign-in and trusts no signing key, so it admits nobody. The \
     program that embeds this gateway may still acknowledge it over its own connection. This \
     call does not wait: the alert's end arrives once, as an `alert_user_result` input with \
     this `alert_id`, and if nobody acknowledged it by `acknowledge_by` that input says \
     `timed_out`.";

/// The key the notice of the decision `decision_id` is sent under: a notice
/// asked for twice is delivered once.
pub fn alert_user_notice_key(decision_id: &str) -> String {
    format!("alert-user:{decision_id}")
}

/// The input that carries `result` to the member that raised the alert:
/// the label [`ALERT_USER_RESULT_INPUT`] on a line of its own, then the
/// typed result as one JSON document. The one encoding of a result as an
/// input.
///
/// # Errors
/// The encoder's, which a typed result does not raise.
pub fn alert_user_result_input(result: &AlertUserResult) -> Result<String, serde_json::Error> {
    Ok(format!(
        "{ALERT_USER_RESULT_INPUT}\n{}",
        serde_json::to_string(result)?
    ))
}

/// Where one member's `alert_user` calls go: see the module documentation.
pub struct MemberAlertUserHost {
    slot: AskUserSlot,
    /// The mob the member is a member of.
    mob_id: String,
    /// The member's identity: what an alert's `origin.identity` carries,
    /// and the name its notice is sent to.
    asker: String,
}

impl std::fmt::Debug for MemberAlertUserHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MemberAlertUserHost")
            .field("mob_id", &self.mob_id)
            .field("asker", &self.asker)
            .finish_non_exhaustive()
    }
}

impl MemberAlertUserHost {
    /// The host the `alert_user` tool of a member build raises through: of
    /// the mob and the member the build's own binding names, reading `slot`
    /// at each call, as the member's `ask_user` host does.
    pub(crate) fn of(slot: &AskUserSlot, binding: &meerkat_core::MobMemberBinding) -> Self {
        Self {
            slot: slot.clone(),
            mob_id: binding.mob_id.clone(),
            asker: crate::member_comms_id::logical_memory_identity(&binding.member),
        }
    }
}

/// The refusal of a hold the decision owner or the kind's code refused.
fn hold_refusal(error: AlertUserError) -> AlertUserRefusal {
    match error {
        AlertUserError::Invalid(reason) => AlertUserRefusal::Invalid(reason),
        AlertUserError::Decision(DecisionError::Refused {
            refusal: DecisionRefusal::HoldConflict,
            ..
        }) => AlertUserRefusal::Invalid(
            "this call raised another alert before: raise a new alert in a new call".to_owned(),
        ),
        other => AlertUserRefusal::Failed(other.to_string()),
    }
}

#[async_trait]
impl AlertUserHost for MemberAlertUserHost {
    async fn raise(
        &self,
        request: AlertUserRequest<'_>,
    ) -> Result<AlertUserResult, AlertUserRefusal> {
        // The gates of a question, in its order: a person can be alerted
        // exactly where a person can be asked.
        let Some(surface) = self.slot.surface() else {
            return Ok(AlertUserResult::no_human_surface());
        };
        if !surface.shows_questions() {
            return Ok(AlertUserResult::no_human_surface());
        }
        if !surface.routes_answers_to(&self.mob_id, &self.asker) {
            return Ok(AlertUserResult::no_human_surface());
        }
        let Some(requester) = asker_requester(&self.mob_id, &self.asker) else {
            return Err(AlertUserRefusal::Failed(
                "the raising agent cannot be named as a requester".to_owned(),
            ));
        };
        let now_ms = surface
            .clock
            .now_ms()
            .map_err(|error| AlertUserRefusal::Failed(error.to_string()))?;
        let held = hold_alert_user(
            surface.decisions.owner(),
            now_ms,
            AlertUserHold {
                asker: self.asker.clone(),
                requester,
                text: request.text.to_owned(),
                timeout: request.timeout,
                run_id: request.run_id.clone(),
                call_id: request.call_id.to_owned(),
            },
        )
        .map_err(hold_refusal)?;
        surface.held.notify_one();
        surface.decisions.notify_work();
        let result = alert_user_result_of(&held)
            .map_err(|error| AlertUserRefusal::Failed(error.to_string()))?;
        // The words only: the alert is held and the outcome is `raised` on
        // every Console that holds one.
        if result.outcome() == AlertUserOutcome::Raised && surface.console.refuses_every_caller() {
            return Ok(result.with_note(RAISED_WHERE_THE_CONSOLE_ADMITS_NOBODY));
        }
        Ok(result)
    }
}

/// The notice of an ended alert goes the way the notice of an ended
/// question set goes: a keyed send to the raising member's own name, only
/// while the member that held the name when the alert was raised holds it
/// still.
impl AlertUserNotices for MemberKeyedNotices {
    fn deliver<'life0, 'life1, 'async_trait>(
        &'life0 self,
        notice: &'life1 AlertUserNotice,
    ) -> BoxedSend<'async_trait, Option<ApprovalConsentDeliveryState>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        self.deliver_boxed(notice)
    }
}

/// The body of [`MemberKeyedNotices`]'s alert notices method.
///
/// The impl above carries no `#[async_trait]`: its async method is the
/// attribute's expansion written out, and hands its body on to the method
/// of the same name here. A body is boxed in a method without lifetime
/// bounds, so the proof that its future is `Send` is made once for the
/// crate; under the bounds of the trait's method the compiler makes it
/// again for every method. A method added to that impl as an `async fn`
/// does not compile: write it in the same two parts.
impl MemberKeyedNotices {
    fn deliver_boxed<'a>(
        &'a self,
        notice: &'a AlertUserNotice,
    ) -> BoxedSend<'a, Option<ApprovalConsentDeliveryState>> {
        Box::pin(async move {
            self.deliver_keyed(
                &notice.decision_id,
                &notice.asker,
                &alert_user_notice_key(notice.decision_id.as_str()),
                alert_user_result_input(&notice.result),
            )
            .await
        })
    }
}

/// Test builds only: hold the alert the member `asker` of the mob `mob_id`
/// raises with `text` in the call `call_id` of a run of its own, for an
/// hour, exactly as [`MemberAlertUserHost`] holds one once its gates passed.
#[cfg(test)]
pub(crate) fn hold_alert_for_tests(
    decisions: &RuntimeDecisions,
    mob_id: &str,
    asker: &str,
    text: &str,
    call_id: &str,
) -> Result<StoredDecision, AlertUserError> {
    use meerkat_runtime::decision::DecisionClock;
    let requester = asker_requester(mob_id, asker).ok_or_else(|| {
        AlertUserError::Invalid("the raising agent cannot be named as a requester".to_owned())
    })?;
    let now_ms = crate::durable_decisions::EntryTimeClock
        .now_ms()
        .map_err(|error| AlertUserError::Invalid(error.to_string()))?;
    let held = hold_alert_user(
        decisions.owner(),
        now_ms,
        AlertUserHold {
            asker: asker.to_owned(),
            requester,
            text: text.to_owned(),
            timeout: std::time::Duration::from_hours(1),
            run_id: meerkat_core::RunId::new(),
            call_id: call_id.to_owned(),
        },
    )?;
    decisions.notify_work();
    Ok(held)
}

/// Whether `decisions` hold a decision of the kind, open or ended. A count
/// the store cannot give counts as one that does.
pub(super) fn holds_an_alert(decisions: &RuntimeDecisions) -> bool {
    let Ok(kind) = alert_user_alert_kind() else {
        return true;
    };
    decisions
        .owner()
        .count(&DecisionListFilter::default().with_kind(kind))
        .map_or(true, |count| count > 0)
}

/// One held alert: its decision and the body it holds.
#[derive(Debug, Clone)]
pub(crate) struct HeldAlert {
    row: StoredDecision,
    body: AlertUserBody,
}

/// An alert as `meta/gating/alerts` lists it.
#[derive(Serialize)]
struct WireAlert<'a> {
    pending_id: &'a str,
    origin: WireOrigin<'a>,
    text: &'a str,
    created_at_ms: u64,
    deadline_at_ms: u64,
    subject_digest: String,
}

#[derive(Serialize)]
struct WireOrigin<'a> {
    identity: &'a str,
}

impl HeldAlert {
    /// The alert `row` holds. The match on the decision's kind is closed:
    /// only `alert_user.alert` is one, and a body of that kind this version
    /// cannot read is none either.
    fn of(row: StoredDecision) -> Result<Self, AlertRefusal> {
        match row.descriptor.kind.as_str() {
            ALERT_USER_ALERT_KIND => {}
            _ => return Err(AlertRefusal::NotAnAlert),
        }
        let body = AlertUserBody::of(&row).map_err(|_| AlertRefusal::NotAnAlert)?;
        Ok(Self { row, body })
    }

    /// The raising member's identity.
    pub(crate) fn asker(&self) -> &str {
        &self.body.asker
    }

    /// The decision that holds the alert.
    pub(crate) fn decision_id(&self) -> &DecisionId {
        &self.row.decision_id
    }

    /// When the alert was raised: the clock reading of its hold, in UNIX
    /// milliseconds.
    pub(crate) fn created_at_ms(&self) -> u64 {
        self.row.descriptor.created_at_ms
    }

    /// The decision's refusal of an alert that, as this read found it, is
    /// no longer open (`not_open`: a read that finds an alert past its
    /// deadline records its expiry). A route asks before it reads any field
    /// of a request: an alert that takes no acknowledgement takes no
    /// correction either, so the refusal of a request for it names no field.
    pub(crate) fn not_open(&self) -> Option<DecisionRefusal> {
        (self.row.state.phase != DecisionPhase::Open).then_some(DecisionRefusal::NotOpen)
    }

    /// Why the alert, as this read found it, would not take an
    /// acknowledgement on the digest `presented`: the refusal the decision
    /// itself gives a decide of an alert that is no longer open
    /// ([`Self::not_open`]) or on another digest than the alert's
    /// (`subject_changed`). A route asks before it records anything for a
    /// request; the hand-off decides again.
    pub(crate) fn refuses(&self, presented: &Sha256Digest) -> Option<AlertRefusal> {
        if let Some(refusal) = self.not_open() {
            return Some(AlertRefusal::Refused(refusal));
        }
        if *presented != self.row.descriptor.subject_digest {
            return Some(AlertRefusal::Refused(DecisionRefusal::SubjectChanged));
        }
        None
    }

    /// The alert as `meta/gating/alerts` lists it.
    pub(crate) fn wire(&self) -> Value {
        serde_json::to_value(WireAlert {
            pending_id: self.row.decision_id.as_str(),
            origin: WireOrigin {
                identity: &self.body.asker,
            },
            text: &self.body.text,
            created_at_ms: self.row.descriptor.created_at_ms,
            deadline_at_ms: self.row.descriptor.deadline_at_ms,
            subject_digest: self.row.descriptor.subject_digest.to_string(),
        })
        .unwrap_or(Value::Null)
    }
}

/// The result of `meta/gating/alerts` over `alerts`.
pub(crate) fn alerts_result<'a>(alerts: impl IntoIterator<Item = &'a HeldAlert>) -> Value {
    json!({
        "alerts": alerts.into_iter().map(HeldAlert::wire).collect::<Vec<_>>(),
    })
}

/// Every alert `owner` holds that `filter` selects, in the store's order. A
/// row this version cannot read is left out.
fn alerts_of(
    owner: &meerkat_runtime::decision::DurableDecisionService,
    filter: &DecisionListFilter,
) -> Result<Vec<HeldAlert>, DecisionError> {
    let mut alerts = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let listing = owner.list(filter, after.as_deref(), DECISION_PAGE_MAX)?;
        for row in listing.decisions {
            if let Ok(alert) = HeldAlert::of(row) {
                alerts.push(alert);
            }
        }
        match listing.next_after {
            Some(next) if after.as_deref() != Some(next.as_str()) => after = Some(next),
            _ => break,
        }
    }
    Ok(alerts)
}

/// The open alerts of `decisions`, soonest deadline first. A row this
/// version cannot read is left out, and so is an alert whose deadline
/// passed. A runtime that keeps no durable decisions has none.
///
/// # Errors
/// The decision store's read failures.
pub(crate) fn open_alerts(decisions: &RuntimeDecisions) -> Result<Vec<HeldAlert>, DecisionError> {
    if !decisions.is_available() {
        return Ok(Vec::new());
    }
    let filter = DecisionListFilter::default()
        .with_kind(alert_user_alert_kind()?)
        .with_phase(DecisionPhase::Open);
    let mut alerts = alerts_of(decisions.owner(), &filter)?;
    // A listing reads each row at its own clock reading: an alert past its
    // deadline reads expired, and is no longer open.
    alerts.retain(|alert| alert.row.state.phase == DecisionPhase::Open);
    alerts.sort_by(|left, right| {
        left.row
            .descriptor
            .deadline_at_ms
            .cmp(&right.row.descriptor.deadline_at_ms)
            .then_with(|| {
                left.row
                    .decision_id
                    .as_str()
                    .cmp(right.row.decision_id.as_str())
            })
    });
    Ok(alerts)
}

/// The raising member of every alert `decisions` hold, open or ended, each
/// as its alert names it. A row this version cannot read names none. A
/// runtime that keeps no durable decisions has none. A read, with no rule
/// in it.
///
/// # Errors
/// The decision store's read failures.
// Read through `question_set_askers`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn alert_askers(
    decisions: &RuntimeDecisions,
) -> Result<std::collections::BTreeSet<String>, DecisionError> {
    if !decisions.is_available() {
        return Ok(std::collections::BTreeSet::new());
    }
    let filter = DecisionListFilter::default().with_kind(alert_user_alert_kind()?);
    // A candidate's read records nothing.
    let owner = decisions.owner().for_candidate_launch();
    Ok(alerts_of(&owner, &filter)?
        .into_iter()
        .map(|alert| alert.body.asker)
        .collect())
}

/// The alert the pending id `pending_id` names in `decisions`, open or
/// ended; `None` for an id that names none (not a decision id, no such
/// decision, a decision of another kind, a body this version cannot read),
/// which a decide route then answers as any unknown pending id.
pub(crate) fn held_alert(decisions: &RuntimeDecisions, pending_id: &str) -> Option<HeldAlert> {
    if !is_decision_id(pending_id) || !decisions.is_available() {
        return None;
    }
    let decision_id = DecisionId::new(pending_id.to_owned()).ok()?;
    let row = decisions.owner().get(&decision_id).ok()?;
    HeldAlert::of(row).ok()
}

/// The digest a `meta/gating/decide` request that acknowledges an alert
/// carries: the alert's `subject_digest` as the person was shown it.
///
/// # Errors
/// The field the request lacks or gets wrong, with the sentence that says
/// so, for an invalid params answer that names it: a missing or malformed
/// `presented_digest`, and `answers` (an acknowledgement carries none).
pub(crate) fn acknowledgement_request(params: &Value) -> Result<Sha256Digest, DecideFieldInvalid> {
    let digest = decide_field::presented_digest(params, "alert")?;
    if params
        .get("answers")
        .is_some_and(|answers| !answers.is_null())
    {
        return Err(DecideFieldInvalid::new(
            DecideField::Answers,
            DecideFieldReason::NotAccepted,
            "an acknowledgement of an alert carries no answers",
        ));
    }
    Ok(digest)
}

/// One person's acknowledgement of one alert, as its route hands it over.
#[derive(Debug, Clone)]
pub(crate) struct AlertAcknowledge {
    pub(crate) decision_id: DecisionId,
    /// The digest of the alert as the person was shown it.
    pub(crate) presented_digest: Sha256Digest,
    /// The authenticated event the acknowledgement arrived as: who gave it,
    /// on which ingress and channel, and when. A route builds it only after
    /// it authenticated the caller; nothing of it is read from the request.
    pub(crate) attested: QuestionSetEvent,
}

/// An alert a person acknowledged: the answer of its decide. It is the
/// alert branch's own type, never a member of a question set's result, and
/// it holds the alert's id and the time of the acknowledgement: nothing of
/// who gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub(crate) struct AlertAcknowledged {
    pub(crate) pending_id: String,
    pub(crate) decided_at_ms: u64,
}

impl AlertAcknowledged {
    /// The `meta/gating/decide` result of an acknowledged alert.
    pub(crate) fn wire(&self) -> Value {
        json!({
            "pending_id": self.pending_id,
            "kind": ALERT_RESULT_KIND,
            "outcome": "acknowledged",
            "decided_at_ms": self.decided_at_ms,
        })
    }
}

/// Why an acknowledgement of an alert was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AlertRefusal {
    /// The id names no alert: a route answers it as it answers an unknown
    /// pending id, and the decision it names, if any, is untouched.
    NotAnAlert,
    /// The request is at fault: an invalid params answer with this
    /// sentence.
    Invalid(String),
    /// The decision itself refused the acknowledgement (it is no longer
    /// open, the digest is not the alert's, ...): a route answers it typed,
    /// in the form the decision methods give a refusal
    /// ([`super::refused_answer`]).
    Refused(DecisionRefusal),
    /// The person was not eligible when the decision committed: the route
    /// that built the eligibility says why.
    NotEligible,
    /// The decision owner failed: nothing is known to be decided.
    Failed(String),
}

/// Hand one person's acknowledgement of an alert to the decision owner.
///
/// The match on the decision's kind is closed: only a decision of kind
/// `alert_user.alert` proceeds, and every other kind is
/// [`AlertRefusal::NotAnAlert`] with the decision untouched. For an alert,
/// the request is first judged as a route judges it before it records
/// anything ([`HeldAlert::refuses`]: the alert is open and the digest is
/// the alert's), so an alert that is no longer open, or one shown on
/// another digest, answers its own refusal before any evidence is built;
/// the decision is then decided for the alert's approver id as an approval
/// that carries no answer, with a presentation that shows every canonical
/// part of its rendering at the event's observed time: what the route
/// itself states of the person's act, never something a browser reported.
/// `eligibility` is checked by the owner when the decision commits.
///
/// # Errors
/// [`AlertRefusal`].
pub(crate) fn acknowledge_alert(
    decisions: &RuntimeDecisions,
    acknowledge: AlertAcknowledge,
    eligibility: &dyn ConsentEligibility,
) -> Result<AlertAcknowledged, AlertRefusal> {
    let invalid = |error: &dyn std::fmt::Display| AlertRefusal::Invalid(error.to_string());
    let owner = decisions.owner();
    let row = match owner.get(&acknowledge.decision_id) {
        Ok(row) => row,
        Err(DecisionError::NotFound(_) | DecisionError::Unreadable { .. }) => {
            return Err(AlertRefusal::NotAnAlert);
        }
        Err(error) => return Err(AlertRefusal::Failed(error.to_string())),
    };
    let alert = HeldAlert::of(row)?;
    // The alert is judged before any evidence is built, as a question set
    // is: an alert that is no longer open, or one shown on another digest,
    // answers its own refusal whatever else the request carries.
    if let Some(refusal) = alert.refuses(&acknowledge.presented_digest) {
        return Err(refusal);
    }
    let QuestionSetEvent {
        approver,
        channel,
        event_ref,
        observed_at_ms,
        reason,
    } = acknowledge.attested;
    let descriptor = &alert.row.descriptor;
    let presentation = PresentationRecord::complete(
        PresentationAudience::Approver {
            approver_id: descriptor.approver_id.clone(),
        },
        &descriptor.rendering,
        None,
        DecisionReference::new(channel).map_err(|error| invalid(&error))?,
        event_ref.clone(),
        observed_at_ms,
    );
    let mut decision = AttestedDecision::new(
        approver,
        DecisionIngress::new(channel).map_err(|error| invalid(&error))?,
        event_ref,
        observed_at_ms,
        descriptor.approver_id.clone(),
        acknowledge.presented_digest,
        true,
    )
    .map_err(|error| invalid(&error))?
    .with_presentation(presentation);
    if let Some(reason) = reason {
        decision = decision
            .with_reason(reason)
            .map_err(|error| invalid(&error))?;
    }
    let decision = attest_alert_user_acknowledged(decision).map_err(|error| invalid(&error))?;
    match owner.decide(&acknowledge.decision_id, &decision, eligibility) {
        Ok(decided) => {
            decisions.notify_work();
            Ok(AlertAcknowledged {
                pending_id: decided.decision_id.to_string(),
                decided_at_ms: decided.state.decided_at_ms.unwrap_or(observed_at_ms),
            })
        }
        Err(DecisionError::Refused { refusal, .. }) => Err(match refusal {
            DecisionRefusal::NotEligible => AlertRefusal::NotEligible,
            refusal => AlertRefusal::Refused(refusal),
        }),
        Err(error) => Err(AlertRefusal::Failed(error.to_string())),
    }
}
