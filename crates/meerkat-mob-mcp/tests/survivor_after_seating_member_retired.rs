//! A member whose seating member is retired, on the state a host's surfaces
//! call: what a release by the host, a restart of the host, the respawn verb
//! and a plain retire do to it.
//!
//! The survivor is seated in a mob its host created, through
//! `MobHandle::spawn_spec_with_generated_owner_context` (the function the
//! member spawn tools end in), under the session of the seating member, so
//! the survivor's dispatches report to the seating member's operation
//! registry. The seating member is then retired through
//! `MobMcpState::mob_retire`, and a send to the survivor is refused
//! (`operation owner is retired`). Every row asserts that refusal first.
//!
//! The rows read the survivor's session and generation and its work, not
//! only the answer of the verb. Work A is done before the seating member's
//! retirement, work B is the refused send, and work C is sent after the verb.
//!
//! - The release row: the host releases the survivor
//!   (`MobMcpState::mob_release_member`) and work C wakes it. It keeps its
//!   session and generation and does work C once, with work A in its
//!   history.
//! - The runtime-backed release row: the same release on
//!   `CouncilFixture::new_runtime_backed`, the composition the product
//!   surfaces use.
//! - The created-mob rows: the seating member creates a mob with its own
//!   `mob_create` tool and seats the survivor in it with its own
//!   `mob_spawn_member` tool. Such a mob belongs to the session of the
//!   member that created it, and that session is archived by the retire.
//!   The host's release of the survivor keeps the survivor serving on its
//!   session and records, in the mob, that the host keeps the mob: its
//!   answer says so, the mob's journal holds one more event, and at the
//!   host's next start, and the one after, the mob stands and the survivor
//!   takes work on its session without another release. Without a release
//!   the mob is gone at the next start, and the survivor with it. The
//!   retire records nothing, and neither does a release while the creator
//!   is still seated. A mob the survivor itself created stands with it.
//! - The restart boundary row: after the releases of a survivor and of the
//!   member it seated, and a restart, nobody reports its work to another
//!   member, and each is on its session and generation and takes work.
//! - The chain rows: a release ends the released member's own operation
//!   registry, so a member it seated is refused from then on, also after
//!   the released member is woken, until the host releases that member too.
//!   Releasing the seated member first does not help: woken while the member
//!   that seated it is registered, it reports to that member again.
//! - The listing: the retire of the seating member and the release of a
//!   member answer the members whose dispatched work reported to it
//!   (`MobMcpState::mob_retire_reporting`,
//!   `MobMcpState::mob_release_member_reporting`), in its own mob and in a
//!   mob it created, and name nobody from a mob the caller may not list.
//!   The list acts on nothing: each member it names is refused until the
//!   host releases it.
//! - The scheduled rows: a schedule's occurrence that is due while the
//!   survivor's dispatches are refused is deferred for repair, not ended,
//!   and the model is asked nothing. The release replays nothing. When the
//!   occurrence is reclaimed after the release it is delivered, late and
//!   once; a further reclaim answers its recorded end. The next occurrence
//!   is delivered as usual. The rows enter `MobMcpScheduleHost` over the
//!   host's state; the schedule store and the driver's claim loop are not
//!   part of them.
//! - The driver rows: the same scheduled send through a `ScheduleDriver`
//!   that ticks over a schedule store, composed as the product's schedule
//!   host composes it, with a 1 s claim lease where the product's is 60 s.
//!   Each attempt records its dispatch and is deferred; the driver claims
//!   the occurrence again when the attempt's lease has lapsed. With the
//!   release inside the occurrence's misfire window the next attempt
//!   delivers it, once. With a window that closes first, the occurrence is
//!   claimed five times in all and then ends `delivery_failed` with the
//!   failure class `lease_lost`, the model asked nothing; a release after
//!   that delivers nothing. With a restart of the host after the first
//!   refused attempt, the schedule store kept, the reclaim delivers it once
//!   without a release, because the restart alone ends the refusal. The
//!   rows show these settings only: how late a delivery can be depends on
//!   the lease, the window, the tick pacing and how long a host is down.
//! - The restart row: the same outcome after a restart of the host.
//! - The respawn row: a new member life, on a new session and the next
//!   generation, does work C without work A in its request.
//! - The retire row: the survivor is gone and work C is refused.
//!
//! Work B, the refused send, reaches the model in no row: nothing replays
//! it.
//!
//! The host is `CouncilFixture::new` unless a row says otherwise: a
//! `MobMcpState` over a persistent session service that supplies its own
//! runtime, with a scripted model. The restart is
//! `CouncilFixture::restart_cold_with`: a clean shutdown, with the runtime
//! store kept as the same in-memory object. Only the created-mob row
//! exercises the agent's mob tools; the other rows make the seat those tools
//! make. A turn in flight at the verb is covered by
//! `survivor_work_running_at_the_retire.rs`.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat::surface::{
    ScheduledEventDispatch, ScheduledPromptDispatch, SharedScheduleTargetAdapter,
    SurfaceScheduleMobHost, SurfaceScheduleSessionHost,
};
use meerkat::{
    CreateScheduleRequest, DeliveryDispatch, DeliveryReceiptStage, DeliveryTerminal,
    ExistingDelivery, ExistingDeliveryAnswer, IdentityTargetBinding, IntervalTriggerSpec,
    MemoryScheduleStore, MisfirePolicy, MissingTargetPolicy, MobTargetBinding, Occurrence,
    OccurrenceFailureClass, OccurrenceOrdinal, OccurrencePhase, OverlapPolicy, Schedule,
    ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig,
    ScheduleService, ScheduleStore, ScheduledMobAction, ScheduledSessionAction,
    SessionMaterializationSpec, SessionTargetBinding, TargetBinding, TargetProbeOutcome,
    TriggerSpec,
};
use meerkat_client::LlmRequest;
use meerkat_contracts::{MobKeepNotRecordedReason as KeepReason, MobReleaseOutcome as Word};
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, ContentInput, HandlingMode, SessionId};
use meerkat_mob::KeepAppendFaultForTest as KeepFault;
use meerkat_mob::{
    AgentIdentity, MobDefinition, MobError, MobId, MobRuntimeMode, ProfileBinding, ProfileName,
    SpawnMemberSpec,
};
use meerkat_mob_mcp::{
    AgentMobToolSurface, ConditionedRelease, MobMcpScheduleHost, MobMcpState, MobMemberRelease,
};
use serde_json::json;
use support::{CouncilFixture, ScriptedTurn};

/// The profile both members are seated under.
const ROLE: &str = "participant";
/// The member that seats the survivor and is then retired.
const SEATING: &str = "seating";
/// The member seated under the seating member's session.
const SURVIVOR: &str = "survivor";
/// A member the survivor itself seats, under the survivor's session.
const SECOND: &str = "second";
/// What every work mark starts with.
const WORK: &str = "QUAL-WORK-";
/// What every reply mark starts with.
const DONE: &str = "QUAL-DONE-";
/// The seating member's own first turn.
const WORK_P: &str = "QUAL-WORK-P";
/// Work the survivor does before the seating member is retired.
const WORK_A: &str = "QUAL-WORK-A";
/// The send refused after the seating member is retired.
const WORK_B: &str = "QUAL-WORK-B";
/// Work sent after the verb.
const WORK_C: &str = "QUAL-WORK-C";
/// The model's reply to the seating member's first turn.
const DONE_P: &str = "QUAL-DONE-P";
/// The model's reply to work A.
const DONE_A: &str = "QUAL-DONE-A";
/// The model's reply to work C.
const DONE_C: &str = "QUAL-DONE-C";
/// The released text of the refusal.
const REFUSAL: &str = "operation owner is retired";

type PersistentService = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// The bound of every wait on a verb or a send.
fn bound() -> Duration {
    Duration::from_mins(1)
}

/// The text of every model request, in order, over both lifetimes of a host.
type Requests = Arc<Mutex<Vec<String>>>;

/// The reply to a request: the reply mark of the latest work it holds.
fn reply_for(text: &str) -> String {
    let tag = text.rfind(WORK).map_or("P", |at| {
        let tag = &text[at + WORK.len()..];
        let end = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        &tag[..end]
    });
    format!("{DONE}{tag}")
}

/// A model that records each request and answers with the mark of the
/// latest work the request holds.
fn script(requests: Requests) -> impl Fn(&LlmRequest) -> ScriptedTurn + Send + Sync + 'static {
    move |request: &LlmRequest| {
        let text = format!("{:?}", request.messages);
        let reply = reply_for(&text);
        requests.lock().expect("the requests lock").push(text);
        ScriptedTurn::Text(reply)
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

/// How a verb answered within the bound.
async fn answer_of<T, E: std::fmt::Debug>(verb: impl Future<Output = Result<T, E>>) -> String {
    match tokio::time::timeout(bound(), verb).await {
        Ok(Ok(_)) => "ok".to_string(),
        Ok(Err(error)) => format!("error ({error:?})"),
        Err(_) => "no answer within the bound".to_string(),
    }
}

/// A value a row prints, or `none`.
fn shown<T: std::fmt::Display>(value: Option<&T>) -> String {
    value.map_or_else(|| "none".to_string(), ToString::to_string)
}

/// Whether three readings hold one value.
fn same<T: PartialEq>(first: Option<&T>, second: Option<&T>, third: Option<&T>) -> bool {
    first.is_some() && first == second && first == third
}

/// How a send through `MobMcpState::mob_member_send` was answered.
enum Sent {
    Admitted,
    Refused(String),
    NoAnswer,
}

impl Sent {
    fn label(&self) -> String {
        match self {
            Self::Admitted => "admitted".to_string(),
            Self::Refused(text) => format!("refused ({text})"),
            Self::NoAnswer => "no answer within the bound".to_string(),
        }
    }

    /// How long a row waits for the work of this send to reach the model.
    fn wait(&self) -> Duration {
        match self {
            Self::Admitted => Duration::from_secs(30),
            Self::Refused(_) | Self::NoAnswer => Duration::ZERO,
        }
    }
}

/// What the host reads of the survivor's seat.
struct Seat {
    session: Option<SessionId>,
    generation: Option<String>,
    status: String,
}

/// What a row read, for the row that asserts.
struct Observed {
    same_session: bool,
    same_generation: bool,
    admitted: bool,
    with_c: usize,
    with_a: bool,
    with_b: usize,
    seated: bool,
    seating_seated: bool,
}

/// A host whose mob holds the survivor after its seating member's
/// retirement.
struct Host {
    fixture: CouncilFixture,
    /// The mob the survivor is seated in.
    mob: MobId,
    /// The mob the seating member is seated in: the same mob, except where
    /// the seating member created the survivor's mob.
    parent: MobId,
    requests: Requests,
}

/// One call of `tool` on an agent mob tool surface.
async fn call(
    tools: &AgentMobToolSurface,
    tool: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw args");
    let outcome = tools
        .dispatch(ToolCallView {
            id: "seating-call",
            name: tool,
            args: &raw,
        })
        .await
        .unwrap_or_else(|error| panic!("setup: {tool}: {error:?}"));
    serde_json::from_str(&outcome.result.text_content())
        .unwrap_or_else(|_| json!(outcome.result.text_content()))
}

impl Host {
    /// A host with one mob its host created and the seating member, which
    /// has run one turn.
    async fn open(fixture: CouncilFixture, requests: Requests) -> Self {
        let mob = fixture.source_mob_id();
        let mut profile = support::participant_profile(ROLE);
        profile.external_addressable = true;
        let mut definition = MobDefinition::explicit(mob.clone());
        definition.profiles.insert(
            ProfileName::from(ROLE),
            ProfileBinding::Inline(Box::new(profile)),
        );
        fixture.seed_source_mob_from(definition, &[SEATING]).await;
        let host = Self {
            fixture,
            parent: mob.clone(),
            mob,
            requests,
        };
        host.done(SEATING, WORK_P, DONE_P).await;
        host
    }

    /// Seat `member` in the survivor's mob through
    /// `MobHandle::spawn_spec_with_generated_owner_context`, under the
    /// session of `owner`.
    async fn seat_under(&self, member: &str, owner: &str) {
        let owner = self.session_of(owner).await;
        let handle = self.state().handle_for(&self.mob).await;
        let handle = handle.expect("setup: the mob is hosted");
        let mut spec = SpawnMemberSpec::new(ROLE, member);
        spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
        let spawning = handle.spawn_spec_with_generated_owner_context(spec, owner);
        tokio::time::timeout(bound(), spawning)
            .await
            .expect("setup: the spawn answers within the bound")
            .expect("setup: the member is seated under its seating member's session");
    }

    /// Retire the seating member through
    /// `MobMcpState::mob_retire_reporting`, assert that its answer names the
    /// survivor as the member that reported its work to it, and assert that
    /// a send of work B to the survivor is then refused as its operation
    /// owner being retired.
    async fn retire_seating(&self) {
        let seating = AgentIdentity::from(SEATING);
        let retiring = self.state().mob_retire_reporting(&self.parent, seating);
        let reporting = tokio::time::timeout(bound(), retiring)
            .await
            .expect("setup: the retire of the seating member answers within the bound")
            .expect("setup: the seating member is retired");
        assert_eq!(
            reporting,
            vec![(self.mob.clone(), AgentIdentity::from(SURVIVOR))],
            "the retire's answer names the survivor, which reported its work to the retired member"
        );

        let refused = self.send(SURVIVOR, WORK_B).await;
        let answer = refused.label();
        assert!(
            matches!(&refused, Sent::Refused(text) if text.contains(REFUSAL)),
            "the survivor is not refused for its retired operation owner: work B was {answer}"
        );
    }

    /// The host most rows start from, on `fixture`: the seating member
    /// seated the survivor under its own session, the survivor did work A,
    /// the seating member was retired, and a send of work B to the survivor
    /// was refused.
    async fn between_on(fixture: CouncilFixture, requests: Requests) -> Self {
        let host = Self::open(fixture, requests).await;
        host.seat_under(SURVIVOR, SEATING).await;
        host.done(SURVIVOR, WORK_A, DONE_A).await;
        host.retire_seating().await;
        host
    }

    /// [`Self::between_on`] over a persistent session service that supplies
    /// its own runtime.
    async fn between() -> Self {
        let requests = Requests::default();
        let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
        Self::between_on(fixture, requests).await
    }

    /// The host of [`Self::between`] with the seating member released by the
    /// host instead of retired: the seating member seated the survivor under
    /// its own session, the survivor did work A, the host released the
    /// seating member, whose answer names the survivor, and a send of work B
    /// to the survivor was refused. The seating member stays seated.
    async fn between_seating_released() -> Self {
        let requests = Requests::default();
        let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
        let host = Self::open(fixture, requests).await;
        host.seat_under(SURVIVOR, SEATING).await;
        host.done(SURVIVOR, WORK_A, DONE_A).await;
        let released = host.release_reporting(SEATING).await;
        assert_eq!(
            released.reporting_members,
            vec![(host.mob.clone(), AgentIdentity::from(SURVIVOR))],
            "the release's answer names the survivor, which reported its work to the released member"
        );
        let refused = host.send(SURVIVOR, WORK_B).await;
        let answer = refused.label();
        assert!(
            matches!(&refused, Sent::Refused(text) if text.contains(REFUSAL)),
            "the survivor is not refused for its released operation owner: work B was {answer}"
        );
        host
    }

    /// [`Self::between_on`] over the runtime-backed composition the product
    /// surfaces use.
    async fn between_runtime_backed() -> Self {
        let requests = Requests::default();
        let fixture = CouncilFixture::new_runtime_backed(script(Arc::clone(&requests)));
        Self::between_on(fixture, requests).await
    }

    /// The seating member creates a mob with its own `mob_create` and seats
    /// the survivor in it with its own `mob_spawn_member`, the way an agent
    /// does; the survivor does work A.
    async fn in_a_created_mob() -> Self {
        let requests = Requests::default();
        let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
        let mut host = Self::open(fixture, requests).await;
        let seating = host.session_of(SEATING).await;
        let created = format!("created-{}", host.fixture.scope);
        let answer = call(
            &host.tools_of(&seating),
            "mob_create",
            json!({ "definition": {
                "id": created,
                "profiles": { ROLE: {
                    "model": "claude-sonnet-4-5",
                    "tools": { "comms": true },
                    "peer_description": "worker",
                    "external_addressable": true,
                    "runtime_mode": "turn_driven"
                } }
            } }),
        )
        .await;
        assert_eq!(answer["mob_id"], created, "setup: mob_create: {answer}");
        call(
            &host.tools_of(&seating),
            "mob_spawn_member",
            json!({
                "mob_id": created,
                "profile": ROLE,
                "member_id": SURVIVOR,
                "runtime_mode": "turn_driven"
            }),
        )
        .await;
        host.mob = MobId::from(created.as_str());
        host.done(SURVIVOR, WORK_A, DONE_A).await;
        host
    }

    /// [`Self::in_a_created_mob`], with the seating member then retired and
    /// a send of work B to the survivor refused.
    async fn between_in_a_created_mob() -> Self {
        let host = Self::in_a_created_mob().await;
        assert_eq!(
            host.reporting_to(SEATING).await,
            vec![(host.mob.clone(), AgentIdentity::from(SURVIVOR))],
            "the survivor, in the mob the seating member created, reports to the seating member"
        );
        host.retire_seating().await;
        host
    }

    /// The members whose dispatched work reports to `member`, as the owner
    /// reads them (`MobMcpState::mob_members_reporting_to`).
    async fn reporting_to(&self, member: &str) -> Vec<(MobId, AgentIdentity)> {
        let identity = AgentIdentity::from(member);
        self.state()
            .mob_members_reporting_to(self.mob_of(member), &identity)
            .await
            .expect("the read of the reporting members answers")
    }

    /// Release `member` through `MobMcpState::mob_release_member_reporting`,
    /// once it is idle: what the release answers.
    async fn release_reporting(&self, member: &str) -> MobMemberRelease {
        let identity = AgentIdentity::from(member);
        let released = tokio::time::timeout(bound(), async {
            loop {
                let releasing = self
                    .state()
                    .mob_release_member_reporting(self.mob_of(member), &identity);
                match releasing.await {
                    Ok(released) => break released,
                    Err(MobError::LifecycleOperationPending { .. }) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    Err(error) => panic!("the release of {member}: {error}"),
                }
            }
        })
        .await;
        released.unwrap_or_else(|_| panic!("the release of {member} is admitted once it is idle"))
    }

    /// [`Self::release_reporting`], answering what the release answered, an
    /// error included. With `expected` the release is the conditioned one:
    /// of the member only while it is on that session.
    async fn release_answering(
        &self,
        member: &str,
        expected: Option<&SessionId>,
    ) -> Result<MobMemberRelease, MobError> {
        let identity = AgentIdentity::from(member);
        let released = tokio::time::timeout(bound(), async {
            loop {
                let releasing = self.state().mob_release_member_expecting(
                    self.mob_of(member),
                    &identity,
                    expected,
                );
                match releasing.await {
                    Err(MobError::LifecycleOperationPending { .. }) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    answer => break answer,
                }
            }
        })
        .await;
        released.unwrap_or_else(|_| panic!("the release of {member} is admitted once it is idle"))
    }

    /// The agent mob tools of `session` as its next build holds them.
    fn tools_of(&self, session: &SessionId) -> AgentMobToolSurface {
        AgentMobToolSurface::new(
            Arc::clone(self.state()),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("generated create-only authority"),
            "claude-sonnet-4-5".to_string(),
            session.clone(),
            None,
            None,
            None,
        )
    }

    /// The mob `member` is seated in.
    fn mob_of(&self, member: &str) -> &MobId {
        if member == SEATING {
            &self.parent
        } else {
            &self.mob
        }
    }

    /// Release `member` through `MobMcpState::mob_release_member`, once it
    /// is idle.
    async fn release(&self, member: &str) {
        let identity = AgentIdentity::from(member);
        let released = tokio::time::timeout(bound(), async {
            loop {
                let releasing = self
                    .state()
                    .mob_release_member(self.mob_of(member), &identity);
                match releasing.await {
                    Ok(()) => break,
                    Err(MobError::LifecycleOperationPending { .. }) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    Err(error) => panic!("the release of {member}: {error}"),
                }
            }
        })
        .await;
        released.unwrap_or_else(|_| panic!("the release of {member} is admitted once it is idle"));
    }

    fn state(&self) -> &Arc<MobMcpState> {
        &self.fixture.state
    }

    /// The session `member` is bound to.
    async fn session_of(&self, member: &str) -> SessionId {
        let member = AgentIdentity::from(member);
        let state = self.state();
        let mob = self.mob_of(member.as_str());
        let resolving = state.mob_resolve_bridge_session_id(mob, &member);
        let session = resolving.await;
        session
            .expect("setup: resolve the member's session")
            .expect("setup: the member is bound to a session")
    }

    /// One send of `work` to `member` through `MobMcpState::mob_member_send`.
    async fn send(&self, member: &str, work: &str) -> Sent {
        let mob = self.mob_of(member);
        let member = AgentIdentity::from(member);
        let content = ContentInput::Text(work.to_string());
        let state = self.state();
        let call = state.mob_member_send(mob, member, content, HandlingMode::Queue, None);
        match tokio::time::timeout(bound(), call).await {
            Ok(Ok(_)) => Sent::Admitted,
            Ok(Err(error)) => Sent::Refused(error.to_string()),
            Err(_) => Sent::NoAnswer,
        }
    }

    /// A send the setup needs admitted and done: the model answered a
    /// request that holds `work`, and the session of `member` stored `reply`.
    async fn done(&self, member: &str, work: &str, reply: &str) {
        let sent = self.send(member, work).await;
        let answer = sent.label();
        assert!(
            matches!(sent, Sent::Admitted),
            "setup: the send of {work} to {member} was {answer}"
        );
        self.await_request(work, bound()).await;
        let held = !self.requests_holding(work).is_empty();
        assert!(held, "setup: no model request holds {work}");
        let session = self.session_of(member).await;
        assert!(
            self.stored_within(&session, reply, bound()).await,
            "setup: the session of {member} did not store the reply to {work}"
        );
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

    /// Wait, up to `wait`, for a model request that holds `work`.
    async fn await_request(&self, work: &str, wait: Duration) {
        let deadline = std::time::Instant::now() + wait;
        while self.requests_holding(work).is_empty() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    /// Wait, up to `wait`, until the stored messages of `session` hold `text`.
    async fn stored_within(&self, session: &SessionId, text: &str, wait: Duration) -> bool {
        let deadline = std::time::Instant::now() + wait;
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

    /// What the host reads of the survivor's seat now.
    async fn seat(&self) -> Seat {
        self.seat_of(SURVIVOR).await
    }

    /// What the host reads of the seat of `member` now.
    async fn seat_of(&self, member: &str) -> Seat {
        let mob = self.mob_of(member);
        let survivor = AgentIdentity::from(member);
        let state = self.state();
        let resolving = state.mob_resolve_bridge_session_id(mob, &survivor);
        let session = resolving.await.ok().flatten();
        let entry = match state.handle_for(mob).await {
            Ok(handle) => handle.get_member(&survivor).await.ok().flatten(),
            Err(_) => None,
        };
        let generation = entry.map(|entry| format!("{:?}", entry.generation));
        let status = match state.mob_member_status(mob, &survivor).await {
            Ok(snapshot) => format!("{:?}", snapshot.status),
            Err(error) => format!("no status ({error})"),
        };
        Seat {
            session,
            generation,
            status,
        }
    }

    /// Whether the roster holds the seating member.
    async fn seating_seated(&self) -> bool {
        let seating = AgentIdentity::from(SEATING);
        match self.state().handle_for(&self.parent).await {
            Ok(handle) => matches!(handle.get_member(&seating).await, Ok(Some(_))),
            Err(_) => false,
        }
    }

    /// What a row reads after its verb, printed as one line named `row`: the
    /// survivor's seat after the verb and after work C, whether the session
    /// it had before is still read, and what became of work C.
    async fn read(&self, row: &str, answer: &str, before: &Seat) -> Observed {
        let earlier = before
            .session
            .as_ref()
            .expect("setup: the survivor is bound to a session");
        let after = self.seat().await;
        let earlier_read = stored_text(self.fixture.service.as_ref(), earlier).await;
        let earlier_read = earlier_read.is_some();
        let seating_seated = self.seating_seated().await;

        let sent = self.send(SURVIVOR, WORK_C).await;
        let wait = sent.wait();
        let admitted = matches!(sent, Sent::Admitted);
        let sent = sent.label();
        self.await_request(WORK_C, wait).await;
        let last = self.seat().await;
        let stored = match &last.session {
            Some(session) => self.stored_within(session, DONE_C, wait).await,
            None => false,
        };
        let holding = self.requests_holding(WORK_C);
        let with_c = holding.len();
        let with_a = holding.iter().any(|text| text.contains(WORK_A));
        let with_b = holding.iter().any(|text| text.contains(WORK_B));
        let b_total = self.requests_holding(WORK_B).len();

        let same_session = same(
            before.session.as_ref(),
            after.session.as_ref(),
            last.session.as_ref(),
        );
        let same_generation = same(
            before.generation.as_ref(),
            after.generation.as_ref(),
            last.generation.as_ref(),
        );
        let mob = self.mob.as_str();
        let s0 = shown(before.session.as_ref());
        let s1 = shown(after.session.as_ref());
        let s2 = shown(last.session.as_ref());
        let g0 = shown(before.generation.as_ref());
        let g1 = shown(after.generation.as_ref());
        let g2 = shown(last.generation.as_ref());
        let state = &after.status;
        println!(
            "{row} | mob {mob} | verb: {answer} | session before={s0} after_verb={s1} \
             after_send={s2} same={same_session} | generation before={g0} after_verb={g1} \
             after_send={g2} same={same_generation} | state before send C={state} | earlier \
             session read={earlier_read} | seating member seated={seating_seated} | send C: \
             {sent} | requests holding C={with_c}, with A={with_a}, with B={with_b} | requests \
             holding B={b_total} | reply to C stored={stored}"
        );
        Observed {
            same_session,
            same_generation,
            admitted,
            with_c,
            with_a,
            with_b: b_total,
            seated: last.generation.is_some(),
            seating_seated,
        }
    }

    /// Destroy the host's mobs, within the bound.
    async fn finish(self) {
        let _ = tokio::time::timeout(bound(), self.fixture.teardown()).await;
    }
}

/// The journal of `mob`: how many rows it holds, and how many of them
/// record that the host keeps the mob past the archive of its owner session.
/// The events are the host's own event read; the keep is a host's record in
/// the journal, which the event read does not answer, so the records are
/// read from the mob's store file ([`keep_records_of`]).
async fn journal(host: &Host, mob: &MobId) -> (usize, usize) {
    let events = host
        .state()
        .mob_events(mob, 0, 100_000)
        .await
        .expect("the mob's journal is read");
    let kept = keep_records_of(host, mob);
    (events.len() + kept, kept)
}

/// How many rows of the journal in the store file of `mob` are the record
/// that the host keeps the mob: the stored rows whose type tag is the
/// record's. A mob with no store file has none.
fn keep_records_of(host: &Host, mob: &MobId) -> usize {
    let Some(path) = host.state().persistent_mob_store_path(mob) else {
        return 0;
    };
    let Ok(store) = meerkat_sqlite::Connection::open(&path) else {
        return 0;
    };
    let Ok(mut rows) = store.prepare("SELECT event_json FROM mob_events ORDER BY cursor") else {
        return 0;
    };
    let Ok(rows) = rows.query_map((), |row| row.get::<_, Vec<u8>>(0)) else {
        return 0;
    };
    rows.filter_map(Result::ok)
        .filter_map(|stored| serde_json::from_slice::<serde_json::Value>(&stored).ok())
        .filter(|stored| stored["event"]["kind"]["type"] == "mob_owner_archive_cleanup_cleared")
        .count()
}

/// A start of the host over the same stores.
async fn restart(host: &mut Host) {
    let relaunch = script(Arc::clone(&host.requests));
    host.fixture
        .restart_cold_with(relaunch, |state, _| state)
        .await;
}

/// `member` stands as it did at `before`: the same session and generation,
/// and `work`, sent with no release, is admitted and done once, in a request
/// that holds each of `earlier`. Answers the line a row prints.
async fn stands(host: &Host, member: &str, before: &Seat, work: &str, earlier: &[&str]) -> String {
    let now = host.seat_of(member).await;
    assert_eq!(
        now.session, before.session,
        "{member} is on the session it had"
    );
    assert_eq!(
        now.generation, before.generation,
        "{member} is at the generation it had"
    );
    let reply = work.replace(WORK, DONE);
    host.done(member, work, &reply).await;
    let holding = host.requests_holding(work);
    assert_eq!(holding.len(), 1, "one model request holds {work}");
    for earlier in earlier {
        assert!(
            holding[0].contains(earlier),
            "the request for {work} holds {earlier}"
        );
    }
    format!(
        "{member}: session {} generation {} | {work} admitted, requests holding it=1",
        shown(now.session.as_ref()),
        shown(now.generation.as_ref())
    )
}

/// What the release and the restart rows assert: the survivor keeps its
/// session and its generation, work C is admitted and done once with work A
/// in the history of its request, and the seating member stays retired.
fn assert_kept(read: &Observed, after: &str) {
    assert!(
        read.same_session,
        "the survivor keeps its session over {after}"
    );
    assert!(
        read.same_generation,
        "the survivor keeps its generation over {after}"
    );
    assert!(read.admitted, "work C is admitted after {after}");
    assert_eq!(read.with_c, 1, "one model request holds work C");
    assert!(read.with_a, "the request for work C holds work A");
    assert_eq!(read.with_b, 0, "no model request holds the refused work B");
    assert!(
        !read.seating_seated,
        "the seating member stays retired over {after}"
    );
}

/// The release of the survivor of `host`, read as `row` and asserted: the
/// release answers, the survivor keeps its session and its generation, and
/// work C sent after it wakes the survivor and is done once, with work A in
/// the history of the request.
async fn release_kept(host: &Host, row: &str) {
    let before = host.seat().await;

    let survivor = AgentIdentity::from(SURVIVOR);
    let releasing = host.state().mob_release_member(&host.mob, &survivor);
    let answer = answer_of(releasing).await;

    let read = host.read(row, &answer, &before).await;
    assert_eq!(answer, "ok", "the release answers");
    assert_kept(&read, "the release");
}

/// A release by the host: the survivor keeps its session and its generation,
/// and work C sent after the release wakes it and is done once, with work A
/// in the history of the request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_by_the_host_of_a_survivor_whose_seating_member_is_retired() {
    let host = Host::between().await;
    release_kept(&host, "SURVIVOR RELEASE").await;
    host.finish().await;
}

/// The same release on the runtime-backed composition the product surfaces
/// use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_by_the_host_on_the_runtime_backed_composition() {
    let host = Host::between_runtime_backed().await;
    release_kept(&host, "SURVIVOR RELEASE, RUNTIME BACKED").await;
    host.finish().await;
}

/// A survivor the agent tools seated, in a mob its seating member created
/// with `mob_create`. The retire of the seating member records nothing in
/// that mob. The host's release of the survivor keeps it serving on its
/// session and records that the host keeps the mob: the answer says so and
/// the mob's journal holds one more event. A second release records nothing
/// more. At the host's next start, and at the one after, the mob stands and
/// the survivor takes work on its session with no other release.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_of_a_survivor_in_a_mob_its_seating_member_created() {
    let mut host = Host::between_in_a_created_mob().await;
    let before = host.seat().await;
    let created = host.mob.clone();
    let after_retire = journal(&host, &created).await;

    let released = host.release_reporting(SURVIVOR).await;
    let after_release = journal(&host, &created).await;
    // The release row once more: its release answers ok and keeps the
    // survivor; it records nothing a second time.
    release_kept(&host, "SURVIVOR RELEASE, CREATED MOB").await;
    let again = host.release_reporting(SURVIVOR).await;
    let after_second = journal(&host, &created).await;

    restart(&mut host).await;
    let hosted_first = host.state().handle_for(&created).await.is_ok();
    let first = stands(&host, SURVIVOR, &before, "QUAL-WORK-D", &[WORK_A, WORK_C]).await;
    let reporting = host.reporting_to(SURVIVOR).await;
    restart(&mut host).await;
    let hosted_second = host.state().handle_for(&created).await.is_ok();
    let second = stands(
        &host,
        SURVIVOR,
        &before,
        "QUAL-WORK-E",
        &[WORK_A, WORK_C, "QUAL-WORK-D"],
    )
    .await;
    let in_the_end = journal(&host, &created).await;
    println!(
        "SURVIVOR CREATED MOB | journal (rows, kept) after the retire: {after_retire:?} | \
         release answered mob_kept={} | after the release: {after_release:?} | second release \
         answered mob_kept={} | after it: {after_second:?} | after two starts: {in_the_end:?}",
        released.mob_kept, again.mob_kept
    );
    println!(
        "SURVIVOR CREATED MOB, NEXT START | mob hosted={hosted_first} | {first} | SECOND START | \
         mob hosted={hosted_second} | {second}"
    );
    host.finish().await;
    assert_eq!(after_retire.1, 0, "the retire recorded no keep");
    assert!(
        released.mob_kept,
        "the release answers that it kept the mob"
    );
    assert_eq!(
        after_release,
        (after_retire.0 + 1, 1),
        "the release wrote one event, the one that records the keep"
    );
    assert!(!again.mob_kept, "a second release has nothing to record");
    assert_eq!(after_second, after_release, "and writes nothing");
    assert!(hosted_first, "the mob stands at the host's next start");
    assert!(hosted_second, "and at the one after");
    assert!(
        reporting.is_empty(),
        "nobody reports to the survivor after the start"
    );
    assert_eq!(in_the_end, after_release, "the starts wrote nothing");
}

/// The control: the same survivor with no release before the host's next
/// start. The mob its retired member created is gone, and a send to the
/// survivor answers that the mob is not found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_survivor_in_a_created_mob_that_no_host_released_is_gone_at_the_next_start() {
    let mut host = Host::between_in_a_created_mob().await;
    restart(&mut host).await;
    let hosted = host.state().handle_for(&host.mob).await.is_ok();
    let sent = host.send(SURVIVOR, "QUAL-WORK-D").await;
    let answer = sent.label();
    // A release after the start that ended the mob. A one-shot
    // `rkat mob release` runs such a start itself before it releases; when
    // that start reads the creator's session as archived, this is what the
    // command's release meets (the binary itself is not run here).
    let released = host.release_answering(SURVIVOR, None).await;
    println!(
        "SURVIVOR CREATED MOB, NO RELEASE, NEXT START | mob hosted={hosted} | send: {answer} | a \
         release after that start: {}",
        release_shown(&released)
    );
    host.finish().await;
    assert!(
        !hosted,
        "the mob its retired member created ends at the host's next start"
    );
    let refused = released.expect_err("a release after that start finds no mob");
    assert_eq!(variant_of(&refused), "MobNotFound");
    assert!(
        matches!(&sent, Sent::Refused(text) if text.contains("mob not found")),
        "a send to the survivor after that start answers that the mob is not found: {answer}"
    );
}

/// A release while the member that created the mob is still seated records
/// nothing: the answer says the mob was not kept and the mob's journal is
/// unchanged. The mob stands across a start because its creator's session
/// is not archived.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_in_a_created_mob_whose_creator_is_seated_records_nothing() {
    let mut host = Host::in_a_created_mob().await;
    let created = host.mob.clone();
    let before = journal(&host, &created).await;
    let released = host.release_reporting(SURVIVOR).await;
    let after = journal(&host, &created).await;
    // A mob the host created records nothing either.
    let parent = host.parent.clone();
    let parent_before = journal(&host, &parent).await;
    let seating_released = host.release_reporting(SEATING).await;
    let parent_after = journal(&host, &parent).await;
    restart(&mut host).await;
    let hosted = host.state().handle_for(&created).await.is_ok();
    println!(
        "CREATOR SEATED | release answered mob_kept={} | journal (rows, kept) before: \
         {before:?} after: {after:?} | host-created mob: mob_kept={} before: {parent_before:?} \
         after: {parent_after:?} | created mob hosted after a start={hosted}",
        released.mob_kept, seating_released.mob_kept
    );
    host.finish().await;
    assert!(!released.mob_kept, "nothing to keep: the creator is seated");
    assert_eq!(after, before, "the release wrote nothing");
    assert_eq!(after.1, 0, "and the journal records no keep");
    assert!(
        !seating_released.mob_kept,
        "a mob the host created is not kept by a release"
    );
    assert_eq!(parent_after, parent_before, "and its journal is unchanged");
    assert!(
        hosted,
        "the created mob stands while its creator's session is not archived"
    );
}

/// The journal of `mob` when the host reads it: `(rows, keep records)`, as
/// [`journal`] counts them, or none when the read is refused.
async fn journal_read(host: &Host, mob: &MobId) -> Option<(usize, usize)> {
    let events = host.state().mob_events(mob, 0, 100_000).await.ok()?;
    let kept = keep_records_of(host, mob);
    Some((events.len() + kept, kept))
}

/// The journal in the store file of `mob`, read without the mob's actor:
/// `(rows, keep records)`, or none when the file is gone or unreadable.
async fn journal_in_store(host: &Host, mob: &MobId) -> Option<(usize, usize)> {
    let path = host.state().persistent_mob_store_path(mob)?;
    let page = meerkat_mob::MobStorage::read_stored_events(&path, 0, 100_000)
        .await
        .ok()?;
    let kept = keep_records_of(host, mob);
    Some((page.events().len() + kept, kept))
}

/// Whether the session of a seat is materialized in this process.
async fn live(host: &Host, seat: &Seat) -> bool {
    match &seat.session {
        Some(session) => {
            host.fixture
                .service
                .live_session_actor_registered(session)
                .await
        }
        None => false,
    }
}

/// The variant name of `error`, from its `Debug` form.
fn variant_of(error: &MobError) -> String {
    format!("{error:?}")
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect()
}

/// An error a verb answered, as a row prints it: its variant (and the one it
/// shares, when it is a shared lifecycle failure), wire code, failure class,
/// the kind of its structured data, and its text.
fn error_shown(error: &MobError) -> String {
    let data_kind = error
        .structured_data()
        .and_then(|data| {
            data.get("kind")
                .and_then(|kind| kind.as_str().map(str::to_string))
        })
        .unwrap_or_else(|| "none".to_string());
    format!(
        "error variant={} of {} code={:?} class={:?} data kind={data_kind} text={error}",
        variant_of(error),
        variant_of(error.without_shared_lifecycle_wrapper()),
        error.wire_error_code(),
        error.failure_class()
    )
}

/// What a release answered, as a row prints it: its word, the session it
/// names, whether it recorded the keep and why it did not, or its error.
fn release_shown(answer: &Result<MobMemberRelease, MobError>) -> String {
    match answer {
        Ok(released) => format!(
            "ok release={} session={} mob_kept={} keep_not_recorded={}",
            released.release.as_str(),
            shown(released.released_session.as_ref()),
            released.mob_kept,
            released
                .keep_not_recorded
                .map_or("none", |not_recorded| not_recorded.reason.as_str())
        ),
        Err(error) => error_shown(error),
    }
}

/// The session a release answered, for a row that conditions its next
/// release on it: without it that release would be the ordinary one.
fn session_answered(first: &Result<MobMemberRelease, MobError>) -> SessionId {
    first
        .as_ref()
        .ok()
        .and_then(|first| first.released_session.clone())
        .expect("setup: the first release answers the member's session")
}

/// Why a release did not record the keep, when it says so.
fn not_recorded(released: &MobMemberRelease) -> Option<KeepReason> {
    released
        .keep_not_recorded
        .map(|not_recorded| not_recorded.reason)
}

/// What a read of the mob answers: its state, or the error.
async fn mob_read(host: &Host, mob: &MobId) -> String {
    match host.state().mob_status(mob).await {
        Ok(state) => format!("{state:?}"),
        Err(error) => error_shown(&error),
    }
}

/// The created-mob state after the retire of its creator, the survivor's
/// seat before any release, and the next record of the keep armed to fail
/// as `fault` says.
async fn host_with_keep_fault(fault: Option<KeepFault>) -> (Host, Seat, MobId) {
    let host = Host::between_in_a_created_mob().await;
    let before = host.seat().await;
    let created = host.mob.clone();
    if let Some(fault) = fault {
        meerkat_mob::fail_next_owner_archive_cleanup_cleared_append_for_test(&created, fault);
    }
    (host, before, created)
}

/// What a row reads of the host's next start.
struct NextStart {
    /// Whether the mob is hosted after it.
    hosted: bool,
    /// The journal in the mob's store file after it.
    stored: Option<(usize, usize)>,
    /// Whether the survivor is on the session and generation it had.
    same_seat: bool,
    /// The work sent to the survivor after it, and how the send answered.
    work: &'static str,
    sent: String,
    /// How many model requests hold that work.
    holding: usize,
}

impl NextStart {
    fn shown(&self) -> String {
        format!(
            "mob hosted={} | journal in the store file: {:?} | survivor on its seat={} | {}: \
             {} | requests holding it={}",
            self.hosted, self.stored, self.same_seat, self.work, self.sent, self.holding
        )
    }

    /// The mob stands and the survivor took the work on its seat, once.
    fn stands(&self) -> bool {
        self.hosted && self.same_seat && self.sent == "admitted" && self.holding == 1
    }

    /// The mob is gone, and the survivor with it.
    fn gone(&self) -> bool {
        !self.hosted
            && self.stored.is_none()
            && !self.same_seat
            && self.sent.contains("mob not found")
            && self.holding == 0
    }
}

/// The host's next start, tolerant of a mob whose actor stopped on its own,
/// and one send of `work` to the survivor after it.
async fn next_start(host: &mut Host, mob: &MobId, before: &Seat, work: &'static str) -> NextStart {
    let relaunch = script(Arc::clone(&host.requests));
    let _shutdowns = host
        .fixture
        .restart_cold_reading_shutdowns_with(relaunch, |state, _| state)
        .await;
    let hosted = host.state().handle_for(mob).await.is_ok();
    let stored = journal_in_store(host, mob).await;
    let seat = host.seat().await;
    let same_seat = seat.session.is_some()
        && seat.session == before.session
        && seat.generation == before.generation;
    let sent = host.send(SURVIVOR, work).await;
    host.await_request(work, sent.wait()).await;
    NextStart {
        hosted,
        stored,
        same_seat,
        work,
        sent: sent.label(),
        holding: host.requests_holding(work).len(),
    }
}

/// The write of the record of the keep fails and the journal, read back,
/// does not hold it. The release answers: the member was released, and the
/// keep was not recorded, with why. The mob serves on. With no other
/// release, the host's next start ends the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_whose_record_of_the_keep_fails_answers_the_release_and_what_it_did_not_record() {
    let (mut host, before, created) = host_with_keep_fault(Some(KeepFault::BeforeWrite)).await;
    let after_retire = journal(&host, &created).await;
    let live_before = live(&host, &before).await;
    let told = host.release_answering(SURVIVOR, None).await;
    let live_after = live(&host, &before).await;
    let stored = journal_in_store(&host, &created).await;
    let status = mob_read(&host, &created).await;
    println!(
        "KEEP RECORD FAILS | journal (rows, kept) after the retire: {after_retire:?} | the \
         release answered: {} | survivor materialized before the release={live_before} after \
         it={live_after} | journal in the store file: {stored:?} | mob read: {status}",
        release_shown(&told)
    );
    let answer = told.expect("the release answers although the record of the keep failed");
    assert_eq!(answer.release, Word::Released);
    assert_eq!(answer.released_session, before.session);
    assert!(!answer.mob_kept, "the keep was not recorded");
    assert_eq!(not_recorded(&answer), Some(KeepReason::RecordFailed));
    assert_eq!(
        (live_before, live_after),
        (true, false),
        "the release was applied"
    );
    assert_eq!(stored, Some(after_retire), "the failed write wrote nothing");
    assert_eq!(status, "Running", "the mob's actor goes on");
    // The mob serves on: work C wakes the survivor on its session.
    host.done(SURVIVOR, WORK_C, DONE_C).await;

    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!(
        "KEEP RECORD FAILS, NEXT START WITH NO OTHER RELEASE | {}",
        start.shown()
    );
    host.finish().await;
    assert!(
        start.gone(),
        "with no keep recorded the next start ends the mob: {}",
        start.shown()
    );
}

/// How a row ends the host before its next start.
#[derive(Clone, Copy)]
enum End {
    /// Each mob is stopped as a crash stops it: no graceful shutdown.
    Forced,
    /// Each mob is shut down, as every other restart row of this file does.
    Graceful,
}

/// What a row that ended the host, by force or gracefully, reads at the
/// host's next start, before it asks anything of the mob.
struct AfterTheEnd {
    /// How each mob of the ended lifetime was stopped, and what the stop
    /// answered.
    stopped_by: &'static str,
    stops: String,
    /// Whether the mobs that were stopped name the mob and the mob of the
    /// member that created it.
    stopped_both: bool,
    /// Whether the mob is hosted after the start.
    hosted: bool,
    /// The journal in the mob's store file, and whether the file is there.
    stored: Option<(usize, usize)>,
    store_file: bool,
    /// The host's held child mobs, and whether they name the mob.
    held: String,
    held_names_it: bool,
    /// The survivor's seat after the start, and whether it is the session
    /// and generation it had.
    session: Option<SessionId>,
    same_seat: bool,
    /// Whether the session the survivor had is materialized in the new
    /// process before the row asks anything of it.
    materialized: bool,
    /// How many model requests there were when the host was ended.
    requests_at_the_end: usize,
}

impl AfterTheEnd {
    fn shown(&self) -> String {
        format!(
            "the {} of each mob answered: [{}] | the created mob and its creator's mob among \
             them={} | mob hosted={} | journal in the store file: {:?} | store file present={} \
             | held child mobs: {} | survivor: session {} on its seat={} materialized={}",
            self.stopped_by,
            self.stops,
            self.stopped_both,
            self.hosted,
            self.stored,
            self.store_file,
            self.held,
            shown(self.session.as_ref()),
            self.same_seat,
            self.materialized
        )
    }
}

/// The host is ended and started again over the same stores: by force
/// (each of its mobs stopped as a crash stops it, no graceful shutdown), or
/// gracefully (each mob shut down).
async fn end_and_next_start(host: &mut Host, end: End, mob: &MobId, before: &Seat) -> AfterTheEnd {
    let requests_at_the_end = host.requests.lock().expect("the requests lock").len();
    let relaunch = script(Arc::clone(&host.requests));
    let (stopped_by, stops) = match end {
        End::Forced => (
            "forced stop",
            host.fixture
                .restart_cold_after_crash_reading_stops_with(relaunch, |state, _| state)
                .await,
        ),
        End::Graceful => (
            "shutdown",
            host.fixture
                .restart_cold_reading_shutdowns_with(relaunch, |state, _| state)
                .await,
        ),
    };
    let stopped_both = stops.iter().any(|(stopped, _)| stopped == mob)
        && stops.iter().any(|(stopped, _)| stopped == &host.parent);
    let mut stops: Vec<String> = stops
        .iter()
        .map(|(stopped, answer)| match answer {
            Ok(()) => format!("{stopped}: ok"),
            Err(error) => format!("{stopped}: {}", error_shown(error)),
        })
        .collect();
    stops.sort();
    let hosted = host.state().handle_for(mob).await.is_ok();
    let stored = journal_in_store(host, mob).await;
    let store_file = host
        .state()
        .persistent_mob_store_path(mob)
        .is_some_and(|path| path.exists());
    let held = host.state().held_child_mobs().await;
    let held_names_it = held
        .as_ref()
        .is_ok_and(|held| held.iter().any(|(held, _)| held == mob));
    let held = match &held {
        Ok(held) => format!(
            "ok, {} held, this mob among them={held_names_it}",
            held.len()
        ),
        Err(error) => error_shown(error),
    };
    let seat = host.seat().await;
    let same_seat = seat.session.is_some()
        && seat.session == before.session
        && seat.generation == before.generation;
    let materialized = live(host, before).await;
    AfterTheEnd {
        stopped_by,
        stops: stops.join("; "),
        stopped_both,
        hosted,
        stored,
        store_file,
        held,
        held_names_it,
        session: seat.session,
        same_seat,
        materialized,
        requests_at_the_end,
    }
}

/// What a row that ended the host asks of a mob it expects gone: one send of work to
/// the survivor, an ordinary release and a release that expects the session
/// the survivor had.
struct AskedOfAGoneMob {
    work: &'static str,
    sent: String,
    holding: usize,
    ordinary: Result<MobMemberRelease, MobError>,
    conditioned: Result<MobMemberRelease, MobError>,
    /// Whether the session the survivor had is materialized after the asks.
    materialized: bool,
    /// How many model requests were made since the host was ended.
    requests_since_the_end: usize,
}

impl AskedOfAGoneMob {
    fn shown(&self) -> String {
        format!(
            "{}: {} | requests holding it={} | an ordinary release: {} | a release expecting \
             the survivor's session: {} | survivor's session materialized={} | model requests \
             since the end={}",
            self.work,
            self.sent,
            self.holding,
            release_shown(&self.ordinary),
            release_shown(&self.conditioned),
            self.materialized,
            self.requests_since_the_end
        )
    }
}

async fn ask_of_a_gone_mob(
    host: &Host,
    after: &AfterTheEnd,
    before: &Seat,
    work: &'static str,
) -> AskedOfAGoneMob {
    let sent = host.send(SURVIVOR, work).await;
    host.await_request(work, sent.wait()).await;
    let ordinary = host.release_answering(SURVIVOR, None).await;
    let conditioned = host
        .release_answering(SURVIVOR, before.session.as_ref())
        .await;
    let materialized = live(host, before).await;
    let requests = host.requests.lock().expect("the requests lock").len();
    AskedOfAGoneMob {
        work,
        sent: sent.label(),
        holding: host.requests_holding(work).len(),
        ordinary,
        conditioned,
        materialized,
        requests_since_the_end: requests - after.requests_at_the_end,
    }
}

/// The start after the end ended the mob, and nothing recovered,
/// took over or re-seated the survivor's work: the mob is not hosted and
/// not held, its store holds no journal, the survivor has no seat and its
/// session is not woken, a send answers that the mob is not found, both
/// releases are refused as a mob that is not found (so no answer says
/// kept), and no model request was made since the end.
fn assert_gone_after_the_end(after: &AfterTheEnd, asked: &AskedOfAGoneMob) {
    assert!(
        after.stopped_both,
        "the mobs that were stopped name the created mob and its creator's mob: [{}]",
        after.stops
    );
    assert!(!after.hosted, "the mob not hosted");
    assert!(!after.store_file, "the mob's store file is gone");
    assert_eq!(after.stored, None, "no journal of the mob in a store file");
    assert!(
        after.held.starts_with("ok") && !after.held_names_it,
        "the held child mobs do not name the mob: {}",
        after.held
    );
    assert_eq!(after.session, None, "the survivor is on no seat");
    assert!(
        !after.materialized && !asked.materialized,
        "the survivor's session is not woken"
    );
    assert!(
        asked.sent.contains("mob not found"),
        "a send answers that the mob is not found: {}",
        asked.sent
    );
    assert_eq!(asked.holding, 0, "no model request holds the work");
    for (case, release) in [
        ("ordinary", &asked.ordinary),
        ("conditioned", &asked.conditioned),
    ] {
        match release {
            Ok(answer) => panic!(
                "{case}: a release after that start is refused, not answered: {}",
                release_shown(&Ok(answer.clone()))
            ),
            Err(error) => assert_eq!(variant_of(error), "MobNotFound", "{case}"),
        }
    }
    assert_eq!(
        asked.requests_since_the_end, 0,
        "no model request was made since the end"
    );
}

/// A row of a mob that owes the keep and has none recorded when the host
/// is ended as `end` says. With `released` the survivor is released before
/// the end and the answer carries that reason; without it no release is
/// made at all.
async fn end_without_a_keep_row(
    row: &str,
    end: End,
    fault: Option<KeepFault>,
    released: Option<KeepReason>,
) {
    let (mut host, before, created) = host_with_keep_fault(fault).await;
    let told = if released.is_some() {
        Some(host.release_answering(SURVIVOR, None).await)
    } else {
        None
    };
    let status = mob_read(&host, &created).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "{row} | BEFORE | the release answered: {} | mob read: {status} | journal in the store \
         file: {stored:?}",
        told.as_ref()
            .map_or_else(|| "no release was made".to_string(), release_shown)
    );
    let after = end_and_next_start(&mut host, end, &created, &before).await;
    let asked = ask_of_a_gone_mob(&host, &after, &before, "QUAL-WORK-D").await;
    println!("{row} | AFTER | {} | {}", after.shown(), asked.shown());
    host.finish().await;

    assert_eq!(
        stored.map(|(_, kept)| kept),
        Some(0),
        "setup: the journal holds no keep before the end"
    );
    if let (Some(told), Some(reason)) = (told, released) {
        let answer = told.expect("the release answers");
        assert_eq!(answer.release, Word::Released);
        assert_eq!(answer.released_session, before.session);
        assert!(!answer.mob_kept, "the keep was not recorded");
        assert_eq!(not_recorded(&answer), Some(reason));
        if reason == KeepReason::RecordFailed {
            assert_eq!(status, "Running", "the mob's actor goes on");
        } else {
            assert!(
                status.contains("mob_durability_fail_stop"),
                "the mob's actor fail-stopped: {status}"
            );
        }
    } else {
        assert_eq!(status, "Running", "setup: the mob serves");
    }
    assert_gone_after_the_end(&after, &asked);
}

/// After a forced end of the host, a release whose record of the keep
/// failed is borne out by the next start: the release answered released
/// and `record_failed`, the journal holds no keep, and the start ends the
/// mob. Nothing recovers the survivor's work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_release_whose_record_of_the_keep_failed_is_borne_out_by_the_next_start()
 {
    end_without_a_keep_row(
        "FORCED END, RECORD FAILED",
        End::Forced,
        Some(KeepFault::BeforeWrite),
        Some(KeepReason::RecordFailed),
    )
    .await;
}

/// The same with a record whose outcome the release did not know and that
/// was not written: the mob's actor had fail-stopped before the forced end,
/// and the start ends the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_an_unwritten_record_of_unknown_outcome_ends_the_mob_at_the_next_start()
{
    end_without_a_keep_row(
        "FORCED END, OUTCOME UNKNOWN, RECORD UNWRITTEN",
        End::Forced,
        Some(KeepFault::BeforeWriteReadBackFails),
        Some(KeepReason::RecordOutcomeUnknown),
    )
    .await;
}

/// The same with no release before the forced end: the start ends the mob,
/// and the explicit release after that start finds no mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_survivor_no_host_released_is_gone_and_a_release_finds_no_mob() {
    end_without_a_keep_row("FORCED END, NO RELEASE BEFORE IT", End::Forced, None, None).await;
}

/// A release after a restart for a record of the keep that failed before
/// it, with the host ended gracefully: the graceful twin of the forced-end
/// row. The start ends the mob, and the ordinary release and the release
/// that expects the survivor's session, made after that start, are each
/// refused as a mob that is not found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_after_a_restart_for_a_record_that_failed_finds_no_mob_after_a_graceful_end() {
    end_without_a_keep_row(
        "GRACEFUL END, RECORD FAILED",
        End::Graceful,
        Some(KeepFault::BeforeWrite),
        Some(KeepReason::RecordFailed),
    )
    .await;
}

/// What a forced-end row asks of a mob it expects to stand: work for the
/// survivor, then an ordinary release.
struct AskedOfAStandingMob {
    work: &'static str,
    sent: String,
    holding: usize,
    replied: bool,
    release: Result<MobMemberRelease, MobError>,
}

impl AskedOfAStandingMob {
    fn shown(&self) -> String {
        format!(
            "{}: {} | requests holding it={} | reply stored={} | a release after the start: {}",
            self.work,
            self.sent,
            self.holding,
            self.replied,
            release_shown(&self.release)
        )
    }
}

async fn ask_of_a_standing_mob(host: &Host, work: &'static str) -> AskedOfAStandingMob {
    let sent = host.send(SURVIVOR, work).await;
    host.await_request(work, sent.wait()).await;
    let reply = work.replace(WORK, DONE);
    let replied = match host.seat().await.session {
        Some(session) => host.stored_within(&session, &reply, sent.wait()).await,
        None => false,
    };
    let release = host.release_answering(SURVIVOR, None).await;
    AskedOfAStandingMob {
        work,
        sent: sent.label(),
        holding: host.requests_holding(work).len(),
        replied,
        release,
    }
}

/// The start after the forced end kept the mob: it is hosted and not held,
/// its journal holds the keep, the survivor, which the host released before
/// the end, is on its seat and takes the work once, and a release after the
/// start has nothing to record.
fn assert_stands_after_the_end<'a>(
    after: &AfterTheEnd,
    asked: &'a AskedOfAStandingMob,
) -> &'a MobMemberRelease {
    assert!(
        after.stopped_both,
        "the mobs that were stopped name the created mob and its creator's mob: [{}]",
        after.stops
    );
    assert!(after.hosted, "the mob is hosted");
    assert!(after.store_file, "the mob's store file is there");
    assert_eq!(
        after.stored.map(|(_, kept)| kept),
        Some(1),
        "the journal in the store file holds the keep"
    );
    assert!(
        after.held.starts_with("ok") && !after.held_names_it,
        "the held child mobs do not name the mob: {}",
        after.held
    );
    assert!(after.same_seat, "the survivor is on its seat");
    assert_eq!(asked.sent, "admitted", "the work is admitted");
    assert_eq!(asked.holding, 1, "and done once");
    assert!(asked.replied, "the survivor's session stored the reply");
    let release = asked
        .release
        .as_ref()
        .expect("a release after the start answers");
    assert!(
        !release.mob_kept,
        "a release after the start has nothing to record"
    );
    assert_eq!(not_recorded(release), None, "and nothing is owed");
    release
}

/// After a forced end of the host, a record of the keep that was written
/// although the release did not know its outcome keeps the mob at the next
/// start: the journal decides. A release after that start has nothing to
/// record and nothing is owed. The survivor is a member the host released
/// before the end: the row says nothing of a member no host released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_written_record_of_unknown_outcome_keeps_the_mob_at_the_next_start() {
    let row = "FORCED END, OUTCOME UNKNOWN, RECORD WRITTEN";
    let (mut host, before, created) =
        host_with_keep_fault(Some(KeepFault::AfterWriteReadBackFails)).await;
    let told = host.release_answering(SURVIVOR, None).await;
    let status = mob_read(&host, &created).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "{row} | BEFORE | the release answered: {} | mob read: {status} | journal in the store \
         file: {stored:?}",
        release_shown(&told)
    );
    let after = end_and_next_start(&mut host, End::Forced, &created, &before).await;
    let asked = ask_of_a_standing_mob(&host, "QUAL-WORK-D").await;
    println!("{row} | AFTER | {} | {}", after.shown(), asked.shown());
    host.finish().await;

    let answer = told.expect("the release answers although the outcome of the keep is unknown");
    assert_eq!(answer.release, Word::Released);
    assert!(
        !answer.mob_kept,
        "an unknown outcome is never answered kept"
    );
    assert_eq!(
        not_recorded(&answer),
        Some(KeepReason::RecordOutcomeUnknown)
    );
    assert!(
        status.contains("mob_durability_fail_stop"),
        "the mob's actor fail-stopped: {status}"
    );
    assert_eq!(
        stored.map(|(_, kept)| kept),
        Some(1),
        "the write wrote the keep"
    );
    let release = assert_stands_after_the_end(&after, &asked);
    assert_eq!(
        release.release,
        Word::Released,
        "the survivor did the work and is live: the release closes it"
    );
}

/// After a forced end of the host, a keep the release recorded stands: the
/// mob is hosted at the next start with the survivor on its seat. A second
/// ordinary release before the end and the same release after the start
/// answer the same on the keep: nothing recorded, nothing owed. The survivor
/// is a member the host released before the end: the row says nothing of a
/// member no host released.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_recorded_keep_stands_and_a_release_answers_as_before_the_end() {
    let row = "FORCED END, KEEP RECORDED";
    let (mut host, before, created) = host_with_keep_fault(None).await;
    let kept = host.release_answering(SURVIVOR, None).await;
    let again = host.release_answering(SURVIVOR, None).await;
    let status = mob_read(&host, &created).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "{row} | BEFORE | the release answered: {} | a second release answered: {} | mob read: \
         {status} | journal in the store file: {stored:?}",
        release_shown(&kept),
        release_shown(&again)
    );
    let after = end_and_next_start(&mut host, End::Forced, &created, &before).await;
    let asked = ask_of_a_standing_mob(&host, "QUAL-WORK-D").await;
    println!("{row} | AFTER | {} | {}", after.shown(), asked.shown());
    host.finish().await;

    let kept = kept.expect("the release answers");
    assert_eq!(kept.release, Word::Released);
    assert!(kept.mob_kept, "the release recorded the keep");
    assert_eq!(not_recorded(&kept), None);
    let again = again.expect("the second release answers");
    assert!(!again.mob_kept, "a second release has nothing to record");
    assert_eq!(not_recorded(&again), None, "and nothing is owed");
    assert_eq!(status, "Running");
    assert_eq!(stored.map(|(_, kept)| kept), Some(1));
    let release = assert_stands_after_the_end(&after, &asked);
    assert_eq!(
        (release.mob_kept, not_recorded(release)),
        (again.mob_kept, not_recorded(&again)),
        "the release after the start answers on the keep as the one before the end"
    );
}

/// After a record of the keep that failed, the ordinary release made again
/// records it. The member is dormant, so that release releases nothing; it
/// goes on to the keep as the ordinary release always does. The host's next
/// start then keeps the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ordinary_release_made_again_records_a_keep_that_was_not_recorded() {
    let (mut host, before, created) = host_with_keep_fault(Some(KeepFault::BeforeWrite)).await;
    let after_retire = journal(&host, &created).await;
    let first = host.release_answering(SURVIVOR, None).await;
    let stored_first = journal_in_store(&host, &created).await;
    let again = host.release_answering(SURVIVOR, None).await;
    let stored_again = journal_in_store(&host, &created).await;
    println!(
        "KEEP RECORDED BY THE ORDINARY RELEASE MADE AGAIN | first: {} | journal in the store \
         file: {stored_first:?} | again: {} | journal in the store file: {stored_again:?}",
        release_shown(&first),
        release_shown(&again)
    );
    let first = first.expect("the first release answers");
    assert_eq!(not_recorded(&first), Some(KeepReason::RecordFailed));
    assert_eq!(stored_first, Some(after_retire));
    let again = again.expect("the release made again answers");
    assert_eq!(
        again.release,
        Word::NothingToRelease,
        "the member is dormant: nothing is released a second time"
    );
    assert_eq!(again.released_session, before.session);
    assert!(again.mob_kept, "the release made again recorded the keep");
    assert_eq!(not_recorded(&again), None);
    assert_eq!(stored_again, Some((after_retire.0 + 1, 1)));

    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!(
        "KEEP RECORDED BY THE ORDINARY RELEASE MADE AGAIN, NEXT START | {}",
        start.shown()
    );
    host.finish().await;
    assert!(start.stands(), "the mob stands: {}", start.shown());
}

/// The write of the record of the keep commits and its acknowledgement is
/// lost. The journal, read back, holds the record: the release answers that
/// it kept the mob, and the mob serves on and stands at the next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_whose_record_of_the_keep_loses_its_acknowledgement_is_answered_kept() {
    let (mut host, before, created) = host_with_keep_fault(Some(KeepFault::AfterWrite)).await;
    let after_retire = journal(&host, &created).await;
    let told = host.release_answering(SURVIVOR, None).await;
    let stored = journal_in_store(&host, &created).await;
    let status = mob_read(&host, &created).await;
    println!(
        "KEEP RECORD ACKNOWLEDGEMENT LOST | journal (rows, kept) after the retire: \
         {after_retire:?} | the release answered: {} | journal in the store file: {stored:?} | \
         mob read: {status}",
        release_shown(&told)
    );
    let answer = told.expect("the release answers");
    assert_eq!(answer.release, Word::Released);
    assert_eq!(answer.released_session, before.session);
    assert!(answer.mob_kept, "the read-back found the record: kept");
    assert_eq!(not_recorded(&answer), None);
    assert_eq!(stored, Some((after_retire.0 + 1, 1)));
    assert_eq!(status, "Running", "the mob's actor goes on");
    host.done(SURVIVOR, WORK_C, DONE_C).await;

    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!(
        "KEEP RECORD ACKNOWLEDGEMENT LOST, NEXT START | {}",
        start.shown()
    );
    host.finish().await;
    assert!(start.stands(), "the mob stands: {}", start.shown());
}

/// The write of the record of the keep fails and the journal cannot be read
/// back. The release answers: the member was released, and the outcome of
/// the keep is unknown. The mob's actor then fail-stops for cold recovery,
/// as it does for every uncertain durable mutation. Reads the answer, the
/// mob in that process and the journal in the store file; prints one line
/// named `row`. It also reads the members that report to the survivor: the
/// fixture's survivor seated nobody, so that list is empty while the mob
/// serves and after its actor ended; the row asserts that the read answers
/// the same and does not error, and that a caller without the list scope is
/// refused on the stopped mob.
async fn unknown_read_back_row(
    row: &str,
    fault: KeepFault,
    conditioned: bool,
) -> (Host, Seat, MobId, (usize, usize), Option<(usize, usize)>) {
    let (host, before, created) = host_with_keep_fault(Some(fault)).await;
    let after_retire = journal(&host, &created).await;
    let expected = before.session.clone().filter(|_| conditioned);
    assert_eq!(
        expected.is_some(),
        conditioned,
        "setup: the conditioned row carries an expectation"
    );
    // The read of the members that report to the survivor, while the mob
    // serves: by the owner, and by a principal without a grant on the mob.
    let survivor = AgentIdentity::from(SURVIVOR);
    let reporting_before = host.reporting_to(SURVIVOR).await;
    let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
        meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
    ));
    let handle = host.state().handle_for(&created).await;
    viewer
        .mob_insert_handle(created.clone(), handle.expect("setup: the mob's handle"))
        .await;
    let told = host.release_answering(SURVIVOR, expected.as_ref()).await;
    let stored = journal_in_store(&host, &created).await;
    let status = mob_read(&host, &created).await;
    let sent = host.send(SURVIVOR, WORK_C).await;
    // The release made again in that process, ordinary and conditioned.
    let again = host.release_answering(SURVIVOR, None).await;
    let again_conditioned = host
        .release_answering(SURVIVOR, before.session.as_ref())
        .await;
    let stored_after = journal_in_store(&host, &created).await;
    // The same read after the mob's actor has ended.
    let reporting = host
        .state()
        .mob_members_reporting_to(&created, &survivor)
        .await;
    let viewer_reporting = viewer.mob_members_reporting_to(&created, &survivor).await;
    let reading_shown = |read: &Result<Vec<(MobId, AgentIdentity)>, MobError>| match read {
        Ok(members) => format!("ok {members:?}"),
        Err(error) => error_shown(error),
    };
    println!(
        "{row} | the release answered: {} | mob read: {status} | send: {} | journal in the \
         store file: {stored:?} | the release made again: {} | conditioned on its session: {} | \
         journal in the store file after them: {stored_after:?} | the reporting read of the \
         survivor while the mob served: ok {reporting_before:?} | after its actor ended, by the \
         owner: {} | by a principal without a grant: {}",
        release_shown(&told),
        sent.label(),
        release_shown(&again),
        release_shown(&again_conditioned),
        reading_shown(&reporting),
        reading_shown(&viewer_reporting)
    );
    let answer = told.expect("the release answers although the outcome of the keep is unknown");
    assert_eq!(answer.release, Word::Released);
    assert_eq!(answer.released_session, before.session);
    assert!(
        !answer.mob_kept,
        "an unknown outcome is never answered kept"
    );
    assert_eq!(
        not_recorded(&answer),
        Some(KeepReason::RecordOutcomeUnknown)
    );
    assert!(
        status.contains("DurabilityFailStop") && status.contains("mob_durability_fail_stop"),
        "the mob's actor fail-stopped, and a read of the mob says so, typed: {status}"
    );
    assert!(
        matches!(&sent, Sent::Refused(text) if text == "mob actor command channel closed"),
        "the stopped mob admits nothing more in that process: its actor has ended: {}",
        sent.label()
    );
    // The reporting read asks nothing of the mob's actor: on a mob whose
    // actor has ended it answers the owner what it answered while the mob
    // served, and still refuses a caller that may not list the mob.
    assert_eq!(
        reporting.expect("the reporting read of a stopped mob answers the owner"),
        reporting_before,
        "the read answers as it did while the mob served"
    );
    let denied =
        viewer_reporting.expect_err("a principal that may not list the stopped mob is refused");
    assert_eq!(variant_of(&denied), "ScopeDenied");
    for (case, again) in [("ordinary", again), ("conditioned", again_conditioned)] {
        let refused = again.expect_err("a release made again of a stopped mob is refused");
        assert_eq!(
            variant_of(&refused),
            "ActorCommandChannelClosed",
            "{case}: the release made again is refused, typed"
        );
    }
    assert_eq!(
        stored_after, stored,
        "a release made again in that process records nothing"
    );
    (host, before, created, after_retire, stored)
}

/// The read of the members that report to a member names them also on a mob
/// whose actor has ended. The survivor seats a second member under its own
/// session before its seating member is retired, so its list is not empty.
/// The release of the survivor then fails to record the keep with a journal
/// that cannot be read back, and the mob's actor fail-stops. The owner's
/// read answers the same names while the mob serves and after its actor has
/// ended; a principal without a grant on the mob is refused on the stopped
/// mob as it is on a mob that serves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reporting_read_names_members_on_a_mob_whose_actor_has_ended() {
    let host = Host::in_a_created_mob().await;
    host.seat_under(SECOND, SURVIVOR).await;
    host.done(SECOND, "QUAL-WORK-D1", "QUAL-DONE-D1").await;
    host.retire_seating().await;
    let created = host.mob.clone();
    let survivor = AgentIdentity::from(SURVIVOR);
    let second = vec![(created.clone(), AgentIdentity::from(SECOND))];
    let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
        meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
    ));
    let handle = host.state().handle_for(&created).await;
    viewer
        .mob_insert_handle(created.clone(), handle.expect("setup: the mob's handle"))
        .await;
    let reading_shown = |read: &Result<Vec<(MobId, AgentIdentity)>, MobError>| match read {
        Ok(members) => format!("ok {members:?}"),
        Err(error) => error_shown(error),
    };
    let named_before = host
        .state()
        .mob_members_reporting_to(&created, &survivor)
        .await;
    let viewer_before = viewer.mob_members_reporting_to(&created, &survivor).await;

    meerkat_mob::fail_next_owner_archive_cleanup_cleared_append_for_test(
        &created,
        KeepFault::BeforeWriteReadBackFails,
    );
    let told = host.release_answering(SURVIVOR, None).await;
    let status = mob_read(&host, &created).await;
    let named_after = host
        .state()
        .mob_members_reporting_to(&created, &survivor)
        .await;
    let viewer_after = viewer.mob_members_reporting_to(&created, &survivor).await;
    println!(
        "REPORTING READ WITH NAMES ON A STOPPED MOB | while the mob served, by the owner: {} | by \
         a principal without a grant: {} | the release answered: {} | mob read: {status} | after \
         its actor ended, by the owner: {} | by a principal without a grant: {}",
        reading_shown(&named_before),
        reading_shown(&viewer_before),
        release_shown(&told),
        reading_shown(&named_after),
        reading_shown(&viewer_after)
    );
    drop(viewer);
    host.finish().await;
    assert_eq!(
        named_before.expect("the reporting read answers the owner while the mob serves"),
        second,
        "setup: the second member reports its work to the survivor"
    );
    let denied_before =
        viewer_before.expect_err("a principal that may not list the mob is refused");
    assert_eq!(variant_of(&denied_before), "ScopeDenied");
    let answer = told.expect("the release answers although the outcome of the keep is unknown");
    assert_eq!(
        not_recorded(&answer),
        Some(KeepReason::RecordOutcomeUnknown)
    );
    assert_eq!(
        answer.reporting_members, second,
        "the release's answer names the second member"
    );
    assert!(
        status.contains("DurabilityFailStop") && status.contains("mob_durability_fail_stop"),
        "setup: the mob's actor fail-stopped: {status}"
    );
    assert_eq!(
        named_after.expect("the reporting read of a stopped mob answers the owner"),
        second,
        "the read names the same members after the mob's actor has ended"
    );
    let denied_after =
        viewer_after.expect_err("a principal that may not list the stopped mob is refused");
    assert_eq!(variant_of(&denied_after), "ScopeDenied");
}

/// The conditioned release whose record of the keep fails unwritten and
/// cannot be read back: outcome unknown, the mob's actor fail-stops, and
/// the next start ends the mob (its journal holds no keep).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditioned_release_whose_record_cannot_be_read_back_answers_outcome_unknown() {
    let row = "CONDITIONED RELEASE, RECORD UNWRITTEN, READ-BACK FAILS";
    let (mut host, before, created, after_retire, stored) =
        unknown_read_back_row(row, KeepFault::BeforeWriteReadBackFails, true).await;
    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!("{row}, NEXT START | {}", start.shown());
    host.finish().await;
    assert_eq!(stored, Some(after_retire), "the write wrote nothing");
    assert!(
        start.gone(),
        "the next start ends the mob: {}",
        start.shown()
    );
}

/// The release whose record of the keep was written and cannot be read
/// back: outcome unknown, the mob's actor fail-stops, and the next start
/// keeps the mob (its journal holds the keep).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_whose_written_record_cannot_be_read_back_answers_outcome_unknown() {
    let row = "RELEASE, RECORD WRITTEN, READ-BACK FAILS";
    let (mut host, before, created, after_retire, stored) =
        unknown_read_back_row(row, KeepFault::AfterWriteReadBackFails, false).await;
    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!("{row}, NEXT START | {}", start.shown());
    host.finish().await;
    assert_eq!(
        stored,
        Some((after_retire.0 + 1, 1)),
        "the write wrote the keep"
    );
    assert!(start.stands(), "the mob stands: {}", start.shown());
}

/// The conditioned release, matched, of a member that is live: the release
/// is applied and the keep is its own effect. Here it follows a record of
/// the keep that failed and work that woke the member again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditioned_release_that_releases_the_member_goes_on_to_the_keep() {
    let (mut host, before, created) = host_with_keep_fault(Some(KeepFault::BeforeWrite)).await;
    let after_retire = journal(&host, &created).await;
    let first = host.release_answering(SURVIVOR, None).await;
    // Work C wakes the member on its session: it is live again.
    host.done(SURVIVOR, WORK_C, DONE_C).await;
    let live_before = live(&host, &before).await;
    let expected = Some(session_answered(&first));
    let conditioned = host.release_answering(SURVIVOR, expected.as_ref()).await;
    let live_after = live(&host, &before).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "CONDITIONED RELEASE OF A LIVE MEMBER | first: {} | conditioned on its session: {} | \
         survivor materialized before it={live_before} after it={live_after} | journal in the \
         store file: {stored:?}",
        release_shown(&first),
        release_shown(&conditioned)
    );
    let first = first.expect("the first release answers");
    assert_eq!(not_recorded(&first), Some(KeepReason::RecordFailed));
    let conditioned = conditioned.expect("the conditioned release answers");
    assert_eq!(conditioned.release, Word::Released);
    assert_eq!(conditioned.released_session, before.session);
    assert_eq!((live_before, live_after), (true, false));
    assert!(
        conditioned.mob_kept,
        "the release was applied and went on to the keep"
    );
    assert_eq!(not_recorded(&conditioned), None);
    assert_eq!(stored, Some((after_retire.0 + 1, 1)));

    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!(
        "CONDITIONED RELEASE OF A LIVE MEMBER, NEXT START | {}",
        start.shown()
    );
    host.finish().await;
    assert!(start.stands(), "the mob stands: {}", start.shown());
}

/// The conditioned release, matched, of a member that is already dormant:
/// no release is applied, so the call writes no keep on the strength of the
/// match, although the mob owes one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditioned_release_of_a_dormant_member_writes_no_keep() {
    let (mut host, before, created) = host_with_keep_fault(Some(KeepFault::BeforeWrite)).await;
    let after_retire = journal(&host, &created).await;
    let first = host.release_answering(SURVIVOR, None).await;
    let live_before = live(&host, &before).await;
    let expected = Some(session_answered(&first));
    let conditioned = host.release_answering(SURVIVOR, expected.as_ref()).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "CONDITIONED RELEASE OF A DORMANT MEMBER | first: {} | survivor materialized={live_before} \
         | conditioned on its session: {} | journal in the store file: {stored:?}",
        release_shown(&first),
        release_shown(&conditioned)
    );
    let first = first.expect("the first release answers");
    assert_eq!(not_recorded(&first), Some(KeepReason::RecordFailed));
    assert!(!live_before, "the member is dormant");
    let conditioned = conditioned.expect("the conditioned release answers");
    assert_eq!(conditioned.release, Word::NothingToRelease);
    assert_eq!(conditioned.released_session, before.session);
    assert!(!conditioned.mob_kept, "no release was applied: no keep");
    assert_eq!(
        not_recorded(&conditioned),
        None,
        "the call did not go on to the keep, so it says nothing of it"
    );
    assert_eq!(stored, Some(after_retire), "nothing was written");

    let start = next_start(&mut host, &created, &before, "QUAL-WORK-D").await;
    println!(
        "CONDITIONED RELEASE OF A DORMANT MEMBER, NEXT START | {}",
        start.shown()
    );
    host.finish().await;
    assert!(
        start.gone(),
        "the next start ends the mob: {}",
        start.shown()
    );
}

/// The conditioned release whose expectation does not match: after a
/// respawn under the same identity, and on an empty seat. It releases
/// nobody and does nothing else. The ordinary release, without an
/// expectation, is the release of whoever holds the seat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditioned_release_is_stale_for_a_new_occupant_and_for_an_empty_seat() {
    let (host, before, created) = host_with_keep_fault(Some(KeepFault::BeforeWrite)).await;
    let survivor = AgentIdentity::from(SURVIVOR);
    let first = host.release_answering(SURVIVOR, None).await;
    let expected = Some(session_answered(&first));

    // A new member under the same identity, on a new session.
    let respawning = host.state().mob_respawn(&created, survivor.clone(), None);
    let respawned = answer_of(respawning).await;
    let occupant = host.seat().await;
    let occupant_live = live(&host, &occupant).await;
    let kept_before = journal_in_store(&host, &created)
        .await
        .map(|(_, kept)| kept);
    let stale = host.release_answering(SURVIVOR, expected.as_ref()).await;
    let occupant_after = host.seat().await;
    let occupant_live_after = live(&host, &occupant_after).await;
    let kept_after = journal_in_store(&host, &created)
        .await
        .map(|(_, kept)| kept);
    println!(
        "CONDITIONED RELEASE AFTER A RESPAWN | first: {} | respawn: {respawned} | new occupant: \
         session {} materialized={occupant_live} | conditioned on the first session: {} | new \
         occupant after it: session {} materialized={occupant_live_after} | keep records in the \
         store file before: {kept_before:?} after: {kept_after:?}",
        release_shown(&first),
        shown(occupant.session.as_ref()),
        release_shown(&stale),
        shown(occupant_after.session.as_ref()),
    );
    let first = first.expect("the first release answers");
    assert_eq!(not_recorded(&first), Some(KeepReason::RecordFailed));
    assert_eq!(respawned, "ok", "setup: the respawn answers");
    assert!(
        occupant.session.is_some() && occupant.session != before.session,
        "setup: the new occupant is on a new session"
    );
    let stale = stale.expect("the conditioned release answers");
    assert_eq!(
        stale.release,
        Word::Stale,
        "the new occupant is not released"
    );
    assert_eq!(stale.released_session, None);
    assert!(stale.reporting_members.is_empty());
    assert!(!stale.mob_kept);
    assert_eq!(not_recorded(&stale), None);
    assert_eq!(occupant_after.session, occupant.session);
    assert_eq!(
        occupant_live_after, occupant_live,
        "the new occupant is as it was"
    );
    assert_eq!(kept_after, kept_before, "no keep was written");
    assert_eq!(kept_after, Some(0));

    // The ordinary release is the release of whoever holds the seat.
    let ordinary = host.release_answering(SURVIVOR, None).await;
    let kept_by_ordinary = journal_in_store(&host, &created)
        .await
        .map(|(_, kept)| kept);
    // An empty seat: the member is retired.
    let retiring = host.state().mob_retire(&created, survivor.clone());
    let retired = answer_of(retiring).await;
    let empty = host.release_answering(SURVIVOR, expected.as_ref()).await;
    let empty_current = host
        .release_answering(SURVIVOR, occupant.session.as_ref())
        .await;
    let empty_ordinary = host.release_answering(SURVIVOR, None).await;
    println!(
        "ORDINARY RELEASE AFTER A RESPAWN | {} | keep records in the store file: \
         {kept_by_ordinary:?} | EMPTY SEAT | retire: {retired} | conditioned on the first \
         session: {} | conditioned on the retired occupant's session: {} | ordinary: {}",
        release_shown(&ordinary),
        release_shown(&empty),
        release_shown(&empty_current),
        release_shown(&empty_ordinary),
    );
    host.finish().await;
    let ordinary = ordinary.expect("the ordinary release answers");
    assert_ne!(ordinary.release, Word::Stale);
    assert_eq!(
        ordinary.released_session, occupant.session,
        "the ordinary release acts on the seat's current occupant"
    );
    assert!(ordinary.mob_kept, "and goes on to the keep");
    assert_eq!(kept_by_ordinary, Some(1));
    assert_eq!(retired, "ok", "setup: the retire answers");
    for (case, answer) in [
        ("the first session", empty),
        ("its last session", empty_current),
    ] {
        let answer = answer.expect("a conditioned release on an empty seat answers");
        assert_eq!(answer.release, Word::Stale, "{case}");
        assert_eq!(answer.released_session, None, "{case}");
        assert!(!answer.mob_kept, "{case}");
    }
    let refused = empty_ordinary.expect_err("the ordinary release of an empty seat is refused");
    assert_eq!(variant_of(&refused), "MemberNotFound");
}

/// The conditioned release answers stale for a seat it read, through the
/// host's own calls: an identity no member holds, an occupant on another
/// session, an expectation that is no session id (the session of no
/// member) for the occupant and for the identity no member holds, and the
/// seat a retired member left (whose read answers "no session binding";
/// the roster holds no member). Each call reads the seat, releases nobody
/// and does nothing else. A member seated with no session, and reads that
/// fail, are rows on the decision itself (the library's
/// `conditioned_release_read` rows): this fixture seats no member without
/// a session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conditioned_release_is_stale_only_for_a_seat_it_read() {
    let (host, before, created) = host_with_keep_fault(None).await;
    let survivor = AgentIdentity::from(SURVIVOR);
    let nobody = AgentIdentity::from("nobody");
    let other = SessionId::new();
    let live_before = live(&host, &before).await;
    let state = host.state();

    let unknown = state
        .mob_release_member_expecting(&created, &nobody, Some(&other))
        .await;
    let elsewhere = host.release_answering(SURVIVOR, Some(&other)).await;
    let no_session = state
        .mob_release_member_expecting_wire(&created, &survivor, Some("no session id"))
        .await;
    let no_session_unknown = state
        .mob_release_member_expecting_wire(&created, &nobody, Some("no session id"))
        .await;
    let after = host.seat().await;
    let live_after = live(&host, &after).await;
    let kept = journal_in_store(&host, &created)
        .await
        .map(|(_, kept)| kept);
    // The seat a retired member left: its read answers "no session
    // binding", and the roster holds no member.
    let retiring = state.mob_retire(&created, survivor.clone());
    let retired = answer_of(retiring).await;
    let left = state
        .mob_release_member_expecting_wire(&created, &survivor, Some("no session id"))
        .await;
    let left_on_its_session = host
        .release_answering(SURVIVOR, before.session.as_ref())
        .await;
    println!(
        "CONDITIONED RELEASE OF A SEAT THAT WAS READ | identity no member holds: {} | occupant \
         on another session: {} | expectation that is no session id: {} | the same for the \
         identity no member holds: {} | occupant: session {} materialized={live_before} | after: \
         session {} materialized={live_after} | keep records in the store file: {kept:?} | SEAT \
         ITS MEMBER LEFT | retire: {retired} | expectation that is no session id: {} | \
         conditioned on the retired member's session: {}",
        release_shown(&unknown),
        release_shown(&elsewhere),
        release_shown(&no_session),
        release_shown(&no_session_unknown),
        shown(before.session.as_ref()),
        shown(after.session.as_ref()),
        release_shown(&left),
        release_shown(&left_on_its_session),
    );
    host.finish().await;
    assert!(
        before.session.is_some() && live_before,
        "setup: the occupant is live on a session"
    );
    assert_eq!(retired, "ok", "setup: the retire answers");
    for (case, answer) in [
        ("an identity no member holds", unknown),
        ("an occupant on another session", elsewhere),
        ("an expectation that is no session id", no_session),
        (
            "an expectation that is no session id, for an identity no member holds",
            no_session_unknown,
        ),
        (
            "an expectation that is no session id, for a seat its member left",
            left,
        ),
        (
            "the retired member's session, for the seat it left",
            left_on_its_session,
        ),
    ] {
        let answer = answer.unwrap_or_else(|error| panic!("{case} answers: {error}"));
        assert_eq!(answer.release, Word::Stale, "{case}");
        assert_eq!(answer.released_session, None, "{case}");
        assert!(answer.reporting_members.is_empty(), "{case}");
        assert!(!answer.mob_kept, "{case}");
        assert_eq!(not_recorded(&answer), None, "{case}");
    }
    assert_eq!(after.session, before.session, "the occupant is as it was");
    assert_eq!(live_after, live_before, "and as live as it was");
    assert_eq!(kept, Some(0), "no keep was written");
}

/// What the decision of a conditioned release answered, as a crate outside
/// this one reads it: the answer type may gain answers, so the match has a
/// wildcard arm.
fn decision_shown(answer: &Result<ConditionedRelease, MobError>) -> String {
    match answer {
        Ok(ConditionedRelease::AtScope(scope)) => {
            format!("release at session {}", scope.session_id())
        }
        Ok(ConditionedRelease::Stale) => "stale".to_string(),
        Ok(_) => "an answer this row does not know".to_string(),
        Err(error) => error_shown(error),
    }
}

/// The decision of a conditioned release, asked as a crate outside this one
/// asks it: with a handle of the mob, the member's identity and the
/// expectation as a string, through public items only
/// (`MobMcpState::conditioned_release_decision`, `MobMcpState::handle_for`).
/// An occupant on another session answers stale, as does an expectation
/// that is no session id; the member's own session answers the scope to
/// release at, on that session; an identity no member holds answers stale;
/// the seat a retired member left answers stale, for the retired member's
/// session and for an expectation that is no session id. The decision
/// releases nobody: the occupant is as it was after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_decision_of_a_conditioned_release_is_asked_with_a_handle_alone() {
    let (host, before, created) = host_with_keep_fault(None).await;
    let survivor = AgentIdentity::from(SURVIVOR);
    let nobody = AgentIdentity::from("nobody");
    let own = before
        .session
        .clone()
        .expect("setup: the occupant is on a session");
    let own_text = own.to_string();
    let other_text = SessionId::new().to_string();
    let live_before = live(&host, &before).await;
    let state = host.state();

    let handle = state
        .handle_for(&created)
        .await
        .expect("setup: the mob's handle");
    let elsewhere =
        MobMcpState::conditioned_release_decision(&handle, &survivor, &other_text).await;
    let no_session =
        MobMcpState::conditioned_release_decision(&handle, &survivor, "no session id").await;
    let on_its_session =
        MobMcpState::conditioned_release_decision(&handle, &survivor, &own_text).await;
    let unknown = MobMcpState::conditioned_release_decision(&handle, &nobody, &own_text).await;
    drop(handle);
    let after = host.seat().await;
    let live_after = live(&host, &after).await;
    // The seat a retired member left: its read answers "no session
    // binding", and the roster holds no member.
    let retiring = state.mob_retire(&created, survivor.clone());
    let retired = answer_of(retiring).await;
    let handle = state
        .handle_for(&created)
        .await
        .expect("setup: the mob's handle after the retire");
    let left = MobMcpState::conditioned_release_decision(&handle, &survivor, &own_text).await;
    let left_no_session =
        MobMcpState::conditioned_release_decision(&handle, &survivor, "no session id").await;
    drop(handle);
    println!(
        "DECISION OF A CONDITIONED RELEASE, ASKED WITH A HANDLE | occupant on another session: {} \
         | expectation that is no session id: {} | the member's own session: {} | identity no \
         member holds: {} | occupant: session {} materialized={live_before} | after: session {} \
         materialized={live_after} | SEAT ITS MEMBER LEFT | retire: {retired} | the retired \
         member's session: {} | expectation that is no session id: {}",
        decision_shown(&elsewhere),
        decision_shown(&no_session),
        decision_shown(&on_its_session),
        decision_shown(&unknown),
        shown(before.session.as_ref()),
        shown(after.session.as_ref()),
        decision_shown(&left),
        decision_shown(&left_no_session),
    );
    host.finish().await;
    assert!(live_before, "setup: the occupant is live on its session");
    assert_eq!(retired, "ok", "setup: the retire answers");
    match &on_its_session {
        Ok(ConditionedRelease::AtScope(scope)) => assert_eq!(
            scope.session_id(),
            &own,
            "the scope to release at is on the member's session"
        ),
        other => panic!(
            "the member's own session answers the scope to release at: {}",
            decision_shown(other)
        ),
    }
    for (case, answer) in [
        ("an occupant on another session", &elsewhere),
        ("an expectation that is no session id", &no_session),
        ("an identity no member holds", &unknown),
        ("the retired member's session, for the seat it left", &left),
        (
            "an expectation that is no session id, for the seat a member left",
            &left_no_session,
        ),
    ] {
        assert!(
            matches!(answer, Ok(ConditionedRelease::Stale)),
            "{case} answers stale: {}",
            decision_shown(answer)
        );
    }
    assert_eq!(after.session, before.session, "the occupant is as it was");
    assert_eq!(live_after, live_before, "and as live as it was");
}

/// The MCP host tool reads the expectation. `meerkat_mob_release_member`
/// with an `expected_session_id` that is not the member's session answers
/// `stale` and the member stays live; with the member's session it releases
/// the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mcp_release_tool_releases_only_a_member_on_the_expected_session() {
    let (host, before, created) = host_with_keep_fault(None).await;
    let own = before
        .session
        .as_ref()
        .expect("setup: the survivor is on a session")
        .to_string();
    let tool = "meerkat_mob_release_member";
    let expecting = |session: String| {
        json!({
            "mob_id": created.to_string(),
            "agent_identity": SURVIVOR,
            "expected_session_id": session,
        })
    };
    let live_before = live(&host, &before).await;
    let other = expecting(SessionId::new().to_string());
    let stale = meerkat_mob_mcp::handle_public_tools_call(host.state(), tool, &other).await;
    let live_after_stale = live(&host, &before).await;
    let matching = tokio::time::timeout(bound(), async {
        loop {
            let arguments = expecting(own.clone());
            let calling = meerkat_mob_mcp::handle_public_tools_call(host.state(), tool, &arguments);
            match calling.await {
                Ok(answer) => break answer,
                Err(error) => {
                    let error = format!("{error:?}");
                    assert!(
                        error.contains("mob_lifecycle_operation_pending"),
                        "the conditioned release through the tool: {error}"
                    );
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        }
    })
    .await
    .expect("the conditioned release is admitted once the member is idle");
    let live_after_matching = live(&host, &before).await;
    let stale_shown = match &stale {
        Ok(answer) => answer.to_string(),
        Err(error) => format!("error {error:?}"),
    };
    println!(
        "MCP RELEASE TOOL | survivor materialized={live_before} | expecting another session: \
         {stale_shown} | survivor materialized after it={live_after_stale} | expecting the \
         member's session: {matching} | survivor materialized after it={live_after_matching}"
    );
    host.finish().await;
    assert!(live_before, "setup: the survivor is live");
    let stale = stale.expect("a stale expectation is answered, not refused");
    assert_eq!(stale["release"], "stale");
    assert!(
        stale.get("session_id").is_none(),
        "a stale answer names no session"
    );
    assert_eq!(stale["mob_kept"], false);
    assert!(live_after_stale, "a stale expectation releases nobody");
    assert_eq!(matching["release"], "released");
    assert_eq!(matching["session_id"], own);
    assert!(!live_after_matching, "the member's own session releases it");
}

/// A mob that is not running takes no keep. The keep asked of it answers
/// that the mob owes it and did not record it, because it is not running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_keep_asked_of_a_mob_that_is_not_running_answers_that_it_was_not_recorded() {
    let host = Host::between_in_a_created_mob().await;
    let created = host.mob.clone();
    let after_retire = journal(&host, &created).await;
    let stopping = host.state().mob_stop(&created);
    let stopped = answer_of(stopping).await;
    let status = mob_read(&host, &created).await;
    let handle = host
        .state()
        .handle_for(&created)
        .await
        .expect("the stopped mob's handle");
    let keep = handle.clear_owner_archive_cleanup().await;
    let keep_shown = match &keep {
        Ok(answer) => format!("{answer:?}"),
        Err(error) => error_shown(error),
    };
    let told = host.release_answering(SURVIVOR, None).await;
    let stored = journal_in_store(&host, &created).await;
    println!(
        "KEEP ASKED OF A MOB THAT IS NOT RUNNING | stop: {stopped} | mob read: {status} | the \
         keep answered: {keep_shown} | the release answered: {} | journal in the store file \
         (rows, kept): {stored:?} after the retire: {after_retire:?}",
        release_shown(&told)
    );
    host.finish().await;
    assert_eq!(stopped, "ok", "setup: the stop answers");
    assert!(
        matches!(
            keep,
            Ok(meerkat_mob::OwnerArchiveCleanupClear::NotRecorded(
                KeepReason::MobNotRunning
            ))
        ),
        "the keep answers that it was not recorded: {keep_shown}"
    );
    assert_eq!(stored.map(|(_, kept)| kept), Some(0), "no keep was written");
    // A stopped mob still releases its member; the keep it owes is answered
    // as not recorded, with the same reason.
    let answer = told.expect("the release of a member of a stopped mob answers");
    assert!(!answer.mob_kept);
    assert_eq!(not_recorded(&answer), Some(KeepReason::MobNotRunning));
}

/// The released member's session is answered only to a caller that may list
/// the mob's members: the retire scope alone releases, and is told no
/// session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_release_answers_a_session_only_to_a_caller_that_may_list_the_mob() {
    use meerkat_mob::machines::mob_machine::ControlScope;

    let host = Host::between().await;
    let before = host.seat().await;
    let survivor = AgentIdentity::from(SURVIVOR);
    let principal = meerkat_core::auth::PrincipalId::new("releaser").expect("principal id");
    let releaser = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
        principal.clone(),
    ));
    let handle = host
        .state()
        .handle_for(&host.mob)
        .await
        .expect("the mob's handle");
    releaser.mob_insert_handle(host.mob.clone(), handle).await;
    let grant = |scopes: &[ControlScope]| {
        host.state().mob_grant_scopes(
            &host.mob,
            principal.clone(),
            scopes.iter().copied().collect(),
            None,
        )
    };
    let release = || async {
        tokio::time::timeout(bound(), async {
            loop {
                let releasing = releaser.mob_release_member_expecting(&host.mob, &survivor, None);
                match releasing.await {
                    Err(MobError::LifecycleOperationPending { .. }) => {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                    answer => break answer,
                }
            }
        })
        .await
        .expect("the release answers within the bound")
    };
    let ungranted = release().await;
    grant(&[ControlScope::Retire])
        .await
        .expect("the owner grants the retire scope");
    let retire_only = release().await;
    grant(&[ControlScope::Retire, ControlScope::List])
        .await
        .expect("the owner grants the retire and list scopes");
    let retire_and_list = release().await;
    println!(
        "RELEASE ANSWER'S SESSION | principal without a grant: {} | with the retire scope only: \
         {} | with the retire and list scopes: {}",
        release_shown(&ungranted),
        release_shown(&retire_only),
        release_shown(&retire_and_list)
    );
    host.finish().await;
    let denied = ungranted.expect_err("the release asks the retire scope");
    assert_eq!(variant_of(&denied), "ScopeDenied");
    let retire_only = retire_only.expect("the retire scope releases");
    assert_ne!(retire_only.release, Word::Stale);
    assert_eq!(
        retire_only.released_session, None,
        "a caller that may not list the mob is told no session"
    );
    let retire_and_list = retire_and_list.expect("the retire scope releases");
    assert_eq!(
        retire_and_list.released_session, before.session,
        "a caller that may list the mob is told the member's session"
    );
}

/// A journal that holds the record of the keep twice (what a second record
/// after a lost acknowledgement would leave) is read at the host's next
/// start as one keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_journal_that_holds_the_keep_twice_is_read_as_one_keep() {
    use meerkat_mob::store::MobEventStore;

    let mut host = Host::between_in_a_created_mob().await;
    let before = host.seat().await;
    let created = host.mob.clone();
    let released = host.release_reporting(SURVIVOR).await;
    let once = journal(&host, &created).await;
    let path = host
        .state()
        .persistent_mob_store_path(&created)
        .expect("setup: the created mob's store is a file");
    let stores = meerkat_mob::SqliteMobStores::open(&path).expect("setup: open the mob's store");
    let appended = stores
        .event_store()
        .append_record(meerkat_mob::NewMobJournalRecord::for_test(
            created.clone(),
            meerkat_mob::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await;
    let appended = match appended {
        Ok(record) => format!("ok at cursor {}", record.cursor),
        Err(error) => format!("error ({error})"),
    };
    drop(stores);
    let twice = journal_read(&host, &created).await;

    restart(&mut host).await;
    let hosted = host.state().handle_for(&created).await.is_ok();
    let seat = host.seat().await;
    let same_seat = seat.session.is_some()
        && seat.session == before.session
        && seat.generation == before.generation;
    let sent = host.send(SURVIVOR, "QUAL-WORK-D").await;
    host.await_request("QUAL-WORK-D", sent.wait()).await;
    let holding = host.requests_holding("QUAL-WORK-D").len();
    let again = host.release_answering(SURVIVOR, None).await;
    let again_shown = release_shown(&again);
    let in_the_end = journal_read(&host, &created).await;
    println!(
        "KEEP RECORDED TWICE | release answered mob_kept={} | journal (rows, kept): {once:?} | \
         a second record appended: {appended} | journal: {twice:?} | NEXT START | mob hosted=\
         {hosted} | survivor: session {} generation {} same seat={same_seat} | QUAL-WORK-D: {} \
         | requests holding it={holding} | a release after the start: {again_shown} | journal \
         in the end: {in_the_end:?}",
        released.mob_kept,
        shown(seat.session.as_ref()),
        shown(seat.generation.as_ref()),
        sent.label(),
    );
    host.finish().await;
    assert!(released.mob_kept, "setup: the release recorded the keep");
    assert_eq!(once.1, 1, "setup: the journal holds the keep once");
    assert!(
        appended.starts_with("ok"),
        "setup: a second record of the keep is appended: {appended}"
    );
    assert_eq!(twice, Some((once.0 + 1, 2)), "the journal holds it twice");
    assert!(hosted, "the mob stands at the host's next start");
    assert!(same_seat, "the survivor is on its session and generation");
    assert_eq!(sent.label(), "admitted");
    assert_eq!(holding, 1, "and does the work once");
    let again = again.expect("a release after the start answers");
    assert!(
        !again.mob_kept,
        "a release after the start has nothing to record"
    );
    assert_eq!(not_recorded(&again), None);
    assert_eq!(in_the_end, twice, "and writes nothing");
}

/// The chain's tail: the survivor, in the mob its retired seating member
/// created, creates a mob of its own and seats a member in it. The host
/// releases the survivor. After a start both mobs stand, the survivor's
/// because the host kept it and the survivor's own because its creator's
/// session is not archived, and both members take work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_released_survivors_own_mob_stands_with_it() {
    let mut host = Host::between_in_a_created_mob().await;
    let before = host.seat().await;
    let released = host.release_reporting(SURVIVOR).await;
    host.done(SURVIVOR, WORK_C, DONE_C).await;

    // The survivor creates its own mob and seats a member in it.
    let survivor = host.session_of(SURVIVOR).await;
    let own = format!("own-{}", host.fixture.scope);
    let answer = call(
        &host.tools_of(&survivor),
        "mob_create",
        json!({ "definition": {
            "id": own,
            "profiles": { ROLE: {
                "model": "claude-sonnet-4-5",
                "tools": { "comms": true },
                "peer_description": "worker",
                "external_addressable": true,
                "runtime_mode": "turn_driven"
            } }
        } }),
    )
    .await;
    assert_eq!(answer["mob_id"], own, "setup: mob_create: {answer}");
    call(
        &host.tools_of(&survivor),
        "mob_spawn_member",
        json!({
            "mob_id": own,
            "profile": ROLE,
            "member_id": SECOND,
            "runtime_mode": "turn_driven"
        }),
    )
    .await;
    let own = MobId::from(own.as_str());
    let second = AgentIdentity::from(SECOND);
    let content = ContentInput::Text("QUAL-WORK-G1".to_string());
    host.state()
        .mob_member_send(&own, second.clone(), content, HandlingMode::Queue, None)
        .await
        .expect("the member of the survivor's own mob takes work");
    let second_session = host
        .state()
        .mob_resolve_bridge_session_id(&own, &second)
        .await
        .expect("the session read answers")
        .expect("the member is bound to a session");
    assert!(
        host.stored_within(&second_session, "QUAL-DONE-G1", bound())
            .await,
        "the member of the survivor's own mob did its work"
    );

    restart(&mut host).await;
    let kept_hosted = host.state().handle_for(&host.mob).await.is_ok();
    let own_hosted = host.state().handle_for(&own).await.is_ok();
    let line = stands(&host, SURVIVOR, &before, "QUAL-WORK-D", &[WORK_A, WORK_C]).await;
    let content = ContentInput::Text("QUAL-WORK-G2".to_string());
    let after_start = host
        .state()
        .mob_member_send(&own, second.clone(), content, HandlingMode::Queue, None)
        .await;
    let served = after_start.is_ok()
        && host
            .stored_within(&second_session, "QUAL-DONE-G2", bound())
            .await;
    println!(
        "SURVIVOR'S OWN MOB | release answered mob_kept={} | after a start: kept mob \
         hosted={kept_hosted} own mob hosted={own_hosted} | {line} | member of the own mob \
         served={served}",
        released.mob_kept
    );
    host.finish().await;
    assert!(released.mob_kept, "the release kept the survivor's mob");
    assert!(kept_hosted, "the survivor's mob stands after the start");
    assert!(own_hosted, "the mob the survivor created stands with it");
    assert!(
        served,
        "the member of the survivor's own mob takes work after the start: {after_start:?}"
    );
}

/// The restart boundary of a chain in a mob the host created: the seating
/// member seats the survivor, the survivor seats a second member, the
/// seating member is retired, and the host releases the survivor and then
/// the second member; each takes work. After a start, with no release,
/// nobody reports its work to another member, and each is on its session
/// and generation and takes work with its earlier work in the request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_start_each_released_member_stands_as_its_own_owner() {
    let requests = Requests::default();
    let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
    let mut host = Host::open(fixture, requests).await;
    host.seat_under(SURVIVOR, SEATING).await;
    host.done(SURVIVOR, WORK_A, DONE_A).await;
    host.seat_under(SECOND, SURVIVOR).await;
    host.done(SECOND, "QUAL-WORK-H1", "QUAL-DONE-H1").await;
    host.retire_seating().await;
    let survivor_before = host.seat_of(SURVIVOR).await;
    let second_before = host.seat_of(SECOND).await;

    let named = host.release_reporting(SURVIVOR).await;
    host.done(SURVIVOR, WORK_C, DONE_C).await;
    let second_released = host.release_reporting(SECOND).await;
    host.done(SECOND, "QUAL-WORK-H2", "QUAL-DONE-H2").await;

    restart(&mut host).await;
    let to_survivor = host.reporting_to(SURVIVOR).await;
    let to_second = host.reporting_to(SECOND).await;
    let survivor = stands(
        &host,
        SURVIVOR,
        &survivor_before,
        "QUAL-WORK-D",
        &[WORK_A, WORK_C],
    )
    .await;
    let second = stands(
        &host,
        SECOND,
        &second_before,
        "QUAL-WORK-H3",
        &["QUAL-WORK-H1", "QUAL-WORK-H2"],
    )
    .await;
    let to_survivor_after_work = host.reporting_to(SURVIVOR).await;
    println!(
        "RESTART BOUNDARY | releases answered mob_kept={} and {} | after the start, reporting \
         to the survivor: {to_survivor:?} to the second member: {to_second:?} | {survivor} | \
         {second} | reporting to the survivor after both worked: {to_survivor_after_work:?}",
        named.mob_kept, second_released.mob_kept
    );
    let mob = host.mob.clone();
    host.finish().await;
    assert!(
        !named.mob_kept && !second_released.mob_kept,
        "a mob the host created is not kept by a release"
    );
    assert_eq!(
        named.reporting_members,
        vec![(mob, AgentIdentity::from(SECOND))],
        "the survivor's release named the second member"
    );
    assert!(
        to_survivor.is_empty() && to_second.is_empty(),
        "after the start nobody reports its work to another member"
    );
    assert!(
        to_survivor_after_work.is_empty(),
        "and nobody does once both are woken"
    );
}

/// A release of a survivor that itself seated a member: the release ends
/// the survivor's operation registry, so the second member is refused from
/// then on, also after the survivor is woken, until the host releases the
/// second member too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_of_a_member_that_itself_seated_a_member() {
    let requests = Requests::default();
    let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
    let host = Host::open(fixture, requests).await;
    host.seat_under(SURVIVOR, SEATING).await;
    host.done(SURVIVOR, WORK_A, DONE_A).await;
    host.seat_under(SECOND, SURVIVOR).await;
    host.done(SECOND, "QUAL-WORK-D1", "QUAL-DONE-D1").await;
    host.retire_seating().await;
    let second = vec![(host.mob.clone(), AgentIdentity::from(SECOND))];
    assert_eq!(
        host.reporting_to(SURVIVOR).await,
        second,
        "the second member reports its work to the survivor"
    );
    assert!(
        host.reporting_to(SECOND).await.is_empty(),
        "nobody reports to a member that seated nobody"
    );

    // The survivor's session is still registered: the second member reports
    // to it.
    let before_release = host.send(SECOND, "QUAL-WORK-D2").await.label();
    // The host releases the survivor: the answer names the second member.
    let named = host.release_reporting(SURVIVOR).await.reporting_members;
    assert_eq!(
        named, second,
        "the release's answer names the second member"
    );
    let after_release = host.send(SECOND, "QUAL-WORK-D3").await.label();
    // The survivor's next delivery wakes it.
    host.done(SURVIVOR, WORK_C, DONE_C).await;
    let after_wake = host.send(SECOND, "QUAL-WORK-D4").await.label();
    // The second member is still named while it is refused.
    let named_while_refused = host.reporting_to(SURVIVOR).await;
    // The host releases the second member too.
    let named_by_second = host.release_reporting(SECOND).await.reporting_members;
    let after_own_release = host.send(SECOND, "QUAL-WORK-D5").await.label();
    let session = host.session_of(SECOND).await;
    let woken = host.stored_within(&session, "QUAL-DONE-D5", bound()).await;
    let named_after = host.reporting_to(SURVIVOR).await;
    println!(
        "SURVIVOR CHAIN | send to the second member: before the survivor's release: \
         {before_release} | after it: {after_release} | after the survivor's wake: {after_wake} | \
         after its own release: {after_own_release}"
    );
    println!(
        "SURVIVOR CHAIN | reporting to the survivor: at its release: {named:?} | while the \
         second member is refused: {named_while_refused:?} | after the second member's own \
         release and wake (woken={woken}): {named_after:?}"
    );
    host.finish().await;
    assert_eq!(
        named_while_refused, second,
        "the second member is named for as long as it is refused"
    );
    assert!(
        named_by_second.is_empty(),
        "the second member's own release names nobody"
    );
    assert!(woken, "the second member did the work that woke it");
    assert!(
        named_after.is_empty(),
        "the second member, woken under its own session, reports to the survivor no more"
    );
    let refused = format!("refused ({REFUSAL})");
    assert_eq!(
        before_release, "admitted",
        "the second member serves while the survivor is registered"
    );
    assert_eq!(
        after_release, refused,
        "the survivor's release ends the second member's operation owner"
    );
    assert_eq!(
        after_wake, refused,
        "the survivor's wake does not serve the second member again"
    );
    assert_eq!(
        after_own_release, "admitted",
        "the second member serves again after its own release"
    );
}

/// The members that report to a member are named only from the mobs the
/// caller may list. The seating member seated one member in its own mob and
/// one in a mob it created. The owner reads both. A principal without a
/// grant reads nobody, and with the `list` scope on the seating member's mob
/// alone it reads the member of that mob and not the one of the created mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reporting_members_are_named_only_from_mobs_the_caller_may_list() {
    use meerkat_mob::machines::mob_machine::ControlScope;

    let host = Host::in_a_created_mob().await;
    // One more member, in the seating member's own mob, under its session.
    let owner = host.session_of(SEATING).await;
    let parent = host.state().handle_for(&host.parent).await;
    let parent = parent.expect("the seating member's mob is hosted");
    let mut spec = SpawnMemberSpec::new(ROLE, SECOND);
    spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
    parent
        .spawn_spec_with_generated_owner_context(spec, owner)
        .await
        .expect("the second member is seated under the seating member's session");
    let second = AgentIdentity::from(SECOND);
    let work = ContentInput::Text("QUAL-WORK-F1".to_string());
    host.state()
        .mob_member_send(
            &host.parent,
            second.clone(),
            work,
            HandlingMode::Queue,
            None,
        )
        .await
        .expect("the second member takes work");
    let second_session = host
        .state()
        .mob_resolve_bridge_session_id(&host.parent, &second)
        .await
        .expect("the session read answers")
        .expect("the second member is bound to a session");
    assert!(
        host.stored_within(&second_session, "QUAL-DONE-F1", bound())
            .await,
        "the second member did its work"
    );

    let in_parent = (host.parent.clone(), second.clone());
    let in_created = (host.mob.clone(), AgentIdentity::from(SURVIVOR));
    let seating = AgentIdentity::from(SEATING);
    let by_owner = host.reporting_to(SEATING).await;

    // Another principal, on a state that serves the same two mobs.
    let principal = meerkat_core::auth::PrincipalId::new("viewer").expect("principal id");
    let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
        principal.clone(),
    ));
    for mob in [&host.parent, &host.mob] {
        let handle = host
            .state()
            .handle_for(mob)
            .await
            .expect("the mob's handle");
        viewer.mob_insert_handle(mob.clone(), handle).await;
    }
    let ungranted = viewer
        .mob_members_reporting_to(&host.parent, &seating)
        .await;
    host.state()
        .mob_grant_scopes(
            &host.parent,
            principal,
            std::collections::BTreeSet::from([ControlScope::List]),
            None,
        )
        .await
        .expect("the owner grants the list scope on the seating member's mob");
    let granted_one = viewer
        .mob_members_reporting_to(&host.parent, &seating)
        .await
        .expect("the read answers");
    println!(
        "REPORTING SCOPE | owner: {by_owner:?} | principal without a grant: {ungranted:?} | \
         with the list scope on the seating member's mob only: {granted_one:?}"
    );
    host.finish().await;
    assert_eq!(
        by_owner,
        vec![in_parent.clone(), in_created],
        "the owner reads the member of each mob"
    );
    let refused = ungranted.expect_err("a principal that may list neither mob is refused");
    assert_eq!(variant_of(&refused), "ScopeDenied");
    assert_eq!(
        granted_one,
        vec![in_parent],
        "a principal that may list one mob is told that mob's member only"
    );
}

/// The read of the members that report to a member asks the list scope on
/// the mob the member is named in. A principal that may list another mob
/// only is refused, and so is told no name of the mob it may list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_reporting_members_read_asks_the_list_scope_on_the_named_mob() {
    use meerkat_mob::machines::mob_machine::ControlScope;

    let host = Host::in_a_created_mob().await;
    let seating = AgentIdentity::from(SEATING);
    let in_created = (host.mob.clone(), AgentIdentity::from(SURVIVOR));
    let principal = meerkat_core::auth::PrincipalId::new("viewer").expect("principal id");
    let viewer = MobMcpState::new_in_memory_as(meerkat_mob::MobControlPrincipal::External(
        principal.clone(),
    ));
    for mob in [&host.parent, &host.mob] {
        let handle = host
            .state()
            .handle_for(mob)
            .await
            .expect("the mob's handle");
        viewer.mob_insert_handle(mob.clone(), handle).await;
    }
    // The list scope on the mob the seating member created, not on the mob
    // the seating member is seated in.
    host.state()
        .mob_grant_scopes(
            &host.mob,
            principal.clone(),
            std::collections::BTreeSet::from([ControlScope::List]),
            None,
        )
        .await
        .expect("the owner grants the list scope on the created mob");
    let other_only = viewer
        .mob_members_reporting_to(&host.parent, &seating)
        .await;
    host.state()
        .mob_grant_scopes(
            &host.parent,
            principal,
            std::collections::BTreeSet::from([ControlScope::List]),
            None,
        )
        .await
        .expect("the owner grants the list scope on the seating member's mob");
    let both = viewer
        .mob_members_reporting_to(&host.parent, &seating)
        .await;
    println!(
        "REPORTING READ | with the list scope on another mob only: {} | with the list scope on \
         both mobs: {both:?}",
        match &other_only {
            Ok(named) => format!("ok {named:?}"),
            Err(error) => error_shown(error),
        }
    );
    host.finish().await;
    let refused = other_only
        .expect_err("a principal that may not list the mob the member is named in is refused");
    assert_eq!(variant_of(&refused), "ScopeDenied");
    assert_eq!(
        both.expect("a principal that may list both mobs is answered"),
        vec![in_created],
        "and is told the member that reports to the seating member"
    );
}

/// A mob the host kept resumes after a start, and the host's list of held
/// child mobs does not name it. In this fixture the mob can never be held:
/// its creator's session reads archived, so without the keep it ends at the
/// start. The row where a hold is possible (a creator's session that cannot
/// be observed at the start) is the `meerkat-mob-mcp` library row
/// `restored_child_mob_the_host_kept_is_not_held_when_its_owner_cannot_be_observed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_mob_resumes_and_is_not_held_after_a_start() {
    let mut host = Host::between_in_a_created_mob().await;
    let created = host.mob.clone();
    let released = host.release_reporting(SURVIVOR).await;
    restart(&mut host).await;
    let hosted = host.state().handle_for(&created).await.is_ok();
    let held = host.state().held_child_mobs().await;
    println!(
        "KEPT MOB AFTER A START | release answered mob_kept={} | mob hosted={hosted} | held \
         child mobs: {held:?}",
        released.mob_kept
    );
    host.finish().await;
    assert!(released.mob_kept, "setup: the release recorded the keep");
    assert!(hosted, "the kept mob resumes at the start");
    let held = held.expect("the held set is read");
    assert!(
        held.iter().all(|(mob, _)| mob != &created),
        "the kept mob is not held: {held:?}"
    );
}

/// The same without a retirement: a member that seated a member is released
/// while both are seated. Releasing the second member first changes nothing:
/// woken while the member that seated it is registered, it reports to that
/// member again, and that member's release then ends its operation owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_of_a_seated_member_before_the_member_that_seated_it() {
    let requests = Requests::default();
    let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
    let host = Host::open(fixture, requests).await;
    host.seat_under(SECOND, SEATING).await;
    host.done(SECOND, "QUAL-WORK-E1", "QUAL-DONE-E1").await;

    // The second member is released first and woken by its next delivery.
    host.release(SECOND).await;
    let after_own_release = host.send(SECOND, "QUAL-WORK-E2").await.label();
    let session = host.session_of(SECOND).await;
    let woken = host.stored_within(&session, "QUAL-DONE-E2", bound()).await;
    // The member that seated it is released, and woken by its next delivery.
    host.release(SEATING).await;
    let after_release = host.send(SECOND, "QUAL-WORK-E3").await.label();
    host.done(SEATING, "QUAL-WORK-E4", "QUAL-DONE-E4").await;
    let after_wake = host.send(SECOND, "QUAL-WORK-E5").await.label();
    // The second member is released again.
    host.release(SECOND).await;
    let after_second_release = host.send(SECOND, "QUAL-WORK-E6").await.label();
    println!(
        "SEATED FIRST | send to the second member: after its own release: {after_own_release} \
         (woken={woken}) | after the release of the member that seated it: {after_release} | \
         after that member's wake: {after_wake} | after its own second release: \
         {after_second_release}"
    );
    host.finish().await;
    let refused = format!("refused ({REFUSAL})");
    assert_eq!(
        after_own_release, "admitted",
        "the second member is woken by its next delivery"
    );
    assert!(woken, "the second member did the work that woke it");
    assert_eq!(
        after_release, refused,
        "the release of the member that seated it ends its operation owner"
    );
    assert_eq!(
        after_wake, refused,
        "that member's wake does not serve the second member again"
    );
    assert_eq!(
        after_second_release, "admitted",
        "the second member serves again after its own release"
    );
}

/// A restart of the host: the survivor keeps its session and its generation,
/// and it is still held. Work sent after the restart, before a release, is
/// refused as work for a member whose operation owner ended, and the model
/// is asked nothing for it. The host's release of the survivor by name ends
/// that: work C sent after the release is admitted and done once, with work
/// A in the history of the request. The seating member stays retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_of_the_host_with_a_survivor_whose_seating_member_is_retired() {
    const WORK_R: &str = "QUAL-WORK-R1";
    let mut host = Host::between().await;
    let before = host.seat().await;

    let relaunch = script(Arc::clone(&host.requests));
    host.fixture
        .restart_cold_with(relaunch, |state, _| state)
        .await;

    let held = send_read(&host, WORK_R).await;
    println!(
        "SURVIVOR RESTART | after the restart, before a release: send {WORK_R}: {} | typed as \
         member_operation_owner_ended={} | model requests holding it={}",
        held.answer, held.owner_ended, held.requests
    );
    host.release(SURVIVOR).await;
    let read = host
        .read(
            "SURVIVOR RESTART",
            "restarted, then released by name",
            &before,
        )
        .await;
    host.finish().await;
    assert!(
        held.owner_ended,
        "after the restart a send to the survivor is still refused as work for a member whose \
         operation owner ended: {}",
        held.answer
    );
    assert_eq!(
        held.requests, 0,
        "the model is asked nothing for the refused work"
    );
    assert_kept(&read, "the restart and the release");
}

/// What one send of work to the survivor answered, and what the model was
/// asked for it.
struct SendRead {
    answer: String,
    /// The send was refused with the typed refusal of a member whose
    /// operation owner ended.
    owner_ended: bool,
    admitted: bool,
    /// The model requests that hold the work, and whether one of them holds
    /// work A, which the survivor did before its operation owner ended.
    requests: usize,
    with_a: bool,
}

/// One send of `work` to the survivor through `MobMcpState::mob_member_send`,
/// read with its typed answer. An admitted send is given the time to reach
/// the model; a refused one is given a moment in which it must not.
async fn send_read(host: &Host, work: &'static str) -> SendRead {
    let survivor = AgentIdentity::from(SURVIVOR);
    let content = ContentInput::Text(work.to_string());
    let sending =
        host.state()
            .mob_member_send(&host.mob, survivor, content, HandlingMode::Queue, None);
    let (answer, owner_ended, admitted) = match tokio::time::timeout(bound(), sending).await {
        Ok(Ok(_)) => ("admitted".to_string(), false, true),
        Ok(Err(error)) => (
            error_shown(&error),
            matches!(
                error.without_shared_lifecycle_wrapper(),
                MobError::MemberOperationOwnerEnded
            ),
            false,
        ),
        Err(_) => ("no answer within the bound".to_string(), false, false),
    };
    if admitted {
        host.await_request(work, Duration::from_secs(30)).await;
    } else {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let holding = host.requests_holding(work);
    SendRead {
        answer,
        owner_ended,
        admitted,
        requests: holding.len(),
        with_a: holding.iter().any(|request| request.contains(WORK_A)),
    }
}

/// How the registration of the seating member's session ended.
#[derive(Clone, Copy)]
enum OwnerEnd {
    /// The host retired the seating member.
    Retired,
    /// The host released the seating member, which stays seated.
    Released,
}

impl OwnerEnd {
    /// The host whose survivor is refused because its operation owner ended
    /// this way, with no release of the survivor.
    async fn host(self) -> Host {
        match self {
            Self::Retired => Host::between().await,
            Self::Released => Host::between_seating_released().await,
        }
    }
}

/// The first half of the pair: what a send to a survivor no host released
/// answers after a start. One printed line.
fn refused_line(row: &str, after: &AfterTheEnd, sent: &SendRead, since: usize) -> String {
    format!(
        "{row} | {} | refused after the start, before an explicit release: {} | typed as \
         member_operation_owner_ended={} | model requests holding the work={} | model requests \
         since the end={since}",
        after.shown(),
        sent.answer,
        sent.owner_ended,
        sent.requests
    )
}

/// What the first half asserts: the survivor's mob stands with the survivor
/// on its seat, the send is refused as a member whose operation owner ended,
/// and the model is asked nothing for it.
fn assert_refused_after_the_start(after: &AfterTheEnd, sent: &SendRead) {
    assert!(after.stopped_both, "the end stopped the survivor's mob");
    assert!(
        after.hosted && after.same_seat,
        "the mob stands after the start with the survivor on its seat"
    );
    assert!(
        sent.owner_ended,
        "a send to a survivor no host released is refused after the start as a member whose \
         operation owner ended: {}",
        sent.answer
    );
    assert_eq!(
        sent.requests, 0,
        "the model is asked nothing for the refused work"
    );
}

/// What the survivor's seat record says of who seated it, as a row prints
/// it: the kind, and whether it names a creating seat.
async fn seat_record_shown(host: &Host) -> String {
    let survivor = AgentIdentity::from(SURVIVOR);
    let seat = match host.state().handle_for(&host.mob).await {
        Ok(handle) => handle.member_seat(&survivor).await,
        Err(_) => None,
    };
    seat.map_or_else(
        || "none".to_string(),
        |seat| {
            format!(
                "kind {:?}, names a creating seat={}",
                seat.kind(),
                seat.recorded().is_some()
            )
        },
    )
}

/// A survivor no host released, over an end of the host: the seating
/// member's registration ended as `owner_end` says and the survivor's sends
/// are refused; no host releases the survivor; the host is ended as `end`
/// says and started again over the same stores. The survivor is on its seat,
/// and a send to it after the start, before any explicit release, is refused
/// as a member whose operation owner ended; the model is asked nothing for
/// it.
async fn no_release_before_the_end_row(row: &str, owner_end: OwnerEnd, end: End) {
    const WORK_R: &str = "QUAL-WORK-R1";
    let mut host = owner_end.host().await;
    let before = host.seat().await;
    let seat_record = seat_record_shown(&host).await;
    let mob = host.mob.clone();
    let after = end_and_next_start(&mut host, end, &mob, &before).await;
    let sent = send_read(&host, WORK_R).await;
    let since = host.requests.lock().expect("the requests lock").len() - after.requests_at_the_end;
    println!("{row} | the survivor's seat record before the end: {seat_record}");
    println!("{}", refused_line(row, &after, &sent, since));
    host.finish().await;
    assert_refused_after_the_start(&after, &sent);
}

/// The seating member was retired and no host released the survivor: after
/// a graceful end of the host and its next start, a send to the survivor is
/// refused as a member whose operation owner ended, and the model is asked
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_graceful_end_a_survivor_no_host_released_is_refused_until_it_is_released() {
    no_release_before_the_end_row(
        "NO RELEASE, RETIRED OWNER, GRACEFUL END",
        OwnerEnd::Retired,
        End::Graceful,
    )
    .await;
}

/// The same after a forced end of the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_survivor_no_host_released_is_refused_until_it_is_released() {
    no_release_before_the_end_row(
        "NO RELEASE, RETIRED OWNER, FORCED END",
        OwnerEnd::Retired,
        End::Forced,
    )
    .await;
}

/// The twin with the seating member released instead of retired, after a
/// graceful end of the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_graceful_end_a_survivor_of_a_released_owner_is_refused_until_it_is_released() {
    no_release_before_the_end_row(
        "NO RELEASE, RELEASED OWNER, GRACEFUL END",
        OwnerEnd::Released,
        End::Graceful,
    )
    .await;
}

/// The same after a forced end of the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_a_survivor_of_a_released_owner_is_refused_until_it_is_released() {
    no_release_before_the_end_row(
        "NO RELEASE, RELEASED OWNER, FORCED END",
        OwnerEnd::Released,
        End::Forced,
    )
    .await;
}

/// What a row reads of the survivor once work sent after its release was
/// done: the second half of the pair. One printed line.
struct ServedAfterTheRelease {
    line: String,
    released: bool,
    again_nothing: bool,
    admitted: bool,
    same_seat: bool,
    requests: usize,
    with_a: bool,
    stored: bool,
}

/// The second half of the pair, after the host's two ordinary releases of
/// the survivor answered `first` and `again`: one send of `work`, and the
/// survivor's seat, its session in this process and its stored reply.
async fn served_after_the_release(
    host: &Host,
    row: &str,
    before: &Seat,
    first: &Result<MobMemberRelease, MobError>,
    again: &Result<MobMemberRelease, MobError>,
    work: &'static str,
) -> ServedAfterTheRelease {
    let sent = send_read(host, work).await;
    let seat = host.seat().await;
    let same_seat = seat.session.is_some()
        && seat.session == before.session
        && seat.generation == before.generation;
    let reply = work.replace(WORK, DONE);
    let stored = match (&seat.session, sent.admitted) {
        (Some(session), true) => {
            host.stored_within(session, &reply, Duration::from_secs(30))
                .await
        }
        _ => false,
    };
    let materialized = live(host, &seat).await;
    let line = format!(
        "{row} | the explicit release answered: {} | the same release made again: {} | \
         admitted after the explicit release: {} | served on session {} generation {} on its \
         seat={same_seat} materialized={materialized} | model requests holding the work={}, \
         with work A={} | reply stored on that session={stored}",
        release_shown(first),
        release_shown(again),
        sent.answer,
        shown(seat.session.as_ref()),
        shown(seat.generation.as_ref()),
        sent.requests,
        sent.with_a
    );
    ServedAfterTheRelease {
        line,
        released: first
            .as_ref()
            .is_ok_and(|released| released.release == Word::Released),
        again_nothing: again
            .as_ref()
            .is_ok_and(|released| released.release == Word::NothingToRelease),
        admitted: sent.admitted,
        same_seat,
        requests: sent.requests,
        with_a: sent.with_a,
        stored,
    }
}

/// What the second half asserts: the release answered that it released the
/// member, the same release made again had nothing to release, and the work
/// sent after it was admitted and done once on the survivor's own session
/// and generation, with work A in its request.
fn assert_served_after_the_release(served: &ServedAfterTheRelease) {
    assert!(
        served.released,
        "the explicit release of the survivor answers that it released it"
    );
    assert!(
        served.again_nothing,
        "the same release made again has nothing to release"
    );
    assert!(
        served.admitted,
        "work sent after the explicit release is admitted"
    );
    assert!(
        served.same_seat,
        "the survivor serves on the session and generation it had"
    );
    assert_eq!(served.requests, 1, "one model request holds the work");
    assert!(served.with_a, "that request holds work A");
    assert!(served.stored, "the survivor's session stored the reply");
}

/// The pair, with the release after the start: no host released the
/// survivor before the host ended as `end` says. After the start a send to
/// the survivor is refused as a member whose operation owner ended and the
/// model is asked nothing; the host's ordinary release of the survivor then
/// answers that it released it, although the survivor holds nothing live in
/// the new process, and the same release made again has nothing to release;
/// work sent after that is admitted and done once on the survivor's own
/// session.
async fn release_after_the_start_row(row: &str, end: End) {
    const WORK_R: &str = "QUAL-WORK-R1";
    const WORK_S: &str = "QUAL-WORK-S1";
    let mut host = Host::between().await;
    let before = host.seat().await;
    let mob = host.mob.clone();
    let after = end_and_next_start(&mut host, end, &mob, &before).await;
    let refused = send_read(&host, WORK_R).await;
    let since = host.requests.lock().expect("the requests lock").len() - after.requests_at_the_end;
    println!("{}", refused_line(row, &after, &refused, since));
    let first = host.release_answering(SURVIVOR, None).await;
    let again = host.release_answering(SURVIVOR, None).await;
    let served = served_after_the_release(&host, row, &before, &first, &again, WORK_S).await;
    println!("{}", served.line);
    host.finish().await;
    assert_refused_after_the_start(&after, &refused);
    assert_served_after_the_release(&served);
}

/// The pair after a graceful end of the host: refused after the start,
/// before an explicit release; admitted after the explicit release.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_graceful_end_the_release_after_the_start_lifts_the_refusal() {
    release_after_the_start_row("RELEASE AFTER THE START, GRACEFUL END", End::Graceful).await;
}

/// The same pair after a forced end of the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_forced_end_the_release_after_the_start_lifts_the_refusal() {
    release_after_the_start_row("RELEASE AFTER THE START, FORCED END", End::Forced).await;
}

/// A release made before the end of the host is in force after it: the
/// host releases the survivor, the same release made again has nothing to
/// release, and the host is ended as `end` says and started again with no
/// delivery to the survivor in between. Work sent after the start is
/// admitted and done once on the survivor's own session, with no other
/// release.
async fn release_before_the_end_row(row: &str, end: End) {
    const WORK_S: &str = "QUAL-WORK-S1";
    let mut host = Host::between().await;
    let before = host.seat().await;
    let mob = host.mob.clone();
    let first = host.release_answering(SURVIVOR, None).await;
    let again = host.release_answering(SURVIVOR, None).await;
    let after = end_and_next_start(&mut host, end, &mob, &before).await;
    println!("{row} | {}", after.shown());
    let served = served_after_the_release(&host, row, &before, &first, &again, WORK_S).await;
    println!("{}", served.line);
    host.finish().await;
    assert!(after.stopped_both, "the end stopped the survivor's mob");
    assert!(
        after.hosted && after.same_seat,
        "the mob stands after the start with the survivor on its seat"
    );
    assert_served_after_the_release(&served);
}

/// A release made before a graceful end of the host is in force after the
/// next start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_made_before_a_graceful_end_is_in_force_after_the_next_start() {
    release_before_the_end_row("RELEASE BEFORE THE END, GRACEFUL END", End::Graceful).await;
}

/// The same over a forced end of the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_made_before_a_forced_end_is_in_force_after_the_next_start() {
    release_before_the_end_row("RELEASE BEFORE THE END, FORCED END", End::Forced).await;
}

/// The respawn verb on the survivor: it answers, and a new member life on a
/// new session does work C once, without work A in its request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_respawn_verb_on_a_survivor_whose_seating_member_is_retired() {
    let host = Host::between().await;
    let before = host.seat().await;

    let survivor = AgentIdentity::from(SURVIVOR);
    let respawning = host.state().mob_respawn(&host.mob, survivor, None);
    let answer = answer_of(respawning).await;

    let read = host.read("SURVIVOR RESPAWN", &answer, &before).await;
    host.finish().await;
    assert_eq!(answer, "ok", "the respawn answers");
    assert!(!read.same_session, "the respawn seats a new session");
    assert!(!read.same_generation, "the respawn seats a new generation");
    assert!(read.admitted, "work C is admitted after the respawn");
    assert_eq!(read.with_c, 1, "one model request holds work C");
    assert!(!read.with_a, "the new life's request holds no work A");
    assert_eq!(read.with_b, 0, "no model request holds the refused work B");
}

/// A plain retire of the survivor: it answers, the survivor is gone and work
/// C is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_retire_of_a_survivor_whose_seating_member_is_retired() {
    let host = Host::between().await;
    let before = host.seat().await;

    let survivor = AgentIdentity::from(SURVIVOR);
    let retiring = host.state().mob_retire(&host.mob, survivor);
    let answer = answer_of(retiring).await;

    let read = host.read("SURVIVOR RETIRE", &answer, &before).await;
    host.finish().await;
    assert_eq!(answer, "ok", "the retire answers");
    assert!(!read.seated, "the survivor is gone after its retire");
    assert!(!read.admitted, "work C is refused after the retire");
    assert_eq!(read.with_c, 0, "no model request holds work C");
}

/// The two forms in which a schedule names a mob member as its target.
enum Scheduled {
    /// A mob target: the member of a mob, with a send action.
    Member(MobTargetBinding),
    /// An identity target: the `mob_member:` identity of the member, with a
    /// prompt action.
    Identity(IdentityTargetBinding),
}

impl Scheduled {
    /// A schedule target that sends `work` to the survivor of `host`.
    fn to_survivor(host: &Host, identity_form: bool, work: &str) -> Self {
        let content = ContentInput::Text(work.to_string());
        if identity_form {
            let member = meerkat_core::MobMemberBinding {
                mob_id: host.mob.to_string(),
                role: ROLE.to_string(),
                member: SURVIVOR.to_string(),
            };
            Self::Identity(IdentityTargetBinding::resumable(
                meerkat::surface::mob_member_schedule_identity(&member),
                ScheduledSessionAction::Prompt {
                    prompt: content,
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            ))
        } else {
            Self::Member(MobTargetBinding::Member {
                mob_id: host.mob.to_string(),
                member_id: SURVIVOR.to_string(),
                action: ScheduledMobAction::Send {
                    content,
                    render_metadata: None,
                },
            })
        }
    }

    /// The target as a schedule stores it.
    fn target(&self) -> TargetBinding {
        match self {
            Self::Member(binding) => TargetBinding::Mob(Box::new(binding.clone())),
            Self::Identity(binding) => TargetBinding::Identity(Box::new(binding.clone())),
        }
    }

    /// The first occurrence of an interval schedule with this target, in its
    /// first attempt.
    fn occurrence(&self) -> Occurrence {
        let target = self.target();
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("survivor-schedule".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target,
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::Skip,
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("the schedule is valid");
        let mut occurrence =
            Occurrence::planned_from_schedule(&schedule, OccurrenceOrdinal(0), chrono::Utc::now())
                .expect("the occurrence is planned");
        occurrence.attempt_count = 1;
        occurrence
    }

    /// The first delivery of `occurrence`: what the schedule driver calls
    /// for a claimed occurrence.
    async fn deliver(
        &self,
        schedules: &MobMcpScheduleHost,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> DeliveryDispatch {
        let dispatching = async {
            match self {
                Self::Member(binding) => {
                    schedules
                        .deliver_mob_target(occurrence, identity, binding)
                        .await
                }
                Self::Identity(binding) => schedules
                    .deliver_identity_target(occurrence, identity, binding)
                    .await
                    .map(|dispatch| dispatch.expect("the mob host owns the identity")),
            }
        };
        tokio::time::timeout(bound(), dispatching)
            .await
            .expect("the delivery answers within the bound")
            .expect("the delivery dispatches")
    }

    /// The redelivery of `occurrence` after a reclaim whose earlier attempt
    /// recorded its dispatch: what the schedule driver calls then.
    async fn redeliver(
        &self,
        schedules: &MobMcpScheduleHost,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
    ) -> ExistingDeliveryAnswer {
        let existing = ExistingDelivery::Admitted;
        let dispatching = async {
            match self {
                Self::Member(binding) => {
                    schedules
                        .deliver_existing_mob_target(occurrence, identity, binding, existing)
                        .await
                }
                Self::Identity(binding) => schedules
                    .deliver_existing_identity_target(occurrence, identity, binding, existing)
                    .await
                    .map(|answer| answer.expect("the mob host owns the identity")),
            }
        };
        tokio::time::timeout(bound(), dispatching)
            .await
            .expect("the redelivery answers within the bound")
            .expect("the redelivery dispatches")
    }
}

/// What one scheduled delivery answered.
struct Delivered {
    /// The admission outcome its dispatch names.
    admission: Option<meerkat_schedule::RuntimeDeliveryOutcome>,
    /// What its completion resolved to.
    completion: Result<DeliveryTerminal, ScheduleDomainError>,
}

impl Delivered {
    /// Wait for the completion of `dispatch`.
    async fn of(dispatch: DeliveryDispatch) -> Self {
        let admission = dispatch.receipt.runtime_outcome;
        let completion = tokio::time::timeout(bound(), dispatch.completion)
            .await
            .expect("the delivery's completion answers within the bound");
        Self {
            admission,
            completion,
        }
    }

    /// Of a redelivery, which answers a dispatch for an occurrence whose
    /// earlier attempt recorded its dispatch.
    async fn of_redelivery(answer: ExistingDeliveryAnswer) -> Self {
        match answer {
            ExistingDeliveryAnswer::Dispatch(dispatch) => Self::of(dispatch).await,
            other => panic!("the redelivery answers a dispatch: {other:?}"),
        }
    }

    /// The member send was refused for the retired operation owner: the
    /// delivery is deferred for repair, so the occurrence has no terminal
    /// and stays reclaimable.
    fn deferred(&self) -> bool {
        matches!(
            &self.completion,
            Err(ScheduleDomainError::DeliveryRepairDeferred { detail }) if detail.contains(REFUSAL)
        )
    }

    /// The delivery completed.
    fn completed(&self) -> bool {
        matches!(&self.completion, Ok(terminal) if terminal.phase == OccurrencePhase::Completed)
    }

    fn label(&self) -> String {
        let completion = if self.deferred() {
            "deferred for repair (operation owner is retired)".to_string()
        } else if self.completed() {
            "completed".to_string()
        } else {
            format!("{:?}", self.completion)
        };
        format!("dispatch {:?}, {completion}", self.admission)
    }
}

/// A scheduled send to a survivor whose seating member is retired: the
/// occurrence that is due in the window, its redelivery there, the host's
/// release, its redelivery after the release, and the next occurrence.
///
/// The row enters `MobMcpScheduleHost` over the host's own state: the
/// delivery the schedule driver calls for a claimed occurrence, and the one
/// it calls for a reclaimed occurrence whose earlier attempt recorded its
/// dispatch. The schedule store and the driver's claim loop are not part of
/// the row, so nothing reclaims by itself here.
async fn scheduled_row(row: &str, identity_form: bool) {
    use meerkat_schedule::RuntimeDeliveryOutcome::{AdmissionAccepted, AdmissionDeduplicated};
    const FIRST: &str = "QUAL-WORK-S1";
    const NEXT: &str = "QUAL-WORK-S2";
    let host = Host::between().await;
    let schedules = MobMcpScheduleHost::new(Arc::clone(host.state()));

    // An occurrence is due while the survivor's dispatches are refused, and
    // is reclaimed once more in that window.
    let first = Scheduled::to_survivor(&host, identity_form, FIRST);
    let occurrence = first.occurrence();
    let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let dispatch = first.deliver(&schedules, &occurrence, &identity).await;
    let due = Delivered::of(dispatch).await;
    let again = first.redeliver(&schedules, &occurrence, &identity).await;
    let again = Delivered::of_redelivery(again).await;
    let asked_in_window = host.requests_holding(FIRST).len();

    // The host releases the survivor. The release replays nothing.
    host.release(SURVIVOR).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let asked_after_release = host.requests_holding(FIRST).len();

    // The same occurrence is reclaimed after the release, twice.
    let late = first.redeliver(&schedules, &occurrence, &identity).await;
    let late = Delivered::of_redelivery(late).await;
    host.await_request(FIRST, Duration::from_secs(30)).await;
    let asked_late = host.requests_holding(FIRST).len();
    let replay = first.redeliver(&schedules, &occurrence, &identity).await;
    let replay = Delivered::of_redelivery(replay).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let asked_in_the_end = host.requests_holding(FIRST).len();
    println!(
        "{row} | the occurrence due in the window: {} | its redelivery in the window: {} | \
         model requests in the window={asked_in_window} | after the release, before a \
         redelivery={asked_after_release} | its redelivery after the release: {} (model \
         requests={asked_late}) | once more: {} (model requests={asked_in_the_end})",
        due.label(),
        again.label(),
        late.label(),
        replay.label()
    );

    // The next occurrence, after the release.
    let next = Scheduled::to_survivor(&host, identity_form, NEXT);
    let occurrence = next.occurrence();
    let identity = ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let dispatch = next.deliver(&schedules, &occurrence, &identity).await;
    let following = Delivered::of(dispatch).await;
    host.await_request(NEXT, Duration::from_secs(30)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let next_requests = host.requests_holding(NEXT);
    let with_a = next_requests.iter().any(|request| request.contains(WORK_A));
    let with_first = next_requests.iter().any(|request| request.contains(FIRST));
    println!(
        "{row} | the next occurrence: {} | model requests={}, with A={with_a}, with the first \
         occurrence={with_first}",
        following.label(),
        next_requests.len()
    );
    host.finish().await;

    assert_eq!(due.admission, Some(AdmissionAccepted));
    assert!(
        due.deferred(),
        "the occurrence due in the window is deferred, not ended: {:?}",
        due.completion
    );
    assert_eq!(again.admission, Some(AdmissionDeduplicated));
    assert!(
        again.deferred(),
        "its redelivery in the window is deferred again: {:?}",
        again.completion
    );
    assert_eq!(
        asked_in_window, 0,
        "the model is asked nothing in the window"
    );
    assert_eq!(asked_after_release, 0, "the release replays nothing");
    assert_eq!(late.admission, Some(AdmissionDeduplicated));
    assert!(
        late.completed(),
        "its redelivery after the release is delivered: {:?}",
        late.completion
    );
    assert_eq!(asked_late, 1, "the model is asked once for it");
    assert_eq!(replay.admission, Some(AdmissionDeduplicated));
    assert!(
        replay.completed(),
        "one more redelivery answers the recorded end: {:?}",
        replay.completion
    );
    assert_eq!(asked_in_the_end, 1, "and it is never delivered twice");
    assert_eq!(following.admission, Some(AdmissionAccepted));
    assert!(
        following.completed(),
        "the next occurrence is delivered: {:?}",
        following.completion
    );
    assert_eq!(next_requests.len(), 1, "the model is asked once for it");
    assert!(with_a, "with the survivor's earlier work in the request");
    assert!(with_first, "and the first occurrence in the request");
}

/// A schedule whose target is the survivor as a member of its mob: the
/// occurrence due while the survivor's dispatches are refused is deferred,
/// not ended; a reclaim after the host's release delivers it, late and
/// once; the next occurrence is delivered as usual.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_send_to_a_survivor_whose_seating_member_is_retired() {
    scheduled_row("SCHEDULED SEND", false).await;
}

/// The same for a schedule whose target is the survivor's `mob_member:`
/// identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scheduled_identity_prompt_to_a_survivor_whose_seating_member_is_retired() {
    scheduled_row("SCHEDULED IDENTITY", true).await;
}

/// What the session host of the driver rows answers.
const NO_SESSION_TARGETS: &str = "this host serves no session target";

/// A session host that serves no session target: the schedules of the driver
/// rows name a mob member only.
struct NoSessionTargets;

#[async_trait::async_trait]
impl SurfaceScheduleSessionHost for NoSessionTargets {
    async fn probe_session_target(
        &self,
        _binding: &SessionTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Missing {
            detail: Some(NO_SESSION_TARGETS.to_string()),
        })
    }

    async fn materialize_session(
        &self,
        _occurrence: &Occurrence,
        _create: &SessionMaterializationSpec,
    ) -> Result<SessionId, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(
            NO_SESSION_TARGETS.to_string(),
        ))
    }

    async fn deliver_prompt(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledPromptDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(
            NO_SESSION_TARGETS.to_string(),
        ))
    }

    async fn deliver_event(
        &self,
        _session_id: &SessionId,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _dispatch: ScheduledEventDispatch,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Err(ScheduleDomainError::InvalidSchedule(
            NO_SESSION_TARGETS.to_string(),
        ))
    }
}

/// The schedule host of the driver rows. It is the composition the product's
/// `meerkat::surface::spawn_schedule_host` makes: a `ScheduleDriver` over the
/// schedule service and its store, with one `SharedScheduleTargetAdapter` as
/// its probe and its delivery (here over [`NoSessionTargets`] and the mob
/// host of the row's state), and 32 claims a tick. Two things differ: the
/// claim lease is the row's, where the product's is 60 s, and the row makes
/// the ticks, where the product's loop ticks every 250 ms (up to 30 s apart
/// while its ticks make no progress).
struct Driven {
    service: ScheduleService,
    driver: ScheduleDriver,
}

impl Driven {
    fn over(store: Arc<dyn ScheduleStore>, state: &Arc<MobMcpState>, lease: Duration) -> Self {
        let service = ScheduleService::new(store);
        let mobs = Arc::new(MobMcpScheduleHost::new(Arc::clone(state)));
        let adapter = Arc::new(SharedScheduleTargetAdapter::new(
            service.clone(),
            Arc::new(NoSessionTargets),
            mobs,
        ));
        let driver = ScheduleDriver::new(
            service.clone(),
            service.store(),
            adapter.clone(),
            adapter,
            "survivor-rows",
            ScheduleDriverConfig {
                claim_limit: 32,
                lease_duration: chrono::Duration::from_std(lease).expect("the lease fits"),
            },
        );
        Self { service, driver }
    }

    /// A schedule with one occurrence, due in 300 ms, that sends `work` to
    /// the survivor of `host`, with `window` as its misfire window.
    async fn once_to_survivor(&self, host: &Host, work: &str, window: Duration) -> Schedule {
        let due_at_utc = chrono::Utc::now() + chrono::Duration::milliseconds(300);
        let creating = self.service.create(CreateScheduleRequest {
            name: Some("survivor-driven-schedule".to_string()),
            description: None,
            trigger: TriggerSpec::Once { due_at_utc },
            target: Scheduled::to_survivor(host, false, work).target(),
            misfire_policy: MisfirePolicy::CatchUpWithin {
                window_seconds: window.as_secs(),
            },
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::Skip,
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        });
        creating.await.expect("the schedule is created")
    }

    /// The schedule's one occurrence, once the driver planned it.
    async fn occurrence(&self, schedule: &Schedule) -> Option<Occurrence> {
        let listing = self.service.list_occurrences(&schedule.schedule_id);
        let listed = listing.await.expect("the occurrences are listed");
        listed.into_iter().next()
    }

    /// Tick every 50 ms until `done` holds for the schedule's occurrence, or
    /// for `span`.
    async fn tick(
        &self,
        schedule: &Schedule,
        span: Duration,
        done: impl Fn(&Occurrence) -> bool,
    ) -> Option<Occurrence> {
        let deadline = std::time::Instant::now() + span;
        loop {
            self.driver.tick_once().await.expect("the tick answers");
            let occurrence = self.occurrence(schedule).await;
            if occurrence.as_ref().is_some_and(&done) || std::time::Instant::now() >= deadline {
                return occurrence;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// The occurrence has a terminal.
fn ended(occurrence: &Occurrence) -> bool {
    matches!(
        occurrence.phase,
        OccurrencePhase::Completed
            | OccurrencePhase::Skipped
            | OccurrencePhase::Misfired
            | OccurrencePhase::Superseded
            | OccurrencePhase::DeliveryFailed
    )
}

/// What a driver row prints of an occurrence.
fn read_of(occurrence: Option<&Occurrence>) -> String {
    occurrence.map_or_else(
        || "not planned".to_string(),
        |occurrence| {
            format!(
                "phase={:?} attempts={} failure={:?} detail={:?} last receipt={:?}",
                occurrence.phase,
                occurrence.attempt_count,
                occurrence.failure_class,
                occurrence.failure_detail,
                occurrence
                    .last_receipt
                    .as_ref()
                    .map(|receipt| format!("{:?}", receipt.stage)),
            )
        },
    )
}

/// The milliseconds since `occurrence` was due.
fn late_ms(occurrence: Option<&Occurrence>) -> i64 {
    occurrence.map_or(0, |occurrence| {
        (chrono::Utc::now() - occurrence.due_at_utc).num_milliseconds()
    })
}

/// The schedule driver over a schedule store: an occurrence that falls due
/// while the survivor's dispatches are refused is attempted again each time
/// its claim's lease has lapsed, and the model is asked nothing. After the
/// host's release, inside the occurrence's misfire window, the driver's next
/// attempt delivers it, once, and further ticks deliver nothing more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_drivers_reclaim_after_the_release_delivers_the_occurrence() {
    const WORK_T: &str = "QUAL-WORK-T1";
    let lease = Duration::from_secs(1);
    let window = Duration::from_mins(1);
    let host = Host::between().await;
    let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
    let driven = Driven::over(store, host.state(), lease);
    let schedule = driven.once_to_survivor(&host, WORK_T, window).await;
    println!("DRIVER RECLAIM | settings: claim lease={lease:?} misfire window={window:?}");

    let in_window = driven
        .tick(&schedule, Duration::from_secs(3), |_| false)
        .await;
    let asked_in_window = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER RECLAIM | after 3 s of ticks in the window: {} | model requests={asked_in_window}",
        read_of(in_window.as_ref())
    );

    host.release(SURVIVOR).await;
    let reclaimed = driven.tick(&schedule, Duration::from_secs(30), ended).await;
    host.await_request(WORK_T, Duration::from_secs(5)).await;
    let late = late_ms(reclaimed.as_ref());
    let asked_reclaimed = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER RECLAIM | after the release: {} | model requests={asked_reclaimed} | ms after \
         due={late}",
        read_of(reclaimed.as_ref())
    );

    let after = driven
        .tick(&schedule, Duration::from_secs(2), |_| false)
        .await;
    let asked_after = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER RECLAIM | after 2 s more of ticks: {} | model requests={asked_after}",
        read_of(after.as_ref())
    );
    host.finish().await;

    let in_window = in_window.expect("the occurrence is planned");
    assert!(
        !ended(&in_window),
        "the refused occurrence has no terminal in the window: {:?}",
        in_window.phase
    );
    assert!(
        in_window.attempt_count >= 2,
        "the driver claims it again when an attempt's lease has lapsed: {} attempts",
        in_window.attempt_count
    );
    assert_eq!(
        asked_in_window, 0,
        "the model is asked nothing in the window"
    );
    let reclaimed = reclaimed.expect("the occurrence is planned");
    assert_eq!(
        reclaimed.phase,
        OccurrencePhase::Completed,
        "the attempt after the release delivers it"
    );
    assert!(
        reclaimed.attempt_count > in_window.attempt_count,
        "by a further attempt"
    );
    assert_eq!(asked_reclaimed, 1, "the model is asked once for it");
    assert!(
        late < i64::try_from(window.as_millis()).expect("the window fits"),
        "inside its misfire window: {late} ms after it was due"
    );
    let after = after.expect("the occurrence is planned");
    assert_eq!(after.phase, OccurrencePhase::Completed);
    assert_eq!(
        after.attempt_count, reclaimed.attempt_count,
        "no further attempt"
    );
    assert_eq!(asked_after, 1, "and it is never delivered twice");
}

/// The same with a misfire window that closes before the host's release: the
/// occurrence is claimed five times in all, and then ends `delivery_failed`
/// with the failure class `lease_lost`. The model is asked nothing, and a
/// release after that delivers nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_occurrence_whose_reclaims_run_out_before_the_release() {
    const WORK_T: &str = "QUAL-WORK-T2";
    let lease = Duration::from_secs(1);
    let window = Duration::from_secs(1);
    let host = Host::between().await;
    let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
    let driven = Driven::over(store, host.state(), lease);
    let schedule = driven.once_to_survivor(&host, WORK_T, window).await;
    println!("DRIVER EXHAUSTED | settings: claim lease={lease:?} misfire window={window:?}");

    let exhausted = driven.tick(&schedule, Duration::from_secs(90), ended).await;
    let late = late_ms(exhausted.as_ref());
    let asked_exhausted = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER EXHAUSTED | ticks until a terminal, no release: {} | model \
         requests={asked_exhausted} | ms after due={late}",
        read_of(exhausted.as_ref())
    );

    host.release(SURVIVOR).await;
    let after = driven
        .tick(&schedule, Duration::from_secs(3), |_| false)
        .await;
    let asked_after = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER EXHAUSTED | after the release and 3 s more of ticks: {} | model \
         requests={asked_after}",
        read_of(after.as_ref())
    );
    host.finish().await;

    let exhausted = exhausted.expect("the occurrence is planned");
    assert_eq!(exhausted.phase, OccurrencePhase::DeliveryFailed);
    assert_eq!(
        exhausted.attempt_count,
        meerkat_schedule::ADMITTED_RECLAIM_ATTEMPT_CAP,
        "after the attempts an occurrence with a recorded dispatch has past its deadline"
    );
    assert_eq!(
        exhausted.failure_class,
        Some(OccurrenceFailureClass::LeaseLost)
    );
    assert_eq!(
        exhausted.failure_detail.as_deref(),
        Some(
            "admitted delivery lost its executor 5 times; the input's outcome was never \
             observed"
        )
    );
    assert_eq!(asked_exhausted, 0, "the model was asked nothing");
    let after = after.expect("the occurrence is planned");
    assert_eq!(
        after.phase,
        OccurrencePhase::DeliveryFailed,
        "the release changes nothing of the ended occurrence"
    );
    assert_eq!(after.attempt_count, exhausted.attempt_count);
    assert_eq!(asked_after, 0, "and nothing is delivered after it");
}

/// A restart of the host between the refusal and the reclaim, with the
/// schedule store kept. The host stops right after the first attempt was
/// refused and deferred, giving its firing lease up as a clean stop does.
/// The restart does not end the refusal (the restart row): the started
/// host's attempts are still refused until the host releases the survivor
/// by name, and the reclaim after that release delivers the occurrence,
/// once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_restart_between_a_scheduled_sends_refusal_and_its_reclaim() {
    const WORK_T: &str = "QUAL-WORK-T3";
    let lease = Duration::from_secs(1);
    let window = Duration::from_mins(1);
    let mut host = Host::between().await;
    let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
    let driven = Driven::over(Arc::clone(&store), host.state(), lease);
    let schedule = driven.once_to_survivor(&host, WORK_T, window).await;
    println!("DRIVER RESTART | settings: claim lease={lease:?} misfire window={window:?}");

    // The first attempt: its dispatch is recorded, and the member's refusal
    // defers it at once (a first attempt waits for no repair deadline).
    let dispatched = |occurrence: &Occurrence| {
        occurrence
            .last_receipt
            .as_ref()
            .is_some_and(|receipt| receipt.stage == DeliveryReceiptStage::DispatchAccepted)
    };
    let before = driven
        .tick(&schedule, Duration::from_secs(30), dispatched)
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let asked_before = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER RESTART | before the restart: {} | model requests={asked_before}",
        read_of(before.as_ref())
    );

    // The host stops cleanly and starts again. No release is made.
    driven
        .driver
        .release_executor_lease()
        .await
        .expect("the stopping host gives its firing lease up");
    drop(driven);
    let relaunch = script(Arc::clone(&host.requests));
    host.fixture
        .restart_cold_with(relaunch, |state, _| state)
        .await;
    let driven = Driven::over(store, host.state(), lease);

    let mut released = false;
    let mut reclaimed = driven.tick(&schedule, Duration::from_secs(15), ended).await;
    if !reclaimed.as_ref().is_some_and(ended) {
        host.release(SURVIVOR).await;
        released = true;
        reclaimed = driven.tick(&schedule, Duration::from_secs(30), ended).await;
    }
    host.await_request(WORK_T, Duration::from_secs(5)).await;
    let late = late_ms(reclaimed.as_ref());
    let holding = host.requests_holding(WORK_T);
    let with_a = holding.iter().any(|request| request.contains(WORK_A));
    println!(
        "DRIVER RESTART | after the restart: {} | a release was needed={released} | model \
         requests={}, with A={with_a} | ms after due={late}",
        read_of(reclaimed.as_ref()),
        holding.len()
    );

    let after = driven
        .tick(&schedule, Duration::from_secs(2), |_| false)
        .await;
    let asked_after = host.requests_holding(WORK_T).len();
    println!(
        "DRIVER RESTART | after 2 s more of ticks: {} | model requests={asked_after}",
        read_of(after.as_ref())
    );
    host.finish().await;

    let before = before.expect("the occurrence is planned");
    assert_eq!(
        before.attempt_count, 1,
        "the host stops after the first attempt"
    );
    assert!(
        !ended(&before),
        "which left the occurrence without a terminal"
    );
    assert_eq!(asked_before, 0, "and the model asked nothing");
    let reclaimed = reclaimed.expect("the occurrence is planned");
    assert_eq!(
        reclaimed.phase,
        OccurrencePhase::Completed,
        "the started host's reclaim delivers it"
    );
    assert!(
        released,
        "after the restart the send is still refused: the reclaim delivers only after the \
         host's release of the survivor"
    );
    assert!(reclaimed.attempt_count >= 2, "by a further attempt");
    assert_eq!(holding.len(), 1, "the model is asked once for it");
    assert!(with_a, "with the survivor's earlier work in the request");
    assert!(
        late < i64::try_from(window.as_millis()).expect("the window fits"),
        "inside its misfire window: {late} ms after it was due"
    );
    let after = after.expect("the occurrence is planned");
    assert_eq!(after.phase, OccurrencePhase::Completed);
    assert_eq!(
        after.attempt_count, reclaimed.attempt_count,
        "no further attempt"
    );
    assert_eq!(asked_after, 1, "and it is never delivered twice");
}

/// Work the seating member does after the stop and the resume.
const WORK_R: &str = "QUAL-WORK-R";
/// The model's reply to work R.
const DONE_R: &str = "QUAL-DONE-R";
/// Work sent to the survivor after the stop and the resume.
const WORK_S: &str = "QUAL-WORK-S";
/// The model's reply to work S.
const DONE_S: &str = "QUAL-DONE-S";

/// The seating member seats the survivor under its own session and both
/// work. The mob is then stopped and resumed in one process: the seating
/// member stays seated on its session, and the resume ends that session's
/// registration and makes it again. The row sends the seating member work R
/// and the survivor work S after the resume and reads how each was
/// answered, and which members report to the seating member.
async fn stop_and_resume_row(row: &str, fixture: CouncilFixture, requests: Requests) {
    let host = Host::open(fixture, requests).await;
    host.seat_under(SURVIVOR, SEATING).await;
    host.done(SURVIVOR, WORK_A, DONE_A).await;
    let before = host.seat().await;
    let seating_before = host.session_of(SEATING).await;

    let stopped = answer_of(host.state().mob_stop(&host.mob)).await;
    let resumed = answer_of(host.state().mob_resume(&host.mob)).await;

    let seating_after = host.session_of(SEATING).await;
    let seating_sent = host.send(SEATING, WORK_R).await;
    host.await_request(WORK_R, seating_sent.wait()).await;
    let seating_stored = host
        .stored_within(&seating_after, DONE_R, seating_sent.wait())
        .await;

    let sent = host.send(SURVIVOR, WORK_S).await;
    host.await_request(WORK_S, sent.wait()).await;
    let after = host.seat().await;
    let stored = match after.session.as_ref() {
        Some(session) => host.stored_within(session, DONE_S, sent.wait()).await,
        None => false,
    };
    let with_s = host.requests_holding(WORK_S);
    let with_a = with_s.iter().any(|request| request.contains(WORK_A));
    let reporting = host.reporting_to(SEATING).await;

    println!(
        "STOP AND RESUME ROW {row} | stop: {stopped} | resume: {resumed} | seating member on its session: {} | work R to the seating member: {} | its reply stored: {seating_stored} | work S to the survivor: {} | requests with S: {} | with A in them: {with_a} | its reply stored: {stored} | survivor on its session: {} | reporting to the seating member: {:?}",
        seating_before == seating_after,
        seating_sent.label(),
        sent.label(),
        with_s.len(),
        before.session.is_some() && before.session == after.session,
        reporting,
    );

    assert_eq!(stopped, "ok", "the stop of the mob answers");
    assert_eq!(resumed, "ok", "the resume of the mob answers");
    assert_eq!(
        seating_before, seating_after,
        "the seating member stays seated on its session across the stop and the resume"
    );
    assert!(
        matches!(seating_sent, Sent::Admitted) && seating_stored,
        "the seating member works after the resume"
    );
    assert!(
        matches!(sent, Sent::Admitted),
        "the survivor's seating member is still seated, so a send to the survivor after the resume is admitted: work S was {}",
        sent.label()
    );
    assert_eq!(with_s.len(), 1, "the model is asked once for work S");
    assert!(with_a, "with the survivor's earlier work in the request");
    assert!(stored, "and the survivor's session stores the reply");
    assert!(
        before.session.is_some() && before.session == after.session,
        "the survivor stays on its session"
    );
    assert_eq!(
        reporting,
        vec![(host.mob.clone(), AgentIdentity::from(SURVIVOR))],
        "the survivor's work reports to its seating member again"
    );
    host.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_survivor_is_served_after_a_stop_and_a_resume_of_its_mob() {
    let requests = Requests::default();
    let fixture = CouncilFixture::new(script(Arc::clone(&requests)));
    stop_and_resume_row("own runtime", fixture, requests).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_survivor_is_served_after_a_stop_and_a_resume_on_the_runtime_backed_composition() {
    let requests = Requests::default();
    let fixture = CouncilFixture::new_runtime_backed(script(Arc::clone(&requests)));
    stop_and_resume_row("runtime backed", fixture, requests).await;
}
