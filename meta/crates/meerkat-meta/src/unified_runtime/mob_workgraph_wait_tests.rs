//! The fixture of the rows for a wait a member opens on a work item, and the
//! row of the fixture itself.
//!
//! A launch here is composed as a gateway composes it over a state directory
//! that outlives it: the WorkGraph store scoped to the launch mob, the
//! WorkGraph tools and the schedule tools of the launch's session builder,
//! the admission's lock beside the store, and the schedule firing host a
//! gateway spawns, handed the launch's WorkGraph service as a gateway hands
//! it. Its members' model is [`Scripted`]: it makes the calls a row queued
//! for it and keeps every request it was sent, with the tools the request
//! offered, so a row counts the turns a member ran and reads what each was
//! shown and offered.
//!
//! What a row of a wait needs beyond this (the call that opens the wait,
//! what its wake shows the member, how an owed wake reads) is the wait's own
//! and is in no helper here.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::super::mob_entries_tests::{
    Sessions, configured_agent, identity_context, transcript_showing,
};
use super::*;
use crate::gateway_composition::{
    GatewayScheduleHostInputs, ScheduleFiringRole, adopt_schedule_mob_targets,
    attach_gateway_schedule_tools, spawn_gateway_schedule_host,
};
use crate::mob_composition_manifest::CompositionAuthority;

/// How long a row waits for a turn the host starts on its own tasks.
const STARTS_WITHIN: Duration = Duration::from_mins(1);
/// How long the members' model is sent nothing before a row takes the
/// requests it was sent as all of them.
const QUIET_FOR: Duration = Duration::from_secs(3);

/// What `mutex` holds, also after a task that held it panicked.
fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One request the members' model was sent.
#[derive(Clone, Debug)]
struct Sent {
    /// The request's messages, rendered.
    messages: String,
    /// The tools the request offered: each one's name with its input schema.
    offered: BTreeMap<String, Value>,
}

/// A call a row queued for the members' model.
struct QueuedCall {
    said: String,
    call_id: String,
    tool: String,
    args: Value,
}

/// The model of every member of a launch of this fixture.
///
/// It answers a request with text, except a request whose session was sent
/// the words of a queued call and has not made that call yet: there it makes
/// the call, once. It keeps every request it was sent, in order.
#[derive(Default)]
struct Scripted {
    queued: Mutex<Vec<QueuedCall>>,
    sent: Mutex<Vec<Sent>>,
}

impl Scripted {
    /// Queue the call of `tool` with `args` under the id `call_id`, for the
    /// session that is sent `said`.
    fn on(&self, said: &str, call_id: &str, tool: &str, args: Value) {
        held(&self.queued).push(QueuedCall {
            said: said.to_string(),
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            args,
        });
    }

    /// How many requests the model was sent so far.
    fn count(&self) -> usize {
        held(&self.sent).len()
    }

    /// The first request that shows `word`, once one does or a minute
    /// passed: the request that carries the result of the call `word` is the
    /// id of, or the request of the turn `word` is the input of.
    async fn first_showing(&self, word: &str) -> Option<Sent> {
        let deadline = tokio::time::Instant::now() + STARTS_WITHIN;
        loop {
            let found = held(&self.sent)
                .iter()
                .find(|sent| sent.messages.contains(word))
                .cloned();
            if found.is_some() || tokio::time::Instant::now() >= deadline {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The requests the model was sent after its first `mark`: read once one
    /// arrived within `within` and none followed for [`QUIET_FOR`], or, when
    /// none arrived within `within`, as none.
    async fn sent_after(&self, mark: usize, within: Duration) -> Vec<Sent> {
        let deadline = tokio::time::Instant::now() + within;
        while self.count() <= mark && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        loop {
            let before = self.count();
            if before <= mark {
                return Vec::new();
            }
            tokio::time::sleep(QUIET_FOR).await;
            if self.count() == before {
                return held(&self.sent).iter().skip(mark).cloned().collect();
            }
        }
    }
}

#[async_trait]
impl LlmClient for Scripted {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let messages = format!("{:?}", request.messages);
        let offered = request
            .tools
            .iter()
            .map(|tool| (tool.name.as_str().to_string(), tool.input_schema.clone()))
            .collect();
        let call = {
            let mut queued = held(&self.queued);
            queued
                .iter()
                .position(|call| messages.contains(&call.said) && !messages.contains(&call.call_id))
                .map(|at| queued.remove(at))
        };
        held(&self.sent).push(Sent { messages, offered });
        let (lead, stop_reason) = match call {
            Some(call) => (
                LlmEvent::ToolCallComplete {
                    id: call.call_id,
                    name: call.tool,
                    args: call.args,
                    meta: None,
                },
                StopReason::ToolUse,
            ),
            None => (
                LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                },
                StopReason::EndTurn,
            ),
        };
        let events = vec![
            Ok(lead),
            Ok(crate::mob_handle_runtime::test_llm_usage::usage_event(
                request,
                Provider::OpenAI,
            )),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop_reason),
            }),
        ];
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// How a launch of the fixture stands to its composition.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Speaks {
    /// The launch speaks for its composition, as a gateway's own launch does.
    ForTheComposition,
    /// A candidate launch over the same state directory.
    AsACandidate,
}

impl Speaks {
    fn authority(self) -> CompositionAuthority {
        match self {
            Self::ForTheComposition => CompositionAuthority::Authoritative,
            Self::AsACandidate => CompositionAuthority::NonAuthoritative,
        }
    }
}

/// One launch of the fixture over a stored host.
struct Launched {
    host: UnifiedRuntime,
    sessions: Sessions,
    /// The launch mob's WorkGraph service: the one the launch's schedule
    /// firing host was handed.
    workgraph: WorkGraphService,
    /// The launch's schedule tools, with their service.
    schedules: crate::schedule_wiring::AttachedScheduleTools,
    /// The schedule firing host, when the launch spawned one.
    schedule_host: Option<meerkat::surface::ScheduleHostHandle>,
    watchdog: tokio::task::JoinHandle<()>,
}

impl Launched {
    /// Close the launch's schedule firing host as a gateway closes it at its
    /// shutdown, and leave the runtime up: its members still take turns.
    async fn schedule_host_closed(&mut self) {
        if let Some(schedule_host) = self.schedule_host.take() {
            schedule_host.shutdown().await;
        }
    }

    /// End the launch: its schedule firing host, then each of `others`
    /// through the mob set, then the runtime. A row that launches again over
    /// the same state directory names no other mob: the runtime's own
    /// shutdown asks every mob of the host.
    async fn ended(mut self, others: &[&MobId]) {
        self.schedule_host_closed().await;
        self.watchdog.abort();
        let _ = self.watchdog.await;
        shut_down(&self.host, others).await;
    }
}

/// A launch of the fixture whose schedule firing host has not started: what
/// a gateway holds between the bootstrap of its runtime and the spawn of its
/// schedule host. Its members can be seated and take turns.
struct LaunchedBeforeItsScheduleHost {
    host: UnifiedRuntime,
    sessions: Sessions,
    machine: Arc<meerkat_runtime::MeerkatMachine>,
    workgraph: WorkGraphService,
    schedules: crate::schedule_wiring::AttachedScheduleTools,
    schedule_state: std::path::PathBuf,
}

/// What a launch hands its schedule firing host of its WorkGraph.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handed {
    /// The launch's WorkGraph service, as both gateways hand it.
    TheWorkGraphService,
    /// Nothing: a schedule firing host that knows no WorkGraph.
    NoWorkGraph,
}

impl LaunchedBeforeItsScheduleHost {
    /// Spawn the gateway's schedule firing host over the launch's sessions,
    /// handed `handed` of the launch's WorkGraph. A candidate launch spawns
    /// none, as a gateway's does not.
    async fn with_its_schedule_host(self, handed: Handed) -> Launched {
        let Self {
            host,
            sessions,
            machine,
            workgraph,
            schedules,
            schedule_state,
        } = self;
        let mob_state =
            adopt_schedule_mob_targets(&host, &schedules.service, &schedules.mob_target_registry)
                .await;
        let (schedule_host, watchdog) = spawn_gateway_schedule_host(
            &host,
            mob_state,
            GatewayScheduleHostInputs {
                schedule_service: schedules.service.clone(),
                session_service: Arc::clone(&sessions),
                runtime_adapter: machine,
                schedule_store_path: schedule_state
                    .join(crate::schedule_wiring::SCHEDULE_STORE_FILE),
                firing_host_binding: schedules.firing_host_binding.clone(),
                runnable_host: None,
                workgraph_service: match handed {
                    Handed::TheWorkGraphService => Some(workgraph.clone()),
                    Handed::NoWorkGraph => None,
                },
                owner_id: format!("workgraph-wait-{}", uuid::Uuid::new_v4().simple()),
            },
        )
        .await;
        Launched {
            host,
            sessions,
            workgraph,
            schedules,
            schedule_host,
            watchdog,
        }
    }
}

/// A launch over the state directory of `stored`, whose launch mob is
/// `launch_id`, composed as a gateway composes it up to the spawn of its
/// schedule firing host: the WorkGraph store under the directory scoped to
/// the launch mob, the WorkGraph tools and the schedule tools of the
/// launch's session builder, and the admission's lock beside the store. Its
/// members' model is `model`. A candidate launch gets what a gateway gives
/// one: its schedule tools quiesced.
async fn launched_before_its_schedule_host(
    stored: &StoredHost,
    launch_id: &MobId,
    model: &Arc<Scripted>,
    speaks: Speaks,
) -> LaunchedBeforeItsScheduleHost {
    launched_with_room_before_its_schedule_host(
        stored,
        launch_id,
        model,
        speaks,
        StoredHost::LIVE_SESSIONS,
    )
    .await
}

/// [`launched_before_its_schedule_host`] for a launch whose session service
/// keeps `live_sessions` sessions live at once, where every other launch of
/// the fixture keeps [`StoredHost::LIVE_SESSIONS`]: for a row that seats
/// more members than that in one launch and is not about the limit.
async fn launched_with_room_before_its_schedule_host(
    stored: &StoredHost,
    launch_id: &MobId,
    model: &Arc<Scripted>,
    speaks: Speaks,
    live_sessions: usize,
) -> LaunchedBeforeItsScheduleHost {
    let workgraph =
        crate::workgraph_wiring::open_workgraph_service(stored.state_dir(), launch_id.as_str())
            .expect("the WorkGraph store opens under the state directory");
    let schedule_state = stored.state_dir().join("schedule-state");
    std::fs::create_dir_all(&schedule_state).expect("the schedule state directory");
    let (spec, sessions, machine, (admission_slot, schedules)) =
        stored.spec_over_with_room(live_sessions, |builder| {
            (
                crate::workgraph_wiring::install_workgraph_tools(builder, &workgraph),
                attach_gateway_schedule_tools(
                    builder,
                    &schedule_state,
                    ScheduleFiringRole::for_composition_authority(speaks.authority()),
                )
                .expect("the schedule tools attach"),
            )
        });
    let members_model: Arc<Scripted> = Arc::clone(model);
    let members_model: Arc<dyn LlmClient> = members_model;
    let host = stored
        .bootstrap(
            spec.with_workgraph_service(Some(workgraph.clone()))
                .with_workgraph_admission_slot(admission_slot)
                .with_workgraph_admission_sidecar(stored.state_dir())
                .with_composition_authority(speaks.authority())
                .with_options(MobBootstrapOptions {
                    allow_ephemeral_sessions: false,
                    notify_orchestrator_on_resume: true,
                    default_llm_client: Some(members_model),
                }),
        )
        .await;
    LaunchedBeforeItsScheduleHost {
        host,
        sessions,
        machine,
        workgraph,
        schedules,
        schedule_state,
    }
}

/// [`launched_before_its_schedule_host`], with the gateway's schedule firing
/// host spawned over the launch's sessions and handed the launch's WorkGraph
/// service. A candidate launch has no firing host.
async fn launched(
    stored: &StoredHost,
    launch_id: &MobId,
    model: &Arc<Scripted>,
    speaks: Speaks,
) -> Launched {
    launched_before_its_schedule_host(stored, launch_id, model, speaks)
        .await
        .with_its_schedule_host(Handed::TheWorkGraphService)
        .await
}

/// The session of the member `name` of the mob `mob_id`, as its mob binds
/// it now.
async fn session_of(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
) -> meerkat_core::types::SessionId {
    set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host")
        .resolve_bridge_session_id(&meerkat_mob::AgentIdentity::from(name))
        .await
        .expect("the member's session")
}

/// Seat the member `name` in the mob `mob_id` on the fixture's profile,
/// which has the WorkGraph tools, and answer its session. It is seated
/// turn-driven: it runs no turn of its own at its spawn, so its mob is idle
/// for the unload as soon as it is seated.
async fn seat(host: &UnifiedRuntime, mob_id: &MobId, name: &str) -> meerkat_core::types::SessionId {
    set_of(host)
        .mob_spawn(
            mob_id,
            meerkat_mob::ProfileName::from("worker"),
            meerkat_mob::AgentIdentity::from(name),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            None,
            None,
        )
        .await
        .expect("the member is seated");
    session_of(host, mob_id, name).await
}

/// Ask the mob `mob_id` for one turn of its member `name`, with `said` as
/// the turn's input, and answer the turn the mob started, with the bound its
/// result is read under, or the mob's refusal.
async fn turn_asked(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
    said: &str,
) -> Result<(meerkat_mob::WorkTurnHandle, meerkat_mob::BoundedResultSpec), meerkat_mob::MobError> {
    use meerkat_core::types::{ContentInput, HandlingMode};
    use meerkat_mob::{BoundedResultSpec, WorkOrigin, WorkSpec};

    let handle = set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");
    let spec = BoundedResultSpec::new("turn", 4096).expect("a bounded result spec");
    handle
        .start_work_for_identity_bounded(
            meerkat_mob::AgentIdentity::from(name),
            WorkSpec::new(ContentInput::Text(said.to_string()), WorkOrigin::Internal),
            HandlingMode::Queue,
            spec.clone(),
        )
        .await
        .map(|work| (work, spec))
}

/// One turn of the member `name` of the mob `mob_id`, with `said` as its
/// input, to its end: a call the model makes in it is answered before this
/// returns.
async fn told(host: &UnifiedRuntime, mob_id: &MobId, name: &str, said: &str) {
    let (work, spec) = turn_asked(host, mob_id, name, said)
        .await
        .expect("the member's turn starts");
    tokio::time::timeout(STARTS_WITHIN, work.wait_bounded(spec))
        .await
        .expect("the turn ends within a minute")
        .expect("the turn succeeds");
}

/// Respawn the member `name` of the mob `mob_id` and answer the session its
/// mob binds it in then. A member seated by [`seat`] is a worker of its
/// mob, and a worker's successor gets a session of its own.
async fn respawned(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
) -> meerkat_core::types::SessionId {
    set_of(host)
        .mob_respawn(mob_id, meerkat_mob::AgentIdentity::from(name), None)
        .await
        .expect("the member is respawned");
    session_of(host, mob_id, name).await
}

/// Close the work item `id` of `service`'s realm as the host closes it, at
/// the revision it has.
async fn closed(service: &WorkGraphService, id: &str) {
    let item = service
        .get(
            None,
            None,
            serde_json::from_value(json!(id)).expect("an item id"),
        )
        .await
        .expect("the item is read");
    service
        .close(
            serde_json::from_value(json!({"id": id, "expected_revision": item.revision}))
                .expect("a close request"),
        )
        .await
        .expect("the item is closed");
}

/// The words that have the launch mob's desk write its item.
const WRITE_IN_THE_LAUNCH: &str = "write the item of the launch mob's desk";
/// The words that have the second mob's desk write its item.
const WRITE_IN_THE_SECOND: &str = "write the item of the second mob's desk";
const WRITTEN_IN_THE_LAUNCH: &str = "an item the launch mob's desk wrote";
const WRITTEN_IN_THE_SECOND: &str = "an item the second mob's desk wrote";
const CALL_OF_THE_LAUNCH_DESK: &str = "call-of-the-launch-mobs-desk";
const CALL_OF_THE_SECOND_DESK: &str = "call-of-the-second-mobs-desk";
/// The word a schedule sends the desk of the second mob while its mob is not
/// loaded.
const WORD_FOR_THE_SLEEPING_DESK: &str =
    "a scheduled word for the desk of a mob that is not loaded";

/// The fixture does what the rows of a wait stand on. A member of the
/// launch mob and a member of a second mob each make the call queued for
/// them with their own WorkGraph tools, and each item is in its own mob's
/// realm of the launch's store. The host closes an item of the launch realm.
/// With the second mob not loaded, a word the schedule firing host delivers
/// to its member loads the mob and is exactly one more request to the
/// members' model, which shows the word. A respawned member is in a session
/// of its own. After the launch ended, a candidate launch over the same
/// state directory spawns no schedule firing host.
#[tokio::test(flavor = "multi_thread")]
async fn the_fixtures_members_call_their_own_tools_and_a_word_for_a_sleeping_mob_is_one_request() {
    use meerkat::{
        CreateScheduleRequest, MobTargetBinding, ScheduledMobAction, TargetBinding, TriggerSpec,
    };

    let launch_definition = definition("wait-host");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    assert!(
        launch.schedule_host.is_some(),
        "the schedule firing host spawns over the launch"
    );
    let second = second_mob(&launch.host, definition("wait-second")).await;

    model.on(
        WRITE_IN_THE_LAUNCH,
        CALL_OF_THE_LAUNCH_DESK,
        "workgraph_create",
        json!({ "title": WRITTEN_IN_THE_LAUNCH }),
    );
    model.on(
        WRITE_IN_THE_SECOND,
        CALL_OF_THE_SECOND_DESK,
        "workgraph_create",
        json!({ "title": WRITTEN_IN_THE_SECOND }),
    );
    let launch_desk = seat(&launch.host, &launch_id, "desk").await;
    let second_desk = seat(&launch.host, &second, "desk").await;
    told(&launch.host, &launch_id, "desk", WRITE_IN_THE_LAUNCH).await;
    told(&launch.host, &second, "desk", WRITE_IN_THE_SECOND).await;
    for call in [CALL_OF_THE_LAUNCH_DESK, CALL_OF_THE_SECOND_DESK] {
        let answered = model.first_showing(call).await;
        assert!(
            answered
                .as_ref()
                .is_some_and(|sent| sent.offered.contains_key("workgraph_create")),
            "the model is shown the answer of {call} in a request that offers the tool it \
             called: {answered:?}"
        );
    }

    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let in_the_launch = listed(&launch.workgraph).await;
    let in_the_second = listed(&of_the_second).await;
    assert!(
        in_the_launch.contains(WRITTEN_IN_THE_LAUNCH)
            && !in_the_launch.contains(WRITTEN_IN_THE_SECOND),
        "the launch mob's realm holds its own desk's item alone: {in_the_launch}"
    );
    assert!(
        in_the_second.contains(WRITTEN_IN_THE_SECOND)
            && !in_the_second.contains(WRITTEN_IN_THE_LAUNCH),
        "the second mob's realm holds its own desk's item alone: {in_the_second}"
    );
    let of_the_host = item(&launch.workgraph, "an item the host closes").await;
    closed(&launch.workgraph, &of_the_host).await;

    put_to_sleep(&launch.host, &second).await;
    let mark = model.count();
    launch
        .schedules
        .service
        .create(CreateScheduleRequest {
            name: Some("a word for the desk of a mob that is not loaded".to_string()),
            description: None,
            trigger: TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() + chrono::Duration::seconds(1),
            },
            target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                mob_id: second.to_string(),
                member_id: "desk".to_string(),
                action: ScheduledMobAction::Send {
                    content: meerkat_core::ContentInput::Text(
                        WORD_FOR_THE_SLEEPING_DESK.to_string(),
                    ),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await
        .expect("the schedule is created");
    let woken = model.sent_after(mark, STARTS_WITHIN).await;
    assert_eq!(
        woken.len(),
        1,
        "the word for the desk of the mob that was not loaded is one request to the members' \
         model: {woken:?}"
    );
    assert!(
        woken
            .first()
            .is_some_and(|sent| sent.messages.contains(WORD_FOR_THE_SLEEPING_DESK)),
        "that request shows the scheduled word: {woken:?}"
    );
    assert!(
        transcript_showing(&launch.sessions, &second_desk, WORD_FOR_THE_SLEEPING_DESK)
            .await
            .contains(WORD_FOR_THE_SLEEPING_DESK),
        "the desk of the second mob holds the scheduled word in the session it was seated in"
    );
    assert!(
        known(&launch.host).await.loaded.contains(&second),
        "the word loaded the desk's mob"
    );

    let after_the_respawn = respawned(&launch.host, &launch_id, "desk").await;
    assert_ne!(
        after_the_respawn, launch_desk,
        "a respawned worker is in a session of its own"
    );

    launch.ended(&[]).await;
    let candidate = launched(&stored, &launch_id, &model, Speaks::AsACandidate).await;
    assert!(
        candidate.schedule_host.is_none(),
        "a candidate launch spawns no schedule firing host"
    );
    candidate.ended(&[]).await;
}

// ---- When a member is offered the wait ----

/// The tool that opens a wait on a work item.
const WAIT_TOOL: &str = "workgraph_wait";
/// A WorkGraph tool every member of the fixture's profile is offered,
/// whatever its launch's schedule firing host does.
const CREATE_TOOL: &str = "workgraph_create";

/// Whether a request offered the WorkGraph tool every member has, and the
/// wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Offered {
    create: bool,
    wait: bool,
}

/// What the request of the turn whose input was `word` offered, or nothing
/// when the model was sent no such request within a minute.
async fn offered_in_the_turn_of(model: &Scripted, word: &str) -> Option<Offered> {
    model.first_showing(word).await.map(|sent| Offered {
        create: sent.offered.contains_key(CREATE_TOOL),
        wait: sent.offered.contains_key(WAIT_TOOL),
    })
}

const BEFORE_THE_HOST_STARTED: &str = "before the schedule host started";
const WHILE_THE_HOST_RUNS: &str = "while the schedule host runs";
const AFTER_THE_HOST_CLOSED: &str = "after the schedule host closed";

/// The input of a turn of the desk of the mob called `mob`, taken `when`.
fn a_word_for_the_desk(mob: &str, when: &str) -> String {
    format!("a word for the desk of the {mob} mob {when}")
}

/// A member is offered the wait while its gateway's schedule firing host
/// runs, and only then. A gateway bootstraps its runtime before it spawns
/// that host, so a member can be built before the host exists: such a member
/// of the launch mob, and one of a mob the host serves beside it, are
/// offered the other WorkGraph tools and no wait in a turn they take before
/// the host started, the wait too in a turn they take while it runs, and no
/// wait again in a turn they take after the host closed. Nothing ends a
/// wait opened while no host runs, so none is offered then.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_built_before_the_schedule_host_starts_is_offered_the_wait_only_while_it_runs() {
    let launch_definition = definition("offer-host");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let before =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&before.host, definition("offer-second")).await;
    let mobs = [("launch", &launch_id), ("second", &second)];
    for (mob, mob_id) in mobs {
        seat(&before.host, mob_id, "desk").await;
        told(
            &before.host,
            mob_id,
            "desk",
            &a_word_for_the_desk(mob, BEFORE_THE_HOST_STARTED),
        )
        .await;
    }
    let mut launch = before
        .with_its_schedule_host(Handed::TheWorkGraphService)
        .await;
    let host_started = launch.schedule_host.is_some();
    for (mob, mob_id) in mobs {
        told(
            &launch.host,
            mob_id,
            "desk",
            &a_word_for_the_desk(mob, WHILE_THE_HOST_RUNS),
        )
        .await;
    }
    launch.schedule_host_closed().await;
    for (mob, mob_id) in mobs {
        told(
            &launch.host,
            mob_id,
            "desk",
            &a_word_for_the_desk(mob, AFTER_THE_HOST_CLOSED),
        )
        .await;
    }
    let mut offered = Vec::new();
    let mut expected = Vec::new();
    for (mob, _) in mobs {
        for when in [
            BEFORE_THE_HOST_STARTED,
            WHILE_THE_HOST_RUNS,
            AFTER_THE_HOST_CLOSED,
        ] {
            offered.push((
                mob,
                when,
                offered_in_the_turn_of(&model, &a_word_for_the_desk(mob, when)).await,
            ));
            expected.push((
                mob,
                when,
                Some(Offered {
                    create: true,
                    wait: when == WHILE_THE_HOST_RUNS,
                }),
            ));
        }
    }
    launch.ended(&[&second]).await;

    assert!(
        host_started,
        "the schedule firing host spawns over the launch"
    );
    assert_eq!(
        offered, expected,
        "each desk is offered the wait in the turn it takes while the schedule firing host runs, \
         and in no other"
    );
}

/// A candidate launch offers its members no wait, because on it they take
/// no turn, and it opens none. The launch that speaks for the composition
/// lends its store the timer of its schedule firing host and offers its desk
/// the wait. A candidate launch over the same state directory spawns no
/// schedule firing host, so its store has no timer and a wait asked of it is
/// not opened; and it leaves the mob as that launch's end left it: a turn
/// asked of the same desk there is refused by its stopped mob, and the
/// members' model is sent no request, so nothing is offered.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_offers_its_members_no_wait() {
    const ON_THE_LAUNCH_THAT_SPEAKS: &str =
        "a word for the desk on the launch that speaks for the composition";
    const ON_THE_CANDIDATE: &str = "a word for the desk on the candidate launch";

    let launch_definition = definition("offer-candidate");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let desk = seat(&launch.host, &launch_id, "desk").await;
    told(&launch.host, &launch_id, "desk", ON_THE_LAUNCH_THAT_SPEAKS).await;
    let on_the_launch_that_speaks = offered_in_the_turn_of(&model, ON_THE_LAUNCH_THAT_SPEAKS).await;
    let timer_on_the_launch_that_speaks = launch.workgraph.wait_timer().is_some();
    let waited_for = item(
        &launch.workgraph,
        "an item of the launch realm that stays open",
    )
    .await;
    launch.ended(&[]).await;

    let candidate = launched(&stored, &launch_id, &model, Speaks::AsACandidate).await;
    let candidate_has_a_host = candidate.schedule_host.is_some();
    let timer_on_the_candidate = candidate.workgraph.wait_timer().is_some();
    let wait_on_the_candidate =
        wait_opened_for_the_session(&candidate.workgraph, &waited_for, &desk).await;
    let sent_before_the_candidates_turn = model.count();
    let turn_on_the_candidate = turn_asked(&candidate.host, &launch_id, "desk", ON_THE_CANDIDATE)
        .await
        .map(|_| "a turn started")
        .map_err(|refusal| format!("{refusal:?}"));
    let sent_on_the_candidate: Vec<String> = model
        .sent_after(sent_before_the_candidates_turn, QUIET_FOR)
        .await
        .into_iter()
        .map(|sent| sent.messages)
        .collect();
    candidate.ended(&[]).await;

    assert_eq!(
        on_the_launch_that_speaks,
        Some(Offered {
            create: true,
            wait: true,
        }),
        "the launch that speaks for the composition offers the desk the wait"
    );
    assert!(
        timer_on_the_launch_that_speaks,
        "the store of the launch that speaks for the composition has its schedule firing host's \
         timer"
    );
    assert!(
        !candidate_has_a_host,
        "a candidate launch spawns no schedule firing host"
    );
    assert!(
        !timer_on_the_candidate,
        "the store of a candidate launch has no timer"
    );
    assert_eq!(
        wait_on_the_candidate,
        Err(NO_TIMER.to_string()),
        "a wait asked of the candidate launch's store is not opened"
    );
    assert_eq!(
        turn_on_the_candidate,
        Err("InvalidTransition { from: Stopped, to: Running }".to_string()),
        "a turn asked of the desk on the candidate launch is refused by its stopped mob"
    );
    assert_eq!(
        sent_on_the_candidate,
        Vec::<String>::new(),
        "the members' model is sent no request on the candidate launch, so it is offered nothing"
    );
}

/// A schedule firing host that is handed no WorkGraph ends no wait, so its
/// launch offers none: a member takes a turn while that host runs and is
/// offered the other WorkGraph tools and no wait. Both gateways hand their
/// host the launch's WorkGraph service; this is the launch that does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_host_that_is_handed_no_workgraph_offers_no_wait() {
    const WHILE_THAT_HOST_RUNS: &str =
        "a word for the desk while a schedule host that knows no WorkGraph runs";

    let launch_definition = definition("offer-no-workgraph");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await
            .with_its_schedule_host(Handed::NoWorkGraph)
            .await;
    let host_started = launch.schedule_host.is_some();
    seat(&launch.host, &launch_id, "desk").await;
    told(&launch.host, &launch_id, "desk", WHILE_THAT_HOST_RUNS).await;
    let offered = offered_in_the_turn_of(&model, WHILE_THAT_HOST_RUNS).await;
    launch.ended(&[]).await;

    assert!(
        host_started,
        "the schedule firing host spawns over the launch"
    );
    assert_eq!(
        offered,
        Some(Offered {
            create: true,
            wait: false,
        }),
        "the desk is offered the other WorkGraph tools and no wait"
    );
}

// ---- A wait in a realm the schedule firing host was not handed ----

/// How long after a row opens its wait the wait's deadline passes.
const DEADLINE_AFTER_SECONDS: i64 = 2;
/// What a store answers a wait asked of it while no host lent it a timer.
const NO_TIMER: &str = "no host arms wait deadlines for this store; no wait was opened";

/// Open a wait on the item `id` of `service`'s realm for the session
/// `waiter`, until the item closes, with a deadline
/// [`DEADLINE_AFTER_SECONDS`] from now, the way the wait tool opens it: its
/// deadline armed on the timer a host lent the store. Answers a refusal in
/// the refusal's own words.
async fn wait_opened_for_the_session(
    service: &WorkGraphService,
    id: &str,
    waiter: &meerkat_core::types::SessionId,
) -> Result<(), String> {
    let deadline = chrono::Utc::now() + chrono::Duration::seconds(DEADLINE_AFTER_SECONDS);
    service
        .open_wait_with_timer(
            serde_json::from_value(json!({
                "id": id,
                "until": "closed",
                "deadline_at": deadline.to_rfc3339(),
                "waiter": { "kind": "session", "session_id": waiter.to_string() },
            }))
            .expect("a wait request"),
        )
        .await
        .map(|_| ())
        .map_err(|refusal| refusal.to_string())
}

/// What the turn of a wait that ended at its deadline tells its waiter of
/// the item `id`.
fn told_the_deadline_passed(id: &str) -> String {
    format!(
        "Your wait on work item {id} ended: its deadline passed and the item was still open then."
    )
}

/// The schedule firing host ends a wait of any realm of its launch's store,
/// not only of the realm it was handed. Both gateways hand that host the
/// WorkGraph service of the launch mob. A wait is opened in the realm of a
/// second mob the host serves, for the session of that mob's desk, on an
/// item that stays open. When its deadline passes the desk takes exactly one
/// more turn, in the session it was seated in, and the turn tells it which
/// item's wait ended and that the deadline passed, with the wake's facts.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_in_the_realm_of_a_second_mob_ends_as_one_turn_of_its_waiter() {
    const WAITED_FOR: &str = "an item of the second mob's realm that stays open";

    let launch_definition = definition("wait-realm");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let host_started = launch.schedule_host.is_some();
    let second = second_mob(&launch.host, definition("wait-realm-second")).await;
    let second_desk = seat(&launch.host, &second, "desk").await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let waited_for = item(&of_the_second, WAITED_FOR).await;
    let in_the_launch_realm = listed(&launch.workgraph).await;
    let in_the_second_realm = listed(&of_the_second).await;
    let wake_words = told_the_deadline_passed(&waited_for);

    let mark = model.count();
    let opened = wait_opened_for_the_session(&of_the_second, &waited_for, &second_desk).await;
    let woken = model.sent_after(mark, STARTS_WITHIN).await;
    let in_the_desks_session =
        transcript_showing(&launch.sessions, &second_desk, &wake_words).await;
    launch.ended(&[&second]).await;

    assert!(
        host_started,
        "the schedule firing host spawns over the launch"
    );
    assert!(
        in_the_second_realm.contains(WAITED_FOR) && !in_the_launch_realm.contains(WAITED_FOR),
        "the item waited for is in the second mob's realm and not in the realm the schedule \
         firing host was handed: {in_the_second_realm} / {in_the_launch_realm}"
    );
    assert_eq!(
        opened,
        Ok(()),
        "the wait is opened in the second mob's realm"
    );
    assert_eq!(
        woken.len(),
        1,
        "the wait's end at its deadline is one request to the members' model: {woken:?}"
    );
    let shown: Vec<&str> = [wake_words.as_str(), "Work wait wake: "]
        .into_iter()
        .filter(|words| woken.iter().any(|sent| sent.messages.contains(*words)))
        .collect();
    assert_eq!(
        shown,
        [wake_words.as_str(), "Work wait wake: "],
        "that request tells the desk which item's wait ended and why, with the wake's facts: \
         {woken:?}"
    );
    assert!(
        in_the_desks_session.contains(&wake_words),
        "the desk of the second mob holds the wake in the session it was seated in"
    );
}

/// The control of the row above. A launch whose schedule firing host was
/// handed no WorkGraph lends the store no timer: the same wait, asked of the
/// second mob's realm for the same desk, is not opened, and after the time
/// its deadline would have passed the desk has taken no turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_whose_schedule_host_knows_no_workgraph_opens_no_wait_in_any_realm() {
    let launch_definition = definition("wait-realm-control");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await
            .with_its_schedule_host(Handed::NoWorkGraph)
            .await;
    let host_started = launch.schedule_host.is_some();
    let second = second_mob(&launch.host, definition("wait-realm-control-second")).await;
    let second_desk = seat(&launch.host, &second, "desk").await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let waited_for = item(
        &of_the_second,
        "an item of the second mob's realm that stays open",
    )
    .await;

    let mark = model.count();
    let opened = wait_opened_for_the_session(&of_the_second, &waited_for, &second_desk).await;
    let past_the_deadline = Duration::from_secs(DEADLINE_AFTER_SECONDS.unsigned_abs()) + QUIET_FOR;
    let woken: Vec<String> = model
        .sent_after(mark, past_the_deadline)
        .await
        .into_iter()
        .map(|sent| sent.messages)
        .collect();
    launch.ended(&[&second]).await;

    assert!(
        host_started,
        "the schedule firing host spawns over the launch"
    );
    assert_eq!(
        opened,
        Err(NO_TIMER.to_string()),
        "the wait is not opened: no host lent the store a timer"
    );
    assert_eq!(
        woken,
        Vec::<String>::new(),
        "the desk takes no turn after the time the deadline would have passed"
    );
}

// ---- A wait a member opens with its own tool ----

/// The words that have the desk of the mob called `mob` wait for its item.
fn wait_words(mob: &str) -> String {
    format!("wait for the item of the {mob} mob's desk")
}

/// The id of the call the desk of the mob called `mob` waits with.
fn wait_call(mob: &str) -> String {
    format!("wait-call-of-the-{mob}-mobs-desk")
}

/// What the turn of a wait whose item closed tells its waiter of the item
/// `id`.
fn told_the_item_closed(id: &str) -> String {
    format!("Your wait on work item {id} ended: the item closed.")
}

/// The line that opens the facts of a wake in the prompt a member is sent.
const WAKE_FACTS: &str = "Work wait wake: ";
/// The label of the one-off schedule the wait host arms to carry the wakes
/// it owes members when no fired occurrence is in hand.
const CARRIER_LABEL: &str = "meerkat.workgraph.wait_wake_carrier";

/// The carriers still listed in the launch's schedule store: a carrier is the
/// host's own one-off schedule for one wait's wake to a member, and the host
/// deletes it once its occurrence delivered or the wake ended. A carrier's
/// own run ends after the delivery it made, so this reads until none is
/// listed or a minute passed, and answers the ones still there with the
/// phases of their occurrences.
async fn carriers_that_could_still_fire(launch: &Launched) -> Vec<String> {
    let deadline = tokio::time::Instant::now() + STARTS_WITHIN;
    loop {
        let mut left = Vec::new();
        let schedules = launch
            .schedules
            .service
            .list()
            .await
            .expect("the schedules are listed");
        for schedule in schedules
            .iter()
            .filter(|schedule| schedule.config.labels.contains_key(CARRIER_LABEL))
        {
            let phases: Vec<String> = launch
                .schedules
                .service
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("a carrier's occurrences are listed")
                .iter()
                .map(|occurrence| format!("{:?}", occurrence.phase))
                .collect();
            left.push(format!("{}: {phases:?}", schedule.schedule_id));
        }
        if left.is_empty() || tokio::time::Instant::now() >= deadline {
            return left;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What one desk's wait came to, for the rows of a member's own wait.
#[derive(Debug, PartialEq, Eq)]
struct MembersWait {
    mob: &'static str,
    /// The wait the desk's call opened has the desk as its waiter, as a
    /// member and not as a session.
    waiter_is_the_member: bool,
    /// How many requests the members' model was sent for the wait's end.
    turns_for_the_wake: usize,
    /// One of them tells the desk which item's wait ended and how.
    tells_how_the_wait_ended: bool,
    /// The wake's facts are in the prompt the desk was sent and in its
    /// session.
    carries_the_wakes_facts: bool,
    /// The desk holds the wake in the session it is in.
    in_the_desks_session: bool,
    /// The carriers that could still fire once the wake was delivered.
    carriers_left: Vec<String>,
}

impl MembersWait {
    /// What a desk's wait comes to when the member is woken once.
    fn woken_once(mob: &'static str) -> Self {
        Self {
            mob,
            waiter_is_the_member: true,
            turns_for_the_wake: 1,
            tells_how_the_wait_ended: true,
            carries_the_wakes_facts: true,
            in_the_desks_session: true,
            carriers_left: Vec::new(),
        }
    }
}

/// Have the desk of `mob_id` (called `mob` in the row) wait with its own
/// tool on a new open item of `service`'s realm, with a deadline
/// `deadline_after` away, naming no waiter. Answers the item's id and
/// whether the wait the call opened has the desk as its waiter in owner
/// form.
async fn desk_waits_with_its_own_tool(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &str,
    deadline_after: chrono::Duration,
) -> (String, bool) {
    let id = item(service, &format!("an item the {mob} mob's desk waits for")).await;
    let deadline = chrono::Utc::now() + deadline_after;
    model.on(
        &wait_words(mob),
        &wait_call(mob),
        WAIT_TOOL,
        json!({ "id": id, "until": "closed", "deadline_at": deadline.to_rfc3339() }),
    );
    told(&launch.host, mob_id, "desk", &wait_words(mob)).await;
    // The call's answer as the model was shown it, without the escapes and
    // the spacing of its rendering: it names the waiter as an owner, which
    // is how a member waits, and names no session as one.
    let waiter_is_the_member = model
        .first_showing(&wait_call(mob))
        .await
        .is_some_and(|sent| {
            let answer: String = sent
                .messages
                .chars()
                .filter(|shown| *shown != '\\' && !shown.is_whitespace())
                .collect();
            answer.contains(r#""kind":"owner""#) && !answer.contains(r#""kind":"session""#)
        });
    (id, waiter_is_the_member)
}

/// What the desk of the mob called `mob`, in `session`, was sent after the
/// model's request `mark` for a wait's end that tells it `words`.
async fn desk_woken(
    launch: &Launched,
    model: &Scripted,
    mark: usize,
    words: &str,
    session: &meerkat_core::types::SessionId,
    mob: &'static str,
    waiter_is_the_member: bool,
) -> MembersWait {
    let woken = model.sent_after(mark, STARTS_WITHIN).await;
    let in_the_desks_session = !woken.is_empty()
        && transcript_showing(&launch.sessions, session, words)
            .await
            .contains(words);
    // The facts are part of the prompt the desk was sent, so the session
    // keeps them: a context sent with the request alone would not be there.
    let carries_the_wakes_facts = in_the_desks_session
        && transcript_showing(&launch.sessions, session, WAKE_FACTS)
            .await
            .contains(WAKE_FACTS)
        && woken.iter().any(|sent| sent.messages.contains(WAKE_FACTS));
    MembersWait {
        mob,
        waiter_is_the_member,
        turns_for_the_wake: woken.len(),
        tells_how_the_wait_ended: woken.iter().any(|sent| sent.messages.contains(words)),
        carries_the_wakes_facts,
        in_the_desks_session,
        carriers_left: carriers_that_could_still_fire(launch).await,
    }
}

/// Close the item `id` of `service`'s realm as the host closes it and read
/// what the desk of the mob called `mob`, in `session`, is sent then.
async fn desks_wait_after_the_close(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob: &'static str,
    id: &str,
    session: &meerkat_core::types::SessionId,
    waiter_is_the_member: bool,
) -> MembersWait {
    let mark = model.count();
    closed(service, id).await;
    desk_woken(
        launch,
        model,
        mark,
        &told_the_item_closed(id),
        session,
        mob,
        waiter_is_the_member,
    )
    .await
}

/// A member waits on a work item with its own tool and is woken once when
/// the item closes. The desk of the launch mob and the desk of a second mob
/// the host serves each call the wait tool on an open item of their own
/// mob's realm and name no waiter: the wait is recorded with the member as
/// its waiter. The host closes each item. Each desk then takes exactly one
/// more turn, in the session it is in, and the turn's prompt tells it which
/// item's wait ended and that the item closed, with the wake's facts. No
/// carrier of the wake is left that could fire again.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_waits_with_its_own_tool_takes_one_turn_when_the_item_closes() {
    let launch_definition = definition("member-wait");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("member-wait-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut waits = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        let session = seat(&launch.host, mob_id, "desk").await;
        let (id, waiter_is_the_member) = desk_waits_with_its_own_tool(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            chrono::Duration::hours(1),
        )
        .await;
        waits.push(
            desks_wait_after_the_close(
                &launch,
                &model,
                service,
                mob,
                &id,
                &session,
                waiter_is_the_member,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        waits,
        [
            MembersWait::woken_once("launch"),
            MembersWait::woken_once("second"),
        ],
        "each desk is woken once when the item it waits for closes"
    );
}

/// A member whose mob is not loaded when the item it waits for closes is
/// woken all the same, and only its mob is loaded for it. The desk of a
/// second mob waits with its own tool; its mob and a third mob, in which
/// nobody waits, are then unloaded. The host closes the item. The desk takes
/// exactly one more turn that tells it the item closed, its mob is loaded
/// again, and the third mob stays not loaded.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_of_a_mob_that_is_not_loaded_is_woken_and_only_its_mob_is_loaded() {
    let launch_definition = definition("member-wait-asleep");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("member-wait-asleep-second")).await;
    let third = second_mob(&launch.host, definition("member-wait-asleep-third")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let session = seat(&launch.host, &second, "desk").await;
    seat(&launch.host, &third, "desk").await;
    let (id, waiter_is_the_member) = desk_waits_with_its_own_tool(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        chrono::Duration::hours(1),
    )
    .await;

    put_to_sleep(&launch.host, &second).await;
    put_to_sleep(&launch.host, &third).await;
    let loaded_before_the_close = known(&launch.host).await.loaded;
    let wait = desks_wait_after_the_close(
        &launch,
        &model,
        &of_the_second,
        "second",
        &id,
        &session,
        waiter_is_the_member,
    )
    .await;
    let loaded_after_the_wake = known(&launch.host).await.loaded;
    launch.ended(&[]).await;

    assert!(
        !loaded_before_the_close.contains(&second) && !loaded_before_the_close.contains(&third),
        "neither mob is loaded when the item closes: {loaded_before_the_close:?}"
    );
    assert_eq!(
        wait,
        MembersWait::woken_once("second"),
        "the desk of the mob that was not loaded is woken once"
    );
    assert!(
        loaded_after_the_wake.contains(&second) && !loaded_after_the_wake.contains(&third),
        "the wake loaded the desk's mob and no other: {loaded_after_the_wake:?}"
    );
}

/// A member whose session was replaced between its wait and the wake is
/// woken in the session it is in now. The desk of a second mob waits with
/// its own tool and is then respawned, which gives it a session of its own.
/// The host closes the item. The desk takes exactly one more turn, the wake
/// is in its new session, and the session it waited in holds none.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_whose_session_was_replaced_is_woken_in_the_session_it_is_in() {
    let launch_definition = definition("member-wait-replaced");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("member-wait-replaced-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let waited_in = seat(&launch.host, &second, "desk").await;
    let (id, waiter_is_the_member) = desk_waits_with_its_own_tool(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        chrono::Duration::hours(1),
    )
    .await;
    let is_in = respawned(&launch.host, &second, "desk").await;

    let wait = desks_wait_after_the_close(
        &launch,
        &model,
        &of_the_second,
        "second",
        &id,
        &is_in,
        waiter_is_the_member,
    )
    .await;
    let in_the_session_it_waited_in =
        super::super::mob_entries_tests::transcript(&launch.sessions, &waited_in)
            .await
            .contains(&told_the_item_closed(&id));
    launch.ended(&[&second]).await;

    assert_ne!(
        is_in, waited_in,
        "the respawned desk is in a session of its own"
    );
    assert_eq!(
        wait,
        MembersWait::woken_once("second"),
        "the respawned desk is woken once, in the session it is in"
    );
    assert!(
        !in_the_session_it_waited_in,
        "the session the desk waited in holds no wake"
    );
}

/// A wait whose deadline passes while no launch runs is ended by the next
/// launch, once, and only its waiter's mob is loaded for it. The desk of a
/// second mob waits with its own tool on an item that stays open, with a
/// deadline a few seconds away; a third mob holds a desk that waits for
/// nothing. The launch ends before the deadline. The next launch over the
/// same state directory starts after it: the model is sent exactly one
/// request, the desk's turn that tells it the deadline passed, the second
/// mob is loaded, and the third is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_whose_deadline_passed_between_launches_is_one_turn_of_its_member() {
    const DEADLINE_AFTER_SECONDS: u64 = 8;
    // The next launch starts this long after the wait was opened: past the
    // deadline, which is counted from the desk's call a moment later.
    const NEXT_LAUNCH_AFTER_SECONDS: u64 = 11;

    let launch_definition = definition("member-wait-relaunch");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("member-wait-relaunch-second")).await;
    let third = second_mob(&launch.host, definition("member-wait-relaunch-third")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let session = seat(&launch.host, &second, "desk").await;
    seat(&launch.host, &third, "desk").await;
    let opened_at = tokio::time::Instant::now();
    let (id, waiter_is_the_member) = desk_waits_with_its_own_tool(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        chrono::Duration::seconds(DEADLINE_AFTER_SECONDS.cast_signed()),
    )
    .await;
    launch.ended(&[]).await;
    let ended_before_the_deadline =
        opened_at.elapsed() < Duration::from_secs(DEADLINE_AFTER_SECONDS);

    tokio::time::sleep_until(opened_at + Duration::from_secs(NEXT_LAUNCH_AFTER_SECONDS)).await;
    let mark = model.count();
    let next = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let wait = desk_woken(
        &next,
        &model,
        mark,
        &told_the_deadline_passed(&id),
        &session,
        "second",
        waiter_is_the_member,
    )
    .await;
    let loaded_after_the_wake = known(&next.host).await.loaded;
    next.ended(&[]).await;

    assert!(
        ended_before_the_deadline,
        "the first launch ended before the wait's deadline"
    );
    assert_eq!(
        wait,
        MembersWait::woken_once("second"),
        "the next launch ends the wait as one turn of its member"
    );
    assert!(
        loaded_after_the_wake.contains(&second) && !loaded_after_the_wake.contains(&third),
        "the wake loaded the desk's mob and no other: {loaded_after_the_wake:?}"
    );
}

/// The label that names the wait a carrier carries the wakes of.
const CARRIER_WAIT_LABEL: &str = "meerkat.workgraph.wait_id";

/// One schedule tool call `name` with `args` in a turn of the session
/// `caller`, through `tools`: the text it answers, or its refusal.
async fn schedule_tool_call(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    caller: &meerkat_core::types::SessionId,
    name: &str,
    args: Value,
) -> String {
    let args = serde_json::value::RawValue::from_string(args.to_string())
        .expect("the arguments of a schedule tool call");
    let answer = tools
        .dispatch_with_context(
            meerkat_core::types::ToolCallView {
                id: "schedule-tool-call",
                name,
                args: &args,
            },
            &meerkat_core::ToolDispatchContext::default()
                .with_runtime_identity(caller.clone(), None),
        )
        .await;
    match answer {
        Ok(outcome) => format!("ok: {}", outcome.result.text_content()),
        Err(error) => format!("error: {error:?}"),
    }
}

/// A schedule on the carrier's runnable with a carrier's labels, written
/// with host authority as the host arms one: no wait stands behind it and it
/// is due at `due`.
async fn a_carrier_the_host_writes(
    service: &meerkat::ScheduleService,
    due: chrono::DateTime<chrono::Utc>,
) -> meerkat::Schedule {
    let wait_id = uuid::Uuid::new_v4();
    service
        .create(meerkat::CreateScheduleRequest {
            name: Some(format!("workgraph wait wake {wait_id}")),
            description: None,
            trigger: meerkat::TriggerSpec::Once { due_at_utc: due },
            target: meerkat::TargetBinding::host_runnable(meerkat::HostRunnableTargetBinding {
                runnable: meerkat::HostRunnableName::parse(
                    meerkat::surface::WORKGRAPH_WAIT_CARRIER_RUNNABLE,
                )
                .expect("the carrier's runnable"),
                params: None,
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::from([
                (CARRIER_LABEL.to_string(), "true".to_string()),
                (CARRIER_WAIT_LABEL.to_string(), wait_id.to_string()),
            ]),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await
        .expect("the host writes a schedule on the carrier's runnable")
}

/// An ordinary schedule aimed at the desk of the mob `mob_id`, written with
/// host authority and due at `due`.
async fn a_word_for_the_desk_the_host_writes(
    service: &meerkat::ScheduleService,
    mob_id: &MobId,
    due: chrono::DateTime<chrono::Utc>,
) -> meerkat::Schedule {
    service
        .create(meerkat::CreateScheduleRequest {
            name: Some("a word for the desk".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Once { due_at_utc: due },
            target: meerkat::TargetBinding::Mob(Box::new(meerkat::MobTargetBinding::Member {
                mob_id: mob_id.to_string(),
                member_id: "desk".to_string(),
                action: meerkat::ScheduledMobAction::Send {
                    content: meerkat_core::ContentInput::Text("Check in.".into()),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await
        .expect("the host writes a schedule aimed at the desk")
}

/// A carrier of a wait's wake is the host's own schedule, and it is on no
/// member's schedule tools. The launch's schedule firing host, handed the
/// launch's WorkGraph, keeps the carrier's runnable as the host's own on the
/// launch's schedule service. A schedule on that runnable with a carrier's
/// labels is then written with host authority, as the host arms one (no wait
/// stands behind it and it is due a day on, so nothing fires in the row),
/// beside an ordinary schedule aimed at the launch mob's desk. Through the
/// agents' schedule tools the composition installs over that service (without
/// the firing host's gate), in a turn of the desk: the list shows the
/// ordinary schedule and not the carrier, and every verb that reads, changes
/// or ends a schedule by its id answers the carrier's id exactly as it
/// answers an id no schedule holds. Read with host authority afterwards, the
/// carrier is as it was.
///
/// The desk is a member of the launch mob, the host's default mob. Two
/// things keep the carrier from its tools: the host's class in Core's
/// schedule tools, and Meta's own audience at the gate above them. This row
/// drives the whole composition and so holds the two together; the row after
/// it holds Meta's audience by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_carrier_of_a_waits_wake_is_on_no_members_schedule_tools() {
    let launch_definition = definition("carrier-hidden");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let desk = seat(&launch.host, &launch_id, "desk").await;
    let service = &launch.schedules.service;

    let a_day_on = chrono::Utc::now() + chrono::Duration::days(1);
    let carrier = a_carrier_the_host_writes(service, a_day_on).await;
    let beside = a_word_for_the_desk_the_host_writes(service, &launch_id, a_day_on).await;
    let carrier_id = carrier.schedule_id.to_string();
    let beside_id = beside.schedule_id.to_string();
    let no_schedule = meerkat::ScheduleId::new().to_string();

    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        service.clone(),
        launch.schedules.mob_target_registry.clone(),
    );
    let listed = schedule_tool_call(&tools, &desk, "meerkat_schedule_list", json!({})).await;
    let mut answered_apart = Vec::new();
    for verb in [
        "meerkat_schedule_get",
        "meerkat_schedule_occurrences",
        "meerkat_schedule_update",
        "meerkat_schedule_pause",
        "meerkat_schedule_resume",
        "meerkat_schedule_delete",
    ] {
        let asked = |id: &str| {
            if verb == "meerkat_schedule_update" {
                json!({ "schedule_id": id, "name": "renamed by its id" })
            } else {
                json!({ "schedule_id": id })
            }
        };
        let of_the_carrier = schedule_tool_call(&tools, &desk, verb, asked(&carrier_id))
            .await
            .replace(&carrier_id, "<schedule>");
        let of_no_schedule = schedule_tool_call(&tools, &desk, verb, asked(&no_schedule))
            .await
            .replace(&no_schedule, "<schedule>");
        if of_the_carrier != of_no_schedule {
            answered_apart.push(format!(
                "{verb}: the carrier [{of_the_carrier}], an id no schedule holds [{of_no_schedule}]"
            ));
        }
    }
    let after = service
        .get(&carrier.schedule_id)
        .await
        .expect("the host reads its carrier");
    launch.ended(&[]).await;

    assert!(
        listed.contains(&beside_id),
        "the desk's list shows the schedule aimed at it: {listed}"
    );
    assert!(
        !listed.contains(&carrier_id),
        "the desk's list shows the host's carrier: {listed}"
    );
    assert_eq!(
        answered_apart,
        Vec::<String>::new(),
        "a verb answers the carrier's id apart from an id no schedule holds"
    );
    assert_eq!(
        (after.phase, after.revision),
        (carrier.phase, carrier.revision),
        "no call of the desk's tools changed or ended the carrier"
    );
}

/// Tools under a gate that take every call as it comes: they keep the
/// schedule id each call names and answer one canned text.
struct ToolsUnderTheGate {
    answer: Value,
    named: Mutex<Vec<String>>,
}

#[async_trait]
impl meerkat_core::AgentToolDispatcher for ToolsUnderTheGate {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        Vec::new().into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let named = serde_json::from_str::<Value>(call.args.get())
            .ok()
            .and_then(|args| {
                args.get("schedule_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });
        if let Some(named) = named {
            held(&self.named).push(named);
        }
        Ok(meerkat_core::types::ToolResult::new(
            call.id.to_string(),
            self.answer.to_string(),
            false,
        )
        .into())
    }
}

/// Meta's own audience hides a carrier of a wait's wake from every member,
/// a member of the default mob included, to which a schedule that names no
/// mob is otherwise shown. The host writes a carrier (due a day on, no wait
/// behind it) beside an ordinary schedule aimed at the launch mob's desk.
/// The launch's registry adopts the host's mobs with the launch mob as its
/// default mob, as a gateway composition does (the fixture's
/// `adopt_schedule_mob_targets`), so without the audience's arm for the wait
/// host's runnables a carrier, which names no mob, would be shown to this
/// desk. Asked for a turn of that desk, the launch's audience hides the
/// carrier and does not hide the other.
///
/// The gate of the agents' schedule tools asks the audience in three places,
/// and the row drives each with that audience over tools that would answer
/// whatever they are asked, so nothing below the gate keeps the carrier
/// back. By its id: no call that names the carrier's id reaches the tools
/// (the gate answers the carrier as absent and asks them about another id),
/// and a read of the other reaches them under its own id. In the list: the
/// gate's list holds the other and not the carrier (the list is Core's own
/// under the gate's visible set, and Core's class leaves a carrier out as
/// well). At a write's receipt: a receipt that names the carrier as it is
/// stored is answered without its target, and one that names the other
/// keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn metas_audience_hides_a_carrier_of_a_waits_wake_from_the_default_mobs_members() {
    use crate::console_schedules::AgentScheduleAudience as _;

    let launch_definition = definition("carrier-audience");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let desk = seat(&launch.host, &launch_id, "desk").await;
    let service = &launch.schedules.service;

    let a_day_on = chrono::Utc::now() + chrono::Duration::days(1);
    let carrier = a_carrier_the_host_writes(service, a_day_on).await;
    let beside = a_word_for_the_desk_the_host_writes(service, &launch_id, a_day_on).await;
    let carrier_id = carrier.schedule_id.to_string();
    let beside_id = beside.schedule_id.to_string();

    let audience = launch.schedules.mob_target_registry.clone();
    let a_turn_of_the_desk =
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(desk.clone(), None);
    let hidden = (
        audience.hides(&carrier, &a_turn_of_the_desk).await,
        audience.hides(&beside, &a_turn_of_the_desk).await,
    );

    let gate_over = |answer: Value| {
        let tools = Arc::new(ToolsUnderTheGate {
            answer,
            named: Mutex::new(Vec::new()),
        });
        let gate: Arc<dyn meerkat_core::AgentToolDispatcher> = Arc::new(
            crate::console_schedules::ConsoleScheduleToolGate::new(tools.clone(), service.clone())
                .with_audience(Arc::new(audience.clone())),
        );
        (tools, gate)
    };

    let (tools, gate) = gate_over(json!({}));
    for id in [&carrier_id, &beside_id] {
        schedule_tool_call(
            &gate,
            &desk,
            "meerkat_schedule_get",
            json!({ "schedule_id": id }),
        )
        .await;
    }
    let read_by_id = held(&tools.named).clone();
    let listed = schedule_tool_call(&gate, &desk, "meerkat_schedule_list", json!({})).await;

    let mut receipts_keep_their_target = Vec::new();
    for schedule in [&carrier, &beside] {
        let receipt = json!({
            "schedule_id": schedule.schedule_id.to_string(),
            "revision": serde_json::to_value(schedule.revision).expect("a revision"),
            "changed": { "kind": "created" },
            "target": serde_json::to_value(&schedule.target).expect("a target"),
        });
        let (_, gate) = gate_over(receipt);
        let answered = schedule_tool_call(
            &gate,
            &desk,
            "meerkat_schedule_create",
            json!({ "name": "a write the tools under the gate take" }),
        )
        .await;
        receipts_keep_their_target.push(answered.contains("\"target\""));
    }
    launch.ended(&[]).await;

    assert_eq!(
        hidden,
        (true, false),
        "the audience hides the carrier from the default mob's desk, and not the schedule aimed \
         at that desk"
    );
    assert!(
        !read_by_id.contains(&carrier_id),
        "a read of the carrier by its id reaches the tools under no call that names it: \
         {read_by_id:?}"
    );
    assert!(
        read_by_id.contains(&beside_id),
        "a read of the schedule aimed at the desk reaches the tools under its own id: \
         {read_by_id:?}"
    );
    assert!(
        listed.contains(&beside_id) && !listed.contains(&carrier_id),
        "the gate's list holds the schedule aimed at the desk and not the carrier: {listed}"
    );
    assert_eq!(
        receipts_keep_their_target,
        [false, true],
        "a receipt that names the carrier is answered without its target, one that names the \
         schedule aimed at the desk keeps it"
    );
}

// What the launch's schedule mob host answers when the wait host asks whether
// it holds the mob of a member: the launch mob's lane and the lanes of the
// host's other mobs, as a launch composes them, over a host that stands in
// for the host of the mob set.

use meerkat::surface::MobIdentityHolding;

/// The host under the launch's wrappers in the rows of that question: it
/// answers `answer` and counts the questions it was asked. It takes no
/// delivery: it counts the mob targets and the identity targets it was
/// asked to deliver, refuses the first and answers the second as not its
/// identity. Asked to resolve an identity it answers its own session, and
/// asked to redeliver a recorded dispatch it answers that it found the
/// earlier admission; it counts each of those too.
struct HostUnderTheWrappers {
    answer: MobIdentityHolding,
    asked: std::sync::atomic::AtomicUsize,
    /// How often the wrappers asked this host to deliver a mob target.
    asked_to_deliver: std::sync::atomic::AtomicUsize,
    /// How often the wrappers asked this host to deliver an identity target.
    asked_to_deliver_an_identity: std::sync::atomic::AtomicUsize,
    /// The session this host resolves every identity to.
    session: meerkat_core::types::SessionId,
    /// How often the wrappers asked this host to resolve an identity.
    resolved: std::sync::atomic::AtomicUsize,
    /// How often the wrappers asked this host to redeliver a mob target.
    redelivered_mob_targets: std::sync::atomic::AtomicUsize,
    /// How often the wrappers asked this host to redeliver an identity
    /// target.
    redelivered_identity_targets: std::sync::atomic::AtomicUsize,
}

impl HostUnderTheWrappers {
    fn answering(answer: MobIdentityHolding) -> Arc<Self> {
        Arc::new(Self {
            answer,
            asked: std::sync::atomic::AtomicUsize::new(0),
            asked_to_deliver: std::sync::atomic::AtomicUsize::new(0),
            asked_to_deliver_an_identity: std::sync::atomic::AtomicUsize::new(0),
            session: meerkat_core::types::SessionId::new(),
            resolved: std::sync::atomic::AtomicUsize::new(0),
            redelivered_mob_targets: std::sync::atomic::AtomicUsize::new(0),
            redelivered_identity_targets: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// How often the wrappers asked this host.
    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// How often the wrappers asked this host to deliver a mob target and
    /// an identity target.
    fn asked_to_deliver(&self) -> (usize, usize) {
        (
            self.asked_to_deliver
                .load(std::sync::atomic::Ordering::SeqCst),
            self.asked_to_deliver_an_identity
                .load(std::sync::atomic::Ordering::SeqCst),
        )
    }

    /// How often the wrappers asked this host to resolve an identity, to
    /// redeliver a mob target and to redeliver an identity target.
    fn handed_on(&self) -> (usize, usize, usize) {
        let read = |count: &std::sync::atomic::AtomicUsize| {
            count.load(std::sync::atomic::Ordering::SeqCst)
        };
        (
            read(&self.resolved),
            read(&self.redelivered_mob_targets),
            read(&self.redelivered_identity_targets),
        )
    }
}

#[async_trait]
impl meerkat::surface::SurfaceScheduleMobHost for HostUnderTheWrappers {
    async fn probe_mob_target(
        &self,
        _binding: &meerkat::MobTargetBinding,
    ) -> Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::InvalidSchedule(
            "the rows ask this host for no probe".to_string(),
        ))
    }

    async fn deliver_mob_target(
        &self,
        _occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _binding: &meerkat::MobTargetBinding,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        self.asked_to_deliver
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(meerkat::ScheduleDomainError::InvalidSchedule(
            "the rows ask this host for no delivery".to_string(),
        ))
    }

    async fn deliver_identity_target(
        &self,
        _occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _binding: &meerkat::IdentityTargetBinding,
    ) -> Result<Option<meerkat::DeliveryDispatch>, meerkat::ScheduleDomainError> {
        self.asked_to_deliver_an_identity
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(None)
    }

    async fn identity_holding(
        &self,
        _binding: &meerkat::IdentityTargetBinding,
    ) -> MobIdentityHolding {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.answer
    }

    async fn resolve_identity_target(
        &self,
        _binding: &meerkat::IdentityTargetBinding,
    ) -> Result<Option<meerkat_core::types::SessionId>, meerkat::ScheduleDomainError> {
        self.resolved
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(self.session.clone()))
    }

    async fn deliver_existing_mob_target(
        &self,
        occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _binding: &meerkat::MobTargetBinding,
        _existing: meerkat::ExistingDelivery,
    ) -> Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError> {
        self.redelivered_mob_targets
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(meerkat::ExistingDeliveryAnswer::Dispatch(
            meerkat::surface::immediate_completed_dispatch(occurrence, None),
        ))
    }

    async fn deliver_existing_identity_target(
        &self,
        occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _binding: &meerkat::IdentityTargetBinding,
        _existing: meerkat::ExistingDelivery,
    ) -> Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError> {
        self.redelivered_identity_targets
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(meerkat::ExistingDeliveryAnswer::Dispatch(
            meerkat::surface::immediate_completed_dispatch(occurrence, None),
        )))
    }
}

/// A wake addressed to `identity`, as the wait host addresses one.
fn wake_addressed_to(identity: String) -> meerkat::IdentityTargetBinding {
    meerkat::IdentityTargetBinding::resumable(
        identity,
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::ContentInput::Text("a wait ended".to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    )
}

/// A wake addressed to the desk of the mob `mob_id`.
fn wake_of_the_desk_of(mob_id: &str) -> meerkat::IdentityTargetBinding {
    wake_addressed_to(meerkat::surface::mob_member_schedule_identity(
        &meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: "desk".to_string(),
        },
    ))
}

/// The schedule mob host of `host`'s launch, as the launch composes it, over
/// `under` in place of the host of the mob set.
fn launch_mob_host(
    host: &UnifiedRuntime,
    under: &Arc<HostUnderTheWrappers>,
) -> Arc<dyn meerkat::surface::SurfaceScheduleMobHost> {
    let under: Arc<HostUnderTheWrappers> = Arc::clone(under);
    crate::schedule_wiring::launch_mob_host_over(
        under,
        host.mob_handle(),
        None,
        Some(host.mob_resolver()),
        None,
    )
}

/// The launch's schedule mob host answers that it holds the mob of a member
/// of the launch mob and of a member of a second mob the host serves, and
/// asks the host under it about neither: a wrapper answers from its own set
/// first.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_holds_the_mobs_its_own_set_serves() {
    let launch_definition = definition("holding-held");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&launch.host, definition("holding-held-second")).await;
    seat(&launch.host, &launch_id, "desk").await;
    seat(&launch.host, &second, "desk").await;
    let under = HostUnderTheWrappers::answering(MobIdentityHolding::NotHeldHere);
    let mob_host = launch_mob_host(&launch.host, &under);

    let of_the_launch_mob = mob_host
        .identity_holding(&wake_of_the_desk_of(launch_id.as_str()))
        .await;
    let of_the_second_mob = mob_host
        .identity_holding(&wake_of_the_desk_of(second.as_str()))
        .await;
    let asked_under = under.asked();
    shut_down(&launch.host, &[&second]).await;

    assert_eq!(
        (of_the_launch_mob, of_the_second_mob, asked_under),
        (
            MobIdentityHolding::HeldHere,
            MobIdentityHolding::HeldHere,
            0
        ),
        "the launch's mob host holds the launch mob and the second mob, and asks no other host"
    );
}

/// A mob the host holds stored and has not loaded is held, and the question
/// loads nothing: the second mob is unloaded, the launch's schedule mob host
/// answers that it holds it, the mob is still not loaded afterwards, and the
/// host under the wrappers was not asked.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_holds_a_mob_that_is_not_loaded_and_loads_nothing() {
    let launch_definition = definition("holding-asleep");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&launch.host, definition("holding-asleep-second")).await;
    seat(&launch.host, &second, "desk").await;
    put_to_sleep(&launch.host, &second).await;
    let under = HostUnderTheWrappers::answering(MobIdentityHolding::NotHeldHere);
    let mob_host = launch_mob_host(&launch.host, &under);

    let loaded_before = known(&launch.host).await.loaded;
    let of_the_sleeping_mob = mob_host
        .identity_holding(&wake_of_the_desk_of(second.as_str()))
        .await;
    let loaded_after = known(&launch.host).await.loaded;
    let asked_under = under.asked();
    shut_down(&launch.host, &[]).await;

    assert!(
        !loaded_before.contains(&second),
        "the second mob is not loaded when the question is asked: {loaded_before:?}"
    );
    assert_eq!(
        (of_the_sleeping_mob, asked_under),
        (MobIdentityHolding::HeldHere, 0),
        "the launch's mob host holds the mob that is not loaded, and asks no other host"
    );
    assert_eq!(
        loaded_after, loaded_before,
        "the question loaded a mob: {loaded_after:?}"
    );
}

/// A mob the launch's own set does not know is the host's under the
/// wrappers to answer, and its answer is passed on as it is: held here, not
/// held here, cannot say. So is its answer for an identity that names no
/// member of a mob. Each question is asked of that host once.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_passes_on_the_answer_for_a_mob_its_own_set_does_not_know() {
    let launch_definition = definition("holding-unknown");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&launch.host, definition("holding-unknown-second")).await;
    let no_mob_of_the_host = format!("mob-workgraph-no-mob-{}", uuid::Uuid::new_v4().simple());

    let mut passed_on = Vec::new();
    for answer in [
        MobIdentityHolding::HeldHere,
        MobIdentityHolding::NotHeldHere,
        MobIdentityHolding::CannotSay,
    ] {
        let under = HostUnderTheWrappers::answering(answer);
        let mob_host = launch_mob_host(&launch.host, &under);
        let of_a_mob_no_one_knows = mob_host
            .identity_holding(&wake_of_the_desk_of(&no_mob_of_the_host))
            .await;
        let of_no_mob_member = mob_host
            .identity_holding(&wake_addressed_to("desk".to_string()))
            .await;
        passed_on.push((of_a_mob_no_one_knows, of_no_mob_member, under.asked()));
    }
    shut_down(&launch.host, &[&second]).await;

    assert_eq!(
        passed_on,
        [
            (
                MobIdentityHolding::HeldHere,
                MobIdentityHolding::HeldHere,
                2
            ),
            (
                MobIdentityHolding::NotHeldHere,
                MobIdentityHolding::NotHeldHere,
                2
            ),
            (
                MobIdentityHolding::CannotSay,
                MobIdentityHolding::CannotSay,
                2
            ),
        ],
        "the answer of the host under the wrappers is passed on as it is, asked once each"
    );
}

/// Where the launch's own set cannot be read, its schedule mob host never
/// answers that a mob is not held here. With the runtime's table of the
/// host's other mobs gone, a second mob's member is answered "cannot say"
/// when the host under the wrappers says not held here or cannot say, and
/// "held here" when that host holds the mob.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_cannot_say_where_its_own_set_cannot_be_read() {
    let launch_definition = definition("holding-unread");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&launch.host, definition("holding-unread-second")).await;

    let mut answered = Vec::new();
    for answer in [
        MobIdentityHolding::NotHeldHere,
        MobIdentityHolding::CannotSay,
        MobIdentityHolding::HeldHere,
    ] {
        let under = HostUnderTheWrappers::answering(answer);
        let unread: Arc<HostUnderTheWrappers> = Arc::clone(&under);
        let mob_host = crate::schedule_wiring::launch_mob_host_over(
            unread,
            launch.host.mob_handle(),
            None,
            Some(launch.host.mob_resolver().whose_runtime_is_gone_in_tests()),
            None,
        );
        answered.push(
            mob_host
                .identity_holding(&wake_of_the_desk_of(second.as_str()))
                .await,
        );
    }
    shut_down(&launch.host, &[&second]).await;

    assert_eq!(
        answered,
        [
            MobIdentityHolding::CannotSay,
            MobIdentityHolding::CannotSay,
            MobIdentityHolding::HeldHere,
        ],
        "a set that cannot be read is never answered as a mob that is not held here"
    );
}

/// The carriers the launch's schedule store lists, each with the time its
/// one-off trigger is due.
async fn carriers_with_their_due_times(
    launch: &Launched,
) -> Vec<(String, Option<chrono::DateTime<chrono::Utc>>)> {
    launch
        .schedules
        .service
        .list()
        .await
        .expect("the schedules are listed")
        .iter()
        .filter(|schedule| schedule.config.labels.contains_key(CARRIER_LABEL))
        .map(|schedule| {
            let due = match &schedule.trigger {
                meerkat::TriggerSpec::Once { due_at_utc } => Some(*due_at_utc),
                _ => None,
            };
            (schedule.schedule_id.to_string(), due)
        })
        .collect()
}

/// Whether a row reads the host's mobs once before a wait ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HostsMobs {
    /// The host's quarantined mobs are read, as `meta/status` reads them:
    /// the first read of the mobs' stores, after which the mob host under
    /// the launch's wrappers knows every mob it has from before.
    ReadOnce,
    /// The row makes no read of them before the wait ends.
    NotRead,
}

/// What a wait for the desk of a mob no host holds left behind.
struct WaitForNoMobOfTheHost {
    opened: Result<(), String>,
    /// The quarantined mobs the read named, when the row made it.
    quarantined: Option<Result<usize, String>>,
    turns: usize,
    deadline: chrono::DateTime<chrono::Utc>,
    carriers: Vec<(String, Option<chrono::DateTime<chrono::Utc>>)>,
}

impl WaitForNoMobOfTheHost {
    /// Whether the wait's one carrier is due more than a day after the
    /// wait's deadline: armed for the wake's age, not for a redelivery.
    fn left_to_age(&self) -> bool {
        let long_after = self.deadline + chrono::Duration::days(1);
        self.carriers.len() == 1 && self.carriers[0].1.is_some_and(|due| due > long_after)
    }
}

/// A launch that serves a second mob. A wait is opened in the launch mob's
/// realm for the desk of a mob id no record names, with a deadline an hour
/// away, and the host closes the item: the wake is owed to a member of a mob
/// no host holds. Read until the wait's one carrier is due long after the
/// deadline, or a minute passed.
async fn a_wait_for_the_desk_of_no_mob_of_the_host(
    slug: &str,
    hosts_mobs: HostsMobs,
) -> WaitForNoMobOfTheHost {
    let launch_definition = definition(slug);
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition(&format!("{slug}-second"))).await;
    seat(&launch.host, &second, "desk").await;
    let no_mob_of_the_host = format!("mob-workgraph-no-mob-{}", uuid::Uuid::new_v4().simple());
    let quarantined = match hosts_mobs {
        HostsMobs::ReadOnce => Some(
            launch
                .host
                .quarantined_mobs()
                .await
                .map(|mobs| mobs.len())
                .map_err(|refusal| refusal.to_string()),
        ),
        HostsMobs::NotRead => None,
    };

    let id = item(
        &launch.workgraph,
        "an item a member of no mob of the host waits for",
    )
    .await;
    let deadline = chrono::Utc::now() + chrono::Duration::hours(1);
    let mark = model.count();
    let opened = launch
        .workgraph
        .open_wait_with_timer(
            serde_json::from_value(json!({
                "id": id,
                "until": "closed",
                "deadline_at": deadline.to_rfc3339(),
                "waiter": {
                    "kind": "owner",
                    "owner_key": {
                        "kind": "agent",
                        "id": format!("mob/{no_mob_of_the_host}/agent/desk"),
                    },
                },
            }))
            .expect("a wait request"),
        )
        .await
        .map(|_| ())
        .map_err(|refusal| refusal.to_string());
    closed(&launch.workgraph, &id).await;

    let mut left = WaitForNoMobOfTheHost {
        opened,
        quarantined,
        turns: 0,
        deadline,
        carriers: Vec::new(),
    };
    let until = tokio::time::Instant::now() + STARTS_WITHIN;
    loop {
        left.carriers = carriers_with_their_due_times(&launch).await;
        if left.left_to_age() || tokio::time::Instant::now() >= until {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    left.turns = model.sent_after(mark, QUIET_FOR).await.len();
    launch.ended(&[&second]).await;
    left
}

/// A wait whose waiter is a member of a mob no host holds is not delivered
/// and is left to age. The host's mobs were read once (the read
/// `meta/status` makes), so the mob host under the launch's wrappers knows
/// every mob it has from before. The launch's schedule mob host then answers
/// the wait host that the mob is not held here: no member takes a turn, and
/// the wait's carrier is armed once more for a time long after the wait's
/// deadline (the host's own age for an owner no host finds), not for the
/// next redelivery. The end of the wake at that age is Core's row: no clock
/// of a Meta row reaches it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_of_a_member_whose_mob_no_host_holds_is_left_to_age() {
    let left =
        a_wait_for_the_desk_of_no_mob_of_the_host("holding-nowhere", HostsMobs::ReadOnce).await;

    assert_eq!(left.opened, Ok(()), "the wait is opened");
    assert_eq!(
        left.quarantined,
        Some(Ok(0)),
        "the host's mobs are read once, and none is quarantined"
    );
    assert_eq!(left.turns, 0, "a member took a turn for the wake");
    assert!(
        left.left_to_age(),
        "the wait's one carrier is armed for the wake's age, long after the deadline {}: {:?}",
        left.deadline,
        left.carriers
    );
}

/// The row above without the row's own read of the host's mobs before the
/// wait ends: whatever else of the launch read them is the launch's.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_of_a_member_whose_mob_no_host_holds_is_left_to_age_before_the_hosts_mobs_are_read()
{
    let left =
        a_wait_for_the_desk_of_no_mob_of_the_host("holding-nowhere-unread", HostsMobs::NotRead)
            .await;

    assert_eq!(left.opened, Ok(()), "the wait is opened");
    assert_eq!(left.turns, 0, "a member took a turn for the wake");
    assert!(
        left.left_to_age(),
        "the wait's one carrier is armed for the wake's age, long after the deadline {}: {:?}",
        left.deadline,
        left.carriers
    );
}

/// The schedules on the wait runnable, read with host authority: the timers
/// of the waits the launch's schedule service holds.
async fn wait_timers(launch: &Launched) -> Vec<meerkat::Schedule> {
    launch
        .schedules
        .service
        .list()
        .await
        .expect("the schedules are listed")
        .into_iter()
        .filter(|schedule| {
            matches!(
                &schedule.target,
                meerkat::TargetBinding::HostRunnable(binding)
                    if binding.runnable.as_str() == meerkat::surface::WORKGRAPH_WAIT_RUNNABLE
            )
        })
        .collect()
}

/// The one timer the host armed since `before` was read, or how many it
/// armed in its place.
async fn timer_armed_since(
    launch: &Launched,
    before: &[meerkat::Schedule],
) -> Result<meerkat::Schedule, String> {
    let mut armed: Vec<meerkat::Schedule> = wait_timers(launch)
        .await
        .into_iter()
        .filter(|timer| {
            before
                .iter()
                .all(|earlier| earlier.schedule_id != timer.schedule_id)
        })
        .collect();
    match (armed.pop(), armed.len()) {
        (Some(timer), 0) => Ok(timer),
        (found, others) => Err(format!(
            "{} timers were armed for the wait",
            others + usize::from(found.is_some())
        )),
    }
}

/// The timer of a work item wait is the host's own schedule, as the carrier
/// of its wake is, and it is on no member's schedule tools: not on those of
/// a member of the wait's own mob, and not on another mob's. The desk of the
/// launch mob and the desk of a second mob the host serves each wait with
/// their own tool on an item of their own mob's realm, with a deadline an
/// hour away, so each wait has its timer (the one schedule on the wait
/// runnable the host armed during the desk's call) and nothing fires in the
/// row. Through the agents' schedule tools the composition installs over the
/// launch's schedule service, in a turn of each desk: the desk's list holds
/// neither the timer of its own wait nor the timer of the other mob's, and
/// every verb that reads, changes or ends a schedule by its id answers each
/// timer's id exactly as it answers an id no schedule holds. Read with host
/// authority afterwards, both timers are as they were.
///
/// A timer is the host's to keep: no member's pause or delete stops the
/// deadline of a wait, its own wait's included.
#[tokio::test(flavor = "multi_thread")]
async fn a_waits_timer_is_on_no_members_schedule_tools() {
    let launch_definition = definition("timer-audience");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("timer-audience-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut desks = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        let session = seat(&launch.host, mob_id, "desk").await;
        let before = wait_timers(&launch).await;
        let (_, waiter_is_the_member) = desk_waits_with_its_own_tool(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            chrono::Duration::hours(1),
        )
        .await;
        let timer = timer_armed_since(&launch, &before).await;
        desks.push((mob, session, waiter_is_the_member, timer));
    }
    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        launch.schedules.service.clone(),
        launch.schedules.mob_target_registry.clone(),
    );
    let waited: Vec<(&str, bool, bool)> = desks
        .iter()
        .map(|(mob, _, waiter_is_the_member, timer)| (*mob, *waiter_is_the_member, timer.is_ok()))
        .collect();
    let no_schedule = meerkat::ScheduleId::new().to_string();
    let mut shown = Vec::new();
    for (mob, desk, _, _) in &desks {
        let listed = schedule_tool_call(&tools, desk, "meerkat_schedule_list", json!({})).await;
        for (of, _, _, timer) in &desks {
            let Ok(timer) = timer else { continue };
            let id = timer.schedule_id.to_string();
            if listed.contains(&id) {
                shown.push(format!(
                    "the {mob} mob's desk lists the timer of the {of} mob's wait"
                ));
            }
            for verb in [
                "meerkat_schedule_get",
                "meerkat_schedule_occurrences",
                "meerkat_schedule_update",
                "meerkat_schedule_pause",
                "meerkat_schedule_resume",
                "meerkat_schedule_delete",
            ] {
                let asked = |id: &str| {
                    if verb == "meerkat_schedule_update" {
                        json!({ "schedule_id": id, "name": "renamed by its id" })
                    } else {
                        json!({ "schedule_id": id })
                    }
                };
                let of_the_timer = schedule_tool_call(&tools, desk, verb, asked(&id))
                    .await
                    .replace(&id, "<schedule>");
                let of_no_schedule = schedule_tool_call(&tools, desk, verb, asked(&no_schedule))
                    .await
                    .replace(&no_schedule, "<schedule>");
                if of_the_timer != of_no_schedule {
                    shown.push(format!(
                        "{verb} of the {mob} mob's desk answers the timer of the {of} mob's wait \
                         [{of_the_timer}] apart from an id no schedule holds [{of_no_schedule}]"
                    ));
                }
            }
        }
    }
    let mut changed = Vec::new();
    for (of, _, _, timer) in &desks {
        let Ok(timer) = timer else { continue };
        match launch.schedules.service.get(&timer.schedule_id).await {
            Ok(after) if (&after.phase, &after.revision) == (&timer.phase, &timer.revision) => {}
            Ok(after) => changed.push(format!(
                "the timer of the {of} mob's wait: {:?}",
                after.phase
            )),
            Err(error) => changed.push(format!(
                "the timer of the {of} mob's wait is not read: {error}"
            )),
        }
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        waited,
        [("launch", true, true), ("second", true, true)],
        "each desk waits as a member, and each wait has its one timer: {desks:?}"
    );
    assert_eq!(
        shown,
        Vec::<String>::new(),
        "a member's schedule tools show a wait's timer"
    );
    assert_eq!(
        changed,
        Vec::<String>::new(),
        "a call of a desk's tools changed or ended a timer the host still reads"
    );
}

/// A timer of a work item wait that cannot be tied to a mob is on no
/// member's schedule tools. The host writes, with its own authority, two
/// schedules on the wait runnable that are due a day on (no wait stands
/// behind either, so nothing fires in the row): one whose params carry a
/// realm that is no mob's, and one whose params carry no realm. Through the
/// agents' schedule tools the composition installs over the launch's
/// schedule service, in a turn of the launch mob's desk and of a second
/// mob's desk: neither desk's list holds either, and each verb that names a
/// schedule by its id answers each of the two ids exactly as an id no
/// schedule holds. Read with host authority afterwards, both are as they
/// were.
#[tokio::test(flavor = "multi_thread")]
async fn a_waits_timer_that_names_no_mobs_realm_is_on_no_members_schedule_tools() {
    let launch_definition = definition("timer-of-no-mob");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("timer-of-no-mob-second")).await;
    let desks = [
        ("launch", seat(&launch.host, &launch_id, "desk").await),
        ("second", seat(&launch.host, &second, "desk").await),
    ];
    let service = &launch.schedules.service;

    let a_day_on = chrono::Utc::now() + chrono::Duration::days(1);
    let mut written = Vec::new();
    for (what, params) in [
        (
            "a realm that is no mob's",
            json!({
                "realm_id": "a-realm-of-no-mob",
                "namespace": "default",
                "wait_id": format!("wait_{}", uuid::Uuid::new_v4()),
            }),
        ),
        (
            "no realm",
            json!({ "wait_id": format!("wait_{}", uuid::Uuid::new_v4()) }),
        ),
    ] {
        let timer = service
            .create(meerkat::CreateScheduleRequest {
                name: Some(format!("workgraph wait with {what}")),
                description: None,
                trigger: meerkat::TriggerSpec::Once {
                    due_at_utc: a_day_on,
                },
                target: meerkat::TargetBinding::host_runnable(meerkat::HostRunnableTargetBinding {
                    runnable: meerkat::HostRunnableName::parse(
                        meerkat::surface::WORKGRAPH_WAIT_RUNNABLE,
                    )
                    .expect("the wait runnable"),
                    params: Some(
                        meerkat::HostRunnableParams::try_from(params)
                            .expect("the params of a timer"),
                    ),
                }),
                misfire_policy: meerkat::MisfirePolicy::default(),
                overlap_policy: meerkat::OverlapPolicy::default(),
                missing_target_policy: meerkat::MissingTargetPolicy::default(),
                labels: BTreeMap::new(),
                planning_horizon_days: None,
                planning_horizon_occurrences: None,
            })
            .await
            .expect("the host writes a schedule on the wait runnable");
        written.push((what, timer));
    }

    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        service.clone(),
        launch.schedules.mob_target_registry.clone(),
    );
    let no_schedule = meerkat::ScheduleId::new().to_string();
    let mut shown = Vec::new();
    for (mob, desk) in &desks {
        let listed = schedule_tool_call(&tools, desk, "meerkat_schedule_list", json!({})).await;
        for (what, timer) in &written {
            let id = timer.schedule_id.to_string();
            if listed.contains(&id) {
                shown.push(format!("the {mob} mob's desk lists the timer with {what}"));
            }
            for verb in [
                "meerkat_schedule_get",
                "meerkat_schedule_occurrences",
                "meerkat_schedule_pause",
                "meerkat_schedule_resume",
            ] {
                let of_the_timer =
                    schedule_tool_call(&tools, desk, verb, json!({ "schedule_id": id }))
                        .await
                        .replace(&id, "<schedule>");
                let of_no_schedule =
                    schedule_tool_call(&tools, desk, verb, json!({ "schedule_id": no_schedule }))
                        .await
                        .replace(&no_schedule, "<schedule>");
                if of_the_timer != of_no_schedule {
                    shown.push(format!(
                        "{verb} of the {mob} mob's desk answers the timer with {what} \
                         [{of_the_timer}] apart from an id no schedule holds [{of_no_schedule}]"
                    ));
                }
            }
        }
    }
    let mut changed = Vec::new();
    for (what, timer) in &written {
        let after = service
            .get(&timer.schedule_id)
            .await
            .expect("the host reads its timer");
        if (&after.phase, &after.revision) != (&timer.phase, &timer.revision) {
            changed.push(format!("the timer with {what}: {:?}", after.phase));
        }
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        shown,
        Vec::<String>::new(),
        "a member's schedule tools show a wait's timer that names no mob's realm"
    );
    assert_eq!(
        changed,
        Vec::<String>::new(),
        "a call of a desk's tools changed or ended a timer the host still reads"
    );
}

// What the launch's schedule mob host does with the three questions a
// schedule host asks beside a delivery: the session an identity is in, and
// the redelivery of a mob target and of an identity target whose earlier
// attempt recorded its dispatch. A lane keeps the session answer for its own
// mob, keeps a redelivery of what it delivers itself to its own mob (a
// member's message, a plain prompt), and hands on everything else.

/// How a redelivery was answered, for a row to compare.
#[derive(Debug, PartialEq, Eq)]
enum Redelivered {
    /// A dispatch: of the earlier admission, or of the delivery made again.
    Dispatch,
    /// Never admitted, and nothing admitted now.
    NotAdmitted,
    /// Not this host's identity: the session host's to deliver.
    NotOwned,
    /// Deferred, with the refusal's detail: the occurrence stays owed and is
    /// claimed again.
    Deferred(String),
    /// The redelivery was refused, or answered in a way the rows do not know.
    Refused(String),
}

impl Redelivered {
    fn of_a_mob_target(
        answer: Result<meerkat::ExistingDeliveryAnswer, meerkat::ScheduleDomainError>,
    ) -> Self {
        match answer {
            Ok(meerkat::ExistingDeliveryAnswer::Dispatch(_)) => Self::Dispatch,
            Ok(meerkat::ExistingDeliveryAnswer::NotAdmittedPastDeadline) => Self::NotAdmitted,
            Ok(other) => Self::Refused(format!("{other:?}")),
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail }) => {
                Self::Deferred(detail)
            }
            Err(refusal) => Self::Refused(refusal.to_string()),
        }
    }

    fn of_an_identity_target(
        answer: Result<Option<meerkat::ExistingDeliveryAnswer>, meerkat::ScheduleDomainError>,
    ) -> Self {
        match answer {
            Ok(None) => Self::NotOwned,
            Ok(Some(answer)) => Self::of_a_mob_target(Ok(answer)),
            Err(refusal) => Self::of_a_mob_target(Err(refusal)),
        }
    }
}

/// Which of the launch's two lanes a row goes through: the launch mob's own,
/// or the lane of another mob the host serves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lane {
    OfTheLaunchMob,
    OfAServedMob,
}

/// A launch that serves a second mob, the desk of each seated, with the
/// launch's schedule mob host composed as the launch composes it over a
/// stand-in for the host of the mob set.
struct TwoLanes {
    /// Kept for the state directory the launch runs over.
    _stored: StoredHost,
    launch: LaunchedBeforeItsScheduleHost,
    second: MobId,
    /// The mob whose lane the row goes through.
    own: MobId,
    /// A mob id no record of the host names.
    of_no_mob: String,
    model: Arc<Scripted>,
    under: Arc<HostUnderTheWrappers>,
    mob_host: Arc<dyn meerkat::surface::SurfaceScheduleMobHost>,
}

impl TwoLanes {
    async fn over(slug: &str, lane: Lane) -> Self {
        let launch_definition = definition(slug);
        let launch_id = launch_definition.id.clone();
        let stored = StoredHost::of(launch_definition);
        let model = Arc::new(Scripted::default());
        let launch = launched_before_its_schedule_host(
            &stored,
            &launch_id,
            &model,
            Speaks::ForTheComposition,
        )
        .await;
        let second = second_mob(&launch.host, definition(&format!("{slug}-second"))).await;
        seat(&launch.host, &launch_id, "desk").await;
        seat(&launch.host, &second, "desk").await;
        let under = HostUnderTheWrappers::answering(MobIdentityHolding::NotHeldHere);
        let mob_host = launch_mob_host(&launch.host, &under);
        Self {
            _stored: stored,
            own: match lane {
                Lane::OfTheLaunchMob => launch_id,
                Lane::OfAServedMob => second.clone(),
            },
            of_no_mob: format!("mob-workgraph-no-mob-{}", uuid::Uuid::new_v4().simple()),
            launch,
            second,
            model,
            under,
            mob_host,
        }
    }

    async fn ended(self) {
        shut_down(&self.launch.host, &[&self.second]).await;
    }
}

/// An occurrence of a schedule aimed at `target`, with its delivery identity:
/// what a redelivery is asked with.
fn an_occurrence_of(
    target: meerkat::TargetBinding,
) -> (meerkat::Occurrence, meerkat::ScheduleDeliveryIdentity) {
    let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
        name: Some("a schedule whose fire is redelivered".to_string()),
        description: None,
        trigger: meerkat::TriggerSpec::Once {
            due_at_utc: chrono::Utc::now(),
        },
        target,
        misfire_policy: meerkat::MisfirePolicy::default(),
        overlap_policy: meerkat::OverlapPolicy::default(),
        missing_target_policy: meerkat::MissingTargetPolicy::default(),
        labels: BTreeMap::new(),
        planning_horizon_days: None,
        planning_horizon_occurrences: None,
    })
    .expect("a schedule");
    let occurrence = meerkat::Occurrence::planned_from_schedule(
        &schedule,
        meerkat::OccurrenceOrdinal(0),
        chrono::Utc::now(),
    )
    .expect("an occurrence");
    let identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    (occurrence, identity)
}

/// A message `word` for the desk of the mob `mob_id`, as a schedule's mob
/// target.
fn a_word_for_the_desk_of(mob_id: &str, word: &str) -> meerkat::MobTargetBinding {
    meerkat::MobTargetBinding::Member {
        mob_id: mob_id.to_string(),
        member_id: "desk".to_string(),
        action: meerkat::ScheduledMobAction::Send {
            content: meerkat_core::ContentInput::Text(word.to_string()),
            render_metadata: None,
        },
    }
}

/// A prompt `word` for the desk of the mob `mob_id`, as a schedule's identity
/// target.
fn a_prompt_for_the_desk_of(mob_id: &str, word: &str) -> meerkat::IdentityTargetBinding {
    meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: "desk".to_string(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::ContentInput::Text(word.to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    )
}

/// A run of a flow of the mob `mob_id`, as a schedule's mob target: a target
/// no lane delivers itself.
fn a_flow_of(mob_id: &str) -> meerkat::MobTargetBinding {
    serde_json::from_value(json!({
        "type": "flow",
        "mob_id": mob_id,
        "flow_id": "a-flow",
        "params": null,
    }))
    .expect("a flow target")
}

/// A prompt `word` for the desk of the mob `mob_id` that brings a system
/// prompt of its own, as a schedule's identity target: a target no lane
/// delivers itself.
fn a_prompt_with_its_own_system_prompt_for_the_desk_of(
    mob_id: &str,
    word: &str,
) -> meerkat::IdentityTargetBinding {
    meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: "desk".to_string(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::ContentInput::Text(word.to_string()),
            system_prompt: Some("a system prompt of the schedule's own".to_string()),
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    )
}

/// What a lane's mob host answers when it is asked which session an identity
/// is in.
#[derive(Debug, PartialEq, Eq)]
struct Resolutions {
    /// For the desk of the lane's own mob: the session it answered, and how
    /// often the host under the wrappers was asked by then.
    of_its_own_mob: (Option<String>, usize),
    /// For the desk of a mob no record names.
    of_no_mob_of_the_host: (Option<String>, usize),
    /// For an identity that names no member of a mob.
    of_a_name_alone: (Option<String>, usize),
}

/// Ask the launch's schedule mob host, through `lane`, which session three
/// identities are in. A lane resolves no session for a member of its own mob
/// (the session host does, as before) and asks the host under it nothing; an
/// identity of a mob the host does not serve, and one that names no member
/// of a mob, are the wrapped host's to resolve.
async fn resolutions_through(slug: &str, lane: Lane) -> (Resolutions, Resolutions) {
    let lanes = TwoLanes::over(slug, lane).await;
    let session = |answer: Result<
        Option<meerkat_core::types::SessionId>,
        meerkat::ScheduleDomainError,
    >| match answer {
        Ok(session) => session.map(|session| session.to_string()),
        Err(refusal) => Some(format!("refused: {refusal}")),
    };
    let of_its_own_mob = (
        session(
            lanes
                .mob_host
                .resolve_identity_target(&wake_of_the_desk_of(lanes.own.as_str()))
                .await,
        ),
        lanes.under.handed_on().0,
    );
    let of_no_mob_of_the_host = (
        session(
            lanes
                .mob_host
                .resolve_identity_target(&wake_of_the_desk_of(&lanes.of_no_mob))
                .await,
        ),
        lanes.under.handed_on().0,
    );
    let of_a_name_alone = (
        session(
            lanes
                .mob_host
                .resolve_identity_target(&wake_addressed_to("desk".to_string()))
                .await,
        ),
        lanes.under.handed_on().0,
    );
    let wrapped = lanes.under.session.to_string();
    lanes.ended().await;
    (
        Resolutions {
            of_its_own_mob,
            of_no_mob_of_the_host,
            of_a_name_alone,
        },
        Resolutions {
            of_its_own_mob: (None, 0),
            of_no_mob_of_the_host: (Some(wrapped.clone()), 1),
            of_a_name_alone: (Some(wrapped), 2),
        },
    )
}

/// The launch mob's lane resolves no session for the desk of the launch mob
/// and asks the wrapped host nothing; the desk of a mob no record names and
/// an identity that names no mob's member are resolved by the wrapped host.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_resolves_no_member_of_its_own_and_hands_on_another_mobs() {
    let (answered, wanted) = resolutions_through("lane-resolve", Lane::OfTheLaunchMob).await;
    assert_eq!(
        answered, wanted,
        "the launch mob's lane resolves a member of its own mob, or keeps another mob's \
         identity from the wrapped host"
    );
}

/// The same through the lane of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_resolves_no_member_of_its_own_and_hands_on_another_mobs() {
    let (answered, wanted) = resolutions_through("lanes-resolve", Lane::OfAServedMob).await;
    assert_eq!(
        answered, wanted,
        "a served mob's lane resolves a member of its own mob, or keeps another mob's identity \
         from the wrapped host"
    );
}

/// What a lane's mob host does with the redeliveries a row asks of it.
#[derive(Debug, PartialEq, Eq)]
struct Redeliveries {
    /// A late redelivery nothing proves was admitted, for the desk of the
    /// lane's own mob: the answer, how often the host under the wrappers was
    /// asked to redeliver by then, and how many requests the members' model
    /// was sent in the quiet window after it (a window, not the proof that
    /// none is ever sent).
    late_and_unproven_for_its_own_mob: (Redelivered, usize, usize),
    /// A redelivery of an admitted fire for the desk of the lane's own mob:
    /// the answer, the count, and whether the desk was sent the fire's words.
    admitted_for_its_own_mob: (Redelivered, usize, bool),
    /// A late unproven redelivery for the desk of a mob no record names.
    late_and_unproven_for_no_mob_of_the_host: (Redelivered, usize),
    /// A redelivery of an admitted fire for the desk of that mob.
    admitted_for_no_mob_of_the_host: (Redelivered, usize),
    /// A late unproven redelivery, for the lane's own mob, of a target the
    /// lane does not deliver itself (a flow's run; a prompt that brings its
    /// own system prompt): the wrapped host delivers those, so it is the one
    /// asked.
    late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere: (Redelivered, usize),
    /// A late unproven redelivery and one of an admitted fire for an
    /// identity that names no member of a mob. Empty in the rows of a mob
    /// target, which always names a mob.
    for_a_name_alone: Vec<(Redelivered, usize)>,
}

impl Redeliveries {
    /// A lane keeps the redelivery of what it delivers itself to its own mob
    /// (a late unproven one is not delivered, an admitted one is recovered
    /// through the lane). The wrapped host answers for a mob the host
    /// does not serve, for a target of the lane's own mob that the lane does
    /// not deliver itself, and (`with_a_name_alone`, the rows of an identity
    /// target) for an identity that names no member of a mob.
    fn split_by_what_the_lane_delivers(with_a_name_alone: bool) -> Self {
        Self {
            late_and_unproven_for_its_own_mob: (Redelivered::NotAdmitted, 0, 0),
            admitted_for_its_own_mob: (Redelivered::Dispatch, 0, true),
            late_and_unproven_for_no_mob_of_the_host: (Redelivered::Dispatch, 1),
            admitted_for_no_mob_of_the_host: (Redelivered::Dispatch, 2),
            late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere: (
                Redelivered::Dispatch,
                3,
            ),
            for_a_name_alone: if with_a_name_alone {
                vec![(Redelivered::Dispatch, 4), (Redelivered::Dispatch, 5)]
            } else {
                Vec::new()
            },
        }
    }
}

const LATE_FOR_ITS_OWN_MOB: &str = "a late fire for the lane's own desk";
const ADMITTED_FOR_ITS_OWN_MOB: &str = "an admitted fire for the lane's own desk";
const LATE_FOR_NO_MOB: &str = "a late fire for the desk of no mob of the host";
const ADMITTED_FOR_NO_MOB: &str = "an admitted fire for the desk of no mob of the host";
const LATE_WITH_ITS_OWN_SYSTEM_PROMPT: &str = "a late fire that brings its own system prompt";

/// Ask the launch's schedule mob host, through `lane`, to redeliver five
/// fires whose target is a mob target: four messages for a desk, and the run
/// of a flow of the lane's own mob.
async fn mob_target_redeliveries_through(slug: &str, lane: Lane) -> Redeliveries {
    let lanes = TwoLanes::over(slug, lane).await;
    let own = lanes.own.to_string();
    let redeliver = |binding: meerkat::MobTargetBinding, existing: meerkat::ExistingDelivery| {
        let mob_host = Arc::clone(&lanes.mob_host);
        async move {
            let (occurrence, identity) =
                an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(binding.clone())));
            Redelivered::of_a_mob_target(
                mob_host
                    .deliver_existing_mob_target(&occurrence, &identity, &binding, existing)
                    .await,
            )
        }
    };

    let mark = lanes.model.count();
    let late_own = redeliver(
        a_word_for_the_desk_of(&own, LATE_FOR_ITS_OWN_MOB),
        meerkat::ExistingDelivery::UnprovenLate,
    )
    .await;
    let late_and_unproven_for_its_own_mob = (
        late_own,
        lanes.under.handed_on().1,
        lanes.model.sent_after(mark, QUIET_FOR).await.len(),
    );
    let binding = a_word_for_the_desk_of(&own, ADMITTED_FOR_ITS_OWN_MOB);
    let (occurrence, identity) =
        an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(binding.clone())));
    let first = lanes
        .mob_host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await
        .expect("the original desk admits the send");
    assert_eq!(
        first.receipt.runtime_outcome,
        Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
    );
    // The driver persisted acceptance, then died before polling completion.
    drop(first);
    let received = lanes
        .model
        .first_showing(ADMITTED_FOR_ITS_OWN_MOB)
        .await
        .is_some();
    let admitted_own = Redelivered::of_a_mob_target(
        lanes
            .mob_host
            .deliver_existing_mob_target(
                &occurrence,
                &identity,
                &binding,
                meerkat::ExistingDelivery::Admitted,
            )
            .await,
    );
    let admitted_for_its_own_mob = (admitted_own, lanes.under.handed_on().1, received);
    let late_and_unproven_for_no_mob_of_the_host = (
        redeliver(
            a_word_for_the_desk_of(&lanes.of_no_mob, LATE_FOR_NO_MOB),
            meerkat::ExistingDelivery::UnprovenLate,
        )
        .await,
        lanes.under.handed_on().1,
    );
    let admitted_for_no_mob_of_the_host = (
        redeliver(
            a_word_for_the_desk_of(&lanes.of_no_mob, ADMITTED_FOR_NO_MOB),
            meerkat::ExistingDelivery::Admitted,
        )
        .await,
        lanes.under.handed_on().1,
    );
    let late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere = (
        redeliver(a_flow_of(&own), meerkat::ExistingDelivery::UnprovenLate).await,
        lanes.under.handed_on().1,
    );
    lanes.ended().await;
    Redeliveries {
        late_and_unproven_for_its_own_mob,
        admitted_for_its_own_mob,
        late_and_unproven_for_no_mob_of_the_host,
        admitted_for_no_mob_of_the_host,
        late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere,
        for_a_name_alone: Vec::new(),
    }
}

/// The launch mob's lane keeps the redelivery of a message for its own desk:
/// a late one nothing proves was admitted is answered as never admitted, the
/// wrapped host is not asked, and the members' model is sent no request in
/// the quiet window after it. An admitted one is recovered after the desk
/// received its words. A redelivery for the desk of a mob
/// the host does not serve is the wrapped host's, late or admitted: its own
/// record is what can prove an earlier admission. So is the late redelivery
/// of a flow's run of the lane's own mob: the wrapped host delivers a flow,
/// so its record is the one that can prove that admission.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_keeps_its_own_mob_targets_redelivery_and_hands_on_another_mobs() {
    assert_eq!(
        mob_target_redeliveries_through("lane-redeliver-mob", Lane::OfTheLaunchMob).await,
        Redeliveries::split_by_what_the_lane_delivers(false),
        "the launch mob's lane redelivers its own desk's message through the wrapped host, or \
         keeps another mob's target or its own mob's flow from it"
    );
}

/// The same through the lane of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_keeps_its_own_mob_targets_redelivery_and_hands_on_another_mobs() {
    assert_eq!(
        mob_target_redeliveries_through("lanes-redeliver-mob", Lane::OfAServedMob).await,
        Redeliveries::split_by_what_the_lane_delivers(false),
        "a served mob's lane redelivers its own desk's message through the wrapped host, or \
         keeps another mob's target or its own mob's flow from it"
    );
}

/// Exercise both production wrappers over a spy whose ordinary member
/// delivery fails. Replaying an admitted send must neither submit to a new
/// session nor ask the spy for a fresh send after the desk has retired.
async fn admitted_member_recovery(slug: &str, lane: Lane) {
    use meerkat::{ExistingDelivery, ExistingDeliveryAnswer, ScheduleDomainError};
    use meerkat_schedule::RuntimeDeliveryOutcome;
    let lanes = TwoLanes::over(slug, lane).await;
    let host = &lanes.launch.host;
    let own = lanes.own.to_string();
    let binding = a_word_for_the_desk_of(&own, ADMITTED_FOR_ITS_OWN_MOB);
    let (occurrence, identity) =
        an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(binding.clone())));
    let recover = || {
        lanes.mob_host.deliver_existing_mob_target(
            &occurrence,
            &identity,
            &binding,
            ExistingDelivery::Admitted,
        )
    };

    let late_lookup = || {
        lanes.mob_host.deliver_existing_mob_target(
            &occurrence,
            &identity,
            &binding,
            ExistingDelivery::UnprovenLate,
        )
    };
    // With only DispatchStarted and no member record, nothing ran.
    assert!(matches!(
        late_lookup().await,
        Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline)
    ));

    // An admitted occurrence whose target evidence has been lost is no
    // authority for a new send, even with a seated desk.
    assert!(matches!(
        recover().await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    let original = session_of(host, &lanes.own, "desk").await;
    let first = lanes
        .mob_host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await
        .expect("send to the original desk");
    assert_eq!(
        first.receipt.runtime_outcome,
        Some(RuntimeDeliveryOutcome::AdmissionAccepted)
    );
    drop(first);
    assert!(
        lanes
            .model
            .first_showing(ADMITTED_FOR_ITS_OWN_MOB)
            .await
            .is_some()
    );

    // A crash after the mob committed completion but before the driver
    // wrote DispatchAccepted leaves the same late lookup to recover it.
    let mark = lanes.model.count();
    let ExistingDeliveryAnswer::Dispatch(replayed) =
        late_lookup().await.expect("read the completed send")
    else {
        panic!("a completed member send must not misfire");
    };
    assert_eq!(
        replayed.receipt.runtime_outcome,
        Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
    );
    assert_eq!(
        replayed.completion.await.expect("original outcome").phase,
        meerkat::OccurrencePhase::Completed
    );
    assert!(lanes.model.sent_after(mark, QUIET_FOR).await.is_empty());
    assert_eq!(lanes.under.handed_on().1, 0);
    assert_eq!(lanes.under.asked_to_deliver().0, 0);

    let different = a_word_for_the_desk_of(&own, "a different action under the same key");
    assert!(matches!(
        lanes
            .mob_host
            .deliver_existing_mob_target(
                &occurrence,
                &identity,
                &different,
                ExistingDelivery::Admitted
            )
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));

    // The actor accepted this second send, then the host died before
    // recording completion or publishing DispatchAccepted. The next claim
    // takes the ordinary path. Neither that claim nor an admitted replay
    // may treat the ambiguous Begin as permission to submit again.
    let handle = set_of(host).handle_for(&lanes.own).await.expect("the mob");
    let entry = handle
        .get_member(&meerkat_mob::AgentIdentity::from("desk"))
        .await
        .expect("read the desk")
        .expect("a seated desk");
    let word = "the last send before the host stopped";
    let interrupted = a_word_for_the_desk_of(&own, word);
    let (pending, pending_id) =
        an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(interrupted.clone())));
    let intent = meerkat_mob::MobExternalDeliveryIntent::new(
        lanes.own.clone(),
        meerkat_mob::MobDeliveryIdentity::new(
            pending_id.idempotency_key.clone(),
            pending_id.correlation_id.clone(),
        )
        .expect("valid identity"),
        meerkat_mob::MobExternalDeliveryTargetKind::InternalMemberSend,
        interrupted.stable_key().expect("member key").as_bytes(),
    )
    .expect("internal intent");
    let spec = meerkat_mob::WorkSpec::new(word, meerkat_mob::WorkOrigin::Internal)
        .with_internal_member_intent(intent.clone());
    handle
        .submit_work_with_mode_and_delivery_identity(
            entry.agent_runtime_id.clone(),
            entry.fence_token,
            spec.clone(),
            meerkat_core::types::HandlingMode::Queue,
            intent.identity.clone(),
        )
        .await
        .expect("ingress accepted");
    assert!(lanes.model.first_showing(word).await.is_some());
    assert!(matches!(
        handle
            .load_external_delivery(&pending_id.idempotency_key)
            .await
            .expect("read pending send")
            .map(|record| record.phase),
        Some(meerkat_mob::MobExternalDeliveryPhase::Begun { .. })
    ));
    assert!(matches!(
        lanes
            .mob_host
            .deliver_existing_mob_target(
                &pending,
                &pending_id,
                &interrupted,
                ExistingDelivery::UnprovenLate
            )
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    let replacement = respawned(host, &lanes.own, "desk").await;
    assert_ne!(replacement, original);
    let mark = lanes.model.count();
    // Even a caller racing the host's lookup cannot reserve the key twice.
    let entry = handle
        .get_member(&meerkat_mob::AgentIdentity::from("desk"))
        .await
        .expect("read the desk")
        .expect("the replacement desk");
    assert!(matches!(
        handle
            .submit_work_with_mode_and_delivery_identity(
                entry.agent_runtime_id.clone(),
                entry.fence_token,
                spec,
                meerkat_core::types::HandlingMode::Queue,
                intent.identity.clone()
            )
            .await,
        Err(meerkat_mob::MobError::StorageError(_))
    ));
    for retired in [false, true] {
        if retired {
            assert!(retire_and_wait(host, &lanes.own, "desk").await);
        }
        assert!(matches!(
            lanes
                .mob_host
                .deliver_mob_target(&pending, &pending_id, &interrupted)
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        assert!(matches!(
            lanes
                .mob_host
                .deliver_existing_mob_target(
                    &pending,
                    &pending_id,
                    &interrupted,
                    ExistingDelivery::Admitted
                )
                .await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        let ExistingDeliveryAnswer::Dispatch(replayed) =
            recover().await.expect("recover the earlier admission")
        else {
            panic!("the original desk already admitted this send");
        };
        assert_eq!(
            replayed.receipt.runtime_outcome,
            Some(RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        assert_eq!(
            replayed.receipt.correlation_id.as_ref(),
            Some(&identity.correlation_id)
        );
        assert_eq!(
            replayed.completion.await.expect("recovered terminal").phase,
            meerkat::OccurrencePhase::Completed
        );
    }
    assert_eq!(lanes.under.asked_to_deliver().0, 0);
    assert_eq!(lanes.under.handed_on().1, 0);
    assert!(lanes.model.sent_after(mark, QUIET_FOR).await.is_empty());

    // If a first delivery fell through the lane and the wrapped host owns
    // the key, only its existing-only method is asked, even for the launch mob.
    let (other, other_id) =
        an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(binding.clone())));
    let intent = meerkat_mob::MobExternalDeliveryIntent::new(
        lanes.own.clone(),
        meerkat_mob::MobDeliveryIdentity::new(
            other_id.idempotency_key.clone(),
            other_id.correlation_id.clone(),
        )
        .expect("valid identity"),
        meerkat_mob::MobExternalDeliveryTargetKind::MemberSend,
        binding.stable_key().expect("member key").as_bytes(),
    )
    .expect("wrapped host intent");
    handle
        .begin_external_delivery(&intent)
        .await
        .expect("wrapped host admission");
    assert!(matches!(
        lanes
            .mob_host
            .deliver_existing_mob_target(
                &other,
                &other_id,
                &binding,
                ExistingDelivery::UnprovenLate
            )
            .await,
        Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
    ));
    assert_eq!(lanes.under.handed_on().1, 0);
    assert!(matches!(
        lanes
            .mob_host
            .deliver_existing_mob_target(&other, &other_id, &binding, ExistingDelivery::Admitted)
            .await,
        Ok(ExistingDeliveryAnswer::Dispatch(_))
    ));
    assert_eq!(lanes.under.handed_on().1, 1);
    assert_eq!(lanes.under.asked_to_deliver().0, 0);
    drop(handle);
    lanes.ended().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_recovers_a_member_send_after_replacement_and_retirement() {
    admitted_member_recovery("lane-recover-desk", Lane::OfTheLaunchMob).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_recovers_a_member_send_after_replacement_and_retirement() {
    admitted_member_recovery("lanes-recover-desk", Lane::OfAServedMob).await;
}

/// Ask the launch's schedule mob host, through `lane`, to redeliver seven
/// fires whose target is an identity: four plain prompts for a desk, a
/// prompt for the lane's own desk that brings its own system prompt, and two
/// for an identity that names no member of a mob.
async fn identity_target_redeliveries_through(slug: &str, lane: Lane) -> Redeliveries {
    let lanes = TwoLanes::over(slug, lane).await;
    let own = lanes.own.to_string();
    let redeliver = |binding: meerkat::IdentityTargetBinding,
                     existing: meerkat::ExistingDelivery| {
        let mob_host = Arc::clone(&lanes.mob_host);
        async move {
            let (occurrence, identity) =
                an_occurrence_of(meerkat::TargetBinding::identity(binding.clone()));
            Redelivered::of_an_identity_target(
                mob_host
                    .deliver_existing_identity_target(&occurrence, &identity, &binding, existing)
                    .await,
            )
        }
    };

    let mark = lanes.model.count();
    let late_own = redeliver(
        a_prompt_for_the_desk_of(&own, LATE_FOR_ITS_OWN_MOB),
        meerkat::ExistingDelivery::UnprovenLate,
    )
    .await;
    let late_and_unproven_for_its_own_mob = (
        late_own,
        lanes.under.handed_on().2,
        lanes.model.sent_after(mark, QUIET_FOR).await.len(),
    );
    let admitted_own = redeliver(
        a_prompt_for_the_desk_of(&own, ADMITTED_FOR_ITS_OWN_MOB),
        meerkat::ExistingDelivery::Admitted,
    )
    .await;
    let admitted_for_its_own_mob = (
        admitted_own,
        lanes.under.handed_on().2,
        lanes
            .model
            .first_showing(ADMITTED_FOR_ITS_OWN_MOB)
            .await
            .is_some(),
    );
    let late_and_unproven_for_no_mob_of_the_host = (
        redeliver(
            a_prompt_for_the_desk_of(&lanes.of_no_mob, LATE_FOR_NO_MOB),
            meerkat::ExistingDelivery::UnprovenLate,
        )
        .await,
        lanes.under.handed_on().2,
    );
    let admitted_for_no_mob_of_the_host = (
        redeliver(
            a_prompt_for_the_desk_of(&lanes.of_no_mob, ADMITTED_FOR_NO_MOB),
            meerkat::ExistingDelivery::Admitted,
        )
        .await,
        lanes.under.handed_on().2,
    );
    let late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere = (
        redeliver(
            a_prompt_with_its_own_system_prompt_for_the_desk_of(
                &own,
                LATE_WITH_ITS_OWN_SYSTEM_PROMPT,
            ),
            meerkat::ExistingDelivery::UnprovenLate,
        )
        .await,
        lanes.under.handed_on().2,
    );
    let mut for_a_name_alone = Vec::new();
    for existing in [
        meerkat::ExistingDelivery::UnprovenLate,
        meerkat::ExistingDelivery::Admitted,
    ] {
        for_a_name_alone.push((
            redeliver(wake_addressed_to("desk".to_string()), existing).await,
            lanes.under.handed_on().2,
        ));
    }
    lanes.ended().await;
    Redeliveries {
        late_and_unproven_for_its_own_mob,
        admitted_for_its_own_mob,
        late_and_unproven_for_no_mob_of_the_host,
        admitted_for_no_mob_of_the_host,
        late_and_unproven_for_what_its_own_mob_has_delivered_elsewhere,
        for_a_name_alone,
    }
}

/// The launch mob's lane keeps the redelivery of a plain prompt for its own
/// desk's identity: a late one nothing proves was admitted is answered as
/// never admitted, by the lane itself and without a word of the wrapped host,
/// which may not know the mob, and the members' model is sent no request in
/// the quiet window after it. An admitted one is recovered after the desk
/// received its words. A redelivery for the desk of a mob
/// the host does not serve is the wrapped host's, late or admitted. So is the
/// late redelivery of a prompt for the lane's own desk that brings its own
/// system prompt (the wrapped host delivers that one), and so are both
/// redeliveries for an identity that names no member of a mob.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_keeps_its_own_identitys_redelivery_and_hands_on_another_mobs() {
    assert_eq!(
        identity_target_redeliveries_through("lane-redeliver-identity", Lane::OfTheLaunchMob).await,
        Redeliveries::split_by_what_the_lane_delivers(true),
        "the launch mob's lane redelivers its own desk's plain prompt through the wrapped host, \
         or keeps from it another mob's identity, a name alone, or a prompt of its own mob that \
         the wrapped host delivers"
    );
}

/// The same through the lane of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_keeps_its_own_identitys_redelivery_and_hands_on_another_mobs() {
    assert_eq!(
        identity_target_redeliveries_through("lanes-redeliver-identity", Lane::OfAServedMob).await,
        Redeliveries::split_by_what_the_lane_delivers(true),
        "a served mob's lane redelivers its own desk's plain prompt through the wrapped host, or \
         keeps from it another mob's identity, a name alone, or a prompt of its own mob that the \
         wrapped host delivers"
    );
}

/// The one sentence a redelivery is deferred with where the host's mobs
/// cannot be read. It is the same for every mob, so it names none.
const DEFERRED_WHERE_THE_MOBS_CANNOT_BE_READ: &str =
    "schedule redelivery deferred: the mobs this host serves could not be read";

/// What the lanes of the host's other mobs answer about a mob while the
/// host's mobs cannot be read.
#[derive(Debug, PartialEq, Eq)]
struct WhereTheMobsCannotBeRead {
    /// The session the desk of a served mob is in, and how often the host
    /// under the wrappers was asked to resolve one.
    session_of_a_served_mobs_desk: (Option<String>, usize),
    /// Late unproven redeliveries, in order: a message for the desk of a
    /// served mob, a plain prompt for it, and a message for the desk of a
    /// mob no record names.
    late_and_unproven: Vec<Redelivered>,
    /// How often the host under the wrappers was asked to redeliver a mob
    /// target and an identity target by then, and how many requests the
    /// members' model was sent in the quiet window after them.
    asked_to_redeliver_and_sent: (usize, usize, usize),
    /// Redeliveries of an admitted fire, in order: a message for the desk
    /// of the served mob, and a plain prompt for it.
    admitted: Vec<Redelivered>,
    /// What the host under the wrappers was asked by the end: to deliver a
    /// mob target and an identity target, and to redeliver one of each.
    asked_of_the_wrapped_host: ((usize, usize), (usize, usize)),
}

/// Where the host's mobs cannot be read (the runtime's table of the host's
/// other mobs is gone, so the mob resolves no lane either), the lanes of
/// those mobs cannot say whose a fire is, and say nothing final about it. A
/// redelivery of a message or a plain prompt for the desk of a mob the host
/// serves is deferred, late and unproven or admitted: the occurrence stays
/// owed, the wrapped host is asked neither to redeliver nor to deliver (it
/// holds no record of an admission the lane made, so its fresh delivery
/// could deliver a second time), the members' model is sent no request in
/// the quiet window after the late ones, and the detail is one fixed
/// sentence that names no mob, the same for a mob no record names. The
/// session question keeps its answer (none).
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_defers_a_redelivery_where_the_hosts_mobs_cannot_be_read() {
    let lanes = TwoLanes::over("lanes-redeliver-unread", Lane::OfAServedMob).await;
    let own = lanes.own.to_string();
    let unread: Arc<HostUnderTheWrappers> = Arc::clone(&lanes.under);
    let mob_host = crate::schedule_wiring::launch_mob_host_over(
        unread,
        lanes.launch.host.mob_handle(),
        None,
        Some(
            lanes
                .launch
                .host
                .mob_resolver()
                .whose_runtime_is_gone_in_tests(),
        ),
        None,
    );
    let redeliver_a_message = |mob_id: &str, word: &str, existing: meerkat::ExistingDelivery| {
        let binding = a_word_for_the_desk_of(mob_id, word);
        let mob_host = Arc::clone(&mob_host);
        async move {
            let (occurrence, identity) =
                an_occurrence_of(meerkat::TargetBinding::Mob(Box::new(binding.clone())));
            mob_host
                .deliver_existing_mob_target(&occurrence, &identity, &binding, existing)
                .await
        }
    };
    let redeliver_a_prompt = |mob_id: &str, word: &str, existing: meerkat::ExistingDelivery| {
        let binding = a_prompt_for_the_desk_of(mob_id, word);
        let mob_host = Arc::clone(&mob_host);
        async move {
            let (occurrence, identity) =
                an_occurrence_of(meerkat::TargetBinding::identity(binding.clone()));
            Redelivered::of_an_identity_target(
                mob_host
                    .deliver_existing_identity_target(&occurrence, &identity, &binding, existing)
                    .await,
            )
        }
    };

    let session_of_a_served_mobs_desk = (
        match mob_host
            .resolve_identity_target(&wake_of_the_desk_of(&own))
            .await
        {
            Ok(session) => session.map(|session| session.to_string()),
            Err(refusal) => Some(format!("refused: {refusal}")),
        },
        lanes.under.handed_on().0,
    );
    let mark = lanes.model.count();
    let late_and_unproven = vec![
        Redelivered::of_a_mob_target(
            redeliver_a_message(
                &own,
                LATE_FOR_ITS_OWN_MOB,
                meerkat::ExistingDelivery::UnprovenLate,
            )
            .await,
        ),
        redeliver_a_prompt(
            &own,
            LATE_FOR_ITS_OWN_MOB,
            meerkat::ExistingDelivery::UnprovenLate,
        )
        .await,
        Redelivered::of_a_mob_target(
            redeliver_a_message(
                &lanes.of_no_mob,
                LATE_FOR_NO_MOB,
                meerkat::ExistingDelivery::UnprovenLate,
            )
            .await,
        ),
    ];
    let (_, mob_targets, identity_targets) = lanes.under.handed_on();
    let asked_to_redeliver_and_sent = (
        mob_targets,
        identity_targets,
        lanes.model.sent_after(mark, QUIET_FOR).await.len(),
    );
    let admitted = vec![
        Redelivered::of_a_mob_target(
            redeliver_a_message(
                &own,
                ADMITTED_FOR_ITS_OWN_MOB,
                meerkat::ExistingDelivery::Admitted,
            )
            .await,
        ),
        redeliver_a_prompt(
            &own,
            ADMITTED_FOR_ITS_OWN_MOB,
            meerkat::ExistingDelivery::Admitted,
        )
        .await,
    ];
    let (_, mob_targets, identity_targets) = lanes.under.handed_on();
    let asked_of_the_wrapped_host = (
        lanes.under.asked_to_deliver(),
        (mob_targets, identity_targets),
    );
    lanes.ended().await;

    let deferred = || Redelivered::Deferred(DEFERRED_WHERE_THE_MOBS_CANNOT_BE_READ.to_string());
    assert_eq!(
        WhereTheMobsCannotBeRead {
            session_of_a_served_mobs_desk,
            late_and_unproven,
            asked_to_redeliver_and_sent,
            admitted,
            asked_of_the_wrapped_host,
        },
        WhereTheMobsCannotBeRead {
            session_of_a_served_mobs_desk: (None, 0),
            late_and_unproven: vec![deferred(), deferred(), deferred()],
            asked_to_redeliver_and_sent: (0, 0, 0),
            admitted: vec![deferred(), deferred()],
            asked_of_the_wrapped_host: ((0, 0), (0, 0)),
        },
        "a redelivery is answered finally, or handed to the wrapped host, where the host's mobs \
         cannot be read; or the session question is answered another way than before"
    );
}

const FOR_A_SLEEPING_MOBS_DESK: &str = "a plain prompt for the desk of a mob that is not loaded";

/// What the lanes of the host's other mobs load for two fires addressed to
/// the desk of a served mob that is not loaded.
#[derive(Debug, PartialEq, Eq)]
struct LoadedForAFire {
    /// A prompt that brings its own system prompt, which the wrapped host
    /// delivers: how it was answered, whether the mob was loaded for it, and
    /// how often the host under the wrappers was asked to deliver an
    /// identity target.
    handed_on: (&'static str, bool, usize),
    /// A plain prompt, which the mob's lane delivers: how it was answered,
    /// whether the mob was loaded for it, whether the desk was sent its
    /// words, and the same count.
    delivered_by_the_lane: (&'static str, bool, bool, usize),
}

/// The lanes of the host's other mobs load no mob for a fire of a form they
/// do not deliver. The desk's mob is served and not loaded. A prompt for the
/// desk that brings its own system prompt is handed to the wrapped host (the
/// host under the wrappers answers it as not its identity and loads
/// nothing, so the row shows the lanes alone: what a real wrapped host
/// loads for such a fire is its own) and the mob is still not loaded. A
/// plain prompt for the same desk is the lane's: the fire loads the mob and
/// the desk is sent its words.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_loads_no_mob_for_a_fire_it_hands_on() {
    let lanes = TwoLanes::over("lanes-deliver-asleep", Lane::OfAServedMob).await;
    let own = lanes.own.to_string();
    put_to_sleep(&lanes.launch.host, &lanes.second).await;
    let deliver = |binding: meerkat::IdentityTargetBinding| {
        let mob_host = Arc::clone(&lanes.mob_host);
        async move {
            let (occurrence, identity) =
                an_occurrence_of(meerkat::TargetBinding::identity(binding.clone()));
            match mob_host
                .deliver_identity_target(&occurrence, &identity, &binding)
                .await
            {
                Ok(None) => "not this host's identity",
                Ok(Some(_)) => "a dispatch",
                Err(_) => "refused",
            }
        }
    };

    let answer = deliver(a_prompt_with_its_own_system_prompt_for_the_desk_of(
        &own,
        LATE_WITH_ITS_OWN_SYSTEM_PROMPT,
    ))
    .await;
    let handed_on = (
        answer,
        known(&lanes.launch.host)
            .await
            .loaded
            .contains(&lanes.second),
        lanes.under.asked_to_deliver().1,
    );
    let answer = deliver(a_prompt_for_the_desk_of(&own, FOR_A_SLEEPING_MOBS_DESK)).await;
    let delivered_by_the_lane = (
        answer,
        known(&lanes.launch.host)
            .await
            .loaded
            .contains(&lanes.second),
        lanes
            .model
            .first_showing(FOR_A_SLEEPING_MOBS_DESK)
            .await
            .is_some(),
        lanes.under.asked_to_deliver().1,
    );
    lanes.ended().await;

    assert_eq!(
        LoadedForAFire {
            handed_on,
            delivered_by_the_lane,
        },
        LoadedForAFire {
            handed_on: ("not this host's identity", false, 1),
            delivered_by_the_lane: ("a dispatch", true, true, 1),
        },
        "a fire handed on to the wrapped host loaded the mob it names, or a plain prompt did not"
    );
}

// ---- A holder its claim names by its name alone ----

/// What a lane's mob host answers when it is asked which member of a mob a
/// holder's name names.
#[derive(Debug, PartialEq, Eq)]
struct Namings {
    /// For the name of the desk of the lane's own mob.
    of_the_desk: meerkat::surface::MobMemberNamed,
    /// For a name the lane's own mob holds nothing for.
    of_nobody: meerkat::surface::MobMemberNamed,
    /// For the desk while the mob holds it as private to a person, and once
    /// it no longer does.
    of_the_desk_private_to_a_person: meerkat::surface::MobMemberNamed,
    of_the_desk_private_no_longer: meerkat::surface::MobMemberNamed,
    /// For the desk while whether it is private to a person cannot be
    /// read, and once it can.
    of_the_desk_unread: meerkat::surface::MobMemberNamed,
    of_the_desk_read_again: meerkat::surface::MobMemberNamed,
    /// For the desk of a mob no record of the host names: the question is
    /// the wrapped host's, which states no fact.
    in_no_mob_of_the_host: meerkat::surface::MobMemberNamed,
}

/// Ask the launch's schedule mob host, through `lane`, which member a name
/// names. A lane answers for its own mob from that mob's recorded
/// membership, among the members that can hold work themselves: a member
/// the mob holds as private to a person is named by no name, and where that
/// fact cannot be read the lane says that it cannot say now, which ends no
/// wake. A name in a mob the host does not serve is the wrapped host's.
async fn namings_through(slug: &str, lane: Lane) -> (Namings, Namings) {
    use crate::workgraph_admission::{
        fail_the_read_of_a_member_in_tests, read_a_member_as_private_in_tests,
    };
    use meerkat::surface::MobMemberNamed;

    let lanes = TwoLanes::over(slug, lane).await;
    let own = lanes.own.clone();
    let handle = set_of(&lanes.launch.host)
        .handle_for(&own)
        .await
        .expect("the mob of the lane");
    let named = |name: &'static str| lanes.mob_host.member_named(own.as_str(), name);

    let of_the_desk = named("desk").await;
    let of_nobody = named("nobody-of-that-name").await;
    read_a_member_as_private_in_tests(&own, "desk", true);
    let of_the_desk_private_to_a_person = named("desk").await;
    read_a_member_as_private_in_tests(&own, "desk", false);
    let of_the_desk_private_no_longer = named("desk").await;
    fail_the_read_of_a_member_in_tests(&handle, "desk", true);
    let of_the_desk_unread = named("desk").await;
    fail_the_read_of_a_member_in_tests(&handle, "desk", false);
    let of_the_desk_read_again = named("desk").await;
    let in_no_mob_of_the_host = lanes.mob_host.member_named(&lanes.of_no_mob, "desk").await;
    lanes.ended().await;

    let the_desk = || MobMemberNamed::Member {
        member_id: "desk".to_string(),
    };
    (
        Namings {
            of_the_desk,
            of_nobody,
            of_the_desk_private_to_a_person,
            of_the_desk_private_no_longer,
            of_the_desk_unread,
            of_the_desk_read_again,
            in_no_mob_of_the_host,
        },
        Namings {
            of_the_desk: the_desk(),
            of_nobody: MobMemberNamed::NoMember,
            of_the_desk_private_to_a_person: MobMemberNamed::NoMember,
            of_the_desk_private_no_longer: the_desk(),
            of_the_desk_unread: MobMemberNamed::NotNow,
            of_the_desk_read_again: the_desk(),
            in_no_mob_of_the_host: MobMemberNamed::CannotSay,
        },
    )
}

/// The launch mob's lane names a member of the launch mob by its name, and
/// no member that is private to a person; where that cannot be read it
/// cannot say now. A name in a mob no record names is the wrapped host's.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_names_a_member_of_its_own_that_can_hold_work() {
    let (answered, wanted) = namings_through("lane-naming", Lane::OfTheLaunchMob).await;
    assert_eq!(
        answered, wanted,
        "the launch mob's lane names a member that is private to a person, ends a wake on a \
         read it could not make, or keeps another mob's name from the wrapped host"
    );
}

/// The same through the lane of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_names_a_member_of_its_own_that_can_hold_work() {
    let (answered, wanted) = namings_through("lanes-naming", Lane::OfAServedMob).await;
    assert_eq!(
        answered, wanted,
        "a served mob's lane names a member that is private to a person, ends a wake on a read \
         it could not make, or keeps another mob's name from the wrapped host"
    );
}

/// The name of the member that holds the item in the row of a holder named
/// by its name. It has a character no member id can spell, so its member is
/// seated under the name's encoding.
const HOLDERS_NAME: &str = "clerk:north";

/// What the turn of a wait that ended at its deadline tells the holder of
/// the item `id`.
fn told_the_holder_the_deadline_passed(id: &str) -> String {
    format!(
        "A wait on work item {id}, which was held under your name then, ended: its deadline \
         passed and the item was still open then."
    )
}

/// What a wait came to whose item a member claimed under its name.
#[derive(Debug, PartialEq, Eq)]
struct HoldersWake {
    mob: &'static str,
    /// The claim the holder made with its own tool is recorded under the
    /// agent owner key that holds its name and no mob.
    claimed_under_its_name: bool,
    /// The wait the desk's call opened has the desk as its waiter, as a
    /// member and not as a session.
    waiter_is_the_member: bool,
    /// The mob was known and not loaded while the wait still waited, in the
    /// row that unloads it.
    not_loaded_before_the_deadline: bool,
    /// How many requests the members' model was sent for the wait's end.
    turns_for_the_wakes: usize,
    /// One of them tells the desk that its wait ended at the deadline.
    tells_the_waiter: bool,
    /// One of them tells the holder that a wait on the item it holds ended
    /// at the deadline.
    tells_the_holder: bool,
    /// The holder holds its wake in the session it is in.
    in_the_holders_session: bool,
    /// The mob is loaded once the wakes were delivered.
    loaded_after_the_wakes: bool,
}

impl HoldersWake {
    /// What the wait comes to when its waiter and the item's holder are
    /// each woken once, in a mob that stays loaded.
    fn both_woken_once(mob: &'static str) -> Self {
        Self {
            mob,
            claimed_under_its_name: true,
            waiter_is_the_member: true,
            not_loaded_before_the_deadline: false,
            turns_for_the_wakes: 2,
            tells_the_waiter: true,
            tells_the_holder: true,
            in_the_holders_session: true,
            loaded_after_the_wakes: true,
        }
    }

    /// The same in a mob that was not loaded when the deadline passed: the
    /// wakes loaded it.
    fn both_woken_once_in_a_mob_that_was_not_loaded(mob: &'static str) -> Self {
        Self {
            not_loaded_before_the_deadline: true,
            ..Self::both_woken_once(mob)
        }
    }
}

/// How the mob of a holder's row stands when the wait's deadline passes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AtTheDeadline {
    /// Loaded, as it was when its members took their turns.
    Loaded,
    /// Known and not loaded: the host's mob set unloaded it while the wait
    /// still waited.
    NotLoaded,
}

/// An item a member holds under its name and its mob's desk waits for.
struct HeldUnderAName {
    /// The id of the item.
    id: String,
    /// The session of the member that holds the item.
    holder: meerkat_core::types::SessionId,
    /// The claim the holder made with its own tool is recorded under the
    /// agent owner key that holds its name and no mob.
    claimed_under_its_name: bool,
    /// The wait the desk's call opened has the desk as its waiter, as a
    /// member and not as a session.
    waiter_is_the_member: bool,
    /// The deadline of the wait.
    deadline: chrono::DateTime<chrono::Utc>,
    /// How many requests the members' model had been sent before the desk's
    /// turn that opened the wait.
    mark: usize,
}

/// In the mob `mob_id` (called `mob` in the row): a member seated under the
/// encoding of [`HOLDERS_NAME`] claims a new item of `service`'s realm with
/// its own tool, as itself, under that name; the mob's desk waits on the
/// item with its own tool, with a deadline `deadline_after` away; the item
/// stays open.
async fn a_member_holds_under_its_name_what_the_desk_waits_for(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &'static str,
    deadline_after: chrono::Duration,
) -> HeldUnderAName {
    let seated_as = meerkat_mob::ids::member_id_for_name(HOLDERS_NAME).into_owned();
    seat(&launch.host, mob_id, "desk").await;
    let holder = seat(&launch.host, mob_id, &seated_as).await;
    let id = item(service, &format!("an item a member of the {mob} mob holds")).await;
    let read = |id: String| async move {
        service
            .get(
                None,
                None,
                serde_json::from_value(json!(id)).expect("an item id"),
            )
            .await
            .expect("the item is read")
    };

    let claim_words = format!("claim the item of the {mob} mob as yourself");
    model.on(
        &claim_words,
        &format!("claim-call-of-the-{mob}-mobs-holder"),
        "workgraph_claim",
        json!({
            "id": id,
            "expected_revision": read(id.clone()).await.revision,
            "owner": { "key": { "kind": "agent", "id": HOLDERS_NAME } },
        }),
    );
    told(&launch.host, mob_id, &seated_as, &claim_words).await;
    let claimed_under_its_name = serde_json::to_value(read(id.clone()).await.owner)
        .expect("the item's owner renders")
        == json!({ "key": { "kind": "agent", "id": HOLDERS_NAME } });

    let deadline = chrono::Utc::now() + deadline_after;
    // The requests are counted from before the desk's own turn, so a wake
    // that is sent while that turn still runs is counted too.
    let mark = model.count();
    model.on(
        &wait_words(mob),
        &wait_call(mob),
        WAIT_TOOL,
        json!({ "id": id, "until": "closed", "deadline_at": deadline.to_rfc3339() }),
    );
    told(&launch.host, mob_id, "desk", &wait_words(mob)).await;
    let waiter_is_the_member = model
        .first_showing(&wait_call(mob))
        .await
        .is_some_and(|sent| {
            let answer: String = sent
                .messages
                .chars()
                .filter(|shown| *shown != '\\' && !shown.is_whitespace())
                .collect();
            answer.contains(r#""kind":"owner""#) && !answer.contains(r#""kind":"session""#)
        });
    HeldUnderAName {
        id,
        holder,
        claimed_under_its_name,
        waiter_is_the_member,
        deadline,
        mark,
    }
}

/// What the members' model was sent for the end of a wait at its deadline.
struct WakesAtTheDeadline {
    /// How many requests the members' model was sent for the wait's end.
    turns_for_the_wakes: usize,
    /// One of them tells the desk that its wait ended at the deadline.
    tells_the_waiter: bool,
    /// One of them tells the holder that a wait on the item it holds ended
    /// at the deadline.
    tells_the_holder: bool,
    /// The holder holds its wake in the session it is in.
    in_the_holders_session: bool,
}

/// What the members' model was sent, from its request `mark` on, for the end
/// of the wait on `waited_for` in the mob called `mob`. Each wake is waited
/// for by its words; the requests since the mark are then read once the
/// model is sent nothing more.
async fn wakes_at_the_deadline(
    launch: &Launched,
    model: &Scripted,
    mob: &str,
    waited_for: &HeldUnderAName,
    mark: usize,
) -> WakesAtTheDeadline {
    let to_the_waiter = told_the_deadline_passed(&waited_for.id);
    let to_the_holder = told_the_holder_the_deadline_passed(&waited_for.id);
    let tells_the_waiter = model.first_showing(&to_the_waiter).await.is_some();
    let tells_the_holder = model.first_showing(&to_the_holder).await.is_some();
    let since_the_mark = model.sent_after(mark, STARTS_WITHIN).await;
    // The desk's turn that opened the wait shows the wait's words and not
    // its wake: every other request since the mark is a turn for a wake.
    let opened_the_wait = wait_words(mob);
    let turns_for_the_wakes = since_the_mark
        .iter()
        .filter(|sent| {
            !sent.messages.contains(&opened_the_wait) || sent.messages.contains(&to_the_waiter)
        })
        .count();
    WakesAtTheDeadline {
        turns_for_the_wakes,
        tells_the_waiter,
        tells_the_holder,
        in_the_holders_session: tells_the_holder
            && transcript_showing(&launch.sessions, &waited_for.holder, &to_the_holder)
                .await
                .contains(&to_the_holder),
    }
}

/// In the mob `mob_id` (called `mob` in the row): a member claims an item
/// under its name and the mob's desk waits on it
/// ([`a_member_holds_under_its_name_what_the_desk_waits_for`]), with a
/// deadline some seconds away. With [`AtTheDeadline::NotLoaded`] the mob is
/// then unloaded, before the deadline. Answers what the members' model was
/// sent when the deadline passed.
async fn holders_wake_at_the_deadline(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &'static str,
    at_the_deadline: AtTheDeadline,
) -> HoldersWake {
    // A mob that is unloaded first is given the time its unload takes.
    let deadline_after = match at_the_deadline {
        AtTheDeadline::Loaded => chrono::Duration::seconds(4),
        AtTheDeadline::NotLoaded => chrono::Duration::seconds(25),
    };
    let waited_for = a_member_holds_under_its_name_what_the_desk_waits_for(
        launch,
        model,
        service,
        mob_id,
        mob,
        deadline_after,
    )
    .await;
    let not_loaded_before_the_deadline = match at_the_deadline {
        AtTheDeadline::Loaded => false,
        AtTheDeadline::NotLoaded => {
            put_to_sleep(&launch.host, mob_id).await;
            let now = known(&launch.host).await;
            now.not_loaded.contains(mob_id)
                && !now.loaded.contains(mob_id)
                && chrono::Utc::now() < waited_for.deadline
        }
    };
    let wakes = wakes_at_the_deadline(launch, model, mob, &waited_for, waited_for.mark).await;
    HoldersWake {
        mob,
        claimed_under_its_name: waited_for.claimed_under_its_name,
        waiter_is_the_member: waited_for.waiter_is_the_member,
        not_loaded_before_the_deadline,
        turns_for_the_wakes: wakes.turns_for_the_wakes,
        tells_the_waiter: wakes.tells_the_waiter,
        tells_the_holder: wakes.tells_the_holder,
        in_the_holders_session: wakes.in_the_holders_session,
        loaded_after_the_wakes: known(&launch.host).await.loaded.contains(mob_id),
    }
}

/// A member that claimed an item as itself, under its name, is woken when a
/// wait on the item ends at its deadline. In the launch mob and in a second
/// mob the host serves, a member whose name has a character no member id can
/// spell claims an item of its mob's realm with its own tool, under the
/// agent owner key that holds its name and no mob, and the mob's desk waits
/// on the item with its own tool. The item stays open. When the deadline
/// passes, the desk and the holder each take exactly one more turn: the desk
/// is told that its wait ended, and the holder, in the session it is in,
/// that a wait on the item it holds ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_claimed_under_its_name_is_woken_when_a_wait_on_its_item_times_out() {
    let launch_definition = definition("holder-wake");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("holder-wake-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        wakes.push(
            holders_wake_at_the_deadline(
                &launch,
                &model,
                service,
                mob_id,
                mob,
                AtTheDeadline::Loaded,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        wakes,
        [
            HoldersWake::both_woken_once("launch"),
            HoldersWake::both_woken_once("second"),
        ],
        "the desk and the holder are each woken once when the wait's deadline passes"
    );
}

/// A holder named by its name in a mob that is not loaded when the wait's
/// deadline passes is woken all the same. In a second mob the host serves,
/// a member claims an item under its name and the mob's desk waits on it;
/// the host's mob set then unloads the mob, before the deadline. A mob the
/// host holds stored and has not loaded is no statement that the name names
/// nobody: when the deadline passes the mob is loaded, as a fire for one of
/// its members loads it, the name is read in its membership, and the desk
/// and the holder each take exactly one more turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_that_claimed_under_its_name_is_woken_in_a_mob_that_is_not_loaded() {
    let launch_definition = definition("holder-wake-asleep");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("holder-wake-asleep-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let wake = holders_wake_at_the_deadline(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        AtTheDeadline::NotLoaded,
    )
    .await;
    launch.ended(&[]).await;

    assert_eq!(
        wake,
        HoldersWake::both_woken_once_in_a_mob_that_was_not_loaded("second"),
        "the desk and the holder of a mob that was not loaded are each woken once"
    );
}

/// How far ahead the deadline of a wait is that passes while no launch
/// speaks for the composition: the launch that opened it ends before it.
fn passes_between_launches() -> chrono::Duration {
    chrono::Duration::seconds(10)
}

/// Wait until the deadline of the wait on `waited_for` passed two seconds
/// ago.
async fn until_past_the_deadline_of(waited_for: &HeldUnderAName) {
    let left = waited_for.deadline + chrono::Duration::seconds(2) - chrono::Utc::now();
    tokio::time::sleep(left.to_std().unwrap_or_default()).await;
}

/// How the waits on the item `id` of `service`'s realm stand, as the host
/// reads them: for each wait that still waits or owes a wake, its state,
/// how its two wakes stand and whether it has ended.
async fn waits_on(service: &WorkGraphService, id: &str) -> Vec<serde_json::Value> {
    service
        .wait_status(serde_json::from_value(json!({ "item_id": id })).expect("a status request"))
        .await
        .expect("the waits are read")
        .waits
        .iter()
        .map(|wait| {
            let row = serde_json::to_value(wait).expect("a wait's row renders");
            json!({
                "state": row["state"],
                "waiter_wake": row["waiter_wake"],
                "owner_wake": row["owner_wake"],
                "ended": row.get("ended_at").is_some(),
            })
        })
        .collect()
}

/// A candidate launch runs no pass over the waits of its store, so it ends
/// no wait and wakes nobody, also where an item's holder is named by its
/// name alone. In a second mob the host serves, a member claims an item as
/// itself, under its name, and the mob's desk waits on it with its own
/// tool. The launch ends before the wait's deadline. A candidate launch over
/// the same state directory runs past the deadline: it spawns no schedule
/// firing host, the wait reads as waiting with no wake owed when the
/// candidate starts and reads the same after the members' model was sent
/// nothing for a while, and the model is sent no request.
#[tokio::test(flavor = "multi_thread")]
async fn a_candidate_launch_ends_no_wait_on_an_item_held_under_a_name() {
    let launch_definition = definition("holder-wake-candidate");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("holder-wake-candidate-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let waited_for = a_member_holds_under_its_name_what_the_desk_waits_for(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        passes_between_launches(),
    )
    .await;
    launch.ended(&[]).await;
    let ended_before_the_deadline = chrono::Utc::now() < waited_for.deadline;
    until_past_the_deadline_of(&waited_for).await;

    let mark = model.count();
    let candidate = launched(&stored, &launch_id, &model, Speaks::AsACandidate).await;
    let candidate_has_a_host = candidate.schedule_host.is_some();
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&candidate.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the candidate launch's store has a WorkGraph");
    let when_the_candidate_started = waits_on(&of_the_second, &waited_for.id).await;
    let sent_on_the_candidate = model.sent_after(mark, QUIET_FOR).await.len();
    let after_a_while = waits_on(&of_the_second, &waited_for.id).await;
    candidate.ended(&[]).await;

    assert!(
        waited_for.claimed_under_its_name && waited_for.waiter_is_the_member,
        "the item is held under a name alone and the desk waits on it as a member"
    );
    assert!(
        ended_before_the_deadline,
        "the launch that opened the wait ended before the wait's deadline"
    );
    assert!(
        !candidate_has_a_host,
        "a candidate launch spawns no schedule firing host"
    );
    let still_waiting = [json!({
        "state": "waiting",
        "waiter_wake": "not_owed",
        "owner_wake": "not_owed",
        "ended": false,
    })];
    assert_eq!(
        (
            when_the_candidate_started.as_slice(),
            after_a_while.as_slice(),
            sent_on_the_candidate
        ),
        (still_waiting.as_slice(), still_waiting.as_slice(), 0),
        "past its deadline the wait still waits on the candidate launch, when it starts and \
         after a while, and the members' model is sent no request"
    );
}

/// A wait whose deadline passes while no launch runs wakes the item's
/// holder named by its name at the next launch, once. In a second mob the
/// host serves, a member claims an item as itself, under its name, and the
/// mob's desk waits on it with its own tool. The launch ends before the
/// wait's deadline. The next launch over the same state directory starts
/// after it: the desk and the holder each take exactly one turn, the desk
/// told that its wait ended at the deadline and the holder, in the session
/// it is in, that a wait on the item it holds ended; their mob is loaded for
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_holder_named_by_its_name_is_woken_by_the_launch_after_the_deadline_passed() {
    let launch_definition = definition("holder-wake-relaunch");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("holder-wake-relaunch-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let waited_for = a_member_holds_under_its_name_what_the_desk_waits_for(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        passes_between_launches(),
    )
    .await;
    launch.ended(&[]).await;
    let ended_before_the_deadline = chrono::Utc::now() < waited_for.deadline;
    until_past_the_deadline_of(&waited_for).await;

    let mark = model.count();
    let next = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let wakes = wakes_at_the_deadline(&next, &model, "second", &waited_for, mark).await;
    let loaded_after_the_wakes = known(&next.host).await.loaded.contains(&second);
    next.ended(&[]).await;

    assert!(
        waited_for.claimed_under_its_name && waited_for.waiter_is_the_member,
        "the item is held under a name alone and the desk waits on it as a member"
    );
    assert!(
        ended_before_the_deadline,
        "the launch that opened the wait ended before the wait's deadline"
    );
    assert_eq!(
        (
            wakes.turns_for_the_wakes,
            wakes.tells_the_waiter,
            wakes.tells_the_holder,
            wakes.in_the_holders_session,
            loaded_after_the_wakes,
        ),
        (2, true, true, true, true),
        "the next launch ends the wait: the turns for its wakes, whether one tells the desk and \
         one the holder, whether the holder holds its wake in its session, and whether their \
         mob is loaded"
    );
}

// ---- A holder its claim names by its member owner key ----

/// The shared member a side chat is opened of in a row of a holder named by
/// its member owner key.
const SIDE_CHATS_SOURCE: &str = "front";
/// That side chat.
const SIDE_CHAT: &str = "front-side";
/// A shared member of such a row.
const SHARED_HOLDER: &str = "bench";
/// A member of such a row whose life ended before the wait's deadline.
const ENDED_MEMBER: &str = "leaver";
/// An agent of such a row whose identity entry has no seated member.
const UNSEATED_AGENT: &str = "entry-1";
/// An id the mob of such a row holds nothing for.
const NO_MEMBERS_ID: &str = "nobody-of-that-id";

/// Whom the member owner key names that an item is claimed under, in a row
/// of a holder named by its member owner key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keyed {
    /// A side chat a person opened of a shared member: its mob holds it as
    /// private to that person.
    APrivateSideChat,
    /// A shared member of the mob.
    ASharedMember,
    /// A member the mob retired: its life ended.
    AnEndedMember,
    /// An agent whose identity entry the mob holds with no seated member.
    AnAgentWithNoSeatedMember,
    /// An id the mob holds nothing for.
    NoMember,
}

impl Keyed {
    /// The member id the key holds.
    fn id(self) -> &'static str {
        match self {
            Self::APrivateSideChat => SIDE_CHAT,
            Self::ASharedMember => SHARED_HOLDER,
            Self::AnEndedMember => ENDED_MEMBER,
            Self::AnAgentWithNoSeatedMember => UNSEATED_AGENT,
            Self::NoMember => NO_MEMBERS_ID,
        }
    }

    /// The row's word for it, in the words of its turns and in its call
    /// ids.
    fn tag(self) -> &'static str {
        match self {
            Self::APrivateSideChat => "side-chat",
            Self::ASharedMember => "shared-member",
            Self::AnEndedMember => "ended-member",
            Self::AnAgentWithNoSeatedMember => "unseated-agent",
            Self::NoMember => "free-id",
        }
    }
}

/// The owner key of the member `member` of the mob `mob_id`, as a claim
/// writes it.
fn member_owner_key(mob_id: &MobId, member: &str) -> Value {
    json!({ "kind": "agent", "id": format!("mob/{mob_id}/agent/{member}") })
}

/// Open a side chat of the member `source` of the mob `mob_id`, seated as
/// `name` and private to a person: the fork the console's door makes for
/// the person who opens a side chat on a console with sign-in
/// ([`crate::side_chat::fork_side_chat`]), handed that person's private
/// owner key as the door hands it. The source is seated and takes one turn
/// first: a member that was never woken has no conversation to fork.
async fn a_private_side_chat_of(host: &UnifiedRuntime, mob_id: &MobId, source: &str, name: &str) {
    use crate::side_chat::SideChatError;
    use meerkat_mob::error::ForkSourceUnavailableCause;

    seat(host, mob_id, source).await;
    told(host, mob_id, source, "The code word is heron.").await;
    let mob = host
        .resolve_mob(Some(mob_id))
        .await
        .expect("the mob of the host resolves");
    let identity_runtime = mob.identity_runtime_ref();
    let person =
        crate::personal_accounts::private_owner_key("https://issuer.example.test", "a-person");
    // The fork refuses a source whose last turn the runtime still settles.
    let mut opened = None;
    for _ in 0..100 {
        match Box::pin(crate::side_chat::fork_side_chat(
            mob.mob_runtime(),
            identity_runtime,
            source,
            name,
            None,
            Some("a-person"),
            Some(&person),
        ))
        .await
        {
            Err(SideChatError::Fork(crate::fork::ForkMemberError::Mob(
                meerkat_mob::MobError::ForkSourceUnavailable {
                    cause: ForkSourceUnavailableCause::Running,
                    ..
                },
            ))) => tokio::time::sleep(Duration::from_millis(100)).await,
            answer => {
                opened = Some(answer.map(|_| ()));
                break;
            }
        }
    }
    let opened = opened.expect("the source's turn settles within ten seconds");
    assert!(
        opened.is_ok(),
        "the side chat {name} of {source} is opened in {mob_id}: {:?}",
        opened.as_ref().err()
    );
}

/// Seat the member `name` in the mob `mob_id` and retire it: answers
/// whether its life ended there within a minute (the roster holds it no
/// more and its retirement is recorded).
async fn a_member_whose_life_ended(host: &UnifiedRuntime, mob_id: &MobId, name: &str) -> bool {
    a_member_whose_life_ended_and_the_session_it_had(host, mob_id, name)
        .await
        .0
}

/// [`a_member_whose_life_ended`], with the session the member was seated in
/// before it was retired.
async fn a_member_whose_life_ended_and_the_session_it_had(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
) -> (bool, meerkat_core::types::SessionId) {
    let session = seat(host, mob_id, name).await;
    (retire_and_wait(host, mob_id, name).await, session)
}

async fn retire_and_wait(host: &UnifiedRuntime, mob_id: &MobId, name: &str) -> bool {
    let identity = meerkat_mob::AgentIdentity::from(name);
    set_of(host)
        .mob_retire(mob_id, identity.clone())
        .await
        .expect("the member is retired");
    let handle = set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");
    let until = tokio::time::Instant::now() + STARTS_WITHIN;
    loop {
        let ended = handle
            .get_member(&identity)
            .await
            .expect("the roster is read")
            .is_none()
            && handle.member_life_ended(&identity).unwrap_or(false);
        if ended || tokio::time::Instant::now() >= until {
            return ended;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Seat the identity entry `name` in the mob `mob_id` and retire its
/// member: the entry outlives the retirement and stays, owed its seat.
/// Answers whether the mob holds the name so within a minute: an identity
/// entry with no seated member, and no roster entry.
async fn an_agent_with_no_seated_member(host: &UnifiedRuntime, mob_id: &MobId, name: &str) -> bool {
    let identity = meerkat_mob::AgentIdentity::from(name);
    let mut spec = SpawnMemberSpec::new("worker", identity.clone());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    set_of(host)
        .mob_spawn_spec(mob_id, spec.with_entry_custody(true))
        .await
        .expect("the identity entry is seated");
    let handle = set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");
    handle
        .retire(identity.clone())
        .await
        .expect("the entry's member is retired");
    let until = tokio::time::Instant::now() + STARTS_WITHIN;
    loop {
        let unseated = matches!(
            handle.identity_entry(&identity),
            Ok(meerkat_mob::IdentityEntryRead::Entry(view))
                if matches!(view.standing, meerkat_mob::EntryStanding::Unseated(_))
        ) && handle
            .get_member(&identity)
            .await
            .expect("the roster is read")
            .is_none();
        if unseated || tokio::time::Instant::now() >= until {
            return unseated;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Seat the members of a row of a holder named by its member owner key in
/// the mob `mob_id`: a shared member, a member whose life then ends, and a
/// side chat a person opened of another shared member. Answers whether the
/// mob holds each as the row says: the side chat as private to a person by
/// its roster entry, the shared member not, and the ended member no more.
async fn members_of_a_keyed_holders_row(host: &UnifiedRuntime, mob_id: &MobId) -> bool {
    seat(host, mob_id, SHARED_HOLDER).await;
    let ended = a_member_whose_life_ended(host, mob_id, ENDED_MEMBER).await;
    a_private_side_chat_of(host, mob_id, SIDE_CHATS_SOURCE, SIDE_CHAT).await;
    ended
        && holds_as_private(host, mob_id, SIDE_CHAT).await
        && !holds_as_private(host, mob_id, SHARED_HOLDER).await
}

/// The rows of `service`'s realm for a wait status request, as the host
/// reads them.
async fn wait_rows(service: &WorkGraphService, request: Value) -> Vec<Value> {
    service
        .wait_status(serde_json::from_value(request).expect("a status request"))
        .await
        .expect("the waits are read")
        .waits
        .iter()
        .map(|wait| serde_json::to_value(wait).expect("a wait's row renders"))
        .collect()
}

/// The id of the one wait on the item `id` of `service`'s realm that still
/// waits.
async fn the_wait_on(service: &WorkGraphService, id: &str) -> String {
    let open = wait_rows(service, json!({ "item_id": id })).await;
    open.first()
        .and_then(|row| row["wait_id"].as_str())
        .expect("the wait on the item is open")
        .to_string()
}

/// How the wait `wait_id` of `service`'s realm stands, as the host reads it
/// by its id: its state, how its two wakes stand and whether it has ended.
async fn wait_read(service: &WorkGraphService, wait_id: &str) -> Value {
    let rows = wait_rows(service, json!({ "wait_id": wait_id })).await;
    let row = rows.first().expect("the wait is read by its id");
    json!({
        "state": row["state"],
        "waiter_wake": row["waiter_wake"],
        "owner_wake": row["owner_wake"],
        "ended": row.get("ended_at").is_some(),
    })
}

/// When the carrier of the wait `wait_id` is due: the one-off schedule the
/// wait host arms to carry what the wait owes a member. `None` while the
/// launch's schedule store lists no carrier of the wait.
async fn carrier_due(launch: &Launched, wait_id: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    launch
        .schedules
        .service
        .list()
        .await
        .expect("the schedules are listed")
        .iter()
        .filter(|schedule| {
            schedule.config.labels.contains_key(CARRIER_LABEL)
                && schedule
                    .config
                    .labels
                    .get(CARRIER_WAIT_LABEL)
                    .is_some_and(|carried| carried == wait_id)
        })
        .find_map(|schedule| match &schedule.trigger {
            meerkat::TriggerSpec::Once { due_at_utc } => Some(*due_at_utc),
            _ => None,
        })
}

/// An item held under a member owner key, which a member waits for.
struct HeldUnderAKey {
    /// The id of the item.
    id: String,
    /// The id of the wait.
    wait_id: String,
    /// The item's owner is the member owner key the claim wrote.
    claimed_under_the_key: bool,
    /// The wait the waiter's call opened has the waiter as a member and
    /// not as a session.
    waiter_is_the_member: bool,
    /// The deadline of the wait.
    deadline: chrono::DateTime<chrono::Utc>,
    /// How many requests the members' model had been sent before the turn
    /// that opened the wait.
    mark: usize,
}

/// In the mob `mob_id` (called `mob` in the row): a new item of `service`'s
/// realm is claimed, as the host writes a claim, under the member owner key
/// of the member `keyed` names; a member seated for this wait alone waits
/// on the item with its own tool, with a deadline `deadline_after` away;
/// the item stays open.
async fn a_member_waits_for_what_is_held_under_a_key(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &'static str,
    keyed: Keyed,
    deadline_after: chrono::Duration,
) -> HeldUnderAKey {
    a_member_waits_for_what_is_held_under_the_key_of(
        launch,
        model,
        service,
        mob_id,
        mob,
        (keyed.id(), keyed.tag()),
        deadline_after,
    )
    .await
}

/// [`a_member_waits_for_what_is_held_under_a_key`] for the member owner key
/// `key`: the id it holds, and the row's word for it in the words of its
/// turns and in its call ids.
async fn a_member_waits_for_what_is_held_under_the_key_of(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &'static str,
    key: (&str, &str),
    deadline_after: chrono::Duration,
) -> HeldUnderAKey {
    let (key_id, tag) = key;
    a_member_waits_for_what_is_held_under(
        launch,
        model,
        service,
        mob_id,
        mob,
        (member_owner_key(mob_id, key_id), tag),
        deadline_after,
    )
    .await
}

/// [`a_member_waits_for_what_is_held_under_a_key`] for the owner key `key`
/// as a claim writes it, a member owner key or the key of a name alone, and
/// the row's word for it in the words of its turns and in its call ids.
async fn a_member_waits_for_what_is_held_under(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob_id: &MobId,
    mob: &'static str,
    key: (Value, &str),
    deadline_after: chrono::Duration,
) -> HeldUnderAKey {
    let (key, tag) = key;
    let id = item(
        service,
        &format!("an item of the {mob} mob held under the key of the {tag}"),
    )
    .await;
    let read = |id: String| async move {
        service
            .get(
                None,
                None,
                serde_json::from_value(json!(id)).expect("an item id"),
            )
            .await
            .expect("the item is read")
    };
    service
        .claim(
            serde_json::from_value(json!({
                "id": id,
                "expected_revision": read(id.clone()).await.revision,
                "owner": { "key": key.clone() },
            }))
            .expect("a claim request"),
        )
        .await
        .expect("the item is claimed");
    let claimed_under_the_key = serde_json::to_value(read(id.clone()).await.owner)
        .expect("the item's owner renders")
        == json!({ "key": key });

    let waiter = format!("desk-of-the-{tag}");
    seat(&launch.host, mob_id, &waiter).await;
    let deadline = chrono::Utc::now() + deadline_after;
    // The requests are counted from before the waiter's own turn, so a wake
    // that is sent while that turn still runs is counted too.
    let mark = model.count();
    let words = format!("wait for the item of the {mob} mob held under the key of the {tag}");
    let call = format!("wait-call-of-the-{mob}-mobs-desk-of-the-{tag}");
    model.on(
        &words,
        &call,
        WAIT_TOOL,
        json!({ "id": id, "until": "closed", "deadline_at": deadline.to_rfc3339() }),
    );
    told(&launch.host, mob_id, &waiter, &words).await;
    let waiter_is_the_member = model.first_showing(&call).await.is_some_and(|sent| {
        let answer: String = sent
            .messages
            .chars()
            .filter(|shown| *shown != '\\' && !shown.is_whitespace())
            .collect();
        answer.contains(r#""kind":"owner""#) && !answer.contains(r#""kind":"session""#)
    });
    let wait_id = the_wait_on(service, &id).await;
    HeldUnderAKey {
        id,
        wait_id,
        claimed_under_the_key,
        waiter_is_the_member,
        deadline,
        mark,
    }
}

/// How the carrier of a wait stands in the launch's schedule store: the
/// one-off schedule the wait host arms to carry what the wait owes a
/// member. A wait that owes no member a wake has none: none is armed for a
/// wake the wait's own timer delivered, and the one that delivered a wake
/// is deleted after its run. A wake the host asks for again has its carrier
/// armed for the host's next pause, which is never longer than a quarter
/// of an hour; a wake left to its age has it armed for the time the wake
/// may end at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Carrier {
    /// The store lists no carrier of the wait.
    NoneListed,
    /// One is listed, due no later than a day after the wait's deadline:
    /// armed to ask again, and not for the wake's age.
    DueBeforeTheAge,
    /// One is listed, due more than a day after the wait's deadline: armed
    /// for the wake's age, and not to ask again.
    DueAtTheAge,
}

impl Carrier {
    /// How the carrier of the wait on `waited_for` stands now.
    async fn of(launch: &Launched, waited_for: &HeldUnderAKey) -> Self {
        let long_after = waited_for.deadline + chrono::Duration::days(1);
        match carrier_due(launch, &waited_for.wait_id).await {
            None => Self::NoneListed,
            Some(due) if due > long_after => Self::DueAtTheAge,
            Some(_) => Self::DueBeforeTheAge,
        }
    }

    /// Read [`Self::of`] until it is `wanted`, for up to twenty seconds.
    async fn awaited_as(launch: &Launched, waited_for: &HeldUnderAKey, wanted: Self) {
        let until = tokio::time::Instant::now() + Duration::from_secs(20);
        while tokio::time::Instant::now() < until && Self::of(launch, waited_for).await != wanted {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// What a row waits for, beyond the waiter's wake, before it reads what a
/// wait on an item held under a member owner key came to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Awaited {
    /// The turn that tells the holder, by its words, and then the store
    /// listing no carrier of the wait.
    HoldersTurn,
    /// The wait's carrier armed for the time the holder's wake may end at.
    CarrierArmedForTheAge,
    /// The wait's carrier armed for the host to ask again.
    CarrierArmedToAskAgain,
}

/// What a wait on an item held under a member owner key came to once its
/// deadline passed.
#[derive(Debug, PartialEq)]
struct KeyedHoldersWake {
    mob: &'static str,
    keyed: Keyed,
    /// The item's owner is the member owner key the claim wrote.
    claimed_under_the_key: bool,
    /// The wait has its waiter as a member and not as a session.
    waiter_is_the_member: bool,
    /// How many requests the members' model was sent that tell the waiter
    /// that its wait ended at the deadline.
    turns_of_the_waiter: usize,
    /// How many that tell a holder that a wait on the item ended at the
    /// deadline.
    turns_of_the_holder: usize,
    /// How the wait reads then.
    reads: Value,
    /// How the wait's carrier stands then.
    carrier: Carrier,
}

impl KeyedHoldersWake {
    /// The waiter is woken once and no member takes a turn as the holder:
    /// the holder's wake stays owed, and is left to its age.
    fn only_the_waiter_woken(mob: &'static str, keyed: Keyed) -> Self {
        Self {
            mob,
            keyed,
            claimed_under_the_key: true,
            waiter_is_the_member: true,
            turns_of_the_waiter: 1,
            turns_of_the_holder: 0,
            reads: json!({
                "state": "timed_out",
                "waiter_wake": "delivered",
                "owner_wake": "owed",
                "ended": true,
            }),
            carrier: Carrier::DueAtTheAge,
        }
    }

    /// The same while the holder's wake is asked for again and not left to
    /// its age: the wait's carrier is armed for the host to ask again.
    fn only_the_waiter_woken_yet(mob: &'static str, keyed: Keyed) -> Self {
        Self {
            carrier: Carrier::DueBeforeTheAge,
            ..Self::only_the_waiter_woken(mob, keyed)
        }
    }

    /// The waiter and the holder are each woken once, and the wait keeps no
    /// carrier.
    fn both_woken_once(mob: &'static str, keyed: Keyed) -> Self {
        Self {
            turns_of_the_holder: 1,
            reads: json!({
                "state": "timed_out",
                "waiter_wake": "delivered",
                "owner_wake": "delivered",
                "ended": true,
            }),
            carrier: Carrier::NoneListed,
            ..Self::only_the_waiter_woken(mob, keyed)
        }
    }
}

/// What the members' model was sent, from the request `waited_for` marks
/// on, for the end of the wait on `waited_for` at its deadline, how the
/// wait reads then and how its carrier stands then. The waiter's wake is
/// waited for by its words, then what `awaited` names; the requests since
/// the mark are then read once the model is sent nothing more, and the
/// wait and its carrier after that.
async fn keyed_holders_wake(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    mob: &'static str,
    keyed: Keyed,
    waited_for: &HeldUnderAKey,
    awaited: Awaited,
) -> KeyedHoldersWake {
    let to_the_waiter = told_the_deadline_passed(&waited_for.id);
    let to_the_holder = told_the_holder_the_deadline_passed(&waited_for.id);
    let _ = model.first_showing(&to_the_waiter).await;
    match awaited {
        Awaited::HoldersTurn => {
            let _ = model.first_showing(&to_the_holder).await;
            Carrier::awaited_as(launch, waited_for, Carrier::NoneListed).await;
        }
        Awaited::CarrierArmedForTheAge => {
            Carrier::awaited_as(launch, waited_for, Carrier::DueAtTheAge).await;
        }
        Awaited::CarrierArmedToAskAgain => {
            Carrier::awaited_as(launch, waited_for, Carrier::DueBeforeTheAge).await;
        }
    }
    let since_the_mark = model.sent_after(waited_for.mark, STARTS_WITHIN).await;
    let turns_showing = |words: &str| {
        since_the_mark
            .iter()
            .filter(|sent| sent.messages.contains(words))
            .count()
    };
    KeyedHoldersWake {
        mob,
        keyed,
        claimed_under_the_key: waited_for.claimed_under_the_key,
        waiter_is_the_member: waited_for.waiter_is_the_member,
        turns_of_the_waiter: turns_showing(&to_the_waiter),
        turns_of_the_holder: turns_showing(&to_the_holder),
        reads: wait_read(service, &waited_for.wait_id).await,
        carrier: Carrier::of(launch, waited_for).await,
    }
}

/// A member its mob holds as private to a person takes no turn for a wait
/// on an item that is held under its member owner key, and the wait reads
/// as the wait of an id the mob holds no member under. In the launch mob
/// and in a second mob the host serves, a person opens a side chat of a
/// shared member, and another member is retired. One item is claimed under
/// the side chat's member owner key, one under the key of the member whose
/// life ended and one under the key of an id the mob never held; a member
/// waits on each with its own tool. The items stay open. When the deadlines
/// pass, each waiter takes exactly one more turn, told that its wait ended;
/// no member takes a turn as a holder; and the three waits read alike:
/// ended at the deadline, the waiter woken, the holder's wake owed, and the
/// wait's carrier armed for the time that wake may end at, long after the
/// deadline, not for a redelivery. The end at that time is Core's row: no
/// clock of a Meta row reaches it.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_private_to_a_person_takes_no_turn_as_a_holder_named_by_its_member_key() {
    let launch_definition = definition("keyed-holder-private");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-holder-private-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let named = [
        Keyed::APrivateSideChat,
        Keyed::AnEndedMember,
        Keyed::NoMember,
    ];
    let mut held_as_the_row_says = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        held_as_the_row_says.push(members_of_a_keyed_holders_row(&launch.host, mob_id).await);
        let mut waited_for = Vec::new();
        for keyed in named {
            waited_for.push(
                a_member_waits_for_what_is_held_under_a_key(
                    &launch,
                    &model,
                    service,
                    mob_id,
                    mob,
                    keyed,
                    chrono::Duration::seconds(8),
                )
                .await,
            );
        }
        for (keyed, waited_for) in named.into_iter().zip(&waited_for) {
            wakes.push(
                keyed_holders_wake(
                    &launch,
                    &model,
                    service,
                    mob,
                    keyed,
                    waited_for,
                    Awaited::CarrierArmedForTheAge,
                )
                .await,
            );
        }
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the side chat as private to a person, the shared member not, and the \
         retired member no more"
    );
    let wanted: Vec<_> = ["launch", "second"]
        .into_iter()
        .flat_map(|mob| {
            named
                .into_iter()
                .map(move |keyed| KeyedHoldersWake::only_the_waiter_woken(mob, keyed))
        })
        .collect();
    assert_eq!(
        wakes, wanted,
        "a member private to a person takes a turn as the holder its member owner key names, \
         or its wait reads another way than the wait of an id the mob holds no member under"
    );
}

/// A shared member is woken as the holder its member owner key names, as
/// before. In the launch mob and in a second mob the host serves, an item is
/// claimed under the member owner key of a shared member and a member waits
/// on it with its own tool; a side chat private to a person sits in the
/// same mob. When the deadline passes the waiter and the holder each take
/// exactly one more turn, the wait reads both wakes delivered, and no
/// carrier of the wait is left armed for a later time.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_member_is_woken_as_a_holder_named_by_its_member_key() {
    let launch_definition = definition("keyed-holder-shared");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-holder-shared-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut held_as_the_row_says = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        held_as_the_row_says.push(members_of_a_keyed_holders_row(&launch.host, mob_id).await);
        let waited_for = a_member_waits_for_what_is_held_under_a_key(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            Keyed::ASharedMember,
            chrono::Duration::seconds(4),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::ASharedMember,
                &waited_for,
                Awaited::HoldersTurn,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the side chat as private to a person, the shared member not, and the \
         retired member no more"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::both_woken_once("launch", Keyed::ASharedMember),
            KeyedHoldersWake::both_woken_once("second", Keyed::ASharedMember),
        ],
        "the waiter and the shared member its member owner key names are each woken once"
    );
}

/// Where a mob cannot say now whether a member is private to a person, the
/// wake of the holder its member owner key names ends nothing and is asked
/// for again. In the launch mob and in a second mob the host serves, an
/// item is claimed under the member owner key of a shared member and a
/// member waits on it with its own tool, while the read of whether that
/// shared member is private to a person fails. When the deadline passes the
/// waiter is woken and the holder is not: its wake stays owed, and the
/// wait's carrier is armed for the host to ask again and not for the wake's
/// age. Once the read answers again, the holder takes its one turn, the
/// wait reads both wakes delivered and it keeps no carrier.
#[tokio::test(flavor = "multi_thread")]
async fn a_holder_named_by_its_member_key_is_asked_for_again_while_its_mob_cannot_say() {
    use crate::workgraph_admission::fail_the_read_of_a_member_in_tests;

    let launch_definition = definition("keyed-holder-unread");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-holder-unread-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut while_unread = Vec::new();
    let mut once_read = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        seat(&launch.host, mob_id, SHARED_HOLDER).await;
        let handle = set_of(&launch.host)
            .handle_for(mob_id)
            .await
            .expect("the mob of the host");
        fail_the_read_of_a_member_in_tests(&handle, SHARED_HOLDER, true);
        let waited_for = a_member_waits_for_what_is_held_under_a_key(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            Keyed::ASharedMember,
            chrono::Duration::seconds(4),
        )
        .await;
        while_unread.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::ASharedMember,
                &waited_for,
                Awaited::CarrierArmedToAskAgain,
            )
            .await,
        );
        fail_the_read_of_a_member_in_tests(&handle, SHARED_HOLDER, false);
        once_read.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::ASharedMember,
                &waited_for,
                Awaited::HoldersTurn,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        while_unread,
        [
            KeyedHoldersWake::only_the_waiter_woken_yet("launch", Keyed::ASharedMember),
            KeyedHoldersWake::only_the_waiter_woken_yet("second", Keyed::ASharedMember),
        ],
        "while a mob cannot say whether the member is private to a person, the holder is woken, \
         or its wake ends, is left to its age, or has no carrier armed to ask again"
    );
    assert_eq!(
        once_read,
        [
            KeyedHoldersWake::both_woken_once("launch", Keyed::ASharedMember),
            KeyedHoldersWake::both_woken_once("second", Keyed::ASharedMember),
        ],
        "once the mob says that the member is shared, the holder takes its one turn"
    );
}

/// A member private to a person is woken as the waiter of a wait, as
/// before: only the wake a wait owes the holder of its item is judged by
/// who can hold work. In the launch mob and in a second mob the host
/// serves, a person opens a side chat of a shared member, and the host
/// opens a wait whose waiter is that side chat, by its member owner key, on
/// an item nobody holds. When the deadline passes the side chat takes
/// exactly one turn, told that its wait ended, and the wait reads the
/// waiter's wake delivered and no wake owed to a holder.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_private_to_a_person_is_woken_as_the_waiter_of_a_wait_the_host_opened() {
    let launch_definition = definition("keyed-waiter-private");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-waiter-private-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut found = Vec::new();
    for (mob_id, service) in [(&launch_id, &launch.workgraph), (&second, &of_the_second)] {
        a_private_side_chat_of(&launch.host, mob_id, SIDE_CHATS_SOURCE, SIDE_CHAT).await;
        let held_as_private = holds_as_private(&launch.host, mob_id, SIDE_CHAT).await;
        let id = item(service, "an item a side chat waits for").await;
        let deadline = chrono::Utc::now() + chrono::Duration::seconds(4);
        let mark = model.count();
        service
            .open_wait_with_timer(
                serde_json::from_value(json!({
                    "id": id,
                    "until": "closed",
                    "deadline_at": deadline.to_rfc3339(),
                    "waiter": {
                        "kind": "owner",
                        "owner_key": member_owner_key(mob_id, SIDE_CHAT),
                    },
                }))
                .expect("a wait request"),
            )
            .await
            .expect("the host opens the wait");
        let wait_id = the_wait_on(service, &id).await;
        let to_the_waiter = told_the_deadline_passed(&id);
        let _ = model.first_showing(&to_the_waiter).await;
        let turns_of_the_waiter = model
            .sent_after(mark, STARTS_WITHIN)
            .await
            .iter()
            .filter(|sent| sent.messages.contains(&to_the_waiter))
            .count();
        found.push((
            held_as_private,
            turns_of_the_waiter,
            wait_read(service, &wait_id).await,
        ));
    }
    launch.ended(&[&second]).await;

    let woken_once = (
        true,
        1,
        json!({
            "state": "timed_out",
            "waiter_wake": "delivered",
            "owner_wake": "not_owed",
            "ended": true,
        }),
    );
    assert_eq!(
        found,
        [woken_once.clone(), woken_once],
        "in each mob: whether the side chat is held as private to a person, how many turns told \
         it that its wait ended, and how the wait reads"
    );
}

/// A wait whose deadline passes while no launch runs wakes no member
/// private to a person as the holder its member owner key names, at the
/// next launch either. In a second mob the host serves, a person opens a
/// side chat of a shared member, an item is claimed under the side chat's
/// member owner key and a member waits on it with its own tool. The launch
/// ends before the wait's deadline. The next launch over the same state
/// directory starts after it: the waiter takes its one turn, the side chat
/// takes none, and the wait reads the holder's wake owed and left to its
/// age.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_private_to_a_person_takes_no_turn_as_a_holder_at_the_next_launch_either() {
    let launch_definition = definition("keyed-holder-relaunch");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-holder-relaunch-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    a_private_side_chat_of(&launch.host, &second, SIDE_CHATS_SOURCE, SIDE_CHAT).await;
    let held_as_private = holds_as_private(&launch.host, &second, SIDE_CHAT).await;
    let waited_for = a_member_waits_for_what_is_held_under_a_key(
        &launch,
        &model,
        &of_the_second,
        &second,
        "second",
        Keyed::APrivateSideChat,
        passes_between_launches(),
    )
    .await;
    launch.ended(&[]).await;
    let ended_before_the_deadline = chrono::Utc::now() < waited_for.deadline;
    let left = waited_for.deadline + chrono::Duration::seconds(2) - chrono::Utc::now();
    tokio::time::sleep(left.to_std().unwrap_or_default()).await;

    let next = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&next.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the next launch's store has a WorkGraph");
    let wake = keyed_holders_wake(
        &next,
        &model,
        &of_the_second,
        "second",
        Keyed::APrivateSideChat,
        &waited_for,
        Awaited::CarrierArmedForTheAge,
    )
    .await;
    next.ended(&[]).await;

    assert!(
        held_as_private,
        "the second mob holds the side chat as private to a person"
    );
    assert!(
        ended_before_the_deadline,
        "the launch that opened the wait ended before the wait's deadline"
    );
    assert_eq!(
        wake,
        KeyedHoldersWake::only_the_waiter_woken("second", Keyed::APrivateSideChat),
        "the next launch ends the wait and wakes the waiter alone"
    );
}

/// The wake of a holder whose member owner key names an agent with no
/// seated member is not ended at an age and stays to be delivered, as
/// before: the agent stands, and takes no delivery now. In the launch mob
/// and in a second mob the host serves, an identity entry's member is
/// retired, so the entry stays, owed its seat; an item is claimed under
/// its member owner key and a member waits on it with its own tool. When
/// the deadline passes the waiter is woken; the holder's wake stays owed,
/// and the wait's carrier is armed for the host to ask again and not for
/// the wake's age.
#[tokio::test(flavor = "multi_thread")]
async fn a_holder_whose_member_key_names_an_agent_with_no_seated_member_is_asked_for_again() {
    let launch_definition = definition("keyed-holder-unseated");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("keyed-holder-unseated-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut held_as_the_row_says = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        held_as_the_row_says
            .push(an_agent_with_no_seated_member(&launch.host, mob_id, UNSEATED_AGENT).await);
        let waited_for = a_member_waits_for_what_is_held_under_a_key(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            Keyed::AnAgentWithNoSeatedMember,
            chrono::Duration::seconds(4),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::AnAgentWithNoSeatedMember,
                &waited_for,
                Awaited::CarrierArmedToAskAgain,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the agent as an identity entry with no seated member"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::only_the_waiter_woken_yet("launch", Keyed::AnAgentWithNoSeatedMember),
            KeyedHoldersWake::only_the_waiter_woken_yet("second", Keyed::AnAgentWithNoSeatedMember),
        ],
        "the wake of a holder that is an agent with no seated member is delivered, ends, is left \
         to its age, or has no carrier armed to ask again"
    );
}

// ---- What the lanes answer for the id of a holder's member owner key ----

/// What a lane's mob host answers when it is asked which member of a mob a
/// holder's member owner key names.
#[derive(Debug, PartialEq, Eq)]
struct Keyings {
    /// For the id of the desk of the lane's own mob, a shared member.
    of_the_desk: meerkat::surface::MobMemberNamed,
    /// For an id the lane's own mob holds nothing for.
    of_nobody: meerkat::surface::MobMemberNamed,
    /// For the id of a member whose life ended.
    of_an_ended_member: meerkat::surface::MobMemberNamed,
    /// For the id of a side chat a person opened, which its mob's roster
    /// holds as private to that person.
    of_a_private_side_chat: meerkat::surface::MobMemberNamed,
    /// For the id of an agent whose identity entry has no seated member.
    of_an_agent_with_no_seated_member: meerkat::surface::MobMemberNamed,
    /// For a name that is no member id, whose encoding a member is seated
    /// under: the member a delivery by that key reaches.
    of_a_name_its_encoding_seats: meerkat::surface::MobMemberNamed,
    /// For the id of the desk in the generated form of one incarnation of
    /// an agent (`rt:<identity>:<generation>`): no member is seated under
    /// it or under its encoding.
    of_a_generated_id: meerkat::surface::MobMemberNamed,
    /// For the desk while whether it is private to a person cannot be
    /// read, and once it can.
    of_the_desk_unread: meerkat::surface::MobMemberNamed,
    of_the_desk_read_again: meerkat::surface::MobMemberNamed,
    /// For the desk of a mob no record of the host names: the question is
    /// the wrapped host's, which states no fact.
    in_no_mob_of_the_host: meerkat::surface::MobMemberNamed,
}

/// Ask the launch's schedule mob host, through `lane`, which member a
/// holder's member owner key names. A lane answers for its own mob by the
/// rule it reads a holder's name by: from that mob's recorded membership,
/// among the members that can hold work themselves. A member the mob holds
/// as private to a person, a member whose life ended and an id the mob
/// holds nothing for are answered alike, as no member, and so is an id in
/// the generated form of one incarnation of an agent; an agent with no
/// seated member is a member still; where the private fact cannot be read
/// the lane says that it cannot say now. A key of a mob the host does not
/// serve is the wrapped host's. Answers what the lane answered, what the
/// row wants, and whether the mob holds its members as the row says.
async fn keyings_through(slug: &str, lane: Lane) -> (Keyings, Keyings, bool) {
    use crate::workgraph_admission::fail_the_read_of_a_member_in_tests;
    use meerkat::surface::MobMemberNamed;

    let lanes = TwoLanes::over(slug, lane).await;
    let own = lanes.own.clone();
    let host = &lanes.launch.host;
    let seated_as = meerkat_mob::ids::member_id_for_name(HOLDERS_NAME).into_owned();
    seat(host, &own, &seated_as).await;
    let ended = a_member_whose_life_ended(host, &own, ENDED_MEMBER).await;
    let unseated = an_agent_with_no_seated_member(host, &own, UNSEATED_AGENT).await;
    a_private_side_chat_of(host, &own, SIDE_CHATS_SOURCE, SIDE_CHAT).await;
    let held_as_the_row_says = ended && unseated && holds_as_private(host, &own, SIDE_CHAT).await;
    let handle = set_of(host)
        .handle_for(&own)
        .await
        .expect("the mob of the lane");
    let keyed = |id: &'static str| lanes.mob_host.member_keyed(own.as_str(), id);

    let of_the_desk = keyed("desk").await;
    let of_nobody = keyed(NO_MEMBERS_ID).await;
    let of_an_ended_member = keyed(ENDED_MEMBER).await;
    let of_a_private_side_chat = keyed(SIDE_CHAT).await;
    let of_an_agent_with_no_seated_member = keyed(UNSEATED_AGENT).await;
    let of_a_name_its_encoding_seats = keyed(HOLDERS_NAME).await;
    let of_a_generated_id = keyed("rt:desk:1").await;
    fail_the_read_of_a_member_in_tests(&handle, "desk", true);
    let of_the_desk_unread = keyed("desk").await;
    fail_the_read_of_a_member_in_tests(&handle, "desk", false);
    let of_the_desk_read_again = keyed("desk").await;
    let in_no_mob_of_the_host = lanes.mob_host.member_keyed(&lanes.of_no_mob, "desk").await;
    lanes.ended().await;

    let member = |id: &str| MobMemberNamed::Member {
        member_id: id.to_string(),
    };
    (
        Keyings {
            of_the_desk,
            of_nobody,
            of_an_ended_member,
            of_a_private_side_chat,
            of_an_agent_with_no_seated_member,
            of_a_name_its_encoding_seats,
            of_a_generated_id,
            of_the_desk_unread,
            of_the_desk_read_again,
            in_no_mob_of_the_host,
        },
        Keyings {
            of_the_desk: member("desk"),
            of_nobody: MobMemberNamed::NoMember,
            of_an_ended_member: MobMemberNamed::NoMember,
            of_a_private_side_chat: MobMemberNamed::NoMember,
            of_an_agent_with_no_seated_member: member(UNSEATED_AGENT),
            of_a_name_its_encoding_seats: member(&seated_as),
            of_a_generated_id: MobMemberNamed::NoMember,
            of_the_desk_unread: MobMemberNamed::NotNow,
            of_the_desk_read_again: member("desk"),
            in_no_mob_of_the_host: MobMemberNamed::CannotSay,
        },
        held_as_the_row_says,
    )
}

/// The launch mob's lane says which member of the launch mob a holder's
/// member owner key names, among the members that can hold work
/// themselves: a shared member and an agent with no seated member are
/// named; a side chat private to a person, a member whose life ended, an
/// id the mob holds nothing for and an id in the generated form of one
/// incarnation of an agent are answered alike, as no member; where the
/// private fact cannot be read the lane cannot say now. A key of a mob no
/// record names is the wrapped host's.
#[tokio::test(flavor = "multi_thread")]
async fn the_launch_mobs_lane_says_which_member_of_its_own_a_holders_key_names() {
    let (answered, wanted, held_as_the_row_says) =
        keyings_through("lane-keying", Lane::OfTheLaunchMob).await;
    assert!(
        held_as_the_row_says,
        "the mob holds the side chat as private to a person, the retired member no more and the \
         agent with no seated member as an entry"
    );
    assert_eq!(
        answered, wanted,
        "the launch mob's lane names a member that is private to a person for a holder's key, \
         tells it from an id the mob does not hold, ends a wake on a read it could not make, or \
         keeps another mob's key from the wrapped host"
    );
}

/// The same through the lane of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_served_mobs_lane_says_which_member_of_its_own_a_holders_key_names() {
    let (answered, wanted, held_as_the_row_says) =
        keyings_through("lanes-keying", Lane::OfAServedMob).await;
    assert!(
        held_as_the_row_says,
        "the mob holds the side chat as private to a person, the retired member no more and the \
         agent with no seated member as an entry"
    );
    assert_eq!(
        answered, wanted,
        "a served mob's lane names a member that is private to a person for a holder's key, \
         tells it from an id the mob does not hold, ends a wake on a read it could not make, or \
         keeps another mob's key from the wrapped host"
    );
}

// ---- The forms the id of a holder's member owner key can take ----

/// One case of the row of the forms a key's id can take: the id the
/// claim's key holds, the ids the row seats a shared member and a member
/// private to a person under, and whether the wake reaches the shared
/// member (nobody otherwise).
struct KeyForm {
    case: &'static str,
    /// The row's word for the case in the words of its turns.
    tag: &'static str,
    /// The id the member owner key holds.
    key_id: String,
    /// The id a shared member is seated under, where the case seats one.
    shared_at: Option<String>,
    /// The id a member private to a person is seated under, where the case
    /// seats one.
    private_at: Option<String>,
    /// Whether the wake reaches the shared member.
    wakes_the_shared_member: bool,
}

/// The cases: a name that is no member id, an encoded member id and a
/// marked id that is no encoding, each with the members seated where
/// another reading of the id than the one the delivery takes would land.
///
/// A lane delivers under the encoding of the name an id spells. For a name
/// and for an encoded id that is the member the id names. A marked id that
/// is no encoding spells itself, so its delivery lands under its own
/// encoding: a member seated under such an id as it is written is reached
/// by no delivery of the lane, before this change or after it, and a member
/// seated under the id's encoding is the one a delivery reaches.
fn key_forms() -> Vec<KeyForm> {
    let encoded = |name: &str| meerkat_mob::ids::member_id_for_name(name).into_owned();
    vec![
        KeyForm {
            case: "a name whose encoding seats a shared member",
            tag: "form-1",
            key_id: "clerk:north".to_string(),
            shared_at: Some(encoded("clerk:north")),
            private_at: None,
            wakes_the_shared_member: true,
        },
        KeyForm {
            case: "a name whose encoding seats a member private to a person",
            tag: "form-2",
            key_id: "scribe:south".to_string(),
            shared_at: None,
            private_at: Some(encoded("scribe:south")),
            wakes_the_shared_member: false,
        },
        KeyForm {
            case: "an encoded id that seats a shared member",
            tag: "form-3",
            key_id: encoded("warden:east"),
            shared_at: Some(encoded("warden:east")),
            private_at: None,
            wakes_the_shared_member: true,
        },
        KeyForm {
            case: "an encoded id that seats a shared member, and its own encoding a private one",
            tag: "form-4",
            key_id: encoded("porter:west"),
            shared_at: Some(encoded("porter:west")),
            private_at: Some(encoded(&encoded("porter:west"))),
            wakes_the_shared_member: false,
        },
        KeyForm {
            case: "an encoded id that seats nobody, and its own encoding a private member",
            tag: "form-5",
            key_id: encoded("usher:gate"),
            shared_at: None,
            private_at: Some(encoded(&encoded("usher:gate"))),
            wakes_the_shared_member: false,
        },
        KeyForm {
            case: "a marked id that is no encoding and seats a shared member, and its encoding \
                   nobody",
            tag: "form-6",
            key_id: "mk--a_z".to_string(),
            shared_at: Some("mk--a_z".to_string()),
            private_at: None,
            wakes_the_shared_member: false,
        },
        KeyForm {
            case: "a marked id that is no encoding and seats a shared member, and its encoding a \
                   private one",
            tag: "form-7",
            key_id: "mk--b_z".to_string(),
            shared_at: Some("mk--b_z".to_string()),
            private_at: Some(encoded("mk--b_z")),
            wakes_the_shared_member: false,
        },
        KeyForm {
            case: "a marked id that is no encoding and seats nobody, and its encoding a private \
                   member",
            tag: "form-8",
            key_id: "mk--c_z".to_string(),
            shared_at: None,
            private_at: Some(encoded("mk--c_z")),
            wakes_the_shared_member: false,
        },
    ]
}

/// A lane reads the id of a member owner key as it reads every member id
/// it is handed, and the three facts the holders' answer for a key rests on
/// hold for every id of the row above: the lane's encoding of a name into a
/// roster id is the mob's own encoding; its alias step is that encoding's
/// decode, or the id itself; and encoding what it decoded gives the id back.
#[test]
fn a_lane_reads_a_member_id_by_the_mobs_one_encoding_and_its_inverse() {
    use crate::member_comms_id::{mob_member_id_str, runtime_alias_str};
    use meerkat_mob::ids::{member_id_for_name, name_for_member_id};

    for form in key_forms() {
        for id in [Some(form.key_id), form.shared_at, form.private_at]
            .into_iter()
            .flatten()
        {
            assert_eq!(
                mob_member_id_str(&id),
                member_id_for_name(&id),
                "the lane encodes {id} as the mob does"
            );
            let alias = runtime_alias_str(&id);
            assert_eq!(
                alias,
                name_for_member_id(&id),
                "the lane's alias of {id} is the mob's decode of it"
            );
            assert!(
                alias == id || member_id_for_name(&alias) == id,
                "the alias of {id} is the id itself, or the name it encodes: {alias}"
            );
        }
    }
}

/// What a wait on an item held under one form of a key's id came to.
#[derive(Debug, PartialEq)]
struct KeyFormsWake {
    mob: &'static str,
    case: &'static str,
    /// The members of the case are seated as it says: the shared one
    /// shared, the private one private to a person.
    seated_as_the_case_says: bool,
    /// How many requests the members' model was sent that tell a holder
    /// that a wait on the item ended at the deadline.
    turns_of_the_holder: usize,
    /// The shared member of the case holds those words in its session.
    in_the_shared_members_session: bool,
    /// How the holder's wake stands, as the host reads the wait.
    owner_wake: Value,
}

/// A member owner key reaches the member the lane judged, or nobody,
/// whatever form its id takes: what the waits of the row's cases came to
/// through `lane`, and what the row wants of them.
///
/// A lane's delivery reads a key's id in both forms a member id has (a
/// name, and the name's encoding), and so does its answer of who can hold
/// work under the key. In the mob of `lane` one item is claimed under each
/// form of id: a name that is no member id, an encoded id and a marked id
/// that is no encoding. For each, a member private to a person is seated
/// where another reading of the id than the delivery's would land. The wake
/// reaches the shared member the id names, or nobody: where the id's two
/// readings are two members nobody is woken, a shared member seated under
/// a marked id that is no encoding is reached by no delivery of the lane,
/// and no member private to a person takes a turn in any case.
///
/// The launch has room for every member the row seats: a seated member
/// holds a live session from its spawn until its mob releases it, and a
/// launch of the fixture keeps eight live at once for all its mobs
/// ([`StoredHost::LIVE_SESSIONS`]), which a row that seats this many
/// members would pass only while its mob released them as fast as the row
/// seated them. Every wait is opened before the first of them ends, and
/// the requests the model was sent are then read once for all the waits,
/// when it is sent nothing more.
async fn wakes_of_every_form_of_a_keys_id(
    slug: &str,
    lane: Lane,
) -> (Vec<KeyFormsWake>, Vec<KeyFormsWake>) {
    let launch_definition = definition(slug);
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    // A waiter for every form, and the members the form seats.
    let members_seated: usize = key_forms()
        .iter()
        .map(|form| {
            1 + usize::from(form.shared_at.is_some()) + usize::from(form.private_at.is_some())
        })
        .sum();
    let launch = launched_with_room_before_its_schedule_host(
        &stored,
        &launch_id,
        &model,
        Speaks::ForTheComposition,
        members_seated,
    )
    .await
    .with_its_schedule_host(Handed::TheWorkGraphService)
    .await;
    let second = second_mob(&launch.host, definition(&format!("{slug}-second"))).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let (mob, mob_id, service) = match lane {
        Lane::OfTheLaunchMob => ("launch", &launch_id, &launch.workgraph),
        Lane::OfAServedMob => ("second", &second, &of_the_second),
    };

    let mut cases = Vec::new();
    for form in key_forms() {
        let shared = match &form.shared_at {
            Some(id) => Some(seat(&launch.host, mob_id, id).await),
            None => None,
        };
        let mut seated_as_the_case_says = true;
        if let Some(id) = &form.shared_at {
            seated_as_the_case_says &= !holds_as_private(&launch.host, mob_id, id).await;
        }
        if let Some(id) = &form.private_at {
            seated(&launch.host, mob_id, id, private_to_a_person()).await;
            seated_as_the_case_says &= holds_as_private(&launch.host, mob_id, id).await;
        }
        let waited_for = a_member_waits_for_what_is_held_under_the_key_of(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            (&form.key_id, form.tag),
            chrono::Duration::seconds(16),
        )
        .await;
        cases.push((form, shared, seated_as_the_case_says, waited_for));
    }
    // Each waiter's wake, by its words, then the turn of each holder a case
    // says is woken; then every request since the first wait was opened.
    for (.., waited_for) in &cases {
        let _ = model
            .first_showing(&told_the_deadline_passed(&waited_for.id))
            .await;
    }
    for (form, .., waited_for) in &cases {
        if form.wakes_the_shared_member {
            let _ = model
                .first_showing(&told_the_holder_the_deadline_passed(&waited_for.id))
                .await;
        }
    }
    let first_mark = cases.first().map_or(0, |(.., waited_for)| waited_for.mark);
    let since_the_first_wait = model.sent_after(first_mark, STARTS_WITHIN).await;

    let mut wakes = Vec::new();
    let mut wanted = Vec::new();
    for (form, shared, seated_as_the_case_says, waited_for) in &cases {
        let to_the_holder = told_the_holder_the_deadline_passed(&waited_for.id);
        let turns_of_the_holder = since_the_first_wait
            .iter()
            .filter(|sent| sent.messages.contains(&to_the_holder))
            .count();
        // Read only where the case says the shared member is woken: a turn
        // that went to another member is not in its session.
        let in_the_shared_members_session = match shared {
            Some(session) if form.wakes_the_shared_member && turns_of_the_holder > 0 => {
                transcript_showing(&launch.sessions, session, &to_the_holder)
                    .await
                    .contains(&to_the_holder)
            }
            _ => false,
        };
        wakes.push(KeyFormsWake {
            mob,
            case: form.case,
            seated_as_the_case_says: *seated_as_the_case_says,
            turns_of_the_holder,
            in_the_shared_members_session,
            owner_wake: wait_read(service, &waited_for.wait_id).await["owner_wake"].clone(),
        });
        wanted.push(if form.wakes_the_shared_member {
            KeyFormsWake {
                mob,
                case: form.case,
                seated_as_the_case_says: true,
                turns_of_the_holder: 1,
                in_the_shared_members_session: true,
                owner_wake: json!("delivered"),
            }
        } else {
            KeyFormsWake {
                mob,
                case: form.case,
                seated_as_the_case_says: true,
                turns_of_the_holder: 0,
                in_the_shared_members_session: false,
                owner_wake: json!("owed"),
            }
        });
    }
    launch.ended(&[&second]).await;
    (wakes, wanted)
}

/// In the launch mob, a member owner key reaches the member the launch
/// mob's lane judged, or nobody, in every form its id takes
/// ([`wakes_of_every_form_of_a_keys_id`]).
#[tokio::test(flavor = "multi_thread")]
async fn a_member_key_reaches_the_member_it_was_judged_for_or_nobody_in_every_form_of_its_id() {
    let (wakes, wanted) =
        wakes_of_every_form_of_a_keys_id("keyed-holder-forms", Lane::OfTheLaunchMob).await;
    assert_eq!(
        wakes, wanted,
        "a wake of a holder named by a member owner key reaches another member than the shared \
         one its id names, or a member private to a person takes a turn"
    );
}

/// The same in another mob the host serves, through that mob's lane.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_key_of_a_served_mob_reaches_the_member_it_was_judged_for_or_nobody_in_every_form_of_its_id()
 {
    let (wakes, wanted) =
        wakes_of_every_form_of_a_keys_id("keyed-holders-forms", Lane::OfAServedMob).await;
    assert_eq!(
        wakes, wanted,
        "a wake of a holder named by a member owner key reaches another member than the shared \
         one its id names, or a member private to a person takes a turn"
    );
}

// ---- A holder that is an agent of an identity plane with no seated member ----

/// The agent of such a row that an item names as its holder by the agent's
/// name alone.
const AGENT_NAMED_BY_NAME: &str = "archivist";
/// The agent of such a row that an item names as its holder by its member
/// owner key.
const AGENT_NAMED_BY_KEY: &str = "registrar";
/// An agent of the roster of such a row that no item names.
const BYSTANDER: &str = "usher";

/// Whose the agents of such a row are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentsOf {
    /// Each is private to a person: its labels name the person.
    APerson,
    /// Each is shared: private to no one.
    NoOne,
}

/// How the mob of such a row comes to hold its agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeldAs {
    /// A host configures each in the roster of the lane's identity plane:
    /// the plane registers it, and a delivery to it seats it again.
    AgentsOfTheRoster,
    /// Each is seated through the mob set with custody of its identity
    /// entry: an entry the lane's identity plane neither registered nor
    /// created.
    EntriesInCustody,
}

/// The row of an agent a host configures in the roster of an identity
/// plane: the fixture's profile, turn-driven, and, when `agents_of` says
/// so, the label that names the person the agent is private to.
fn an_agent_of_the_roster(
    name: &str,
    agents_of: AgentsOf,
) -> crate::identity_first::DurableAgentSpec {
    let mut agent = configured_agent(name);
    agent.runtime_mode_override = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    if agents_of == AgentsOf::APerson {
        agent.labels = private_to_a_person();
    }
    agent
}

/// Whether, within a minute, the mob behind `handle` holds `identity` as an
/// identity entry with no seated member, and no roster entry.
async fn held_with_no_seated_member(
    handle: &meerkat_mob::MobHandle,
    identity: &meerkat_mob::AgentIdentity,
) -> bool {
    let until = tokio::time::Instant::now() + STARTS_WITHIN;
    loop {
        let unseated = matches!(
            handle.identity_entry(identity),
            Ok(meerkat_mob::IdentityEntryRead::Entry(view))
                if matches!(view.standing, meerkat_mob::EntryStanding::Unseated(_))
        ) && handle
            .get_member(identity)
            .await
            .expect("the roster is read")
            .is_none();
        if unseated || tokio::time::Instant::now() >= until {
            return unseated;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Retire the member of the roster agent `name` of the mob `mob_id`: its
/// identity entry outlives the retirement and stays, owed its seat. Answers
/// whether the mob held the agent as the row says: first seated by its
/// roster, private to a person or not as `agents_of` says, and then, within
/// a minute of the retirement, as an identity entry with no seated member.
async fn an_agent_of_the_roster_with_no_seated_member(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
    agents_of: AgentsOf,
) -> bool {
    let identity = meerkat_mob::AgentIdentity::from(name);
    let handle = set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");
    let seated_as_the_row_says = handle
        .get_member(&identity)
        .await
        .expect("the roster is read")
        .is_some()
        && holds_as_private(host, mob_id, name).await == (agents_of == AgentsOf::APerson);
    set_of(host)
        .mob_retire(mob_id, identity.clone())
        .await
        .expect("the agent's member is retired");
    seated_as_the_row_says && held_with_no_seated_member(&handle, &identity).await
}

/// Seat the agent `name` in the mob `mob_id` through the mob set, with
/// custody of its identity entry and, when `agents_of` says so, the label
/// that names the person it is private to, and retire its member: the entry
/// outlives the retirement and stays. The mob's identity plane neither
/// registered the entry nor created it. Answers whether the mob held the
/// agent as the row says: first seated, private to a person or not as
/// `agents_of` says; then, within a minute of the retirement, as an
/// identity entry with no seated member; and, for an agent private to a
/// person, held within a minute as a person's own by the launch's record of
/// whom its members are private to.
async fn an_entry_in_custody_with_no_seated_member(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    name: &str,
    agents_of: AgentsOf,
) -> bool {
    use crate::mob_announcements::MemberPerson;

    let identity = meerkat_mob::AgentIdentity::from(name);
    let mut spec = SpawnMemberSpec::new("worker", identity.clone());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    if agents_of == AgentsOf::APerson {
        spec = spec.with_labels(private_to_a_person());
    }
    set_of(host)
        .mob_spawn_spec(mob_id, spec.with_entry_custody(true))
        .await
        .expect("the identity entry is seated");
    let handle = set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");
    let seated_as_the_row_says = handle
        .get_member(&identity)
        .await
        .expect("the roster is read")
        .is_some()
        && holds_as_private(host, mob_id, name).await == (agents_of == AgentsOf::APerson);
    handle
        .retire(identity.clone())
        .await
        .expect("the entry's member is retired");
    let unseated = held_with_no_seated_member(&handle, &identity).await;
    let recorded_as_the_row_says = match agents_of {
        AgentsOf::NoOne => true,
        AgentsOf::APerson => {
            let record = host.mob_runtime().private_owners();
            let until = tokio::time::Instant::now() + STARTS_WITHIN;
            loop {
                let private = matches!(
                    record.person_of(mob_id.as_str(), name),
                    MemberPerson::Private(_)
                );
                if private || tokio::time::Instant::now() >= until {
                    break private;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    seated_as_the_row_says && unseated && recorded_as_the_row_says
}

/// An agent of such a row, as an item names it as its holder.
struct NamedAgent {
    /// The agent's name.
    name: &'static str,
    /// How the item names it, in the row's words.
    named: &'static str,
    /// The owner key the claim writes.
    key: Value,
    /// The row's word for it, in the words of its turns and in its call
    /// ids.
    tag: &'static str,
}

/// The two agents of such a row in the mob `mob_id`, as two items name
/// them: the first by its name alone, the second by its member owner key.
fn the_named_agents(mob_id: &MobId) -> [NamedAgent; 2] {
    [
        NamedAgent {
            name: AGENT_NAMED_BY_NAME,
            named: "by its name alone",
            key: json!({ "kind": "agent", "id": AGENT_NAMED_BY_NAME }),
            tag: "agent-named-by-its-name",
        },
        NamedAgent {
            name: AGENT_NAMED_BY_KEY,
            named: "by its member owner key",
            key: member_owner_key(mob_id, AGENT_NAMED_BY_KEY),
            tag: "agent-named-by-its-key",
        },
    ]
}

/// What the wake of a holder that is an agent with no seated member comes
/// to in such a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComesTo {
    /// The wake seats the agent and it takes one turn as the holder.
    SeatedAndWoken,
    /// Nothing is seated and nobody takes a turn: the wake stays owed and
    /// the host asks again.
    AskedForAgain,
    /// Nothing is seated and nobody takes a turn: the wake stays owed and
    /// is left to its age, as the wake of a name or key that names no
    /// member is.
    LeftToItsAge,
}

/// What a wait on an item held by an agent with no seated member came to
/// once its deadline passed.
#[derive(Debug, PartialEq)]
struct UnseatedAgentsWake {
    mob: &'static str,
    /// How the item names the agent.
    named: &'static str,
    /// Before the wait, the mob held the agent as the row says
    /// ([`an_agent_of_the_roster_with_no_seated_member`],
    /// [`an_entry_in_custody_with_no_seated_member`]).
    held_as_the_row_says: bool,
    /// The item's owner is the key the claim wrote.
    claimed_as_written: bool,
    /// How many requests the members' model was sent that tell the waiter
    /// that its wait ended at the deadline.
    turns_of_the_waiter: usize,
    /// How many that tell a holder that a wait on the item ended at the
    /// deadline.
    turns_of_the_holder: usize,
    /// How the wait reads then.
    reads: Value,
    /// How the wait's carrier stands then.
    carrier: Carrier,
    /// The mob holds a member under the agent's name then.
    seated_then: bool,
}

impl UnseatedAgentsWake {
    /// What the row wants of the wait on an item that names an agent
    /// `named`, in the mob the row calls `mob`, where the holder's wake
    /// comes to `comes_to`.
    fn wanted(mob: &'static str, named: &'static str, comes_to: ComesTo) -> Self {
        let woken = comes_to == ComesTo::SeatedAndWoken;
        let owner_wake = if woken { "delivered" } else { "owed" };
        Self {
            mob,
            named,
            held_as_the_row_says: true,
            claimed_as_written: true,
            turns_of_the_waiter: 1,
            turns_of_the_holder: usize::from(woken),
            reads: json!({
                "state": "timed_out",
                "waiter_wake": "delivered",
                "owner_wake": owner_wake,
                "ended": true,
            }),
            carrier: match comes_to {
                ComesTo::SeatedAndWoken => Carrier::NoneListed,
                ComesTo::AskedForAgain => Carrier::DueBeforeTheAge,
                ComesTo::LeftToItsAge => Carrier::DueAtTheAge,
            },
            seated_then: woken,
        }
    }
}

/// Compose an identity plane on the mob of `lane`, with `roster` as its
/// roster, before the launch's schedule firing host is spawned, as a
/// gateway composes it: the launch mob's by the runtime's own install, a
/// served mob's attached to that mob. The roster pass seats every agent of
/// the roster.
async fn an_identity_plane_on_the_lanes_mob(
    before: &mut LaunchedBeforeItsScheduleHost,
    lane: Lane,
    second: &MobId,
    roster: &[crate::identity_first::DurableAgentSpec],
) {
    match lane {
        Lane::OfTheLaunchMob => {
            let plane = identity_context(before.host.mob_runtime(), "launch");
            Box::pin(
                before
                    .host
                    .install_and_bootstrap_identity_first_context(plane, roster),
            )
            .await
            .expect("the launch mob's identity bootstrap");
        }
        Lane::OfAServedMob => {
            let mob = before
                .host
                .resolve_mob(Some(second))
                .await
                .expect("the second mob of the host resolves");
            let plane = identity_context(mob.mob_runtime(), "second");
            mob.attach_identity_first_context(Arc::clone(&plane))
                .await
                .expect("a host attaches an identity context to its second mob");
            Box::pin(plane.bootstrap_roster(roster))
                .await
                .expect("the second mob's roster");
        }
    }
}

/// What the waits on two items held by two agents with no seated member
/// came to through `lane`, what the row wants of them, and what the
/// launch's record of whom its members are private to said of each agent
/// before the waits were opened (for the reader of a red row: the row
/// wants nothing of it).
///
/// The mob of `lane` has an identity plane, composed before the launch's
/// schedule firing host is spawned, as a gateway composes it. It holds two
/// agents, private to a person or shared as `agents_of` says, in the way
/// `held` says: agents of the plane's roster, each seated by the roster
/// pass, or entries seated through the mob set with custody of their
/// identity entry, which the plane neither registered nor created. The
/// member of each is then retired: its identity entry stays, with no seated
/// member. One item is claimed under the name of the first alone and one
/// under the member owner key of the second, as the host writes a claim; a
/// member waits on each with its own tool. Both waits are opened before the
/// first of them ends.
///
/// A shared agent of the roster is a member still: the wake seats it and it
/// takes one turn, told that a wait on the item it held ended. A shared
/// entry in custody is seated by no wake: nobody takes a turn as the
/// holder, the wake stays owed and the host asks again. An agent private to
/// a person holds no work, whichever way the mob holds it: nobody takes a
/// turn as the holder, the mob seats no member under the agent's name, and
/// the wait reads as the wait of a name or key that names no member that
/// can hold work, its carrier armed for the time the wake may end at.
async fn wakes_of_agents_with_no_seated_member(
    slug: &str,
    lane: Lane,
    held: HeldAs,
    agents_of: AgentsOf,
) -> (Vec<UnseatedAgentsWake>, Vec<UnseatedAgentsWake>, String) {
    let launch_definition = definition(slug);
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let mut before =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&before.host, definition(&format!("{slug}-second"))).await;
    let roster = match held {
        HeldAs::AgentsOfTheRoster => vec![
            an_agent_of_the_roster(AGENT_NAMED_BY_NAME, agents_of),
            an_agent_of_the_roster(AGENT_NAMED_BY_KEY, agents_of),
        ],
        HeldAs::EntriesInCustody => vec![an_agent_of_the_roster(BYSTANDER, AgentsOf::NoOne)],
    };
    an_identity_plane_on_the_lanes_mob(&mut before, lane, &second, &roster).await;
    let launch = before
        .with_its_schedule_host(Handed::TheWorkGraphService)
        .await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let (mob, mob_id, service) = match lane {
        Lane::OfTheLaunchMob => ("launch", &launch_id, &launch.workgraph),
        Lane::OfAServedMob => ("second", &second, &of_the_second),
    };
    let comes_to = match (held, agents_of) {
        (_, AgentsOf::APerson) => ComesTo::LeftToItsAge,
        (HeldAs::AgentsOfTheRoster, AgentsOf::NoOne) => ComesTo::SeatedAndWoken,
        (HeldAs::EntriesInCustody, AgentsOf::NoOne) => ComesTo::AskedForAgain,
    };

    let agents = the_named_agents(mob_id);
    let mut held_as_the_row_says = Vec::new();
    for agent in &agents {
        held_as_the_row_says.push(match held {
            HeldAs::AgentsOfTheRoster => {
                an_agent_of_the_roster_with_no_seated_member(
                    &launch.host,
                    mob_id,
                    agent.name,
                    agents_of,
                )
                .await
            }
            HeldAs::EntriesInCustody => {
                an_entry_in_custody_with_no_seated_member(
                    &launch.host,
                    mob_id,
                    agent.name,
                    agents_of,
                )
                .await
            }
        });
    }
    let said_by_the_record = {
        let record = launch.host.mob_runtime().private_owners();
        agents
            .iter()
            .map(|agent| {
                format!(
                    "{}: {:?}",
                    agent.name,
                    record.person_of(mob_id.as_str(), agent.name)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut waits = Vec::new();
    for agent in &agents {
        waits.push(
            a_member_waits_for_what_is_held_under(
                &launch,
                &model,
                service,
                mob_id,
                mob,
                (agent.key.clone(), agent.tag),
                chrono::Duration::seconds(16),
            )
            .await,
        );
    }
    // Each waiter's wake, by its words; then what the holder's wake comes
    // to: the turn that tells a holder and the store listing no carrier of
    // the wait, or the wait's carrier armed for the host to ask again, or
    // armed for the time the wake may end at; then every request since the
    // first wait was opened, once the model is sent nothing more.
    for waited_for in &waits {
        let _ = model
            .first_showing(&told_the_deadline_passed(&waited_for.id))
            .await;
    }
    for waited_for in &waits {
        match comes_to {
            ComesTo::SeatedAndWoken => {
                let _ = model
                    .first_showing(&told_the_holder_the_deadline_passed(&waited_for.id))
                    .await;
                Carrier::awaited_as(&launch, waited_for, Carrier::NoneListed).await;
            }
            ComesTo::AskedForAgain => {
                Carrier::awaited_as(&launch, waited_for, Carrier::DueBeforeTheAge).await;
            }
            ComesTo::LeftToItsAge => {
                Carrier::awaited_as(&launch, waited_for, Carrier::DueAtTheAge).await;
            }
        }
    }
    let first_mark = waits.first().map_or(0, |waited_for| waited_for.mark);
    let since_the_first_wait = model.sent_after(first_mark, STARTS_WITHIN).await;
    let handle = set_of(&launch.host)
        .handle_for(mob_id)
        .await
        .expect("the mob of the host");

    let mut wakes = Vec::new();
    let mut wanted = Vec::new();
    for ((agent, held_as_the_row_says), waited_for) in
        agents.iter().zip(held_as_the_row_says).zip(&waits)
    {
        let turns_showing = |words: &str| {
            since_the_first_wait
                .iter()
                .filter(|sent| sent.messages.contains(words))
                .count()
        };
        wakes.push(UnseatedAgentsWake {
            mob,
            named: agent.named,
            held_as_the_row_says,
            claimed_as_written: waited_for.claimed_under_the_key,
            turns_of_the_waiter: turns_showing(&told_the_deadline_passed(&waited_for.id)),
            turns_of_the_holder: turns_showing(&told_the_holder_the_deadline_passed(
                &waited_for.id,
            )),
            reads: wait_read(service, &waited_for.wait_id).await,
            carrier: Carrier::of(&launch, waited_for).await,
            seated_then: handle
                .get_member(&meerkat_mob::AgentIdentity::from(agent.name))
                .await
                .expect("the roster is read")
                .is_some(),
        });
        wanted.push(UnseatedAgentsWake::wanted(mob, agent.named, comes_to));
    }
    launch.ended(&[&second]).await;
    (wakes, wanted, said_by_the_record)
}

/// In the launch mob, an agent private to a person that has no seated
/// member takes no turn as the holder of an item, whether the item names
/// it by its name alone or by its member owner key, and the wake seats
/// nothing ([`wakes_of_agents_with_no_seated_member`]).
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_private_to_a_person_with_no_seated_member_takes_no_turn_as_a_holder() {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-private-agent",
        Lane::OfTheLaunchMob,
        HeldAs::AgentsOfTheRoster,
        AgentsOf::APerson,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "an agent private to a person with no seated member is seated by the wake of a holder, \
         takes a turn as one, or its wake is not left to its age (the record of private members \
         said of {said_by_the_record})"
    );
}

/// The same in another mob the host serves, through that mob's lane.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_of_a_served_mob_private_to_a_person_with_no_seated_member_takes_no_turn_as_a_holder()
 {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-private-agents",
        Lane::OfAServedMob,
        HeldAs::AgentsOfTheRoster,
        AgentsOf::APerson,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "an agent private to a person with no seated member is seated by the wake of a holder, \
         takes a turn as one, or its wake is not left to its age (the record of private members \
         said of {said_by_the_record})"
    );
}

/// In the launch mob, a shared agent that has no seated member is a member
/// still: the wake of a holder seats it and it takes one turn, whether the
/// item names it by its name alone or by its member owner key
/// ([`wakes_of_agents_with_no_seated_member`]).
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_agent_with_no_seated_member_is_seated_and_woken_as_a_holder() {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-shared-agent",
        Lane::OfTheLaunchMob,
        HeldAs::AgentsOfTheRoster,
        AgentsOf::NoOne,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "a shared agent with no seated member is not seated by the wake of a holder, or takes \
         no turn or more than one as the holder (the record of private members said of \
         {said_by_the_record})"
    );
}

/// The same in another mob the host serves, through that mob's lane.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_agent_of_a_served_mob_with_no_seated_member_is_seated_and_woken_as_a_holder() {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-shared-agents",
        Lane::OfAServedMob,
        HeldAs::AgentsOfTheRoster,
        AgentsOf::NoOne,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "a shared agent with no seated member is not seated by the wake of a holder, or takes \
         no turn or more than one as the holder (the record of private members said of \
         {said_by_the_record})"
    );
}

/// In the launch mob, whose lane has an identity plane, an identity entry
/// the plane neither registered nor created is seated by no wake of a
/// holder: a shared one with no seated member takes no turn, whether an
/// item names it by its name alone or by its member owner key, no member is
/// seated under its name, and the wake stays owed for the host to ask again
/// ([`wakes_of_agents_with_no_seated_member`]).
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_entry_in_custody_with_no_seated_member_is_seated_by_no_wake_of_a_holder() {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-shared-entry",
        Lane::OfTheLaunchMob,
        HeldAs::EntriesInCustody,
        AgentsOf::NoOne,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "a shared identity entry the lane's plane did not register is seated by the wake of a \
         holder, takes a turn as one, or its wake is not asked for again (the record of private \
         members said of {said_by_the_record})"
    );
}

/// The same in another mob the host serves, through that mob's lane.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_entry_in_custody_of_a_served_mob_with_no_seated_member_is_seated_by_no_wake_of_a_holder()
 {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-shared-entries",
        Lane::OfAServedMob,
        HeldAs::EntriesInCustody,
        AgentsOf::NoOne,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "a shared identity entry the lane's plane did not register is seated by the wake of a \
         holder, takes a turn as one, or its wake is not asked for again (the record of private \
         members said of {said_by_the_record})"
    );
}

/// In the launch mob, such an entry that is private to a person holds no
/// work: with no seated member it takes no turn as a holder, nothing is
/// seated, and its wake is left to its age, as the wake of a name or key
/// that names no member is, and does not end at once
/// ([`wakes_of_agents_with_no_seated_member`]).
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_in_custody_private_to_a_person_with_no_seated_member_is_left_to_its_age_as_a_holder()
 {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-private-entry",
        Lane::OfTheLaunchMob,
        HeldAs::EntriesInCustody,
        AgentsOf::APerson,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "an identity entry private to a person with no seated member is seated by the wake of a \
         holder, takes a turn as one, or its wake is not left to its age \
         (the record of private members said of {said_by_the_record})"
    );
}

/// The same in another mob the host serves, through that mob's lane.
#[tokio::test(flavor = "multi_thread")]
async fn an_entry_in_custody_of_a_served_mob_private_to_a_person_with_no_seated_member_is_left_to_its_age_as_a_holder()
 {
    let (wakes, wanted, said_by_the_record) = wakes_of_agents_with_no_seated_member(
        "unseated-private-entries",
        Lane::OfAServedMob,
        HeldAs::EntriesInCustody,
        AgentsOf::APerson,
    )
    .await;
    assert_eq!(
        wakes, wanted,
        "an identity entry private to a person with no seated member is seated by the wake of a \
         holder, takes a turn as one, or its wake is not left to its age \
         (the record of private members said of {said_by_the_record})"
    );
}

// ---- What the launch's mob host answers, with its guard, for such an agent ----

/// The schedule mob host of `host`'s launch with the guard a gateway
/// composes in front of its lanes: the launch's own composition of the two
/// ([`crate::schedule_wiring::guarded_launch_mob_host_over`]), handed what
/// a gateway hands it
/// ([`crate::gateway_composition::spawn_gateway_schedule_host`]) but for
/// the two things a row sets: `under` in place of the host of the mob set,
/// and `record` as the record of whom the gateway's members are private to.
fn guarded_launch_mob_host(
    host: &UnifiedRuntime,
    schedules: &meerkat::ScheduleService,
    under: Arc<dyn meerkat::surface::SurfaceScheduleMobHost>,
    record: &crate::private_owners::PrivateOwners,
) -> Arc<dyn meerkat::surface::SurfaceScheduleMobHost> {
    let fires = crate::schedule_wiring::EndedHolderFires::new(
        record,
        crate::member_key::DefaultMob::new(host.mob_handle().mob_id().clone()),
    )
    .over_host_mobs(host.mob_resolver());
    crate::schedule_wiring::guarded_launch_mob_host_over(
        under,
        host.mob_handle(),
        host.identity_runtime_ref().cloned(),
        Some(host.mob_resolver()),
        Some(fires),
        schedules,
    )
}

/// What a schedule mob host answers for one holder: which member the
/// holder's name names, and which member the id of its member owner key
/// names.
type NamedAndKeyed = (
    meerkat::surface::MobMemberNamed,
    meerkat::surface::MobMemberNamed,
);

/// Ask `mob_host` both questions for the holder `id` of the mob `mob_id`.
async fn named_and_keyed(
    mob_host: &Arc<dyn meerkat::surface::SurfaceScheduleMobHost>,
    mob_id: &str,
    id: &str,
) -> NamedAndKeyed {
    (
        mob_host.member_named(mob_id, id).await,
        mob_host.member_keyed(mob_id, id).await,
    )
}

/// What the launch's schedule mob host answers, with its guard, for the
/// holders of such a row.
#[derive(Debug, PartialEq, Eq)]
struct GuardedAnswers {
    /// Over which record of private members the guard was composed.
    over: &'static str,
    /// For an agent of the roster that is private to a person and has no
    /// seated member.
    of_a_private_agent: NamedAndKeyed,
    /// For an agent of the roster that is shared and has no seated member.
    of_a_shared_agent: NamedAndKeyed,
    /// For a shared member the mob's roster holds.
    of_a_seated_shared_member: NamedAndKeyed,
    /// For an id the mob holds nothing for.
    of_nobody: NamedAndKeyed,
}

/// Ask the launch's schedule mob host, with its guard and through `lane`,
/// which member a holder's name and a holder's member owner key name, for
/// two agents of the roster of the lane's identity plane that have no
/// seated member, one private to a person and one shared, for a shared
/// member the roster holds, and for an id the mob holds nothing for. The
/// guard is composed three times: over the launch's own record of whom its
/// members are private to; over a record that holds nothing, so that the
/// agent's own record alone says whose it is; and over a record that holds
/// the names of the shared agent and of the seated shared member as a
/// person's own, as an earlier holder of each name leaves it.
///
/// What the mob holds now decides, over every record: an agent private to
/// a person is answered as an id the mob holds nothing for, by its name and
/// by its key; a shared agent is a member still, and so is the shared
/// member its roster holds. Answers what the host answered over each
/// record, what the row wants, and whether the mob holds its agents and
/// its member as the row says.
async fn guarded_answers_through(
    slug: &str,
    lane: Lane,
) -> (Vec<GuardedAnswers>, Vec<GuardedAnswers>, bool) {
    use meerkat::surface::MobMemberNamed;

    let launch_definition = definition(slug);
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let mut before =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&before.host, definition(&format!("{slug}-second"))).await;
    let roster = [
        an_agent_of_the_roster(AGENT_NAMED_BY_NAME, AgentsOf::APerson),
        an_agent_of_the_roster(AGENT_NAMED_BY_KEY, AgentsOf::NoOne),
    ];
    an_identity_plane_on_the_lanes_mob(&mut before, lane, &second, &roster).await;
    let own = match lane {
        Lane::OfTheLaunchMob => launch_id.clone(),
        Lane::OfAServedMob => second.clone(),
    };
    let host = &before.host;
    seat(host, &own, SHARED_HOLDER).await;
    let held_as_the_row_says = an_agent_of_the_roster_with_no_seated_member(
        host,
        &own,
        AGENT_NAMED_BY_NAME,
        AgentsOf::APerson,
    )
    .await
        && an_agent_of_the_roster_with_no_seated_member(
            host,
            &own,
            AGENT_NAMED_BY_KEY,
            AgentsOf::NoOne,
        )
        .await
        && !holds_as_private(host, &own, SHARED_HOLDER).await;

    let nothing_recorded = crate::private_owners::PrivateOwners::default();
    // What an earlier holder of each name leaves: the name held as a
    // person's own, though what holds it now is shared.
    let of_earlier_holders = crate::private_owners::PrivateOwners::default();
    for name in [AGENT_NAMED_BY_KEY, SHARED_HOLDER] {
        of_earlier_holders.record(own.as_str(), name, Some(&private_to_a_person()));
    }
    let mut answered = Vec::new();
    let mut wanted = Vec::new();
    for (over, record) in [
        (
            "the launch's own record",
            host.mob_runtime().private_owners(),
        ),
        ("a record that holds nothing", &nothing_recorded),
        (
            "a record that holds the shared names as a person's own",
            &of_earlier_holders,
        ),
    ] {
        let under = HostUnderTheWrappers::answering(MobIdentityHolding::NotHeldHere);
        let mob_host = guarded_launch_mob_host(host, &before.schedules.service, under, record);
        answered.push(GuardedAnswers {
            over,
            of_a_private_agent: named_and_keyed(&mob_host, own.as_str(), AGENT_NAMED_BY_NAME).await,
            of_a_shared_agent: named_and_keyed(&mob_host, own.as_str(), AGENT_NAMED_BY_KEY).await,
            of_a_seated_shared_member: named_and_keyed(&mob_host, own.as_str(), SHARED_HOLDER)
                .await,
            of_nobody: named_and_keyed(&mob_host, own.as_str(), NO_MEMBERS_ID).await,
        });
        let member = |id: &str| MobMemberNamed::Member {
            member_id: id.to_string(),
        };
        wanted.push(GuardedAnswers {
            over,
            of_a_private_agent: (MobMemberNamed::NoMember, MobMemberNamed::NoMember),
            of_a_shared_agent: (member(AGENT_NAMED_BY_KEY), member(AGENT_NAMED_BY_KEY)),
            of_a_seated_shared_member: (member(SHARED_HOLDER), member(SHARED_HOLDER)),
            of_nobody: (MobMemberNamed::NoMember, MobMemberNamed::NoMember),
        });
    }
    shut_down(&before.host, &[&second]).await;
    (answered, wanted, held_as_the_row_says)
}

/// The launch's schedule mob host, with its guard, names no member of the
/// launch mob for an agent private to a person that has no seated member,
/// by its name or by its member owner key, exactly as for an id the mob
/// holds nothing for; a shared agent with no seated member is named
/// ([`guarded_answers_through`]).
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_names_no_member_for_a_private_agent_with_no_seated_member() {
    let (answered, wanted, held_as_the_row_says) =
        guarded_answers_through("guarded-answer", Lane::OfTheLaunchMob).await;
    assert!(
        held_as_the_row_says,
        "the mob holds each agent first as a seated member of its roster, private to a person or \
         shared, and then as an identity entry with no seated member, and its seated member as \
         private to no one"
    );
    assert_eq!(
        answered, wanted,
        "the launch's mob host names a member for an agent private to a person with no seated \
         member, tells it from an id the mob does not hold, or names none for a shared agent or \
         for a shared member its roster holds"
    );
}

/// The same for the agents of another mob the host serves.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_names_no_member_for_a_private_agent_of_a_served_mob_with_no_seated_member()
 {
    let (answered, wanted, held_as_the_row_says) =
        guarded_answers_through("guarded-answers", Lane::OfAServedMob).await;
    assert!(
        held_as_the_row_says,
        "the mob holds each agent first as a seated member of its roster, private to a person or \
         shared, and then as an identity entry with no seated member, and its seated member as \
         private to no one"
    );
    assert_eq!(
        answered, wanted,
        "the launch's mob host names a member for an agent private to a person with no seated \
         member, tells it from an id the mob does not hold, or names none for a shared agent or \
         for a shared member its roster holds"
    );
}

/// A stand-in for the host of the mob set in the row of a mob no lane
/// serves: it names a member for every name, as the stock host does for a
/// member its mob holds, and states nothing for the id of a key, as the
/// stock host does. It takes no delivery.
struct HostThatNamesAMember;

#[async_trait]
impl meerkat::surface::SurfaceScheduleMobHost for HostThatNamesAMember {
    async fn probe_mob_target(
        &self,
        _binding: &meerkat::MobTargetBinding,
    ) -> Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::InvalidSchedule(
            "the row asks this host for no probe".to_string(),
        ))
    }

    async fn deliver_mob_target(
        &self,
        _occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _binding: &meerkat::MobTargetBinding,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::InvalidSchedule(
            "the row asks this host for no delivery".to_string(),
        ))
    }

    async fn member_named(&self, _mob_id: &str, name: &str) -> meerkat::surface::MobMemberNamed {
        meerkat::surface::MobMemberNamed::Member {
            member_id: name.to_string(),
        }
    }
}

/// The guard stands in front of the host of the mob set too, and judges a
/// holder of a mob that no lane serves by the record of whom the gateway's
/// members are private to. For a mob no lane of the launch serves, the host
/// under the lanes names a member for a holder's name and states nothing
/// for a holder's key, so that the delivery by the key would decide. A
/// member the record holds as private to a person is answered as no member,
/// by its name and by its key; a member the record holds as shared is
/// answered as the host under the lanes answered.
#[tokio::test(flavor = "multi_thread")]
async fn the_launchs_mob_host_names_no_member_for_a_private_member_of_a_mob_no_lane_serves() {
    use meerkat::surface::MobMemberNamed;

    let launch_definition = definition("guarded-no-lane");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let before =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let of_no_lane = format!("mob-workgraph-no-lane-{}", uuid::Uuid::new_v4().simple());
    let record = crate::private_owners::PrivateOwners::default();
    record.record(&of_no_lane, "aide", Some(&private_to_a_person()));
    record.record(&of_no_lane, "bench", Some(&BTreeMap::new()));
    let mob_host = guarded_launch_mob_host(
        &before.host,
        &before.schedules.service,
        Arc::new(HostThatNamesAMember),
        &record,
    );

    let of_the_private_member = named_and_keyed(&mob_host, &of_no_lane, "aide").await;
    let of_the_shared_member = named_and_keyed(&mob_host, &of_no_lane, "bench").await;
    shut_down(&before.host, &[]).await;

    assert_eq!(
        (of_the_private_member, of_the_shared_member),
        (
            (MobMemberNamed::NoMember, MobMemberNamed::NoMember),
            (
                MobMemberNamed::Member {
                    member_id: "bench".to_string()
                },
                MobMemberNamed::CannotSay
            ),
        ),
        "the launch's mob host names a member of a mob no lane serves that the record holds as \
         private to a person, lets the delivery by its key decide, or does not hand on what the \
         host under the lanes answered for a shared member"
    );
}

// ---- The wake of such an agent reads as the wake of an id no member holds ----

/// What the threads of a row's own runtime write to the log, at the level
/// of a warning and above.
#[derive(Clone, Default)]
struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl CapturedLog {
    /// The lines written so far.
    fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&held(&self.0))
            .lines()
            .map(str::to_string)
            .collect()
    }
}

impl std::io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        held(&self.0).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CapturedLog {
    type Writer = CapturedLog;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Run `row` on a runtime of its own, with every line any of its threads
/// writes to the log at the level of a warning or above captured: the wait
/// host writes from the tasks of the schedule firing host, not from the
/// row's own.
fn with_the_log_captured<Row>(row: impl FnOnce(CapturedLog) -> Row) -> Row::Output
where
    Row: std::future::Future,
{
    let captured = CapturedLog::default();
    let _anchor = crate::test_diagnostics::capture_anchor();
    let dispatch = tracing::Dispatch::new(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .without_time()
            .with_writer(captured.clone())
            .finish(),
    );
    let for_threads = dispatch.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .on_thread_start(move || {
            // Each thread of the runtime writes to the capture for as long
            // as it lives.
            std::mem::forget(tracing::dispatcher::set_default(&for_threads));
        })
        .build()
        .expect("the row's runtime");
    let _here = tracing::dispatcher::set_default(&dispatch);
    runtime.block_on(row(captured))
}

/// How the wake of a holder reads once the deadline of its wait passed and
/// the wake was left owed.
#[derive(Debug, PartialEq)]
struct OwedHoldersWake {
    /// How the wait reads.
    reads: Value,
    /// How the wait's carrier stands.
    carrier: Carrier,
    /// How many requests the members' model was sent that tell a holder
    /// that a wait on the item ended at the deadline.
    turns_of_the_holder: usize,
    /// The reason and the words the wait host last wrote of the wake when
    /// it left it owed: its log line, from the reason on. `None` where it
    /// wrote no such line.
    left_owed_with: Option<String>,
}

/// The holders of the row of [`owed_holders_wakes_through`], each with the
/// row's word for it.
const HOLDERS_THAT_READ_ALIKE: [&str; 4] = [
    "a private agent named by its name",
    "nobody named by a name",
    "a private agent named by its key",
    "nobody named by a key",
];

/// How the wakes of four holders read through `lane` once the deadlines of
/// the waits on their items passed ([`HOLDERS_THAT_READ_ALIKE`]): two agents
/// of the roster of the lane's identity plane that are private to a person
/// and have no seated member, one named by its name alone and one by its
/// member owner key, and a name and a key that name no member of the mob.
/// `log` is the captured log of the row's runtime.
///
/// Each reads by three things: how the wait reads and how its carrier
/// stands; whether a holder took a turn; and the reason and the words the
/// wait host wrote when it left the wake owed. Answers them in the order of
/// [`HOLDERS_THAT_READ_ALIKE`], and whether the mob held the two agents as
/// the row says.
async fn owed_holders_wakes_through(
    slug: &str,
    lane: Lane,
    log: CapturedLog,
) -> (Vec<OwedHoldersWake>, bool) {
    let launch_definition = definition(slug);
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let mut before =
        launched_before_its_schedule_host(&stored, &launch_id, &model, Speaks::ForTheComposition)
            .await;
    let second = second_mob(&before.host, definition(&format!("{slug}-second"))).await;
    let roster = [
        an_agent_of_the_roster(AGENT_NAMED_BY_NAME, AgentsOf::APerson),
        an_agent_of_the_roster(AGENT_NAMED_BY_KEY, AgentsOf::APerson),
    ];
    an_identity_plane_on_the_lanes_mob(&mut before, lane, &second, &roster).await;
    let launch = before
        .with_its_schedule_host(Handed::TheWorkGraphService)
        .await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");
    let (mob, mob_id, service) = match lane {
        Lane::OfTheLaunchMob => ("launch", &launch_id, &launch.workgraph),
        Lane::OfAServedMob => ("second", &second, &of_the_second),
    };
    let mut held_as_the_row_says = true;
    for name in [AGENT_NAMED_BY_NAME, AGENT_NAMED_BY_KEY] {
        held_as_the_row_says &= an_agent_of_the_roster_with_no_seated_member(
            &launch.host,
            mob_id,
            name,
            AgentsOf::APerson,
        )
        .await;
    }

    let keys = [
        (
            json!({ "kind": "agent", "id": AGENT_NAMED_BY_NAME }),
            "private-agent-by-its-name",
        ),
        (
            json!({ "kind": "agent", "id": NO_MEMBERS_ID }),
            "nobody-by-a-name",
        ),
        (
            member_owner_key(mob_id, AGENT_NAMED_BY_KEY),
            "private-agent-by-its-key",
        ),
        (member_owner_key(mob_id, NO_MEMBERS_ID), "nobody-by-a-key"),
    ];
    let mut waits = Vec::new();
    for (key, tag) in keys {
        waits.push(
            a_member_waits_for_what_is_held_under(
                &launch,
                &model,
                service,
                mob_id,
                mob,
                (key, tag),
                chrono::Duration::seconds(24),
            )
            .await,
        );
    }
    // Each waiter's wake, by its words; then each wait's carrier armed for
    // the time the holder's wake may end at, which a wake that is delivered
    // or asked for again never comes to; then every request since the first
    // wait was opened, once the model is sent nothing more.
    for waited_for in &waits {
        let _ = model
            .first_showing(&told_the_deadline_passed(&waited_for.id))
            .await;
    }
    for waited_for in &waits {
        Carrier::awaited_as(&launch, waited_for, Carrier::DueAtTheAge).await;
    }
    let first_mark = waits.first().map_or(0, |waited_for| waited_for.mark);
    let since_the_first_wait = model.sent_after(first_mark, STARTS_WITHIN).await;
    let lines = log.lines();

    let mut wakes = Vec::new();
    for waited_for in &waits {
        let to_the_holder = told_the_holder_the_deadline_passed(&waited_for.id);
        let holders_wake = format!("workgraph-wait:{}:owner", waited_for.wait_id);
        wakes.push(OwedHoldersWake {
            reads: wait_read(service, &waited_for.wait_id).await,
            carrier: Carrier::of(&launch, waited_for).await,
            turns_of_the_holder: since_the_first_wait
                .iter()
                .filter(|sent| sent.messages.contains(&to_the_holder))
                .count(),
            left_owed_with: lines
                .iter()
                .rev()
                .find(|line| line.contains(&holders_wake) && line.contains("wake stays owed"))
                .and_then(|line| line.split_once(" reason="))
                .map(|(_, from_the_reason_on)| from_the_reason_on.to_string()),
        });
    }
    launch.ended(&[&second]).await;
    (wakes, held_as_the_row_says)
}

/// The row of [`owed_holders_wakes_through`] for `lane`: the wake of an
/// agent private to a person with no seated member reads exactly as the
/// wake of a name or a key that names no member of the mob, in each of the
/// two forms: the wait and its carrier, no turn of a holder, and the reason
/// and the words the wait host left it owed with.
fn a_private_agents_wake_reads_as_nobodys(slug: &'static str, lane: Lane) {
    let (wakes, held_as_the_row_says) =
        with_the_log_captured(|log| owed_holders_wakes_through(slug, lane, log));
    assert!(
        held_as_the_row_says,
        "the mob holds each agent first as a seated member of its roster, private to a person, \
         and then as an identity entry with no seated member"
    );
    let left_to_its_age = |wake: &OwedHoldersWake| {
        wake.reads
            == json!({
                "state": "timed_out",
                "waiter_wake": "delivered",
                "owner_wake": "owed",
                "ended": true,
            })
            && wake.carrier == Carrier::DueAtTheAge
            && wake.turns_of_the_holder == 0
            && wake.left_owed_with.is_some()
    };
    let mut wrong = Vec::new();
    for (pair, holders) in wakes.chunks(2).zip(HOLDERS_THAT_READ_ALIKE.chunks(2)) {
        let ([private, nobody], [of_private, of_nobody]) = (pair, holders) else {
            wrong.push("a holder with no other to read against".to_string());
            continue;
        };
        if private != nobody || !left_to_its_age(nobody) {
            wrong.push(format!(
                "{of_private}: {private:?}\n{of_nobody}: {nobody:?}"
            ));
        }
    }
    assert!(
        wakes.len() == HOLDERS_THAT_READ_ALIKE.len() && wrong.is_empty(),
        "the wake of an agent private to a person with no seated member does not read as the \
         wake of a holder that names no member, or neither is left to its age with a reason:\n{}",
        wrong.join("\n")
    );
}

/// In the launch mob, the wake of an agent private to a person with no
/// seated member reads as the wake of a holder that names no member
/// ([`a_private_agents_wake_reads_as_nobodys`]).
#[test]
fn the_wake_of_a_private_agent_with_no_seated_member_reads_as_the_wake_of_no_member() {
    a_private_agents_wake_reads_as_nobodys("unseated-reads-alike", Lane::OfTheLaunchMob);
}

/// The same in another mob the host serves, through that mob's lane.
#[test]
fn the_wake_of_a_private_agent_of_a_served_mob_with_no_seated_member_reads_as_the_wake_of_no_member()
 {
    a_private_agents_wake_reads_as_nobodys("unseated-read-alike", Lane::OfAServedMob);
}

// ---- A holder its claim names by the session owner key of a member's session ----

/// The session owner key of `session`, as a claim writes it.
fn session_owner_key(session: &meerkat_core::types::SessionId) -> Value {
    json!({ "kind": "session", "id": session.to_string() })
}

/// [`a_member_waits_for_what_is_held_under_a_key`] where the claim names its
/// holder by a session owner key: the key of the session the member `holder`
/// of the mob `holders_mob` is seated in now. The item is of `service`'s
/// realm and a member of the mob `mob_id` (called `mob` in the row) waits on
/// it; `tag` is the row's word for the holder in the words of its turns and
/// in its call ids.
async fn a_member_waits_for_what_is_held_under_the_session_of(
    launch: &Launched,
    model: &Scripted,
    service: &WorkGraphService,
    waiters: (&MobId, &'static str),
    holder: (&MobId, &str),
    tag: &str,
    deadline_after: chrono::Duration,
) -> HeldUnderAKey {
    let (mob_id, mob) = waiters;
    let (holders_mob, holder) = holder;
    let session = session_of(&launch.host, holders_mob, holder).await;
    a_member_waits_for_what_is_held_under(
        launch,
        model,
        service,
        mob_id,
        mob,
        (session_owner_key(&session), tag),
        deadline_after,
    )
    .await
}

/// A member its mob holds as private to a person takes no turn for a wait on
/// an item whose claim names the member's session as its holder, as it takes
/// none where the claim names it by its member owner key. In the launch mob
/// and in a second mob the host serves, a person opens a side chat of a
/// shared member; an item is claimed under the session owner key of the side
/// chat's session, and a member waits on it with its own tool. The item
/// stays open. When the deadline passes the waiter takes exactly one more
/// turn, told that its wait ended; no member takes a turn as a holder; and
/// the wait reads as the wait of a member owner key its mob wakes no holder
/// under: ended at the deadline, the waiter woken, the holder's wake owed,
/// and the wait's carrier armed for the time that wake may end at.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_private_to_a_person_takes_no_turn_as_a_holder_named_by_the_key_of_its_session() {
    let launch_definition = definition("session-holder-private");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("session-holder-private-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut held_as_the_row_says = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        held_as_the_row_says.push(members_of_a_keyed_holders_row(&launch.host, mob_id).await);
        let waited_for = a_member_waits_for_what_is_held_under_the_session_of(
            &launch,
            &model,
            service,
            (mob_id, mob),
            (mob_id, SIDE_CHAT),
            "side-chats-session",
            chrono::Duration::seconds(8),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::APrivateSideChat,
                &waited_for,
                Awaited::CarrierArmedForTheAge,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the side chat as private to a person, the shared member not, and the \
         retired member no more"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::only_the_waiter_woken("launch", Keyed::APrivateSideChat),
            KeyedHoldersWake::only_the_waiter_woken("second", Keyed::APrivateSideChat),
        ],
        "a member private to a person takes a turn as the holder the key of its session names, \
         or its wait reads another way than the wait of a member owner key its mob wakes no \
         holder under"
    );
}

/// A shared member is woken as the holder the key of its session names. In
/// the launch mob and in a second mob the host serves, an item is claimed
/// under the session owner key of a shared member's session and a member
/// waits on it with its own tool; a side chat private to a person sits in
/// the same mob. When the deadline passes the waiter and the holder each
/// take exactly one more turn, the wait reads both wakes delivered, and no
/// carrier of the wait is left armed for a later time.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_member_is_woken_as_a_holder_named_by_the_key_of_its_session() {
    let launch_definition = definition("session-holder-shared");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("session-holder-shared-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut held_as_the_row_says = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        held_as_the_row_says.push(members_of_a_keyed_holders_row(&launch.host, mob_id).await);
        let waited_for = a_member_waits_for_what_is_held_under_the_session_of(
            &launch,
            &model,
            service,
            (mob_id, mob),
            (mob_id, SHARED_HOLDER),
            "shared-members-session",
            chrono::Duration::seconds(4),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::ASharedMember,
                &waited_for,
                Awaited::HoldersTurn,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the side chat as private to a person, the shared member not, and the \
         retired member no more"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::both_woken_once("launch", Keyed::ASharedMember),
            KeyedHoldersWake::both_woken_once("second", Keyed::ASharedMember),
        ],
        "the waiter and the shared member the key of its session names are each woken once"
    );
}

/// A member is woken as a holder only in the realm of its own mob, whichever
/// way the claim names it. In the launch mob and in a second mob the host
/// serves, an item of the mob's realm is claimed under the session owner key
/// of the session of a shared member of the other mob, and a member of the
/// mob waits on it with its own tool. When the deadline passes the waiter
/// takes exactly one more turn; the member of the other mob takes no turn as
/// a holder; and the wait reads the holder's wake owed, with the wait's
/// carrier armed for the time that wake may end at.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_of_another_mob_takes_no_turn_as_a_holder_named_by_the_key_of_its_session() {
    let launch_definition = definition("session-holder-elsewhere");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    // Both mobs' members are seated before either wait is opened: the launch
    // has room for all of them at once.
    let launch = launched_with_room_before_its_schedule_host(
        &stored,
        &launch_id,
        &model,
        Speaks::ForTheComposition,
        16,
    )
    .await
    .with_its_schedule_host(Handed::TheWorkGraphService)
    .await;
    let second = second_mob(&launch.host, definition("session-holder-elsewhere-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mobs = [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ];
    let mut held_as_the_row_says = Vec::new();
    for (_, mob_id, _) in mobs {
        held_as_the_row_says.push(members_of_a_keyed_holders_row(&launch.host, mob_id).await);
    }
    let mut wakes = Vec::new();
    for ((mob, mob_id, service), the_other_mob) in mobs.into_iter().zip([&second, &launch_id]) {
        let waited_for = a_member_waits_for_what_is_held_under_the_session_of(
            &launch,
            &model,
            service,
            (mob_id, mob),
            (the_other_mob, SHARED_HOLDER),
            "other-mobs-members-session",
            chrono::Duration::seconds(8),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::ASharedMember,
                &waited_for,
                Awaited::CarrierArmedForTheAge,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        held_as_the_row_says,
        [true, true],
        "each mob holds the side chat as private to a person, the shared member not, and the \
         retired member no more"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::only_the_waiter_woken("launch", Keyed::ASharedMember),
            KeyedHoldersWake::only_the_waiter_woken("second", Keyed::ASharedMember),
        ],
        "a member of another mob takes a turn as the holder the key of its session names, or \
         the wait reads another way than the wait of a member owner key outside the realm of \
         its mob"
    );
}

/// The member of a row of a holder named by the key of the session it had,
/// whose life ends before the wait is opened.
const ENDED_HOLDER_OF_A_SESSION: &str = "leaver-of-a-session";

/// A member whose life ended takes no turn for a wait on an item whose claim
/// names the session that member had, and the wait reads as the wait of the
/// member's own member owner key. In the launch mob and in a second mob the
/// host serves, a member is seated and then retired; an item is claimed
/// under the session owner key of the session it was seated in, and a member
/// waits on it with its own tool. The item stays open. When the deadline
/// passes the waiter takes exactly one more turn, told that its wait ended;
/// no member takes a turn as a holder; and the wait reads the holder's wake
/// owed, with the wait's carrier armed for the time that wake may end at.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_whose_life_ended_takes_no_turn_as_a_holder_named_by_the_key_of_the_session_it_had()
 {
    let launch_definition = definition("session-holder-ended");
    let launch_id = launch_definition.id.clone();
    let stored = StoredHost::of(launch_definition);
    let model = Arc::new(Scripted::default());
    let launch = launched(&stored, &launch_id, &model, Speaks::ForTheComposition).await;
    let second = second_mob(&launch.host, definition("session-holder-ended-second")).await;
    let of_the_second = meerkat_mob::mob_scoped_workgraph_service(&launch.workgraph, &second)
        .expect("the second mob has a realm")
        .expect("the launch's store has a WorkGraph");

    let mut lives_ended = Vec::new();
    let mut wakes = Vec::new();
    for (mob, mob_id, service) in [
        ("launch", &launch_id, &launch.workgraph),
        ("second", &second, &of_the_second),
    ] {
        let (ended, the_session_it_had) = a_member_whose_life_ended_and_the_session_it_had(
            &launch.host,
            mob_id,
            ENDED_HOLDER_OF_A_SESSION,
        )
        .await;
        lives_ended.push(ended);
        let waited_for = a_member_waits_for_what_is_held_under(
            &launch,
            &model,
            service,
            mob_id,
            mob,
            (
                session_owner_key(&the_session_it_had),
                "ended-members-session",
            ),
            chrono::Duration::seconds(8),
        )
        .await;
        wakes.push(
            keyed_holders_wake(
                &launch,
                &model,
                service,
                mob,
                Keyed::AnEndedMember,
                &waited_for,
                Awaited::CarrierArmedForTheAge,
            )
            .await,
        );
    }
    launch.ended(&[&second]).await;

    assert_eq!(
        lives_ended,
        [true, true],
        "in each mob the member's life ended before the wait was opened"
    );
    assert_eq!(
        wakes,
        [
            KeyedHoldersWake::only_the_waiter_woken("launch", Keyed::AnEndedMember),
            KeyedHoldersWake::only_the_waiter_woken("second", Keyed::AnEndedMember),
        ],
        "a member whose life ended takes a turn as the holder the key of the session it had \
         names, or its wait reads another way than the wait of its member owner key"
    );
}
