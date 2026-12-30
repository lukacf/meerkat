//! A member's scheduled fire on Meta's internal lane, with its wake: a
//! dormant member is woken before the work items its wake refers to are
//! read, and each member lane carries the wake's context or gets the
//! released delivery. The lane of the host's other mobs resolves no mob for
//! a fire with a wake of a form no lane delivers.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;

use meerkat_core::types::SessionId;

use super::super::*;

/// Hang guard of the dormant member row. Each wait it bounds is woken by the
/// event it waits for; the bound only turns a hang into a failure.
const WAIT: Duration = Duration::from_mins(1);

/// The roster name of the row's member.
const MEMBER: &str = "item-watcher";

/// One read of a work item for a wake: the session it was asked as, and
/// whether the mob held the member unmaterialized at that moment.
type ReadAsWhom = (SessionId, bool);

/// A wake reader that answers one text for every work item and keeps, for
/// each read, as which session it was asked and whether the member's mob
/// held the member unmaterialized then.
struct MaterializationAtTheRead {
    handle: MobHandle,
    member: meerkat_mob::ids::AgentIdentity,
    reads: Arc<Mutex<Vec<ReadAsWhom>>>,
}

#[async_trait]
impl meerkat::ScheduleWakeReader for MaterializationAtTheRead {
    async fn read_work_item(&self, target: &SessionId, _id: &str) -> meerkat::ScheduleWakeRead {
        self.reads.lock().expect("reads lock").push((
            target.clone(),
            self.handle.member_unmaterialized(&self.member),
        ));
        meerkat::ScheduleWakeRead::Current {
            text: "status: as the member reads it".to_string(),
        }
    }
}

/// Release the member's materialization and wait until its mob holds it
/// unmaterialized: the member keeps its session and has no live session
/// actor. A release refused for now (the member's runtime binding has not
/// landed yet) is asked again at the next machine state change.
async fn make_dormant(handle: &MobHandle, member: &meerkat_mob::ids::AgentIdentity) {
    let mut changes = handle.machine_state_changes();
    tokio::time::timeout(WAIT, async {
        loop {
            let released = handle.release_member(member).await;
            if matches!(
                released,
                Err(meerkat_mob::MobError::LifecycleOperationPending { .. })
            ) {
                changes
                    .changed()
                    .await
                    .expect("the mob keeps publishing its machine state");
                continue;
            }
            released.expect("the member is released");
            break;
        }
        while !handle.member_unmaterialized(member) {
            changes
                .changed()
                .await
                .expect("the mob keeps publishing its machine state");
        }
    })
    .await
    .expect("the release settles");
}

/// A scheduled fire at a dormant member of a mob a Meta host serves, on the
/// internal lane: the member (seated, its session kept, no live session
/// actor: the ordinary state after a restart or under lazy loading) is
/// woken before the work item its wake refers to is read, so the read is
/// made as a live session, and the fire is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dormant_members_fire_on_the_internal_lane_wakes_it_before_its_work_item_is_read() {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let state = temp_dir.path().join("state");
    std::fs::create_dir_all(&state).expect("state dir");
    let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
        meerkat_store::SqliteSessionStore::open(
            state.join(crate::storage_layout::CANONICAL_SESSIONS_DB_FILE_NAME),
        )
        .expect("session store"),
    );
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new(
            state.join(crate::storage_layout::RUNTIME_DB_FILE_NAME),
        )
        .expect("runtime store"),
    );
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let client: Arc<dyn meerkat_client::LlmClient> = Arc::new(
        meerkat_client::TestClient::for_provider(meerkat_core::Provider::OpenAI),
    );
    let mut builder = meerkat::FactoryAgentBuilder::new(
        meerkat::AgentFactory::new(&state).comms(true),
        meerkat::Config::default(),
    );
    builder.default_llm_client = Some(Arc::clone(&client));
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
        session_store.clone(),
    )));
    builder.default_blob_store = Some(blob_store.clone());
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    builder.default_detached_job_store = Some(Arc::clone(&jobs));
    let delivery =
        crate::mob_handle_runtime::MobRuntimeDelivery::new(Arc::clone(&runtime_store), jobs);
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(
            Arc::clone(&runtime_store),
            Arc::clone(&blob_store),
        )
        .expect("runtime machine"),
    );
    let sessions = Arc::new(PersistentSessionService::new(
        builder,
        16,
        session_store,
        runtime_store,
        blob_store,
    ));
    let mob_id = format!("dormant-wake-{}", uuid::Uuid::new_v4().simple());
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.general]\nmodel = \"gpt-5.5\"\n\
         external_addressable = true\n\n[profiles.general.tools]\ncomms = true\n"
    ))
    .expect("mob definition");
    let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        sessions,
    )
    .with_session_runtime_adapter(machine)
    .expect("the session runtime owner")
    .with_runtime_delivery(delivery)
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(client),
    });
    let runtime = crate::UnifiedRuntime::bootstrap(
        mob_spec,
        crate::MetaConfig {
            modules: vec![],
            discovery: crate::DiscoverySpec {
                namespace: "dormant-wake".to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        Duration::from_secs(2),
    )
    .await
    .expect("bootstrap the runtime");
    let handle = runtime.mob_handle();
    let member = meerkat_mob::ids::AgentIdentity::from(MEMBER);
    runtime
        .spawn_many(vec![
            meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("general"),
                member.clone(),
            )
            .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ])
        .await
        .expect("spawn the member");
    let member_session = handle
        .resolve_bridge_session_id(&member)
        .await
        .expect("the member has a session");
    make_dormant(&handle, &member).await;

    let schedule_service = meerkat::ScheduleService::new(Arc::new(
        meerkat::MemoryScheduleStore::new(),
    ) as Arc<dyn meerkat::ScheduleStore>);
    let schedule = schedule_service
        .create_with_options(
            CreateScheduleRequest {
                name: Some("dormant-wake".to_string()),
                description: None,
                trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                    start_at_utc: chrono::Utc::now(),
                    every_seconds: 60,
                    end_at_utc: None,
                }),
                target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                    mob_id: mob_id.clone(),
                    member_id: crate::member_comms_id::mob_member_id(MEMBER).to_string(),
                    action: ScheduledMobAction::Send {
                        content: meerkat_core::ContentInput::Text(
                            "look at the item this wake reads".to_string(),
                        ),
                        render_metadata: None,
                    },
                })),
                misfire_policy: meerkat::MisfirePolicy::Skip,
                overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat::MissingTargetPolicy::Skip,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            },
            &meerkat::ScheduleDefinitionOptions::default()
                .with_read_at_wake(vec![meerkat::ScheduleWakeReference::work_item("item-1")]),
        )
        .await
        .expect("schedule create");
    let occurrence = schedule_service
        .list_occurrences(&schedule.schedule_id)
        .await
        .expect("list occurrences")
        .into_iter()
        .next()
        .expect("the create planned an occurrence");
    let reads = Arc::new(Mutex::new(Vec::new()));
    let adapter = meerkat::surface::SharedScheduleTargetAdapter::new(
        schedule_service,
        Arc::new(NoSessionDeliveries),
        Arc::new(InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime: None,
                fires: None,
            },
        }),
    )
    .with_wake_reader(Arc::new(MaterializationAtTheRead {
        handle: handle.clone(),
        member: member.clone(),
        reads: Arc::clone(&reads),
    }));

    let delivery_identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let dispatch = meerkat::ScheduleTargetDelivery::deliver_occurrence(
        &adapter,
        &occurrence,
        &delivery_identity,
    )
    .await
    .expect("the fire is answered");
    let terminal = dispatch.completion.await.expect("the fire's terminal");
    let reads = reads.lock().expect("reads lock").clone();
    runtime.shutdown().await;

    assert!(
        terminal.delivery_failure_reason.is_none(),
        "the dormant member takes the fire: {terminal:?}"
    );
    assert_eq!(
        reads,
        vec![(member_session, false)],
        "the work item is read once, as the member's session, after the member was woken \
         (the flag says whether its mob still held it unmaterialized at the read)"
    );
}

/// A session host for the wake-lane rows: every target of theirs is a
/// mob member's, so nothing reaches it.
struct NoSessionDeliveries;

#[async_trait]
impl meerkat::surface::SurfaceScheduleSessionHost for NoSessionDeliveries {
    async fn probe_session_target(
        &self,
        _binding: &meerkat::SessionTargetBinding,
    ) -> Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError> {
        Ok(meerkat::TargetProbeOutcome::Ready)
    }

    async fn materialize_session(
        &self,
        _occurrence: &meerkat::Occurrence,
        _create: &meerkat::SessionMaterializationSpec,
    ) -> Result<meerkat_core::types::SessionId, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::Internal(
            "the wake-lane rows materialize no session".to_string(),
        ))
    }

    async fn deliver_prompt(
        &self,
        _session_id: &meerkat_core::types::SessionId,
        _occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _dispatch: meerkat::surface::ScheduledPromptDispatch,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::Internal(
            "the wake-lane rows deliver to no session".to_string(),
        ))
    }

    async fn deliver_event(
        &self,
        _session_id: &meerkat_core::types::SessionId,
        _occurrence: &meerkat::Occurrence,
        _identity: &meerkat::ScheduleDeliveryIdentity,
        _dispatch: meerkat::surface::ScheduledEventDispatch,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        Err(meerkat::ScheduleDomainError::Internal(
            "the wake-lane rows deliver to no session".to_string(),
        ))
    }
}

/// An LLM client that keeps the text of every request it is sent.
struct RequestKeepingLlmClient {
    requests: Arc<std::sync::Mutex<Vec<String>>>,
}
impl meerkat_client::LlmClient for RequestKeepingLlmClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> std::pin::Pin<
        Box<
            dyn futures::Stream<Item = Result<meerkat_client::LlmEvent, meerkat_client::LlmError>>
                + Send
                + 'a,
        >,
    > {
        self.requests
            .lock()
            .expect("requests lock")
            .push(format!("{request:?}"));
        let [usage, done] = crate::mob_handle_runtime::test_llm_usage::usage_then_done(
            request,
            meerkat_core::Provider::OpenAI,
            meerkat_core::types::StopReason::EndTurn,
        );
        Box::pin(futures::stream::iter(vec![
            Ok(meerkat_client::LlmEvent::TextDelta {
                delta: "done".to_string(),
                meta: None,
            }),
            Ok(usage),
            Ok(done),
        ]))
    }
    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }
    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<(), meerkat_client::LlmError>>
                + Send
                + 'async_trait,
        >,
    >
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// The authored prompt of the wake-lane rows' schedule.
const WAKE_LANE_PROMPT: &str = "run the wake-lane digest";

/// What one wake-lane row saw: the terminal of the fire's delivery, and
/// the model requests that held the schedule's authored prompt.
struct WakeLaneFire {
    terminal: meerkat::DeliveryTerminal,
    prompt_requests: Vec<String>,
}

/// Fire one occurrence of a schedule that sends to a mob member of
/// `mode`, through a shared adapter over Meta's internal delivery host:
/// on the direct member lane, or on the identity runtime's lane when
/// `through_identity_runtime`. The adapter composes the wake, as it
/// does for every fired occurrence.
async fn wake_lane_fire(
    mode: meerkat_mob::MobRuntimeMode,
    through_identity_runtime: bool,
) -> WakeLaneFire {
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let factory = meerkat::AgentFactory::new(temp_dir.path()).comms(true);
    let session_service = Arc::new(meerkat::build_ephemeral_service(
        factory,
        Config::default(),
        4,
    ));
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "wake-lane"

[profiles.general]
model = "gpt-5.5"
external_addressable = {}

[profiles.general.tools]
comms = true
"#,
        !through_identity_runtime
    ))
    .expect("wake-lane mob definition");
    let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        session_service,
    )
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(RequestKeepingLlmClient {
            requests: Arc::clone(&requests),
        })),
    });
    let runtime = crate::UnifiedRuntime::bootstrap(
        mob_spec,
        crate::MetaConfig {
            modules: vec![],
            discovery: crate::DiscoverySpec {
                namespace: "wake-lane".to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        Duration::from_secs(2),
    )
    .await
    .expect("bootstrap the wake-lane runtime");
    let handle = runtime.mob_handle();

    let (roster_identity, member_id, identity_runtime) = if through_identity_runtime {
        let roster_id = crate::member_comms_id::mob_member_id_str("digest:main").into_owned();
        let roster_identity = meerkat_mob::ids::AgentIdentity::from(roster_id.clone());
        let mut member_spec = meerkat_mob::SpawnMemberSpec::new(
            meerkat_mob::ProfileName::from("general"),
            roster_identity.clone(),
        )
        .with_runtime_mode(mode);
        member_spec.continuity_intent = meerkat_mob::SpawnContinuityIntent::DurableIdentity {
            continuity_key: roster_id.clone(),
        };
        handle
            .ensure_member(member_spec)
            .await
            .expect("spawn the identity-first member");
        let public_member_alias =
            crate::member_comms_id::runtime_alias_str(&roster_id).into_owned();
        let identity = crate::identity_first::AgentIdentity::parse(&public_member_alias)
            .expect("the roster id decodes to a durable identity");
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("identity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "wake-lane".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(crate::identity_first::MobSessionBridge::new(
                    handle.clone(),
                ))),
                default_timeout: None,
            },
        ));
        identity_runtime
            .register(crate::identity_first::DurableAgentSpec {
                identity,
                profile: meerkat_mob::ProfileName::from("general"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                // The registration seats the member in the spec's mode:
                // without one it is the profile's default, autonomous.
                runtime_mode_override: Some(mode),
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        (roster_identity, roster_id, Some(identity_runtime))
    } else {
        let roster_identity = meerkat_mob::ids::AgentIdentity::from("digest-owner");
        runtime
            .spawn_many(vec![
                meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("general"),
                    roster_identity.clone(),
                )
                .with_runtime_mode(mode),
            ])
            .await
            .expect("spawn the member");
        (
            roster_identity,
            crate::member_comms_id::mob_member_id("digest-owner").to_string(),
            None,
        )
    };
    if mode == meerkat_mob::MobRuntimeMode::AutonomousHost {
        handle
            .wait_for_members_kickoff_complete(
                std::slice::from_ref(&roster_identity),
                // A settle bound only: the rows check state, not elapsed time.
                Some(Duration::from_secs(30)),
            )
            .await
            .expect("the member's kickoff settles");
    }

    let schedule_service = meerkat::ScheduleService::new(Arc::new(
        meerkat::MemoryScheduleStore::new(),
    ) as Arc<dyn meerkat::ScheduleStore>);
    let schedule = schedule_service
        .create(CreateScheduleRequest {
            name: Some("wake-lane".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                mob_id: "wake-lane".to_string(),
                member_id,
                action: ScheduledMobAction::Send {
                    content: meerkat_core::ContentInput::Text(WAKE_LANE_PROMPT.to_string()),
                    render_metadata: None,
                },
            })),
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
            missing_target_policy: meerkat::MissingTargetPolicy::Skip,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("schedule create");
    let occurrence = schedule_service
        .list_occurrences(&schedule.schedule_id)
        .await
        .expect("list occurrences")
        .into_iter()
        .next()
        .expect("the create planned an occurrence");
    let adapter = meerkat::surface::SharedScheduleTargetAdapter::new(
        schedule_service,
        Arc::new(NoSessionDeliveries),
        Arc::new(InternalDeliveryScheduleMobHost {
            inner: Arc::new(NoopScheduleMobHost::new("unused fallback")),
            lane: MobInternalLane {
                handle: handle.clone(),
                identity_runtime,
                fires: None,
            },
        }),
    );
    let delivery_identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let dispatch = meerkat::ScheduleTargetDelivery::deliver_occurrence(
        &adapter,
        &occurrence,
        &delivery_identity,
    )
    .await
    .expect("the fire is answered");
    let terminal = dispatch.completion.await.expect("the fire's terminal");

    let prompt_requests = || -> Vec<String> {
        requests
            .lock()
            .expect("requests lock")
            .iter()
            .filter(|request| request.contains(WAKE_LANE_PROMPT))
            .cloned()
            .collect()
    };
    // A fire that was admitted starts the member's turn; a refused one
    // starts none, and its row fails on the terminal.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while terminal.delivery_failure_reason.is_none()
        && prompt_requests().is_empty()
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    runtime.shutdown().await;
    WakeLaneFire {
        terminal,
        prompt_requests: prompt_requests(),
    }
}

/// The turn a scheduled fire starts in a turn-driven member holds the
/// wake's own line, composed by the adapter and carried by the lane.
fn assert_the_turn_holds_the_wake(fire: &WakeLaneFire) {
    assert!(
        fire.terminal.delivery_failure_reason.is_none(),
        "the fire is delivered: {:?}",
        fire.terminal
    );
    assert_eq!(
        fire.prompt_requests.len(),
        1,
        "the fire starts one turn: {:?}",
        fire.terminal
    );
    assert!(
        fire.prompt_requests[0].contains("Scheduled wake:"),
        "the turn's model request holds the wake's line: {}",
        fire.prompt_requests[0]
    );
}

/// An autonomous member takes work through its inbox, which carries no
/// turn context: its scheduled fire is the released delivery, once, and
/// never a failed fire.
fn assert_the_released_delivery_once(fire: &WakeLaneFire) {
    assert!(
        fire.terminal.delivery_failure_reason.is_none(),
        "an autonomous member's fire is delivered, not refused: {:?}",
        fire.terminal
    );
    assert_eq!(
        fire.prompt_requests.len(),
        1,
        "the fire starts one turn: {:?}",
        fire.terminal
    );
    assert!(
        !fire.prompt_requests[0].contains("Scheduled wake:"),
        "the inbox delivery carries no wake line: {}",
        fire.prompt_requests[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_driven_members_fire_carries_its_wake_on_the_direct_lane() {
    let fire = wake_lane_fire(meerkat_mob::MobRuntimeMode::TurnDriven, false).await;
    assert_the_turn_holds_the_wake(&fire);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_driven_members_fire_carries_its_wake_through_the_identity_runtime() {
    let fire = wake_lane_fire(meerkat_mob::MobRuntimeMode::TurnDriven, true).await;
    assert_the_turn_holds_the_wake(&fire);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_autonomous_members_fire_is_the_released_delivery_once_on_the_direct_lane() {
    let fire = wake_lane_fire(meerkat_mob::MobRuntimeMode::AutonomousHost, false).await;
    assert_the_released_delivery_once(&fire);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_autonomous_members_fire_is_the_released_delivery_once_through_the_identity_runtime() {
    let fire = wake_lane_fire(meerkat_mob::MobRuntimeMode::AutonomousHost, true).await;
    assert_the_released_delivery_once(&fire);
}

/// A runtime whose mob is `mob_id`, with one profile and no member, for the
/// row on the host-wide lane.
async fn host_lane_runtime(mob_id: &str) -> (tempfile::TempDir, crate::UnifiedRuntime) {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let factory = meerkat::AgentFactory::new(temp_dir.path()).comms(true);
    let session_service = Arc::new(meerkat::build_ephemeral_service(
        factory,
        Config::default(),
        4,
    ));
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.general]
model = "gpt-5.5"
external_addressable = true

[profiles.general.tools]
comms = true
"#
    ))
    .expect("host-lane mob definition");
    let mob_spec = crate::mob_handle_runtime::MobBootstrapSpec::new(
        definition,
        meerkat_mob::MobStorage::in_memory(),
        session_service,
    )
    .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
        allow_ephemeral_sessions: true,
        notify_orchestrator_on_resume: true,
        default_llm_client: Some(Arc::new(RequestKeepingLlmClient {
            requests: Arc::new(std::sync::Mutex::new(Vec::new())),
        })),
    });
    let runtime = crate::UnifiedRuntime::bootstrap(
        mob_spec,
        crate::MetaConfig {
            modules: vec![],
            discovery: crate::DiscoverySpec {
                namespace: mob_id.to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        Duration::from_secs(2),
    )
    .await
    .expect("bootstrap the host-lane runtime");
    (temp_dir, runtime)
}

/// The lane of the host's other mobs resolves no mob for a fire with a wake
/// of a form no lane delivers. A prompt that brings a system prompt of its
/// own, for a member of another mob the host serves and has not loaded (a
/// target only an occurrence stored before a schedule's create refused it
/// can hold), is the wrapped host's: the mob set is asked for no resolve,
/// which is what loads a mob. A plain prompt for the same member is a
/// lane's, and that fire resolves the mob.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_of_a_form_no_lane_delivers_resolves_no_mob_of_the_host() {
    let (_first_dir, first) = host_lane_runtime("wake-host-first").await;
    let (_second_dir, second) = host_lane_runtime("wake-host-second").await;
    let second_id = second.mob_handle().mob_id().clone();
    let resolver = first
        .mob_resolver()
        .serving_a_second_mob_in_tests(&second.mob_resolver())
        .not_loaded_in_tests();
    let host = launch_mob_host_over(
        Arc::new(NoopScheduleMobHost::new("the wrapped host")),
        first.mob_handle(),
        None,
        Some(resolver.clone()),
        None,
    );

    let schedule_service = meerkat::ScheduleService::new(Arc::new(
        meerkat::MemoryScheduleStore::new(),
    ) as Arc<dyn meerkat::ScheduleStore>);
    let member_of_the_second_mob =
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: second_id.to_string(),
            role: "general".to_string(),
            member: "digest-owner".to_string(),
        });
    // A schedule's create refuses a member's identity target whose prompt
    // brings a system prompt of its own, so such a target is held only by
    // an occurrence stored before that refusal. The row makes that
    // occurrence from a planned one: the same occurrence with the stored
    // form of the target.
    let target = |system_prompt: Option<String>| {
        TargetBinding::identity(meerkat::IdentityTargetBinding::resumable(
            member_of_the_second_mob.clone(),
            meerkat::ScheduledSessionAction::Prompt {
                prompt: meerkat_core::ContentInput::Text(WAKE_LANE_PROMPT.to_string()),
                system_prompt,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ))
    };
    let schedule = schedule_service
        .create(CreateScheduleRequest {
            name: None,
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: target(None),
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
            missing_target_policy: meerkat::MissingTargetPolicy::Skip,
            labels: BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("schedule create");
    let plain = schedule_service
        .list_occurrences(&schedule.schedule_id)
        .await
        .expect("list occurrences")
        .into_iter()
        .next()
        .expect("the create planned an occurrence");
    let mut with_a_system_prompt = plain.clone();
    with_a_system_prompt.target_snapshot = target(Some("a system prompt of its own".to_string()));
    let adapter = meerkat::surface::SharedScheduleTargetAdapter::new(
        schedule_service,
        Arc::new(NoSessionDeliveries),
        host,
    );

    // What the fire's delivery answers is the wrapped host's and the
    // session host's; the row reads only what the mob set was asked.
    let _ = meerkat::ScheduleTargetDelivery::deliver_occurrence(
        &adapter,
        &with_a_system_prompt,
        &meerkat::ScheduleDeliveryIdentity::for_occurrence(&with_a_system_prompt),
    )
    .await;
    assert_eq!(
        resolver.resolved_for_in_tests(),
        Vec::<Option<meerkat_mob::MobId>>::new(),
        "a fire no lane delivers resolves no mob"
    );

    let _ = meerkat::ScheduleTargetDelivery::deliver_occurrence(
        &adapter,
        &plain,
        &meerkat::ScheduleDeliveryIdentity::for_occurrence(&plain),
    )
    .await;
    let resolved = resolver.resolved_for_in_tests();
    assert!(
        !resolved.is_empty() && resolved.iter().all(|mob| mob.as_ref() == Some(&second_id)),
        "a plain prompt for a member of the mob is a lane's fire: it resolves that mob: \
         {resolved:?}"
    );

    first.shutdown().await;
    second.shutdown().await;
}
