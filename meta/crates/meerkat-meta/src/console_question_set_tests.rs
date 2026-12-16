//! Question sets on the Console and on the stdio gating methods
//! (`crate::ask_user`): a member's `ask_user` call holds a durable decision
//! of kind `ask_user.questions`, `meta/gating/questions` lists the open
//! sets, and `meta/gating/decide` hands a person's answer to the decision
//! owner for that one kind, under the checks of an approval's decide.
//!
//! The rows on the field a refused decide names cover an alert's
//! acknowledgement beside a question set's answer: the two are branches of
//! the one decide and name a field by one rule.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicU64, Ordering};

use meerkat_core::alert_user::ALERT_USER_TOOL;
use meerkat_core::approval::ApprovalAssurance;
use meerkat_core::approval::decision::{
    ApproverId, DECIDED_BY_PEOPLE_ONLY, DecisionAnswer, DecisionEvidence, DecisionHoldRequest,
    DecisionId, DecisionKind, DecisionOperationId, DecisionPhase, DecisionPrincipalKey,
    DecisionRenderer, DecisionRendering, DecisionRequestBody, DecisionSubjectKey, Sha256Digest,
    StoredDecision,
};
use meerkat_core::ask_user::{
    ASK_USER_TOOL, AskUserAnswer, AskUserHost, AskUserOutcome, AskUserQuestionSet, AskUserRequest,
    AskUserResult,
};
use meerkat_core::{PrincipalKind, PrincipalRef, RunId, TrustDomainId};
use meerkat_runtime::ask_user::{ASK_USER_QUESTIONS_KIND, AskUserNotice, AskUserNotices};
use meerkat_runtime::decision::{DecisionClock, DecisionClockError, DurableDecisionService};

use super::console_human_admission_tests::{BOB, state};
use super::console_token_lapse_tests::{
    console_rpc_as, durable_fences, human_claims, now_seconds, token,
};
use super::*;
use crate::ask_user::{
    AskUserDriver, AskUserSlot, AskUserSurface, MemberAskUserHost, STOCK_MEMBER_TOOLS,
    ask_user_notice_key, ask_user_result_input, spawn_ask_user_driver,
};
use crate::console_schedules::{
    ConsoleScheduleDoor, ConsoleScheduleDoorSlot, ConsoleScheduledSend,
};
use crate::durable_decisions::RuntimeDecisions;
use crate::identity_creation::IDENTITY_TOOLS;

const QUESTIONS: &str = "meta/gating/questions";
const DECIDE: &str = "meta/gating/decide";
const CAROL: &str = "carol@example.test";
const DAVE: &str = "dave@example.test";
const ISSUER: &str = "https://trusted.meta.localhost";
/// The asking member of most rows, and another member.
const ASKER: &str = "agent-a";
const OTHER: &str = "agent-b";
const DECISIONS_FILE: &str = "approval_decisions.sqlite3";

/// A Console send path that sends nothing: installed, it says the runtime
/// serves a Console, and whether a person can decide on it.
struct NoSends {
    a_person_decides: bool,
}

#[async_trait::async_trait]
impl ConsoleScheduleDoor for NoSends {
    fn takes_a_persons_decision(&self) -> bool {
        self.a_person_decides
    }

    fn refuses_every_caller(&self) -> bool {
        false
    }

    async fn send(
        &self,
        _send: &ConsoleScheduledSend,
        _delivery_key: &str,
        _fire: Option<crate::schedule_wiring::ConsoleFireOf>,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// The send path of a Console that requires sign-in and trusts no signing
/// key: it is one a person decides on, as the check that holds a set reads
/// it, and it refuses every caller.
struct AdmitsNobody;

#[async_trait::async_trait]
impl ConsoleScheduleDoor for AdmitsNobody {
    fn takes_a_persons_decision(&self) -> bool {
        true
    }

    fn refuses_every_caller(&self) -> bool {
        true
    }

    async fn send(
        &self,
        _send: &ConsoleScheduledSend,
        _delivery_key: &str,
        _fire: Option<crate::schedule_wiring::ConsoleFireOf>,
    ) -> Result<(), String> {
        Ok(())
    }
}

/// A clock a row moves.
struct RowClock(AtomicU64);

impl DecisionClock for RowClock {
    fn now_ms(&self) -> Result<u64, DecisionClockError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

/// The notices the executor handed over, each settled as admitted.
#[derive(Default)]
struct Told {
    notices: std::sync::Mutex<Vec<AskUserNotice>>,
}

impl Told {
    fn all(&self) -> Vec<AskUserNotice> {
        self.notices.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl AskUserNotices for Told {
    async fn deliver(
        &self,
        notice: &AskUserNotice,
    ) -> Option<meerkat_core::approval::ApprovalConsentDeliveryState> {
        self.notices.lock().unwrap().push(notice.clone());
        Some(
            meerkat_core::approval::ApprovalConsentDeliveryState::Admitted {
                session_id: meerkat_core::SessionId::new(),
                input_id: "input-1".to_string(),
            },
        )
    }
}

/// Wait until `done` says so, at most 30 s.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting until {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn decisions_in(state_dir: &std::path::Path, name: &str, speaks: bool) -> RuntimeDecisions {
    RuntimeDecisions::in_state_dir(
        state_dir,
        meerkat_core::RealmId::parse("team").expect("realm"),
        crate::durable_decisions::DecisionIngressDeclarations::default(),
        // The runtime's metadata store, in its state directory: the
        // decide events of the Console are bound there.
        Arc::new(
            crate::runtime::SqliteMetadataStore::open(state_dir.join("metadata.sqlite3"))
                .expect("metadata store"),
        ),
        name,
        speaks,
    )
}

/// What a row's Console is built from.
struct Setup {
    decisions: RuntimeDecisionState,
    fences: crate::auth::session_fence::ConsoleSessionFences,
    access: Option<AccessController>,
}

impl Setup {
    /// An enforced Console (verified tokens only) admitting BOB, CAROL and
    /// DAVE, with an access controller that enforces nothing and knows the
    /// rows' members (a Console that tells its people apart shows a member
    /// it does not know to none of them).
    fn enforced() -> Self {
        Self::bare().access(crate::access::AccessControlConfig::default())
    }

    /// [`Self::enforced`] with no access controller at all.
    fn bare() -> Self {
        let mut decisions = state().decisions;
        decisions
            .auth
            .email_allowlist
            .extend([CAROL.to_string(), DAVE.to_string()]);
        Self {
            decisions,
            fences: crate::auth::session_fence::ConsoleSessionFences::detached(),
            access: None,
        }
    }

    fn access(mut self, config: crate::access::AccessControlConfig) -> Self {
        let access = AccessController::new(config).expect("access controller");
        for member in [ASKER, OTHER] {
            access.record_agent_attributes(crate::access::AgentResourceAttributes {
                identity: member.to_string(),
                agent_id: None,
                role: Some("worker".to_string()),
                labels: BTreeMap::new(),
            });
        }
        self.access = Some(access);
        self
    }
}

/// A Console over a mob runtime whose members' question sets are held in
/// the durable decisions of a state directory.
struct QuestionConsole {
    app: Router,
    runtime: MobRuntime,
    name: String,
    decisions: RuntimeDecisions,
    /// The Console send path the surface reads as "a Console is served".
    doors: ConsoleScheduleDoorSlot,
    _owner: Arc<tokio::sync::Mutex<MetaRuntimeHandle>>,
    _directory: tempfile::TempDir,
}

impl QuestionConsole {
    /// The Console `name` over `decisions`, serving a Console.
    async fn start(name: &str, setup: Setup, decisions: RuntimeDecisions) -> Self {
        Self::start_as(
            name,
            setup,
            decisions,
            crate::mob_composition_manifest::CompositionAuthority::default(),
        )
        .await
    }

    /// [`Self::start`] over a runtime launched under `authority`: a
    /// candidate launch with `CompositionAuthority::NonAuthoritative`.
    async fn start_as(
        name: &str,
        setup: Setup,
        decisions: RuntimeDecisions,
        authority: crate::mob_composition_manifest::CompositionAuthority,
    ) -> Self {
        let owner = crate::start_meta_runtime(
            crate::MetaConfig {
                modules: vec![],
                discovery: crate::DiscoverySpec {
                    namespace: name.to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            },
            vec![],
            Duration::from_secs(1),
        )
        .expect("gating owner");
        let owner = Arc::new(tokio::sync::Mutex::new(owner));
        let (directory, runtime) =
            super::tests::build_empty_console_test_runtime_as(name, authority)
                .await
                .expect("console runtime");
        let doors = ConsoleScheduleDoorSlot::default();
        // The Console's own fact, as its send path states it.
        doors.install(Arc::new(NoSends {
            a_person_decides: crate::runtime::console_takes_a_persons_decision(
                &setup.decisions,
                setup.access.as_ref(),
            ),
        }));
        runtime
            .ask_user_slot()
            .fill(AskUserSurface::new(decisions.clone(), doors.served(), name));
        let app = console_json_router_with_state(ConsoleJsonState {
            decisions: setup.decisions,
            session_fences: setup.fences,
            runtime: Some(runtime.clone()),
            module_runtime: Some(owner.clone()),
            access: setup.access,
            durable_decisions: decisions.clone(),
            mcp_door: ConsoleMcpDoor::On,
            ..state()
        });
        Self {
            app,
            runtime,
            name: name.to_string(),
            decisions,
            doors,
            _owner: owner,
            _directory: directory,
        }
    }

    /// The host of the member `asker` of this Console's mob.
    fn host(&self, asker: &str) -> MemberAskUserHost {
        MemberAskUserHost::new(
            self.runtime.ask_user_slot().clone(),
            self.name.clone(),
            asker.to_string(),
        )
    }

    /// `asker` asks the row's question set in the call `call_id`.
    async fn ask(&self, asker: &str, call_id: &str) -> AskUserResult {
        ask(&self.host(asker), call_id, 3600).await
    }

    /// `asker` asks, and the pending id of the set it holds.
    async fn asked(&self, asker: &str, call_id: &str) -> String {
        let result = self.ask(asker, call_id).await;
        assert_eq!(result.outcome, AskUserOutcome::Asked, "{result:?}");
        result.request_id.expect("an asked set has a request id")
    }

    fn row(&self, pending_id: &str) -> StoredDecision {
        self.decisions
            .owner()
            .get(&DecisionId::new(pending_id.to_string()).expect("decision id"))
            .expect("decision row")
    }

    fn digest(&self, pending_id: &str) -> String {
        self.row(pending_id).descriptor.subject_digest.to_string()
    }

    /// The pending ids `token` is listed.
    async fn listed(&self, token: Option<&str>) -> Vec<String> {
        let answer = console_rpc_as(&self.app, token, QUESTIONS, json!({})).await;
        answer["result"]["question_sets"]
            .as_array()
            .unwrap_or_else(|| panic!("a list of question sets: {answer}"))
            .iter()
            .map(|set| set["pending_id"].as_str().expect("pending id").to_string())
            .collect()
    }

    /// Answer `pending_id` as `token`: the first choice of the first
    /// question, the second question skipped. An id that names no decision
    /// is sent with a digest of nothing.
    async fn answer(&self, token: Option<&str>, pending_id: &str) -> Value {
        let digest = DecisionId::new(pending_id.to_string())
            .ok()
            .and_then(|id| self.decisions.owner().get(&id).ok())
            .map_or_else(
                || Sha256Digest::of(b"no set").to_string(),
                |row| row.descriptor.subject_digest.to_string(),
            );
        self.decide(
            token,
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": digest,
                "answers": [choice("q1", "a")],
            }),
        )
        .await
    }

    async fn decide(&self, token: Option<&str>, params: Value) -> Value {
        console_rpc_as(&self.app, token, DECIDE, params).await
    }

    /// Arm the driver of the kind's executor over this Console's decisions,
    /// handing the notices to `told`: it starts at once when the store
    /// holds a set, otherwise at the first set held through the surface.
    fn drive(&self, told: &Arc<Told>) -> AskUserDriver {
        spawn_ask_user_driver(
            &self.decisions,
            Arc::clone(told) as Arc<dyn AskUserNotices>,
            Duration::from_hours(1),
            self.runtime
                .ask_user_slot()
                .held_signal()
                .expect("the surface is filled"),
        )
        .expect("the driver is armed")
    }

    async fn stop(self) {
        let _ = self.runtime.handle().stop().await;
    }
}

/// The row's question set: one question with a written answer allowed and a
/// recommendation, one without.
fn question_set() -> AskUserQuestionSet {
    serde_json::from_value(json!({
        "title": "Release plan",
        "questions": [
            {
                "id": "q1",
                "prompt": "Which day?",
                "choices": [{"id": "a", "label": "Monday"}, {"id": "b", "label": "Friday"}],
                "allow_free_text": true,
                "recommended": "a",
            },
            {
                "id": "q2",
                "prompt": "Who announces it?",
                "choices": [{"id": "x", "label": "The team"}, {"id": "y", "label": "Nobody"}],
            },
        ],
    }))
    .expect("question set")
}

async fn ask(host: &MemberAskUserHost, call_id: &str, timeout_seconds: u64) -> AskUserResult {
    try_ask(host, call_id, timeout_seconds)
        .await
        .expect("the host takes the call")
}

async fn try_ask(
    host: &MemberAskUserHost,
    call_id: &str,
    timeout_seconds: u64,
) -> Result<AskUserResult, meerkat_core::ask_user::AskUserRefusal> {
    host.ask(AskUserRequest {
        questions: &question_set(),
        timeout: Duration::from_secs(timeout_seconds),
        run_id: &RunId::new(),
        call_id,
    })
    .await
}

fn choice(question: &str, choice: &str) -> Value {
    json!({"question_id": question, "answer": {"kind": "choice", "choice_id": choice}})
}

fn text(question: &str, text: &str) -> Value {
    json!({"question_id": question, "answer": {"kind": "free_text", "text": text}})
}

/// BOB's verified token, with the signed login `sid`.
fn bob() -> String {
    let mut claims = human_claims();
    claims["sid"] = json!("login-7");
    token(claims, Some(now_seconds() + 3600))
}

/// CAROL's verified token.
fn carol() -> String {
    token(
        json!({ "sub": format!("oidc-sub-{CAROL}"), "email": CAROL, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    )
}

fn refusal_kind(answer: &Value) -> &Value {
    &answer["error"]["data"]["kind"]
}

fn rule(id: &str, subject: &str, actions: &[&str], agents: &[&str]) -> crate::access::AccessRule {
    crate::access::AccessRule {
        id: id.to_string(),
        subjects: vec![subject.to_string()],
        actions: actions.iter().map(|action| (*action).to_string()).collect(),
        agents: agents.iter().map(|agent| (*agent).to_string()).collect(),
        ..crate::access::AccessRule::default()
    }
}

/// Access control enforced: BOB administers; CAROL reads and decides gating
/// and may view `OTHER` only.
fn carol_sees_other_only() -> crate::access::AccessControlConfig {
    crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![BOB.to_string()],
        rules: vec![
            rule(
                "carol-gating",
                CAROL,
                &[ACTION_GATING_VIEW, ACTION_GATING_DECIDE],
                &[],
            ),
            rule("carol-agents", CAROL, &[ACTION_AGENT_VIEW], &[OTHER]),
        ],
        ..crate::access::AccessControlConfig::default()
    }
}

/// A signed-in person answers a set on the Console: the decision is
/// executed with the typed answer in its human evidence (person
/// authenticated, in the login it was made in, on the ingress `console`),
/// and the asking member is told exactly once, with the typed answers; a
/// second executor pass sends nothing.
#[tokio::test]
async fn a_person_answers_a_set_and_its_asker_is_told_once() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-answer",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-answer", true),
    )
    .await;
    // The call and its replay (the same run and call id) hold one set.
    let run_id = RunId::new();
    let set = question_set();
    let call = AskUserRequest {
        questions: &set,
        timeout: Duration::from_hours(1),
        run_id: &run_id,
        call_id: "call-1",
    };
    let host = console.host(ASKER);
    let asked = host.ask(call).await.expect("the host takes the call");
    let replayed = host.ask(call).await.expect("the host takes the replay");
    let pending_id = asked.request_id.clone().expect("an asked set");
    let listed = console.listed(Some(&bob())).await;
    let decided = console.answer(Some(&bob()), &pending_id).await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the asker is told", || !told.all().is_empty()).await;
    until("the decision is settled", || {
        console.row(&pending_id).notice_receipt.is_some()
    })
    .await;
    let passes = driver.passes();
    console.decisions.notify_work();
    until("another pass was made", || driver.passes() > passes).await;
    let row = console.row(&pending_id);
    let notices = told.all();
    driver.shutdown().await;
    console.stop().await;

    assert_eq!(asked.outcome, AskUserOutcome::Asked, "{asked:?}");
    assert_eq!(replayed, asked, "a replayed call answers the set it held");
    assert_eq!(listed, vec![pending_id.clone()]);
    assert_eq!(
        decided["result"],
        json!({
            "pending_id": pending_id,
            "kind": "question_set",
            "outcome": "answered",
            "decided_at_ms": row.state.decided_at_ms,
        }),
        "{decided}"
    );
    assert_eq!(row.state.phase, DecisionPhase::Executed, "{row:?}");
    let Some(DecisionEvidence::Human {
        assurance,
        authentication_scope,
        authentication_scope_digest,
        ingress,
        approve,
        reason,
        answer,
        ..
    }) = row.outcome.as_ref().map(|outcome| &outcome.evidence)
    else {
        panic!("human evidence: {row:?}");
    };
    assert_eq!(*assurance, ApprovalAssurance::PersonAuthenticated);
    assert_eq!(ingress.as_str(), "console");
    assert!(*approve);
    assert_eq!(*reason, None);
    assert_eq!(*authentication_scope, None, "the login itself is not kept");
    assert_eq!(
        authentication_scope_digest
            .as_ref()
            .map(ToString::to_string),
        Some(Sha256Digest::of(b"login-7").to_string())
    );
    let Some(DecisionAnswer::AskUser { answers }) = answer else {
        panic!("a typed answer: {row:?}");
    };
    assert_eq!(
        serde_json::to_value(answers).unwrap(),
        json!([choice("q1", "a")])
    );
    assert_eq!(notices.len(), 1, "told exactly once: {notices:?}");
    let notice = &notices[0];
    assert_eq!(notice.asker, ASKER);
    assert_eq!(notice.result.outcome, AskUserOutcome::Answered);
    assert_eq!(
        serde_json::to_value(&notice.result.answers).unwrap(),
        json!([
            choice("q1", "a"),
            {"question_id": "q2", "answer": {"kind": "unanswered"}},
        ])
    );
    // The input the asker receives: the label, then the typed result.
    let input = ask_user_result_input(&notice.result).unwrap();
    let (label, document) = input.split_once('\n').expect("a label line");
    assert_eq!(label, "ask_user_result");
    assert_eq!(
        serde_json::from_str::<AskUserResult>(document).unwrap(),
        notice.result
    );
    assert_eq!(
        ask_user_notice_key(&pending_id),
        format!("ask-user:{pending_id}")
    );
}

/// A dismissal, the deadline and an administrator's withdraw each reach the
/// asker: `dismissed`, `timed_out` with every question unanswered, and
/// `withdrawn`. A set past its deadline is no longer listed, before any
/// pass recorded its expiry.
#[tokio::test]
async fn a_dismissal_the_deadline_and_a_withdraw_reach_the_asker() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let now_ms = now_seconds() * 1000;
    let clock = Arc::new(RowClock(AtomicU64::new(now_ms)));
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            state_dir.path(),
        )),
        clock.clone(),
    );
    let decisions =
        decisions_in(state_dir.path(), "questions-ends", true).with_owner_for_test(owner);
    let console = QuestionConsole::start(
        "questions-ends",
        Setup::enforced().access(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![BOB.to_string()],
            ..crate::access::AccessControlConfig::default()
        }),
        decisions.clone(),
    )
    .await;
    console.runtime.ask_user_slot().fill(
        AskUserSurface::new(decisions, console.doors.served(), "questions-ends")
            .with_clock(clock.clone()),
    );
    let dismissed = console.asked(ASKER, "dismissed").await;
    let withdrawn = console.asked(ASKER, "withdrawn").await;
    let late = ask(&console.host(ASKER), "late", 60)
        .await
        .request_id
        .expect("asked");
    let dismissal = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": dismissed,
                "decision": "reject",
                "presented_digest": console.digest(&dismissed),
            }),
        )
        .await;
    let withdrawal = console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/withdraw",
        json!({ "decision_id": withdrawn }),
    )
    .await;
    let listed_before = console.listed(Some(&bob())).await;
    clock.0.store(now_ms + 61_000, Ordering::SeqCst);
    let listed_after = console.listed(Some(&bob())).await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the three askers are told", || told.all().len() == 3).await;
    let notices = told.all();
    driver.shutdown().await;
    console.stop().await;

    assert_eq!(
        dismissal["result"]["outcome"],
        json!("dismissed"),
        "{dismissal}"
    );
    assert_eq!(dismissal["result"]["kind"], json!("question_set"));
    assert!(withdrawal["error"].is_null(), "{withdrawal}");
    assert_eq!(
        listed_before,
        vec![late.clone()],
        "ended sets are not listed"
    );
    assert_eq!(
        listed_after,
        Vec::<String>::new(),
        "a set past its deadline"
    );
    let outcome_of = |pending_id: &str| {
        let notice = notices
            .iter()
            .find(|notice| notice.decision_id.as_str() == pending_id)
            .unwrap_or_else(|| panic!("the notice of {pending_id}: {notices:?}"));
        assert!(
            notice
                .result
                .answers
                .iter()
                .all(|answer| answer.answer == AskUserAnswer::Unanswered),
            "{notice:?}"
        );
        assert_eq!(notice.result.answers.len(), 2);
        notice.result.outcome
    };
    assert_eq!(outcome_of(&dismissed), AskUserOutcome::Dismissed);
    assert_eq!(outcome_of(&withdrawn), AskUserOutcome::Withdrawn);
    assert_eq!(outcome_of(&late), AskUserOutcome::TimedOut);
}

/// A restart. A runtime over a state directory whose store already holds a
/// set starts the executor's driver at once, with no new set held, and its
/// first passes settle what the earlier runtime left: an answer it took and
/// never executed is executed and its asker told. A set the earlier runtime
/// held is listed, answered and its notice delivered by the second.
#[tokio::test]
async fn a_set_survives_a_restart() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let first = QuestionConsole::start(
        "questions-restart-1",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-restart-1", true),
    )
    .await;
    let pending_id = first.asked(ASKER, "call-1").await;
    // Answered in the first runtime, which runs no driver: left approved.
    let left_id = first.asked(OTHER, "call-2").await;
    let left = first.answer(Some(&bob()), &left_id).await;
    let left_phase = first.row(&left_id).state.phase;
    first.stop().await;

    let second = QuestionConsole::start(
        "questions-restart-2",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-restart-2", true),
    )
    .await;
    let told = Arc::new(Told::default());
    let driver = second.drive(&told);
    until(
        "the driver started at once and settled what was left",
        || driver.passes().is_some() && !told.all().is_empty(),
    )
    .await;
    let settled = told.all();
    let settled_phase = second.row(&left_id).state.phase;
    let listed = second.listed(Some(&bob())).await;
    let decided = second.answer(Some(&bob()), &pending_id).await;
    until("the second asker is told", || told.all().len() == 2).await;
    let notices = told.all();
    driver.shutdown().await;
    second.stop().await;

    assert_eq!(left["result"]["outcome"], json!("answered"), "{left}");
    assert_eq!(left_phase, DecisionPhase::Approved);
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(settled[0].decision_id.as_str(), left_id);
    assert_eq!(settled[0].result.outcome, AskUserOutcome::Answered);
    assert_eq!(settled_phase, DecisionPhase::Executed);
    assert_eq!(listed, vec![pending_id.clone()]);
    assert_eq!(decided["result"]["outcome"], json!("answered"), "{decided}");
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert_eq!(notices[1].decision_id.as_str(), pending_id);
    assert_eq!(notices[1].result.outcome, AskUserOutcome::Answered);
}

/// A Console on which BOB, an access admin, reads every decision and
/// answers every set.
fn bob_administers() -> Setup {
    Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![BOB.to_string()],
        ..crate::access::AccessControlConfig::default()
    })
}

/// The subject key of the decision that holds a call whose asker, run id
/// and call id make no valid key verbatim: `ask_user.call:`, the run id,
/// and the SHA-256 of the three, each preceded by its byte length as an
/// 8-byte big-endian unsigned integer.
fn bounded_subject_key(asker: &str, run_id: &RunId, call_id: &str) -> String {
    let run = run_id.to_string();
    let mut material = Vec::new();
    for field in [asker, run.as_str(), call_id] {
        material.extend(u64::try_from(field.len()).expect("a length").to_be_bytes());
        material.extend(field.as_bytes());
    }
    format!("ask_user.call:{run}:{}", Sha256Digest::of(&material))
}

/// A member's call whose provider issued a 2,000-byte tool-call id holds a
/// set as any call does: `meta/gating/questions` lists it with its asker
/// and its questions, `meta/decisions/list` and `meta/decisions/get` show
/// its decision, under a subject key within a reference's limit that names
/// the call's run, a replay of the call answers the same request, a person
/// answers it on the Console and its asker is told once. A pending id
/// nothing holds is answered as it was before the set was held.
#[tokio::test]
async fn a_set_asked_in_a_call_with_a_long_id_is_listed_answered_and_its_asker_told() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-long-call",
        bob_administers(),
        decisions_in(state_dir.path(), "questions-long-call", true),
    )
    .await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let unknown_before = console.answer(Some(&bob()), &unknown).await;
    let run_id = RunId::new();
    let set = question_set();
    let call_id = "c".repeat(2_000);
    let call = AskUserRequest {
        questions: &set,
        timeout: Duration::from_hours(1),
        run_id: &run_id,
        call_id: &call_id,
    };
    let host = console.host(ASKER);
    let asked = host
        .ask(call)
        .await
        .expect("the host takes a call with a long tool-call id");
    let replayed = host.ask(call).await.expect("the host takes the replay");
    let pending_id = asked.request_id.clone().expect("an asked set");
    let questions = console_rpc_as(&console.app, Some(&bob()), QUESTIONS, json!({})).await;
    let pages = decision_pages(
        &console,
        &bob(),
        &json!({ "kind": ASK_USER_QUESTIONS_KIND }),
    )
    .await;
    let got = console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/get",
        json!({ "decision_id": pending_id }),
    )
    .await;
    let held = console.row(&pending_id);
    let unknown_after = console.answer(Some(&bob()), &unknown).await;
    let decided = console.answer(Some(&bob()), &pending_id).await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the asker is told", || !told.all().is_empty()).await;
    until("the decision is settled", || {
        console.row(&pending_id).notice_receipt.is_some()
    })
    .await;
    let passes = driver.passes();
    console.decisions.notify_work();
    until("another pass was made", || driver.passes() > passes).await;
    let row = console.row(&pending_id);
    let notices = told.all();
    driver.shutdown().await;
    console.stop().await;

    assert_eq!(asked.outcome, AskUserOutcome::Asked, "{asked:?}");
    assert_eq!(replayed, asked, "a replayed call answers the set it held");
    let subject_key = bounded_subject_key(ASKER, &run_id, &call_id);
    assert_eq!(held.descriptor.subject_key.as_str(), subject_key);
    assert_eq!(subject_key.len(), 122);
    assert!(!subject_key.contains('/'), "{subject_key}");

    // The questions list: the set with its asker and its questions.
    let listed = questions["result"]["question_sets"]
        .as_array()
        .unwrap_or_else(|| panic!("a list of question sets: {questions}"));
    assert_eq!(listed.len(), 1, "{questions}");
    assert_eq!(listed[0]["pending_id"], json!(pending_id), "{questions}");
    assert_eq!(
        listed[0]["origin"],
        json!({ "identity": ASKER }),
        "{questions}"
    );
    assert_eq!(listed[0]["title"], json!("Release plan"), "{questions}");
    assert_eq!(
        listed[0]["questions"],
        serde_json::to_value(&set).unwrap()["questions"],
        "{questions}"
    );
    assert_eq!(
        listed[0]["subject_digest"],
        json!(held.descriptor.subject_digest.to_string()),
        "{questions}"
    );

    // The decision list and the read of the decision: a row like any other.
    assert_eq!(pages.len(), 1, "{pages:?}");
    let listed_decisions = pages[0]["result"]["decisions"]
        .as_array()
        .unwrap_or_else(|| panic!("a page of decisions: {pages:?}"));
    assert_eq!(listed_decisions.len(), 1, "{pages:?}");
    assert_eq!(
        listed_decisions[0]["decision_id"],
        json!(pending_id),
        "{pages:?}"
    );
    assert_eq!(
        listed_decisions[0]["subject_key"],
        json!(subject_key),
        "{pages:?}"
    );
    assert!(got["error"].is_null(), "{got}");
    let got = got.to_string();
    assert!(got.contains(&pending_id), "{got}");
    assert!(got.contains(&subject_key), "{got}");
    assert!(
        !got.contains(&call_id),
        "the read carries no 2,000-byte call id"
    );

    assert_eq!(
        unknown_after, unknown_before,
        "a pending id nothing holds is answered as before"
    );
    assert!(unknown_after["error"]["code"].is_i64(), "{unknown_after}");
    assert_eq!(
        decided["result"],
        json!({
            "pending_id": pending_id,
            "kind": "question_set",
            "outcome": "answered",
            "decided_at_ms": row.state.decided_at_ms,
        }),
        "{decided}"
    );
    assert_eq!(row.state.phase, DecisionPhase::Executed, "{row:?}");
    assert_eq!(notices.len(), 1, "told exactly once: {notices:?}");
    assert_eq!(notices[0].decision_id.as_str(), pending_id);
    assert_eq!(notices[0].asker, ASKER);
    assert_eq!(notices[0].result.outcome, AskUserOutcome::Answered);
}

/// A set held for a call with a 2,000-byte tool-call id survives a restart
/// of its runtime: the next runtime lists it, a person answers it by its id
/// and its asker is told.
#[tokio::test]
async fn a_set_asked_in_a_call_with_a_long_id_survives_a_restart() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let run_id = RunId::new();
    let set = question_set();
    let call_id = "c".repeat(2_000);
    let call = AskUserRequest {
        questions: &set,
        timeout: Duration::from_hours(1),
        run_id: &run_id,
        call_id: &call_id,
    };
    let first = QuestionConsole::start(
        "questions-long-restart-1",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-long-restart-1", true),
    )
    .await;
    let asked = first
        .host(ASKER)
        .ask(call)
        .await
        .expect("the host takes a call with a long tool-call id");
    let pending_id = asked.request_id.clone().expect("an asked set");
    first.stop().await;

    let second = QuestionConsole::start(
        "questions-long-restart-2",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-long-restart-2", true),
    )
    .await;
    let listed = second.listed(Some(&bob())).await;
    let told = Arc::new(Told::default());
    let driver = second.drive(&told);
    let decided = second.answer(Some(&bob()), &pending_id).await;
    until("the asker is told", || !told.all().is_empty()).await;
    let notices = told.all();
    let row = second.row(&pending_id);
    driver.shutdown().await;
    second.stop().await;

    assert_eq!(asked.outcome, AskUserOutcome::Asked, "{asked:?}");
    assert_eq!(listed, vec![pending_id.clone()]);
    assert_eq!(
        row.descriptor.subject_key.as_str(),
        bounded_subject_key(ASKER, &run_id, &call_id)
    );
    assert_eq!(decided["result"]["outcome"], json!("answered"), "{decided}");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].decision_id.as_str(), pending_id);
    assert_eq!(notices[0].result.outcome, AskUserOutcome::Answered);
}

#[path = "console_idle_decision_driver_tests.rs"]
mod idle_decision_drivers;

/// Several first sets arriving together start one driver: every call is
/// answered `asked`, none waits for another, and each set's end reaches its
/// asker exactly once.
#[tokio::test]
async fn first_sets_arriving_together_start_one_driver() {
    const TOGETHER: usize = 8;
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-together",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-together", true),
    )
    .await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    let passes_before = driver.passes();
    let hosts: Vec<MemberAskUserHost> = (0..TOGETHER)
        .map(|n| console.host(&format!("agent-{n}")))
        .collect();
    let results = tokio::time::timeout(
        Duration::from_secs(30),
        futures::future::join_all(hosts.iter().map(|host| try_ask(host, "call-1", 3600))),
    )
    .await;
    until("the driver started", || driver.passes().is_some()).await;
    // While the one driver runs, its claim of the kind is held: no other
    // executor of the kind can start beside it.
    let second_claim = console
        .decisions
        .owner()
        .claim_executor_kind(&DecisionKind::new(ASK_USER_QUESTIONS_KIND).expect("kind"));
    let results = results.expect("no call waits for another");
    let mut pending_ids = Vec::new();
    for result in &results {
        let result = result.as_ref().expect("the host takes the call");
        pending_ids.push(result.request_id.clone().expect("an asked set"));
    }
    for pending_id in &pending_ids {
        console
            .decisions
            .owner()
            .withdraw(
                &DecisionId::new(pending_id.clone()).expect("decision id"),
                &meerkat_runtime::decision::DecisionWithdrawer::Host,
            )
            .expect("withdraw");
    }
    console.decisions.notify_work();
    until("every asker is told", || told.all().len() >= TOGETHER).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let notices = told.all();
    driver.shutdown().await;
    console.stop().await;

    assert_eq!(passes_before, None, "armed, not started");
    assert!(
        matches!(
            second_claim,
            Err(meerkat_runtime::decision::DecisionError::ExecutorHeld)
        ),
        "the kind's executor claim is held by the one driver"
    );
    pending_ids.sort();
    pending_ids.dedup();
    assert_eq!(pending_ids.len(), TOGETHER, "one set per call");
    let mut told_ids: Vec<String> = notices
        .iter()
        .map(|notice| notice.decision_id.to_string())
        .collect();
    told_ids.sort();
    assert_eq!(told_ids, pending_ids, "each asker is told exactly once");
    assert!(
        notices
            .iter()
            .all(|notice| notice.result.outcome == AskUserOutcome::Withdrawn),
        "{notices:?}"
    );
}

/// Who may answer. A person who may not view the asking member gets the
/// existing `access_denied` and is not listed the set; a request that names
/// an approver is refused; a service token and an open Console's anonymous
/// caller get `approver_unauthenticated`; a caller without `gating.view`
/// reads no question sets. The set stays open throughout, and a person who
/// may view the member then answers it.
#[tokio::test]
async fn only_a_person_who_may_view_the_asker_answers() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let mut config = carol_sees_other_only();
    config
        .rules
        .push(rule("dave-decides", DAVE, &[ACTION_GATING_DECIDE], &[]));
    let setup = Setup::enforced().access(config);
    let console = QuestionConsole::start(
        "questions-who",
        setup,
        decisions_in(state_dir.path(), "questions-who", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let visible_to_carol = console.asked(OTHER, "call-2").await;
    let carol_listed = console.listed(Some(&carol())).await;
    let carol_decides = console.answer(Some(&carol()), &pending_id).await;
    // The set of a member the caller may not view is decided exactly as an
    // id that names nothing, whatever the request says.
    let unknown = format!("decision:{}", "0".repeat(64));
    let carol_unknown = console.answer(Some(&carol()), &unknown).await;
    let carol_unread = console
        .decide(
            Some(&carol()),
            json!({ "pending_id": pending_id, "decision": "maybe" }),
        )
        .await;
    let carol_unread_unknown = console
        .decide(
            Some(&carol()),
            json!({ "pending_id": unknown, "decision": "maybe" }),
        )
        .await;
    let named = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": pending_id,
                "approver_id": "person:bob",
                "decision": "approve",
                "presented_digest": console.digest(&pending_id),
                "answers": [choice("q1", "a")],
            }),
        )
        .await;
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let dave_reads = console_rpc_as(&console.app, Some(&dave), QUESTIONS, json!({})).await;
    let open_after_refusals = console.row(&pending_id).state.phase;
    let bob_answers = console.answer(Some(&bob()), &pending_id).await;
    console.stop().await;

    // A Console whose access controller enforces nothing (it knows the
    // asking member): a service token, and, once it is open, its anonymous caller.
    let service_dir = tempfile::tempdir().expect("state directory");
    let service_console = QuestionConsole::start(
        "questions-who-service",
        Setup::enforced(),
        decisions_in(service_dir.path(), "questions-who-service", true),
    )
    .await;
    let service_pending = service_console.asked(ASKER, "call-1").await;
    let service = service_console
        .answer(
            Some(&token(
                json!({ "email": "svc:robot" }),
                Some(now_seconds() + 3600),
            )),
            &service_pending,
        )
        .await;
    let service_phase = service_console.row(&service_pending).state.phase;
    service_console.stop().await;
    let open_dir = tempfile::tempdir().expect("state directory");
    let mut open = Setup::enforced();
    open.decisions.console.require_app_auth = false;
    let open_console = QuestionConsole::start(
        "questions-who-open",
        open,
        decisions_in(open_dir.path(), "questions-who-open", true),
    )
    .await;
    let open_pending = open_console.asked(ASKER, "call-1").await;
    let anonymous = open_console.answer(None, &open_pending).await;
    let open_phase = open_console.row(&open_pending).state.phase;
    // This open Console has an access controller and a trusted issuer: a
    // person who volunteers a token is identified, and answers.
    let volunteered = open_console.answer(Some(&bob()), &open_pending).await;
    open_console.stop().await;

    assert_eq!(
        volunteered["result"]["outcome"],
        json!("answered"),
        "a person who signs in on an open Console answers: {volunteered}"
    );
    assert_eq!(
        refusal_shape(&carol_unread, &pending_id),
        refusal_shape(&carol_unread_unknown, &unknown),
        "a hidden set's decide reads as an unknown id's, whatever it asks: {carol_unread}"
    );
    assert_eq!(carol_listed, vec![visible_to_carol]);
    assert_eq!(
        refusal_shape(&carol_decides, &pending_id),
        refusal_shape(&carol_unknown, &unknown),
        "a hidden set is decided as an id that names nothing: {carol_decides}"
    );
    assert!(!carol_unknown["error"].is_null(), "{carol_unknown}");
    assert_eq!(named["error"]["code"], json!(-32602), "{named}");
    assert_eq!(
        refusal_kind(&service),
        &json!("approver_unauthenticated"),
        "{service}"
    );
    assert_eq!(service_phase, DecisionPhase::Open);
    assert_eq!(
        refusal_kind(&dave_reads),
        &json!("access_denied"),
        "{dave_reads}"
    );
    assert_eq!(open_after_refusals, DecisionPhase::Open);
    assert_eq!(
        bob_answers["result"]["outcome"],
        json!("answered"),
        "{bob_answers}"
    );
    assert_eq!(
        refusal_kind(&anonymous),
        &json!("approver_unauthenticated"),
        "{anonymous}"
    );
    assert_eq!(open_phase, DecisionPhase::Open);
}

/// A person whose Console sessions are revoked while the answer waits is
/// refused when the decision commits, and the set stays open.
#[tokio::test]
async fn an_answer_rechecks_its_person_when_it_commits() {
    let (_fence_dir, fences) = durable_fences();
    let state_dir = tempfile::tempdir().expect("state directory");
    let mut setup = Setup::enforced();
    setup.fences = fences.clone();
    let console = QuestionConsole::start(
        "questions-recheck",
        setup,
        decisions_in(state_dir.path(), "questions-recheck", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let hold = super::console_decide_holds::ConsoleDecideHold::install(&pending_id);
    let decide = tokio::spawn({
        let app = console.app.clone();
        let bearer = bob();
        let params = json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": console.digest(&pending_id),
            "answers": [choice("q1", "a")],
        });
        async move { console_rpc_as(&app, Some(&bearer), DECIDE, params).await }
    });
    let reached = tokio::time::timeout(Duration::from_secs(30), hold.reached()).await;
    let revoked =
        fences.revoke_sessions(BOB, std::time::SystemTime::now() + Duration::from_secs(5));
    hold.release();
    let answer = tokio::time::timeout(Duration::from_secs(30), decide).await;
    let row = console.row(&pending_id);
    console.stop().await;

    reached.expect("the decide reached its hand-off");
    revoked.expect("revoke");
    let answer = answer
        .expect("the decide answered")
        .expect("the decide task");
    assert_eq!(
        refusal_kind(&answer),
        &json!("approver_unauthenticated"),
        "{answer}"
    );
    assert_eq!(row.state.phase, DecisionPhase::Open);
    assert!(row.outcome.is_none());
}

/// A grant withdrawn while the answer waits is honored when the decision
/// commits: without `gating.decide` it is `access_denied`, and once the
/// person may no longer view the asking member the set is decided as an id
/// that names nothing.
#[tokio::test]
async fn an_answer_rechecks_its_grants_when_it_commits() {
    let mut refusals = Vec::new();
    for (name, removed) in [
        ("questions-grant-decide", "carol-gating"),
        ("questions-grant-view", "carol-agents"),
    ] {
        let state_dir = tempfile::tempdir().expect("state directory");
        let mut config = carol_sees_other_only();
        config.rules[1].agents = vec![ASKER.to_string()];
        let setup = Setup::enforced().access(config);
        let access = setup.access.clone().expect("access controller");
        let console =
            QuestionConsole::start(name, setup, decisions_in(state_dir.path(), name, true)).await;
        let pending_id = console.asked(ASKER, "call-1").await;
        let hold = super::console_decide_holds::ConsoleDecideHold::install(&pending_id);
        let decide = tokio::spawn({
            let app = console.app.clone();
            let bearer = carol();
            let params = json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": console.digest(&pending_id),
                "answers": [choice("q1", "a")],
            });
            async move { console_rpc_as(&app, Some(&bearer), DECIDE, params).await }
        });
        let reached = tokio::time::timeout(Duration::from_secs(30), hold.reached()).await;
        let replaced = access.upsert_rule(match removed {
            "carol-gating" => rule("carol-gating", CAROL, &[ACTION_GATING_VIEW], &[]),
            _ => rule("carol-agents", CAROL, &[ACTION_AGENT_VIEW], &[OTHER]),
        });
        hold.release();
        let answer = tokio::time::timeout(Duration::from_secs(30), decide).await;
        let phase = console.row(&pending_id).state.phase;
        // What the same person is answered for an id that names nothing.
        let unknown = format!("decision:{}", "0".repeat(64));
        let unknown_answer = console.answer(Some(&carol()), &unknown).await;
        console.stop().await;
        reached.expect("the decide reached its hand-off");
        replaced.expect("the configuration is replaced");
        refusals.push((
            removed,
            answer.expect("answered").expect("the decide task"),
            phase,
            refusal_shape(&unknown_answer, &unknown),
            pending_id,
        ));
    }

    // Every case is judged, and each one that is not refused as it should
    // be is named: without `gating.decide` the refusal names it; a set whose
    // asking member the person may no longer view is decided as an id that
    // names nothing.
    let mut honored = Vec::new();
    for (removed, answer, phase, unknown, pending_id) in refusals {
        let refused = match removed {
            "carol-gating" => {
                refusal_kind(&answer) == &json!("access_denied")
                    && answer["error"]["message"] == json!("access denied to gating decisions")
            }
            _ => !answer["error"].is_null() && refusal_shape(&answer, &pending_id) == unknown,
        };
        if !refused || phase != DecisionPhase::Open {
            honored.push(format!("{removed} withdrawn: {phase:?} {answer}"));
        }
    }
    assert!(
        honored.is_empty(),
        "a grant withdrawn while the answer waits is honored: {honored:#?}"
    );
}

/// The asking member is judged again at the moment the answer commits, by
/// the rule an approval's decide asks of its origin when it is applied. A
/// person starts an answer to a set of a member the Console knows; while
/// the answer waits, the Console stops knowing that member. The answer is
/// given as for an id that names nothing, and the set stays open.
#[tokio::test]
async fn a_set_whose_asker_the_console_stops_knowing_while_its_answer_waits_is_not_pending() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let setup = Setup::enforced();
    let access = setup.access.clone().expect("access controller");
    let console = QuestionConsole::start(
        "questions-asker-unknown-while-waiting",
        setup,
        decisions_in(
            state_dir.path(),
            "questions-asker-unknown-while-waiting",
            true,
        ),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let listed_before = console.listed(Some(&bob())).await;
    let hold = super::console_decide_holds::ConsoleDecideHold::install(&pending_id);
    let decide = tokio::spawn({
        let app = console.app.clone();
        let bearer = bob();
        let params = json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": console.digest(&pending_id),
            "answers": [choice("q1", "a")],
        });
        async move { console_rpc_as(&app, Some(&bearer), DECIDE, params).await }
    });
    let reached = tokio::time::timeout(Duration::from_secs(30), hold.reached()).await;
    // The roster the Console reads next no longer holds the asking member.
    access.replace_agent_attributes([crate::access::AgentResourceAttributes {
        identity: OTHER.to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: BTreeMap::new(),
    }]);
    hold.release();
    let answer = tokio::time::timeout(Duration::from_secs(30), decide).await;
    let row = console.row(&pending_id);
    // What the same person is answered for an id that names nothing.
    let unknown = format!("decision:{}", "0".repeat(64));
    let unknown_answer = console.answer(Some(&bob()), &unknown).await;
    console.stop().await;

    assert_eq!(
        listed_before,
        vec![pending_id.clone()],
        "the person was listed the set when the answer started"
    );
    reached.expect("the decide reached its hand-off");
    let answer = answer
        .expect("the decide answered")
        .expect("the decide task");
    assert!(!unknown_answer["error"].is_null(), "{unknown_answer}");
    assert_eq!(
        refusal_shape(&answer, &pending_id),
        refusal_shape(&unknown_answer, &unknown),
        "the answer is given as for an id that names nothing: {answer}"
    );
    assert_eq!(row.state.phase, DecisionPhase::Open);
    assert!(row.outcome.is_none());
}

/// A member private to a person: its set is not listed for others and not
/// answerable by others; its owner is listed it and answers it.
#[tokio::test]
async fn a_private_members_set_is_its_owners() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let mut setup = Setup::enforced().access(crate::access::AccessControlConfig::default());
    setup
        .access
        .as_ref()
        .expect("access controller")
        .record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "agent-p".to_string(),
            agent_id: None,
            role: Some("worker".to_string()),
            labels: BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person_private_owner_key(ISSUER, "oidc-sub-7"),
            )]),
        });
    setup.fences = crate::auth::session_fence::ConsoleSessionFences::detached();
    let console = QuestionConsole::start(
        "questions-private",
        setup,
        decisions_in(state_dir.path(), "questions-private", true),
    )
    .await;
    let pending_id = console.asked("agent-p", "call-1").await;
    let others_list = console.listed(Some(&carol())).await;
    let others_answer = console.answer(Some(&carol()), &pending_id).await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let others_unknown = console.answer(Some(&carol()), &unknown).await;
    let phase_after_other = console.row(&pending_id).state.phase;
    let owners_list = console.listed(Some(&bob())).await;
    let owners_answer = console.answer(Some(&bob()), &pending_id).await;
    console.stop().await;

    assert_eq!(others_list, Vec::<String>::new());
    assert_eq!(
        refusal_shape(&others_answer, &pending_id),
        refusal_shape(&others_unknown, &unknown),
        "to others the set is decided as an id that names nothing: {others_answer}"
    );
    assert!(!others_unknown["error"].is_null(), "{others_unknown}");
    assert_eq!(phase_after_other, DecisionPhase::Open);
    assert_eq!(owners_list, vec![pending_id]);
    assert_eq!(
        owners_answer["result"]["outcome"],
        json!("answered"),
        "{owners_answer}"
    );
}

/// An open decision of `kind` in `decisions`, held as its own owner holds
/// one.
fn held_of_kind(decisions: &RuntimeDecisions, kind: &str) -> StoredDecision {
    let requester = DecisionPrincipalKey::of(
        &PrincipalRef::in_domain(
            PrincipalKind::SharedAgent,
            "builder",
            TrustDomainId::new("example.org").expect("domain"),
        )
        .expect("principal"),
    )
    .expect("key");
    decisions
        .owner()
        .hold(
            DecisionHoldRequest::new(
                DecisionKind::new(kind).expect("kind"),
                DecisionSubjectKey::new("subject").expect("subject"),
                DecisionOperationId::new(format!("operation:{kind}")).expect("operation"),
                Sha256Digest::of(br#"{"build":7}"#),
                DecisionRequestBody::from_value(&json!({"build": 7})).expect("body"),
                requester,
                ApproverId::new("team:owners").expect("approver id"),
                u64::MAX / 2,
                DecisionRendering::new("Release build 7.").expect("rendering"),
                DecisionRenderer::new("render.v1").expect("renderer"),
            ),
            false,
        )
        .expect("hold")
}

/// The answer of `answer` with the pending id `pending_id` it names
/// replaced by a placeholder, so two refusals compare.
fn refusal_shape(answer: &Value, pending_id: &str) -> Value {
    json!({
        "result": answer["result"],
        "code": answer["error"]["code"],
        "message": answer["error"]["message"]
            .as_str()
            .map(|message| message.replace(pending_id, "<id>")),
        "data": answer["error"]["data"],
    })
}

/// The hand-off's kind match is closed. The id of an open decision of every
/// other kind people decide, and of a made-up kind, sent to
/// `meta/gating/decide` on the Console and on stdio, is refused exactly as
/// an unknown pending id is, and the decision stays open and unpresented.
#[tokio::test]
async fn a_decision_of_another_kind_is_an_unknown_pending_id() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-closed-kind",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-closed-kind", true),
    )
    .await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let params = |pending_id: &str, digest: &str| {
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": digest,
            "answers": [choice("q1", "a")],
        })
    };
    let zero_digest = Sha256Digest::of(b"").to_string();
    let unknown_refusal = console
        .decide(Some(&bob()), params(&unknown, &zero_digest))
        .await;
    let mut kinds: Vec<&str> = DECIDED_BY_PEOPLE_ONLY
        .iter()
        .copied()
        .filter(|kind| *kind != ASK_USER_QUESTIONS_KIND)
        .collect();
    kinds.push("made_up.kind");
    let mut rows = Vec::new();
    for kind in &kinds {
        let held = held_of_kind(&console.decisions, kind);
        let pending_id = held.decision_id.to_string();
        let digest = held.descriptor.subject_digest.to_string();
        let on_console = console
            .decide(Some(&bob()), params(&pending_id, &digest))
            .await;
        let mut stdio_params = params(&pending_id, &digest);
        stdio_params["approver_id"] = json!("person:bob");
        let names_one = crate::rpc::question_set_methods::gating_decide_names_question_set(
            console.runtime.ask_user_slot(),
            &stdio_params,
        );
        rows.push((
            *kind,
            pending_id.clone(),
            on_console,
            names_one,
            console.row(&pending_id),
        ));
    }
    // A question set itself is one the stdio branch takes.
    let set = console.asked(ASKER, "call-1").await;
    let names_the_set = crate::rpc::question_set_methods::gating_decide_names_question_set(
        console.runtime.ask_user_slot(),
        &json!({ "pending_id": set }),
    );
    console.stop().await;

    assert!(
        DECIDED_BY_PEOPLE_ONLY.contains(&ASK_USER_QUESTIONS_KIND),
        "the kind is decided by people only"
    );
    assert!(kinds.len() > 1, "{kinds:?}");
    assert!(
        unknown_refusal["error"]["code"].is_i64(),
        "an unknown pending id is refused: {unknown_refusal}"
    );
    assert!(names_the_set);
    for (kind, pending_id, on_console, names_one, row) in rows {
        assert_eq!(
            refusal_shape(&on_console, &pending_id),
            refusal_shape(&unknown_refusal, &unknown),
            "{kind}: {on_console}"
        );
        assert!(!names_one, "{kind}: the stdio branch leaves it alone");
        assert_eq!(row.state.phase, DecisionPhase::Open, "{kind}");
        assert!(row.outcome.is_none(), "{kind}");
        assert!(row.presentations.is_empty(), "{kind}");
        assert_eq!(row.state.first_presented_to_approver_at_ms, None, "{kind}");
    }
}

/// The typed `data` of a refusal that names the one field of a decide
/// request that is at fault: the kind `decision_field_invalid`, the field
/// and the rule it breaks.
fn field_invalid(field: Value, reason: &str) -> Value {
    json!({ "kind": "decision_field_invalid", "field": field, "reason": reason })
}

/// A field a decide request carries under `name`.
fn request_field(name: &str) -> Value {
    json!({ "name": name })
}

/// The answer a decide request gives to the question `question`.
fn answer_field(question: &str) -> Value {
    json!({ "name": "answer", "question_id": question })
}

/// Requests that do not answer the set are invalid params that name the
/// field at fault, typed, and the set stays open: an approval without
/// answers, answers that are no list, an entry that names no question, an
/// answer of another shape, an unknown question, an unknown choice, a
/// written answer where none is accepted, an empty and an over-long written
/// answer, a question answered twice, an answer that says `unanswered`, a
/// missing digest and one that is none, a missing decision, an escalation,
/// another word, and a dismissal that carries answers.
/// Another digest than the set's is the decision's own refusal, as before.
#[tokio::test]
async fn an_invalid_answer_leaves_the_set_open() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-invalid",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-invalid", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let digest = console.digest(&pending_id);
    let approve = |answers: Value| {
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": digest,
            "answers": answers,
        })
    };
    let requests = [
        (
            "no answers",
            json!({ "pending_id": pending_id, "decision": "approve", "presented_digest": digest }),
            field_invalid(request_field("answers"), "required"),
        ),
        (
            "answers that are no list",
            approve(json!("q1=a")),
            field_invalid(request_field("answers"), "malformed"),
        ),
        (
            "an entry that names no question",
            approve(json!([{ "answer": { "kind": "choice", "choice_id": "a" } }])),
            field_invalid(request_field("answers"), "malformed"),
        ),
        (
            "an answer of another shape",
            approve(json!([choice("q2", "x"), { "question_id": "q1" }])),
            field_invalid(answer_field("q1"), "malformed"),
        ),
        (
            "empty answers",
            approve(json!([])),
            field_invalid(request_field("answers"), "no_answers"),
        ),
        (
            "unknown question",
            approve(json!([choice("q9", "a")])),
            field_invalid(answer_field("q9"), "unknown_question"),
        ),
        (
            "unknown choice",
            approve(json!([choice("q1", "z")])),
            field_invalid(answer_field("q1"), "unknown_choice"),
        ),
        (
            "free text not allowed",
            approve(json!([text("q2", "me")])),
            field_invalid(answer_field("q2"), "free_text_not_allowed"),
        ),
        (
            "empty text",
            approve(json!([text("q1", "   ")])),
            field_invalid(answer_field("q1"), "empty_free_text"),
        ),
        (
            "over-long text",
            approve(json!([text("q1", &"x".repeat(281))])),
            field_invalid(answer_field("q1"), "free_text_too_long"),
        ),
        (
            "repeated question",
            approve(json!([choice("q1", "a"), choice("q1", "b")])),
            field_invalid(answer_field("q1"), "repeated_question"),
        ),
        (
            "unanswered given",
            approve(json!([{"question_id": "q1", "answer": {"kind": "unanswered"}}])),
            field_invalid(answer_field("q1"), "unanswered_given"),
        ),
        (
            "wrong digest",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": Sha256Digest::of(b"another set").to_string(),
                "answers": [choice("q1", "a")],
            }),
            refused("subject_changed"),
        ),
        // The digest is judged before the answers are: a set shown on
        // another digest is not told which of its answers would be at fault.
        (
            "wrong digest with an answer the set does not take",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": Sha256Digest::of(b"another set").to_string(),
                "answers": [choice("q1", "z")],
            }),
            refused("subject_changed"),
        ),
        (
            "no digest",
            json!({ "pending_id": pending_id, "decision": "reject" }),
            field_invalid(request_field("presented_digest"), "required"),
        ),
        (
            "a digest that is none",
            json!({ "pending_id": pending_id, "decision": "reject", "presented_digest": "abc" }),
            field_invalid(request_field("presented_digest"), "malformed"),
        ),
        (
            "no decision",
            json!({ "pending_id": pending_id, "presented_digest": digest }),
            field_invalid(request_field("decision"), "required"),
        ),
        (
            "a decision that is no word",
            json!({ "pending_id": pending_id, "decision": 7, "presented_digest": digest }),
            field_invalid(request_field("decision"), "malformed"),
        ),
        (
            "escalate",
            json!({ "pending_id": pending_id, "decision": "escalate", "presented_digest": digest }),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        (
            "another word",
            json!({ "pending_id": pending_id, "decision": "maybe", "presented_digest": digest }),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        // The Console takes its decision words exactly as written: an empty
        // word, and a word with spaces around it or in another case, are
        // words it does not take. (Stdio trims the word and ignores its
        // case: `the_host_is_told_the_field_of_its_request`.)
        (
            "an empty decision",
            json!({ "pending_id": pending_id, "decision": "", "presented_digest": digest }),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        (
            "approve with spaces around it and a capital",
            json!({
                "pending_id": pending_id,
                "decision": " Approve ",
                "presented_digest": digest,
                "answers": [choice("q1", "a")],
            }),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        (
            "answers on a dismissal",
            json!({
                "pending_id": pending_id,
                "decision": "reject",
                "presented_digest": digest,
                "answers": [choice("q1", "a")],
            }),
            field_invalid(request_field("answers"), "not_accepted"),
        ),
        // `deny` is the Console's other word for a dismissal: it is read as
        // one, so what the request is told is that a dismissal carries no
        // answers.
        (
            "answers on a dismissal by deny",
            json!({
                "pending_id": pending_id,
                "decision": "deny",
                "presented_digest": digest,
                "answers": [choice("q1", "a")],
            }),
            field_invalid(request_field("answers"), "not_accepted"),
        ),
    ];
    // A refused request records nothing: the decide event of a request the
    // set would not take is never bound.
    let recorded_before = other_files(state_dir.path());
    let mut answers = Vec::new();
    for (label, params, data) in requests {
        let answer = console.decide(Some(&bob()), params).await;
        answers.push((label, answer, data, console.row(&pending_id).state.phase));
    }
    let recorded_after_refusals = other_files(state_dir.path());
    // A trimmed written answer of exactly the bound is taken.
    let trimmed = console
        .decide(
            Some(&bob()),
            approve(json!([text("q1", &format!("  {}  ", "x".repeat(280)))])),
        )
        .await;
    let recorded_after_answer = other_files(state_dir.path());
    let row = console.row(&pending_id);
    console.stop().await;

    // Every case is judged, and each one that does not name its field is
    // named.
    let mut unnamed = Vec::new();
    for (label, answer, data, phase) in answers {
        assert_eq!(answer["error"]["code"], json!(-32602), "{label}: {answer}");
        // A request at fault names the field; the decision's own refusal
        // (another digest than the set's) is typed as the decision's.
        if answer["error"]["data"] != data {
            unnamed.push(format!("{label}: {answer}"));
        }
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|sentence| !sentence.is_empty()),
            "{label}: a refusal keeps its sentence: {answer}"
        );
        // The sentence says what the rule says: a decision that is no
        // string is not called a missing one.
        if label == "a decision that is no word" {
            assert!(
                answer["error"]["message"]
                    .as_str()
                    .is_some_and(|sentence| sentence.contains("decision must be a string")),
                "{label}: {answer}"
            );
        }
        assert_eq!(phase, DecisionPhase::Open, "{label}");
    }
    assert!(
        unnamed.is_empty(),
        "a request at fault names its field: {unnamed:#?}"
    );
    assert!(
        recorded_before == recorded_after_refusals,
        "a refused request records nothing outside the decision store"
    );
    assert!(
        recorded_after_refusals != recorded_after_answer,
        "the decide event of the answer that is taken is recorded"
    );
    assert_eq!(trimmed["result"]["outcome"], json!("answered"), "{trimmed}");
    let Some(DecisionEvidence::Human {
        answer: Some(DecisionAnswer::AskUser { answers }),
        ..
    }) = row.outcome.as_ref().map(|outcome| &outcome.evidence)
    else {
        panic!("a typed answer: {row:?}");
    };
    assert_eq!(
        answers[0].answer,
        AskUserAnswer::FreeText {
            text: "x".repeat(280)
        }
    );
}

/// The answer of a stdio decide as the wire carries it.
fn on_the_wire(response: JsonRpcResponse) -> Value {
    serde_json::to_value(response).expect("a JSON-RPC answer")
}

/// `params` as the stdio host sends them: with the approver it vouches for.
fn as_the_host(mut params: Value) -> Value {
    params["approver_id"] = json!("person:dana");
    params
}

/// What a refused attempt must leave of a decision: open, undecided and
/// unpresented.
fn as_it_was_held(row: &StoredDecision) -> (DecisionPhase, bool, bool, Option<u64>) {
    (
        row.state.phase,
        row.outcome.is_none(),
        row.presentations.is_empty(),
        row.state.first_presented_to_approver_at_ms,
    )
}

/// One field of an answer is invalid, on the Console and on stdio: the
/// refusal names the field, typed; the set is the same open request, with
/// nothing recorded on the decision; the corrected answer on the same
/// pending id is taken; a further answer is refused as to a set that is no
/// longer open; and the asking member is told of each set exactly once,
/// with the corrected answers.
#[tokio::test]
async fn an_invalid_field_is_named_and_the_same_set_takes_the_corrected_answer() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-field",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-field", true),
    )
    .await;
    let on_console = console.asked(ASKER, "call-1").await;
    let on_stdio = console.asked(ASKER, "call-2").await;
    let slot = console.runtime.ask_user_slot();
    // The second question's answer is valid throughout; the first names
    // the choice `first`.
    let answers_of = |pending_id: &str, first: &str| {
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": console.digest(pending_id),
            "answers": [choice("q1", first), choice("q2", "y")],
        })
    };
    let recorded_before = other_files(state_dir.path());
    // `z` is no choice of the first question.
    let refused_on_console = console
        .decide(Some(&bob()), answers_of(&on_console, "z"))
        .await;
    let refused_on_stdio = on_the_wire(
        crate::rpc::question_set_methods::gating_decide_question_set(
            slot,
            &as_the_host(answers_of(&on_stdio, "z")),
            json!(1),
        ),
    );
    let recorded_after_refusals = other_files(state_dir.path());
    let after_refusals = [console.row(&on_console), console.row(&on_stdio)];
    // The corrected answer, on the same request.
    let corrected_on_console = console
        .decide(Some(&bob()), answers_of(&on_console, "b"))
        .await;
    let corrected_on_stdio = on_the_wire(
        crate::rpc::question_set_methods::gating_decide_question_set(
            slot,
            &as_the_host(answers_of(&on_stdio, "b")),
            json!(2),
        ),
    );
    let again_on_console = console
        .decide(Some(&bob()), answers_of(&on_console, "a"))
        .await;
    let again_on_stdio = on_the_wire(
        crate::rpc::question_set_methods::gating_decide_question_set(
            slot,
            &as_the_host(answers_of(&on_stdio, "a")),
            json!(3),
        ),
    );
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("both askers are told", || told.all().len() >= 2).await;
    until("both decisions are settled", || {
        [&on_console, &on_stdio]
            .into_iter()
            .all(|pending_id| console.row(pending_id).notice_receipt.is_some())
    })
    .await;
    let passes = driver.passes();
    console.decisions.notify_work();
    until("another pass was made", || driver.passes() > passes).await;
    let rows = [console.row(&on_console), console.row(&on_stdio)];
    let notices = told.all();
    driver.shutdown().await;
    console.stop().await;

    let named = field_invalid(answer_field("q1"), "unknown_choice");
    for (route, refused_attempt) in [
        ("the Console", &refused_on_console),
        ("stdio", &refused_on_stdio),
    ] {
        assert_eq!(
            refused_attempt["error"]["code"],
            json!(-32602),
            "{route}: {refused_attempt}"
        );
        assert_eq!(
            refused_attempt["error"]["data"], named,
            "{route} names the field: {refused_attempt}"
        );
        assert!(
            refused_attempt["error"]["message"]
                .as_str()
                .is_some_and(|sentence| sentence.contains("has no choice")),
            "{route} keeps the sentence: {refused_attempt}"
        );
    }
    for row in &after_refusals {
        assert_eq!(
            as_it_was_held(row),
            (DecisionPhase::Open, true, true, None),
            "a refused attempt leaves the set as it was held: {row:?}"
        );
    }
    assert!(
        recorded_before == recorded_after_refusals,
        "a refused attempt records nothing outside the decision store"
    );
    for (route, pending_id, corrected, again, row) in [
        (
            "the Console",
            &on_console,
            &corrected_on_console,
            &again_on_console,
            &rows[0],
        ),
        (
            "stdio",
            &on_stdio,
            &corrected_on_stdio,
            &again_on_stdio,
            &rows[1],
        ),
    ] {
        assert_eq!(
            corrected["result"],
            json!({
                "pending_id": pending_id,
                "kind": "question_set",
                "outcome": "answered",
                "decided_at_ms": row.state.decided_at_ms,
            }),
            "{route}: the same set takes the corrected answer: {corrected}"
        );
        assert_eq!(
            again["error"]["data"],
            refused("not_open"),
            "{route}: an answered set takes no further answer: {again}"
        );
        assert_eq!(row.state.phase, DecisionPhase::Executed, "{route}: {row:?}");
        let told_of: Vec<&AskUserNotice> = notices
            .iter()
            .filter(|notice| notice.decision_id.as_str() == pending_id.as_str())
            .collect();
        assert_eq!(told_of.len(), 1, "{route}: told exactly once: {notices:?}");
        assert_eq!(told_of[0].result.outcome, AskUserOutcome::Answered);
        assert_eq!(
            serde_json::to_value(&told_of[0].result.answers).unwrap(),
            json!([choice("q1", "b"), choice("q2", "y")]),
            "{route}: the asker reads the corrected answers"
        );
    }
}

/// The stdio decide names the field as the Console does, and the fields
/// only the host's request has: a missing `approver_id`, a `reason` that is
/// no string, and `deny`, a word stdio does not take. The set stays open,
/// and the host's corrected request is taken.
#[tokio::test]
async fn the_host_is_told_the_field_of_its_request() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-field-stdio",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-field-stdio", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let slot = console.runtime.ask_user_slot();
    let valid = as_the_host(json!({
        "pending_id": pending_id,
        "decision": "approve",
        "presented_digest": console.digest(&pending_id),
        "answers": [choice("q1", "a")],
    }));
    let with = |key: &str, value: Value| {
        let mut params = valid.clone();
        params[key] = value;
        params
    };
    let without = |key: &str| {
        let mut params = valid.clone();
        params.as_object_mut().expect("an object").remove(key);
        params
    };
    let cases = [
        (
            "no approver",
            without("approver_id"),
            field_invalid(request_field("approver_id"), "required"),
        ),
        (
            "a blank approver",
            with("approver_id", json!("  ")),
            field_invalid(request_field("approver_id"), "malformed"),
        ),
        (
            "a reason that is no string",
            with("reason", json!(7)),
            field_invalid(request_field("reason"), "malformed"),
        ),
        (
            "no decision",
            without("decision"),
            field_invalid(request_field("decision"), "required"),
        ),
        (
            "a decision that is no word",
            with("decision", json!(7)),
            field_invalid(request_field("decision"), "malformed"),
        ),
        // Stdio trims the word, so a blank one is no word at all.
        (
            "a blank decision",
            with("decision", json!("  ")),
            field_invalid(request_field("decision"), "malformed"),
        ),
        (
            "deny",
            with("decision", json!("deny")),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        (
            "escalate",
            with("decision", json!("escalate")),
            field_invalid(request_field("decision"), "not_accepted"),
        ),
        (
            "no digest",
            without("presented_digest"),
            field_invalid(request_field("presented_digest"), "required"),
        ),
        (
            "a digest that is none",
            with("presented_digest", json!("abc")),
            field_invalid(request_field("presented_digest"), "malformed"),
        ),
        (
            "no answers",
            without("answers"),
            field_invalid(request_field("answers"), "required"),
        ),
        (
            "empty answers",
            with("answers", json!([])),
            field_invalid(request_field("answers"), "no_answers"),
        ),
        (
            "unknown question",
            with("answers", json!([choice("q9", "a")])),
            field_invalid(answer_field("q9"), "unknown_question"),
        ),
        (
            "free text not allowed",
            with("answers", json!([text("q2", "me")])),
            field_invalid(answer_field("q2"), "free_text_not_allowed"),
        ),
        (
            "another digest",
            with(
                "presented_digest",
                json!(Sha256Digest::of(b"another set").to_string()),
            ),
            refused("subject_changed"),
        ),
        // The digest is judged before the answers are, and before any
        // evidence is built: a set shown on another digest answers the
        // decision's own refusal whatever else the request carries.
        (
            "another digest with an answer the set does not take",
            {
                let mut params = with(
                    "presented_digest",
                    json!(Sha256Digest::of(b"another set").to_string()),
                );
                params["answers"] = json!([choice("q1", "z")]);
                params
            },
            refused("subject_changed"),
        ),
        (
            "another digest with a reason the evidence cannot hold",
            {
                let mut params = with(
                    "presented_digest",
                    json!(Sha256Digest::of(b"another set").to_string()),
                );
                params["reason"] = json!("x".repeat(5000));
                params
            },
            refused("subject_changed"),
        ),
    ];
    let mut answers = Vec::new();
    for (label, params, data) in cases {
        let answer = on_the_wire(
            crate::rpc::question_set_methods::gating_decide_question_set(slot, &params, json!(1)),
        );
        answers.push((label, answer, data, console.row(&pending_id)));
    }
    // The corrected request: stdio trims the decision word and ignores its
    // case, so `approve` is taken with spaces around it and a capital.
    let taken = on_the_wire(
        crate::rpc::question_set_methods::gating_decide_question_set(
            slot,
            &with("decision", json!(" Approve ")),
            json!(2),
        ),
    );
    console.stop().await;

    let mut unnamed = Vec::new();
    for (label, answer, data, row) in answers {
        assert_eq!(answer["error"]["code"], json!(-32602), "{label}: {answer}");
        if answer["error"]["data"] != data {
            unnamed.push(format!("{label}: {answer}"));
        }
        assert_eq!(
            as_it_was_held(&row),
            (DecisionPhase::Open, true, true, None),
            "{label}: {row:?}"
        );
    }
    assert!(
        unnamed.is_empty(),
        "the host's request at fault names its field: {unnamed:#?}"
    );
    assert_eq!(taken["result"]["outcome"], json!("answered"), "{taken}");
}

/// A set that is no longer open takes no correction. Whatever is at fault
/// in a request for it, the answer is the decision's own refusal
/// (`not_open`) and names no field, on the Console and on stdio alike: for
/// a set that ended and for one past its deadline. So a refusal that names
/// a field always says the set was still open. One request is answered
/// before the set is looked at, on the Console alone: one that names an
/// approver, which the Console refuses with no data.
#[tokio::test]
async fn a_set_that_is_not_open_names_no_field() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let now_ms = now_seconds() * 1000;
    let clock = Arc::new(RowClock(AtomicU64::new(now_ms)));
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            state_dir.path(),
        )),
        clock.clone(),
    );
    let decisions =
        decisions_in(state_dir.path(), "questions-ended-field", true).with_owner_for_test(owner);
    let console = QuestionConsole::start(
        "questions-ended-field",
        Setup::enforced(),
        decisions.clone(),
    )
    .await;
    console.runtime.ask_user_slot().fill(
        AskUserSurface::new(decisions, console.doors.served(), "questions-ended-field")
            .with_clock(clock.clone()),
    );
    let slot = console.runtime.ask_user_slot();
    let ended = console.asked(ASKER, "ended").await;
    let late = ask(&console.host(ASKER), "late", 60)
        .await
        .request_id
        .expect("asked");
    let dismissal = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": ended,
                "decision": "reject",
                "presented_digest": console.digest(&ended),
            }),
        )
        .await;
    clock.0.store(now_ms + 61_000, Ordering::SeqCst);
    let recorded_before = other_files(state_dir.path());
    let mut answers = Vec::new();
    for (set, pending_id) in [
        ("a set that ended", &ended),
        ("a set past its deadline", &late),
    ] {
        let digest = console.digest(pending_id);
        let requests = [
            (
                "an unknown choice",
                json!({
                    "pending_id": pending_id,
                    "decision": "approve",
                    "presented_digest": digest,
                    "answers": [choice("q1", "z")],
                }),
            ),
            (
                "no answers",
                json!({ "pending_id": pending_id, "decision": "approve", "presented_digest": digest }),
            ),
            (
                "no digest",
                json!({ "pending_id": pending_id, "decision": "reject" }),
            ),
            (
                "another word",
                json!({ "pending_id": pending_id, "decision": "maybe", "presented_digest": digest }),
            ),
        ];
        for (fault, params) in requests {
            let on_console = console.decide(Some(&bob()), params.clone()).await;
            // The host's request, without the approver it must name and
            // with it.
            let without_approver = on_the_wire(
                crate::rpc::question_set_methods::gating_decide_question_set(
                    slot,
                    &params,
                    json!(1),
                ),
            );
            let on_stdio = on_the_wire(
                crate::rpc::question_set_methods::gating_decide_question_set(
                    slot,
                    &as_the_host(params),
                    json!(2),
                ),
            );
            for (route, answer) in [
                ("on the Console", on_console),
                ("on stdio without an approver", without_approver),
                ("on stdio", on_stdio),
            ] {
                answers.push((format!("{fault} for {set} {route}"), answer));
            }
        }
    }
    // The one answer the two routes do not share for such a set. The
    // Console decides as the signed-in person, and refuses a request that
    // names an approver before it looks at the decision its `pending_id`
    // names: that refusal says nothing of the set, open or not, and carries
    // no data. (Stdio requires the approver: there the same request is the
    // `on stdio` case above, and reads `not_open`.)
    let names_an_approver = console
        .decide(
            Some(&bob()),
            as_the_host(json!({
                "pending_id": ended,
                "decision": "approve",
                "presented_digest": console.digest(&ended),
                "answers": [choice("q1", "z")],
            })),
        )
        .await;
    let recorded_after = other_files(state_dir.path());
    console.stop().await;

    assert_eq!(
        dismissal["result"]["outcome"],
        json!("dismissed"),
        "{dismissal}"
    );
    assert_eq!(
        (
            names_an_approver["error"]["code"].clone(),
            names_an_approver["error"]["data"].clone()
        ),
        (json!(-32602), Value::Null),
        "the Console refuses a request that names an approver, with no data: {names_an_approver}"
    );
    assert!(
        names_an_approver["error"]["message"]
            .as_str()
            .is_some_and(|sentence| sentence.contains("approver_id is not accepted")),
        "{names_an_approver}"
    );
    assert!(
        recorded_before == recorded_after,
        "a decide of a set that is not open records nothing outside the decision store"
    );
    // Every case is judged, and each one that names a field, or is not the
    // decision's own refusal, is named.
    let mut named = Vec::new();
    for (label, answer) in answers {
        if answer["error"]["code"] != json!(-32602)
            || answer["error"]["data"] != refused("not_open")
        {
            named.push(format!("{label}: {answer}"));
        }
    }
    assert!(
        named.is_empty(),
        "a set that is not open names no field: {named:#?}"
    );
}

/// Who may not decide a set is told of no field. With an answer that names
/// a choice the question does not have: a person who may not view the
/// asking member is answered as for an id that names nothing; a person
/// without `gating.decide` is `access_denied`; a caller who is no signed-in
/// person is `approver_unauthenticated`. The set stays as it was held, and
/// the person who may decide it is told the field.
#[tokio::test]
async fn a_caller_who_may_not_decide_is_told_of_no_field() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let mut config = carol_sees_other_only();
    // DAVE reads the gating lists and may view every agent, and does not
    // decide.
    config
        .rules
        .push(rule("dave-reads", DAVE, &[ACTION_GATING_VIEW], &[]));
    config.rules.push(rule(
        "dave-agents",
        DAVE,
        &[ACTION_AGENT_VIEW],
        &[ASKER, OTHER],
    ));
    let console = QuestionConsole::start(
        "questions-field-who",
        Setup::enforced().access(config),
        decisions_in(state_dir.path(), "questions-field-who", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let digest = console.digest(&pending_id);
    let invalid = |pending_id: &str| {
        json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": digest,
            "answers": [choice("q1", "z")],
        })
    };
    let unknown = format!("decision:{}", "0".repeat(64));
    let carol_hidden = console.decide(Some(&carol()), invalid(&pending_id)).await;
    let carol_unknown = console.decide(Some(&carol()), invalid(&unknown)).await;
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let dave_decides = console.decide(Some(&dave), invalid(&pending_id)).await;
    let row = console.row(&pending_id);
    let bob_decides = console.decide(Some(&bob()), invalid(&pending_id)).await;
    console.stop().await;

    // A Console whose access controller enforces nothing: a service token
    // is no signed-in person.
    let service_dir = tempfile::tempdir().expect("state directory");
    let service_console = QuestionConsole::start(
        "questions-field-service",
        Setup::enforced(),
        decisions_in(service_dir.path(), "questions-field-service", true),
    )
    .await;
    let service_pending = service_console.asked(ASKER, "call-1").await;
    let service = service_console
        .decide(
            Some(&token(
                json!({ "email": "svc:robot" }),
                Some(now_seconds() + 3600),
            )),
            json!({
                "pending_id": service_pending,
                "decision": "approve",
                "presented_digest": service_console.digest(&service_pending),
                "answers": [choice("q1", "z")],
            }),
        )
        .await;
    let service_row = service_console.row(&service_pending);
    service_console.stop().await;

    assert_eq!(
        refusal_shape(&carol_hidden, &pending_id),
        refusal_shape(&carol_unknown, &unknown),
        "a hidden set's invalid answer reads as an unknown id's: {carol_hidden}"
    );
    assert!(!carol_unknown["error"].is_null(), "{carol_unknown}");
    assert_eq!(
        refusal_kind(&dave_decides),
        &json!("access_denied"),
        "{dave_decides}"
    );
    assert_eq!(
        refusal_kind(&service),
        &json!("approver_unauthenticated"),
        "{service}"
    );
    for row in [&row, &service_row] {
        assert_eq!(
            as_it_was_held(row),
            (DecisionPhase::Open, true, true, None),
            "{row:?}"
        );
    }
    assert_eq!(
        bob_decides["error"]["data"],
        field_invalid(answer_field("q1"), "unknown_choice"),
        "the person who may decide the set is told the field: {bob_decides}"
    );
}

/// A candidate launch decides nothing and reads no field: its Console
/// answers a decide of an open set with the candidate's own refusal, for an
/// invalid answer as for a valid one, and the set is as it was held. The
/// stdio half asks the rule the stdio dispatch asks before any method's arm
/// (`crate::rpc::candidate_launch_refusal`), with the same requests: it
/// pins what that rule answers a decide, not where the dispatch asks it.
#[tokio::test]
async fn a_candidate_launch_refuses_a_decide_before_any_field() {
    use crate::mob_composition_manifest::CompositionAuthority;
    let state_dir = tempfile::tempdir().expect("state directory");
    // The launch that speaks for the composition holds the set.
    let speaking = QuestionConsole::start(
        "questions-candidate-1",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-candidate-1", true),
    )
    .await;
    let pending_id = speaking.asked(ASKER, "call-1").await;
    let digest = speaking.digest(&pending_id);
    speaking.stop().await;
    // A candidate launch over the same state directory (under a name of
    // its own: one process holds a mob's name once).
    let candidate = QuestionConsole::start_as(
        "questions-candidate-2",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-candidate-2", false),
        CompositionAuthority::NonAuthoritative,
    )
    .await;
    let requests = [
        (
            "an unknown choice",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": digest,
                "answers": [choice("q1", "z")],
            }),
        ),
        (
            "no digest",
            json!({ "pending_id": pending_id, "decision": "approve" }),
        ),
        (
            "a valid answer",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": digest,
                "answers": [choice("q1", "a")],
            }),
        ),
    ];
    let candidate_launch = (
        json!(crate::mob_announcements::rpc::ANNOUNCEMENTS_REFUSED_CODE),
        json!({ "kind": "candidate_launch" }),
    );
    let mut answers = Vec::new();
    for (label, params) in requests {
        let on_console = candidate.decide(Some(&bob()), params.clone()).await;
        let on_stdio = crate::rpc::candidate_launch_refusal(
            false,
            Some(state_dir.path()),
            DECIDE,
            &as_the_host(params.clone()),
            json!(1),
        )
        .map(on_the_wire);
        let speaking_on_stdio = crate::rpc::candidate_launch_refusal(
            true,
            Some(state_dir.path()),
            DECIDE,
            &as_the_host(params),
            json!(1),
        );
        answers.push((label, on_console, on_stdio, speaking_on_stdio.is_none()));
    }
    let row = candidate.row(&pending_id);
    candidate.stop().await;

    for (label, on_console, on_stdio, speaking_reads_the_request) in answers {
        assert_eq!(
            (
                on_console["error"]["code"].clone(),
                on_console["error"]["data"].clone()
            ),
            candidate_launch,
            "{label} on the candidate's Console: {on_console}"
        );
        let on_stdio = on_stdio.expect("a candidate refuses the method on stdio");
        assert_eq!(
            (
                on_stdio["error"]["code"].clone(),
                on_stdio["error"]["data"].clone()
            ),
            candidate_launch,
            "{label} on the candidate's stdio surface: {on_stdio}"
        );
        assert!(
            speaking_reads_the_request,
            "{label}: a launch that speaks for its composition reads the request"
        );
    }
    assert_eq!(
        as_it_was_held(&row),
        (DecisionPhase::Open, true, true, None),
        "{row:?}"
    );
}

/// The member `asker` of the Console's mob raises an alert in the call
/// `call_id`.
fn raise_alert(console: &QuestionConsole, asker: &str, call_id: &str) -> StoredDecision {
    crate::ask_user::alerts::hold_alert_for_tests(
        &console.decisions,
        &console.name,
        asker,
        "The nightly build is red.",
        call_id,
    )
    .expect("the alert is held")
}

/// The request that acknowledges `alert`.
fn acknowledgement(alert: &StoredDecision) -> Value {
    json!({
        "pending_id": alert.decision_id.as_str(),
        "decision": "approve",
        "presented_digest": alert.descriptor.subject_digest.to_string(),
    })
}

/// The second decision type: an alert's acknowledgement. A request at fault
/// names its field, typed, on the Console and on stdio: a decision an alert
/// does not take (`reject`, `escalate`, another word; `deny` on the
/// Console), a missing decision, a missing digest and one that is none, and
/// `answers`, which an acknowledgement does not carry; on stdio a missing
/// `approver_id` too. Another digest than the alert's stays the decision's
/// own refusal, on stdio also beside a reason too long for the evidence to
/// hold: the hand-off judges the alert before it builds any evidence. The
/// alert stays as it was held with nothing recorded on the decision for an
/// attempt, the acknowledgement is then taken on the same alert, and a
/// further one is refused as to an alert that is no longer open.
#[tokio::test]
async fn an_alerts_invalid_field_is_named_and_the_same_alert_is_then_acknowledged() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "alerts-field",
        Setup::enforced(),
        decisions_in(state_dir.path(), "alerts-field", true),
    )
    .await;
    let on_console = raise_alert(&console, ASKER, "call-1");
    let on_stdio = raise_alert(&console, ASKER, "call-2");
    let slot = console.runtime.ask_user_slot();
    let with = |alert: &StoredDecision, key: &str, value: Value| {
        let mut params = acknowledgement(alert);
        params[key] = value;
        params
    };
    let without = |alert: &StoredDecision, key: &str| {
        let mut params = acknowledgement(alert);
        params.as_object_mut().expect("an object").remove(key);
        params
    };
    // What both routes refuse of a request, and what each refusal says.
    let faults = |alert: &StoredDecision| {
        vec![
            (
                "reject",
                with(alert, "decision", json!("reject")),
                field_invalid(request_field("decision"), "not_accepted"),
            ),
            (
                "escalate",
                with(alert, "decision", json!("escalate")),
                field_invalid(request_field("decision"), "not_accepted"),
            ),
            (
                "another word",
                with(alert, "decision", json!("maybe")),
                field_invalid(request_field("decision"), "not_accepted"),
            ),
            (
                "no decision",
                without(alert, "decision"),
                field_invalid(request_field("decision"), "required"),
            ),
            (
                "no digest",
                without(alert, "presented_digest"),
                field_invalid(request_field("presented_digest"), "required"),
            ),
            (
                "a digest that is none",
                with(alert, "presented_digest", json!("abc")),
                field_invalid(request_field("presented_digest"), "malformed"),
            ),
            (
                "answers",
                with(alert, "answers", json!([choice("q1", "a")])),
                field_invalid(request_field("answers"), "not_accepted"),
            ),
            (
                "another digest",
                with(
                    alert,
                    "presented_digest",
                    json!(Sha256Digest::of(b"another alert").to_string()),
                ),
                refused("subject_changed"),
            ),
        ]
    };
    let recorded_before = other_files(state_dir.path());
    let mut answers = Vec::new();
    let mut console_faults = faults(&on_console);
    console_faults.push((
        "deny",
        with(&on_console, "decision", json!("deny")),
        field_invalid(request_field("decision"), "not_accepted"),
    ));
    for (label, params, data) in console_faults {
        let answer = console.decide(Some(&bob()), params).await;
        let row = console.row(on_console.decision_id.as_str());
        answers.push((format!("{label} on the Console"), answer, data, row));
    }
    let mut stdio_faults: Vec<(&str, Value, Value)> = faults(&on_stdio)
        .into_iter()
        .map(|(label, params, data)| (label, as_the_host(params), data))
        .collect();
    stdio_faults.push((
        "no approver",
        acknowledgement(&on_stdio),
        field_invalid(request_field("approver_id"), "required"),
    ));
    // Another digest than the alert's is the decision's own refusal
    // whatever else the request carries: also beside a reason too long for
    // the evidence to hold, which the hand-off would otherwise meet first.
    stdio_faults.push((
        "another digest with a reason the evidence cannot hold",
        {
            let mut params = as_the_host(with(
                &on_stdio,
                "presented_digest",
                json!(Sha256Digest::of(b"another alert").to_string()),
            ));
            params["reason"] = json!("x".repeat(5000));
            params
        },
        refused("subject_changed"),
    ));
    for (label, params, data) in stdio_faults {
        let answer = on_the_wire(crate::rpc::alert_methods::gating_decide_alert(
            slot,
            &params,
            json!(1),
        ));
        let row = console.row(on_stdio.decision_id.as_str());
        answers.push((format!("{label} on stdio"), answer, data, row));
    }
    let recorded_after_refusals = other_files(state_dir.path());
    // The acknowledgement, on the same alert, and one more.
    let acknowledged_on_console = console
        .decide(Some(&bob()), acknowledgement(&on_console))
        .await;
    let again_on_console = console
        .decide(Some(&bob()), acknowledgement(&on_console))
        .await;
    let acknowledged_on_stdio = on_the_wire(crate::rpc::alert_methods::gating_decide_alert(
        slot,
        &as_the_host(acknowledgement(&on_stdio)),
        json!(2),
    ));
    let again_on_stdio = on_the_wire(crate::rpc::alert_methods::gating_decide_alert(
        slot,
        &as_the_host(acknowledgement(&on_stdio)),
        json!(3),
    ));
    console.stop().await;

    let mut unnamed = Vec::new();
    for (label, answer, data, row) in answers {
        assert_eq!(answer["error"]["code"], json!(-32602), "{label}: {answer}");
        if answer["error"]["data"] != data {
            unnamed.push(format!("{label}: {answer}"));
        }
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|sentence| !sentence.is_empty()),
            "{label}: a refusal keeps its sentence: {answer}"
        );
        assert_eq!(
            as_it_was_held(&row),
            (DecisionPhase::Open, true, true, None),
            "{label}: {row:?}"
        );
    }
    assert!(
        unnamed.is_empty(),
        "an acknowledgement at fault names its field: {unnamed:#?}"
    );
    assert!(
        recorded_before == recorded_after_refusals,
        "a refused acknowledgement records nothing outside the decision store"
    );
    for (route, alert, acknowledged, again) in [
        (
            "the Console",
            &on_console,
            &acknowledged_on_console,
            &again_on_console,
        ),
        ("stdio", &on_stdio, &acknowledged_on_stdio, &again_on_stdio),
    ] {
        assert_eq!(
            (
                &acknowledged["result"]["pending_id"],
                &acknowledged["result"]["kind"],
                &acknowledged["result"]["outcome"],
            ),
            (
                &json!(alert.decision_id.as_str()),
                &json!("alert"),
                &json!("acknowledged"),
            ),
            "{route}: the same alert takes the acknowledgement: {acknowledged}"
        );
        assert_eq!(
            again["error"]["data"],
            refused("not_open"),
            "{route}: an acknowledged alert takes no further one: {again}"
        );
    }
}

/// An alert that is no longer open takes no correction: a request at fault
/// for it is answered with the decision's own refusal (`not_open`) and
/// names no field, on the Console and on stdio alike.
#[tokio::test]
async fn an_alert_that_is_not_open_names_no_field() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "alerts-ended-field",
        Setup::enforced(),
        decisions_in(state_dir.path(), "alerts-ended-field", true),
    )
    .await;
    let alert = raise_alert(&console, ASKER, "call-1");
    let slot = console.runtime.ask_user_slot();
    let acknowledged = console.decide(Some(&bob()), acknowledgement(&alert)).await;
    let mut reject = acknowledgement(&alert);
    reject["decision"] = json!("reject");
    let mut no_digest = acknowledgement(&alert);
    no_digest
        .as_object_mut()
        .expect("an object")
        .remove("presented_digest");
    let mut with_answers = acknowledgement(&alert);
    with_answers["answers"] = json!([choice("q1", "a")]);
    let mut answers = Vec::new();
    for (fault, params) in [
        ("reject", reject),
        ("no digest", no_digest),
        ("answers", with_answers),
    ] {
        let on_console = console.decide(Some(&bob()), params.clone()).await;
        let without_approver = on_the_wire(crate::rpc::alert_methods::gating_decide_alert(
            slot,
            &params,
            json!(1),
        ));
        let on_stdio = on_the_wire(crate::rpc::alert_methods::gating_decide_alert(
            slot,
            &as_the_host(params),
            json!(2),
        ));
        for (route, answer) in [
            ("on the Console", on_console),
            ("on stdio without an approver", without_approver),
            ("on stdio", on_stdio),
        ] {
            answers.push((format!("{fault} {route}"), answer));
        }
    }
    console.stop().await;

    assert_eq!(
        acknowledged["result"]["outcome"],
        json!("acknowledged"),
        "{acknowledged}"
    );
    let mut named = Vec::new();
    for (label, answer) in answers {
        if answer["error"]["code"] != json!(-32602)
            || answer["error"]["data"] != refused("not_open")
        {
            named.push(format!("{label}: {answer}"));
        }
    }
    assert!(
        named.is_empty(),
        "an alert that is not open names no field: {named:#?}"
    );
}

/// The typed data of a refusal that names a field is the kind, the field
/// tagged by its name and the rule's token, and nothing else; its JSON-RPC
/// error is invalid params with the route's sentence.
#[test]
fn the_data_of_a_field_refusal_names_the_field_and_the_rule() {
    use crate::ask_user::decide_field::{DecideField, DecideFieldInvalid};
    use meerkat_core::ask_user::AskUserInvalid;
    let unknown_choice = AskUserInvalid::UnknownChoice {
        question_id: "region".to_owned(),
        choice_id: "mars".to_owned(),
    };
    let invalid = DecideFieldInvalid::of_answers(&unknown_choice).expect("an answer's rule");
    assert_eq!(
        invalid.data(),
        field_invalid(answer_field("region"), "unknown_choice")
    );
    assert_eq!(invalid.sentence(), unknown_choice.to_string());
    let error = invalid.rpc_error("the route's sentence");
    assert_eq!(error.code, -32602);
    assert_eq!(error.message, "the route's sentence");
    assert_eq!(error.data, Some(invalid.data()));
    for (field, name) in [
        (DecideField::Decision, "decision"),
        (DecideField::PresentedDigest, "presented_digest"),
        (DecideField::Answers, "answers"),
        (DecideField::ApproverId, "approver_id"),
        (DecideField::Reason, "reason"),
    ] {
        assert_eq!(
            serde_json::to_value(field).expect("a field"),
            request_field(name)
        );
    }
}

/// Every rule of a person's answers names its field. A rule of a question
/// set or of a timeout names none: it is no field of an answer, and it is
/// never given one.
#[test]
fn only_a_rule_of_the_answers_names_a_field() {
    use crate::ask_user::decide_field::DecideFieldInvalid;
    use meerkat_core::ask_user::AskUserInvalid;
    let question = || "q1".to_owned();
    let of_answers = [
        (
            AskUserInvalid::NoAnswers,
            field_invalid(request_field("answers"), "no_answers"),
        ),
        (
            AskUserInvalid::UnknownQuestion {
                question_id: question(),
            },
            field_invalid(answer_field("q1"), "unknown_question"),
        ),
        (
            AskUserInvalid::RepeatedQuestion {
                question_id: question(),
            },
            field_invalid(answer_field("q1"), "repeated_question"),
        ),
        (
            AskUserInvalid::UnansweredGiven {
                question_id: question(),
            },
            field_invalid(answer_field("q1"), "unanswered_given"),
        ),
        (
            AskUserInvalid::UnknownChoice {
                question_id: question(),
                choice_id: "z".to_owned(),
            },
            field_invalid(answer_field("q1"), "unknown_choice"),
        ),
        (
            AskUserInvalid::FreeTextNotAllowed {
                question_id: question(),
            },
            field_invalid(answer_field("q1"), "free_text_not_allowed"),
        ),
        (
            AskUserInvalid::EmptyFreeText {
                question_id: question(),
            },
            field_invalid(answer_field("q1"), "empty_free_text"),
        ),
        (
            AskUserInvalid::FreeTextTooLong {
                question_id: question(),
                bytes: 281,
            },
            field_invalid(answer_field("q1"), "free_text_too_long"),
        ),
    ];
    for (error, data) in of_answers {
        let invalid = DecideFieldInvalid::of_answers(&error)
            .unwrap_or_else(|| panic!("{error} names a field"));
        assert_eq!(invalid.data(), data, "{error}");
        assert_eq!(invalid.sentence(), error.to_string());
    }
    for error in [
        AskUserInvalid::QuestionCount { count: 0 },
        AskUserInvalid::TimeoutOutOfRange { seconds: 1 },
        AskUserInvalid::EmptyPrompt {
            question_id: question(),
        },
    ] {
        assert_eq!(DecideFieldInvalid::of_answers(&error), None, "{error}");
    }
}

/// The presented digest of a decide is read, or named: `required` where
/// the request carries none, `malformed` where it carries a value that is
/// no digest. The sentence says the same as the rule: a value that is no
/// string is not called a missing one.
#[test]
fn the_presented_digest_is_read_or_named() {
    use crate::ask_user::decide_field::presented_digest;
    let digest = Sha256Digest::of(b"shown").to_string();
    assert_eq!(
        presented_digest(&json!({ "presented_digest": digest }), "alert")
            .map(|read| read.to_string()),
        Ok(digest)
    );
    let required = "presented_digest required: the subject_digest of the alert as it was shown";
    let no_string =
        "presented_digest must be a string: the subject_digest of the alert as it was shown";
    for (params, reason, sentence) in [
        (json!({}), "required", required),
        (json!({ "presented_digest": null }), "required", required),
        (json!({ "presented_digest": 7 }), "malformed", no_string),
    ] {
        let invalid = presented_digest(&params, "alert").expect_err("no digest");
        assert_eq!(
            invalid.data(),
            field_invalid(request_field("presented_digest"), reason),
            "{params}"
        );
        assert_eq!(invalid.sentence(), sentence, "{params}");
    }
    let none =
        presented_digest(&json!({ "presented_digest": "abc" }), "alert").expect_err("no digest");
    assert_eq!(
        none.data(),
        field_invalid(request_field("presented_digest"), "malformed")
    );
    assert!(
        none.sentence().starts_with("invalid presented_digest: "),
        "{}",
        none.sentence()
    );
}

/// `meta/gating/questions`: the wire object of each open set, exact, the
/// soonest deadline first; the stdio read lists every set.
#[tokio::test]
async fn the_read_lists_open_sets_soonest_deadline_first() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-read",
        Setup::enforced().access(carol_sees_other_only()),
        decisions_in(state_dir.path(), "questions-read", true),
    )
    .await;
    let later = ask(&console.host(ASKER), "later", 7200)
        .await
        .request_id
        .expect("asked");
    let sooner = ask(&console.host(OTHER), "sooner", 600)
        .await
        .request_id
        .expect("asked");
    let read = console_rpc_as(&console.app, Some(&bob()), QUESTIONS, json!({})).await;
    let stdio = crate::rpc::question_set_methods::gating_questions_response(
        Some(&console.decisions),
        &Value::Null,
        json!(1),
    );
    let stdio_invalid = crate::rpc::question_set_methods::gating_questions_response(
        Some(&console.decisions),
        &json!([]),
        json!(2),
    );
    let none_held =
        crate::rpc::question_set_methods::gating_questions_response(None, &json!({}), json!(3));
    let carol_listed = console.listed(Some(&carol())).await;
    let rows = [console.row(&sooner), console.row(&later)];
    console.stop().await;

    let wire = |row: &StoredDecision, identity: &str| {
        json!({
            "pending_id": row.decision_id.to_string(),
            "origin": { "identity": identity },
            "title": "Release plan",
            "questions": [
                {
                    "id": "q1",
                    "prompt": "Which day?",
                    "choices": [{"id": "a", "label": "Monday"}, {"id": "b", "label": "Friday"}],
                    "allow_free_text": true,
                    "recommended": "a",
                },
                {
                    "id": "q2",
                    "prompt": "Who announces it?",
                    "choices": [{"id": "x", "label": "The team"}, {"id": "y", "label": "Nobody"}],
                },
            ],
            "created_at_ms": row.descriptor.created_at_ms,
            "deadline_at_ms": row.descriptor.deadline_at_ms,
            "subject_digest": row.descriptor.subject_digest.to_string(),
        })
    };
    let expected = json!({ "question_sets": [wire(&rows[0], OTHER), wire(&rows[1], ASKER)] });
    assert_eq!(read["result"], expected, "{read}");
    assert_eq!(
        stdio.result,
        Some(expected),
        "the host reads every set: {:?}",
        stdio.error
    );
    assert_eq!(
        stdio_invalid.error.as_ref().map(|error| error.code),
        Some(-32602)
    );
    assert_eq!(none_held.result, Some(json!({ "question_sets": [] })));
    assert_eq!(carol_listed, vec![sooner], "CAROL may view {OTHER} only");
    assert!(rows[0].descriptor.deadline_at_ms < rows[1].descriptor.deadline_at_ms);
    assert!(
        rows[0]
            .descriptor
            .subject_digest
            .to_string()
            .starts_with("sha256:")
    );
}

/// The stdio decide is the host's: `approver_id` is required as for every
/// gating decide; the decision is recorded as the host operator's, device
/// trusted, on the ingress `host`, with who the host vouched for.
#[tokio::test]
async fn the_host_answers_a_set_on_stdio() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-stdio",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-stdio", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let dismissed_id = console.asked(ASKER, "call-2").await;
    let mut params = json!({
        "pending_id": pending_id,
        "decision": "approve",
        "presented_digest": console.digest(&pending_id),
        "answers": [choice("q1", "b"), choice("q2", "x")],
    });
    let unnamed = crate::rpc::question_set_methods::gating_decide_question_set(
        console.runtime.ask_user_slot(),
        &params,
        json!(1),
    );
    let phase_after_unnamed = console.row(&pending_id).state.phase;
    params["approver_id"] = json!("person:dana");
    let decided = crate::rpc::question_set_methods::gating_decide_question_set(
        console.runtime.ask_user_slot(),
        &params,
        json!(2),
    );
    let again = crate::rpc::question_set_methods::gating_decide_question_set(
        console.runtime.ask_user_slot(),
        &params,
        json!(3),
    );
    let dismissed = crate::rpc::question_set_methods::gating_decide_question_set(
        console.runtime.ask_user_slot(),
        &json!({
            "pending_id": dismissed_id,
            "approver_id": "person:dana",
            "decision": "reject",
            "presented_digest": console.digest(&dismissed_id),
        }),
        json!(4),
    );
    // The set was answered by now: it takes no decision, so `deny`, a word
    // stdio does not take, is not read. The answer is the decision's own
    // refusal and names no field. (The word against an open set:
    // `the_host_is_told_the_field_of_its_request`.)
    let deny = crate::rpc::question_set_methods::gating_decide_question_set(
        console.runtime.ask_user_slot(),
        &json!({
            "pending_id": pending_id,
            "approver_id": "person:dana",
            "decision": "deny",
            "presented_digest": console.digest(&pending_id),
        }),
        json!(5),
    );
    let row = console.row(&pending_id);
    console.stop().await;

    let unnamed = unnamed.error.expect("an approver id is required");
    assert_eq!(unnamed.code, -32602);
    let deny = deny.error.expect("an answered set takes no decision");
    assert_eq!(deny.code, -32602);
    assert_eq!(deny.data, Some(refused("not_open")), "{deny:?}");
    assert!(unnamed.message.contains("approver_id"), "{unnamed:?}");
    assert_eq!(phase_after_unnamed, DecisionPhase::Open);
    assert_eq!(
        decided.result,
        Some(json!({
            "pending_id": pending_id,
            "kind": "question_set",
            "outcome": "answered",
            "decided_at_ms": row.state.decided_at_ms,
        })),
        "{:?}",
        decided.error
    );
    let again = again.error.expect("an answered set takes no second answer");
    assert_eq!(again.code, -32602);
    assert_eq!(again.data, Some(refused("not_open")), "{again:?}");
    assert_eq!(
        dismissed.result.as_ref().map(|result| &result["outcome"]),
        Some(&json!("dismissed")),
        "{:?}",
        dismissed.error
    );
    let Some(DecisionEvidence::Human {
        assurance,
        ingress,
        reason,
        answer,
        ..
    }) = row.outcome.as_ref().map(|outcome| &outcome.evidence)
    else {
        panic!("human evidence: {row:?}");
    };
    assert_eq!(*assurance, ApprovalAssurance::DeviceTrusted);
    assert_eq!(ingress.as_str(), "host");
    assert_eq!(reason.as_deref(), Some("the host answered for person:dana"));
    assert!(matches!(answer, Some(DecisionAnswer::AskUser { answers }) if answers.len() == 2));
}

/// The names and sizes of the files under `dir` but the decision store's
/// own.
fn other_files(dir: &std::path::Path) -> BTreeMap<String, (u64, Vec<u8>)> {
    let mut files = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).expect("read the state directory") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let name = path
                .strip_prefix(dir)
                .expect("under the state directory")
                .display()
                .to_string();
            if name.starts_with("approval_decisions.") {
                continue;
            }
            let bytes = std::fs::read(&path).expect("read a state file");
            files.insert(name, (bytes.len() as u64, bytes));
        }
    }
    files
}

/// Executing an answered set stores no copy of its evidence outside the
/// decision row: no other file of the state directory changes at the
/// execution, and none holds the written answer.
#[tokio::test]
async fn executing_an_answer_writes_nothing_outside_the_decision_store() {
    let (state_dir, fences) = durable_fences();
    let mut setup = Setup::enforced();
    setup.fences = fences;
    let console = QuestionConsole::start(
        "questions-evidence",
        setup,
        decisions_in(state_dir.path(), "questions-evidence", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let decided = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": console.digest(&pending_id),
                "answers": [text("q1", "a-written-answer-nobody-else-keeps")],
            }),
        )
        .await;
    let before = other_files(state_dir.path());
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the answer is executed and its asker told", || {
        console.row(&pending_id).notice_receipt.is_some()
    })
    .await;
    driver.shutdown().await;
    let after = other_files(state_dir.path());
    let phase = console.row(&pending_id).state.phase;
    console.stop().await;

    assert_eq!(decided["result"]["outcome"], json!("answered"), "{decided}");
    assert_eq!(phase, DecisionPhase::Executed);
    assert!(
        state_dir.path().join(DECISIONS_FILE).exists(),
        "the decision store holds the set"
    );
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>(),
        "no file appears at the execution"
    );
    assert_eq!(before, after, "no other file changes at the execution");
    for (name, (_, bytes)) in &after {
        assert!(
            !String::from_utf8_lossy(bytes).contains("a-written-answer-nobody-else-keeps"),
            "{name} holds a copy of the answer"
        );
    }
}

/// No person can be asked: the runtime serves no Console, keeps no durable
/// decisions, is a candidate launch, has not filled the surface, or cannot
/// route the answer back to the asker. The call answers `no_human_surface`
/// at once and writes no decision.
#[tokio::test]
async fn a_call_without_a_human_surface_holds_nothing() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let name = "questions-no-surface";
    let doors = ConsoleScheduleDoorSlot::default();
    let served = ConsoleScheduleDoorSlot::default();
    served.install(Arc::new(NoSends {
        a_person_decides: true,
    }));
    let undecided = ConsoleScheduleDoorSlot::default();
    undecided.install(Arc::new(NoSends {
        a_person_decides: false,
    }));
    let available = decisions_in(state_dir.path(), name, true);
    let surfaces: [(&str, Option<AskUserSurface>, &str, &str); 7] = [
        ("unfilled", None, name, ASKER),
        (
            "a Console nobody can decide on",
            Some(AskUserSurface::new(
                available.clone(),
                undecided.served(),
                name,
            )),
            name,
            ASKER,
        ),
        (
            "no Console served",
            Some(AskUserSurface::new(available.clone(), doors.served(), name)),
            name,
            ASKER,
        ),
        (
            "no decision store",
            Some(AskUserSurface::new(
                RuntimeDecisions::unavailable(),
                served.served(),
                name,
            )),
            name,
            ASKER,
        ),
        (
            "candidate launch",
            Some(AskUserSurface::new(
                decisions_in(state_dir.path(), name, false),
                served.served(),
                name,
            )),
            name,
            ASKER,
        ),
        (
            "a member of another mob",
            Some(AskUserSurface::new(
                available.clone(),
                served.served(),
                name,
            )),
            "a-child-mob",
            ASKER,
        ),
        (
            "a name that is no agent name",
            Some(AskUserSurface::new(
                available.clone(),
                served.served(),
                name,
            )),
            name,
            "not an agent name",
        ),
    ];
    let mut results = Vec::new();
    for (label, surface, mob_id, asker) in surfaces {
        let slot = AskUserSlot::default();
        if let Some(surface) = surface {
            slot.fill(surface);
        }
        let host = MemberAskUserHost::new(slot, mob_id.to_string(), asker.to_string());
        results.push((label, try_ask(&host, "call-1", 3600).await));
    }
    // The same member is asked once the surface is whole, and no more once
    // the Console's send path is cleared or the slot emptied.
    let slot = AskUserSlot::default();
    slot.fill(AskUserSurface::new(
        available.clone(),
        served.served(),
        name,
    ));
    let host = MemberAskUserHost::new(slot.clone(), name.to_string(), ASKER.to_string());
    let file_before = state_dir.path().join(DECISIONS_FILE).exists();
    let whole = ask(&host, "call-1", 3600).await;
    served.clear();
    let cleared = ask(&host, "call-2", 3600).await;
    served.install(Arc::new(NoSends {
        a_person_decides: true,
    }));
    slot.clear();
    let emptied = ask(&host, "call-3", 3600).await;
    let open = crate::ask_user::open_question_sets(&available).expect("read");

    // Every case is judged, and each one that held or failed is named.
    let held: Vec<String> = results
        .iter()
        .filter(|(_, result)| *result != Ok(AskUserResult::no_human_surface()))
        .map(|(label, result)| format!("{label}: {result:?}"))
        .collect();
    assert!(
        held.is_empty(),
        "each case answers no_human_surface: {held:#?}"
    );
    assert!(!file_before, "a refused call writes no decision store");
    assert_eq!(whole.outcome, AskUserOutcome::Asked, "{whole:?}");
    assert_eq!(cleared, AskUserResult::no_human_surface());
    assert_eq!(emptied, AskUserResult::no_human_surface());
    assert_eq!(open.len(), 1, "only the whole surface held a set");
}

/// What a Console says of itself when it requires sign-in and trusts no
/// signing key: it refuses every caller, and it is still one that
/// identifies people, so a set asked there is held as before. A Console
/// with a trusted key, and one that requires no sign-in, refuse nobody.
#[test]
fn a_console_that_trusts_no_signing_key_refuses_every_caller_and_still_holds_sets() {
    let enforced = state().decisions;
    let mut keyless = state().decisions;
    keyless.trusted_oidc.jwks_json = r#"{"keys":[]}"#.to_string();
    let mut open = state().decisions;
    open.console.require_app_auth = false;

    assert!(!crate::runtime::console_refuses_every_caller(&enforced));
    assert!(crate::runtime::console_refuses_every_caller(&keyless));
    assert!(!crate::runtime::console_refuses_every_caller(&open));
    assert!(
        crate::runtime::console_takes_a_persons_decision(&keyless, None),
        "the check that holds a set still reads such a Console as one a person decides on"
    );
}

/// The note the asking agent's model reads with `asked`. Where the Console
/// refuses every caller the set is held as on any Console and the outcome is
/// `asked`, but the note does not say that a person is being asked: it says
/// that no person can answer in the Console as it is configured, that the
/// program that embeds the gateway may still answer, and until when. On a
/// Console a person can reach the note is the stock one, byte for byte.
#[tokio::test]
async fn the_asked_note_says_who_can_answer_where_the_console_admits_nobody() {
    const STOCK_NOTE: &str = "A person is being asked. This call does not wait for them: the answers arrive \
         later as an `ask_user_result` input with this `request_id`, by `answer_by` at the \
         latest.";
    let state_dir = tempfile::tempdir().expect("state directory");
    let name = "questions-console-admits-nobody";
    let decisions = decisions_in(state_dir.path(), name, true);
    let reachable = ConsoleScheduleDoorSlot::default();
    reachable.install(Arc::new(NoSends {
        a_person_decides: true,
    }));
    let closed = ConsoleScheduleDoorSlot::default();
    closed.install(Arc::new(AdmitsNobody));
    let host_over = |doors: &ConsoleScheduleDoorSlot| {
        let slot = AskUserSlot::default();
        slot.fill(AskUserSurface::new(decisions.clone(), doors.served(), name));
        MemberAskUserHost::new(slot, name.to_string(), ASKER.to_string())
    };

    let on_a_reachable_console = ask(&host_over(&reachable), "call-1", 3600).await;
    let where_nobody_is_admitted = ask(&host_over(&closed), "call-2", 3600).await;
    let held = crate::ask_user::open_question_sets(&decisions)
        .expect("read")
        .len();

    // Both sets are held, and both calls answer `asked` with a deadline.
    assert_eq!(held, 2, "each call holds its set");
    for result in [&on_a_reachable_console, &where_nobody_is_admitted] {
        assert_eq!(result.outcome, AskUserOutcome::Asked, "{result:?}");
        assert_eq!(result.outcome.as_str(), "asked");
        assert!(result.request_id.is_some(), "{result:?}");
        assert!(result.answer_by.is_some(), "{result:?}");
    }
    assert_eq!(on_a_reachable_console.note, STOCK_NOTE);
    let note = where_nobody_is_admitted.note.as_str();
    assert!(
        note.contains("No person can answer them in this host's Console"),
        "the note says the Console cannot: {note}"
    );
    assert!(
        note.contains("program that embeds this gateway may still answer"),
        "the note names who may answer: {note}"
    );
    assert!(
        note.contains("`answer_by`"),
        "the note names the deadline: {note}"
    );
    assert!(
        !note.contains("A person is being asked"),
        "the note does not say that a person is being asked: {note}"
    );
    let lowered = note.to_lowercase();
    for never in ["nobody can answer", "no one can answer", "no_human_surface"] {
        assert!(!lowered.contains(never), "the note says `{never}`: {note}");
    }
}

/// The names of the decision store's files under `dir`: the store itself
/// and the lock files of its executors.
fn decision_store_files(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read the state directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with("approval_decisions"))
        .collect();
    names.sort();
    names
}

/// Nothing is opened for a runtime that never holds a set: the executor's
/// driver is armed and claims nothing, makes no pass and creates no file,
/// and the read lists nothing and creates no decision store. The first set
/// held starts the driver. No driver is armed for a runtime that keeps no
/// durable decisions or on a candidate launch.
#[tokio::test]
async fn a_runtime_that_holds_no_set_opens_nothing() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-lazy",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-lazy", true),
    )
    .await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    let listed = console.listed(Some(&bob())).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let passes_before = driver.passes();
    let files_before = decision_store_files(state_dir.path());
    let none_unavailable = spawn_ask_user_driver(
        &RuntimeDecisions::unavailable(),
        Arc::clone(&told) as Arc<dyn AskUserNotices>,
        Duration::from_hours(1),
        Arc::default(),
    );
    let none_candidate = spawn_ask_user_driver(
        &decisions_in(state_dir.path(), "questions-lazy", false),
        Arc::clone(&told) as Arc<dyn AskUserNotices>,
        Duration::from_hours(1),
        Arc::default(),
    );
    // The first set held starts the driver.
    let _pending_id = console.asked(ASKER, "call-1").await;
    until("the driver made its first pass", || {
        driver.passes().is_some_and(|passes| passes >= 1)
    })
    .await;
    let files_after = decision_store_files(state_dir.path());
    driver.shutdown().await;
    console.stop().await;

    assert_eq!(listed, Vec::<String>::new());
    assert_eq!(passes_before, None, "no pass before the first set");
    assert_eq!(
        files_before,
        Vec::<String>::new(),
        "no file of the decision store before the first set"
    );
    assert!(
        files_after.iter().any(|name| name == DECISIONS_FILE),
        "{files_after:?}"
    );
    assert!(none_unavailable.is_none());
    assert!(none_candidate.is_none());
    assert!(told.all().is_empty());
}

/// A dispatcher of `names`.
struct Named(Arc<[Arc<meerkat_core::types::ToolDef>]>);

impl Named {
    fn of(names: &[&str]) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
        Arc::new(Self(
            names
                .iter()
                .map(|name| {
                    Arc::new(meerkat_core::types::ToolDef::new(
                        *name,
                        "a host tool",
                        json!({"type": "object"}),
                    ))
                })
                .collect(),
        ))
    }
}

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for Named {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        Arc::clone(&self.0)
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Err(meerkat_core::ToolError::not_found(call.name))
    }
}

fn build_request(
    member: Option<&str>,
    tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
) -> meerkat_core::service::CreateSessionRequest {
    meerkat_core::service::CreateSessionRequest {
        model: "gpt-5.5".to_string(),
        prompt: meerkat_core::types::ContentInput::Text("hello".to_string()),
        system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        build: Some(meerkat_core::service::SessionBuildOptions {
            mob_member_binding: member.map(|member| meerkat_core::MobMemberBinding {
                mob_id: "team".to_string(),
                role: "worker".to_string(),
                member: member.to_string(),
            }),
            external_tools: tools,
            ..Default::default()
        }),
        labels: None,
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::default(),
        injected_context: Vec::new(),
    }
}

/// The names a dispatcher lists, sorted; none for no dispatcher.
fn names_of(tools: Option<&Arc<dyn meerkat_core::AgentToolDispatcher>>) -> Vec<String> {
    let mut names: Vec<String> = tools
        .map(|tools| {
            tools
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// The stock tools Meta mounts on a member build, by name, sorted: what the
/// rows below pin as the host tools of a build Meta mounted them on.
fn stock_names() -> Vec<String> {
    vec![ALERT_USER_TOOL.to_string(), ASK_USER_TOOL.to_string()]
}

/// The build options of `request`.
fn build_of(
    request: &meerkat_core::service::CreateSessionRequest,
) -> &meerkat_core::service::SessionBuildOptions {
    request.build.as_ref().expect("build options")
}

/// Whether both are the same dispatcher, or both none.
fn same_dispatcher(
    left: Option<&Arc<dyn meerkat_core::AgentToolDispatcher>>,
    right: Option<&Arc<dyn meerkat_core::AgentToolDispatcher>>,
) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// A dispatcher with a declared catalog: `exact` or not, its tools inline
/// entries or, with `deferred`, deferred ones (which it does not list as
/// tools: they are names of its catalog only).
struct Declared {
    tools: Arc<[Arc<meerkat_core::types::ToolDef>]>,
    exact: bool,
    deferred: bool,
}

impl Declared {
    fn of(
        names: &[&str],
        exact: bool,
        deferred: bool,
    ) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
        Arc::new(Self {
            tools: names
                .iter()
                .map(|name| {
                    Arc::new(meerkat_core::types::ToolDef::new(
                        *name,
                        "a declared tool",
                        json!({"type": "object"}),
                    ))
                })
                .collect(),
            exact,
            deferred,
        })
    }
}

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for Declared {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        if self.deferred {
            Vec::new().into()
        } else {
            Arc::clone(&self.tools)
        }
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Err(meerkat_core::ToolError::not_found(call.name))
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: self.exact,
            may_require_catalog_control_plane: self.deferred,
        }
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| {
                if self.deferred {
                    meerkat_core::ToolCatalogEntry::session_deferred(
                        Arc::clone(tool),
                        true,
                        meerkat_core::ToolProvenance {
                            kind: meerkat_core::ToolSourceKind::Callback,
                            source_id: "declared".into(),
                            artifact: None,
                        },
                    )
                } else {
                    meerkat_core::ToolCatalogEntry::session_inline(Arc::clone(tool), true)
                }
            })
            .collect::<Vec<_>>()
            .into()
    }
}

/// External tools as the mob runtime gives a build with none of its own:
/// they list nothing and only observe the bindings the factory gives a
/// build's external tools.
struct Receiver;

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for Receiver {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        Vec::new().into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Err(meerkat_core::ToolError::not_found(call.name))
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn observes_bindings_only(&self) -> bool {
        true
    }
}

/// Every member build gets the stock tools in its host tools, and nothing
/// else of the build changes: its external tools are the very dispatcher
/// they were (or still none), whatever they are, so the factory binds and
/// judges them as it does without the stock tools. A request that is not a
/// member build gets none. The stock tools' own catalog is exact, of inline
/// entries, with nothing still connecting: what leaves a build's tool
/// catalog as it is.
#[test]
fn every_member_build_gets_the_tool_in_its_host_tools() {
    let slot = AskUserSlot::default();
    for (case, external) in [
        ("no external tools", None),
        (
            "external tools that are not exact",
            Some(Named::of(&["memory", "probe"])),
        ),
        (
            "exact external tools",
            Some(Declared::of(&["probe"], true, false)),
        ),
        (
            "exact external tools with deferred entries",
            Some(Declared::of(&["later_one", "later_two"], true, true)),
        ),
        (
            "external tools that only observe bindings",
            Some(Arc::new(Receiver) as Arc<dyn meerkat_core::AgentToolDispatcher>),
        ),
    ] {
        let mut request = build_request(Some("agent-a"), external.clone());
        slot.mount(&mut request);
        let build = build_of(&request);
        assert!(
            same_dispatcher(build.external_tools.as_ref(), external.as_ref()),
            "{case}: the build's external tools are the dispatcher they were"
        );
        let mounted = build
            .host_tools
            .as_ref()
            .expect("the stock tools are mounted");
        assert_eq!(names_of(Some(mounted)), stock_names(), "{case}");
        let capabilities = mounted.tool_catalog_capabilities();
        assert!(
            capabilities.exact_catalog && !capabilities.may_require_catalog_control_plane,
            "{case}: the stock tools' catalog is exact and needs no control tools"
        );
        assert!(mounted.pending_catalog_sources().is_empty(), "{case}");
        assert!(
            !mounted.observes_bindings_only(),
            "{case}: a dispatcher with a tool is no observer"
        );
    }

    let mut plain = build_request(None, Some(Named::of(&["probe"])));
    slot.mount(&mut plain);
    assert!(
        build_of(&plain).host_tools.is_none(),
        "a request that is not a member build gets no tool"
    );
    assert_eq!(
        names_of(build_of(&plain).external_tools.as_ref()),
        vec!["probe".to_string()]
    );
}

/// A build that already names `ask_user` keeps its own, and Meta mounts
/// none: in its external tools as a tool they list or as an entry of their
/// catalog that is not listed now, or in host tools a host layer put on the
/// build before. A build that names `alert_user` keeps its own of that name
/// and gets the other stock tool. Host tools of the host's own under other
/// names stay, beside the stock tools.
#[test]
fn a_build_that_names_ask_user_keeps_its_own() {
    let slot = AskUserSlot::default();

    let mut listed = build_request(Some("agent-a"), Some(Named::of(&[ASK_USER_TOOL])));
    let listed_before = build_of(&listed).external_tools.clone();
    slot.mount(&mut listed);
    assert!(build_of(&listed).host_tools.is_none());
    assert!(same_dispatcher(
        build_of(&listed).external_tools.as_ref(),
        listed_before.as_ref()
    ));

    let mut deferred = build_request(
        Some("agent-a"),
        Some(Declared::of(&[ASK_USER_TOOL], true, true)),
    );
    slot.mount(&mut deferred);
    assert!(
        build_of(&deferred).host_tools.is_none(),
        "a catalog entry named ask_user that is not listed now is the build's own too"
    );

    let own = Named::of(&[ASK_USER_TOOL]);
    let mut hosted = build_request(Some("agent-a"), None);
    hosted.build.as_mut().expect("build options").host_tools = Some(Arc::clone(&own));
    slot.mount(&mut hosted);
    assert!(
        same_dispatcher(build_of(&hosted).host_tools.as_ref(), Some(&own)),
        "host tools that name ask_user stay as they are"
    );

    let mut own_alert = build_request(Some("agent-a"), Some(Named::of(&[ALERT_USER_TOOL])));
    slot.mount(&mut own_alert);
    assert_eq!(
        names_of(build_of(&own_alert).host_tools.as_ref()),
        vec![ASK_USER_TOOL.to_string()],
        "a build that names alert_user keeps its own and gets the other stock tool"
    );

    let mut beside = build_request(Some("agent-a"), None);
    beside.build.as_mut().expect("build options").host_tools = Some(Named::of(&["host_probe"]));
    slot.mount(&mut beside);
    let mut stock_beside_the_hosts_own = stock_names();
    stock_beside_the_hosts_own.push("host_probe".to_string());
    assert_eq!(
        names_of(build_of(&beside).host_tools.as_ref()),
        stock_beside_the_hosts_own,
        "the host's own host tools stay, beside the stock tools"
    );
}

/// A gate that is never asked: the rows that install it only look at what a
/// build carries before it is prepared.
struct NeverAsked;

#[async_trait::async_trait]
impl meerkat_core::ToolSurfaceGate for NeverAsked {
    async fn decide(
        &self,
        _surface: &meerkat_core::PreparedToolSurface,
    ) -> Result<meerkat_core::ToolSurfaceSelection, meerkat_core::ToolSurfaceRefusal> {
        Err(meerkat_core::ToolSurfaceRefusal::new(
            "this gate is never asked",
        ))
    }
}

/// A member build that runs through its registration's tool-surface gate
/// gets no tool: the host that installed the gate decides the build's
/// prepared surface whole, so the build carries only the tools it was asked
/// for, and host tools the host put on it stay as they are. The same build
/// on the same registration carries the tool while the registration has no
/// gate, as every member build of a runtime without such a host does.
#[tokio::test]
async fn a_build_through_its_registrations_surface_gate_gets_no_tool() {
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let session = meerkat_core::types::SessionId::new();
    machine
        .register_session(session.clone())
        .await
        .expect("register the member's session");
    let registration = machine
        .current_session_registration_witness(&session)
        .await
        .expect("the registration is current");
    let bindings = machine
        .prepare_bindings(session)
        .await
        .expect("prepare the registration's bindings");
    let build_on_the_registration = || {
        let mut request = build_request(Some("agent-a"), None);
        request
            .build
            .as_mut()
            .expect("build options")
            .runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings.clone());
        request
    };
    let slot = AskUserSlot::default();

    let mut ungated = build_on_the_registration();
    slot.mount(&mut ungated);
    assert_eq!(
        names_of(build_of(&ungated).host_tools.as_ref()),
        stock_names(),
        "a build on a registration without a gate carries the stock tools"
    );

    machine
        .bind_session_tool_surface_gate(&registration, Arc::new(NeverAsked))
        .await
        .expect("install the host's gate");
    let mut gated = build_on_the_registration();
    slot.mount(&mut gated);
    assert!(
        build_of(&gated).host_tools.is_none(),
        "a build through its registration's gate carries no tool it was not asked for"
    );

    let own = Named::of(&["host_probe"]);
    let mut hosted = build_on_the_registration();
    hosted.build.as_mut().expect("build options").host_tools = Some(Arc::clone(&own));
    slot.mount(&mut hosted);
    assert!(
        same_dispatcher(build_of(&hosted).host_tools.as_ref(), Some(&own)),
        "the host tools of a build through a gate stay as they are"
    );
}

/// Every member build that carries a declared tool restriction is told the
/// stock names as names of its host tools, whether or not the tool is
/// mounted on it: a plain member build (mounted), a build whose external
/// tools already name `ask_user` (not mounted) and a build through its
/// registration's tool-surface gate (not mounted). So a restriction that
/// denies `ask_user` names a known tool on each. What is declared is the
/// stock names and, with them, the identity tools' names (a member build
/// can come without the identity tools, so its deny list may name those on
/// every build too), beside the vocabularies the restriction already had.
/// A member build without a declared restriction gets none made for it,
/// and a request that is not a member build is not touched.
#[tokio::test]
async fn every_member_build_is_told_the_stock_names_mounted_or_not() {
    use meerkat_core::ToolVocabularySource;
    fn restricted(
        mut request: meerkat_core::service::CreateSessionRequest,
    ) -> meerkat_core::service::CreateSessionRequest {
        request
            .build
            .as_mut()
            .expect("build options")
            .declared_tool_restriction = Some(meerkat_core::ops::DeclaredToolRestriction {
            declared_by: "profile 'worker'".to_string(),
            enabled_families: vec!["comms".to_string()],
            read_only: false,
            deny: [ASK_USER_TOOL].into_iter().collect(),
            vocabulary: [(
                ToolVocabularySource::MobOperator,
                ["spawn_member"].into_iter().collect(),
            )]
            .into_iter()
            .collect(),
            deferred_mcp_servers: std::collections::BTreeSet::new(),
        });
        request
    }
    /// The names the build's restriction lists under `source`, sorted; none
    /// when it lists no such source or the build has no restriction.
    fn declared(
        request: &meerkat_core::service::CreateSessionRequest,
        source: &ToolVocabularySource,
    ) -> Option<Vec<String>> {
        let names = build_of(request)
            .declared_tool_restriction
            .as_ref()?
            .vocabulary
            .get(source)?;
        let mut names: Vec<String> = names.iter().map(ToString::to_string).collect();
        names.sort();
        Some(names)
    }
    // What every member build is told as names of its host tools.
    let told_names = {
        let mut names = stock_names();
        names.extend(IDENTITY_TOOLS.into_iter().map(str::to_string));
        names.sort();
        Some(names)
    };
    let slot = AskUserSlot::default();

    let mut mounted = restricted(build_request(Some("agent-a"), None));
    slot.mount(&mut mounted);
    assert_eq!(
        names_of(build_of(&mounted).host_tools.as_ref()),
        stock_names()
    );
    assert_eq!(
        declared(&mounted, &ToolVocabularySource::HostTools),
        told_names
    );
    assert_eq!(
        declared(&mounted, &ToolVocabularySource::MobOperator),
        Some(vec!["spawn_member".to_string()]),
        "the vocabularies the restriction had stay"
    );

    let mut own = restricted(build_request(
        Some("agent-a"),
        Some(Named::of(&[ASK_USER_TOOL])),
    ));
    slot.mount(&mut own);
    assert!(build_of(&own).host_tools.is_none());
    assert_eq!(
        declared(&own, &ToolVocabularySource::HostTools),
        told_names,
        "a build with its own ask_user is told the stock names too"
    );

    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let session = meerkat_core::types::SessionId::new();
    machine
        .register_session(session.clone())
        .await
        .expect("register the member's session");
    let registration = machine
        .current_session_registration_witness(&session)
        .await
        .expect("the registration is current");
    let bindings = machine
        .prepare_bindings(session)
        .await
        .expect("prepare the registration's bindings");
    machine
        .bind_session_tool_surface_gate(&registration, Arc::new(NeverAsked))
        .await
        .expect("install the host's gate");
    let mut gated = restricted(build_request(Some("agent-a"), None));
    gated
        .build
        .as_mut()
        .expect("build options")
        .runtime_build_mode = meerkat_core::RuntimeBuildMode::SessionOwned(bindings);
    slot.mount(&mut gated);
    assert!(build_of(&gated).host_tools.is_none());
    assert_eq!(
        declared(&gated, &ToolVocabularySource::HostTools),
        told_names,
        "a build through its registration's gate is told the stock names too"
    );

    let mut unrestricted = build_request(Some("agent-a"), None);
    slot.mount(&mut unrestricted);
    assert!(
        build_of(&unrestricted).declared_tool_restriction.is_none(),
        "a member build that declares no restriction gets none made for it"
    );

    let mut plain = restricted(build_request(None, None));
    slot.mount(&mut plain);
    assert_eq!(
        declared(&plain, &ToolVocabularySource::HostTools),
        None,
        "a request that is not a member build is not touched"
    );
}

/// Meta's capability invariant judges the dispatchers a build supplies to
/// the factory. The tool's dispatcher is exact, so the invariant judges
/// every build with the tool as it judges it without. The build's host
/// tools are a supplied participant like the others: a dispatcher a host
/// put there that does not declare an exact catalog makes the build's
/// judgement not exact, with the tool beside it or without.
#[test]
fn the_capability_invariant_judges_a_build_with_the_tool_as_without_it() {
    use crate::capability_invariant::{
        CapabilityCatalogExactness, MemberCapabilityInvariantContext,
    };
    let slot = AskUserSlot::default();
    let judged = |request: &meerkat_core::service::CreateSessionRequest| {
        MemberCapabilityInvariantContext::from_build_options(build_of(request))
            .expect("a member build is judged")
            .catalog_exactness
    };
    for (case, external, expected) in [
        ("no external tools", None, CapabilityCatalogExactness::Exact),
        (
            "exact external tools",
            Some(Declared::of(&["probe"], true, false)),
            CapabilityCatalogExactness::Exact,
        ),
        (
            "external tools that are not exact",
            Some(Named::of(&["probe"])),
            CapabilityCatalogExactness::NonExactActualDispatcher,
        ),
        (
            "external tools that only observe bindings",
            Some(Arc::new(Receiver) as Arc<dyn meerkat_core::AgentToolDispatcher>),
            CapabilityCatalogExactness::Exact,
        ),
    ] {
        let mut request = build_request(Some("agent-a"), external);
        let without = judged(&request);
        slot.mount(&mut request);
        assert_eq!(without, expected, "{case}: without the tool");
        assert_eq!(judged(&request), expected, "{case}: with the tool");
    }

    let mut hosted = build_request(Some("agent-a"), None);
    hosted.build.as_mut().expect("build options").host_tools = Some(Named::of(&["host_probe"]));
    assert_eq!(
        judged(&hosted),
        CapabilityCatalogExactness::NonExactActualDispatcher,
        "host tools that are not exact are a supplied participant"
    );
    slot.mount(&mut hosted);
    assert_eq!(
        judged(&hosted),
        CapabilityCatalogExactness::NonExactActualDispatcher,
        "and stay one with the tool beside them"
    );
}

/// A name two parts of a build offer is offered by neither. Three surfaces
/// are composed after a build's host tools: the agent-facing mob tools, the
/// tool catalog's control tools and, on a build with a grant gate, the grant
/// request tool. None may ever name a tool as a stock tool is named
/// (`ask_user`, `alert_user`), or every member with
/// that surface would lose the stock tool to it. (What comes before the host
/// tools is the member's own configuration; `tests/member_mcp_surface.rs`
/// pins what a profile MCP server's tool of that name does.) The row pins
/// the names of the surfaces it lists: it does not see a surface that is
/// composed after the host tools from some later change.
#[test]
fn no_tool_composed_after_a_builds_host_tools_is_named_ask_user() {
    for stock in STOCK_MEMBER_TOOLS {
        assert!(
            !meerkat_mob::agent_mob_tool_names().contains(stock),
            "an agent-facing mob tool is named {stock}"
        );
        for composed_after in [
            meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME,
            meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME,
            meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL,
        ] {
            assert_ne!(composed_after, stock);
        }
    }
}

/// The pins this feature leaves as they are, named for the record: the
/// Console serves no `meta/decisions/decide`
/// (`tests/decisions_console.rs`), and every Console method is in the
/// member field table
/// (`console_private_audience_tests::every_console_method_is_in_the_member_field_table`).
/// Here: the read is no change, it needs `gating.view`, names no member,
/// and the Console's capabilities list it beside the approvals read.
#[tokio::test]
async fn the_read_is_a_gating_view_read() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-capabilities",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-capabilities", true),
    )
    .await;
    let capabilities =
        console_rpc_as(&console.app, Some(&bob()), "meta/capabilities", json!({})).await;
    let decisions_decide = console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/decide",
        json!({ "decision_id": format!("decision:{}", "0".repeat(64)) }),
    )
    .await;
    console.stop().await;

    assert!(!is_console_mutating_rpc_method(QUESTIONS));
    assert_eq!(
        console_rpc_access_requirements(QUESTIONS, &json!({})),
        console_rpc_access_requirements("meta/gating/pending", &json!({})),
    );
    assert_eq!(
        console_method_member_fields(QUESTIONS).map(<[ConsoleMemberField]>::len),
        Some(0)
    );
    let methods = capabilities["result"]["methods"]
        .as_array()
        .unwrap_or_else(|| panic!("capabilities: {capabilities}"));
    assert!(methods.contains(&json!(QUESTIONS)), "{capabilities}");
    assert!(methods.contains(&json!("meta/gating/pending")));
    assert_eq!(
        decisions_decide["error"]["code"],
        json!(-32601),
        "{decisions_decide}"
    );
}

/// The typed `data` of a decision's own refusal, as the decision methods
/// give it: the kind `decision_refused` and the refusal, itself tagged by
/// its kind.
fn refused(refusal: &str) -> Value {
    json!({ "kind": "decision_refused", "decision_refusal": { "kind": refusal } })
}

/// A decision's own refusal of an answer is typed, in the form the decision
/// methods give it (`decision_refused` with the refusal), on the Console
/// and on stdio alike: a set that ended and a set past its deadline (both
/// `not_open`: the read that finds a set past its deadline records its
/// expiry) and another digest than the set's (`subject_changed`).
#[tokio::test]
async fn a_refusal_of_the_decision_is_typed() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let now_ms = now_seconds() * 1000;
    let clock = Arc::new(RowClock(AtomicU64::new(now_ms)));
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            state_dir.path(),
        )),
        clock.clone(),
    );
    let decisions =
        decisions_in(state_dir.path(), "questions-typed", true).with_owner_for_test(owner);
    let console =
        QuestionConsole::start("questions-typed", Setup::enforced(), decisions.clone()).await;
    console.runtime.ask_user_slot().fill(
        AskUserSurface::new(decisions, console.doors.served(), "questions-typed")
            .with_clock(clock.clone()),
    );
    let ended = console.asked(ASKER, "ended").await;
    let open = console.asked(ASKER, "open").await;
    let late = ask(&console.host(ASKER), "late", 60)
        .await
        .request_id
        .expect("asked");
    let dismissal = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": ended,
                "decision": "reject",
                "presented_digest": console.digest(&ended),
            }),
        )
        .await;
    clock.0.store(now_ms + 61_000, Ordering::SeqCst);
    let another = Sha256Digest::of(b"another set").to_string();
    // A decide the set refuses records nothing: no decide event is bound
    // for a set that ended, one past its deadline, or another digest.
    let recorded_before = other_files(state_dir.path());
    let cases = [
        (
            "a set that ended",
            ended.clone(),
            console.digest(&ended),
            "not_open",
        ),
        (
            "a set past its deadline",
            late.clone(),
            console.digest(&late),
            "not_open",
        ),
        ("another digest", open.clone(), another, "subject_changed"),
    ];
    let mut answers = Vec::new();
    for (label, pending_id, digest, refusal) in cases {
        let params = json!({
            "pending_id": pending_id,
            "decision": "approve",
            "presented_digest": digest,
            "answers": [choice("q1", "a")],
        });
        let on_console = console.decide(Some(&bob()), params.clone()).await;
        let mut stdio_params = params;
        stdio_params["approver_id"] = json!("person:dana");
        let on_stdio = crate::rpc::question_set_methods::gating_decide_question_set(
            console.runtime.ask_user_slot(),
            &stdio_params,
            json!(1),
        );
        answers.push((label, refusal, on_console, on_stdio.error));
    }
    let recorded_after = other_files(state_dir.path());
    let open_phase = console.row(&open).state.phase;
    console.stop().await;

    assert!(
        recorded_before == recorded_after,
        "a decide the set refuses records nothing outside the decision store"
    );
    assert_eq!(
        dismissal["result"]["outcome"],
        json!("dismissed"),
        "{dismissal}"
    );
    // Every case is judged, and each one that is not typed is named.
    let mut untyped = Vec::new();
    for (label, refusal, on_console, on_stdio) in answers {
        if on_console["error"]["code"] != json!(-32602)
            || on_console["error"]["data"] != refused(refusal)
        {
            untyped.push(format!("{label} on the Console: {on_console}"));
        }
        let stdio = on_stdio
            .as_ref()
            .map(|error| (error.code, error.data.clone()));
        if stdio != Some((-32602, Some(refused(refusal)))) {
            untyped.push(format!("{label} on stdio: {on_stdio:?}"));
        }
    }
    assert!(
        untyped.is_empty(),
        "a decision's refusal is typed: {untyped:#?}"
    );
    assert_eq!(open_phase, DecisionPhase::Open);
}

/// A person who administers decisions and is no access admin reads nothing
/// of the question set of a member private to someone else: it is not in
/// their list, and its id reads as a decision that is not there. The set
/// of a member they may see they read, and an access admin reads both.
#[tokio::test]
async fn a_decisions_administrator_reads_no_set_of_a_member_hidden_from_them() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let setup = Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![DAVE.to_string()],
        rules: vec![
            rule(
                "carol-administers-decisions",
                CAROL,
                &[
                    crate::access::ACTION_DECISIONS_VIEW,
                    crate::access::ACTION_DECISIONS_ADMIN,
                    ACTION_AGENT_VIEW,
                ],
                &[],
            ),
            rule(
                "bob-answers",
                BOB,
                &[ACTION_GATING_VIEW, ACTION_GATING_DECIDE, ACTION_AGENT_VIEW],
                &[],
            ),
        ],
        ..crate::access::AccessControlConfig::default()
    });
    setup
        .access
        .as_ref()
        .expect("access controller")
        .record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "agent-p".to_string(),
            agent_id: None,
            role: Some("worker".to_string()),
            labels: BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person_private_owner_key(ISSUER, "oidc-sub-7"),
            )]),
        });
    let console = QuestionConsole::start(
        "questions-decisions-admin",
        setup,
        decisions_in(state_dir.path(), "questions-decisions-admin", true),
    )
    .await;
    let private_set = console.asked("agent-p", "call-1").await;
    let shared_set = console.asked(ASKER, "call-2").await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let read = |bearer: String, method: &'static str, decision_id: String| {
        let app = console.app.clone();
        async move {
            let params = if method == "meta/decisions/list" {
                json!({})
            } else {
                json!({ "decision_id": decision_id })
            };
            console_rpc_as(&app, Some(&bearer), method, params).await
        }
    };
    let carol_list = read(carol(), "meta/decisions/list", String::new()).await;
    let carol_get = read(carol(), "meta/decisions/get", private_set.clone()).await;
    let carol_rendering = read(carol(), "meta/decisions/rendering", private_set.clone()).await;
    let carol_unknown = read(carol(), "meta/decisions/get", unknown.clone()).await;
    let carol_shared = read(carol(), "meta/decisions/get", shared_set.clone()).await;
    let dave_list = read(dave.clone(), "meta/decisions/list", String::new()).await;
    let dave_get = read(dave, "meta/decisions/get", private_set.clone()).await;
    // The owner still reads and answers its member's set on the gating route.
    let owner_listed = console.listed(Some(&bob())).await;
    console.stop().await;

    let carol_list = carol_list.to_string();
    assert!(
        carol_list.contains(&shared_set),
        "a set of a member they may see is listed: {carol_list}"
    );
    // Every read is judged, and each one that shows the set is named.
    let mut shown = Vec::new();
    if carol_list.contains(&private_set) {
        shown.push(format!(
            "the set of a member private to someone else is not listed: {carol_list}"
        ));
    }
    if refusal_shape(&carol_get, &private_set) != refusal_shape(&carol_unknown, &unknown) {
        shown.push(format!(
            "it reads as a decision that is not there: {carol_get}"
        ));
    }
    if refusal_shape(&carol_rendering, &private_set) != refusal_shape(&carol_unknown, &unknown) {
        shown.push(format!(
            "its rendering reads as one that is not there: {carol_rendering}"
        ));
    }
    assert!(shown.is_empty(), "nothing of the set is read: {shown:#?}");
    assert!(carol_shared["error"].is_null(), "{carol_shared}");
    assert!(carol_shared.to_string().contains(&shared_set));
    let dave_list = dave_list.to_string();
    assert!(dave_list.contains(&private_set), "{dave_list}");
    assert!(dave_get["error"].is_null(), "{dave_get}");
    assert!(dave_get.to_string().contains(&private_set));
    assert!(owner_listed.contains(&private_set), "{owner_listed:?}");
}

/// A caller the read does not list a set to cannot decide it either: the
/// decide checks the asking member by the read's own rule. Here the Console
/// does not know the asking member (it may have been private to someone),
/// so a person who is no access admin is neither listed the set nor may
/// answer it by its id; an access admin is listed it and answers it.
#[tokio::test]
async fn a_caller_the_read_hides_a_set_from_cannot_decide_it() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let setup = Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![DAVE.to_string()],
        rules: vec![rule(
            "bob-answers",
            BOB,
            &[ACTION_GATING_VIEW, ACTION_GATING_DECIDE, ACTION_AGENT_VIEW],
            &[],
        )],
        ..crate::access::AccessControlConfig::default()
    });
    let console = QuestionConsole::start(
        "questions-unknown-member",
        setup,
        decisions_in(state_dir.path(), "questions-unknown-member", true),
    )
    .await;
    // A member the Console's access cache does not know.
    let pending_id = console.asked("agent-u", "call-1").await;
    let listed = console.listed(Some(&bob())).await;
    let decided = console.answer(Some(&bob()), &pending_id).await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let decided_unknown = console.answer(Some(&bob()), &unknown).await;
    let phase = console.row(&pending_id).state.phase;
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let admin_listed = console.listed(Some(&dave)).await;
    let admin_decided = console.answer(Some(&dave), &pending_id).await;
    console.stop().await;

    assert_eq!(
        listed,
        Vec::<String>::new(),
        "the read lists no set of a member the Console does not know"
    );
    assert_eq!(
        refusal_shape(&decided, &pending_id),
        refusal_shape(&decided_unknown, &unknown),
        "a caller the read hides the set from cannot decide it: {decided}"
    );
    assert!(!decided_unknown["error"].is_null(), "{decided_unknown}");
    assert_eq!(phase, DecisionPhase::Open);
    assert_eq!(admin_listed, vec![pending_id]);
    assert_eq!(
        admin_decided["result"]["outcome"],
        json!("answered"),
        "{admin_decided}"
    );
}

/// A person who administers decisions and is no access admin cannot
/// withdraw the question set of a member private to someone else: its id is
/// answered as an id that names no decision, and the set stays open. They
/// withdraw the set of a member they may see; the member's owner and an
/// access admin, who administer decisions too, withdraw the member's sets.
#[tokio::test]
async fn a_decisions_administrator_cannot_withdraw_a_set_of_a_member_hidden_from_them() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let administers = [
        crate::access::ACTION_DECISIONS_VIEW,
        crate::access::ACTION_DECISIONS_ADMIN,
        ACTION_AGENT_VIEW,
    ];
    let setup = Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![DAVE.to_string()],
        rules: vec![
            rule("carol-administers-decisions", CAROL, &administers, &[]),
            rule("bob-administers-decisions", BOB, &administers, &[]),
        ],
        ..crate::access::AccessControlConfig::default()
    });
    setup
        .access
        .as_ref()
        .expect("access controller")
        .record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "agent-p".to_string(),
            agent_id: None,
            role: Some("worker".to_string()),
            labels: BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person_private_owner_key(ISSUER, "oidc-sub-7"),
            )]),
        });
    let console = QuestionConsole::start(
        "questions-decisions-withdraw",
        setup,
        decisions_in(state_dir.path(), "questions-decisions-withdraw", true),
    )
    .await;
    let private_set = console.asked("agent-p", "call-1").await;
    let second_private_set = console.asked("agent-p", "call-2").await;
    let shared_set = console.asked(ASKER, "call-3").await;
    let unknown = format!("decision:{}", "0".repeat(64));
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let withdraw = |bearer: String, decision_id: String| {
        let app = console.app.clone();
        async move {
            console_rpc_as(
                &app,
                Some(&bearer),
                "meta/decisions/withdraw",
                json!({ "decision_id": decision_id }),
            )
            .await
        }
    };
    let carol_hidden = withdraw(carol(), private_set.clone()).await;
    let carol_unknown = withdraw(carol(), unknown.clone()).await;
    let phase_after_carol = console.row(&private_set).state.phase;
    let carol_shared = withdraw(carol(), shared_set.clone()).await;
    let owner_withdraws = withdraw(bob(), private_set.clone()).await;
    let admin_withdraws = withdraw(dave, second_private_set.clone()).await;
    let phases = [
        console.row(&shared_set).state.phase,
        console.row(&private_set).state.phase,
        console.row(&second_private_set).state.phase,
    ];
    console.stop().await;

    assert_eq!(
        refusal_shape(&carol_hidden, &private_set),
        refusal_shape(&carol_unknown, &unknown),
        "a hidden set is not there to withdraw: {carol_hidden}"
    );
    assert!(!carol_unknown["error"].is_null(), "{carol_unknown}");
    assert_eq!(
        phase_after_carol,
        DecisionPhase::Open,
        "the hidden set stays open"
    );
    assert!(carol_shared["error"].is_null(), "{carol_shared}");
    assert!(owner_withdraws["error"].is_null(), "{owner_withdraws}");
    assert!(admin_withdraws["error"].is_null(), "{admin_withdraws}");
    assert_eq!(phases, [DecisionPhase::Withdrawn; 3]);
}

/// The withdraw's look at what its caller may see records nothing: an
/// administrator's withdraw of a set past its deadline is still answered by
/// the touch that records the expiry (`expired`), as a withdraw was before
/// it looked.
#[tokio::test]
async fn a_withdraw_past_the_deadline_still_answers_the_expiry_it_records() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let now_ms = now_seconds() * 1000;
    let clock = Arc::new(RowClock(AtomicU64::new(now_ms)));
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            state_dir.path(),
        )),
        clock.clone(),
    );
    let decisions =
        decisions_in(state_dir.path(), "questions-late-withdraw", true).with_owner_for_test(owner);
    let console = QuestionConsole::start(
        "questions-late-withdraw",
        Setup::enforced().access(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![BOB.to_string()],
            ..crate::access::AccessControlConfig::default()
        }),
        decisions.clone(),
    )
    .await;
    console.runtime.ask_user_slot().fill(
        AskUserSurface::new(decisions, console.doors.served(), "questions-late-withdraw")
            .with_clock(clock.clone()),
    );
    let late = ask(&console.host(ASKER), "late", 60)
        .await
        .request_id
        .expect("asked");
    clock.0.store(now_ms + 61_000, Ordering::SeqCst);
    let withdrawal = console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/withdraw",
        json!({ "decision_id": late }),
    )
    .await;
    let phase = console.row(&late).state.phase;
    console.stop().await;

    assert_eq!(
        withdrawal["error"]["data"],
        refused("expired"),
        "a withdraw past the deadline answers the expiry it records: {withdrawal}"
    );
    assert_eq!(phase, DecisionPhase::Expired);
}

/// One reader's walk over `meta/decisions/list` under `filter`, a row a
/// page: every page read.
async fn decision_pages(console: &QuestionConsole, bearer: &str, filter: &Value) -> Vec<Value> {
    let mut pages = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..8 {
        let mut params = filter.clone();
        params["limit"] = json!(1);
        if let Some(after) = &after {
            params["after"] = json!(after);
        }
        let page = console_rpc_as(&console.app, Some(bearer), "meta/decisions/list", params).await;
        after = page["result"]["next_after"].as_str().map(str::to_string);
        pages.push(page);
        if after.is_none() {
            break;
        }
    }
    pages
}

/// What a walk tells of the sets `hidden`: those its pages name anywhere,
/// and how many of its pages carry a cursor and no row.
fn told_of(pages: &[Value], hidden: &[String]) -> (Vec<String>, usize) {
    let read = serde_json::to_string(pages).expect("pages");
    let named = hidden
        .iter()
        .filter(|set| read.contains(set.as_str()))
        .cloned()
        .collect();
    let rows = |page: &Value, field: &str| page["result"][field].as_array().map_or(0, Vec::len);
    let empty_with_cursor = pages
        .iter()
        .filter(|page| {
            rows(page, "decisions") + rows(page, "statuses") == 0
                && page["result"]["next_after"].is_string()
        })
        .count();
    (named, empty_with_cursor)
}

/// The decision list pages over what its reader may see: read a row a page,
/// by kind or by the asking member, it names no question set of a member
/// hidden from the reader, in a row or in a cursor, and gives no page that
/// carries a cursor and no row. So for a person who administers decisions,
/// and for one who holds the approver id of question sets; an access admin
/// reads every set.
#[tokio::test]
async fn the_decision_list_pages_tell_nothing_of_a_set_hidden_from_their_reader() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let config: crate::access::AccessControlConfig = serde_json::from_value(json!({
        "enabled": true,
        "admins": [DAVE],
        "rules": [
            {
                "id": "carol-administers-decisions",
                "subjects": [CAROL],
                "actions": [
                    crate::access::ACTION_DECISIONS_VIEW,
                    crate::access::ACTION_DECISIONS_ADMIN,
                    ACTION_AGENT_VIEW,
                ],
            },
            {
                "id": "bob-reads-decisions",
                "subjects": [BOB],
                "actions": [crate::access::ACTION_DECISIONS_VIEW, ACTION_AGENT_VIEW],
            },
        ],
        "approvers": { "ask_user": { "subjects": [BOB] } },
    }))
    .expect("access configuration");
    let setup = Setup::enforced().access(config);
    setup
        .access
        .as_ref()
        .expect("access controller")
        .record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "agent-p".to_string(),
            agent_id: None,
            role: Some("worker".to_string()),
            labels: BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person_private_owner_key(ISSUER, "oidc-sub-someone-else"),
            )]),
        });
    let console = QuestionConsole::start(
        "questions-decision-pages",
        setup,
        decisions_in(state_dir.path(), "questions-decision-pages", true),
    )
    .await;
    let hidden = [
        console.asked("agent-p", "call-1").await,
        console.asked("agent-p", "call-2").await,
    ];
    let shared_set = console.asked(ASKER, "call-3").await;
    let by_kind = json!({ "kind": ASK_USER_QUESTIONS_KIND });
    let by_hidden_asker =
        json!({ "requester": console.row(&hidden[0]).descriptor.requester.as_str() });
    let mut told = Vec::new();
    for (reader, bearer) in [
        ("a person who administers decisions", carol()),
        ("a holder of the approver id", bob()),
    ] {
        for (walk, filter) in [
            ("by kind", &by_kind),
            ("by the hidden asker", &by_hidden_asker),
        ] {
            let pages = decision_pages(&console, &bearer, filter).await;
            let (named, empty_with_cursor) = told_of(&pages, &hidden);
            if !named.is_empty() || empty_with_cursor != 0 {
                told.push(format!(
                    "{reader}, {walk}: names {named:?}; {empty_with_cursor} pages with a \
                     cursor and no row"
                ));
            }
            let read = serde_json::to_string(&pages).expect("pages");
            if walk == "by kind" && !read.contains(&shared_set) {
                told.push(format!(
                    "{reader}, {walk}: the set they may see is not read: {read}"
                ));
            }
        }
    }
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let admin_pages = decision_pages(&console, &dave, &by_kind).await;
    console.stop().await;

    assert!(
        told.is_empty(),
        "the pages tell nothing of a hidden set: {told:#?}"
    );
    let (admin_named, admin_empty) = told_of(&admin_pages, &hidden);
    assert_eq!(admin_named, hidden, "an access admin reads every set");
    assert_eq!(admin_empty, 0, "{admin_pages:?}");
    assert_eq!(admin_pages.len(), 3, "{admin_pages:?}");
}

/// A question set whose body this version cannot read has no asker to
/// judge. It is shown where nobody is kept apart from other people (an
/// access admin reads it) and to nobody who is: a person who administers
/// decisions reads it as a decision that is not there. No read lists it as
/// a set to answer.
#[tokio::test]
async fn a_set_with_a_body_that_cannot_be_read_is_shown_only_where_nobody_is_kept_apart() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let setup = Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![DAVE.to_string()],
        rules: vec![rule(
            "carol-administers-decisions",
            CAROL,
            &[
                crate::access::ACTION_DECISIONS_VIEW,
                crate::access::ACTION_DECISIONS_ADMIN,
                ACTION_AGENT_VIEW,
                ACTION_GATING_VIEW,
            ],
            &[],
        )],
        ..crate::access::AccessControlConfig::default()
    });
    let console = QuestionConsole::start(
        "questions-unread-body",
        setup,
        decisions_in(state_dir.path(), "questions-unread-body", true),
    )
    .await;
    let odd = held_of_kind(&console.decisions, ASK_USER_QUESTIONS_KIND)
        .decision_id
        .to_string();
    let unknown = format!("decision:{}", "0".repeat(64));
    let dave = token(
        json!({ "sub": "oidc-sub-dave", "email": DAVE, "provider": "google_oauth" }),
        Some(now_seconds() + 3600),
    );
    let read = |bearer: String, method: &'static str, decision_id: String| {
        let app = console.app.clone();
        async move {
            let params = if method == "meta/decisions/list" {
                json!({})
            } else {
                json!({ "decision_id": decision_id })
            };
            console_rpc_as(&app, Some(&bearer), method, params).await
        }
    };
    let carol_list = read(carol(), "meta/decisions/list", String::new()).await;
    let carol_get = read(carol(), "meta/decisions/get", odd.clone()).await;
    let carol_unknown = read(carol(), "meta/decisions/get", unknown.clone()).await;
    let dave_list = read(dave.clone(), "meta/decisions/list", String::new()).await;
    let dave_get = read(dave.clone(), "meta/decisions/get", odd.clone()).await;
    let to_answer = console.listed(Some(&dave)).await;
    console.stop().await;

    assert!(
        !carol_list.to_string().contains(&odd),
        "a person kept apart is not listed it: {carol_list}"
    );
    assert_eq!(
        refusal_shape(&carol_get, &odd),
        refusal_shape(&carol_unknown, &unknown),
        "to a person kept apart it is a decision that is not there: {carol_get}"
    );
    assert!(
        dave_list.to_string().contains(&odd),
        "an access admin is listed it: {dave_list}"
    );
    assert!(
        dave_get["error"].is_null(),
        "an access admin reads it: {dave_get}"
    );
    assert_eq!(to_answer, Vec::<String>::new(), "it is no set to answer");
}

/// The notices of ended sets, as the runtime sends them: one that cannot
/// be sent now (no identity runtime is installed) is asked again at a later
/// pass, and one whose asker is no agent name ends failed for good.
#[tokio::test]
async fn a_notice_that_cannot_be_sent_now_is_asked_again_and_one_for_no_agent_ends() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-notices",
        Setup::enforced(),
        decisions_in(state_dir.path(), "questions-notices", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let dismissal = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": pending_id,
                "decision": "reject",
                "presented_digest": console.digest(&pending_id),
            }),
        )
        .await;
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the asker is told", || told.all().len() == 1).await;
    let notice = told.all().remove(0);
    driver.shutdown().await;
    let notices = crate::ask_user::MemberKeyedNotices::new(console.runtime.clone());
    let asked_again = notices.deliver(&notice).await;
    let mut for_no_agent = notice.clone();
    for_no_agent.asker = "not an agent name".to_string();
    let ended = notices.deliver(&for_no_agent).await;
    console.stop().await;

    assert_eq!(
        dismissal["result"]["outcome"],
        json!("dismissed"),
        "{dismissal}"
    );
    assert!(
        asked_again.is_none(),
        "a notice that cannot be sent now is asked again: {asked_again:?}"
    );
    assert!(
        matches!(
            ended,
            Some(meerkat_core::approval::ApprovalConsentDeliveryState::Failed { .. })
        ),
        "a notice for no agent ends failed: {ended:?}"
    );
}

/// A set its reader may not see, lying between two it may see, hides
/// neither: the list, read a row a page, gives both, names the hidden one
/// nowhere, and gives no page with a cursor and no row. Three members ask;
/// the member whose set has the middle id is then made private to someone
/// else, so the order is certain.
#[tokio::test]
async fn a_hidden_set_between_two_its_reader_may_see_hides_neither() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let setup = Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![DAVE.to_string()],
        rules: vec![rule(
            "carol-administers-decisions",
            CAROL,
            &[
                crate::access::ACTION_DECISIONS_VIEW,
                crate::access::ACTION_DECISIONS_ADMIN,
                ACTION_AGENT_VIEW,
            ],
            &[],
        )],
        ..crate::access::AccessControlConfig::default()
    });
    let access = setup.access.clone().expect("access controller");
    let members = [ASKER, OTHER, "agent-c"];
    let attributes = |member: &str, private: bool| crate::access::AgentResourceAttributes {
        identity: member.to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: if private {
            BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person_private_owner_key(ISSUER, "oidc-sub-someone-else"),
            )])
        } else {
            BTreeMap::new()
        },
    };
    access.record_agent_attributes(attributes("agent-c", false));
    let console = QuestionConsole::start(
        "questions-hidden-between",
        setup,
        decisions_in(state_dir.path(), "questions-hidden-between", true),
    )
    .await;
    let mut sets = Vec::new();
    for member in members {
        sets.push((console.asked(member, "call-1").await, member));
    }
    sets.sort();
    let (hidden, hidden_member) = sets[1].clone();
    access.record_agent_attributes(attributes(hidden_member, true));
    let pages = decision_pages(
        &console,
        &carol(),
        &json!({ "kind": ASK_USER_QUESTIONS_KIND }),
    )
    .await;
    console.stop().await;

    let read = serde_json::to_string(&pages).expect("pages");
    assert!(
        read.contains(&sets[0].0) && read.contains(&sets[2].0),
        "both sets the reader may see are read: {read}"
    );
    let (named, empty_with_cursor) = told_of(&pages, &[hidden]);
    assert_eq!(
        named,
        Vec::<String>::new(),
        "the set between them is named nowhere"
    );
    assert_eq!(empty_with_cursor, 0, "{read}");
}

/// A host serves any number of mobs with one question surface, built for
/// its launch mob, and every member build of the host asks through the
/// launch's one slot. The host a member build is given is of the mob the
/// build's own binding names: a member of another mob the host serves is
/// answered that no person can be asked, at once (an answer could not be
/// routed back to a member of that mob), no question set is held, under
/// that member's name or any other, and no decision store is written. A
/// member of the launch mob with the same name, asked beside it, is asked,
/// and the one set held is its own. The mount of a member build makes its
/// host in that one place.
#[tokio::test]
async fn a_member_of_another_served_mob_is_answered_that_no_person_can_be_asked() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let launch = "questions-launch-mob";
    let second = "questions-second-mob";
    let served = ConsoleScheduleDoorSlot::default();
    served.install(Arc::new(NoSends {
        a_person_decides: true,
    }));
    let decisions = decisions_in(state_dir.path(), launch, true);
    // The launch's one slot, filled as the runtime fills it: with the
    // surface of the launch mob.
    let slot = AskUserSlot::default();
    slot.fill(AskUserSurface::new(
        decisions.clone(),
        served.served(),
        launch,
    ));
    let bound_to = |mob_id: &str| meerkat_core::MobMemberBinding {
        mob_id: mob_id.to_string(),
        role: "worker".to_string(),
        member: ASKER.to_string(),
    };
    let of_the_second_mob = slot.member_host(&bound_to(second));
    let of_the_launch_mob = slot.member_host(&bound_to(launch));

    let answered_the_second_mob = try_ask(&of_the_second_mob, "call-1", 3600).await;
    let held_after_the_second_mob = crate::ask_user::open_question_sets(&decisions)
        .expect("read")
        .len();
    let stored_after_the_second_mob = state_dir.path().join(DECISIONS_FILE).exists();
    let answered_the_launch_mob = ask(&of_the_launch_mob, "call-1", 3600).await;
    let held = crate::ask_user::open_question_sets(&decisions).expect("read");

    assert_eq!(
        answered_the_second_mob,
        Ok(AskUserResult::no_human_surface()),
        "a member of another served mob is answered that no person can be asked"
    );
    assert_eq!(
        held_after_the_second_mob, 0,
        "no question set is held for the member of the second mob"
    );
    assert!(
        !stored_after_the_second_mob,
        "the call of the member of the second mob writes no decision store"
    );
    assert_eq!(
        answered_the_launch_mob.outcome,
        AskUserOutcome::Asked,
        "the member of the launch mob is asked: {answered_the_launch_mob:?}"
    );
    assert_eq!(held.len(), 1, "one set is held: the launch mob's member's");
    assert_eq!(held[0].asker(), ASKER);

    // The mount of a member build asks for that host, and no other place
    // makes one.
    let source = include_str!("ask_user.rs");
    assert_eq!(
        source
            .matches("let host = self.member_host(binding);")
            .count(),
        1,
        "the mount gives the tool the host of the build's own binding"
    );
    assert_eq!(
        source.matches("MemberAskUserHost::new(").count(),
        1,
        "a member's host is made in one place"
    );
}

/// The words the Console ends the rendering of an open question set with,
/// for a page that cannot answer the set.
const CLOSING_NOTE: &str = "Answer these questions in the Console, in the agent's chat or under Approvals. If this page offers no way to answer them, it runs an earlier Console: reload the page, or, in an application that builds the Console in, update its Console.";

/// What the Console adds to the held rendering: a blank line and the note.
fn closing_suffix() -> String {
    format!("\n\n{CLOSING_NOTE}")
}

/// A Console whose access control is enforced with BOB as its
/// administrator: BOB reads every decision whole, answers sets and
/// withdraws.
fn administered_by_bob() -> Setup {
    Setup::enforced().access(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![BOB.to_string()],
        ..crate::access::AccessControlConfig::default()
    })
}

/// BOB's read of `meta/decisions/rendering` for `decision_id`.
async fn rendering_read(
    console: &QuestionConsole,
    decision_id: &str,
    max_part_bytes: Option<u32>,
) -> Value {
    let mut params = json!({ "decision_id": decision_id });
    if let Some(bytes) = max_part_bytes {
        params["max_part_bytes"] = json!(bytes);
    }
    console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/rendering",
        params,
    )
    .await
}

/// The Console's rendering of an open question set ends with the closing
/// note, and the answer names what was added in `rendering_suffix`, the
/// blank line included. Everything else of the answer is the held
/// rendering's: its digest, its renderer and its parts, for every part
/// size, are what the same set answers once it has ended.
#[tokio::test]
async fn the_console_ends_an_open_sets_rendering_with_a_closing_note_it_names() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-closing-note",
        administered_by_bob(),
        decisions_in(state_dir.path(), "questions-closing-note", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let held = console.row(&pending_id);
    let open = rendering_read(&console, &pending_id, None).await;
    let open_in_parts = rendering_read(&console, &pending_id, Some(16)).await;
    let answered = console.answer(Some(&bob()), &pending_id).await;
    let ended = rendering_read(&console, &pending_id, None).await;
    let ended_in_parts = rendering_read(&console, &pending_id, Some(16)).await;
    console.stop().await;

    let text = held.descriptor.rendering.as_str();
    let suffix = closing_suffix();
    assert_eq!(
        answered["result"]["outcome"],
        json!("answered"),
        "{answered}"
    );
    for (open, ended) in [(&open, &ended), (&open_in_parts, &ended_in_parts)] {
        assert!(open["error"].is_null(), "{open}");
        assert!(ended["error"].is_null(), "{ended}");
        // The ended set is read as it is held.
        assert_eq!(ended["result"]["rendering"], json!(text), "{ended}");
        assert!(ended["result"].get("rendering_suffix").is_none(), "{ended}");
        assert!(
            ended["result"]["parts"]
                .as_array()
                .is_some_and(|parts| !parts.is_empty()),
            "{ended}"
        );
        // The open set's answer is that one with the note at the end of the
        // text and named beside it.
        let mut expected = ended["result"].clone();
        expected["rendering"] = json!(format!("{text}{suffix}"));
        expected["rendering_suffix"] = json!(suffix);
        assert_eq!(open["result"], expected, "{open}");
        assert_eq!(
            open["result"]["subject_digest"],
            json!(held.descriptor.subject_digest.to_string()),
            "{open}"
        );
    }
}

/// Only an open question set gets the closing note. A set that was
/// answered, dismissed or withdrawn, a set past its deadline, and an open
/// decision of another kind are rendered as they are held, with no
/// `rendering_suffix`.
#[tokio::test]
async fn an_ended_set_and_a_decision_of_another_kind_are_rendered_as_they_are_held() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let now_ms = now_seconds() * 1000;
    let clock = Arc::new(RowClock(AtomicU64::new(now_ms)));
    let owner = DurableDecisionService::with_clock(
        Arc::new(meerkat_store::SqliteDecisionStore::in_store_path(
            state_dir.path(),
        )),
        clock.clone(),
    );
    let decisions = decisions_in(state_dir.path(), "questions-ended-rendering", true)
        .with_owner_for_test(owner);
    let console = QuestionConsole::start(
        "questions-ended-rendering",
        administered_by_bob(),
        decisions.clone(),
    )
    .await;
    console.runtime.ask_user_slot().fill(
        AskUserSurface::new(
            decisions,
            console.doors.served(),
            "questions-ended-rendering",
        )
        .with_clock(clock.clone()),
    );
    let answered = console.asked(ASKER, "answered").await;
    let dismissed = console.asked(ASKER, "dismissed").await;
    let withdrawn = console.asked(ASKER, "withdrawn").await;
    let late = ask(&console.host(ASKER), "late", 60)
        .await
        .request_id
        .expect("asked");
    let other = held_of_kind(&console.decisions, "release")
        .decision_id
        .to_string();
    let answer = console.answer(Some(&bob()), &answered).await;
    let dismissal = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": dismissed,
                "decision": "reject",
                "presented_digest": console.digest(&dismissed),
            }),
        )
        .await;
    let withdrawal = console_rpc_as(
        &console.app,
        Some(&bob()),
        "meta/decisions/withdraw",
        json!({ "decision_id": withdrawn }),
    )
    .await;
    clock.0.store(now_ms + 61_000, Ordering::SeqCst);
    let mut reads = Vec::new();
    for (what, decision_id) in [
        ("answered", &answered),
        ("dismissed", &dismissed),
        ("withdrawn", &withdrawn),
        ("past its deadline", &late),
        ("another kind", &other),
    ] {
        let read = rendering_read(&console, decision_id, None).await;
        reads.push((what, console.row(decision_id), read));
    }
    console.stop().await;

    assert_eq!(answer["result"]["outcome"], json!("answered"), "{answer}");
    assert_eq!(
        dismissal["result"]["outcome"],
        json!("dismissed"),
        "{dismissal}"
    );
    assert!(withdrawal["error"].is_null(), "{withdrawal}");
    for (what, row, read) in reads {
        if what == "another kind" {
            assert_eq!(row.state.phase, DecisionPhase::Open, "{what}");
        } else {
            assert_eq!(
                row.descriptor.kind.as_str(),
                ASK_USER_QUESTIONS_KIND,
                "{what}"
            );
            assert_ne!(row.state.phase, DecisionPhase::Open, "{what}");
        }
        assert!(read["error"].is_null(), "{what}: {read}");
        assert_eq!(
            read["result"]["rendering"],
            json!(row.descriptor.rendering.as_str()),
            "{what}: {read}"
        );
        assert!(
            read["result"].get("rendering_suffix").is_none(),
            "{what}: {read}"
        );
        assert!(
            !read.to_string().contains("earlier Console"),
            "{what}: {read}"
        );
    }
}

/// A read of the rendering changes nothing of the held decision, and the
/// digest it answers is the one a decide compares: the set is answered on
/// it afterwards.
#[tokio::test]
async fn a_set_is_answered_on_its_held_digest_after_its_rendering_was_read() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "questions-read-then-answer",
        administered_by_bob(),
        decisions_in(state_dir.path(), "questions-read-then-answer", true),
    )
    .await;
    let pending_id = console.asked(ASKER, "call-1").await;
    let before = console.row(&pending_id);
    let read = rendering_read(&console, &pending_id, Some(16)).await;
    let after = console.row(&pending_id);
    let decided = console
        .decide(
            Some(&bob()),
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "presented_digest": read["result"]["subject_digest"],
                "answers": [choice("q1", "a")],
            }),
        )
        .await;
    let row = console.row(&pending_id);
    console.stop().await;

    assert!(read["error"].is_null(), "{read}");
    assert_eq!(after, before, "the read changes nothing of the decision");
    assert_eq!(
        read["result"]["subject_digest"],
        json!(before.descriptor.subject_digest.to_string()),
        "{read}"
    );
    assert_eq!(decided["result"]["outcome"], json!("answered"), "{decided}");
    assert_eq!(row.descriptor, before.descriptor);
}

/// A stdio connection that writes its notices nowhere.
struct NoNotices;

#[async_trait::async_trait]
impl crate::durable_decisions::DecisionNoticeSink for NoNotices {
    async fn deliver(&self, _line: String) -> bool {
        true
    }
}

/// The stdio host reads the rendering of an open question set as it is
/// held: the answer has the members it always had, the held text, and no
/// closing note.
#[tokio::test]
async fn the_stdio_host_reads_an_open_sets_rendering_as_it_is_held() {
    let state_dir = tempfile::tempdir().expect("state directory");
    let definition = meerkat_mob::MobDefinition::from_toml(
        "[mob]\nid = \"questions-stdio-rendering\"\n\n[profiles.lead]\nmodel = \"gpt-5.5\"\n",
    )
    .expect("definition");
    let runtime = Box::pin(
        crate::UnifiedRuntime::builder()
            .definition(definition)
            .persistent_state(state_dir.path())
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .expect("persistent runtime");
    let requester = DecisionPrincipalKey::of(
        &PrincipalRef::in_domain(
            PrincipalKind::SharedAgent,
            ASKER,
            TrustDomainId::new("example.org").expect("domain"),
        )
        .expect("principal"),
    )
    .expect("key");
    let available = runtime.durable_decisions().is_available();
    let held = meerkat_runtime::ask_user::hold_ask_user(
        runtime.durable_decisions().owner(),
        now_seconds() * 1000,
        meerkat_runtime::ask_user::AskUserHold {
            asker: ASKER.to_string(),
            requester,
            questions: question_set(),
            timeout: Duration::from_hours(1),
            run_id: RunId::new(),
            call_id: "call-1".to_string(),
        },
    )
    .expect("the set is held");
    let connection = crate::durable_decisions::StdioDecisionConnection::new(
        runtime.durable_decisions().realm(),
        Arc::new(NoNotices),
    );
    let decision_id = held.decision_id.to_string();
    let mut answers = Vec::new();
    for params in [
        json!({ "decision_id": decision_id }),
        json!({ "decision_id": decision_id, "max_part_bytes": 16 }),
    ] {
        let line = json!({
            "jsonrpc": "2.0",
            "id": "stdio",
            "method": "meta/decisions/rendering",
            "params": params,
        })
        .to_string();
        let answer = connection
            .handle_line(&runtime, &line)
            .await
            .expect("a decision method answers");
        answers.push(serde_json::from_str::<Value>(&answer).expect("answer JSON"));
    }
    let _report = runtime.shutdown().await;

    assert!(available, "the runtime keeps durable decisions");
    assert_eq!(held.state.phase, DecisionPhase::Open);
    assert_eq!(held.descriptor.kind.as_str(), ASK_USER_QUESTIONS_KIND);
    for (answer, max_part_bytes) in answers.iter().zip([None, Some(16)]) {
        let parts = answer["result"]["parts"].clone();
        assert!(
            parts.as_array().is_some_and(|parts| !parts.is_empty()),
            "{answer}"
        );
        let mut result = json!({
            "decision_id": decision_id,
            "rendering": held.descriptor.rendering.as_str(),
            "renderer": held.descriptor.renderer.to_string(),
            "subject_digest": held.descriptor.subject_digest.to_string(),
            "parts": parts,
        });
        if let Some(bytes) = max_part_bytes {
            result["max_part_bytes"] = json!(bytes);
        }
        assert_eq!(
            *answer,
            json!({ "jsonrpc": "2.0", "id": "stdio", "result": result }),
            "{answer}"
        );
        assert!(!answer.to_string().contains("earlier Console"), "{answer}");
    }
}

/// Delegation uses the same durable owner, displayed subject and audience
/// as the Console. It cannot turn a guessed id into an oracle for a hidden
/// question, or replay reviewed evidence against a different decision.
#[tokio::test]
async fn scoped_mcp_answers_and_acknowledges_only_visible_reviewed_subjects() {
    use super::mcp_door::test_client::{create_personal, tool_answer};
    let dir = tempfile::tempdir().expect("state directory");
    let console = QuestionConsole::start(
        "mcp-questions",
        Setup::enforced().access(carol_sees_other_only()),
        decisions_in(dir.path(), "mcp-questions", true),
    )
    .await;
    let ask = console.asked(ASKER, "mcp-ask").await;
    let other = console.asked(OTHER, "mcp-other").await;
    let alert = raise_alert(&console, ASKER, "mcp-alert");
    let scopes = ["approvals_read", "approvals_decide"];
    let bob = create_personal(&console.app, &bob(), &scopes, json!({"kind":"never"})).await;
    let carol = create_personal(
        &console.app,
        &carol(),
        &scopes,
        json!({"kind":"duration","seconds":300}),
    )
    .await;
    let bearer = bob["token"].as_str();
    let limited = carol["token"].as_str();

    let listed = tool_answer(&console.app, limited, "meta_list_questions", json!({}))
        .await
        .expect("filtered questions");
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["question_sets"][0]["pending_id"], other);
    let alerts = tool_answer(&console.app, limited, "meta_list_alerts", json!({}))
        .await
        .expect("filtered alerts");
    assert_eq!(alerts["total"], 0);
    let decided = "meta_decide_approval";
    let answers = json!([text("q1", "Wednesday"), choice("q2", "x")]);
    let mut answer = json!({
        "pending_id":ask, "decision":"approve", "answers":answers,
        "presented_digest":alert.descriptor.subject_digest.to_string()
    });
    let hidden = tool_answer(&console.app, limited, decided, answer.clone())
        .await
        .expect_err("hidden asker");
    let mut unknown = answer.clone();
    unknown["pending_id"] = json!(format!("decision:{}", "0".repeat(64)));
    let absent = tool_answer(&console.app, limited, decided, unknown)
        .await
        .expect_err("absent asker");
    assert_eq!(hidden, absent);

    let listed = tool_answer(&console.app, bearer, "meta_list_questions", json!({}))
        .await
        .expect("questions");
    let viewed = listed["question_sets"]
        .as_array()
        .expect("questions")
        .iter()
        .find(|set| set["pending_id"] == ask)
        .expect("specific set");
    assert!(
        tool_answer(&console.app, bearer, decided, answer.clone())
            .await
            .is_err()
    );
    answer["presented_digest"] = viewed["subject_digest"].clone();
    let result = tool_answer(&console.app, bearer, decided, answer.clone())
        .await
        .expect("reviewed questions");
    assert_eq!(result["outcome"], "answered");
    assert!(
        tool_answer(&console.app, bearer, decided, answer)
            .await
            .is_err()
    );
    // The MCP call records the answer. This Console starts its executor
    // explicitly to deliver the reviewed answers to the asking member.
    assert_eq!(console.row(&ask).state.phase, DecisionPhase::Approved);
    let told = Arc::new(Told::default());
    let driver = console.drive(&told);
    until("the reviewed answer has a delivery receipt", || {
        console.row(&ask).notice_receipt.is_some()
    })
    .await;
    driver.shutdown().await;
    assert_eq!(console.row(&ask).state.phase, DecisionPhase::Executed);
    let notices = told.all();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].decision_id.as_str(), ask);
    assert_eq!(notices[0].asker, ASKER);
    assert_eq!(notices[0].result.outcome, AskUserOutcome::Answered);
    assert_eq!(
        serde_json::to_value(&notices[0].result.answers).unwrap(),
        answers
    );

    let dismissed = tool_answer(
        &console.app,
        limited,
        decided,
        json!({
            "pending_id":other,"decision":"reject","presented_digest":console.digest(&other)
        }),
    )
    .await
    .expect("dismiss question");
    assert_eq!(dismissed["outcome"], "dismissed");

    let alerts = tool_answer(&console.app, bearer, "meta_list_alerts", json!({}))
        .await
        .expect("visible alert");
    let mut ack = acknowledgement(&alert);
    assert_eq!(
        alerts["alerts"][0]["subject_digest"],
        ack["presented_digest"]
    );
    ack["decision"] = json!("reject");
    assert!(
        tool_answer(&console.app, bearer, decided, ack.clone())
            .await
            .is_err()
    );
    ack["decision"] = json!("approve");
    ack["presented_digest"] = viewed["subject_digest"].clone();
    assert!(
        tool_answer(&console.app, bearer, decided, ack)
            .await
            .is_err()
    );
    let ack = acknowledgement(&alert);
    let done = tool_answer(&console.app, bearer, decided, ack.clone())
        .await
        .expect("acknowledge alert");
    assert_eq!(done["outcome"], "acknowledged");
    assert!(
        tool_answer(&console.app, bearer, decided, ack)
            .await
            .is_err()
    );

    let withdrawal = console.asked(ASKER, "mcp-withdraw").await;
    let params = json!({"decision_id":withdrawal});
    let listed = tool_answer(
        &console.app,
        bearer,
        "meta_list_decisions",
        json!({"limit":1}),
    )
    .await
    .expect("decision list");
    assert_eq!(
        listed["decisions"].as_array().expect("decision rows").len(),
        1
    );
    assert!(listed["next_after"].is_string());
    let card = tool_answer(&console.app, bearer, "meta_get_decision", params.clone())
        .await
        .expect("read request");
    assert!(card.to_string().contains(&withdrawal));
    let rendered = tool_answer(
        &console.app,
        bearer,
        "meta_decision_rendering",
        params.clone(),
    )
    .await
    .expect("read rendering");
    assert!(rendered["rendering"].is_string());
    for name in [
        "meta_get_decision",
        "meta_decision_rendering",
        "meta_withdraw_decision",
    ] {
        let refusal = tool_answer(&console.app, limited, name, params.clone())
            .await
            .expect_err("hidden request");
        assert!(!refusal.to_string().contains(&withdrawal));
    }
    assert_eq!(console.row(&withdrawal).state.phase, DecisionPhase::Open);
    tool_answer(&console.app, bearer, "meta_withdraw_decision", params)
        .await
        .expect("admin withdrawal");
    assert_eq!(
        console.row(&withdrawal).state.phase,
        DecisionPhase::Withdrawn
    );
    console.stop().await;
}
