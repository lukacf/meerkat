//! Alerts an agent raises to a person: a pending alert is a durable decision
//! of kind `alert_user.alert`, and a person's approval of that decision is
//! the acknowledgement of the alert.
//!
//! - [`hold_alert_user`] holds the decision of one `alert_user` call: its
//!   body `alert_user.alert.v1` ([`AlertUserBody`]: the raising agent and
//!   the alert's text), its subject key (made of the raiser, the run id and
//!   the call id, so a replayed call answers the decision it held; its two
//!   forms are below), the fixed approver id [`ALERT_USER_APPROVER_ID`], the
//!   requester the host names, the alert's text as its rendering, and the
//!   deadline the call's timeout gives.
//! - A person acknowledges by approving the decision
//!   ([`attest_alert_user_acknowledged`]). The approval carries no answer:
//!   for this kind the approval itself is the acknowledgement, and the
//!   decision's human evidence already holds who approved, the digest of
//!   what was shown and when. A rejecting decision is not an
//!   acknowledgement and is refused before it reaches the decision.
//! - [`AlertUserExecutor`] executes an acknowledged decision: it commits
//!   nothing beyond the decision itself. It refuses a decision no person
//!   decided (`not_a_human_decision`), a body this version cannot read
//!   (`unreadable_request`) and an approval that carries an answer
//!   (`unexpected_answer`).
//! - Every end of a decision owes its raiser one notice, which the executor
//!   hands to the host's [`AlertUserNotices`] with the typed
//!   [`AlertUserResult`] ([`alert_user_result_of`]): `acknowledged` with the
//!   time of the acknowledgement, `timed_out` (expired), or `withdrawn`
//!   (withdrawn, rejected, or an execution refused). The result names the
//!   alert, its deadline and that time, and never who acknowledged.
//!
//! The decision's machine owns the whole lifecycle of an alert: this module
//! keeps no state of its own, and a restart finds every pending alert and
//! every owed notice in the decision store.
//!
//! The subject key of an alert's decision has two forms, and which one a
//! call gets depends on the call alone:
//!
//! - `{raiser}/{run id}/{call id}`, whenever that text is a valid subject
//!   key (at most 1,024 bytes, no control character).
//! - Otherwise a bounded form, 124 bytes for any call:
//!   `alert_user.call:{run id}:sha256:{digest}`. The digest is the SHA-256,
//!   in lowercase hex, of the raiser, the run id's text and the call id, in
//!   that order, each preceded by its length in bytes as an 8-byte
//!   big-endian unsigned integer.
//!
//! No key of one form equals a key of the other: the first form always
//! holds its two `/`, the bounded form holds none.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::RunId;
use meerkat_core::alert_user::{
    ALERT_USER_TIMEOUT_MAX_SECONDS, ALERT_USER_TIMEOUT_MIN_SECONDS, AlertUserOutcome,
    AlertUserResult, alert_user_text,
};
use meerkat_core::approval::ApprovalConsentDeliveryState;
use meerkat_core::approval::consent::{
    ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
};
use meerkat_core::approval::decision::{
    ApproverId, AttestedDecision, ConsentProvenance, DecisionContractError, DecisionEvidence,
    DecisionHoldRequest, DecisionId, DecisionKind, DecisionOperationId, DecisionPhase,
    DecisionPrincipalKey, DecisionReference, DecisionRenderer, DecisionRendering,
    DecisionRequestBody, DecisionSubjectKey, DecisionTier, Sha256Digest, StoredDecision,
};
use serde::{Deserialize, Serialize};

use crate::decision::{
    DecisionApproverCurrentness, DecisionError, DecisionExecution, DecisionExecutionPermit,
    DecisionExecutor, DecisionExecutorRecordUnavailable, DecisionPassOutcome,
    DurableDecisionService,
};

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests;

/// The decision kind of a pending alert.
pub const ALERT_USER_ALERT_KIND: &str = "alert_user.alert";

/// The version of a pending alert's held body.
pub const ALERT_USER_ALERT_BODY: &str = "alert_user.alert.v1";

/// The renderer of a pending alert's rendering.
pub const ALERT_USER_RENDERER: &str = "alert_user.render-v1";

/// The approver id every pending alert is held for. Who may acknowledge is
/// the host's rule for its human surface; the id names no person.
pub const ALERT_USER_APPROVER_ID: &str = "alert_user";

/// The decision kind of a pending alert, [`ALERT_USER_ALERT_KIND`].
///
/// # Errors
/// Never in practice: the kind is a valid token.
pub fn alert_user_alert_kind() -> Result<DecisionKind, DecisionContractError> {
    DecisionKind::new(ALERT_USER_ALERT_KIND)
}

/// What begins the bounded form of an alert's subject key
/// ([`alert_user_subject_key`]). It names the form and does not tell a
/// bounded key from a verbatim one: a raiser may begin with it.
const ALERT_USER_BOUNDED_SUBJECT_PREFIX: &str = "alert_user.call:";

/// The subject key of the decision that holds the `alert_user` call
/// `call_id` of the run `run_id`, raised by the agent `raiser`: one call,
/// one key, so a replayed call answers the decision it held. The module
/// documentation states its two forms.
///
/// # Errors
/// Never in practice: the bounded form is a valid subject key for any call.
fn alert_user_subject_key(
    raiser: &str,
    run_id: &RunId,
    call_id: &str,
) -> Result<DecisionSubjectKey, DecisionContractError> {
    use sha2::{Digest, Sha256};
    if let Ok(verbatim) = DecisionSubjectKey::new(format!("{raiser}/{run_id}/{call_id}")) {
        return Ok(verbatim);
    }
    let run = run_id.to_string();
    let mut digest = Sha256::new();
    for part in [raiser, run.as_str(), call_id] {
        // A length always fits 64 bits on the targets this builds for.
        digest.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
        digest.update(part.as_bytes());
    }
    DecisionSubjectKey::new(format!(
        "{ALERT_USER_BOUNDED_SUBJECT_PREFIX}{run}:sha256:{:x}",
        digest.finalize()
    ))
}

/// An alert could not be held, or a held one could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AlertUserError {
    /// The request cannot be held: its raiser, its text, a key, its timeout,
    /// the body or the rendering is not one a decision takes.
    #[error("the alert cannot be held: {0}")]
    Invalid(String),
    /// The decision's owner refused or failed the call.
    #[error(transparent)]
    Decision(#[from] DecisionError),
    /// The held body is not an alert this version reads.
    #[error("unreadable alert: {0}")]
    UnreadableRequest(String),
    /// The decision is not one that acknowledges an alert: it rejects, or
    /// it carries an answer.
    #[error("not an acknowledgement: {0}")]
    NotAnAcknowledgement(String),
}

impl From<DecisionContractError> for AlertUserError {
    fn from(error: DecisionContractError) -> Self {
        Self::Invalid(error.to_string())
    }
}

/// The held body of a pending alert, `alert_user.alert.v1`. A body field
/// this version does not know makes the body unreadable here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertUserBody {
    /// [`ALERT_USER_ALERT_BODY`].
    pub body: String,
    /// The host's opaque key of the raising agent: the host routes the
    /// alert's notice by it, and decides who may see the alert by it.
    pub asker: String,
    /// The alert's words.
    pub text: String,
}

impl AlertUserBody {
    /// The body `decision` holds, when it is an alert this version reads.
    ///
    /// # Errors
    /// [`AlertUserError::UnreadableRequest`] for another kind, another body
    /// version, or a body that does not parse.
    pub fn of(decision: &StoredDecision) -> Result<Self, AlertUserError> {
        if decision.descriptor.kind.as_str() != ALERT_USER_ALERT_KIND {
            return Err(AlertUserError::UnreadableRequest(format!(
                "decision {} is of kind {}",
                decision.decision_id, decision.descriptor.kind
            )));
        }
        let body: Self =
            serde_json::from_str(decision.descriptor.request.get()).map_err(|error| {
                AlertUserError::UnreadableRequest(format!(
                    "decision {}: {error}",
                    decision.decision_id
                ))
            })?;
        if body.body != ALERT_USER_ALERT_BODY {
            return Err(AlertUserError::UnreadableRequest(format!(
                "decision {} holds the body {}",
                decision.decision_id, body.body
            )));
        }
        Ok(body)
    }
}

/// One `alert_user` call a host holds for a person.
#[derive(Debug, Clone)]
pub struct AlertUserHold {
    /// The host's opaque key of the raising agent.
    pub asker: String,
    /// The principal the decision names as its requester.
    pub requester: DecisionPrincipalKey,
    /// The alert's words.
    pub text: String,
    /// How long the alert waits for its acknowledgement.
    pub timeout: Duration,
    /// The run the call belongs to.
    pub run_id: RunId,
    /// The provider's call id.
    pub call_id: String,
}

/// Hold the decision of one `alert_user` call: see the module
/// documentation. `now_ms` is the host clock's reading of the call; the
/// deadline is that reading plus the call's timeout. A replay of the call
/// (its raiser, run and call id, with the same text) answers the decision
/// it held, as it stands, whatever the clock reads now: the deadline sealed
/// at the first hold stays. The same call with another text is refused as a
/// hold conflict by the decision's machine.
///
/// # Errors
/// [`AlertUserError::Invalid`] for an empty raiser, a text that is empty or
/// longer than 1,024 bytes, a timeout outside 60 to 604800 seconds, or a
/// body or rendering a decision does not take; the decision owner's
/// refusals and failures ([`AlertUserError::Decision`]).
pub fn hold_alert_user(
    decisions: &DurableDecisionService,
    now_ms: u64,
    hold: AlertUserHold,
) -> Result<StoredDecision, AlertUserError> {
    if hold.asker.is_empty() {
        return Err(AlertUserError::Invalid(
            "the raising agent has no key".to_owned(),
        ));
    }
    // The tool's own rule for the text, so a host that holds an alert by
    // another door holds the same alerts the tool does.
    alert_user_text(&hold.text).map_err(|error| AlertUserError::Invalid(error.to_string()))?;
    let timeout_ms = u64::try_from(hold.timeout.as_millis()).unwrap_or(u64::MAX);
    if timeout_ms < ALERT_USER_TIMEOUT_MIN_SECONDS.saturating_mul(1_000)
        || timeout_ms > ALERT_USER_TIMEOUT_MAX_SECONDS.saturating_mul(1_000)
    {
        return Err(AlertUserError::Invalid(format!(
            "`timeout_seconds` is {}, which must be at least \
             {ALERT_USER_TIMEOUT_MIN_SECONDS} and at most {ALERT_USER_TIMEOUT_MAX_SECONDS}",
            hold.timeout.as_secs()
        )));
    }
    let kind = alert_user_alert_kind()?;
    let subject_key = alert_user_subject_key(&hold.asker, &hold.run_id, &hold.call_id)?;
    let decision_id = DecisionId::derive(&kind, &subject_key);
    let body = AlertUserBody {
        body: ALERT_USER_ALERT_BODY.to_owned(),
        asker: hold.asker,
        text: hold.text,
    };
    let text =
        serde_json::to_string(&body).map_err(|error| AlertUserError::Invalid(error.to_string()))?;
    let raw = serde_json::value::RawValue::from_string(text.clone())
        .map_err(|error| AlertUserError::Invalid(error.to_string()))?;
    // A replay names the deadline its first hold sealed, so the machine
    // compares what the call raises, not when it was replayed.
    let deadline_at_ms = match decisions.get(&decision_id) {
        Ok(held) => held.descriptor.deadline_at_ms,
        Err(DecisionError::NotFound(_)) => now_ms.saturating_add(timeout_ms),
        Err(error) => return Err(error.into()),
    };
    let request = DecisionHoldRequest::new(
        kind,
        subject_key,
        DecisionOperationId::new(format!("alert_user:{decision_id}"))?,
        Sha256Digest::of(text.as_bytes()),
        DecisionRequestBody::new(raw)?,
        hold.requester,
        ApproverId::new(ALERT_USER_APPROVER_ID)?,
        deadline_at_ms,
        DecisionRendering::new(body.text.clone())?,
        DecisionRenderer::new(ALERT_USER_RENDERER)?,
    );
    Ok(decisions.hold(request, true)?)
}

/// `decision` as the acknowledgement of an alert: an approving human
/// decision that carries no answer. With [`alert_user_acknowledged_at_ms`]
/// this is the only code that says what acknowledges an alert.
///
/// # Errors
/// [`AlertUserError::NotAnAcknowledgement`] for a rejecting decision (an
/// alert takes no rejection) and for one that carries an answer.
pub fn attest_alert_user_acknowledged(
    decision: AttestedDecision,
) -> Result<AttestedDecision, AlertUserError> {
    if !decision.approves() {
        return Err(AlertUserError::NotAnAcknowledgement(
            "an alert takes no rejection".to_owned(),
        ));
    }
    if decision.answer().is_some() {
        return Err(AlertUserError::NotAnAcknowledgement(
            "an acknowledgement carries no answer".to_owned(),
        ));
    }
    Ok(decision)
}

/// When a person acknowledged `decision`: the time the decision was
/// decided, when a person approved it without an answer; `None` when no
/// person approved it.
///
/// # Errors
/// [`AlertUserError::NotAnAcknowledgement`] when a person's approval
/// carries an answer: it never reads as an acknowledgement.
pub fn alert_user_acknowledged_at_ms(
    decision: &StoredDecision,
) -> Result<Option<u64>, AlertUserError> {
    let Some(outcome) = &decision.outcome else {
        return Ok(None);
    };
    let DecisionEvidence::Human {
        approve: true,
        answer,
        ..
    } = &outcome.evidence
    else {
        return Ok(None);
    };
    if answer.is_some() {
        return Err(AlertUserError::NotAnAcknowledgement(format!(
            "decision {}: its approval carries an answer",
            decision.decision_id
        )));
    }
    Ok(decision.state.decided_at_ms)
}

/// What the raising agent reads of `decision` now: `raised` while it is
/// open or approved and not yet executed, `acknowledged` with the time of
/// the acknowledgement once it executed, `timed_out` when its deadline
/// passed, and `withdrawn` when it was withdrawn, rejected, or its
/// execution was refused. Every result names the alert and its deadline,
/// and none names who acknowledged.
///
/// # Errors
/// [`AlertUserError::UnreadableRequest`] for a decision that holds no alert
/// this version reads, and [`AlertUserError::NotAnAcknowledgement`] for an
/// executed decision that no person approved without an answer.
pub fn alert_user_result_of(decision: &StoredDecision) -> Result<AlertUserResult, AlertUserError> {
    AlertUserBody::of(decision)?;
    let alert_id = decision.decision_id.as_str();
    let deadline_at_ms = decision.descriptor.deadline_at_ms;
    Ok(match decision.state.phase {
        DecisionPhase::Open | DecisionPhase::Approved => {
            AlertUserResult::raised(alert_id, deadline_at_ms)
        }
        DecisionPhase::Executed => {
            let Some(acknowledged_at_ms) = alert_user_acknowledged_at_ms(decision)? else {
                return Err(AlertUserError::NotAnAcknowledgement(format!(
                    "decision {} executed without a person's approval",
                    decision.decision_id
                )));
            };
            AlertUserResult::acknowledged(alert_id, deadline_at_ms, acknowledged_at_ms)
        }
        DecisionPhase::Expired => AlertUserResult::timed_out(alert_id, deadline_at_ms),
        DecisionPhase::Rejected | DecisionPhase::Withdrawn | DecisionPhase::ExecutionRefused => {
            AlertUserResult::withdrawn(alert_id, deadline_at_ms)
        }
    })
}

/// The notice an ended alert owes the agent that raised it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertUserNotice {
    /// The decision that held the alert: the `alert_id` the call answered.
    pub decision_id: DecisionId,
    /// The host's opaque key of the raising agent.
    pub asker: String,
    /// What the agent reads: an ended [`AlertUserResult`].
    pub result: AlertUserResult,
}

/// Where a host delivers the notices of ended alerts.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait AlertUserNotices: Send + Sync {
    /// Deliver `notice` to the session of its raiser: the receipt
    /// (admitted, or failed terminally), or `None` when it cannot be
    /// delivered now, so a later pass asks again. A delivery whose receipt
    /// was not recorded is asked again too: deliver idempotently per
    /// decision.
    async fn deliver(&self, notice: &AlertUserNotice) -> Option<ApprovalConsentDeliveryState>;
}

/// The executor of `alert_user.alert` decisions: see the module
/// documentation.
pub struct AlertUserExecutor {
    kind: DecisionKind,
    notices: Arc<dyn AlertUserNotices>,
}

impl std::fmt::Debug for AlertUserExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertUserExecutor")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl AlertUserExecutor {
    /// The executor that hands the notices of ended alerts to `notices`.
    ///
    /// # Errors
    /// Never in practice: the decision kind is a valid token.
    pub fn new(notices: Arc<dyn AlertUserNotices>) -> Result<Self, DecisionContractError> {
        Ok(Self {
            kind: alert_user_alert_kind()?,
            notices,
        })
    }

    fn refused(reason: &str) -> DecisionExecution {
        match DecisionReference::new(reason) {
            Ok(reference) => DecisionExecution::Refused(reference),
            // Every reason this executor names is a valid reference.
            Err(_) => DecisionExecution::Released,
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl DecisionExecutor for AlertUserExecutor {
    fn kind(&self) -> &DecisionKind {
        &self.kind
    }

    /// The acknowledgement is the decision's own evidence, which its
    /// machine already bound: an execution checks it and commits nothing
    /// else.
    async fn execute(
        &self,
        decision: &StoredDecision,
        permit: &DecisionExecutionPermit,
    ) -> DecisionExecution {
        let descriptor = &decision.descriptor;
        if !permit.binds(&descriptor.operation_id, &descriptor.request_digest) {
            return DecisionExecution::Released;
        }
        // Acknowledged by people only: a model's allow is never one.
        if !matches!(
            permit.consent(),
            ConsentProvenance::Decided {
                tier: DecisionTier::Human,
                ..
            }
        ) {
            return Self::refused("not_a_human_decision");
        }
        if AlertUserBody::of(decision).is_err() {
            return Self::refused("unreadable_request");
        }
        match alert_user_acknowledged_at_ms(decision) {
            Ok(Some(_)) => DecisionExecution::Committed,
            Ok(None) => Self::refused("not_a_human_decision"),
            Err(_) => Self::refused("unexpected_answer"),
        }
    }

    /// The commit of an acknowledged decision is a person's approval
    /// without an answer, which the decision row itself records: a permit
    /// left outstanding settles executed exactly when the row carries one,
    /// and is released otherwise, so the next execution refuses it.
    async fn committed(
        &self,
        decision: &StoredDecision,
    ) -> Result<bool, DecisionExecutorRecordUnavailable> {
        if AlertUserBody::of(decision).is_err() {
            return Ok(false);
        }
        Ok(matches!(
            alert_user_acknowledged_at_ms(decision),
            Ok(Some(_))
        ))
    }

    async fn deliver_notice(
        &self,
        decision: &StoredDecision,
    ) -> Option<ApprovalConsentDeliveryState> {
        let failed = |error: AlertUserError| {
            Some(ApprovalConsentDeliveryState::Failed {
                reason: error.to_string(),
            })
        };
        let body = match AlertUserBody::of(decision) {
            Ok(body) => body,
            Err(error) => return failed(error),
        };
        let result = match alert_user_result_of(decision) {
            Ok(result) => result,
            Err(error) => return failed(error),
        };
        // A decision that has not ended owes no notice.
        if result.outcome() == AlertUserOutcome::Raised {
            return None;
        }
        self.notices
            .deliver(&AlertUserNotice {
                decision_id: decision.decision_id.clone(),
                asker: body.asker,
                result,
            })
            .await
    }

    /// An acknowledged alert leaves nothing outside the decision store to
    /// undo. No outcome.
    async fn sweep(&self) -> Vec<(DecisionId, DecisionPassOutcome)> {
        Vec::new()
    }
}

/// The host's currentness answer for the person who acknowledged an alert:
/// always current. An acknowledgement carries no authority, so there is
/// nothing a later revocation of the person could take back; who may
/// acknowledge is checked by the host when the acknowledgement is given.
#[derive(Debug, Clone, Copy, Default)]
pub struct AlertUserApproverCurrent;

/// Evidence that never goes stale: see [`AlertUserApproverCurrent`].
struct AlwaysCurrent;

impl ConsentEligibility for AlwaysCurrent {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

impl DecisionApproverCurrentness for AlertUserApproverCurrent {
    fn approver_answer(&self, _decision: &StoredDecision) -> ConsentEligibilityAnswer {
        ConsentEligibilityAnswer::Eligible(Arc::new(AlwaysCurrent))
    }
}
