//! A mob whose member owns another mob, read through the host surface that
//! hosts both (`MobMcpState::mob_standing`, the answer of `mob/standing`).
//!
//! The mob's own observation cannot read the members of a mob one of its
//! members created: they are seated as standing operations under that
//! member's session, and the observation answers `unknown` with the cause
//! `owned_mob_members_unread`. The surface hosts both mobs and reads both:
//! it answers `idle` when every such operation is a member of an owned mob
//! that itself stands idle, `busy` when every such operation is a member of
//! an owned mob and one of those mobs is busy, and leaves the answer
//! `unknown` with the cause in every other case: an owned mob that stands
//! stopped, closed, finished or unknown, or an operation no owned mob
//! accounts for, also beside a busy one. The mob's own observation is not
//! changed by it, and an answer the surface composed says so: it carries
//! `composed`, with the mob's own answer in it, beside the mob's own counts.
//! An answer that is the mob's own carries no such member.
//!
//! Every row seats its members on the production persistent session service
//! with a runtime adapter and prints each answer as the wire carries it.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use meerkat_client::LlmRequest;
use meerkat_core::agent::AgentToolDispatcher;
use meerkat_core::ops::OperationId;
use meerkat_core::ops_lifecycle::{
    OperationKind, OperationSource, OperationSpec, OpsLifecycleRegistry,
};
use meerkat_core::types::ToolCallView;
use meerkat_core::{ContentInput, HandlingMode, SessionId};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, ControlScope, MobControlPrincipal, MobError, MobHandle,
    MobId, MobStanding, MobUnknownCause, WorkOrigin, WorkSpec, WorkTurnHandle,
};
use meerkat_mob_mcp::{AgentMobToolSurface, HostedMobIdle, MobMcpState};
use serde_json::{Value, json};
use support::{CouncilFixture, ScriptedTurn, TurnGate, last_user_text};

/// Marker of the task a held turn runs: the script parks that turn at the
/// row's gate.
const HELD_TASK: &str = "hold this turn for the composed standing row";
const HELD_REPLY: &str = "COMPOSED-STANDING-ROW-REPLY";
/// The member of the launch's mob that creates mobs of its own.
const PLANNER: &str = "planner";
/// The other member of the launch's mob.
const WORKER: &str = "worker";
/// How long a row waits for a standing it expects.
const SETTLE_BOUND: Duration = Duration::from_mins(2);

/// Opens a gate when dropped, so a failing row that unwinds does not leave
/// a scripted turn parked while the runtime shuts down.
struct OpenOnDrop(Arc<TurnGate>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Every turn answers at once, except the held task, which waits at `gate`.
fn script(gate: Arc<TurnGate>) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request| {
        if last_user_text(request).contains(HELD_TASK) {
            ScriptedTurn::Gated(Arc::clone(&gate), HELD_REPLY.to_string())
        } else {
            ScriptedTurn::Text("ok".to_string())
        }
    }
}

fn zero_counts() -> Value {
    json!({
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    })
}

/// The launch's mob with its two members, and the gate of the held task.
struct Scene {
    fixture: CouncilFixture,
    gate: Arc<TurnGate>,
    _open_on_unwind: OpenOnDrop,
}

impl Scene {
    async fn new() -> Self {
        let gate = TurnGate::new();
        let fixture = CouncilFixture::new_runtime_backed(script(Arc::clone(&gate)));
        fixture.seed_source_mob(&[PLANNER, WORKER]).await;
        let scene = Self {
            fixture,
            _open_on_unwind: OpenOnDrop(Arc::clone(&gate)),
            gate,
        };
        let at_rest = scene
            .stands(
                &scene.launch(),
                "the launch's mob before any mob is owned",
                is_idle,
            )
            .await;
        assert_own_idle(&at_rest, "before any mob is owned");
        scene
    }

    fn state(&self) -> &Arc<MobMcpState> {
        &self.fixture.state
    }

    /// The launch's mob.
    fn launch(&self) -> MobId {
        self.fixture.source_mob_id()
    }

    /// An id of a mob a member creates, unique to this scene.
    fn owned_id(&self, label: &str) -> MobId {
        MobId::from(format!("{label}-{}", self.fixture.scope))
    }

    /// The session of `member` of `mob`.
    async fn session_of(&self, mob: &MobId, member: &str) -> SessionId {
        self.state()
            .handle_for(mob)
            .await
            .unwrap_or_else(|error| panic!("the handle of {mob}: {error}"))
            .resolve_bridge_session_id(&AgentIdentity::from(member))
            .await
            .unwrap_or_else(|| panic!("{member} of {mob} has a session"))
    }

    /// The agent mob tools of `session`, bound as the agent loop binds
    /// every dispatcher: to the operations registry the runtime holds for
    /// that session.
    async fn tools_of(&self, session: &SessionId) -> Arc<dyn AgentToolDispatcher> {
        let registry = self.registry_of(session).await;
        let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
            Arc::clone(self.state()),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority"),
            "claude-sonnet-4-5".to_string(),
            session.clone(),
            None,
            None,
            None,
        ));
        surface
            .bind_ops_lifecycle(registry, session.clone())
            .expect("bind ops lifecycle")
            .into_dispatcher()
    }

    /// The operations registry the runtime holds for `session`.
    async fn registry_of(
        &self,
        session: &SessionId,
    ) -> Arc<meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry> {
        self.fixture
            .runtime_adapter
            .as_ref()
            .expect("a runtime-backed fixture")
            .ops_lifecycle_registry(session)
            .await
            .unwrap_or_else(|| panic!("the runtime holds a registry for {session}"))
    }

    /// `member` of `mob` creates the mob `owned` with its own `mob_create`
    /// and seats `members` in it with its own `mob_spawn_member`.
    async fn creates_a_mob(&self, mob: &MobId, member: &str, owned: &MobId, members: &[&str]) {
        let session = self.session_of(mob, member).await;
        let tools = self.tools_of(&session).await;
        call(
            &tools,
            "mob_create",
            json!({ "definition": {
                "id": owned.as_str(),
                "profiles": { "helper": {
                    "model": "claude-sonnet-4-6",
                    "tools": { "comms": true }
                } }
            } }),
        )
        .await
        .unwrap_or_else(|error| panic!("{member} creates {owned}: {error:?}"));
        for seated in members {
            call(
                &tools,
                "mob_spawn_member",
                json!({
                    "mob_id": owned.as_str(),
                    "profile": "helper",
                    "member_id": seated,
                    "runtime_mode": "turn_driven",
                }),
            )
            .await
            .unwrap_or_else(|error| panic!("{member} seats {seated} in {owned}: {error:?}"));
        }
    }

    /// `member` of `mob` destroys the mob `owned` with its own `mob_destroy`.
    async fn destroys_its_mob(&self, mob: &MobId, member: &str, owned: &MobId) {
        let session = self.session_of(mob, member).await;
        call(
            &self.tools_of(&session).await,
            "mob_destroy",
            json!({ "mob_id": owned.as_str() }),
        )
        .await
        .unwrap_or_else(|error| panic!("{member} destroys {owned}: {error:?}"));
    }

    /// Seat, under `session`, a member no hosted mob holds: an operation of
    /// the member kind, running, in the session's registry, whose child is a
    /// session of no mob. Returns the operation, to end it with
    /// [`Self::ends_the_stray_member`].
    async fn seats_a_stray_member_under(&self, session: &SessionId) -> OperationId {
        let registry = self.registry_of(session).await;
        let child = SessionId::new();
        let operation_id = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: session.clone(),
                display_name: "a member of no hosted mob".to_string(),
                source_label: "composed-standing-row".to_string(),
                operation_source: Some(OperationSource::session_child(child.clone())),
                child_session_id: Some(child),
                expect_peer_channel: false,
            })
            .expect("register the stray member");
        registry
            .provisioning_succeeded(&operation_id)
            .expect("the stray member is seated");
        operation_id
    }

    /// End the stray member `operation_id` seated under `session`.
    async fn ends_the_stray_member(&self, session: &SessionId, operation_id: &OperationId) {
        let registry = self.registry_of(session).await;
        registry
            .request_retire(operation_id)
            .expect("the stray member retires");
        registry
            .mark_retired(operation_id)
            .expect("the stray member has retired");
    }

    /// A turn of `member` of `mob`, held open by the script: started, and
    /// entered at the gate.
    async fn holds_a_turn_of(
        &self,
        mob: &MobId,
        member: &str,
    ) -> (WorkTurnHandle, BoundedResultSpec) {
        let entered = self.gate.entered();
        let spec = BoundedResultSpec::new("composed-standing-row", 4096).expect("result spec");
        let work = self
            .state()
            .handle_for(mob)
            .await
            .unwrap_or_else(|error| panic!("the handle of {mob}: {error}"))
            .start_work_for_identity_bounded(
                AgentIdentity::from(member),
                WorkSpec::new(
                    ContentInput::Text(HELD_TASK.to_string()),
                    WorkOrigin::Internal,
                ),
                HandlingMode::Queue,
                spec.clone(),
            )
            .await
            .expect("start the held turn");
        self.gate.wait_entered(entered + 1).await;
        (work, spec)
    }

    /// Let the held turn end, and wait for its reply.
    async fn ends_the_held_turn(&self, work: WorkTurnHandle, spec: BoundedResultSpec) {
        self.gate.open();
        tokio::time::timeout(SETTLE_BOUND, work.wait_bounded(spec))
            .await
            .expect("the held turn ends in time")
            .expect("the held turn ends with its reply");
    }

    /// The answer of `mob/standing` for `mob`, as the wire carries it.
    async fn standing(&self, mob: &MobId) -> Value {
        let answered = self
            .state()
            .mob_standing(mob)
            .await
            .unwrap_or_else(|error| panic!("the surface answers the standing of {mob}: {error}"));
        serde_json::to_value(&answered).expect("the standing as the wire carries it")
    }

    /// [`Self::standing`], asked until `settled` accepts the answer. What a
    /// create, a spawn or an ended turn left behind drains on the actors'
    /// own loops, and the answers on the way are read by `settled` too: a
    /// row that must never read a word asserts so there.
    async fn stands(&self, mob: &MobId, when: &str, settled: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        let waited = tokio::time::timeout(SETTLE_BOUND, async {
            loop {
                let answered = self.standing(mob).await;
                if settled(&answered) {
                    break answered;
                }
                last = answered;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let Ok(answered) = waited else {
            panic!("{when}: the standing never settled; last answer: {last}");
        };
        eprintln!("ROW {when}: {answered}");
        answered
    }

    /// What the actor of `mob` itself observes, below the surface's
    /// composition: the typed observation of
    /// `MobMcpState::mob_idle_observation`.
    async fn own_observation(&self, mob: &MobId) -> meerkat_mob::MobIdleObservation {
        match self
            .state()
            .mob_idle_observation(mob)
            .await
            .unwrap_or_else(|error| panic!("the observation of {mob}: {error}"))
        {
            HostedMobIdle::Observed(observation) => observation,
            other => panic!("{mob} is served and its actor answers: {other:?}"),
        }
    }

    /// [`Self::own_observation`], asked until the actor of `mob` answers
    /// `unknown` with exactly the cause `owned_mob_members_unread` and
    /// `count` members: what the mob says of itself while a member of it
    /// owns a mob with members.
    async fn own_observation_names_the_owned_members(&self, mob: &MobId, count: usize, when: &str) {
        let mut last = None;
        let waited = tokio::time::timeout(SETTLE_BOUND, async {
            loop {
                let observed = self.own_observation(mob).await;
                if let MobStanding::Unknown(unread) = observed.standing()
                    && unread.causes().eq([MobUnknownCause::OwnedMobMembersUnread])
                    && unread.owned_mob_members_unread == count
                {
                    break observed;
                }
                last = Some(observed);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let Ok(observed) = waited else {
            panic!("{when}: the mob's own observation never named the cause; last: {last:?}");
        };
        eprintln!(
            "ROW {when}, the mob's own observation: standing {} causes {:?} \
             owned_mob_members_unread {}",
            observed.standing().as_str(),
            match observed.standing() {
                MobStanding::Unknown(unread) => unread
                    .causes()
                    .map(MobUnknownCause::as_str)
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            },
            observed.unread.owned_mob_members_unread,
        );
    }

    /// The standing of `mob` stays `unknown` with exactly the cause
    /// `owned_mob_members_unread`: it is never read `idle` or `busy` on the
    /// way there, and it is the same answer however often it is asked.
    async fn stays_unknown_with_the_cause(&self, mob: &MobId, when: &str) -> Value {
        let unknown = self
            .stands(mob, when, |answered| {
                assert_ne!(answered["standing"], json!("idle"), "{when}: {answered}");
                assert_ne!(answered["standing"], json!("busy"), "{when}: {answered}");
                is_unknown_with_the_cause(answered)
            })
            .await;
        assert_eq!(unknown, the_mobs_own_unknown(mob), "{when}");
        for _ in 0..5 {
            assert_eq!(self.standing(mob).await, unknown, "{when}: asked again");
        }
        unknown
    }
}

fn is_idle(answered: &Value) -> bool {
    answered["standing"] == json!("idle")
}

fn is_busy(answered: &Value) -> bool {
    answered["standing"] == json!("busy")
}

fn is_unknown_with_the_cause(answered: &Value) -> bool {
    answered["standing"] == json!("unknown")
        && answered["causes"] == json!(["owned_mob_members_unread"])
}

/// The mark of an answer the surface composed: beside the composed word,
/// what the mob's own observation said.
fn the_mark() -> Value {
    json!({
        "own_standing": "unknown",
        "own_causes": ["owned_mob_members_unread"],
    })
}

/// The whole answer of a mob that reads `unknown` with exactly
/// `owned_mob_members_unread` and that nothing composed: the mob's own
/// words and counts, and no mark. Every case that composes nothing answers
/// these bytes.
fn the_mobs_own_unknown(mob: &MobId) -> Value {
    json!({
        "mob_id": mob.as_str(),
        "standing": "unknown",
        "causes": ["owned_mob_members_unread"],
        "counts": zero_counts(),
    })
}

/// An idle answer names no cause and no reason, and its counts are zero.
fn assert_idle_words(answered: &Value, when: &str) {
    assert_eq!(answered["standing"], json!("idle"), "{when}: {answered}");
    assert!(answered.get("causes").is_none(), "{when}: {answered}");
    assert!(answered.get("reason").is_none(), "{when}: {answered}");
    assert_eq!(answered["counts"], zero_counts(), "{when}: {answered}");
}

/// The mob's own idle, as its actor observed it: no mark.
fn assert_own_idle(answered: &Value, when: &str) {
    assert_idle_words(answered, when);
    assert!(answered.get("composed").is_none(), "{when}: {answered}");
}

/// An idle the surface composed: the mark, with the mob's own answer in it,
/// and the mob's own counts.
fn assert_composed_idle(answered: &Value, when: &str) {
    assert_idle_words(answered, when);
    assert_eq!(answered["composed"], the_mark(), "{when}: {answered}");
}

/// A busy the surface composed: no cause, no reason, the mark, and the
/// mob's own counts, which are zero: the work is in a mob below.
fn assert_composed_busy(answered: &Value, when: &str) {
    assert_eq!(answered["standing"], json!("busy"), "{when}: {answered}");
    assert!(answered.get("causes").is_none(), "{when}: {answered}");
    assert!(answered.get("reason").is_none(), "{when}: {answered}");
    assert_eq!(answered["counts"], zero_counts(), "{when}: {answered}");
    assert_eq!(answered["composed"], the_mark(), "{when}: {answered}");
}

async fn call(
    tools: &Arc<dyn AgentToolDispatcher>,
    name: &'static str,
    args: Value,
) -> Result<Value, meerkat_core::ToolError> {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).unwrap();
    tools
        .dispatch(ToolCallView {
            id: "composed-standing-call",
            name,
            args: &raw,
        })
        .await
        .map(|outcome| {
            serde_json::from_str(&outcome.result.text_content()).expect("json tool result")
        })
}

/// A PLANNER WITH A QUIET HELPER MOB STANDS IDLE. A member of the launch's
/// mob creates a mob with its own tool and seats a member in it; both mobs
/// are quiet.
///
/// - Through the surface the launch's mob stands `idle`, with no cause and
///   its counts at zero, and so does the helper mob.
/// - Below the surface nothing changed: the launch's mob's own observation
///   still answers `unknown` with exactly `owned_mob_members_unread` and the
///   one member it did not read.
/// - Once the member destroyed its mob, the launch's mob stands `idle` by
///   its own observation, as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_member_owns_a_quiet_mob_stands_idle_through_the_surface() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;

    scene
        .own_observation_names_the_owned_members(&launch, 1, "a quiet helper mob")
        .await;
    let composed = scene
        .stands(
            &launch,
            "the launch's mob, its member owns a quiet mob",
            is_idle,
        )
        .await;
    assert_composed_idle(&composed, "the member owns a quiet mob");
    let helper_stands = scene.stands(&helper, "the quiet helper mob", is_idle).await;
    assert_own_idle(&helper_stands, "the quiet helper mob");
    // The composition is the surface's: the mob's own answer is as it was.
    scene
        .own_observation_names_the_owned_members(&launch, 1, "after the surface said idle")
        .await;

    scene.destroys_its_mob(&launch, PLANNER, &helper).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after its member destroyed its mob",
            is_idle,
        )
        .await;
    assert_own_idle(&after, "after the destroy");
    let own = scene.own_observation(&launch).await;
    assert_eq!(own.standing(), MobStanding::Idle, "{own:?}");
    scene.fixture.teardown().await;
}

/// A BUSY HELPER MOB MAKES THE PLANNER'S MOB BUSY. While a member of the
/// mob the planner owns runs a turn, the launch's mob stands `busy` through
/// the surface: work it started is in flight under it. Its own observation
/// still answers `unknown` with the cause. After the turn ended it stands
/// `idle` again.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_member_owns_a_busy_mob_stands_busy_through_the_surface() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .stands(&launch, "the launch's mob before the helper works", is_idle)
        .await;

    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    let helper_held = scene
        .stands(&helper, "the helper mob, its member's turn held", is_busy)
        .await;
    assert_ne!(helper_held["counts"]["runs"], json!(0), "{helper_held}");
    // The helper mob's busy is its own: no mark.
    assert!(helper_held.get("composed").is_none(), "{helper_held}");
    let held = scene
        .stands(
            &launch,
            "the launch's mob, a turn held in the mob its member owns",
            |answered| {
                assert_ne!(answered["standing"], json!("idle"), "{answered}");
                is_busy(answered)
            },
        )
        .await;
    assert_composed_busy(&held, "a turn held in the mob its member owns");
    scene
        .own_observation_names_the_owned_members(&launch, 1, "a turn held in the helper mob")
        .await;

    scene.ends_the_held_turn(work, spec).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the helper's turn ended",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the helper's turn ended");
    scene.fixture.teardown().await;
}

/// A HELPER MOB THAT STANDS UNKNOWN KEEPS THE PLANNER'S MOB UNKNOWN. The
/// helper mob's member holds a seated member of no hosted mob, so the helper
/// mob itself stands `unknown` and nothing composes it away. The launch's
/// mob then stays `unknown` with exactly `owned_mob_members_unread`, never
/// `idle`. Once that stray member ended, both stand `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_member_owns_a_mob_that_stands_unknown_stays_unknown_with_the_cause() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .stands(
            &launch,
            "the launch's mob before the helper mob is unknown",
            is_idle,
        )
        .await;

    let helper_member = scene.session_of(&helper, "helper-one").await;
    let stray = scene.seats_a_stray_member_under(&helper_member).await;
    scene
        .stays_unknown_with_the_cause(&helper, "the helper mob, a stray member under its member")
        .await;
    scene
        .stays_unknown_with_the_cause(&launch, "the launch's mob, the mob its member owns unknown")
        .await;

    scene.ends_the_stray_member(&helper_member, &stray).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the helper mob's stray member ended",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the stray member ended");
    scene.fixture.teardown().await;
}

/// AN OPERATION NO OWNED MOB ACCOUNTS FOR KEEPS THE MOB UNKNOWN. Beside the
/// member of the quiet mob it owns, the planner's session holds a seated
/// member of no hosted mob. The owned mob stands `idle`, but its members do
/// not account for every operation the launch's mob did not read: the
/// launch's mob stays `unknown` with exactly `owned_mob_members_unread`,
/// never `idle`. Once that stray member ended, it stands `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn an_operation_no_owned_mob_accounts_for_keeps_the_mob_unknown_with_the_cause() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .stands(&launch, "the launch's mob before the stray member", is_idle)
        .await;

    let planner = scene.session_of(&launch, PLANNER).await;
    let stray = scene.seats_a_stray_member_under(&planner).await;
    scene
        .own_observation_names_the_owned_members(&launch, 2, "a stray member beside the helper")
        .await;
    scene
        .stays_unknown_with_the_cause(
            &launch,
            "the launch's mob, a stray member under the planner",
        )
        .await;
    let helper_stands = scene
        .stands(&helper, "the helper mob beside the stray member", is_idle)
        .await;
    assert_own_idle(&helper_stands, "the helper mob beside the stray member");

    scene.ends_the_stray_member(&planner, &stray).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the stray member ended",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the stray member ended");
    scene.fixture.teardown().await;
}

/// A MOB OWNED BY A MEMBER OF AN OWNED MOB. The planner owns a helper mob,
/// and the helper mob's member owns a mob of its own. All three quiet, the
/// launch's mob stands `idle`: the helper mob is read as the surface reads
/// any mob, with the mob its member owns. While a member of the innermost
/// mob runs a turn, the helper mob and the launch's mob both stand `busy`.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_owned_by_a_member_of_an_owned_mob_is_read_too() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    let inner = scene.owned_id("inner");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .creates_a_mob(&helper, "helper-one", &inner, &["inner-one"])
        .await;

    scene
        .own_observation_names_the_owned_members(&helper, 1, "the helper mob owns a mob")
        .await;
    let helper_stands = scene
        .stands(
            &helper,
            "the helper mob, its member owns a quiet mob",
            is_idle,
        )
        .await;
    assert_composed_idle(&helper_stands, "the helper mob owns a quiet mob");
    let composed = scene
        .stands(
            &launch,
            "the launch's mob, two mobs deep, all quiet",
            is_idle,
        )
        .await;
    assert_composed_idle(&composed, "two mobs deep, all quiet");

    let (work, spec) = scene.holds_a_turn_of(&inner, "inner-one").await;
    let helper_busy = scene
        .stands(
            &helper,
            "the helper mob, a turn held in the innermost mob",
            is_busy,
        )
        .await;
    assert_composed_busy(&helper_busy, "the helper mob, the innermost turn held");
    let launch_busy = scene
        .stands(
            &launch,
            "the launch's mob, a turn held in the innermost mob",
            |answered| {
                assert_ne!(answered["standing"], json!("idle"), "{answered}");
                is_busy(answered)
            },
        )
        .await;
    assert_composed_busy(&launch_busy, "the launch's mob, the innermost turn held");

    scene.ends_the_held_turn(work, spec).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the innermost turn ended",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the innermost turn ended");
    scene.fixture.teardown().await;
}

fn stands_as(word: &'static str) -> impl Fn(&Value) -> bool {
    move |answered| answered["standing"] == json!(word)
}

/// A STOPPED HELPER MOB KEEPS THE PLANNER'S MOB UNKNOWN, ALSO BESIDE A BUSY
/// ONE. The planner owns two helper mobs. The first is stopped: it is not
/// idle, and it is not busy. The launch's mob stays `unknown` with exactly
/// `owned_mob_members_unread`, never `idle`. Then a member of the second
/// helper mob runs a turn. One busy mob below is a witness of work, but the
/// stopped mob beside it leaves the read uncovered: the launch's mob still
/// stays `unknown` with that cause, never `busy` and never `idle`. Once the
/// turn ended and the first helper mob is resumed, it stands `idle` again.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_member_owns_a_stopped_mob_stays_unknown_with_the_cause() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    let second = scene.owned_id("second");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .creates_a_mob(&launch, PLANNER, &second, &["second-one"])
        .await;
    scene
        .stands(&launch, "the launch's mob before the stop", is_idle)
        .await;

    scene
        .state()
        .mob_stop(&helper)
        .await
        .expect("stop the helper mob");
    scene
        .stands(&helper, "the helper mob, stopped", stands_as("stopped"))
        .await;
    scene
        .stays_unknown_with_the_cause(&launch, "the launch's mob, a mob its member owns stopped")
        .await;

    // Beside a busy mob: a turn held in the second helper mob.
    let (work, spec) = scene.holds_a_turn_of(&second, "second-one").await;
    scene
        .stands(
            &second,
            "the second helper mob, its member's turn held",
            is_busy,
        )
        .await;
    scene
        .stays_unknown_with_the_cause(&launch, "the launch's mob, a stopped mob beside a busy one")
        .await;
    scene.ends_the_held_turn(work, spec).await;

    scene
        .state()
        .mob_resume(&helper)
        .await
        .expect("resume the helper mob");
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the helper mob resumed",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the helper mob resumed");
    scene.fixture.teardown().await;
}

/// A COMPLETED HELPER MOB LEAVES NO MEMBER SEATED. Completing a helper mob
/// retires its members, so nothing stands under the planner's session any
/// more: the launch's mob stands `idle` by its own observation, and that
/// answer is the mob's own, with no mark. A finished mob below with a
/// member still seated does not arise through the surface, so this row
/// reads no answer in that state. That such a mob composes nothing, alone
/// and beside a busy mob, is shown by the decision's row
/// (`an_owned_mob_that_is_stopped_closed_or_finished_composes_nothing`).
#[tokio::test(flavor = "multi_thread")]
async fn a_completed_helper_mob_leaves_the_mob_idle_by_its_own_observation() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    let before = scene
        .stands(&launch, "the launch's mob before the completion", is_idle)
        .await;
    assert_composed_idle(&before, "before the completion");

    scene
        .state()
        .mob_complete(&helper)
        .await
        .expect("complete the helper mob");
    let finished = scene
        .stands(&helper, "the helper mob, completed", stands_as("finished"))
        .await;
    assert_eq!(finished["reason"], json!("completed"), "{finished}");

    // The launch's mob by its own observation: idle, no member of another
    // mob under its sessions any more.
    let own = tokio::time::timeout(SETTLE_BOUND, async {
        loop {
            let own = scene.own_observation(&launch).await;
            if own.standing() == MobStanding::Idle {
                break own;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the launch's mob stands idle by its own observation");
    assert_eq!(own.unread.owned_mob_members_unread, 0, "{own:?}");
    let settled = scene
        .stands(
            &launch,
            "the launch's mob, the mob its member owned completed",
            is_idle,
        )
        .await;
    assert_own_idle(&settled, "the completed mob's member gone");
    scene.fixture.teardown().await;
}

/// A HELPER MOB WHOSE ADMISSION IS CLOSED KEEPS THE PLANNER'S MOB UNKNOWN,
/// ALSO BESIDE A BUSY ONE. The planner owns two helper mobs. The first
/// one's admission is closed while its actor still answers and its member
/// is still seated under the planner's session: the launch's mob stays
/// `unknown` with exactly `owned_mob_members_unread`, never `idle`. Then a
/// member of the second helper mob runs a turn. The closed mob beside the
/// busy one leaves the read uncovered: the launch's mob still stays
/// `unknown` with that cause, never `busy` and never `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_whose_member_owns_a_closed_mob_stays_unknown_with_the_cause() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    let second = scene.owned_id("second");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .creates_a_mob(&launch, PLANNER, &second, &["second-one"])
        .await;
    scene
        .stands(&launch, "the launch's mob before the close", is_idle)
        .await;

    scene
        .state()
        .handle_for(&helper)
        .await
        .expect("the helper's handle")
        .close_admission(meerkat_mob::MobAdmissionCloseReason::StandDown)
        .await
        .expect("close the helper mob's admission");
    let closed = scene
        .stands(
            &helper,
            "the helper mob, its admission closed",
            stands_as("closed"),
        )
        .await;
    assert_eq!(closed["reason"], json!("stand_down"), "{closed}");
    scene
        .stays_unknown_with_the_cause(&launch, "the launch's mob, a mob its member owns closed")
        .await;

    // Beside a busy mob: a turn held in the second helper mob.
    let (work, spec) = scene.holds_a_turn_of(&second, "second-one").await;
    scene
        .stands(
            &second,
            "the second helper mob, its member's turn held",
            is_busy,
        )
        .await;
    scene
        .stays_unknown_with_the_cause(&launch, "the launch's mob, a closed mob beside a busy one")
        .await;
    scene.ends_the_held_turn(work, spec).await;
    scene.fixture.teardown().await;
}

/// A BUSY HELPER MOB BESIDE AN OPERATION NOTHING ACCOUNTS FOR. The helper
/// mob's member runs a turn, and the planner's session also holds a seated
/// member of no hosted mob. One busy mob below is a witness of work, but
/// the read does not cover everything the launch's mob did not match: the
/// launch's mob stays `unknown` with exactly `owned_mob_members_unread`,
/// never `busy` and never `idle`. Once the stray member ended, it stands
/// `busy`; once the turn ended, `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_owned_mob_beside_an_operation_nothing_accounts_for_keeps_the_mob_unknown() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .stands(&launch, "the launch's mob before the stray member", is_idle)
        .await;

    let planner = scene.session_of(&launch, PLANNER).await;
    let stray = scene.seats_a_stray_member_under(&planner).await;
    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    scene
        .stands(&helper, "the helper mob, its member's turn held", is_busy)
        .await;
    let unknown = scene
        .stands(
            &launch,
            "the launch's mob, a busy helper mob beside a stray member",
            |answered| {
                assert_ne!(answered["standing"], json!("idle"), "{answered}");
                assert_ne!(answered["standing"], json!("busy"), "{answered}");
                is_unknown_with_the_cause(answered)
            },
        )
        .await;
    assert_eq!(unknown, the_mobs_own_unknown(&launch));

    scene.ends_the_stray_member(&planner, &stray).await;
    let covered = scene
        .stands(
            &launch,
            "the launch's mob after the stray member ended, the turn still held",
            |answered| {
                assert_ne!(answered["standing"], json!("idle"), "{answered}");
                is_busy(answered)
            },
        )
        .await;
    assert_composed_busy(&covered, "the stray member ended, the turn still held");

    scene.ends_the_held_turn(work, spec).await;
    let after = scene
        .stands(
            &launch,
            "the launch's mob after the helper's turn ended",
            is_idle,
        )
        .await;
    assert_composed_idle(&after, "after the helper's turn ended");
    scene.fixture.teardown().await;
}

impl Scene {
    /// The agent mob tools of a session that is no member of any mob here
    /// and manages each of `mobs` as it runs now, and no other mob.
    async fn tools_managing(&self, mobs: &[&MobId]) -> Arc<dyn AgentToolDispatcher> {
        let mut authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated authority");
        for mob in mobs {
            let incarnation = self
                .state()
                .handle_for(mob)
                .await
                .unwrap_or_else(|error| panic!("the handle of {mob}: {error}"))
                .live_incarnation();
            authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
                &authority,
                mob.as_str(),
                incarnation,
            )
            .unwrap_or_else(|error| panic!("grant manage scope over {mob}: {error}"));
        }
        Arc::new(AgentMobToolSurface::new(
            Arc::clone(self.state()),
            None,
            authority,
            "claude-sonnet-4-5".to_string(),
            SessionId::new(),
            None,
            None,
            None,
        ))
    }

    /// The `standing` that `mob_list_members` carries for `mob` when the
    /// caller of `tools` asks for it.
    async fn listed_standing(&self, tools: &Arc<dyn AgentToolDispatcher>, mob: &MobId) -> Value {
        let listed = call(
            tools,
            "mob_list_members",
            json!({ "mob_id": mob.as_str(), "include_standing": true }),
        )
        .await
        .unwrap_or_else(|error| panic!("the tool lists the members of {mob}: {error:?}"));
        assert!(
            listed["standing"].is_object(),
            "asked with manage scope, the list carries the standing: {listed}"
        );
        listed["standing"].clone()
    }

    /// [`Self::listed_standing`], asked until `settled` accepts it.
    async fn lists_standing(
        &self,
        tools: &Arc<dyn AgentToolDispatcher>,
        mob: &MobId,
        when: &str,
        settled: impl Fn(&Value) -> bool,
    ) -> Value {
        let mut last = Value::Null;
        let waited = tokio::time::timeout(SETTLE_BOUND, async {
            loop {
                let listed = self.listed_standing(tools, mob).await;
                if settled(&listed) {
                    break listed;
                }
                last = listed;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let Ok(listed) = waited else {
            panic!("{when}: the tool's standing never settled; last answer: {last}");
        };
        eprintln!("ROW {when}: {listed}");
        listed
    }
}

/// The words a tool result and the wire share: the standing, its causes,
/// its reason, its counts and the mark. The tool adds its sentence, the
/// wire the mob id.
fn shared_words(answered: &Value) -> Value {
    let mut words = serde_json::Map::new();
    for member in ["standing", "reason", "causes", "counts", "composed"] {
        if let Some(value) = answered.get(member) {
            words.insert(member.to_string(), value.clone());
        }
    }
    Value::Object(words)
}

/// What every standing the tool carries says it covers: one constant, the
/// same in every answer and in the tool's description.
const COVERS: &str = "this mob and the mobs below it that you may view and that are loaded; it \
                      says nothing of any other mob below, not even whether one exists";

/// The tool's standing says what it covers, in the constant words.
fn assert_says_what_it_covers(listed: &Value, when: &str) {
    assert_eq!(listed["covers"], json!(COVERS), "{when}: {listed}");
}

/// THE TOOL CARRIES THE COMPOSED ANSWER. A caller that manages the
/// launch's mob and the helper mob its planner owns asks for the standing
/// with `mob_list_members`. The tool gives the answer `mob/standing` gives,
/// word for word: `idle` with the mark and the mob's own counts while both
/// mobs are quiet, `busy` with the mark while the helper's member runs a
/// turn. Its sentence says that the answer covers the mobs the members own.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_carries_the_composed_standing_for_a_caller_that_manages_every_mob() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    let tools = scene.tools_managing(&[&launch, &helper]).await;

    let listed = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, every mob managed, both quiet",
            is_idle,
        )
        .await;
    assert_composed_idle(&listed, "the tool, both mobs quiet");
    assert_says_what_it_covers(&listed, "the tool, both mobs quiet");
    assert!(
        listed["sentence"]
            .as_str()
            .is_some_and(|sentence| sentence.contains("the mobs its members own")),
        "{listed}"
    );
    let wire = scene
        .stands(&launch, "mob/standing, both mobs quiet", is_idle)
        .await;
    assert_eq!(
        shared_words(&listed),
        shared_words(&wire),
        "{listed} {wire}"
    );

    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    let listed = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, a turn held in the helper mob",
            |listed| {
                assert_ne!(listed["standing"], json!("idle"), "{listed}");
                is_busy(listed)
            },
        )
        .await;
    assert_composed_busy(&listed, "the tool, a turn held in the helper mob");
    assert_says_what_it_covers(&listed, "the tool, a turn held in the helper mob");
    assert!(
        listed["sentence"]
            .as_str()
            .is_some_and(|sentence| sentence.contains("a mob that a member of this mob owns")),
        "{listed}"
    );
    let wire = scene
        .stands(
            &launch,
            "mob/standing, a turn held in the helper mob",
            is_busy,
        )
        .await;
    assert_eq!(
        shared_words(&listed),
        shared_words(&wire),
        "{listed} {wire}"
    );

    scene.ends_the_held_turn(work, spec).await;
    let listed = scene
        .lists_standing(&tools, &launch, "the tool, after the turn ended", is_idle)
        .await;
    assert_composed_idle(&listed, "the tool, after the turn ended");
    scene.fixture.teardown().await;
}

/// A CALLER THAT MAY NOT VIEW A MOB BELOW READS AS IF THERE WERE NONE. The
/// caller manages the launch's mob and none of the mobs its planner
/// creates. Its tool carries the same bytes through all of it: no mob
/// below; one quiet mob; a second one; a member being seated in a mob
/// below, seated, and being retired; a turn held in a mob below. They are
/// the mob's own admission with the members its members seat left out:
/// `idle`, the mob's own counts, no cause and no mark. Meanwhile the
/// console owner's `mob/standing` reads the composed `idle`, the mob's own
/// `busy` (a seating or a retirement in flight), `unknown` with the cause
/// (a member no mob accounts for) and the composed `busy`. An answer of
/// the tool never moves with whether a mob its caller may not view
/// exists.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_reads_the_same_with_and_without_a_mob_its_caller_may_not_view() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let tools = scene.tools_managing(&[&launch]).await;
    let none_below = scene
        .lists_standing(&tools, &launch, "the tool, no mob below", is_idle)
        .await;
    assert_own_idle(&none_below, "the tool, no mob below");
    assert_says_what_it_covers(&none_below, "the tool, no mob below");
    let same = |when: &'static str| {
        let (scene, tools, launch, none_below) = (&scene, &tools, &launch, &none_below);
        async move {
            for _ in 0..5 {
                assert_eq!(
                    &scene.listed_standing(tools, launch).await,
                    none_below,
                    "{when}"
                );
            }
            eprintln!("ROW the tool, {when}: the bytes of no mob below");
        }
    };

    // One quiet mob below, then a second.
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    let wire = scene
        .stands(&launch, "mob/standing, one quiet mob below", is_idle)
        .await;
    assert_composed_idle(&wire, "the console owner, one quiet mob below");
    same("one quiet mob below").await;
    let second = scene.owned_id("second-helper");
    scene
        .creates_a_mob(&launch, PLANNER, &second, &["helper-one"])
        .await;
    let wire = scene
        .stands(&launch, "mob/standing, two quiet mobs below", is_idle)
        .await;
    assert_composed_idle(&wire, "the console owner, two quiet mobs below");
    same("two quiet mobs below").await;

    // A member being seated under the planner's session, seated, and being
    // retired, beside the mobs below.
    let planner = scene.session_of(&launch, PLANNER).await;
    let registry = scene.registry_of(&planner).await;
    let child = SessionId::new();
    let member = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: member.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: planner.clone(),
            display_name: "a member being seated".to_string(),
            source_label: "composed-standing-row".to_string(),
            operation_source: Some(OperationSource::session_child(child.clone())),
            child_session_id: Some(child),
            expect_peer_channel: false,
        })
        .expect("register the member's operation");
    let seating = scene
        .stands(&launch, "mob/standing, a member being seated", is_busy)
        .await;
    assert!(seating.get("composed").is_none(), "{seating}");
    same("a member being seated").await;
    registry
        .provisioning_succeeded(&member)
        .expect("the member is seated");
    scene
        .stays_unknown_with_the_cause(&launch, "mob/standing, a member no mob accounts for")
        .await;
    same("the member seated").await;
    registry
        .request_retire(&member)
        .expect("the member's retirement starts");
    let retiring = scene
        .stands(&launch, "mob/standing, the member being retired", is_busy)
        .await;
    assert!(retiring.get("composed").is_none(), "{retiring}");
    same("the member being retired").await;
    registry
        .mark_retired(&member)
        .expect("the member's retirement ends");

    // A turn held in a mob below.
    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    let wire = scene
        .stands(&launch, "mob/standing, a turn held in a mob below", is_busy)
        .await;
    assert_composed_busy(&wire, "the console owner, a turn held in a mob below");
    same("a turn held in a mob below").await;
    scene.ends_the_held_turn(work, spec).await;
    scene
        .stands(&launch, "mob/standing, after the turn ended", is_idle)
        .await;
    same("after the turn ended").await;
    scene.fixture.teardown().await;
}

/// A CALLER THAT MAY VIEW SOME OF THE MOBS BELOW READS THE COMPOSITION
/// OVER THOSE, AS IF THE OTHERS WERE ABSENT. The caller manages the
/// launch's mob and one of the mobs its planner creates. Its two answers
/// are taken first, with that mob alone below: the composed `idle` while
/// it is quiet, the composed `busy` while a foreground owner holds it.
/// Then the planner creates a second mob, which the caller may not view.
/// The tool carries the same bytes as before, sentence included: the same
/// `idle` while that second mob is quiet and while a turn is held in it,
/// and the same `busy` while the first mob is held. Meanwhile the console
/// owner's `mob/standing` reads the second mob's turn as the composed
/// `busy`.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_reads_the_mobs_its_caller_may_view_as_if_the_others_were_absent() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let seen = scene.owned_id("seen-helper");
    scene
        .creates_a_mob(&launch, PLANNER, &seen, &["seen-one"])
        .await;
    let tools = scene.tools_managing(&[&launch, &seen]).await;
    let seen_handle = scene
        .state()
        .handle_for(&seen)
        .await
        .expect("the handle of the mob the caller may view");

    // The caller's two answers with no other mob below.
    let quiet = scene
        .lists_standing(&tools, &launch, "the tool, one viewed mob below", is_idle)
        .await;
    assert_composed_idle(&quiet, "the tool, one viewed mob below");
    assert_says_what_it_covers(&quiet, "the tool, one viewed mob below");
    let held = seen_handle
        .acquire_owner()
        .expect("a foreground owner of the viewed mob");
    let busy = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, the viewed mob held by an owner",
            is_busy,
        )
        .await;
    assert_composed_busy(&busy, "the tool, the viewed mob held by an owner");
    assert_says_what_it_covers(&busy, "the tool, the viewed mob held by an owner");
    drop(held);
    scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, the viewed mob released",
            |listed| listed == &quiet,
        )
        .await;

    // A second mob below, which the caller may not view: quiet.
    let unseen = scene.owned_id("unseen-helper");
    scene
        .creates_a_mob(&launch, PLANNER, &unseen, &["unseen-one"])
        .await;
    let wire = scene
        .stands(&launch, "mob/standing, two quiet mobs below", is_idle)
        .await;
    assert_composed_idle(&wire, "the console owner, two quiet mobs below");
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &launch).await,
            quiet,
            "a quiet mob the caller may not view changed its answer"
        );
    }
    eprintln!("ROW the tool, a quiet unviewed mob beside the viewed one: {quiet}");

    // The viewed mob held again, beside the mob the caller may not view.
    let held = seen_handle
        .acquire_owner()
        .expect("a foreground owner of the viewed mob");
    let again = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, the viewed mob held beside an unviewed mob",
            is_busy,
        )
        .await;
    assert_eq!(again, busy, "an unviewed mob changed the busy answer");
    drop(held);
    scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, the viewed mob released beside an unviewed mob",
            |listed| listed == &quiet,
        )
        .await;

    // A turn held in the mob the caller may not view.
    let (work, spec) = scene.holds_a_turn_of(&unseen, "unseen-one").await;
    let wire = scene
        .stands(
            &launch,
            "mob/standing, a turn held in the unviewed mob",
            is_busy,
        )
        .await;
    assert_composed_busy(&wire, "the console owner, a turn held in the unviewed mob");
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &launch).await,
            quiet,
            "a turn in a mob the caller may not view changed its answer"
        );
    }
    eprintln!("ROW the tool, a turn held in the unviewed mob: {quiet}");
    scene.ends_the_held_turn(work, spec).await;
    scene
        .stands(&launch, "mob/standing, after the turn ended", is_idle)
        .await;
    scene.fixture.teardown().await;
}

/// ONE LEVEL DOWN. The caller manages the launch's mob and the helper mob
/// its planner created. Its answer is taken first with nothing below the
/// helper mob: the composed `idle`. Then the helper mob's member creates a
/// mob of its own, which the caller may not view. The tool carries the
/// same bytes as before while that mob is quiet and while a turn is held
/// in it. Meanwhile the console owner's `mob/standing` reads all three
/// mobs: the composed `idle`, and the composed `busy` for the turn.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_reads_the_same_with_and_without_an_unviewed_mob_one_level_down() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let seen = scene.owned_id("seen-helper");
    scene
        .creates_a_mob(&launch, PLANNER, &seen, &["seen-one"])
        .await;
    let tools = scene.tools_managing(&[&launch, &seen]).await;
    let without = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, nothing below the viewed mob",
            is_idle,
        )
        .await;
    assert_composed_idle(&without, "the tool, nothing below the viewed mob");
    assert_says_what_it_covers(&without, "the tool, nothing below the viewed mob");

    let inner = scene.owned_id("inner-helper");
    scene
        .creates_a_mob(&seen, "seen-one", &inner, &["inner-one"])
        .await;
    let wire = scene
        .stands(&launch, "mob/standing, a quiet mob one level down", is_idle)
        .await;
    assert_composed_idle(&wire, "the console owner, a quiet mob one level down");
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &launch).await,
            without,
            "a quiet mob one level down that the caller may not view changed its answer"
        );
    }
    eprintln!("ROW the tool, a quiet unviewed mob one level down: {without}");

    let (work, spec) = scene.holds_a_turn_of(&inner, "inner-one").await;
    let wire = scene
        .stands(&launch, "mob/standing, a turn held one level down", is_busy)
        .await;
    assert_composed_busy(&wire, "the console owner, a turn held one level down");
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &launch).await,
            without,
            "a turn one level down in a mob the caller may not view changed its answer"
        );
    }
    eprintln!("ROW the tool, a turn held in the unviewed mob one level down: {without}");
    scene.ends_the_held_turn(work, spec).await;
    scene
        .stands(&launch, "mob/standing, after the turn ended", is_idle)
        .await;
    scene.fixture.teardown().await;
}

/// A host's rule for the members a caller's tools may know of: a member
/// whose row carries the label `kept_for` is hidden from every caller whose
/// own row does not carry the same value.
struct HideKeptMembers;

impl meerkat_mob::MemberToolAudience for HideKeptMembers {
    fn hides(
        &self,
        _mob_id: &MobId,
        _caller: Option<&AgentIdentity>,
        caller_labels: Option<&std::collections::BTreeMap<String, String>>,
        _target: &AgentIdentity,
        target_labels: Option<&std::collections::BTreeMap<String, String>>,
    ) -> bool {
        let kept_for = |labels: Option<&std::collections::BTreeMap<String, String>>| {
            labels.and_then(|labels| labels.get("kept_for")).cloned()
        };
        match kept_for(target_labels) {
            Some(keeper) => kept_for(caller_labels) != Some(keeper),
            None => false,
        }
    }
}

/// A MEMBER THE HOST HIDES FROM THE CALLER: THE MOBS BELOW ARE LEFT OUT.
/// A host builds a mob with a member tool audience. Its planner owns a
/// quiet helper mob, and the caller manages both mobs. While the audience
/// hides no member from the caller, the tool gives the composed `idle`.
/// Once the mob seats a member the audience hides from the caller, the
/// caller's view of the mob is filtered: nothing is looked for below it,
/// and the tool answers the mob's own admission with the members its
/// members seat left out, `idle` with no mark, the same value while the
/// helper mob is quiet and while it is busy.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_gives_the_mobs_own_answer_when_the_host_hides_a_member_from_its_caller() {
    let scene = Scene::new().await;
    let guarded = scene.owned_id("guarded");
    let helper = scene.owned_id("guarded-helper");
    let builder = meerkat_mob::MobBuilder::new(
        support::council_definition(guarded.as_str()),
        meerkat_mob::MobStorage::in_memory(),
    )
    .with_session_service(scene.state().session_service())
    .allow_ephemeral_sessions(true)
    .with_member_tool_audience(Arc::new(HideKeptMembers))
    .with_runtime_adapter(
        scene
            .fixture
            .runtime_adapter
            .clone()
            .expect("a runtime-backed fixture"),
    );
    let handle = builder.create().await.expect("the host builds its mob");
    scene
        .state()
        .mob_insert_handle(guarded.clone(), handle)
        .await;
    let seats = |member: &str, kept_for: Option<&str>| {
        let mut spec = meerkat_mob::SpawnMemberSpec::host_root("participant", member);
        spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        spec.backend = Some(meerkat_mob::MobBackendKind::Session);
        match kept_for {
            Some(keeper) => spec.with_labels(std::collections::BTreeMap::from([(
                "kept_for".to_string(),
                keeper.to_string(),
            )])),
            None => spec,
        }
    };
    scene
        .state()
        .mob_spawn_spec(&guarded, seats(PLANNER, None))
        .await
        .expect("seat the planner");
    scene
        .creates_a_mob(&guarded, PLANNER, &helper, &["helper-one"])
        .await;
    let tools = scene.tools_managing(&[&guarded, &helper]).await;

    // The audience hides no member from the caller: the composed answer.
    let shown = scene
        .lists_standing(
            &tools,
            &guarded,
            "the tool, a guarded mob that hides no member",
            is_idle,
        )
        .await;
    assert_composed_idle(&shown, "a guarded mob that hides no member");

    // A member the audience hides from the caller.
    scene
        .state()
        .mob_spawn_spec(&guarded, seats("kept", Some("somebody-else")))
        .await
        .expect("seat the member the audience hides");
    let filtered = scene
        .lists_standing(
            &tools,
            &guarded,
            "the tool, a member hidden from the caller, the helper mob quiet",
            |listed| {
                assert_ne!(listed["standing"], json!("busy"), "{listed}");
                is_idle(listed) && listed.get("composed").is_none()
            },
        )
        .await;
    assert_own_idle(&filtered, "a member hidden, the helper mob quiet");
    // The console owner still reads the composed answer: nothing is hidden
    // from it.
    let wire = scene
        .stands(&guarded, "mob/standing of the guarded mob", is_idle)
        .await;
    assert_composed_idle(&wire, "the console owner, the guarded mob");
    for _ in 0..5 {
        let again = scene.listed_standing(&tools, &guarded).await;
        assert_eq!(again, filtered, "asked again, the helper mob quiet");
    }

    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    scene
        .stands(
            &guarded,
            "mob/standing, a turn held in the helper mob",
            is_busy,
        )
        .await;
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &guarded).await,
            filtered,
            "the same answer while the helper mob is busy"
        );
    }
    eprintln!("ROW the tool, a member hidden from the caller, the helper mob busy: {filtered}");
    scene.ends_the_held_turn(work, spec).await;
    scene.fixture.teardown().await;
}

/// A MEMBER THE HOST HIDES IN A MOB BELOW: THE MOBS BELOW ARE LEFT OUT.
/// The host builds the helper mob for the planner's session, with a member
/// tool audience; the planner seats a member in it with its own tool, and
/// the caller manages the launch's mob and the helper mob. While the
/// audience hides no member of the helper mob from the caller, the tool
/// gives the composed `idle`. Once the helper mob seats a member the
/// audience hides from the caller, the caller's view of a mob below is
/// filtered: the tool answers the launch's mob's own admission with the
/// members its members seat left out, `idle` with no mark, the same value
/// while the helper mob is quiet and while it is busy. The console owner,
/// from whom nothing is hidden, still reads the composed answer.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_gives_the_mobs_own_answer_when_the_host_hides_a_member_of_a_mob_below() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    let helper = scene.owned_id("kept-helper");
    let planner = scene.session_of(&launch, PLANNER).await;

    // The host's helper mob, owned by the planner's session.
    let handle = meerkat_mob::MobBuilder::new(
        support::council_definition(helper.as_str()),
        meerkat_mob::MobStorage::in_memory(),
    )
    .with_session_service(scene.state().session_service())
    .allow_ephemeral_sessions(true)
    .with_member_tool_audience(Arc::new(HideKeptMembers))
    .with_runtime_adapter(
        scene
            .fixture
            .runtime_adapter
            .clone()
            .expect("a runtime-backed fixture"),
    )
    .with_owner_bridge_session_create_authority(planner.clone(), false, false)
    .create()
    .await
    .expect("the host builds the helper mob for the planner");
    scene
        .state()
        .mob_insert_handle(helper.clone(), handle)
        .await;

    // The planner seats a member in it with its own tool: that member
    // stands as an operation under the planner's session.
    let incarnation = scene
        .state()
        .handle_for(&helper)
        .await
        .expect("the helper mob's handle")
        .live_incarnation();
    let authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
        &meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
            .expect("generated authority"),
        helper.as_str(),
        incarnation,
    )
    .expect("the planner manages the mob the host built for it");
    let surface: Arc<dyn AgentToolDispatcher> = Arc::new(AgentMobToolSurface::new(
        Arc::clone(scene.state()),
        None,
        authority,
        "claude-sonnet-4-5".to_string(),
        planner.clone(),
        None,
        None,
        None,
    ));
    let planner_tools = surface
        .bind_ops_lifecycle(scene.registry_of(&planner).await, planner.clone())
        .expect("bind ops lifecycle")
        .into_dispatcher();
    call(
        &planner_tools,
        "mob_spawn_member",
        json!({
            "mob_id": helper.as_str(),
            "profile": "participant",
            "member_id": "helper-one",
            "runtime_mode": "turn_driven",
        }),
    )
    .await
    .unwrap_or_else(|error| panic!("the planner seats helper-one: {error:?}"));
    scene
        .own_observation_names_the_owned_members(
            &launch,
            1,
            "the planner owns a guarded helper mob",
        )
        .await;

    // The audience hides no member of the helper mob: the composed answer.
    let tools = scene.tools_managing(&[&launch, &helper]).await;
    let shown = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, a guarded helper mob that hides no member",
            is_idle,
        )
        .await;
    assert_composed_idle(&shown, "a guarded helper mob that hides no member");

    // A member of the helper mob that its audience hides from the caller.
    let mut kept = meerkat_mob::SpawnMemberSpec::host_root("participant", "kept");
    kept.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    kept.backend = Some(meerkat_mob::MobBackendKind::Session);
    let kept = kept.with_labels(std::collections::BTreeMap::from([(
        "kept_for".to_string(),
        "somebody-else".to_string(),
    )]));
    scene
        .state()
        .mob_spawn_spec(&helper, kept)
        .await
        .expect("seat the member the helper mob's audience hides");
    let filtered = scene
        .lists_standing(
            &tools,
            &launch,
            "the tool, a member of the helper mob hidden from the caller, the helper mob quiet",
            |listed| {
                assert_ne!(listed["standing"], json!("busy"), "{listed}");
                is_idle(listed) && listed.get("composed").is_none()
            },
        )
        .await;
    assert_own_idle(&filtered, "a member of the helper mob hidden, quiet");
    let wire = scene
        .stands(
            &launch,
            "mob/standing, a member of the helper mob hidden from the tool's caller",
            is_idle,
        )
        .await;
    assert_composed_idle(&wire, "the console owner, the guarded helper mob");
    for _ in 0..5 {
        let again = scene.listed_standing(&tools, &launch).await;
        assert_eq!(again, filtered, "asked again, the helper mob quiet");
    }

    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    scene
        .stands(
            &launch,
            "mob/standing, a turn held in the helper mob",
            is_busy,
        )
        .await;
    for _ in 0..5 {
        assert_eq!(
            scene.listed_standing(&tools, &launch).await,
            filtered,
            "the same answer while the helper mob is busy"
        );
    }
    eprintln!(
        "ROW the tool, a member of the helper mob hidden from the caller, the helper mob busy: \
         {filtered}"
    );
    scene.ends_the_held_turn(work, spec).await;
    scene.fixture.teardown().await;
}

impl Scene {
    /// The answer of `MobMcpState::mob_own_standing` for `mob`, as the wire
    /// carries it: the mob's own standing, in the words of `mob/standing`.
    async fn own_standing(&self, mob: &MobId) -> Value {
        let answered = self
            .state()
            .mob_own_standing(mob)
            .await
            .unwrap_or_else(|error| {
                panic!("the surface answers the own standing of {mob}: {error}")
            });
        serde_json::to_value(&answered).expect("the own standing as the wire carries it")
    }
}

/// THE MOB'S OWN STANDING IS NEVER COMPOSED. `MobMcpState::mob_own_standing`
/// answers in the words of `mob/standing` for the asked mob alone: its actor
/// is asked once and no mob below it is read. A host gives it to a caller
/// who may not view the mobs below, so that this caller's answer does not
/// depend on them.
///
/// - A mob whose members own no mob: both reads answer the same bytes.
/// - A planner with a quiet helper mob: `mob/standing` composes `idle`; the
///   mob's own standing is `unknown` with exactly `owned_mob_members_unread`,
///   the mob's own counts and no mark.
/// - The same bytes while the helper mob's member runs a turn (`mob/standing`
///   composes `busy`) and while the helper mob is stopped (`mob/standing`
///   composes nothing).
/// - A console principal that is not the owner is refused by both reads,
///   with the same refusal.
#[tokio::test(flavor = "multi_thread")]
async fn the_mobs_own_standing_is_never_composed() {
    let scene = Scene::new().await;
    let launch = scene.launch();

    let at_rest = scene
        .stands(&launch, "mob/standing before any mob is owned", is_idle)
        .await;
    let own_at_rest = scene.own_standing(&launch).await;
    eprintln!("ROW the mob's own standing before any mob is owned: {own_at_rest}");
    assert_eq!(
        own_at_rest, at_rest,
        "a mob whose members own no mob: the same bytes from both reads"
    );

    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    let composed = scene
        .stands(&launch, "mob/standing, a quiet helper mob", is_idle)
        .await;
    assert_composed_idle(&composed, "a quiet helper mob");
    let own = scene.own_standing(&launch).await;
    eprintln!("ROW the mob's own standing, a quiet helper mob: {own}");
    assert_eq!(own, the_mobs_own_unknown(&launch), "a quiet helper mob");

    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    let held = scene
        .stands(
            &launch,
            "mob/standing, a turn held in the helper mob",
            is_busy,
        )
        .await;
    assert_composed_busy(&held, "a turn held in the helper mob");
    let own_beside_busy = scene.own_standing(&launch).await;
    eprintln!("ROW the mob's own standing, a turn held in the helper mob: {own_beside_busy}");
    assert_eq!(
        own_beside_busy, own,
        "the same answer while the helper mob is busy"
    );
    scene.ends_the_held_turn(work, spec).await;
    scene
        .stands(
            &launch,
            "mob/standing after the helper's turn ended",
            is_idle,
        )
        .await;

    // LATE: the helper mob's next observation is held. The composing read
    // waits for it and answers at its bound; the mob's own standing asks
    // the helper mob nothing, so it answers at once, with the same bytes.
    let (asked_below, release) = MobHandle::arm_idle_observation_test_gate(helper.clone());
    let composing = tokio::spawn({
        let state = Arc::clone(scene.state());
        let launch = launch.clone();
        async move { state.mob_standing(&launch).await }
    });
    tokio::time::timeout(SETTLE_BOUND, asked_below)
        .await
        .expect("the composing read asks the helper mob")
        .expect("the gate was armed");
    let asked_at = std::time::Instant::now();
    let own_beside_late = scene.own_standing(&launch).await;
    let took = asked_at.elapsed();
    eprintln!(
        "ROW the mob's own standing, the helper mob late (answered after {took:?}): \
         {own_beside_late}"
    );
    assert_eq!(
        own_beside_late, own,
        "the same answer while the helper mob is late"
    );
    assert!(
        took < Duration::from_secs(2),
        "the mob's own standing does not wait for a mob below: {took:?}"
    );
    let late = tokio::time::timeout(Duration::from_secs(20), composing)
        .await
        .expect("the composing read answers at its bound")
        .expect("join")
        .expect("the composing read answers");
    let late = serde_json::to_value(&late).expect("the late answer as the wire carries it");
    eprintln!("ROW mob/standing, the helper mob late: {late}");
    assert_eq!(
        late,
        json!({
            "mob_id": launch.as_str(),
            "standing": "unknown",
            "causes": ["observation_timed_out"],
        }),
        "the composing read ran into its bound"
    );
    drop(release);
    scene
        .stands(
            &launch,
            "mob/standing after the helper mob answered again",
            is_idle,
        )
        .await;

    scene
        .state()
        .mob_stop(&helper)
        .await
        .expect("stop the helper mob");
    scene
        .stays_unknown_with_the_cause(&launch, "mob/standing, the helper mob stopped")
        .await;
    let own_beside_stopped = scene.own_standing(&launch).await;
    eprintln!("ROW the mob's own standing, the helper mob stopped: {own_beside_stopped}");
    assert_eq!(
        own_beside_stopped, own,
        "the same answer while the helper mob is stopped"
    );
    scene
        .state()
        .mob_resume(&helper)
        .await
        .expect("resume the helper mob");
    scene
        .stands(
            &launch,
            "mob/standing after the helper mob resumed",
            is_idle,
        )
        .await;

    // The owner check is the first statement of both reads: a console
    // principal that is not the owner is refused, whatever the id names.
    let viewer = MobMcpState::new_in_memory_as(MobControlPrincipal::External(
        meerkat_core::auth::PrincipalId::new("own-standing-viewer").expect("principal"),
    ));
    let composed_refused = viewer
        .mob_standing(&launch)
        .await
        .expect_err("only the console owner reads a standing");
    let own_refused = viewer
        .mob_own_standing(&launch)
        .await
        .expect_err("only the console owner reads a mob's own standing");
    assert!(
        matches!(
            &own_refused,
            MobError::ScopeDenied(denial)
                if denial.required == ControlScope::List && denial.presented.is_empty()
        ),
        "{own_refused:?}"
    );
    assert_eq!(
        format!("{own_refused:?}"),
        format!("{composed_refused:?}"),
        "both reads refuse alike"
    );
    scene.fixture.teardown().await;
}

// ---------------------------------------------------------------------------
// The standing of named members (`MobMcpState::members_standing`)
// ---------------------------------------------------------------------------

impl Scene {
    /// The standing of the named members of `mob`, as text.
    async fn members_standing(&self, mob: &MobId, members: &[&str]) -> String {
        let members: Vec<AgentIdentity> = members
            .iter()
            .map(|member| AgentIdentity::from(*member))
            .collect();
        let answered = self
            .state()
            .members_standing(mob, &members)
            .await
            .unwrap_or_else(|error| panic!("the members' standing of {mob}: {error}"));
        serde_json::to_string(&answered).expect("the members' standing as text")
    }

    /// [`Self::members_standing`], asked until it is `wanted`.
    async fn members_stand(&self, mob: &MobId, members: &[&str], wanted: &str, when: &str) {
        let mut last = String::new();
        let waited = tokio::time::timeout(SETTLE_BOUND, async {
            loop {
                let answered = self.members_standing(mob, members).await;
                if answered == wanted {
                    break;
                }
                last = answered;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            waited.is_ok(),
            "{when}: the members' standing was never {wanted}; last answer: {last}"
        );
        eprintln!("ROW {when}: {members:?} {wanted}");
    }

    /// The named members read the same bytes, asked several times: the
    /// scene around them is one this read does not look at.
    async fn members_still_stand(&self, mob: &MobId, members: &[&str], wanted: &str, when: &str) {
        for _ in 0..5 {
            let answered = self.members_standing(mob, members).await;
            assert_eq!(answered, wanted, "{when}");
        }
        eprintln!("ROW {when}: {members:?} {wanted}");
    }
}

/// One named member read, quiet.
const ONE_IDLE: &str = r#"{"standing":"idle","members_read":1}"#;
/// One named member read, with work of its own.
const ONE_BUSY: &str = r#"{"standing":"busy","members_read":1}"#;

/// THE NAMED MEMBERS' STANDING MOVES ONLY WITH A NAMED MEMBER'S OWN WORK.
/// A host that shows a caller only the planner asks for the planner alone.
/// The answer is the same bytes, `idle` with one member read, through
/// everything the caller is not shown:
///
/// - the other member of the mob holding a turn;
/// - a quiet mob the planner created (a turn held in such a mob: the row
///   below);
/// - a member being seated under the planner's session, seated, and being
///   retired (the mob's own word is `busy` during the first and the last,
///   and `unknown` with `owned_mob_members_unread` in between);
/// - the mob's own work: a foreground owner holding the mob.
///
/// And it moves with the planner's own work: `busy` while an operation of
/// another kind stands open under its session (its own turn: the last
/// row). Asked for the other member, the answer is that member's.
#[tokio::test(flavor = "multi_thread")]
async fn the_named_members_standing_moves_only_with_a_named_members_own_work() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "the planner alone, at rest")
        .await;

    // The member that is not named holds a turn.
    let (work, spec) = scene.holds_a_turn_of(&launch, WORKER).await;
    scene
        .members_still_stand(
            &launch,
            &[PLANNER],
            ONE_IDLE,
            "the other member holds a turn",
        )
        .await;
    scene
        .members_stand(&launch, &[WORKER], ONE_BUSY, "asked for that member")
        .await;
    scene
        .members_stand(
            &launch,
            &[PLANNER, WORKER],
            r#"{"standing":"busy","members_read":2}"#,
            "asked for both",
        )
        .await;
    scene.ends_the_held_turn(work, spec).await;
    scene
        .members_stand(
            &launch,
            &[PLANNER, WORKER],
            r#"{"standing":"idle","members_read":2}"#,
            "both, the turn ended",
        )
        .await;

    // A mob the planner created, quiet (the row below holds a turn in it).
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    scene
        .own_observation_names_the_owned_members(&launch, 1, "the planner created a mob")
        .await;
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "a quiet mob below")
        .await;
    scene.destroys_its_mob(&launch, PLANNER, &helper).await;
    scene
        .stands(&launch, "mob/standing, the mob below destroyed", is_idle)
        .await;
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "the mob below destroyed")
        .await;

    // A member being seated under the planner's session, seated, and being
    // retired.
    let planner = scene.session_of(&launch, PLANNER).await;
    let registry = scene.registry_of(&planner).await;
    let child = SessionId::new();
    let member = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: member.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: planner.clone(),
            display_name: "a member being seated".to_string(),
            source_label: "members-standing-row".to_string(),
            operation_source: Some(OperationSource::session_child(child.clone())),
            child_session_id: Some(child),
            expect_peer_channel: false,
        })
        .expect("register the member's operation");
    let seating = scene
        .stands(&launch, "mob/standing, a member being seated", is_busy)
        .await;
    assert!(seating.get("composed").is_none(), "{seating}");
    scene
        .members_still_stand(&launch, &[PLANNER], ONE_IDLE, "a member being seated")
        .await;
    registry
        .provisioning_succeeded(&member)
        .expect("the member is seated");
    scene
        .stays_unknown_with_the_cause(&launch, "mob/standing, the member seated")
        .await;
    scene
        .members_still_stand(&launch, &[PLANNER], ONE_IDLE, "the member seated")
        .await;
    registry
        .request_retire(&member)
        .expect("the member's retirement starts");
    let retiring = scene
        .stands(&launch, "mob/standing, the member being retired", is_busy)
        .await;
    assert!(retiring.get("composed").is_none(), "{retiring}");
    scene
        .members_still_stand(&launch, &[PLANNER], ONE_IDLE, "the member being retired")
        .await;
    registry
        .mark_retired(&member)
        .expect("the member's retirement ends");
    scene
        .stands(&launch, "mob/standing, the member retired", is_idle)
        .await;

    // The mob's own work: a foreground owner holds the mob.
    let held = scene
        .state()
        .handle_for(&launch)
        .await
        .expect("the launch's handle")
        .acquire_owner()
        .expect("a foreground owner of the launch's mob");
    let owned = scene
        .stands(&launch, "mob/standing, a foreground owner", is_busy)
        .await;
    assert_eq!(owned["counts"]["foreground_owners"], json!(1), "{owned}");
    scene
        .members_still_stand(
            &launch,
            &[PLANNER],
            ONE_IDLE,
            "a foreground owner holds the mob",
        )
        .await;
    drop(held);

    // The planner's own work moves the word.
    let own_operation = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: own_operation.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: planner.clone(),
            display_name: "the planner's own operation".to_string(),
            source_label: "members-standing-row".to_string(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("register the planner's own operation");
    scene
        .members_stand(&launch, &[PLANNER], ONE_BUSY, "an operation of its own")
        .await;
    registry
        .provisioning_succeeded(&own_operation)
        .expect("the operation runs");
    registry
        .fail_operation(&own_operation, "the row ends it".to_string())
        .expect("the operation ends");
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "its operation ended")
        .await;
    scene.fixture.teardown().await;
}

/// A TURN HELD IN A MOB BELOW DOES NOT MOVE THE NAMED MEMBER'S STANDING.
/// The planner created a mob and a member of that mob holds a turn: the
/// mob's standing is `busy` with the mark, and the standing of the planner
/// alone is the same bytes as with no mob below.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_held_in_a_mob_below_does_not_move_the_named_members_standing() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "no mob below")
        .await;
    let helper = scene.owned_id("helper");
    scene
        .creates_a_mob(&launch, PLANNER, &helper, &["helper-one"])
        .await;
    let (work, spec) = scene.holds_a_turn_of(&helper, "helper-one").await;
    let busy = scene
        .stands(&launch, "mob/standing, a turn held below", is_busy)
        .await;
    assert_composed_busy(&busy, "a turn held below");
    scene
        .members_still_stand(
            &launch,
            &[PLANNER],
            ONE_IDLE,
            "a turn held in the mob below",
        )
        .await;
    scene.ends_the_held_turn(work, spec).await;
    scene.fixture.teardown().await;
}

/// THE NAMED MEMBERS' STANDING DOES NOT WAIT FOR THE MOB'S ACTOR. The
/// mob's next observation is held, and a read of the mob's standing waits
/// in it. The named members' standing answers at once, the same bytes as
/// before: it asks the mob's actor nothing. A name that is no member is
/// skipped, and a read that names no member of the mob says `unknown` with
/// no cause and no member read; a mob the host does not know reads
/// `absent`. A turn the planner itself holds reads `busy` for the planner
/// and leaves the other member's answer as it was.
#[tokio::test(flavor = "multi_thread")]
async fn the_named_members_standing_does_not_wait_for_the_mobs_actor() {
    let scene = Scene::new().await;
    let launch = scene.launch();
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "the planner alone, at rest")
        .await;

    let (asked, release) = MobHandle::arm_idle_observation_test_gate(launch.clone());
    let observing = tokio::spawn({
        let state = Arc::clone(scene.state());
        let launch = launch.clone();
        async move { state.mob_standing(&launch).await }
    });
    tokio::time::timeout(SETTLE_BOUND, asked)
        .await
        .expect("the read of the mob's standing asks the mob")
        .expect("the gate was armed");
    let asked_at = std::time::Instant::now();
    let answered = scene.members_standing(&launch, &[PLANNER]).await;
    let took = asked_at.elapsed();
    eprintln!("ROW the mob's observation held (answered after {took:?}): {answered}");
    assert_eq!(answered, ONE_IDLE);
    assert!(
        took < Duration::from_secs(2),
        "the named members' standing does not wait for the mob's actor: {took:?}"
    );
    drop(release);
    let _ = tokio::time::timeout(Duration::from_secs(20), observing).await;

    assert_eq!(
        scene
            .members_standing(&launch, &[PLANNER, "no-such-member"])
            .await,
        ONE_IDLE,
        "a name that is no member is skipped"
    );
    assert_eq!(
        scene.members_standing(&launch, &["no-such-member"]).await,
        r#"{"standing":"unknown","members_read":0}"#
    );
    assert_eq!(
        scene.members_standing(&launch, &[]).await,
        r#"{"standing":"unknown","members_read":0}"#
    );
    assert_eq!(
        scene
            .members_standing(&scene.owned_id("no-such-mob"), &[PLANNER])
            .await,
        r#"{"standing":"absent","members_read":0}"#
    );

    // The planner's own turn moves the word, and only for the planner.
    let (work, spec) = scene.holds_a_turn_of(&launch, PLANNER).await;
    scene
        .members_stand(&launch, &[PLANNER], ONE_BUSY, "a turn of its own")
        .await;
    scene
        .members_still_stand(&launch, &[WORKER], ONE_IDLE, "the other member meanwhile")
        .await;
    scene.ends_the_held_turn(work, spec).await;
    scene
        .members_stand(&launch, &[PLANNER], ONE_IDLE, "its turn ended")
        .await;
    scene.fixture.teardown().await;
}
