#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::uninlined_format_args
)]

//! A mob Meta hosts answers where it stands: `idle` for a populated, quiet
//! mob, `busy` while a member's turn is held, and `unknown` with a named
//! cause when something could not be read.
//!
//! The standing reaches a caller of Meta in two ways. An agent with mob
//! scope over a mob asks its own `mob_list_members` for it
//! (`include_standing: true`), on the tool surface Meta composes over its
//! own session service layers. An operator asks `meta/mobs/standing`, which
//! hands on the mob set's bounded ask (`MobMcpState::mob_standing`, the
//! answer Core's `mob/standing` gives). The rows here read the standing by
//! the agent's tool and by that bounded ask, the read both ways render; the
//! method itself has its rows with the hosting family and on the stdio
//! gateway.
//!
//! The rows run in this process, each on a state directory of its own, with
//! members on a scripted model: no provider is called. Three compositions
//! are covered: the one an embedding host builds (`UnifiedRuntimeBuilder`
//! on persistent state, with a session hook), a bootstrap spec over the
//! stock persistent stores with an after-create hook, and a bootstrap spec
//! over a session service the row supplies. The shipped stdio gateway
//! composes by its own bootstrap; its row is the process row in
//! `gateway_mob_standing_process.rs`.

use std::collections::BTreeMap;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::FutureExt;
use meerkat::{AgentFactory, Config, FactoryAgentBuilder};
use meerkat_client::{LlmError, LlmEvent, LlmRequest};
use meerkat_contracts::{
    MobStandingResult, WireMobStanding, WireMobStandingComposed, WireMobStandingCounts,
    WireMobStandingReason, WireMobUnknownCause,
};
use meerkat_core::types::StopReason;
use meerkat_core::{
    AppendSystemContextRequest, AppendSystemContextResult, CommsRuntime, ContentInput,
    CreateSessionRequest, EventStream, HandlingMode, Message, RunResult, SessionControlError,
    SessionError, SessionHistoryPage, SessionHistoryQuery, SessionId, SessionQuery, SessionService,
    SessionServiceCommsExt, SessionServiceControlExt, SessionServiceHistoryExt, SessionSummary,
    SessionView, StartTurnRequest, StreamError,
};
use meerkat_meta::identity_first::contracts::RosterProvider;
use meerkat_meta::identity_first::{
    AgentAddressability, AgentIdentity, DurableAgentSpec, RosterContext, RosterError,
};
use meerkat_meta::mob_composition_manifest::persistent_mob_storage;
use meerkat_meta::{
    AfterCreateHook, ChildMobStorage, DiscoverySpec, MetaConfig, MobBootstrapOptions,
    MobBootstrapSpec, SessionHook, UnifiedRuntime, UnifiedRuntimeBuilder,
};
use meerkat_mob::{
    BoundedResultSpec, MobDefinition, MobHandle, MobId, MobSessionService, MobState, MobStorage,
    ProfileName, SpawnMemberSpec, WorkOrigin, WorkSpec,
};
use meerkat_mob_mcp::{MobMcpState, MobStandingView};
use serde_json::{Value, json};

#[path = "support/llm_usage.rs"]
mod llm_usage;

/// A configured agent of the profile without mob tools.
const WORKER: &str = "worker-a";
/// A configured agent of the profile whose members have the mob tools.
const PLANNER: &str = "planner-a";
/// The member the planner seats in the mob it creates.
const OWNED_WORKER: &str = "child-worker";
/// The marker of a turn in which the asking agent uses its own mob tools.
const OWN_TOOLS_TURN: &str = "USE-YOUR-OWN-MOB-TOOLS";
/// The marker of a turn the model holds open until the row opens the gate.
const HELD_TURN: &str = "HOLD-THIS-TURN-FOR-THE-STANDING-ROW";
/// The task a row gives `fork_off`. The forked member's own turn is the one
/// whose input holds it.
const FORKED_TASK: &str = "DO-THE-TASK-YOU-WERE-FORKED-FOR";
/// Bounds a failure only; a passing row never waits for it.
const SETTLE_BOUND: Duration = Duration::from_mins(3);

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

fn fresh_mob_id() -> String {
    format!(
        "gateway-mob-standing-{}-{}",
        std::process::id(),
        NEXT_MOB.fetch_add(1, Ordering::Relaxed)
    )
}

fn definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true

[profiles.planner]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.planner.tools]
comms = true
mob = true
"#
    ))
    .expect("parse the definition")
}

fn roster_spec(name: &str, profile: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(name).unwrap(),
        profile: ProfileName::from(profile),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }
}

/// The host's roster: one agent of each profile.
struct TwoAgents;

#[async_trait]
impl RosterProvider for TwoAgents {
    async fn roster(&self, _context: &RosterContext) -> Result<Vec<DurableAgentSpec>, RosterError> {
        Ok(vec![
            roster_spec(WORKER, "worker"),
            roster_spec(PLANNER, "planner"),
        ])
    }
}

/// A session hook that changes nothing: with it the composition's session
/// service carries the hook-bearing layer a host with a hook has.
struct QuietHook;

#[async_trait]
impl SessionHook for QuietHook {}

/// The gate of the turns the model holds: how many entered, and whether
/// they may end.
struct TurnGate {
    entered: tokio::sync::watch::Sender<usize>,
    open: tokio::sync::watch::Sender<bool>,
}

impl Default for TurnGate {
    fn default() -> Self {
        Self {
            entered: tokio::sync::watch::Sender::new(0),
            open: tokio::sync::watch::Sender::new(false),
        }
    }
}

impl TurnGate {
    async fn wait_entered(&self, count: usize) {
        let mut entered = self.entered.subscribe();
        entered
            .wait_for(|seen| *seen >= count)
            .await
            .expect("the gate lives as long as the row");
    }

    fn open(&self) {
        self.open.send_replace(true);
    }

    async fn pass(&self) {
        self.entered.send_modify(|seen| *seen += 1);
        let mut open = self.open.subscribe();
        let _ = open.wait_for(|open| *open).await;
    }
}

/// Opens the gate when the row unwinds, so a failed assertion ends the held
/// turn instead of leaving the teardown to wait for it.
struct OpenOnDrop(Arc<TurnGate>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// One queued tool call of [`RowModel`]: its id, the tool and its arguments.
type OwnToolsCall = (String, &'static str, Value);

/// The members' scripted model. On a request whose transcript holds
/// [`OWN_TOOLS_TURN`] it makes, once each and in order, the queued calls
/// whose id the transcript does not hold yet, and it records every tool
/// result a transcript holds. A request whose transcript holds
/// [`HELD_TURN`] waits at the gate before it answers. Every other request
/// answers at once, and so does a forked member's: its transcript is its
/// forker's committed one, which holds the forker's turn but not the call
/// that forked it, and the queued calls are the forker's to make.
#[derive(Clone, Default)]
struct RowModel {
    script: Arc<Mutex<Vec<OwnToolsCall>>>,
    tool_results: Arc<Mutex<BTreeMap<String, (bool, String)>>>,
    gate: Arc<TurnGate>,
}

impl RowModel {
    fn queue(&self, id: &str, tool: &'static str, args: Value) {
        self.script
            .lock()
            .unwrap()
            .push((id.to_string(), tool, args));
    }

    /// The recorded result of the call `id`: whether it was an error, and
    /// its text.
    fn result(&self, id: &str) -> (bool, String) {
        self.tool_results
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_else(|| panic!("the call {id} has a recorded result"))
    }
}

impl meerkat_client::LlmClient for RowModel {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let transcript = serde_json::to_string(&request.messages).unwrap_or_default();
        {
            let mut recorded = self.tool_results.lock().unwrap();
            for message in &request.messages {
                if let Message::ToolResults { results, .. } = message {
                    for result in results {
                        recorded.insert(
                            result.tool_use_id.clone(),
                            (result.is_error, result.text_content()),
                        );
                    }
                }
            }
        }
        // A forked member's request: one of its inputs holds the task it was
        // forked for. Its forker's transcript holds that task only in the
        // arguments of a call.
        let forked = request.messages.iter().any(|message| {
            matches!(message, Message::User(input)
                if serde_json::to_string(&input.content)
                    .is_ok_and(|content| content.contains(FORKED_TASK)))
        });
        let held = transcript.contains(HELD_TURN);
        let call = if transcript.contains(OWN_TOOLS_TURN) && !forked {
            self.script
                .lock()
                .unwrap()
                .iter()
                .find(|(id, _, _)| !transcript.contains(id.as_str()))
                .cloned()
        } else {
            None
        };
        let [usage, done] = llm_usage::usage_then_done(
            request,
            meerkat::Provider::OpenAI,
            if call.is_some() {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
        );
        let gate = Arc::clone(&self.gate);
        Box::pin(async_stream::stream! {
            if held {
                gate.pass().await;
            }
            match call {
                Some((id, name, args)) => {
                    yield Ok(LlmEvent::ToolCallComplete {
                        id,
                        name: name.to_string(),
                        args,
                        meta: None,
                    });
                }
                None => {
                    yield Ok(LlmEvent::TextDelta { delta: "ok".to_string(), meta: None });
                }
            }
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The runtime an embedding host builds on `state`, as the mob `mob_id`,
/// whose members run on `model`.
async fn launch(state: &Path, mob_id: &str, model: RowModel) -> UnifiedRuntime {
    Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(definition(mob_id))
            .persistent_state(state)
            .continuity_from_state_dir(state)
            .await
            .expect("open the state-dir identity substrate")
            .roster_provider(Arc::new(TwoAgents))
            .identity_runtime_instance_id("gateway-mob-standing")
            .session_hook(Arc::new(QuietHook))
            .comms(true)
            .default_llm_client(Arc::new(model))
            .build(),
    )
    .await
    .expect("build the UnifiedRuntime")
}

/// The mob set the runtime composes: the one its agents' mob tools act on,
/// which hosts the launch's own mob and every mob an agent creates.
fn mob_set(runtime: &UnifiedRuntime) -> Arc<MobMcpState> {
    runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("the runtime composes a mob set")
}

/// One standing, in the wire's typed words: the answer of the mob set's
/// bounded ask, and the `standing` member of a `mob_list_members` result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct Standing {
    standing: WireMobStanding,
    #[serde(default)]
    reason: Option<WireMobStandingReason>,
    #[serde(default)]
    causes: Vec<WireMobUnknownCause>,
    #[serde(default)]
    counts: Option<WireMobStandingCounts>,
}

impl From<MobStandingResult> for Standing {
    fn from(answered: MobStandingResult) -> Self {
        Self {
            standing: answered.standing,
            reason: answered.reason,
            causes: answered.causes,
            counts: answered.counts,
        }
    }
}

/// The idle close's four counts, all at zero.
fn zero_counts() -> WireMobStandingCounts {
    WireMobStandingCounts::new(0, 0, 0, 0)
}

impl Standing {
    /// Idle as the outcome words it: the word, no reason, no cause, and the
    /// idle close's four counts at zero.
    fn assert_idle(&self, when: &str) {
        assert_eq!(self.standing, WireMobStanding::Idle, "{when}: {self:?}");
        assert_eq!(self.reason, None, "{when}: {self:?}");
        assert!(
            self.causes.is_empty(),
            "{when}: idle names no cause: {self:?}"
        );
        assert_eq!(self.counts, Some(zero_counts()), "{when}: {self:?}");
    }

    /// Busy with a run counted, and no cause: busy is a reading, not a
    /// failure to read.
    fn assert_busy_with_a_run(&self, when: &str) {
        assert_eq!(self.standing, WireMobStanding::Busy, "{when}: {self:?}");
        assert!(
            self.causes.is_empty(),
            "{when}: busy names no cause: {self:?}"
        );
        assert!(
            self.counts.is_some_and(|counts| counts.runs > 0),
            "{when}: the held turn is a counted run: {self:?}"
        );
    }

    /// An unknown never goes out without its cause.
    fn assert_no_unknown_without_a_cause(&self, when: &str) {
        if self.standing == WireMobStanding::Unknown {
            assert!(
                !self.causes.is_empty(),
                "{when}: an unknown standing names its cause: {self:?}"
            );
        }
    }
}

/// The standing of `mob_id` through the runtime's mob set: its bounded ask
/// of the mob's actor.
async fn standing_of(runtime: &UnifiedRuntime, mob_id: &str) -> Standing {
    mob_set(runtime)
        .mob_standing(&MobId::from(mob_id))
        .await
        .unwrap_or_else(|error| panic!("the mob set answers the standing of {mob_id}: {error}"))
        .into()
}

/// [`standing_of`], asked until it says `idle`: what a launch, a spawn or
/// an ended turn left behind drains on the actor's own loop and reads
/// `busy` until then. An `unknown` on the way is a correct answer only with
/// its cause: one without a cause fails the row.
async fn idle_standing_of(runtime: &UnifiedRuntime, mob_id: &str, when: &str) -> Standing {
    standing_until_idle(when, || standing_of(runtime, mob_id)).await
}

/// `ask`, asked until `done` says so, within [`SETTLE_BOUND`]. Every answer
/// on the way is held to the rule that an unknown names its cause; `what`
/// words the failure.
async fn standing_until<F, Fut>(
    when: &str,
    what: &str,
    mut ask: F,
    done: impl Fn(&Standing) -> bool,
) -> Standing
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Standing>,
{
    let mut last = None;
    let waited = tokio::time::timeout(SETTLE_BOUND, async {
        loop {
            let answered = ask().await;
            answered.assert_no_unknown_without_a_cause(when);
            if done(&answered) {
                break answered;
            }
            if last.as_ref() != Some(&answered) {
                eprintln!("ROW {when}: on the way: {answered:?}");
            }
            last = Some(answered);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    match waited {
        Ok(answered) => answered,
        Err(elapsed) => panic!("{when}: the mob never {what} ({elapsed}); last answer: {last:?}"),
    }
}

/// [`standing_until`] the answer says `idle`.
async fn standing_until_idle<F, Fut>(when: &str, ask: F) -> Standing
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Standing>,
{
    standing_until(when, "stood idle", ask, |stood| {
        stood.standing == WireMobStanding::Idle
    })
    .await
}

/// What a row compares around a read that must change nothing: the mob's
/// lifecycle phase, its whole roster as the machine holds it, and the
/// cursor of its event log. Beside it the row holds the mob machine's state
/// watch, which fires on every applied input that changes the machine state
/// and on every roster mutation. A member's turn moves none of these (it is
/// the member's session that works), so they say that the read left the
/// roster, the lifecycle and the mob's events alone; that the read closed
/// nothing is said by the rows themselves, which read `idle` and not
/// `closed` on the next ask and have a turn admitted after it.
#[derive(Debug, PartialEq, Eq)]
struct MobFacts {
    phase: MobState,
    roster: String,
    cursor: u64,
}

async fn facts_of(handle: &MobHandle) -> MobFacts {
    MobFacts {
        phase: handle.status().await.expect("the mob's phase"),
        roster: format!("{:?}", handle.list_all_members().await),
        cursor: handle
            .events()
            .latest_cursor()
            .await
            .expect("the mob's event cursor"),
    }
}

/// One turn of `who` on `text`, awaited to its commit.
async fn turn(runtime: &UnifiedRuntime, who: &str, text: &str) {
    runtime
        .identity_runtime()
        .expect("identity runtime")
        .send_awaiting_commit(
            &AgentIdentity::parse(who).unwrap(),
            &ContentInput::Text(text.to_string()),
        )
        .await
        .unwrap_or_else(|error| panic!("{who}'s turn on {text:?} commits: {error}"));
}

/// One turn of `who` that makes `calls` through its own tools, in order, and
/// answers each call's recorded result: whether it was an error, and its
/// text. `stage` makes the call ids unique.
async fn own_tools_turn(
    runtime: &UnifiedRuntime,
    model: &RowModel,
    who: &str,
    stage: &str,
    calls: Vec<(&'static str, Value)>,
) -> Vec<(bool, String)> {
    let ids: Vec<String> = calls
        .iter()
        .enumerate()
        .map(|(n, (tool, _))| format!("own-{stage}-{n}-{tool}"))
        .collect();
    for (id, (tool, args)) in ids.iter().zip(calls) {
        model.queue(id, tool, args);
    }
    turn(runtime, who, &format!("{OWN_TOOLS_TURN} {stage}")).await;
    ids.iter().map(|id| model.result(id)).collect()
}

/// The standing of `mob_id` as `who` reads it with its own
/// `mob_list_members` and `include_standing: true`, with the members the
/// same result lists.
async fn standing_by_own_tool(
    runtime: &UnifiedRuntime,
    model: &RowModel,
    who: &str,
    stage: &str,
    mob_id: &str,
) -> (Standing, Vec<String>) {
    let answers = own_tools_turn(
        runtime,
        model,
        who,
        stage,
        vec![(
            "mob_list_members",
            json!({ "mob_id": mob_id, "include_standing": true }),
        )],
    )
    .await;
    let (is_error, text) = &answers[0];
    assert!(
        !is_error,
        "{stage}: {who} lists the members of {mob_id}: {text}"
    );
    let listed: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("{stage}: the tool result is JSON ({error}): {text}"));
    let standing: Standing =
        serde_json::from_value(listed["standing"].clone()).unwrap_or_else(|error| {
            panic!("{stage}: the result carries the mob's standing ({error}): {listed}")
        });
    let members = listed["members"]
        .as_array()
        .unwrap_or_else(|| panic!("{stage}: the result lists members: {listed}"))
        .iter()
        .map(|member| {
            member["agent_identity"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    (standing, members)
}

/// [`standing_by_own_tool`], asked in one turn after another until it says
/// `idle`.
async fn idle_standing_by_own_tool(
    runtime: &UnifiedRuntime,
    model: &RowModel,
    who: &str,
    stage: &str,
    mob_id: &str,
) -> (Standing, Vec<String>) {
    let mut last = None;
    let waited = tokio::time::timeout(SETTLE_BOUND, async {
        let mut asked = 0usize;
        loop {
            let answered =
                standing_by_own_tool(runtime, model, who, &format!("{stage}-{asked}"), mob_id)
                    .await;
            if answered.0.standing == WireMobStanding::Idle {
                break answered;
            }
            answered.0.assert_no_unknown_without_a_cause(stage);
            eprintln!(
                "ROW {stage}: on the way to idle by the tool: {:?}",
                answered.0
            );
            last = Some(answered.0);
            asked += 1;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    match waited {
        Ok(idle) => idle,
        Err(elapsed) => {
            panic!("{stage}: the tool never read the mob idle ({elapsed}); last answer: {last:?}")
        }
    }
}

/// `who` creates the mob `child` with its own `mob_create` and seats
/// [`OWNED_WORKER`] in it with its own `mob_spawn_member`.
async fn creates_a_mob_with_its_own_tool(
    runtime: &UnifiedRuntime,
    model: &RowModel,
    who: &str,
    child: &str,
) {
    let answers = own_tools_turn(
        runtime,
        model,
        who,
        &format!("create-{child}"),
        vec![
            (
                "mob_create",
                json!({ "definition": {
                    "id": child,
                    "profiles": { "worker": {
                        "model": "gpt-5.5",
                        "runtime_mode": "turn_driven",
                        "tools": { "comms": true }
                    } }
                } }),
            ),
            (
                "mob_spawn_member",
                json!({ "mob_id": child, "profile": "worker", "member_id": OWNED_WORKER }),
            ),
        ],
    )
    .await;
    for (is_error, text) in &answers {
        assert!(
            !is_error,
            "{who} creates {child} and seats its worker: {text}"
        );
    }
}

/// THE LAUNCH'S OWN MOB. The launch's mob, with a member of each profile
/// that has run a turn, asked through the runtime's mob set:
///
/// - at rest it stands `idle`: no reason, no cause, the four counts at zero;
/// - while a member's turn is held open it stands `busy`, with a run
///   counted and no cause;
/// - after that turn ended it stands `idle` again;
/// - a read at rest changes nothing: the mob's phase, its roster and its
///   event cursor are the same before and after, the mob machine published
///   no state in between, and admission stays open: the next read says
///   `idle`, not `closed`, and the turn the row starts next is admitted.
///
/// The session service the mob's members run on is the one the composition
/// wraps in its own layers, and it answers the read of removed session
/// actors the idle answer rests on.
#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_mob_of_a_meta_runtime_stands_idle_and_busy_while_a_member_turn_is_held() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let model = RowModel::default();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model.gate));
    let runtime = launch(temp.path(), &mob_id, model.clone()).await;

    // The guard the idle answer rests on, at the composition itself: a layer
    // that kept the trait's default here would answer `None`.
    let exits = runtime
        .mob_runtime()
        .session_service()
        .expect("the composition's session service")
        .removed_actor_exits_read();
    assert!(
        exits.is_some(),
        "the composed session service forwards the read of removed session actors"
    );

    // Populated: each member has a session that ran a turn.
    turn(&runtime, WORKER, "say ok").await;
    turn(&runtime, PLANNER, "say ok").await;
    let handle = runtime.mob_handle();
    let members: Vec<String> = handle
        .list_members()
        .await
        .iter()
        .map(|member| member.agent_identity.to_string())
        .collect();
    eprintln!("ROW the launch's mob, its members: {members:?}");
    assert!(
        members.iter().any(|member| member == WORKER)
            && members.iter().any(|member| member == PLANNER),
        "the mob is populated: {members:?}"
    );

    let at_rest = idle_standing_of(&runtime, &mob_id, "at rest").await;
    eprintln!("ROW the launch's mob at rest: {at_rest:?}");
    at_rest.assert_idle("at rest");

    // One read at rest, between two readings of the mob.
    let mut machine = handle.machine_state_changes();
    let _ = machine.changed().now_or_never();
    let before = facts_of(&handle).await;
    let read = standing_of(&runtime, &mob_id).await;
    let after = facts_of(&handle).await;
    eprintln!("ROW the launch's mob, the read between two readings: {read:?}");
    read.assert_idle("the read between two readings");
    assert_eq!(
        before, after,
        "the standing read changed nothing of the mob"
    );
    assert!(
        machine.changed().now_or_never().is_none(),
        "the standing read made the mob machine publish no state"
    );

    // One member's turn, held open by the model.
    let held_turn = turn(&runtime, WORKER, HELD_TURN);
    tokio::pin!(held_turn);
    tokio::select! {
        biased;
        () = &mut held_turn => panic!("the held turn ended before the gate opened"),
        () = model.gate.wait_entered(1) => {}
    }
    let held = tokio::select! {
        biased;
        () = &mut held_turn => panic!("the held turn ended before the gate opened"),
        held = standing_of(&runtime, &mob_id) => held,
    };
    eprintln!("ROW the launch's mob, a member's turn held: {held:?}");
    held.assert_busy_with_a_run("a member's turn held");

    model.gate.open();
    tokio::time::timeout(SETTLE_BOUND, held_turn)
        .await
        .expect("the held turn ends in time");
    let after_turn = idle_standing_of(&runtime, &mob_id, "after the turn ended").await;
    eprintln!("ROW the launch's mob after the turn ended: {after_turn:?}");
    after_turn.assert_idle("after the turn ended");
    let _ = runtime.shutdown().await;
}

/// THE AGENT'S OWN READ. An agent of the launch's mob creates a mob with
/// its own tool and seats a member in it. It reads that mob's standing with
/// its own `mob_list_members` and `include_standing: true`, the one way a
/// caller of Meta is told a mob's standing:
///
/// - the quiet mob with its member reads `idle`: no cause, the counts at
///   zero, and the same result lists the member;
/// - while that member's turn is held open the same call reads `busy`, with
///   a run counted;
/// - after the turn ended it reads `idle` again;
/// - the tool's read changes nothing of the mob it reads (its phase, roster
///   and event cursor, and no state published by its machine);
/// - without `include_standing` the result carries no standing.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_of_a_meta_runtime_reads_the_standing_of_the_mob_it_manages_with_its_own_tool() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = RowModel::default();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model.gate));
    let runtime = launch(temp.path(), &mob_id, model.clone()).await;
    creates_a_mob_with_its_own_tool(&runtime, &model, PLANNER, &child).await;

    let (at_rest, members) =
        idle_standing_by_own_tool(&runtime, &model, PLANNER, "at-rest", &child).await;
    eprintln!("ROW the agent's mob by its own tool, at rest: {at_rest:?}, members {members:?}");
    at_rest.assert_idle("at rest, by the tool");
    assert_eq!(members, vec![OWNED_WORKER.to_owned()]);

    // One more read by the tool, between two readings of the mob it reads.
    let child_handle = mob_set(&runtime)
        .handle_for(&MobId::from(child.as_str()))
        .await
        .expect("the runtime's mob set hosts the agent's mob");
    let mut machine = child_handle.machine_state_changes();
    let _ = machine.changed().now_or_never();
    let before = facts_of(&child_handle).await;
    let (read, _) = standing_by_own_tool(&runtime, &model, PLANNER, "between", &child).await;
    let after = facts_of(&child_handle).await;
    read.assert_idle("the tool's read between two readings");
    assert_eq!(before, after, "the tool's read changed nothing of the mob");
    assert!(
        machine.changed().now_or_never().is_none(),
        "the tool's read made the mob machine publish no state"
    );

    // Not asked for, the standing is not in the result: the list reads the
    // roster and does not observe the mob.
    let plain = own_tools_turn(
        &runtime,
        &model,
        PLANNER,
        "plain",
        vec![("mob_list_members", json!({ "mob_id": child }))],
    )
    .await;
    let plain: Value = serde_json::from_str(&plain[0].1).expect("the plain list is JSON");
    assert!(plain.get("standing").is_none(), "{plain}");

    // The member's turn, held open by the model.
    let spec = BoundedResultSpec::new("standing-row", 4096).expect("bounded result spec");
    let work = child_handle
        .start_work_for_identity_bounded(
            meerkat_mob::AgentIdentity::from(OWNED_WORKER),
            WorkSpec::new(
                ContentInput::Text(HELD_TURN.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start the held turn");
    model.gate.wait_entered(1).await;
    let (held, _) = standing_by_own_tool(&runtime, &model, PLANNER, "held", &child).await;
    eprintln!("ROW the agent's mob by its own tool, its member's turn held: {held:?}");
    held.assert_busy_with_a_run("the member's turn held, by the tool");

    model.gate.open();
    tokio::time::timeout(SETTLE_BOUND, work.wait_bounded(spec))
        .await
        .expect("the held turn ends in time")
        .expect("the held turn ends with its reply");
    let (after_turn, _) =
        idle_standing_by_own_tool(&runtime, &model, PLANNER, "after", &child).await;
    eprintln!("ROW the agent's mob by its own tool, after the turn ended: {after_turn:?}");
    after_turn.assert_idle("after the turn ended, by the tool");

    let _ = runtime.shutdown().await;
}

/// `who` destroys `child` with its own `mob_destroy`.
async fn destroys_its_mob_with_its_own_tool(
    runtime: &UnifiedRuntime,
    model: &RowModel,
    who: &str,
    child: &str,
) {
    let answers = own_tools_turn(
        runtime,
        model,
        who,
        &format!("destroy-{child}"),
        vec![("mob_destroy", json!({ "mob_id": child }))],
    )
    .await;
    assert!(
        !answers[0].0,
        "{who} destroys the mob it created: {:?}",
        answers[0]
    );
}

/// The whole answer of the runtime's mob set for `mob_id`, the mark of a
/// composed answer included: [`MobMcpState::mob_standing`].
async fn answer_of(runtime: &UnifiedRuntime, mob_id: &str) -> MobStandingResult {
    mob_set(runtime)
        .mob_standing(&MobId::from(mob_id))
        .await
        .unwrap_or_else(|error| panic!("the mob set answers the standing of {mob_id}: {error}"))
}

/// [`answer_of`], asked until it is `expected`, within [`SETTLE_BOUND`].
/// `never` is asserted of every answer on the way.
async fn answers_at_last(
    runtime: &UnifiedRuntime,
    mob_id: &str,
    expected: &MobStandingResult,
    when: &str,
    never: impl Fn(&MobStandingResult),
) -> MobStandingResult {
    let mut last = None;
    let waited = tokio::time::timeout(SETTLE_BOUND, async {
        loop {
            let answered = answer_of(runtime, mob_id).await;
            never(&answered);
            if answered == *expected {
                break answered;
            }
            if last.as_ref() != Some(&answered) {
                eprintln!("ROW {when}: on the way: {answered:?}");
            }
            last = Some(answered);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    match waited {
        Ok(answered) => answered,
        Err(elapsed) => {
            panic!("{when}: the mob never stood {expected:?} ({elapsed}); last answer: {last:?}")
        }
    }
}

/// COMPOSED OVER THE MOB ITS AGENT OWNS, ON THE LAUNCH'S OWN MOB. An agent
/// of the launch's mob creates a mob with its own tool and seats a member
/// in it. The launch's own observation does not read the members of the mob
/// its agent owns, and by itself the launch's mob says `unknown` with
/// exactly `owned_mob_members_unread`. The runtime's mob set hosts both
/// mobs and reads them together:
///
/// - both quiet: the launch's mob stands `idle` with its counts at zero,
///   and the answer carries `composed` with what the mob said by itself
///   (`unknown` with exactly the cause), however often it is asked;
/// - a read of it changes nothing of the mob;
/// - a turn of the owned mob's member held open: the launch's mob stands
///   `busy` with the same mark and its own counts still at zero;
/// - the owned mob stopped: nothing is composed, and the launch's mob
///   stands `unknown` with exactly the cause, never `idle` and never
///   `busy`; resumed, it stands the composed `idle` again;
/// - once the agent destroyed its mob with its own tool, the launch's mob
///   stands `idle` by itself, with no mark.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mob_stands_composed_over_the_mob_its_agent_owns() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = RowModel::default();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model.gate));
    let runtime = launch(temp.path(), &mob_id, model.clone()).await;
    turn(&runtime, WORKER, "say ok").await;
    let before_the_create =
        idle_standing_of(&runtime, &mob_id, "before the agent creates a mob").await;
    before_the_create.assert_idle("before the agent creates a mob");
    assert_eq!(
        answer_of(&runtime, &mob_id).await.composed,
        None,
        "the mob's own idle carries no mark"
    );

    creates_a_mob_with_its_own_tool(&runtime, &model, PLANNER, &child).await;
    let the_mark = WireMobStandingComposed::new(
        WireMobStanding::Unknown,
        vec![WireMobUnknownCause::OwnedMobMembersUnread],
    );
    let composed = |word: WireMobStanding| {
        MobStandingResult::new(
            mob_id.clone(),
            word,
            None,
            Vec::new(),
            Some(zero_counts()),
            Some(the_mark.clone()),
        )
    };
    let by_itself = MobStandingResult::new(
        mob_id.clone(),
        WireMobStanding::Unknown,
        None,
        vec![WireMobUnknownCause::OwnedMobMembersUnread],
        Some(zero_counts()),
        None,
    );
    let quiet = answers_at_last(
        &runtime,
        &mob_id,
        &composed(WireMobStanding::Idle),
        "the agent owns a quiet mob with a member",
        |_| {},
    )
    .await;
    eprintln!("ROW the launch's mob while its agent owns a quiet mob: {quiet:?}");

    // The answer is the same however often it is asked, and a read changes
    // nothing of the mob.
    let handle = runtime.mob_handle();
    let mut machine = handle.machine_state_changes();
    let _ = machine.changed().now_or_never();
    let before = facts_of(&handle).await;
    for _ in 0..5 {
        assert_eq!(answer_of(&runtime, &mob_id).await, quiet);
    }
    let after = facts_of(&handle).await;
    assert_eq!(
        before, after,
        "the standing reads changed nothing of the mob"
    );
    assert!(
        machine.changed().now_or_never().is_none(),
        "the standing reads made the mob machine publish no state"
    );

    // A turn of the owned mob's member, held open by the model. The row's
    // own handle of that mob ends with this block: the agent destroys the
    // mob below, and a destroy waits for no handle a caller still holds.
    {
        let child_handle = mob_set(&runtime)
            .handle_for(&MobId::from(child.as_str()))
            .await
            .expect("the runtime's mob set hosts the agent's mob");
        let spec = BoundedResultSpec::new("standing-row", 4096).expect("bounded result spec");
        let work = child_handle
            .start_work_for_identity_bounded(
                meerkat_mob::AgentIdentity::from(OWNED_WORKER),
                WorkSpec::new(
                    ContentInput::Text(HELD_TURN.to_string()),
                    WorkOrigin::Internal,
                ),
                HandlingMode::Queue,
                spec.clone(),
            )
            .await
            .expect("start the held turn");
        model.gate.wait_entered(1).await;
        let busy = answers_at_last(
            &runtime,
            &mob_id,
            &composed(WireMobStanding::Busy),
            "a turn of the owned mob's member is held",
            |_| {},
        )
        .await;
        eprintln!("ROW the launch's mob while a turn is held in the mob its agent owns: {busy:?}");
        model.gate.open();
        tokio::time::timeout(SETTLE_BOUND, work.wait_bounded(spec))
            .await
            .expect("the held turn ends in time")
            .expect("the held turn ends with its reply");
    }
    answers_at_last(
        &runtime,
        &mob_id,
        &quiet,
        "after the turn below ended",
        |_| {},
    )
    .await;

    // The owned mob stopped: it is neither idle nor busy, so nothing is
    // composed.
    mob_set(&runtime)
        .mob_stop(&MobId::from(child.as_str()))
        .await
        .expect("the agent's mob stops");
    standing_until(
        "the agent's mob, stopped",
        "stood stopped",
        || standing_of(&runtime, &child),
        |stood| stood.standing == WireMobStanding::Stopped,
    )
    .await;
    let unread = answers_at_last(
        &runtime,
        &mob_id,
        &by_itself,
        "the mob its agent owns is stopped",
        |answered| {
            assert!(
                answered.standing != WireMobStanding::Idle
                    && answered.standing != WireMobStanding::Busy,
                "a mob whose agent's own mob is stopped is never told idle or busy: {answered:?}"
            );
        },
    )
    .await;
    eprintln!("ROW the launch's mob while the mob its agent owns is stopped: {unread:?}");
    for _ in 0..5 {
        assert_eq!(answer_of(&runtime, &mob_id).await, by_itself);
    }
    mob_set(&runtime)
        .mob_resume(&MobId::from(child.as_str()))
        .await
        .expect("the agent's mob resumes");
    answers_at_last(
        &runtime,
        &mob_id,
        &quiet,
        "after the mob below resumed",
        |_| {},
    )
    .await;

    destroys_its_mob_with_its_own_tool(&runtime, &model, PLANNER, &child).await;
    let idle_by_itself = MobStandingResult::new(
        mob_id.clone(),
        WireMobStanding::Idle,
        None,
        Vec::new(),
        Some(zero_counts()),
        None,
    );
    let after_the_destroy = answers_at_last(
        &runtime,
        &mob_id,
        &idle_by_itself,
        "after the agent destroyed its mob",
        |_| {},
    )
    .await;
    eprintln!("ROW the launch's mob after its agent destroyed its mob: {after_the_destroy:?}");
    let _ = runtime.shutdown().await;
}

/// The ids of the roster of `mob_id`, the retiring entries too, sorted.
async fn roster_ids_of(runtime: &UnifiedRuntime, mob_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = mob_set(runtime)
        .handle_for(&MobId::from(mob_id))
        .await
        .unwrap_or_else(|error| panic!("the runtime's mob set hosts {mob_id}: {error}"))
        .list_members_including_retiring()
        .await
        .iter()
        .map(|entry| entry.agent_identity.as_str().to_string())
        .collect();
    ids.sort_unstable();
    ids
}

/// AN AGENT'S OWN MOB TOOLS SEAT NO MEMBER UNDER A RESERVED ID. A member
/// under a generated runtime id that is not its agent's registered one is
/// left out of the Console's member list. An agent cannot make one: asked
/// in a real turn, on the launch's mob and on a mob the agent created,
///
/// - `mob_spawn_member` refuses the id `rt:ghost:3`, its encoded roster
///   form, and `rt:planner-a:99`, an id of an agent that is registered
///   under another id;
/// - `delegate` and `fork_off` refuse such ids too;
/// - each refusal is the argument error that names Meta's reserved member
///   namespace, and neither roster changes;
/// - a plain id is seated by each of the three tools, so the refusals are
///   of the id and not of the call.
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_own_mob_tools_seat_no_member_under_a_reserved_id() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let child = format!("{mob_id}-child");
    let model = RowModel::default();
    let runtime = launch(temp.path(), &mob_id, model.clone()).await;
    turn(&runtime, WORKER, "say ok").await;
    creates_a_mob_with_its_own_tool(&runtime, &model, PLANNER, &child).await;
    let spawn = |mob: &str, member: &str| json!({ "mob_id": mob, "profile": "worker", "member_id": member });
    let delegate = |member: &str| {
        json!({
            "task": "say ok",
            "result_label": "row",
            "max_text_bytes": 256,
            "member_id": member,
            "max_run_secs": 20,
        })
    };
    let fork_off = |member: &str| json!({ "member_id": member, "task": FORKED_TASK });

    // The control: a plain id is seated by `mob_spawn_member` in each mob
    // and taken by `delegate`.
    let seated = own_tools_turn(
        &runtime,
        &model,
        PLANNER,
        "plain-ids",
        vec![
            ("mob_spawn_member", spawn(&mob_id, "plain-one")),
            ("mob_spawn_member", spawn(&child, "plain-two")),
            ("delegate", delegate("plain-helper")),
        ],
    )
    .await;
    for (is_error, text) in &seated {
        assert!(!is_error, "a plain member id is seated: {text}");
    }
    let launch_roster = roster_ids_of(&runtime, &mob_id).await;
    let child_roster = roster_ids_of(&runtime, &child).await;
    assert!(
        launch_roster.iter().any(|id| id == "plain-one")
            && child_roster.iter().any(|id| id == "plain-two"),
        "the agent seats members in both mobs: {launch_roster:?} {child_roster:?}"
    );

    let refused: Vec<(&str, &'static str, Value, &str)> = vec![
        (
            "generated-launch",
            "mob_spawn_member",
            spawn(&mob_id, "rt:ghost:3"),
            "rt:ghost:3",
        ),
        (
            "encoded-launch",
            "mob_spawn_member",
            spawn(&mob_id, "mk--rt_cghost_c4"),
            "rt:ghost:4",
        ),
        (
            "known-launch",
            "mob_spawn_member",
            spawn(&mob_id, "rt:planner-a:99"),
            "rt:planner-a:99",
        ),
        (
            "generated-child",
            "mob_spawn_member",
            spawn(&child, "rt:ghost:5"),
            "rt:ghost:5",
        ),
        (
            "encoded-child",
            "mob_spawn_member",
            spawn(&child, "mk--rt_cghost_c6"),
            "rt:ghost:6",
        ),
        (
            "known-child",
            "mob_spawn_member",
            spawn(&child, "rt:planner-a:98"),
            "rt:planner-a:98",
        ),
        (
            "generated-delegate",
            "delegate",
            delegate("rt:ghost:7"),
            "rt:ghost:7",
        ),
        (
            "known-delegate",
            "delegate",
            delegate("rt:planner-a:97"),
            "rt:planner-a:97",
        ),
        (
            "generated-fork",
            "fork_off",
            fork_off("rt:ghost:8"),
            "rt:ghost:8",
        ),
        (
            "known-fork",
            "fork_off",
            fork_off("rt:planner-a:96"),
            "rt:planner-a:96",
        ),
    ];
    for (stage, tool, args, named) in refused {
        let answers =
            own_tools_turn(&runtime, &model, PLANNER, stage, vec![(tool, args.clone())]).await;
        let (is_error, text) = &answers[0];
        eprintln!("ROW {stage}: {tool} {args} -> is_error={is_error} {text}");
        assert!(
            *is_error
                && text.contains("invalid_arguments")
                && text.contains(&format!("member_id '{named}'"))
                && text.contains("reserved rt:* / mk-- member namespace"),
            "{stage}: {tool} refuses the reserved member id: {text}"
        );
        assert_eq!(
            roster_ids_of(&runtime, &mob_id).await,
            launch_roster,
            "{stage}: the launch's roster is as it was"
        );
        assert_eq!(
            roster_ids_of(&runtime, &child).await,
            child_roster,
            "{stage}: the roster of the agent's mob is as it was"
        );
    }

    // The control for `fork_off`, last: a plain id is seated in the launch's
    // mob, once, and runs in the background from then on. The answer read
    // here is the one to the planner's own call: the forked member, whose
    // transcript is the planner's, makes no call of its own.
    let forked = own_tools_turn(
        &runtime,
        &model,
        PLANNER,
        "plain-fork",
        vec![("fork_off", fork_off("plain-fork"))],
    )
    .await;
    assert!(
        !forked[0].0 && forked[0].1.contains(r#""agent_identity":"plain-fork""#),
        "fork_off seats a plain member id: {}",
        forked[0].1
    );
    let after_fork = roster_ids_of(&runtime, &mob_id).await;
    assert_eq!(
        after_fork.iter().filter(|id| *id == "plain-fork").count(),
        1,
        "the launch's roster holds the forked member once: {after_fork:?}"
    );
    let _ = runtime.shutdown().await;
}

// ---------------------------------------------------------------------------
// Compositions a host builds from a bootstrap spec: the after-create layer,
// and a session service that cannot answer the read of removed session
// actors.
// ---------------------------------------------------------------------------

fn meta_config(namespace: &str) -> MetaConfig {
    MetaConfig {
        modules: Vec::new(),
        discovery: DiscoverySpec {
            namespace: namespace.to_string(),
            modules: Vec::new(),
        },
        pre_spawn: Vec::new(),
    }
}

fn options(model: &RowModel) -> MobBootstrapOptions {
    MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(model.clone())),
    }
}

/// Seat the members `first` and `second` of the profile `worker`.
async fn seat_two_workers(runtime: &UnifiedRuntime) {
    for member in ["first", "second"] {
        runtime
            .spawn(SpawnMemberSpec::new(
                "worker",
                meerkat_mob::AgentIdentity::from(member),
            ))
            .await
            .unwrap_or_else(|error| panic!("seat the member {member}: {error}"));
    }
}

/// The standing of the mob `handle` serves, as an agent's `mob_list_members`
/// reads it for its result: the handle's bounded ask.
async fn standing_by_handle(handle: &MobHandle) -> Standing {
    serde_json::from_value(json!(MobStandingView::ask(handle).await))
        .expect("the handle's view is a standing in the wire's words")
}

/// A turn of the member `first`, held open by the model: started, and
/// entered at the gate.
async fn hold_a_turn_of_first(
    handle: &MobHandle,
    model: &RowModel,
) -> (meerkat_mob::WorkTurnHandle, BoundedResultSpec) {
    let spec = BoundedResultSpec::new("standing-row", 4096).expect("bounded result spec");
    let work = handle
        .start_work_for_identity_bounded(
            meerkat_mob::AgentIdentity::from("first"),
            WorkSpec::new(
                ContentInput::Text(HELD_TURN.to_string()),
                WorkOrigin::Internal,
            ),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .expect("start the held turn");
    model.gate.wait_entered(1).await;
    (work, spec)
}

/// THE AFTER-CREATE LAYER. A host that is told of every created session
/// (the SDK gateway's `callback/after_create`) adds one more layer to the
/// session service: `MobBootstrapSpec::with_after_create_hook`. A mob
/// composed that way over the stock persistent stores, with two members:
///
/// - the hook ran for the members' sessions, so the layer is in the path;
/// - the composed session service answers the read of removed session
///   actors;
/// - at rest the mob stands `idle`, while a member's turn is held `busy`
///   with a run counted, and `idle` again after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_composed_with_an_after_create_hook_stands_idle_and_busy_while_a_turn_is_held() {
    let temp = tempfile::tempdir().unwrap();
    let mob_id = fresh_mob_id();
    let model = RowModel::default();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model.gate));
    let created = Arc::new(AtomicU64::new(0));
    let hook_created = Arc::clone(&created);
    let hook: AfterCreateHook = Arc::new(move |_session_id, _context| {
        hook_created.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    });
    let (storage, provenance) = persistent_mob_storage(temp.path().join("mob.sqlite3"))
        .expect("open persistent mob storage");
    let spec = MobBootstrapSpec::persistent(
        definition(&mob_id),
        storage,
        provenance,
        temp.path().to_path_buf(),
        16,
    )
    .await
    .expect("compose persistent Meta stores")
    .with_child_mob_storage(ChildMobStorage::ProcessBound)
    .with_options(options(&model))
    .with_after_create_hook(hook);
    let runtime = UnifiedRuntime::bootstrap(spec, meta_config(&mob_id), Duration::from_secs(10))
        .await
        .expect("bootstrap the UnifiedRuntime");
    seat_two_workers(&runtime).await;
    let handle = runtime.mob_handle();

    assert!(
        runtime
            .mob_runtime()
            .session_service()
            .expect("the composition's session service")
            .removed_actor_exits_read()
            .is_some(),
        "the after-create layer forwards the read of removed session actors"
    );

    let at_rest =
        standing_until_idle("after-create, at rest", || standing_by_handle(&handle)).await;
    eprintln!("ROW the after-create composition at rest: {at_rest:?}");
    at_rest.assert_idle("after-create, at rest");

    let (work, spec) = hold_a_turn_of_first(&handle, &model).await;
    let held = standing_by_handle(&handle).await;
    eprintln!("ROW the after-create composition, a member's turn held: {held:?}");
    held.assert_busy_with_a_run("after-create, a member's turn held");

    model.gate.open();
    tokio::time::timeout(SETTLE_BOUND, work.wait_bounded(spec))
        .await
        .expect("the held turn ends in time")
        .expect("the held turn ends with its reply");
    let after_turn = standing_until_idle("after-create, after the turn", || {
        standing_by_handle(&handle)
    })
    .await;
    eprintln!("ROW the after-create composition after the turn ended: {after_turn:?}");
    after_turn.assert_idle("after-create, after the turn");
    let hooked = created.load(Ordering::SeqCst);
    eprintln!("ROW the after-create hook ran {hooked} time(s)");
    assert!(
        hooked >= 1,
        "the after-create hook ran for a member's session: the layer is in the path"
    );
    let _ = runtime.shutdown().await;
}

/// A test-only layer over a session service: it forwards what a mob's
/// members need, and forwards the read of removed session actors only when
/// told to. Without that forward it is what a wrapper that kept the trait's
/// default would be.
struct ExitsReadService {
    inner: Arc<dyn MobSessionService>,
    forwards_exits_read: bool,
}

#[async_trait::async_trait]
impl SessionService for ExitsReadService {
    async fn create_session(&self, req: CreateSessionRequest) -> Result<RunResult, SessionError> {
        self.inner.create_session(req).await
    }

    async fn start_turn(
        &self,
        id: &SessionId,
        req: StartTurnRequest,
    ) -> Result<RunResult, SessionError> {
        self.inner.start_turn(id, req).await
    }

    async fn interrupt(&self, id: &SessionId) -> Result<(), SessionError> {
        self.inner.interrupt(id).await
    }

    async fn interrupt_run_if_current(
        &self,
        id: &SessionId,
        expected_run_id: &meerkat_core::lifecycle::RunId,
    ) -> Result<bool, SessionError> {
        self.inner
            .interrupt_run_if_current(id, expected_run_id)
            .await
    }

    async fn read(&self, id: &SessionId) -> Result<SessionView, SessionError> {
        self.inner.read(id).await
    }

    async fn list(&self, query: SessionQuery) -> Result<Vec<SessionSummary>, SessionError> {
        self.inner.list(query).await
    }

    async fn archive(&self, id: &SessionId) -> Result<(), SessionError> {
        self.inner.archive(id).await
    }

    async fn subscribe_session_events(&self, id: &SessionId) -> Result<EventStream, StreamError> {
        SessionService::subscribe_session_events(self.inner.as_ref(), id).await
    }
}

#[async_trait::async_trait]
impl SessionServiceCommsExt for ExitsReadService {
    async fn comms_runtime(&self, session_id: &SessionId) -> Option<Arc<dyn CommsRuntime>> {
        self.inner.comms_runtime(session_id).await
    }
}

#[async_trait::async_trait]
impl SessionServiceControlExt for ExitsReadService {
    async fn append_system_context(
        &self,
        id: &SessionId,
        req: AppendSystemContextRequest,
    ) -> Result<AppendSystemContextResult, SessionControlError> {
        self.inner.append_system_context(id, req).await
    }
}

#[async_trait::async_trait]
impl SessionServiceHistoryExt for ExitsReadService {
    async fn read_history(
        &self,
        id: &SessionId,
        query: SessionHistoryQuery,
    ) -> Result<SessionHistoryPage, SessionError> {
        self.inner.read_history(id, query).await
    }
}

#[async_trait::async_trait]
impl MobSessionService for ExitsReadService {
    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        MobSessionService::session_comms_identity_root(self.inner.as_ref())
    }

    async fn subscribe_session_activity(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<meerkat_mob::MemberSessionActivity, meerkat_core::SessionError> {
        self.inner.subscribe_session_activity(session_id).await
    }

    // Forwarded to the wrapped service, like the production decorators
    // (required since meerkat 0.8.47).
    async fn observe_live_durable_source(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<meerkat_mob::LiveDurableSourceObservation, meerkat_core::SessionError> {
        self.inner.observe_live_durable_source(session_id).await
    }

    async fn observe_member_status_view(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<meerkat_mob::MemberStatusSessionView, meerkat_core::SessionError> {
        self.inner.observe_member_status_view(session_id).await
    }

    async fn commit_live_delegation_final_transcript(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
    ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, SessionError> {
        self.inner
            .commit_live_delegation_final_transcript(machine, session_id, provisional, final_event)
            .await
    }

    // meerkat 0.8.41 made `fork_persisted_session_at_turn_boundary` REQUIRED so
    // every wrapper forwards the boundary-then-fork as ONE contract to the owner.
    // This decorator owns no session authority, so it forwards to `inner`.
    async fn commit_live_delegation_final_transcript_at_turn_boundary(
        &self,
        machine: &meerkat_runtime::MeerkatMachine,
        session_id: &meerkat_core::types::SessionId,
        provisional: meerkat_core::ProvisionalLiveHandoff,
        final_event: meerkat_core::RealtimeTranscriptEvent,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, SessionError> {
        self.inner
            .commit_live_delegation_final_transcript_at_turn_boundary(
                machine,
                session_id,
                provisional,
                final_event,
                bound,
            )
            .await
    }

    async fn fork_persisted_session_at_turn_boundary(
        &self,
        source_session_id: &meerkat_core::types::SessionId,
        message_count: Option<usize>,
        tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
        target: meerkat_core::DurableSessionForkTarget,
        bound: std::time::Duration,
    ) -> Result<meerkat_core::DurableForkAtTurnBoundary, SessionError> {
        self.inner
            .fork_persisted_session_at_turn_boundary(
                source_session_id,
                message_count,
                tool_access_policy,
                target,
                bound,
            )
            .await
    }

    async fn load_session_for_resume(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_mob::ResumeSessionLoad, SessionError> {
        self.inner.load_session_for_resume(session_id).await
    }

    async fn create_session_under_runtime_turn_boundary(
        &self,
        req: CreateSessionRequest,
    ) -> Result<RunResult, SessionError> {
        self.inner
            .create_session_under_runtime_turn_boundary(req)
            .await
    }

    async fn create_session_with_actor_witness_under_runtime_turn_boundary(
        &self,
        req: CreateSessionRequest,
        resume_preparation: Option<meerkat_mob::SessionResumePreparationReceipt>,
        actor_witness_slot: &meerkat_session::LiveSessionActorWitnessSlot,
    ) -> Result<RunResult, SessionError> {
        self.inner
            .create_session_with_actor_witness_under_runtime_turn_boundary(
                req,
                resume_preparation,
                actor_witness_slot,
            )
            .await
    }

    async fn observe_session_resume_authority(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_mob::SessionResumeAuthority, SessionError> {
        self.inner
            .observe_session_resume_authority(session_id)
            .await
    }

    async fn materialize_session_resume_verdict(
        &self,
        session_id: &SessionId,
    ) -> Result<meerkat_mob::SessionResumeVerdict, SessionError> {
        self.inner
            .materialize_session_resume_verdict(session_id)
            .await
    }

    async fn apply_runtime_turn(
        &self,
        session_id: &SessionId,
        run_id: meerkat_core::lifecycle::RunId,
        req: StartTurnRequest,
        boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary,
        contributing_input_ids: Vec<meerkat_core::InputId>,
    ) -> Result<meerkat_core::lifecycle::core_executor::CoreApplyOutput, SessionError> {
        self.inner
            .apply_runtime_turn(session_id, run_id, req, boundary, contributing_input_ids)
            .await
    }

    async fn await_removed_actor_exit(&self, session_id: &SessionId) {
        self.inner.await_removed_actor_exit(session_id).await;
    }

    // THE READ THIS LAYER EXISTS FOR. Forwarded, the service that owns the
    // retained exits answers it. Not forwarded, this is the trait's default:
    // the service cannot answer, which is never "nothing pending".
    fn removed_actor_exits_read(&self) -> Option<meerkat_mob::RemovedActorExitsRead> {
        if self.forwards_exits_read {
            self.inner.removed_actor_exits_read()
        } else {
            None
        }
    }

    async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
        &self,
        session_id: &SessionId,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), SessionError> {
        self.inner
            .acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
                session_id, authority,
            )
            .await
    }

    async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
        &self,
        session_id: &SessionId,
        runtime_adapter: &meerkat_runtime::MeerkatMachine,
    ) -> Result<usize, SessionError> {
        self.inner
            .enqueue_committed_parent_session_boundary_after_runtime_turn(
                session_id,
                runtime_adapter,
            )
            .await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.inner
            .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(session_id)
            .await
    }

    async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
        &self,
        session_id: &SessionId,
        deadline: meerkat_core::time_compat::Instant,
    ) -> Result<(), SessionError> {
        self.inner
            .archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before(
                session_id, deadline,
            )
            .await
    }

    async fn discard_live_session_under_runtime_turn_boundary(
        &self,
        session_id: &SessionId,
    ) -> Result<(), SessionError> {
        self.inner
            .discard_live_session_under_runtime_turn_boundary(session_id)
            .await
    }

    async fn discard_live_session_actor_under_runtime_turn_boundary(
        &self,
        witness: &meerkat_session::LiveSessionActorWitness,
    ) -> Result<bool, SessionError> {
        self.inner
            .discard_live_session_actor_under_runtime_turn_boundary(witness)
            .await
    }

    async fn discard_live_session(&self, session_id: &SessionId) -> Result<(), SessionError> {
        self.inner.discard_live_session(session_id).await
    }

    fn supports_persistent_sessions(&self) -> bool {
        self.inner.supports_persistent_sessions()
    }

    fn acquire_runtime_adapter(
        &self,
        explicit: Option<Arc<meerkat_runtime::MeerkatMachine>>,
    ) -> Result<Option<Arc<meerkat_runtime::MeerkatMachine>>, meerkat_runtime::RuntimeDriverError>
    {
        self.inner.acquire_runtime_adapter(explicit)
    }

    async fn session_belongs_to_mob(&self, session_id: &SessionId, mob_id: &MobId) -> bool {
        self.inner.session_belongs_to_mob(session_id, mob_id).await
    }

    async fn cancel_all_checkpointers(&self) {
        self.inner.cancel_all_checkpointers().await;
    }

    async fn rearm_all_checkpointers(&self) {
        self.inner.rearm_all_checkpointers().await;
    }
}

/// A runtime bootstrapped from a spec over a persistent session service
/// behind [`ExitsReadService`], with Meta's own layers on top of it (the
/// runtime-adapter layer and the after-create layer).
async fn bootstrap_over_exits_read_service(
    state: &Path,
    mob_id: &str,
    model: &RowModel,
    forwards_exits_read: bool,
) -> UnifiedRuntime {
    std::fs::create_dir_all(state).expect("state directory");
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
            .expect("runtime store"),
    );
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let factory = AgentFactory::new(state)
        .session_store(session_store.clone())
        .comms(true)
        .builtins(false);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_blob_store = Some(blob_store.clone());
    let service: Arc<dyn MobSessionService> = Arc::new(ExitsReadService {
        inner: Arc::new(meerkat_session::PersistentSessionService::new(
            builder,
            4,
            session_store,
            Arc::clone(&runtime_store),
            Arc::clone(&blob_store),
        )),
        forwards_exits_read,
    });
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(runtime_store, blob_store)
            .expect("acquire the fixture's runtime machine"),
    );
    let hook: AfterCreateHook = Arc::new(|_session_id, _context| Box::pin(async {}));
    let spec = MobBootstrapSpec::new(definition(mob_id), MobStorage::in_memory(), service)
        .with_session_runtime_adapter(machine)
        .expect("acquire the fixture's session runtime owner")
        .with_options(options(model))
        .with_after_create_hook(hook);
    UnifiedRuntime::bootstrap(spec, meta_config(mob_id), Duration::from_secs(10))
        .await
        .expect("bootstrap the UnifiedRuntime")
}

/// UNKNOWN WITH ITS CAUSE, AND THE GUARD OF THE IDLE ROWS. The idle answer
/// rests on the session service's read of removed session actors, which
/// every layer between the mob and the service that owns the exits has to
/// forward. Two mobs composed alike, each with two quiet members, under
/// Meta's own layers:
///
/// - over a layer that forwards the read, the mob stands `idle`;
/// - over a layer that does not, the same mob stands `unknown` and names
///   exactly `session_exit_unread`, with its counts at zero: nothing was
///   counted in flight, and the read that would say nothing is exiting was
///   not answered.
///
/// So a layer of Meta's that stopped forwarding the read turns the idle rows
/// of this file red.
#[tokio::test(flavor = "multi_thread")]
async fn a_mob_over_a_layer_that_does_not_answer_the_removed_actors_read_stands_unknown_with_that_cause()
 {
    let model = RowModel::default();

    let forwarding = tempfile::tempdir().unwrap();
    let runtime =
        bootstrap_over_exits_read_service(forwarding.path(), &fresh_mob_id(), &model, true).await;
    seat_two_workers(&runtime).await;
    let handle = runtime.mob_handle();
    let control = standing_until_idle("the forwarding layer", || standing_by_handle(&handle)).await;
    eprintln!("ROW over a layer that forwards the read: {control:?}");
    control.assert_idle("the forwarding layer");
    let _ = runtime.shutdown().await;

    let dropping = tempfile::tempdir().unwrap();
    let runtime =
        bootstrap_over_exits_read_service(dropping.path(), &fresh_mob_id(), &model, false).await;
    seat_two_workers(&runtime).await;
    assert!(
        runtime
            .mob_runtime()
            .session_service()
            .expect("the composition's session service")
            .removed_actor_exits_read()
            .is_none(),
        "Meta's layers answer what the layer under them answers: nothing"
    );
    let handle = runtime.mob_handle();
    let unanswered = standing_until(
        "the layer that does not forward",
        "stood unknown with the one cause",
        || standing_by_handle(&handle),
        |stood| {
            assert_ne!(
                stood.standing,
                WireMobStanding::Idle,
                "a mob whose removed-actors read is not answered never stands idle"
            );
            stood.standing == WireMobStanding::Unknown
                && stood.causes == [WireMobUnknownCause::SessionExitUnread]
        },
    )
    .await;
    eprintln!("ROW over a layer that does not forward the read: {unanswered:?}");
    assert_eq!(
        unanswered,
        Standing {
            standing: WireMobStanding::Unknown,
            reason: None,
            causes: vec![WireMobUnknownCause::SessionExitUnread],
            counts: Some(zero_counts()),
        },
        "unknown, with exactly the cause of the read that was not answered"
    );
    // It stays unknown: no number of reads turns it into idle.
    for _ in 0..5 {
        let again = standing_by_handle(&handle).await;
        assert_ne!(again.standing, WireMobStanding::Idle, "{again:?}");
        again.assert_no_unknown_without_a_cause("the layer that does not forward, asked again");
    }
    let _ = runtime.shutdown().await;
}
