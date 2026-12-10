//! Work that is already running in a member when the member that seated it
//! is retired: who has its result, on the state a host's surfaces call.
//!
//! The member is seated in a mob its host created, through
//! `MobHandle::spawn_spec_with_generated_owner_context` (the function the
//! member spawn tools end in), under the session of the seating member. A
//! send to it is admitted and its turn is held at the model; the seating
//! member is then retired through `MobMcpState::mob_retire`.
//!
//! What the row pins:
//!
//! - new dispatches are refused from then on (`operation owner is retired`),
//!   and a release of the member is refused retryably while the started work
//!   runs: nothing is closed or interrupted;
//! - the started work finishes, once, and its reply is stored in the
//!   member's own session, which the member keeps. Nothing moves it to
//!   another member or session, and the refused send reaches the model in no
//!   request;
//! - after the release, the member's next delivery wakes it on that session,
//!   and the request it makes holds the started work and its reply.
//!
//! So the result of work started before the retirement stays with the member
//! that did it. A caller that waits on a dispatch reads the result on its
//! own wait; this row's send has no waiting caller.
//!
//! The host is `CouncilFixture::new`: a `MobMcpState` over a persistent
//! session service that supplies its own runtime, with a scripted model. The
//! member spawn tools are not exercised, only the seat they make.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_core::{ContentInput, HandlingMode, SessionId};
use meerkat_mob::{
    AgentIdentity, MobDefinition, MobError, MobId, MobRuntimeMode, ProfileBinding, ProfileName,
    SpawnMemberSpec,
};
use meerkat_mob_mcp::MobMcpState;
use support::{CouncilFixture, ScriptedTurn, TurnGate};

/// The profile both members are seated under.
const ROLE: &str = "participant";
/// The member that seats the survivor and is then retired.
const SEATING: &str = "seating";
/// The member seated under the seating member's session.
const SURVIVOR: &str = "survivor";
/// The seating member's own first turn.
const WORK_P: &str = "FLIGHT-WORK-P";
/// Work the survivor does before the seating member is retired.
const WORK_A: &str = "FLIGHT-WORK-A";
/// Work that is running in the survivor when the seating member is retired.
const WORK_STARTED: &str = "FLIGHT-WORK-STARTED";
/// The send refused after the seating member is retired.
const WORK_B: &str = "FLIGHT-WORK-B";
/// Work sent after the release.
const WORK_C: &str = "FLIGHT-WORK-C";
/// The model's reply to the seating member's first turn.
const DONE_P: &str = "FLIGHT-DONE-P";
/// The model's reply to work A.
const DONE_A: &str = "FLIGHT-DONE-A";
/// The model's reply to the started work, held until the gate opens.
const DONE_STARTED: &str = "FLIGHT-DONE-STARTED";
/// The model's reply to a request whose latest work is work B.
const DONE_B: &str = "FLIGHT-DONE-B";
/// The model's reply to work C.
const DONE_C: &str = "FLIGHT-DONE-C";
/// The released text of the refusal.
const REFUSAL: &str = "operation owner is retired";

type PersistentService = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// The bound of every wait.
fn bound() -> Duration {
    Duration::from_mins(1)
}

/// The text of every model request, in order.
type Requests = Arc<Mutex<Vec<String>>>;

/// The reply to a request: the mark of the latest work it holds.
fn reply_for(text: &str) -> &'static str {
    if text.contains(WORK_C) {
        DONE_C
    } else if text.contains(WORK_B) {
        DONE_B
    } else if text.contains(WORK_STARTED) {
        DONE_STARTED
    } else if text.contains(WORK_A) {
        DONE_A
    } else {
        DONE_P
    }
}

/// A model that records each request and answers with the mark of the
/// latest work the request holds. The answer to the started work waits for
/// `gate`.
fn script(
    requests: Requests,
    gate: Arc<TurnGate>,
) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request: &LlmRequest| {
        let text = format!("{:?}", request.messages);
        let reply = reply_for(&text);
        requests.lock().expect("the requests lock").push(text);
        if reply == DONE_STARTED {
            ScriptedTurn::Gated(Arc::clone(&gate), reply.to_string())
        } else {
            ScriptedTurn::Text(reply.to_string())
        }
    }
}

/// The stored messages of `session`, when the session service reads it.
async fn stored_text(service: &PersistentService, session: &SessionId) -> Option<String> {
    <PersistentService as meerkat_mob::MobSessionService>::load_persisted_session(service, session)
        .await
        .ok()
        .flatten()
        .map(|stored| format!("{:?}", stored.messages()))
}

/// A host with one mob, the seating member and the survivor.
struct Host {
    fixture: CouncilFixture,
    mob: MobId,
    requests: Requests,
}

impl Host {
    fn state(&self) -> &Arc<MobMcpState> {
        &self.fixture.state
    }

    /// The session `member` is bound to.
    async fn session_of(&self, member: &str) -> SessionId {
        let member = AgentIdentity::from(member);
        let state = self.state();
        let resolving = state.mob_resolve_bridge_session_id(&self.mob, &member);
        let session = resolving.await;
        session
            .expect("resolve the member's session")
            .expect("the member is bound to a session")
    }

    /// One send of `work` to `member` through `MobMcpState::mob_member_send`:
    /// the refusal, when it is refused.
    async fn send(&self, member: &str, work: &str) -> Result<(), MobError> {
        let member = AgentIdentity::from(member);
        let content = ContentInput::Text(work.to_string());
        let state = self.state();
        let call = state.mob_member_send(&self.mob, member, content, HandlingMode::Queue, None);
        tokio::time::timeout(bound(), call)
            .await
            .expect("the send answers within the bound")
            .map(|_| ())
    }

    /// The requests so far that hold `work`.
    fn requests_holding(&self, work: &str) -> Vec<String> {
        let requests = self.requests.lock().expect("the requests lock");
        requests
            .iter()
            .filter(|request| request.contains(work))
            .cloned()
            .collect()
    }

    /// Wait until the stored messages of `session` hold `text`.
    async fn stored(&self, session: &SessionId, text: &str) -> bool {
        let deadline = std::time::Instant::now() + bound();
        loop {
            let stored = stored_text(self.fixture.service.as_ref(), session).await;
            if stored.is_some_and(|stored| stored.contains(text)) {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// A send that is admitted and done: the session of `member` stores
    /// `reply`.
    async fn done(&self, member: &str, work: &str, reply: &str) {
        self.send(member, work)
            .await
            .unwrap_or_else(|error| panic!("the send of {work} to {member}: {error}"));
        let session = self.session_of(member).await;
        assert!(
            self.stored(&session, reply).await,
            "the session of {member} did not store the reply to {work}"
        );
    }
}

/// A turn that is running in the survivor when its seating member is retired
/// finishes once and its reply stays in the survivor's own session. The
/// release is refused while it runs, and after the release the survivor's
/// next request holds that work and its reply.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_running_at_the_seating_members_retire_stays_with_the_member_that_did_it() {
    let requests = Requests::default();
    let gate = TurnGate::new();
    let fixture = CouncilFixture::new(script(Arc::clone(&requests), Arc::clone(&gate)));
    let mob = fixture.source_mob_id();
    let mut profile = support::participant_profile(ROLE);
    profile.external_addressable = true;
    let mut definition = MobDefinition::explicit(mob.clone());
    definition.profiles.insert(
        ProfileName::from(ROLE),
        ProfileBinding::Inline(Box::new(profile)),
    );
    fixture.seed_source_mob_from(definition, &[SEATING]).await;
    let host = Host {
        fixture,
        mob,
        requests,
    };

    // The seating member runs one turn and seats the survivor under its own
    // session; the survivor does work A.
    host.done(SEATING, WORK_P, DONE_P).await;
    let owner = host.session_of(SEATING).await;
    let handle = host.state().handle_for(&host.mob).await;
    let handle = handle.expect("the mob is hosted");
    let mut spec = SpawnMemberSpec::new(ROLE, SURVIVOR);
    spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
    let spawning = handle.spawn_spec_with_generated_owner_context(spec, owner);
    tokio::time::timeout(bound(), spawning)
        .await
        .expect("the spawn answers within the bound")
        .expect("the survivor is seated under the seating member's session");
    host.done(SURVIVOR, WORK_A, DONE_A).await;
    let survivor = AgentIdentity::from(SURVIVOR);
    let session = host.session_of(SURVIVOR).await;

    // The started work is admitted and its turn is held at the model.
    host.send(SURVIVOR, WORK_STARTED)
        .await
        .expect("the started work is admitted while the seating member is seated");
    gate.wait_entered(1).await;

    // The seating member is retired while that turn runs.
    let seating = AgentIdentity::from(SEATING);
    let retiring = host.state().mob_retire(&host.mob, seating);
    tokio::time::timeout(bound(), retiring)
        .await
        .expect("the retire of the seating member answers within the bound")
        .expect("the seating member is retired");

    // New dispatches are refused, and the release is refused retryably while
    // the started work runs.
    let refused = host.send(SURVIVOR, WORK_B).await;
    assert!(
        matches!(&refused, Err(error) if error.to_string().contains(REFUSAL)),
        "a send after the retire is refused for the retired operation owner: {refused:?}"
    );
    let releasing = host.state().mob_release_member(&host.mob, &survivor);
    let held = tokio::time::timeout(bound(), releasing)
        .await
        .expect("the release answers within the bound");
    assert!(
        matches!(held, Err(MobError::LifecycleOperationPending { .. })),
        "a release while the started work runs is refused retryably: {held:?}"
    );

    // The started work finishes once, in the survivor's own session.
    gate.open();
    assert!(
        host.stored(&session, DONE_STARTED).await,
        "the reply to the started work is stored in the survivor's own session"
    );
    assert_eq!(
        host.requests_holding(WORK_STARTED).len(),
        1,
        "the started work reached the model once"
    );
    assert_eq!(
        host.session_of(SURVIVOR).await,
        session,
        "the survivor keeps its session"
    );

    // The release is admitted once the survivor is idle, and its next
    // delivery wakes it on the same session with the started work in its
    // history.
    tokio::time::timeout(bound(), async {
        loop {
            match host.state().mob_release_member(&host.mob, &survivor).await {
                Ok(()) => break,
                Err(MobError::LifecycleOperationPending { .. }) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(error) => panic!("the release of the idle survivor: {error}"),
            }
        }
    })
    .await
    .expect("the release is admitted once the survivor is idle");
    host.send(SURVIVOR, WORK_C)
        .await
        .expect("work C is admitted after the release");
    assert!(
        host.stored(&session, DONE_C).await,
        "the reply to work C is stored in the same session"
    );
    let holding = host.requests_holding(WORK_C);
    assert_eq!(holding.len(), 1, "one model request holds work C");
    for earlier in [WORK_A, WORK_STARTED, DONE_STARTED] {
        assert!(
            holding[0].contains(earlier),
            "the request for work C holds {earlier}"
        );
    }
    assert!(
        host.requests_holding(WORK_B).is_empty(),
        "the refused work B reached the model in no request"
    );
    assert_eq!(
        host.session_of(SURVIVOR).await,
        session,
        "the survivor is woken on its own session"
    );

    let _ = tokio::time::timeout(bound(), host.fixture.teardown()).await;
}
