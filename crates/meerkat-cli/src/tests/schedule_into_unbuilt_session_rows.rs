//! A scheduled fire into a session rkat's own schedule host did not build.
//!
//! The scheduling guide says of session targets: `exact_session` delivers
//! to one specific existing session, and `resumable_session` delivers to a
//! specific session that may be idle or suspended. rkat's schedule host
//! runs in the persistent surface of a process. These rows ask it to
//! deliver into a session of the realm that this surface did not build:
//! one an earlier rkat process stored, and one an `rkat run` of the same
//! process holds live in its own composition.

use super::*;

/// What an `rkat run` composes over a realm's persistence, with one session
/// whose first turn ran on a scripted model and is stored.
pub(super) struct RunComposition {
    pub(super) service: Arc<CliPersistentService>,
    pub(super) runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    pub(super) session_id: SessionId,
}

pub(super) fn a_scripted_model() -> Arc<dyn LlmClient> {
    Arc::new(CapturingLlmClient::new(
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(None)),
    ))
}

/// Compose as `rkat run` does over `persistence` (a deferred create under
/// the session's own runtime bindings, the CLI runtime executor registered,
/// the prompt admitted through the runtime), and run one turn.
async fn a_run_with_one_turn(
    scope: &RuntimeScope,
    persistence: PersistenceBundle,
) -> RunComposition {
    a_run_with_one_turn_as(scope, persistence, false).await
}

/// [`a_run_with_one_turn`]; a help run marks the session it creates as a
/// help session, as the help entry points do.
async fn a_run_with_one_turn_as(
    scope: &RuntimeScope,
    persistence: PersistenceBundle,
    help_run: bool,
) -> RunComposition {
    a_run_stack(scope, persistence).one_turn(help_run).await
}

/// The session service and runtime an `rkat run` composes, before it
/// creates its session.
struct RunStack {
    service: Arc<CliPersistentService>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    sessions: Arc<dyn meerkat::SessionStore>,
    /// Whether the run has the WorkGraph tools; its session records them
    /// as on.
    workgraph_tools: bool,
    /// The labels the run creates its session under (`rkat run --label`).
    labels: Option<std::collections::BTreeMap<String, String>>,
    /// The mob member the run's session is built as, if any. No `rkat run`
    /// builds one; a mob's host does.
    built_as: Option<meerkat_core::MobMemberBinding>,
}

fn a_run_stack(scope: &RuntimeScope, persistence: PersistenceBundle) -> RunStack {
    a_run_stack_with(scope, persistence, false)
}

/// [`a_run_stack`]; with `workgraph_tools` the run has the WorkGraph tools
/// over the realm's store, as a run that turns them on composes them.
fn a_run_stack_with(
    scope: &RuntimeScope,
    persistence: PersistenceBundle,
    workgraph_tools: bool,
) -> RunStack {
    let sessions = persistence.session_store();
    let factory = AgentFactory::new(scope.locator.state_root.join("sessions"))
        .session_store(persistence.session_store())
        .builtins(false)
        .shell(false);
    let factory = if workgraph_tools {
        factory.workgraph(true)
    } else {
        factory
    };
    let default_workgraph_tools = workgraph_tools.then(|| {
        Arc::new(meerkat::WorkGraphToolSurface::new(
            scoped_workgraph_service(
                scope,
                &persistence,
                &meerkat_core::WorkGraphAttentionHostKeys::default(),
            ),
        )) as Arc<dyn AgentToolDispatcher>
    });
    let (service, runtime_adapter) = build_cli_runtime_backed_service_with_defaults(
        factory,
        Config::default(),
        persistence,
        scope.locator.state_root.join("config_state.json"),
        None,
        default_workgraph_tools,
        Some(scope),
    )
    .expect("compose the CLI runtime-backed service");
    RunStack {
        service,
        runtime_adapter,
        sessions,
        workgraph_tools,
        labels: None,
        built_as: None,
    }
}

impl RunStack {
    /// The run creates its session under `labels`.
    fn under_labels(mut self, labels: std::collections::BTreeMap<String, String>) -> Self {
        self.labels = Some(labels);
        self
    }

    /// The run's session is built as the mob member `binding`.
    fn built_as(mut self, binding: meerkat_core::MobMemberBinding) -> Self {
        self.built_as = Some(binding);
        self
    }

    /// Create the run's session and run its first turn.
    async fn one_turn(self, help_run: bool) -> RunComposition {
        let RunStack {
            service,
            runtime_adapter,
            sessions,
            workgraph_tools,
            labels,
            built_as,
        } = self;
        one_turn_in(
            service,
            runtime_adapter,
            sessions,
            help_run,
            workgraph_tools,
            labels,
            built_as,
        )
        .await
    }
}

async fn one_turn_in(
    service: Arc<CliPersistentService>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    sessions: Arc<dyn meerkat::SessionStore>,
    help_run: bool,
    workgraph_tools: bool,
    labels: Option<std::collections::BTreeMap<String, String>>,
    built_as: Option<meerkat_core::MobMemberBinding>,
) -> RunComposition {
    let session = Session::new();
    let session_id = session.id().clone();
    let bindings = runtime_adapter
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare the session's runtime bindings");
    let mut build = SessionBuildOptions {
        resume_session: Some(session),
        resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
        llm_client_override: Some(meerkat::encode_llm_client_override_for_service(
            a_scripted_model(),
        )),
        ..SessionBuildOptions::default()
    };
    if help_run {
        let (key, value) = meerkat::help::help_session_metadata_entry();
        build.initial_metadata_entries.insert(key, value);
    }
    if workgraph_tools {
        build.override_workgraph = meerkat_core::ToolCategoryOverride::Enable;
    }
    build.mob_member_binding = built_as;
    service
        .create_session(CreateSessionRequest {
            injected_context: Vec::new(),
            model: "gpt-5.4".to_string(),
            prompt: "seed".to_string().into(),
            system_prompt: meerkat::SystemPromptOverride::Inherit,
            max_tokens: Some(32),
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(build),
            labels,
        })
        .await
        .expect("create the session with its first turn deferred");
    let publication_actor_witness = service
        .live_session_actor_witness(&session_id)
        .await
        .expect("the created session has a live actor");
    let executor = Box::new(CliRuntimeExecutor {
        stated_first_dispatch: meerkat::surface::StatedRunFirstDispatch::default(),
        service: Arc::clone(&service) as Arc<dyn meerkat_core::service::SessionService>,
        persistent_service: Some(Arc::clone(&service)),
        publication_actor_witness: Some(publication_actor_witness),
        session_id: session_id.clone(),
        runtime_adapter: Arc::clone(&runtime_adapter),
        workgraph_service: None,
        event_tx: None,
    });
    runtime_adapter
        .register_session_with_executor(session_id.clone(), executor)
        .await
        .expect("the CLI runtime executor registers");
    let (_outcome, completion) = runtime_adapter
        .accept_input_with_completion(
            &session_id,
            meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                "seed".to_string(),
                None,
            )),
        )
        .await
        .expect("the first prompt is admitted");
    completion
        .expect("a first prompt has a completion")
        .wait()
        .await
        .expect("the first turn completes");
    assert!(
        meerkat::SessionStore::load(sessions.as_ref(), &session_id)
            .await
            .expect("session store read")
            .is_some(),
        "the session is in the realm's store"
    );
    RunComposition {
        service,
        runtime_adapter,
        session_id,
    }
}

impl RunComposition {
    /// The run ends: its runtime releases the session and its composition
    /// is dropped. The session stays in the realm's store.
    pub(super) async fn end(self) -> SessionId {
        unregister_cli_runtime_session(&self.runtime_adapter, &self.session_id)
            .await
            .expect("the run releases its session");
        let RunComposition {
            service,
            runtime_adapter,
            session_id,
        } = self;
        drop(service);
        drop(runtime_adapter);
        session_id
    }
}

/// A session an earlier rkat process ran and stored; that process has
/// ended. Answers the stored session's id.
pub(super) async fn a_session_an_earlier_process_stored(scope: &RuntimeScope) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_with_one_turn(scope, persistence).await.end().await
}

/// A session an earlier rkat process ran under `labels` (`rkat run --label`)
/// and stored; that process has ended. Answers the stored session's id.
pub(super) async fn a_session_an_earlier_process_stored_under_labels(
    scope: &RuntimeScope,
    labels: std::collections::BTreeMap<String, String>,
) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_stack(scope, persistence)
        .under_labels(labels)
        .one_turn(false)
        .await
        .end()
        .await
}

/// A session an earlier process built as the mob member `built_as` under
/// `labels`, ran and stored; that process has ended. Answers the stored
/// session's id.
pub(super) async fn a_members_session_an_earlier_process_stored(
    scope: &RuntimeScope,
    labels: std::collections::BTreeMap<String, String>,
    built_as: meerkat_core::MobMemberBinding,
) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_stack(scope, persistence)
        .under_labels(labels)
        .built_as(built_as)
        .one_turn(false)
        .await
        .end()
        .await
}

/// A session an earlier rkat process ran with the WorkGraph tools on and
/// stored, the tools recorded as on in the session; that process has ended.
/// Answers the stored session's id.
pub(super) async fn a_session_an_earlier_process_stored_with_the_workgraph_tools(
    scope: &RuntimeScope,
) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_stack_with(scope, persistence, true)
        .one_turn(false)
        .await
        .end()
        .await
}

/// A help session an earlier rkat process ran and stored, marked as a help
/// session as the help entry points mark theirs; that process has ended.
/// Answers the stored session's id.
pub(super) async fn a_help_session_an_earlier_process_stored(scope: &RuntimeScope) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_with_one_turn_as(scope, persistence, true)
        .await
        .end()
        .await
}

/// rkat's persistent surface over a realm's persistence, with its schedule
/// host started, and the realm's schedules. A session the host resumes is
/// built with a scripted model, as a process with a provider would build it
/// with that provider's.
pub(super) struct Surface {
    pub(super) state: Arc<CliPersistentSurfaceState>,
    schedules: meerkat::ScheduleService,
    sessions: Arc<dyn meerkat::SessionStore>,
}

async fn the_persistent_surface(scope: &RuntimeScope) -> Surface {
    let (manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    the_persistent_surface_over(scope, manifest, persistence).await
}

pub(super) async fn the_persistent_surface_over(
    scope: &RuntimeScope,
    manifest: meerkat_store::RealmManifest,
    persistence: PersistenceBundle,
) -> Surface {
    the_persistent_surface_with(
        scope,
        manifest,
        persistence,
        CliScheduledResumeSeams {
            llm_override: Some(a_scripted_model()),
            load: None,
        },
    )
    .await
}

pub(super) async fn the_persistent_surface_with(
    scope: &RuntimeScope,
    manifest: meerkat_store::RealmManifest,
    persistence: PersistenceBundle,
    seams: CliScheduledResumeSeams,
) -> Surface {
    let schedules = meerkat::ScheduleService::new(persistence.schedule_store());
    let sessions = persistence.session_store();
    let state = get_or_create_cli_persistent_surface_from_bundle_with_resume_seams(
        scope,
        Config::default(),
        manifest,
        persistence,
        seams,
    )
    .await
    .expect("the persistent surface starts its schedule host");
    Surface {
        state,
        schedules,
        sessions,
    }
}

/// A run with the mob tools and the persistent surface it builds, composed
/// in the command's own order: the run's session service and runtime first,
/// the surface second, then the run's session and its first turn.
pub(super) async fn a_run_and_the_surface_it_builds(
    scope: &RuntimeScope,
    manifest: meerkat_store::RealmManifest,
    persistence: PersistenceBundle,
) -> (Surface, RunComposition) {
    let stack = a_run_stack(scope, persistence.clone());
    let surface = the_persistent_surface_over(scope, manifest, persistence).await;
    let run = stack.one_turn(false).await;
    (surface, run)
}

impl Surface {
    /// Fire one schedule whose session target is `target` through this
    /// surface's schedule host, and answer its occurrence once it is
    /// terminal.
    async fn fire(&self, name: &str, target: meerkat::SessionTargetBinding) -> meerkat::Occurrence {
        self.fire_with(
            name,
            target,
            meerkat::MisfirePolicy::Skip,
            std::time::Duration::from_mins(1),
        )
        .await
    }

    /// [`Self::fire`] with the schedule's misfire policy and its own bound
    /// on the wait for a terminal occurrence.
    async fn fire_with(
        &self,
        name: &str,
        target: meerkat::SessionTargetBinding,
        misfire_policy: meerkat::MisfirePolicy,
        within: std::time::Duration,
    ) -> meerkat::Occurrence {
        let schedule = self
            .schedules
            .create(meerkat::CreateScheduleRequest {
                name: Some(name.to_string()),
                description: None,
                trigger: meerkat::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
                },
                target: meerkat::TargetBinding::session(target),
                misfire_policy,
                overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat::MissingTargetPolicy::MarkMisfired,
                labels: std::collections::BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("the schedule is created");

        let deadline = tokio::time::Instant::now() + within;
        loop {
            let occurrence = self
                .schedules
                .list_occurrences(&schedule.schedule_id)
                .await
                .expect("occurrences")
                .into_iter()
                .next()
                .expect("the planned occurrence");
            if !matches!(
                occurrence.phase,
                meerkat::OccurrencePhase::Pending
                    | meerkat::OccurrencePhase::Claimed
                    | meerkat::OccurrencePhase::Dispatching
                    | meerkat::OccurrencePhase::AwaitingCompletion
            ) {
                return occurrence;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the fire never terminalized: {occurrence:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    /// The texts of the user messages the realm's store holds for a session.
    pub(super) async fn stored_user_texts(&self, session_id: &SessionId) -> Vec<String> {
        meerkat::SessionStore::load(self.sessions.as_ref(), session_id)
            .await
            .expect("session store read")
            .expect("the session is stored")
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .collect()
    }

    /// Whether the session's record holds the WorkGraph tools as on, as off,
    /// or holds no choice.
    pub(super) async fn stored_workgraph_tools(
        &self,
        session_id: &SessionId,
    ) -> meerkat_core::ToolCategoryOverride {
        meerkat::SessionStore::load(self.sessions.as_ref(), session_id)
            .await
            .expect("session store read")
            .expect("the session is stored")
            .session_metadata()
            .expect("the stored session has its metadata")
            .tooling
            .workgraph
    }

    /// What the schedule host's session host states about a session a wake
    /// is owed to.
    pub(super) async fn wake_standing(
        &self,
        session_id: &SessionId,
    ) -> meerkat::surface::WakeSessionStanding {
        self.state
            .schedule_session_host
            .as_ref()
            .expect("the surface runs a schedule host")
            .wake_session_standing(session_id)
            .await
            .expect("the session host states a standing")
    }

    /// When the occurrence a schedule has yet to fire is due, by the
    /// schedule's id as text; `None` when it has none to fire.
    pub(super) async fn next_due(
        &self,
        schedule_id: &str,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        let schedule_id = meerkat::ScheduleId::parse(schedule_id).expect("a schedule id");
        self.schedules
            .list_occurrences(&schedule_id)
            .await
            .expect("occurrences of the schedule")
            .into_iter()
            .find(|occurrence| occurrence.phase == meerkat::OccurrencePhase::Pending)
            .map(|occurrence| occurrence.due_at_utc)
    }

    /// Whether this host holds a live copy of a session: in a stack it made
    /// a stored session live in, or in the surface's own service.
    pub(super) async fn holds_live(&self, session_id: &SessionId) -> bool {
        self.state.resumed_sessions.serving(session_id).is_some()
            || self
                .state
                .service
                .live_session_actor_witness(session_id)
                .await
                .is_some()
    }

    /// The live actor of a stored session this host made live.
    async fn resumed_actor(
        &self,
        session_id: &SessionId,
    ) -> Option<meerkat::LiveSessionActorWitness> {
        self.state
            .resumed_sessions
            .serving(session_id)?
            .service
            .live_session_actor_witness(session_id)
            .await
    }
}

fn a_prompt(text: &str) -> meerkat::ScheduledSessionAction {
    meerkat::ScheduledSessionAction::Prompt {
        prompt: meerkat_core::ContentInput::Text(text.to_string()),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
    }
}

fn check_in() -> meerkat::ScheduledSessionAction {
    a_prompt("scheduled check")
}

fn exact(
    session_id: &SessionId,
    action: meerkat::ScheduledSessionAction,
) -> meerkat::SessionTargetBinding {
    meerkat::SessionTargetBinding::ExactSession {
        session_id: session_id.clone(),
        action,
    }
}

fn times(texts: &[String], needle: &str) -> usize {
    texts.iter().filter(|text| text.contains(needle)).count()
}

/// Whether a fire was delivered to its session: its occurrence completed,
/// which it does only once the session's runtime admitted the input and the
/// turn that input started ended. A delivery the host could not make ends
/// as a failed delivery; that it was dispatched says only that the host
/// tried, and the occurrence's runtime outcome is no measure either (it is
/// the last receipt's, and a completed occurrence's last receipt is the
/// completion's, which carries none). The occurrence is printed either way.
fn the_fire_was_delivered(case: &str, occurrence: &meerkat::Occurrence) -> bool {
    eprintln!(
        "{case}: phase={:?} failure_class={} dispatched={} last_receipt_stage={} runtime_outcome={} detail={:?}",
        occurrence.phase,
        serde_json::to_value(occurrence.failure_class).expect("failure class"),
        occurrence.dispatched_at_utc.is_some(),
        serde_json::to_value(
            occurrence
                .last_receipt
                .as_ref()
                .map(|receipt| receipt.stage)
        )
        .expect("receipt stage"),
        serde_json::to_value(&occurrence.runtime_outcome).expect("runtime outcome"),
        occurrence.failure_detail,
    );
    occurrence.phase == meerkat::OccurrencePhase::Completed
}

/// A schedule with an `exact_session` target on a session an earlier rkat
/// process stored, fired in a later rkat process of the realm, delivers its
/// prompt to that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_session_fire_reaches_a_session_an_earlier_rkat_process_stored() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-exact");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let surface = the_persistent_surface(&scope).await;
    let occurrence = surface.fire("exact", exact(&session_id, check_in())).await;
    assert!(
        the_fire_was_delivered("exact_session into a stored session", &occurrence),
        "the stored session {session_id} gets the scheduled prompt: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
}

/// A schedule with a `resumable_session` target on a session an earlier
/// rkat process stored, fired in a later rkat process of the realm,
/// delivers its prompt to that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resumable_session_fire_reaches_a_session_an_earlier_rkat_process_stored() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-resumable");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let surface = the_persistent_surface(&scope).await;
    let occurrence = surface
        .fire(
            "resumable",
            meerkat::SessionTargetBinding::ResumableSession {
                session_id: session_id.clone(),
                action: check_in(),
            },
        )
        .await;
    assert!(
        the_fire_was_delivered("resumable_session into a stored session", &occurrence),
        "the stored session {session_id} gets the scheduled prompt: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
}

/// A schedule with an `exact_session` target on the session an `rkat run`
/// holds live, fired by the persistent surface of the same process over
/// the same persistence (as a run with the mob tools composes both),
/// delivers its prompt to that session. The run registers its session with
/// the surface it built, as `rkat run` does once its executor is
/// registered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_session_fire_reaches_the_session_of_a_run_in_the_same_process() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "run-session-exact");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let (surface, run) = a_run_and_the_surface_it_builds(&scope, manifest, persistence).await;
    let registration = surface.state.run_sessions.register(
        run.session_id.clone(),
        CliRunSessionServing {
            service: Arc::clone(&run.service),
            runtime_adapter: Arc::clone(&run.runtime_adapter),
        },
    );
    let occurrence = surface
        .fire("run", exact(&run.session_id, check_in()))
        .await;
    assert!(
        the_fire_was_delivered("exact_session into a run's live session", &occurrence),
        "the run's session {} gets the scheduled prompt: phase {:?}, detail {:?}",
        run.session_id,
        occurrence.phase,
        occurrence.failure_detail
    );
    drop(registration);
    run.end().await;
}

/// A fire into a stored session runs one turn there, and the session's
/// transcript then holds the scheduled prompt exactly once next to what it
/// held before: making the session live for the delivery authored nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_stored_session_runs_one_turn_with_the_scheduled_prompt_once() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-turn");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let surface = the_persistent_surface(&scope).await;
    let before = surface.stored_user_texts(&session_id).await;
    assert_eq!(
        before,
        vec!["seed".to_string()],
        "what the earlier process stored"
    );

    let occurrence = surface.fire("turn", exact(&session_id, check_in())).await;
    assert!(
        the_fire_was_delivered("a turn in a stored session", &occurrence),
        "the delivery is admitted: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
    assert_eq!(
        occurrence.phase,
        meerkat::OccurrencePhase::Completed,
        "the delivered turn ran to its end: {:?}",
        occurrence.failure_detail
    );
    let after = surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages after the fire: {after:?}");
    assert_eq!(
        after.len(),
        2,
        "the seed and the scheduled prompt, nothing else: {after:?}"
    );
    assert_eq!(times(&after, "seed"), 1, "{after:?}");
    assert_eq!(times(&after, "scheduled check"), 1, "{after:?}");
}

/// Two fires due for one stored session make it live once: the second finds
/// the live session the first one made and is delivered into that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_fires_into_one_stored_session_resume_it_once() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-twice");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let surface = the_persistent_surface(&scope).await;
    assert!(
        !surface.holds_live(&session_id).await,
        "the session is only stored when the surface starts"
    );

    let first = surface
        .fire("first", exact(&session_id, a_prompt("first check")))
        .await;
    assert!(
        the_fire_was_delivered("the first of two fires", &first),
        "the first delivery is admitted: {:?}",
        first.failure_detail
    );
    let live_after_first = surface
        .resumed_actor(&session_id)
        .await
        .expect("the first fire made the session live in this host");

    let second = surface
        .fire("second", exact(&session_id, a_prompt("second check")))
        .await;
    assert!(
        the_fire_was_delivered("the second of two fires", &second),
        "the second delivery is admitted: {:?}",
        second.failure_detail
    );
    let live_after_second = surface
        .resumed_actor(&session_id)
        .await
        .expect("the session is still live in this host");
    assert!(
        live_after_first == live_after_second,
        "the second fire is delivered into the live session the first one made"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages after two fires: {texts:?}");
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert_eq!(times(&texts, "first check"), 1, "{texts:?}");
    assert_eq!(times(&texts, "second check"), 1, "{texts:?}");
}

/// A fire into the session a run holds live is taken by the run's own live
/// session: the surface builds no second live copy of it, the run's live
/// actor is the one it was, and its transcript holds the prompt once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_runs_live_session_builds_no_second_live_copy() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "run-session-one-actor");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let (surface, run) = a_run_and_the_surface_it_builds(&scope, manifest, persistence).await;
    let registration = surface.state.run_sessions.register(
        run.session_id.clone(),
        CliRunSessionServing {
            service: Arc::clone(&run.service),
            runtime_adapter: Arc::clone(&run.runtime_adapter),
        },
    );
    let run_actor_before = run
        .service
        .live_session_actor_witness(&run.session_id)
        .await
        .expect("the run holds its session live");

    let occurrence = surface
        .fire("one-actor", exact(&run.session_id, check_in()))
        .await;
    assert!(
        the_fire_was_delivered("a run's live session, one actor", &occurrence),
        "the delivery is admitted: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
    assert_eq!(
        occurrence.phase,
        meerkat::OccurrencePhase::Completed,
        "the delivered turn ran to its end: {:?}",
        occurrence.failure_detail
    );
    assert!(
        !surface.holds_live(&run.session_id).await,
        "the surface built no live copy of the run's session"
    );
    let run_actor_after = run
        .service
        .live_session_actor_witness(&run.session_id)
        .await
        .expect("the run still holds its session live");
    assert!(
        run_actor_before == run_actor_after,
        "the run's live actor is the one that took the delivery"
    );
    let texts = surface.stored_user_texts(&run.session_id).await;
    eprintln!("stored user messages of the run's session: {texts:?}");
    assert_eq!(times(&texts, "scheduled check"), 1, "{texts:?}");
    drop(registration);
    run.end().await;
}

/// Once the run has ended, its registration has ended with it: a later fire
/// for the same session makes the stored session live in the surface and is
/// delivered there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_the_run_ends_a_later_fire_resumes_the_stored_session() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "run-session-then-stored");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let (surface, run) = a_run_and_the_surface_it_builds(&scope, manifest, persistence).await;
    let registration = surface.state.run_sessions.register(
        run.session_id.clone(),
        CliRunSessionServing {
            service: Arc::clone(&run.service),
            runtime_adapter: Arc::clone(&run.runtime_adapter),
        },
    );
    let during = surface
        .fire(
            "during",
            exact(&run.session_id, a_prompt("check during the run")),
        )
        .await;
    assert!(
        the_fire_was_delivered("during the run", &during),
        "the delivery during the run is admitted: {:?}",
        during.failure_detail
    );
    assert!(
        !surface.holds_live(&run.session_id).await,
        "during the run the surface holds no live copy"
    );

    drop(registration);
    let session_id = run.end().await;
    assert!(
        surface.state.run_sessions.serving(&session_id).is_none(),
        "the registration ended with the run"
    );

    let after = surface
        .fire("after", exact(&session_id, a_prompt("check after the run")))
        .await;
    assert!(
        the_fire_was_delivered("after the run ended", &after),
        "the delivery after the run is admitted: {:?}",
        after.failure_detail
    );
    assert!(
        surface.holds_live(&session_id).await,
        "after the run the surface made the stored session live"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages across the run's end: {texts:?}");
    assert_eq!(times(&texts, "check during the run"), 1, "{texts:?}");
    assert_eq!(times(&texts, "check after the run"), 1, "{texts:?}");
}

/// What a fire that could not be delivered because its stored session was
/// not made live must read: a failed delivery of the class "target could
/// not be materialized", whose detail names the session, holds `reason` and
/// does not begin as an internal error, with nothing made live and nothing
/// added to the transcript the store holds.
fn a_typed_materialization_failure(
    case: &str,
    occurrence: &meerkat::Occurrence,
    session_id: &SessionId,
    reason: &str,
) {
    assert!(
        !the_fire_was_delivered(case, occurrence),
        "nothing was delivered"
    );
    assert_eq!(occurrence.phase, meerkat::OccurrencePhase::DeliveryFailed);
    assert_eq!(
        serde_json::to_value(occurrence.failure_class).expect("failure class"),
        serde_json::json!("target_materialization_failed"),
    );
    let detail = occurrence.failure_detail.clone().unwrap_or_default();
    assert!(
        detail.contains(&session_id.to_string()) && detail.contains(reason),
        "the detail names the session and the reason: {detail}"
    );
    assert!(
        !detail.starts_with("internal error"),
        "the failure is not an internal error: {detail}"
    );
}

/// A stored session the host does not make live fails the fire as a target
/// it could not materialize, with the reason in words. A help session is
/// such a session: its tools exist only in the live session that ended, and
/// `rkat resume` refuses it the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_stored_help_session_fails_with_its_reason() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-help");
    let (_, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let session_id = a_run_with_one_turn_as(&scope, persistence, true)
        .await
        .end()
        .await;
    let surface = the_persistent_surface(&scope).await;

    let occurrence = surface.fire("help", exact(&session_id, check_in())).await;
    a_typed_materialization_failure(
        "a stored help session",
        &occurrence,
        &session_id,
        "cannot be resumed",
    );
    assert!(
        !surface.holds_live(&session_id).await,
        "the surface made no live copy of it"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    assert_eq!(times(&texts, "scheduled check"), 0, "{texts:?}");
}

/// A stored session whose record the session service refuses when the
/// session is made live fails the fire the same typed way, with the
/// service's own words as the reason. The record here was rewritten in the
/// session store behind the runtime that owns it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_stored_session_whose_record_is_refused_fails_with_its_reason() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-unreadable");
    let (_, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let sessions = persistence.session_store();
    let session_id = a_run_with_one_turn(&scope, persistence).await.end().await;
    let mut rewritten = meerkat::SessionStore::load(sessions.as_ref(), &session_id)
        .await
        .expect("session store read")
        .expect("the session is stored");
    rewritten.set_metadata("rewritten", serde_json::Value::Bool(true));
    meerkat::SessionStore::save(sessions.as_ref(), &rewritten)
        .await
        .expect("the rewritten record is stored");
    drop(sessions);
    let surface = the_persistent_surface(&scope).await;

    let occurrence = surface
        .fire("unreadable", exact(&session_id, check_in()))
        .await;
    a_typed_materialization_failure(
        "a stored record that is refused",
        &occurrence,
        &session_id,
        "could not be resumed",
    );
    assert!(
        !surface.holds_live(&session_id).await,
        "the surface made no live copy of it"
    );
}

/// A scripted model whose call says that it was entered and then waits until
/// the row lets it go on. It records the tools each call was offered.
#[cfg(feature = "mob")]
struct HeldModel {
    entered: tokio::sync::watch::Sender<bool>,
    release: tokio::sync::watch::Receiver<bool>,
    tools: Arc<Mutex<Vec<Vec<String>>>>,
}

#[cfg(feature = "mob")]
#[async_trait]
impl LlmClient for HeldModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        use futures::StreamExt as _;
        self.tools.lock().expect("tool record").push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let mut release = self.release.clone();
        Box::pin(
            stream::once(async move {
                self.entered.send_replace(true);
                // A closed channel lets the call go on as well: the row ended.
                let _ = release.wait_for(|released| *released).await;
                stream::iter(vec![
                    Ok(LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    }),
                    Ok(normalized_cli_fixture_usage(request)),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    }),
                ])
            })
            .flatten(),
        )
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// The `rkat run` command's own function, with the mob tools on, registers
/// its session with the persistent surface it builds, for as long as the
/// run lives: while the run's first model call is held, the surface of the
/// run's realm holds exactly one registered run session, and once the run
/// has returned it holds none. A fire for that session after the command
/// returned is delivered the stored way, in the surface the command built.
/// The run command builds that surface only with the mob feature, so the row
/// is compiled only with it.
///
/// What this row does not show: no schedule fires while the command runs.
/// While the model call is held the session is busy, and a fire's probe
/// would answer so. That a fire into a registered session is delivered into
/// the run's own live session is shown by the rows above, whose rig
/// registers by the same two steps the command takes.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_run_command_registers_its_session_with_the_surface_it_builds() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "run-command-registers");
    let (config, config_base_dir) = load_config(&scope).await.expect("load the realm config");
    let PreparedFreshRunPersistence {
        storage_scope,
        manifest,
        persistence,
    } = prepare_fresh_run_persistence(&scope)
        .await
        .expect("the run's persistence opens");
    let stores = persistence.clone();
    let (entered_tx, mut entered) = tokio::sync::watch::channel(false);
    let (release, release_rx) = tokio::sync::watch::channel(false);
    let tools = Arc::new(Mutex::new(Vec::new()));
    let model: Arc<dyn LlmClient> = Arc::new(HeldModel {
        entered: entered_tx,
        release: release_rx,
        tools: Arc::clone(&tools),
    });

    let limits = config.budget_limits();
    let mut run = Box::pin(run_agent_with_llm_override(
        "say ok",
        None,
        "gpt-5.4",
        Provider::Openai,
        true,
        true,
        32,
        limits,
        CliOutputSelection {
            format: CliOutputFormat::Text,
            open_in_browser: false,
            html_template: None,
            html_template_file: None,
        },
        false,
        None,
        None,
        true,
        false,
        None,
        None,
        CommsOverrides {
            disabled: true,
            ..CommsOverrides::default()
        },
        false,
        false,
        false,
        false,
        // The mob tools: the run that builds the persistent surface.
        true,
        false,
        CliMcpAuthMode::Stored,
        false,
        false,
        false,
        LineFormat::Text,
        &config,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        config_base_dir,
        HookRunOverrides::default(),
        None,
        manifest,
        persistence,
        &storage_scope,
        None,
        &scope,
        Some(Arc::clone(&model)),
    ));

    // The run reaches its first model call; it must not end before that.
    tokio::select! {
        ended = &mut run => panic!("the run ended before its model call: {ended:?}"),
        reached = tokio::time::timeout(
            std::time::Duration::from_mins(1),
            entered.wait_for(|entered| *entered),
        ) => {
            reached
                .expect("the run reaches its model call")
                .expect("the model is alive");
        }
    }
    let surface = cached_cli_persistent_surface(&storage_scope)
        .expect("the surface cache reads")
        .expect("the run built the persistent surface");
    let registered = surface.run_sessions.session_ids();
    eprintln!("registered while the model call is held: {registered:?}");
    assert_eq!(
        registered.len(),
        1,
        "the running command registered its one session: {registered:?}"
    );
    let serving = surface
        .run_sessions
        .serving(&registered[0])
        .expect("the registered session is served");
    assert!(
        serving
            .service
            .live_session_actor_witness(&registered[0])
            .await
            .is_some(),
        "what the registration serves holds that session live"
    );
    drop(serving);

    release.send_replace(true);
    tokio::time::timeout(std::time::Duration::from_mins(1), &mut run)
        .await
        .expect("the run returns once its model call goes on")
        .expect("the run succeeds");
    let after = surface.run_sessions.session_ids();
    eprintln!("registered after the run returned: {after:?}");
    assert!(
        after.is_empty(),
        "the registration ended with the run: {after:?}"
    );

    let session_id = registered[0].clone();

    // The same session resumed by hand, with no flag: what `rkat resume <id>`
    // composes. Its model call records the tools it is offered.
    Box::pin(resume_session_with_llm_override(
        &session_id.to_string(),
        "by hand",
        None,
        None,
        None,
        None,
        None,
        HookRunOverrides::default(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        None,
        None,
        None,
        CliOutputSelection {
            format: CliOutputFormat::Text,
            open_in_browser: false,
            html_template: None,
            html_template_file: None,
        },
        Vec::new(),
        None,
        false,
        false,
        false,
        true,
        StdinMode::Off,
        LineFormat::Text,
        None,
        &scope,
        Some(Arc::clone(&model)),
        false,
        false,
        CliMcpAuthMode::Stored,
        None,
        false,
        false,
        CommsOverrides::default(),
        None,
    ))
    .await
    .expect("the session resumes by hand");

    // The command has returned and its registration is gone: a fire for its
    // session now makes the stored session live in a stack of this host,
    // composed as the resume by hand composed it, and is delivered there.
    let surface = Surface {
        state: surface,
        schedules: meerkat::ScheduleService::new(stores.schedule_store()),
        sessions: stores.session_store(),
    };
    let later = surface
        .fire(
            "later",
            exact(&session_id, a_prompt("check after the command")),
        )
        .await;
    assert!(
        the_fire_was_delivered("after the command returned", &later),
        "the fire after the command returned is delivered: {:?}",
        later.failure_detail
    );
    assert!(
        surface.holds_live(&session_id).await,
        "this host made the stored session live"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages after the command returned: {texts:?}");
    assert_eq!(times(&texts, "by hand"), 1, "{texts:?}");
    assert_eq!(times(&texts, "check after the command"), 1, "{texts:?}");

    // One model call each: the run, the resume by hand, the fire.
    let offered = tools.lock().expect("tool record").clone();
    eprintln!("tools offered by hand: {:?}", offered.get(1));
    eprintln!("tools offered to the fire: {:?}", offered.get(2));
    assert_eq!(offered.len(), 3, "three model calls: {offered:?}");
    assert!(
        !offered[1].is_empty(),
        "the resume by hand is offered tools"
    );
    assert_eq!(
        offered[2], offered[1],
        "the fire-resumed session is offered the tools of the same session resumed by hand"
    );
}

/// A session that another host of the realm holds live is not made live a
/// second time. Two hosts open the realm, each on its own, as two rkat
/// processes do; the first holds its session live, and the second takes a
/// fire for that session. The realm's hosting claim says who serves the
/// session, so the second host builds nothing: the fire fails as a target
/// it could not materialize, with that reason, and the first host's live
/// session and the stored transcript are as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_for_a_session_another_host_holds_live_builds_nothing_and_says_why() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "two-hosts");
    let (_, first) = create_persistence_bundle(&scope)
        .await
        .expect("the first host opens the realm");
    let run = a_run_with_one_turn(&scope, first).await;
    let first_actor = run
        .service
        .live_session_actor_witness(&run.session_id)
        .await
        .expect("the first host holds its session live");

    let surface = the_persistent_surface(&scope).await;
    let occurrence = surface
        .fire("other-host", exact(&run.session_id, check_in()))
        .await;
    a_typed_materialization_failure(
        "a session another host holds live",
        &occurrence,
        &run.session_id,
        "is served by another runtime owner on this realm",
    );
    assert!(
        !surface.holds_live(&run.session_id).await,
        "the second host made no live copy"
    );
    let first_actor_after = run
        .service
        .live_session_actor_witness(&run.session_id)
        .await;
    assert!(
        first_actor_after.as_ref() == Some(&first_actor),
        "the first host's live session is the one it was"
    );
    let texts = surface.stored_user_texts(&run.session_id).await;
    assert_eq!(
        texts,
        vec!["seed".to_string()],
        "the transcript is as it was"
    );
    run.end().await;
}

/// A read of the stored record that answers once as a store that is busy,
/// and reads the store from then on.
fn busy_once_then_the_store(loads: Arc<std::sync::atomic::AtomicUsize>) -> CliResumeLoad {
    Arc::new(move |store, session_id| {
        let attempt = loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            if attempt == 0 {
                Err(CliResumeLoadRefusal::Load(meerkat::SessionStoreError::Io(
                    std::io::Error::new(std::io::ErrorKind::WouldBlock, "database is locked"),
                )))
            } else {
                load_cli_resumable_session(store, session_id).await
            }
        })
    })
}

/// A store that does not answer the load of the stored record once is "not
/// now", not a final failure: the fire stays owed, the driver drives it
/// again once its claim has lapsed, and what happens then is the schedule's
/// own misfire policy. With a catch-up window that covers the wait the
/// fire is delivered: the store is asked twice and the scheduled prompt
/// stands once. (Under `skip`, whose grace is shorter than a claim, the
/// later drive ends the occurrence as a misfire: late work the schedule
/// asked to skip, not a session that could not be made live.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_store_that_is_busy_once_leaves_the_fire_owed_until_it_is_delivered() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-busy");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let surface = the_persistent_surface_with(
        &scope,
        manifest,
        persistence,
        CliScheduledResumeSeams {
            llm_override: Some(a_scripted_model()),
            load: Some(busy_once_then_the_store(Arc::clone(&loads))),
        },
    )
    .await;

    let started = std::time::Instant::now();
    let occurrence = surface
        .fire_with(
            "busy",
            exact(&session_id, check_in()),
            meerkat::MisfirePolicy::CatchUpWithin {
                window_seconds: 600,
            },
            std::time::Duration::from_mins(4),
        )
        .await;
    eprintln!(
        "a store busy once: terminal after {:?}, loads={}, attempts={}",
        started.elapsed(),
        loads.load(std::sync::atomic::Ordering::SeqCst),
        occurrence.attempt_count
    );
    assert!(
        the_fire_was_delivered("a store that was busy once", &occurrence),
        "the fire is delivered once the store answers: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
    assert_eq!(
        loads.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "the store was asked twice"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    assert_eq!(times(&texts, "scheduled check"), 1, "{texts:?}");
}

/// A fire for a stored session of a governed realm. The realm's runtime
/// admits only work bound to an authenticated original, which a fire does
/// not carry: the schedule host refuses it typed before anything of the
/// session is made live, so a scheduled turn never runs there with less
/// governance than the session resumed by hand has.
#[cfg(feature = "local-authorization")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_stored_session_of_a_governed_realm_is_refused_before_it_is_made_live() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "governed-stored");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    govern_realm(&scope, "governed-stored")
        .await
        .expect("the operator governs the realm");
    let surface = the_persistent_surface(&scope).await;

    let occurrence = surface
        .fire("governed", exact(&session_id, check_in()))
        .await;
    let delivered = the_fire_was_delivered("a stored session of a governed realm", &occurrence);
    let holds_live = surface.holds_live(&session_id).await;
    let texts = surface.stored_user_texts(&session_id).await;
    eprintln!("governed: delivered={delivered} this_host_holds_live={holds_live} texts={texts:?}");
    assert!(!delivered, "the fire is not delivered");
    assert_eq!(
        serde_json::to_value(occurrence.failure_class).expect("failure class"),
        serde_json::json!("schedule_mandate_unavailable"),
    );
    assert!(!holds_live, "nothing of the session was made live");
    assert_eq!(times(&texts, "scheduled check"), 0, "{texts:?}");
}
