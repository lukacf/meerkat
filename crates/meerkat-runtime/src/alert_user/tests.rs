//! Rows of the `alert_user.alert` decision kind: what a hold seals, a replay
//! and a conflict, every end and the result an agent reads of it, the one
//! notice each end owes, a restart, and decisions that are not an
//! acknowledgement.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::alert_user::{ALERT_USER_TEXT_MAX_BYTES, AlertUserOutcome, AlertUserResult};
use meerkat_core::approval::consent::{
    AuthenticatedApprover, ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
};
use meerkat_core::approval::decision::{
    ApproverId, AttestedDecision, AttributedReview, DecisionAnswer, DecisionHoldRequest,
    DecisionId, DecisionIngress, DecisionKind, DecisionListFilter, DecisionNotice,
    DecisionOperationId, DecisionPhase, DecisionPrincipalKey, DecisionReference, DecisionRenderer,
    DecisionRendering, DecisionRequestBody, DecisionReviewVerdict, DecisionStore,
    DecisionSubjectKey, InMemoryDecisionStore, PresentationAudience, PresentationRecord,
    Sha256Digest, StoredDecision,
};
use meerkat_core::approval::{ApprovalAssurance, ApprovalConsentDeliveryState};
use meerkat_core::ask_user::{AskUserAnswer, AskUserQuestionAnswer};
use meerkat_core::{PrincipalKind, PrincipalRef, RunId, SessionId, TrustDomainId};
use meerkat_store::SqliteDecisionStore;

use super::*;
use crate::decision::{
    DecisionClock, DecisionClockError, DecisionExecutorLoop, DecisionExecutorPass, DecisionRefusal,
    DecisionWithdrawer,
};

/// When the rows' calls are made.
const RAISED_AT: u64 = 1_800_000_000_000;
/// How long the rows' alerts wait: ten minutes.
const TIMEOUT: Duration = Duration::from_mins(10);
/// The deadline a call made at [`RAISED_AT`] seals.
const DEADLINE: u64 = RAISED_AT + 600_000;
/// When the rows' person acknowledges, by the decision owner's clock.
const ACKNOWLEDGED_AT: u64 = RAISED_AT + 90_000;
/// The raising agent's key, as its host names it.
const RAISER: &str = "member:planner";
/// The rows' alert.
const TEXT: &str = "The nightly build is red on main.\nI stopped the release train.";

struct ManualClock(AtomicU64);

impl ManualClock {
    fn at(now_ms: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(now_ms)))
    }

    fn set(&self, now_ms: u64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl DecisionClock for ManualClock {
    fn now_ms(&self) -> Result<u64, DecisionClockError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

/// An eligibility owner's evidence that the person may acknowledge now.
struct MayAcknowledge;

impl ConsentEligibility for MayAcknowledge {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

/// The notices a host was asked to deliver, each admitted.
#[derive(Default)]
struct RecordingNotices {
    delivered: Mutex<Vec<AlertUserNotice>>,
}

impl RecordingNotices {
    fn delivered(&self) -> Vec<AlertUserNotice> {
        self.delivered.lock().unwrap().clone()
    }
}

#[async_trait]
impl AlertUserNotices for RecordingNotices {
    async fn deliver(&self, notice: &AlertUserNotice) -> Option<ApprovalConsentDeliveryState> {
        self.delivered.lock().unwrap().push(notice.clone());
        Some(ApprovalConsentDeliveryState::Admitted {
            session_id: SessionId::new(),
            input_id: format!("alert-user:{}", notice.decision_id),
        })
    }
}

fn principal(kind: PrincipalKind, id: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        kind,
        id,
        TrustDomainId::new("example.org").expect("trust domain"),
    )
    .expect("qualified principal")
}

/// The principal the rows' holds name as their requester.
fn requester() -> DecisionPrincipalKey {
    DecisionPrincipalKey::of(&principal(PrincipalKind::SharedAgent, "planner")).expect("key")
}

fn reference(value: &str) -> DecisionReference {
    DecisionReference::new(value).expect("reference")
}

fn approver_id() -> ApproverId {
    ApproverId::new(ALERT_USER_APPROVER_ID).expect("approver id")
}

fn hold_of(text: &str, run_id: &RunId, call_id: &str) -> AlertUserHold {
    AlertUserHold {
        asker: RAISER.to_owned(),
        requester: requester(),
        text: text.to_owned(),
        timeout: TIMEOUT,
        run_id: run_id.clone(),
        call_id: call_id.to_owned(),
    }
}

/// A decision owner over `store`, reading `clock`.
fn service_over(store: Arc<dyn DecisionStore>, clock: &Arc<ManualClock>) -> DurableDecisionService {
    let clock: Arc<dyn DecisionClock> = clock.clone();
    DurableDecisionService::with_clock(store, clock)
}

/// A decision owner over a store of its own, at [`RAISED_AT`].
fn fixture() -> (Arc<ManualClock>, DurableDecisionService) {
    let clock = ManualClock::at(RAISED_AT);
    let service = service_over(Arc::new(InMemoryDecisionStore::default()), &clock);
    (clock, service)
}

/// Hold the rows' alert for a call of a new run, at [`RAISED_AT`].
fn held(service: &DurableDecisionService) -> StoredDecision {
    hold_alert_user(service, RAISED_AT, hold_of(TEXT, &RunId::new(), "call-1")).expect("the hold")
}

/// Show `decision`'s whole rendering to the people who may acknowledge it.
fn present(service: &DurableDecisionService, decision: &StoredDecision) {
    service
        .present(
            &decision.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Approver {
                    approver_id: approver_id(),
                },
                &decision.descriptor.rendering,
                None,
                reference("console"),
                reference("card-1"),
                RAISED_AT,
            ),
        )
        .expect("present");
}

/// A signed-in person's decision on `decision`'s rendering.
fn person_decides(decision: &StoredDecision, approve: bool) -> AttestedDecision {
    let approver = AuthenticatedApprover::new(
        principal(PrincipalKind::Human, "alice"),
        ApprovalAssurance::PersonAuthenticated,
    )
    .expect("an authenticated person");
    AttestedDecision::new(
        approver,
        DecisionIngress::new("console").expect("ingress"),
        reference("event-1"),
        RAISED_AT + 1,
        approver_id(),
        decision.descriptor.rendering.subject_digest(),
        approve,
    )
    .expect("an attested decision")
}

/// A typed answer of another kind, which an acknowledgement never carries.
fn an_answer() -> DecisionAnswer {
    DecisionAnswer::AskUser {
        answers: vec![AskUserQuestionAnswer {
            question_id: "notify".to_owned(),
            answer: AskUserAnswer::Choice {
                choice_id: "yes".to_owned(),
            },
        }],
    }
}

/// Present `decision` and have a person acknowledge it.
fn acknowledged(service: &DurableDecisionService, decision: &StoredDecision) -> StoredDecision {
    present(service, decision);
    let attested =
        attest_alert_user_acknowledged(person_decides(decision, true)).expect("attested");
    let row = service
        .decide(&decision.decision_id, &attested, &MayAcknowledge)
        .expect("the acknowledgement is recorded");
    assert_eq!(row.state.phase, DecisionPhase::Approved);
    row
}

/// The executor loop of the kind over `service`, delivering to `notices`.
fn executor_loop(
    service: &DurableDecisionService,
    notices: &Arc<RecordingNotices>,
) -> DecisionExecutorLoop {
    let notices: Arc<dyn AlertUserNotices> = notices.clone();
    let executor: Arc<dyn DecisionExecutor> =
        Arc::new(AlertUserExecutor::new(notices).expect("the executor"));
    DecisionExecutorLoop::start(
        service.clone(),
        [executor],
        Arc::new(AlertUserApproverCurrent),
    )
    .expect("the loop starts")
}

/// What a pass did to each decision, in the order it did it.
fn outcomes_of(pass: &DecisionExecutorPass) -> BTreeMap<DecisionId, Vec<DecisionPassOutcome>> {
    let mut outcomes: BTreeMap<DecisionId, Vec<DecisionPassOutcome>> = BTreeMap::new();
    for (decision_id, outcome) in &pass.outcomes {
        outcomes
            .entry(decision_id.clone())
            .or_default()
            .push(outcome.clone());
    }
    outcomes
}

/// Run passes until one does nothing, and answer everything they did to
/// `decision_id`, in order.
async fn settle(
    executor: &mut DecisionExecutorLoop,
    decision_id: &DecisionId,
) -> Vec<DecisionPassOutcome> {
    let mut did = Vec::new();
    for _ in 0..8 {
        let pass = executor.pass().await;
        assert!(pass.unclaimed.is_empty(), "{:?}", pass.unclaimed);
        assert!(pass.read_failures.is_empty(), "{:?}", pass.read_failures);
        if pass.outcomes.is_empty() {
            return did;
        }
        did.extend(outcomes_of(&pass).remove(decision_id).unwrap_or_default());
    }
    panic!("the loop never came to rest: {did:?}");
}

fn refusal_of(error: &AlertUserError) -> DecisionRefusal {
    match error {
        AlertUserError::Decision(DecisionError::Refused { refusal, .. }) => *refusal,
        other => panic!("expected a refusal of the decision owner, got {other:?}"),
    }
}

#[test]
fn the_hold_seals_the_text_the_raiser_and_the_deadline() {
    let (_clock, service) = fixture();
    let run_id = RunId::new();
    let decision =
        hold_alert_user(&service, RAISED_AT, hold_of(TEXT, &run_id, "call-1")).expect("the hold");

    let kind = alert_user_alert_kind().expect("kind");
    assert_eq!(kind.as_str(), "alert_user.alert");
    let subject_key =
        DecisionSubjectKey::new(format!("{RAISER}/{run_id}/call-1")).expect("subject key");
    assert_eq!(
        decision.decision_id,
        DecisionId::derive(&kind, &subject_key)
    );
    let descriptor = &decision.descriptor;
    assert_eq!(descriptor.kind, kind);
    assert_eq!(descriptor.subject_key, subject_key);
    assert_eq!(
        descriptor.operation_id.as_str(),
        format!("alert_user:{}", decision.decision_id)
    );
    assert_eq!(descriptor.requester, requester());
    assert_eq!(descriptor.approver_id.as_str(), "alert_user");
    assert_eq!(descriptor.reviewer, None, "acknowledged by people only");
    assert_eq!(descriptor.renderer.as_str(), "alert_user.render-v1");
    assert_eq!(descriptor.deadline_at_ms, DEADLINE, "the call's timeout");
    assert_eq!(decision.state.phase, DecisionPhase::Open);
    assert_eq!(
        decision.state.notice,
        DecisionNotice::NotDue,
        "its end owes the raiser a notice"
    );

    // The held request is the alert's text and its raiser, sealed by digest.
    let body = AlertUserBody::of(&decision).expect("the held body");
    assert_eq!(
        body,
        AlertUserBody {
            body: "alert_user.alert.v1".to_owned(),
            asker: RAISER.to_owned(),
            text: TEXT.to_owned(),
        }
    );
    assert_eq!(
        descriptor.request_digest,
        Sha256Digest::of(descriptor.request.get().as_bytes())
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(descriptor.request.get()).unwrap(),
        serde_json::json!({
            "body": "alert_user.alert.v1",
            "asker": RAISER,
            "text": TEXT,
        })
    );

    // What a person reads: the alert's words as the agent wrote them.
    assert_eq!(descriptor.rendering.as_str(), TEXT);

    // What the agent reads while nobody acknowledged yet.
    assert_eq!(
        alert_user_result_of(&decision).expect("the result"),
        AlertUserResult::raised(decision.decision_id.as_str(), DEADLINE)
    );
    assert_eq!(alert_user_acknowledged_at_ms(&decision), Ok(None));
    assert_eq!(service.get(&decision.decision_id).expect("read"), decision);
}

#[test]
fn a_replayed_call_answers_the_same_decision() {
    let (clock, service) = fixture();
    let run_id = RunId::new();
    let first =
        hold_alert_user(&service, RAISED_AT, hold_of(TEXT, &run_id, "call-1")).expect("the hold");

    // The call is replayed a minute later: the same decision, with the
    // deadline its first hold sealed.
    let later = RAISED_AT + 60_000;
    clock.set(later);
    let replayed = hold_alert_user(&service, later, hold_of(TEXT, &run_id, "call-1"))
        .expect("a replay answers the decision it held");
    assert_eq!(replayed, first);
    assert_eq!(replayed.descriptor.deadline_at_ms, DEADLINE);
    assert_eq!(replayed.revision, 1, "a replay writes nothing");
    assert_eq!(
        service
            .count(&DecisionListFilter::default())
            .expect("count"),
        1
    );

    // A replay after a person acknowledged answers the decision as it
    // stands.
    let approved = acknowledged(&service, &first);
    let after_the_acknowledgement =
        hold_alert_user(&service, later, hold_of(TEXT, &run_id, "call-1")).expect("a replay");
    assert_eq!(after_the_acknowledgement, approved);

    // Another call of the run, and the same call of another run, hold
    // decisions of their own.
    let another_call =
        hold_alert_user(&service, later, hold_of(TEXT, &run_id, "call-2")).expect("another call");
    let another_run = hold_alert_user(&service, later, hold_of(TEXT, &RunId::new(), "call-1"))
        .expect("another run");
    assert_ne!(another_call.decision_id, first.decision_id);
    assert_ne!(another_run.decision_id, first.decision_id);
    assert_ne!(another_run.decision_id, another_call.decision_id);
    assert_eq!(another_call.descriptor.deadline_at_ms, later + 600_000);
}

#[test]
fn the_same_call_with_another_text_is_a_hold_conflict() {
    let (_clock, service) = fixture();
    let run_id = RunId::new();
    let first =
        hold_alert_user(&service, RAISED_AT, hold_of(TEXT, &run_id, "call-1")).expect("the hold");

    let error = hold_alert_user(
        &service,
        RAISED_AT,
        hold_of("The nightly build is green again.", &run_id, "call-1"),
    )
    .expect_err("the call raised another text before");
    assert_eq!(refusal_of(&error), DecisionRefusal::HoldConflict);

    // The same text raised by another requester is another binding too.
    let mut another_requester = hold_of(TEXT, &run_id, "call-1");
    another_requester.requester =
        DecisionPrincipalKey::of(&principal(PrincipalKind::SharedAgent, "other")).expect("key");
    let error = hold_alert_user(&service, RAISED_AT, another_requester)
        .expect_err("another requester under the same call");
    assert_eq!(refusal_of(&error), DecisionRefusal::HoldConflict);

    assert_eq!(
        service.get(&first.decision_id).expect("read"),
        first,
        "the held alert stands"
    );
}

#[test]
fn a_hold_outside_its_bounds_holds_nothing() {
    let (_clock, service) = fixture();
    let run_id = RunId::new();
    for (case, timeout) in [
        ("59 seconds", Duration::from_secs(59)),
        (
            "a millisecond under a minute",
            Duration::from_millis(59_999),
        ),
        ("a second over 7 days", Duration::from_secs(604_801)),
    ] {
        let mut hold = hold_of(TEXT, &run_id, "call-1");
        hold.timeout = timeout;
        let error = hold_alert_user(&service, RAISED_AT, hold).expect_err(case);
        assert!(
            matches!(&error, AlertUserError::Invalid(reason) if reason.contains("timeout_seconds")),
            "{case}: {error:?}"
        );
    }
    let one_byte_over = "a".repeat(ALERT_USER_TEXT_MAX_BYTES + 1);
    for (case, text) in [
        ("no text", ""),
        ("white space only", " \n\t "),
        ("a byte over the bound", one_byte_over.as_str()),
    ] {
        let error =
            hold_alert_user(&service, RAISED_AT, hold_of(text, &run_id, "call-1")).expect_err(case);
        assert!(
            matches!(&error, AlertUserError::Invalid(reason) if reason.contains("`text`")),
            "{case}: {error:?}"
        );
    }
    let mut no_raiser = hold_of(TEXT, &run_id, "call-1");
    no_raiser.asker = String::new();
    assert!(matches!(
        hold_alert_user(&service, RAISED_AT, no_raiser),
        Err(AlertUserError::Invalid(_))
    ));
    assert_eq!(
        service
            .count(&DecisionListFilter::default())
            .expect("count"),
        0
    );

    // The bounds themselves are held.
    for (call_id, timeout) in [
        ("call-min", Duration::from_mins(1)),
        ("call-max", Duration::from_hours(7 * 24)),
    ] {
        let mut hold = hold_of(TEXT, &run_id, call_id);
        hold.timeout = timeout;
        let decision = hold_alert_user(&service, RAISED_AT, hold).expect(call_id);
        assert_eq!(
            decision.descriptor.deadline_at_ms,
            RAISED_AT + u64::try_from(timeout.as_millis()).unwrap()
        );
    }
    let longest = "a".repeat(ALERT_USER_TEXT_MAX_BYTES);
    let decision = hold_alert_user(&service, RAISED_AT, hold_of(&longest, &run_id, "call-text"))
        .expect("a text of the longest size");
    assert_eq!(decision.descriptor.rendering.as_str(), longest);
}

#[tokio::test]
async fn an_acknowledged_decision_reads_acknowledged_and_owes_then_settles_exactly_one_notice() {
    let (clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);
    let decision = held(&service);
    let decision_id = decision.decision_id.clone();

    // Nothing to do while nobody acknowledged.
    assert!(executor.pass().await.outcomes.is_empty());

    // Showing the alert to the people who may acknowledge it is not an
    // acknowledgement: the agent still reads raised, and is told nothing.
    present(&service, &decision);
    let shown = service.get(&decision_id).expect("read");
    assert_eq!(shown.state.phase, DecisionPhase::Open);
    assert_eq!(alert_user_acknowledged_at_ms(&shown), Ok(None));
    assert_eq!(
        alert_user_result_of(&shown).expect("the result"),
        AlertUserResult::raised(decision_id.as_str(), DEADLINE)
    );
    assert!(executor.pass().await.outcomes.is_empty());
    assert_eq!(notices.delivered(), Vec::new());

    // The person acknowledges a minute and a half after the call.
    clock.set(ACKNOWLEDGED_AT);
    let approved = acknowledged(&service, &decision);
    assert_eq!(
        alert_user_result_of(&approved)
            .expect("the result")
            .outcome(),
        AlertUserOutcome::Raised,
        "not acknowledged before the executor's pass"
    );
    assert_eq!(
        alert_user_acknowledged_at_ms(&approved),
        Ok(Some(ACKNOWLEDGED_AT)),
        "the time the decision's owner recorded the person's act"
    );
    // The acknowledgement is the approval itself: the evidence carries no
    // answer and no reason.
    let evidence = serde_json::to_value(&approved.outcome.as_ref().expect("the outcome").evidence)
        .expect("encode the evidence");
    assert!(evidence.get("answer").is_none(), "{evidence}");
    assert!(evidence.get("reason").is_none(), "{evidence}");

    let first = executor.pass().await;
    assert_eq!(
        first.outcomes,
        vec![(decision_id.clone(), DecisionPassOutcome::Executed)]
    );
    let executed = service.get(&decision_id).expect("read");
    assert_eq!(executed.state.phase, DecisionPhase::Executed);
    assert_eq!(executed.state.notice, DecisionNotice::Owed);
    let result = alert_user_result_of(&executed).expect("the result");
    assert_eq!(
        result,
        AlertUserResult::acknowledged(decision_id.as_str(), DEADLINE, ACKNOWLEDGED_AT)
    );
    assert_eq!(notices.delivered(), Vec::new(), "owed, not yet delivered");

    let second = executor.pass().await;
    assert_eq!(
        second.outcomes,
        vec![(decision_id.clone(), DecisionPassOutcome::NoticeSettled)]
    );
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            decision_id: decision_id.clone(),
            asker: RAISER.to_owned(),
            result: result.clone(),
        }]
    );
    let settled = service.get(&decision_id).expect("read");
    assert_eq!(settled.state.notice, DecisionNotice::Delivered);
    assert!(matches!(
        settled.notice_receipt,
        Some(ApprovalConsentDeliveryState::Admitted { .. })
    ));

    // What the agent is told names the alert, its deadline and the time of
    // the acknowledgement, and nothing of the person who acknowledged.
    let told = serde_json::to_value(&result).expect("encode the result");
    assert_eq!(
        told.as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        [
            "acknowledge_by",
            "acknowledged_at",
            "alert_id",
            "note",
            "outcome"
        ]
    );
    assert_eq!(told["outcome"], "acknowledged");
    assert_eq!(told["alert_id"], decision_id.as_str());
    let told = told.to_string();
    for of_the_person in ["alice", "example.org", "console", "event-1"] {
        assert!(!told.contains(of_the_person), "{of_the_person}: {told}");
    }

    let third = executor.pass().await;
    assert!(third.outcomes.is_empty(), "{:?}", third.outcomes);
    assert_eq!(
        notices.delivered().len(),
        1,
        "a second pass delivers nothing"
    );
}

#[tokio::test]
async fn a_reason_given_with_the_acknowledgement_is_never_told_to_the_agent() {
    let (_clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);
    let decision = held(&service);
    present(&service, &decision);
    let with_a_reason = attest_alert_user_acknowledged(
        person_decides(&decision, true)
            .with_reason("Seen. Roll the train back.")
            .expect("a reason"),
    )
    .expect("an acknowledgement");
    service
        .decide(&decision.decision_id, &with_a_reason, &MayAcknowledge)
        .expect("the acknowledgement is recorded");

    assert_eq!(
        settle(&mut executor, &decision.decision_id).await,
        vec![
            DecisionPassOutcome::Executed,
            DecisionPassOutcome::NoticeSettled
        ]
    );
    let delivered = notices.delivered();
    assert_eq!(delivered.len(), 1);
    assert_eq!(
        delivered[0].result.outcome(),
        AlertUserOutcome::Acknowledged
    );
    let told = serde_json::to_string(&delivered[0].result).expect("encode the result");
    assert!(!told.contains("Roll the train back"), "{told}");
}

#[tokio::test]
async fn a_rejection_or_an_approval_with_an_answer_is_not_an_acknowledgement() {
    let (_clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);

    // Neither is attested as an acknowledgement.
    let rejected = held(&service);
    assert!(matches!(
        attest_alert_user_acknowledged(person_decides(&rejected, false)),
        Err(AlertUserError::NotAnAcknowledgement(_))
    ));
    let answered = held(&service);
    let with_an_answer = person_decides(&answered, true)
        .with_answer(an_answer())
        .expect("an approving decision takes an answer");
    assert!(matches!(
        attest_alert_user_acknowledged(with_an_answer.clone()),
        Err(AlertUserError::NotAnAcknowledgement(_))
    ));

    // A host that records them all the same never has them read as an
    // acknowledgement: the rejection ends the alert withdrawn, and the
    // approval with an answer is refused by the executor and ends it
    // withdrawn too.
    present(&service, &rejected);
    let rejected_row = service
        .decide(
            &rejected.decision_id,
            &person_decides(&rejected, false),
            &MayAcknowledge,
        )
        .expect("the rejection is recorded");
    assert_eq!(rejected_row.state.phase, DecisionPhase::Rejected);
    assert_eq!(alert_user_acknowledged_at_ms(&rejected_row), Ok(None));
    assert_eq!(
        alert_user_result_of(&rejected_row).expect("the result"),
        AlertUserResult::withdrawn(rejected.decision_id.as_str(), DEADLINE)
    );

    present(&service, &answered);
    let answered_row = service
        .decide(&answered.decision_id, &with_an_answer, &MayAcknowledge)
        .expect("the approval is recorded");
    assert_eq!(answered_row.state.phase, DecisionPhase::Approved);
    assert!(matches!(
        alert_user_acknowledged_at_ms(&answered_row),
        Err(AlertUserError::NotAnAcknowledgement(_))
    ));

    let pass = executor.pass().await;
    assert_eq!(
        outcomes_of(&pass).get(&answered.decision_id),
        Some(&vec![DecisionPassOutcome::ExecutionRefused]),
    );
    let refused = service.get(&answered.decision_id).expect("read");
    assert_eq!(refused.state.phase, DecisionPhase::ExecutionRefused);
    assert_eq!(
        refused
            .execution_refusal
            .as_ref()
            .map(DecisionReference::as_str),
        Some("unexpected_answer")
    );
    assert_eq!(
        alert_user_result_of(&refused).expect("the result"),
        AlertUserResult::withdrawn(answered.decision_id.as_str(), DEADLINE),
        "the raiser reads no acknowledgement"
    );

    settle(&mut executor, &answered.decision_id).await;
    let delivered = notices.delivered();
    assert_eq!(delivered.len(), 2, "each ended alert owes its one notice");
    assert!(
        delivered
            .iter()
            .all(|notice| notice.result.outcome() == AlertUserOutcome::Withdrawn)
    );
    assert!(executor.pass().await.outcomes.is_empty());
    assert_eq!(notices.delivered().len(), 2);
}

#[tokio::test]
async fn the_deadline_passing_reads_timed_out() {
    let (clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);
    let decision = held(&service);
    let decision_id = decision.decision_id.clone();

    clock.set(DEADLINE - 1);
    assert!(executor.pass().await.outcomes.is_empty(), "not yet due");
    assert_eq!(
        alert_user_result_of(&service.get(&decision_id).expect("read"))
            .expect("the result")
            .outcome(),
        AlertUserOutcome::Raised
    );

    clock.set(DEADLINE);
    let did = settle(&mut executor, &decision_id).await;
    assert_eq!(
        did,
        vec![
            DecisionPassOutcome::Expired,
            DecisionPassOutcome::NoticeSettled
        ]
    );
    let expired = service.get(&decision_id).expect("read");
    assert_eq!(expired.state.phase, DecisionPhase::Expired);
    let result = alert_user_result_of(&expired).expect("the result");
    assert_eq!(
        result,
        AlertUserResult::timed_out(decision_id.as_str(), DEADLINE)
    );
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            decision_id: decision_id.clone(),
            asker: RAISER.to_owned(),
            result,
        }]
    );

    // An acknowledgement after the deadline is refused: the alert timed
    // out, and the agent was told so once.
    let late = attest_alert_user_acknowledged(person_decides(&decision, true)).expect("attested");
    assert!(
        service
            .decide(&decision_id, &late, &MayAcknowledge)
            .is_err()
    );
    assert!(executor.pass().await.outcomes.is_empty());
    assert_eq!(notices.delivered().len(), 1);
}

#[tokio::test]
async fn a_host_withdrawal_reads_withdrawn() {
    let (_clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);
    let decision = held(&service);
    let withdrawn = service
        .withdraw(&decision.decision_id, &DecisionWithdrawer::Host)
        .expect("the host withdraws the alert");
    assert_eq!(withdrawn.state.phase, DecisionPhase::Withdrawn);

    let result = alert_user_result_of(&withdrawn).expect("the result");
    assert_eq!(
        result,
        AlertUserResult::withdrawn(decision.decision_id.as_str(), DEADLINE)
    );
    assert_eq!(
        settle(&mut executor, &decision.decision_id).await,
        vec![DecisionPassOutcome::NoticeSettled]
    );
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            decision_id: decision.decision_id.clone(),
            asker: RAISER.to_owned(),
            result,
        }]
    );
    assert!(executor.pass().await.outcomes.is_empty());
    assert_eq!(notices.delivered().len(), 1);
}

#[tokio::test]
async fn after_a_restart_the_open_alert_is_found_acknowledged_and_noticed_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let clock = ManualClock::at(RAISED_AT);
    let open_store =
        || -> Arc<dyn DecisionStore> { Arc::new(SqliteDecisionStore::in_store_path(dir.path())) };
    let notices = Arc::new(RecordingNotices::default());

    // The first process holds the alert, runs its loop, and stops before
    // anybody acknowledged.
    let first_owner = service_over(open_store(), &clock);
    let mut first_loop = executor_loop(&first_owner, &notices);
    let decision = held(&first_owner);
    let decision_id = decision.decision_id.clone();
    assert!(first_loop.pass().await.outcomes.is_empty());
    drop(first_loop);
    drop(first_owner);

    // The next process opens the same store: the alert is still open, with
    // its text, its raiser and its deadline.
    let second_owner = service_over(open_store(), &clock);
    let mut second_loop = executor_loop(&second_owner, &notices);
    let found = second_owner.get(&decision_id).expect("the alert survived");
    assert_eq!(found, decision);
    assert_eq!(found.state.phase, DecisionPhase::Open);
    assert_eq!(
        AlertUserBody::of(&found).expect("the held body"),
        AlertUserBody {
            body: ALERT_USER_ALERT_BODY.to_owned(),
            asker: RAISER.to_owned(),
            text: TEXT.to_owned(),
        }
    );
    assert_eq!(found.descriptor.deadline_at_ms, DEADLINE);
    assert!(second_loop.pass().await.outcomes.is_empty());

    // A person acknowledges after the restart.
    clock.set(ACKNOWLEDGED_AT);
    acknowledged(&second_owner, &found);
    assert_eq!(
        settle(&mut second_loop, &decision_id).await,
        vec![
            DecisionPassOutcome::Executed,
            DecisionPassOutcome::NoticeSettled
        ]
    );
    let expected = AlertUserResult::acknowledged(decision_id.as_str(), DEADLINE, ACKNOWLEDGED_AT);
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            decision_id: decision_id.clone(),
            asker: RAISER.to_owned(),
            result: expected.clone(),
        }]
    );

    // A third process finds nothing left to do, and reads the same result.
    drop(second_loop);
    drop(second_owner);
    let third_owner = service_over(open_store(), &clock);
    let mut third_loop = executor_loop(&third_owner, &notices);
    assert!(third_loop.pass().await.outcomes.is_empty());
    assert_eq!(notices.delivered().len(), 1, "delivered once");
    let settled = third_owner.get(&decision_id).expect("read");
    assert_eq!(settled.state.notice, DecisionNotice::Delivered);
    assert_eq!(
        alert_user_result_of(&settled).expect("the result"),
        expected
    );
}

#[tokio::test]
async fn a_notice_owed_at_a_restart_is_delivered_by_the_next_process() {
    let dir = tempfile::tempdir().expect("tempdir");
    let clock = ManualClock::at(RAISED_AT);
    let open_store =
        || -> Arc<dyn DecisionStore> { Arc::new(SqliteDecisionStore::in_store_path(dir.path())) };
    let notices = Arc::new(RecordingNotices::default());

    // The first process records the acknowledgement and executes it, and
    // stops before it delivers the notice.
    let first_owner = service_over(open_store(), &clock);
    let mut first_loop = executor_loop(&first_owner, &notices);
    let decision = held(&first_owner);
    let decision_id = decision.decision_id.clone();
    clock.set(ACKNOWLEDGED_AT);
    acknowledged(&first_owner, &decision);
    assert_eq!(
        first_loop.pass().await.outcomes,
        vec![(decision_id.clone(), DecisionPassOutcome::Executed)]
    );
    drop(first_loop);
    drop(first_owner);
    assert_eq!(notices.delivered(), Vec::new());

    let second_owner = service_over(open_store(), &clock);
    let mut second_loop = executor_loop(&second_owner, &notices);
    assert_eq!(
        settle(&mut second_loop, &decision_id).await,
        vec![DecisionPassOutcome::NoticeSettled]
    );
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            decision_id: decision_id.clone(),
            asker: RAISER.to_owned(),
            result: AlertUserResult::acknowledged(decision_id.as_str(), DEADLINE, ACKNOWLEDGED_AT),
        }]
    );
}

#[tokio::test]
async fn an_outstanding_permit_preserves_the_acknowledgement_past_the_deadline() {
    let (clock, service) = fixture();
    let alert = held(&service);
    clock.set(ACKNOWLEDGED_AT);
    let row = acknowledged(&service, &alert);
    {
        let _permit = service
            .authorize_execution(
                &row.decision_id,
                &row.descriptor.operation_id,
                &row.descriptor.request_digest,
                &AlertUserApproverCurrent.approver_answer(&row),
            )
            .expect("a permit");
    }

    clock.set(DEADLINE + 1);
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);
    assert_eq!(
        settle(&mut executor, &row.decision_id).await,
        vec![
            DecisionPassOutcome::SettledExecuted,
            DecisionPassOutcome::NoticeSettled,
        ]
    );
    assert_eq!(
        notices.delivered(),
        vec![AlertUserNotice {
            result: AlertUserResult::acknowledged(
                row.decision_id.as_str(),
                DEADLINE,
                ACKNOWLEDGED_AT,
            ),
            decision_id: row.decision_id,
            asker: RAISER.to_owned(),
        }]
    );
}

#[tokio::test]
async fn a_permit_left_outstanding_settles_executed_only_for_an_acknowledgement() {
    let (_clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());

    // Two approved alerts, one acknowledged and one approved with an
    // answer, whose executor was authorized and stopped before it settled
    // either.
    let valid = held(&service);
    let valid_row = acknowledged(&service, &valid);
    let with_an_answer = held(&service);
    present(&service, &with_an_answer);
    let answered_row = service
        .decide(
            &with_an_answer.decision_id,
            &person_decides(&with_an_answer, true)
                .with_answer(an_answer())
                .expect("an answer"),
            &MayAcknowledge,
        )
        .expect("the approval is recorded");
    for row in [&valid_row, &answered_row] {
        let _permit = service
            .authorize_execution(
                &row.decision_id,
                &row.descriptor.operation_id,
                &row.descriptor.request_digest,
                &AlertUserApproverCurrent.approver_answer(row),
            )
            .expect("a permit");
    }

    let mut executor = executor_loop(&service, &notices);
    let pass = executor.pass().await;
    assert_eq!(
        outcomes_of(&pass),
        BTreeMap::from([
            (
                valid.decision_id.clone(),
                vec![DecisionPassOutcome::SettledExecuted]
            ),
            (
                with_an_answer.decision_id.clone(),
                vec![
                    DecisionPassOutcome::SettledReleased,
                    DecisionPassOutcome::ExecutionRefused
                ]
            ),
        ])
    );
    assert_eq!(
        alert_user_result_of(&service.get(&valid.decision_id).expect("read"))
            .expect("the result")
            .outcome(),
        AlertUserOutcome::Acknowledged
    );
    assert_eq!(
        alert_user_result_of(&service.get(&with_an_answer.decision_id).expect("read"))
            .expect("the result")
            .outcome(),
        AlertUserOutcome::Withdrawn
    );
}

/// A hold of `kind` whose request is `request`, made directly with the
/// decision owner.
fn raw_hold(kind: &str, subject: &str, request: &serde_json::Value) -> DecisionHoldRequest {
    DecisionHoldRequest::new(
        DecisionKind::new(kind).expect("kind"),
        DecisionSubjectKey::new(subject).expect("subject key"),
        DecisionOperationId::new(format!("operation:{subject}")).expect("operation id"),
        Sha256Digest::of(request.to_string().as_bytes()),
        DecisionRequestBody::from_value(request).expect("request body"),
        requester(),
        approver_id(),
        DEADLINE,
        DecisionRendering::new("Release build 7 to the stable channel.").expect("rendering"),
        DecisionRenderer::new("render.v1").expect("renderer"),
    )
}

#[test]
fn a_decision_of_another_kind_or_body_version_is_not_an_alert() {
    let (_clock, service) = fixture();
    let alert_body = serde_json::json!({
        "body": ALERT_USER_ALERT_BODY,
        "asker": RAISER,
        "text": TEXT,
    });

    // The control: this body under the kind reads.
    let control = service
        .hold(
            raw_hold(ALERT_USER_ALERT_KIND, "control", &alert_body),
            true,
        )
        .expect("hold");
    assert_eq!(
        AlertUserBody::of(&control).expect("the held body").text,
        TEXT
    );

    // The same body held under another kind is not an alert.
    let another_kind = service
        .hold(raw_hold("release", "another-kind", &alert_body), true)
        .expect("hold");
    let error = AlertUserBody::of(&another_kind).expect_err("another kind");
    assert!(
        matches!(&error, AlertUserError::UnreadableRequest(why) if why.contains("is of kind release")),
        "{error:?}"
    );
    assert!(matches!(
        alert_user_result_of(&another_kind),
        Err(AlertUserError::UnreadableRequest(_))
    ));

    // Nor is a later body version, a body with a field this version does
    // not know, or a body without its text.
    let mut later_version = alert_body.clone();
    later_version["body"] = serde_json::json!("alert_user.alert.v2");
    let mut unknown_field = alert_body.clone();
    unknown_field["priority"] = serde_json::json!("high");
    let no_text = serde_json::json!({"body": ALERT_USER_ALERT_BODY, "asker": RAISER});
    for (subject, request, names) in [
        (
            "later-version",
            later_version,
            "holds the body alert_user.alert.v2",
        ),
        ("unknown-field", unknown_field, "priority"),
        ("no-text", no_text, "text"),
    ] {
        let decision = service
            .hold(raw_hold(ALERT_USER_ALERT_KIND, subject, &request), true)
            .expect("hold");
        let error = AlertUserBody::of(&decision).expect_err(subject);
        assert!(
            matches!(&error, AlertUserError::UnreadableRequest(why) if why.contains(names)),
            "{subject}: {error:?}"
        );
    }
}

#[tokio::test]
async fn an_execution_no_person_decided_or_under_another_binding_commits_nothing() {
    let (_clock, service) = fixture();
    let notices = Arc::new(RecordingNotices::default());
    let executor = AlertUserExecutor::new(notices.clone()).expect("the executor");
    assert_eq!(executor.kind().as_str(), "alert_user.alert");

    // A decision of a kind a model may decide, allowed by its model party:
    // its permit's consent is not a person's.
    let model = principal(PrincipalKind::SharedAgent, "checker");
    let model_key = DecisionPrincipalKey::of(&model).expect("key");
    let request = serde_json::json!({"build": 7});
    let by_a_model = service
        .hold(
            raw_hold("release", "by-a-model", &request).with_reviewer(model_key.clone()),
            true,
        )
        .expect("hold");
    service
        .present(
            &by_a_model.decision_id,
            &PresentationRecord::complete(
                PresentationAudience::Reviewer {
                    reviewer: model_key,
                },
                &by_a_model.descriptor.rendering,
                None,
                reference("session"),
                reference("message-1"),
                RAISED_AT,
            ),
        )
        .expect("present");
    let allowed = service
        .review(
            &by_a_model.decision_id,
            &AttributedReview::new(
                model,
                SessionId::new(),
                reference("call-1"),
                DecisionReviewVerdict::Allow,
                by_a_model.descriptor.rendering.subject_digest(),
            )
            .expect("a verdict"),
        )
        .expect("allowed");
    assert_eq!(allowed.state.phase, DecisionPhase::Approved);
    let model_permit = service
        .authorize_execution(
            &allowed.decision_id,
            &allowed.descriptor.operation_id,
            &allowed.descriptor.request_digest,
            &ConsentEligibilityAnswer::Eligible(Arc::new(MayAcknowledge)),
        )
        .expect("a permit");
    assert_eq!(
        executor.execute(&allowed, &model_permit).await,
        DecisionExecution::Refused(reference("not_a_human_decision"))
    );
    assert_eq!(executor.committed(&allowed).await, Ok(false));

    // A person's permit for one acknowledged alert does not execute
    // another.
    let first = held(&service);
    let first_row = acknowledged(&service, &first);
    let second = held(&service);
    let second_row = acknowledged(&service, &second);
    let permit = service
        .authorize_execution(
            &first_row.decision_id,
            &first_row.descriptor.operation_id,
            &first_row.descriptor.request_digest,
            &AlertUserApproverCurrent.approver_answer(&first_row),
        )
        .expect("a permit");
    assert_eq!(
        executor.execute(&second_row, &permit).await,
        DecisionExecution::Released
    );
    assert_eq!(
        executor.execute(&first_row, &permit).await,
        DecisionExecution::Committed,
        "the control: the permit executes its own alert"
    );
    assert_eq!(executor.committed(&first_row).await, Ok(true));
    assert!(executor.sweep().await.is_empty());
    assert_eq!(notices.delivered(), Vec::new());
}

#[test]
fn the_person_who_acknowledged_is_always_current() {
    let (_clock, service) = fixture();
    let decision = held(&service);
    match AlertUserApproverCurrent.approver_answer(&decision) {
        ConsentEligibilityAnswer::Eligible(evidence) => {
            assert_eq!(evidence.check_current(), Ok(()));
        }
        other => panic!("expected eligible, got {other:?}"),
    }
}

#[test]
fn a_call_has_one_subject_key_verbatim_when_it_fits_and_bounded_when_it_does_not() {
    let run_id = RunId::new();
    let key = |raiser: &str, call_id: &str| {
        alert_user_subject_key(raiser, &run_id, call_id).expect("a subject key")
    };

    // The verbatim form, and the same key for the same call.
    assert_eq!(
        key(RAISER, "call-1").as_str(),
        format!("{RAISER}/{run_id}/call-1")
    );
    assert_eq!(key(RAISER, "call-1"), key(RAISER, "call-1"));

    // A call id too long for a subject key, and one with a control
    // character, take the bounded form: 124 bytes, one key per call.
    let long = "c".repeat(2_000);
    let bounded = [
        key(RAISER, &long),
        key(RAISER, &format!("{long}d")),
        key("member:other", &long),
        key(RAISER, "call\n1"),
        key(RAISER, "call\n2"),
    ];
    for subject_key in &bounded {
        let text = subject_key.as_str();
        assert_eq!(text.len(), 124, "{text}");
        assert!(
            text.starts_with(&format!("alert_user.call:{run_id}:sha256:")),
            "{text}"
        );
        assert!(!text.contains('/'), "never a key of the verbatim form");
    }
    for (index, one) in bounded.iter().enumerate() {
        for other in &bounded[index + 1..] {
            assert_ne!(one, other);
        }
    }
    assert_eq!(
        key(RAISER, &long),
        bounded[0],
        "the same call, the same key"
    );

    // The parts are bound with their lengths: moving a byte from the call
    // id to the raiser is another call.
    let moved =
        alert_user_subject_key(&format!("{RAISER}c"), &run_id, &long[1..]).expect("a subject key");
    assert_ne!(moved, bounded[0]);
}

/// What a released v0.9.19 host reads of a stored decision row, as far as
/// the row's own keys go. `StoredDecision` here is the released row form,
/// byte for byte: lines 368-395 of
/// crates/meerkat-core/src/approval/decision/record.rs at commit
/// 36533a7c8a5f7d12875c1fe512daf56a5332fe44 (blob
/// d7e8b3a632569046b726f985acdfa2784095101a), every member under its
/// released name with its released serde marks and, as there, with
/// `deny_unknown_fields`: a row that holds a key the release does not know
/// is a row it reports unreadable. The members' own types are this build's,
/// so this stand-in judges which keys of a row the released form reads and
/// writes again, and nothing of a member's own shape. The released store
/// decodes a row's JSON into this form and encodes it from this form
/// (crates/meerkat-store/src/approval_decision_store.rs lines 262 and 510 at
/// the same commit, blob b4880af40e1e7c596417874fa917fedd578acb08).
#[allow(dead_code)]
mod released_v0_9_19_stored_decision {
    use meerkat_core::approval::ApprovalConsentDeliveryState;
    use meerkat_core::approval::decision::{
        DecisionDescriptor, DecisionId, DecisionMachineState, DecisionOutcome, DecisionReference,
        PresentationRecord,
    };
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};

    include!("../../tests/fixtures/v0_9_19_stored_decision.rs.txt");

    /// SHA-256 of the fixture, which is the released lines byte for byte.
    pub(super) const FIXTURE_SHA256: &str =
        "da16ecd065146186daefdbf5d65af9c38482748f758828e759e5df9c76c31472";

    pub(super) fn fixture_sha256() -> String {
        format!(
            "{:x}",
            Sha256::digest(include_bytes!(
                "../../tests/fixtures/v0_9_19_stored_decision.rs.txt"
            ))
        )
    }

    /// The row the released form reads from `stored`.
    pub(super) fn read(stored: &[u8]) -> Result<StoredDecision, serde_json::Error> {
        serde_json::from_slice(stored)
    }
}

/// A host put back to 0.9.19 reads every row this release stores for an
/// alert: while it is open, once a person acknowledged it, and after its
/// notice was delivered. The alert's kind is a string to that host, and
/// the acknowledgement adds no member to a row: the released form reads the
/// row whole and writes the same bytes again.
#[tokio::test]
async fn a_stored_alert_open_and_acknowledged_is_read_by_the_released_v0_9_19_row_form() {
    use released_v0_9_19_stored_decision as released;
    assert_eq!(released::fixture_sha256(), released::FIXTURE_SHA256);

    let dir = tempfile::tempdir().expect("tempdir");
    let clock = ManualClock::at(RAISED_AT);
    let store: Arc<dyn DecisionStore> = Arc::new(SqliteDecisionStore::in_store_path(dir.path()));
    let service = service_over(store, &clock);
    let notices = Arc::new(RecordingNotices::default());
    let mut executor = executor_loop(&service, &notices);

    let open = held(&service);
    let decision_id = open.decision_id.clone();
    present(&service, &open);
    let shown = service.get(&decision_id).expect("read");
    clock.set(ACKNOWLEDGED_AT);
    let approved = acknowledged(&service, &open);
    assert_eq!(
        settle(&mut executor, &decision_id).await,
        vec![
            DecisionPassOutcome::Executed,
            DecisionPassOutcome::NoticeSettled
        ]
    );
    let settled = service.get(&decision_id).expect("read");
    assert_eq!(settled.state.phase, DecisionPhase::Executed);
    assert_eq!(settled.state.notice, DecisionNotice::Delivered);

    for (stage, row) in [
        ("open", &open),
        ("shown", &shown),
        ("acknowledged", &approved),
        ("acknowledged and told", &settled),
    ] {
        // The store's own bytes of the row.
        let stored = serde_json::to_vec(row).expect("the row's stored form");
        let read = released::read(&stored)
            .unwrap_or_else(|error| panic!("{stage}: the released form refuses the row: {error}"));
        assert_eq!(read.decision_id, decision_id, "{stage}");
        assert_eq!(read.descriptor.kind.as_str(), "alert_user.alert", "{stage}");
        assert_eq!(read.state, row.state, "{stage}");
        assert_eq!(read.outcome, row.outcome, "{stage}");
        assert_eq!(
            serde_json::to_vec(&read).expect("the released form writes the row"),
            stored,
            "{stage}: the released form writes the bytes it read"
        );
    }

    // The control: the released form refuses a row with a key it does not
    // know, so the reads above show that an alert's rows hold none.
    let mut with_a_later_key =
        serde_json::to_value(&settled).expect("the row's stored form as a value");
    with_a_later_key["acknowledged_by"] = serde_json::json!("alice");
    let error = released::read(&serde_json::to_vec(&with_a_later_key).expect("encode"))
        .expect_err("a key the release does not know");
    assert!(error.to_string().contains("acknowledged_by"), "{error}");
}
