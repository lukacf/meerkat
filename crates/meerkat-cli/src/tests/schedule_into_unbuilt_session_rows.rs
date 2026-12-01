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
struct RunComposition {
    service: Arc<CliPersistentService>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    session_id: SessionId,
}

fn a_scripted_model() -> Arc<dyn LlmClient> {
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
}

fn a_run_stack(scope: &RuntimeScope, persistence: PersistenceBundle) -> RunStack {
    let sessions = persistence.session_store();
    let factory = AgentFactory::new(scope.locator.state_root.join("sessions"))
        .session_store(persistence.session_store())
        .builtins(false)
        .shell(false);
    let (service, runtime_adapter) = build_cli_runtime_backed_service_with_defaults(
        factory,
        Config::default(),
        persistence,
        scope.locator.state_root.join("config_state.json"),
        None,
        None,
        Some(scope),
    )
    .expect("compose the CLI runtime-backed service");
    RunStack {
        service,
        runtime_adapter,
        sessions,
    }
}

impl RunStack {
    /// Create the run's session and run its first turn.
    async fn one_turn(self, help_run: bool) -> RunComposition {
        let RunStack {
            service,
            runtime_adapter,
            sessions,
        } = self;
        one_turn_in(service, runtime_adapter, sessions, help_run).await
    }
}

async fn one_turn_in(
    service: Arc<CliPersistentService>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    sessions: Arc<dyn meerkat::SessionStore>,
    help_run: bool,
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
            labels: None,
        })
        .await
        .expect("create the session with its first turn deferred");
    let publication_actor_witness = service
        .live_session_actor_witness(&session_id)
        .await
        .expect("the created session has a live actor");
    let executor = Box::new(CliRuntimeExecutor {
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
    async fn end(self) -> SessionId {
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
async fn a_session_an_earlier_process_stored(scope: &RuntimeScope) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    a_run_with_one_turn(scope, persistence).await.end().await
}

/// rkat's persistent surface over a realm's persistence, with its schedule
/// host started, and the realm's schedules. A session the host resumes is
/// built with a scripted model, as a process with a provider would build it
/// with that provider's.
struct Surface {
    state: Arc<CliPersistentSurfaceState>,
    schedules: meerkat::ScheduleService,
    sessions: Arc<dyn meerkat::SessionStore>,
}

async fn the_persistent_surface(scope: &RuntimeScope) -> Surface {
    let (manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    the_persistent_surface_over(scope, manifest, persistence).await
}

async fn the_persistent_surface_over(
    scope: &RuntimeScope,
    manifest: meerkat_store::RealmManifest,
    persistence: PersistenceBundle,
) -> Surface {
    let schedules = meerkat::ScheduleService::new(persistence.schedule_store());
    let sessions = persistence.session_store();
    let state = get_or_create_cli_persistent_surface_from_bundle_with_llm_override(
        scope,
        Config::default(),
        manifest,
        persistence,
        Some(a_scripted_model()),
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
async fn a_run_and_the_surface_it_builds(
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
        let schedule = self
            .schedules
            .create(meerkat::CreateScheduleRequest {
                name: Some(name.to_string()),
                description: None,
                trigger: meerkat::TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
                },
                target: meerkat::TargetBinding::session(target),
                misfire_policy: meerkat::MisfirePolicy::Skip,
                overlap_policy: meerkat::OverlapPolicy::AllowConcurrent,
                missing_target_policy: meerkat::MissingTargetPolicy::MarkMisfired,
                labels: std::collections::BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("the schedule is created");

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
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
    async fn stored_user_texts(&self, session_id: &SessionId) -> Vec<String> {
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

    /// Whether this surface's own service holds a live copy of a session.
    async fn holds_live(&self, session_id: &SessionId) -> bool {
        self.state
            .service
            .live_session_actor_witness(session_id)
            .await
            .is_some()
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
        .state
        .service
        .live_session_actor_witness(&session_id)
        .await
        .expect("the first fire made the session live in the surface");

    let second = surface
        .fire("second", exact(&session_id, a_prompt("second check")))
        .await;
    assert!(
        the_fire_was_delivered("the second of two fires", &second),
        "the second delivery is admitted: {:?}",
        second.failure_detail
    );
    let live_after_second = surface
        .state
        .service
        .live_session_actor_witness(&session_id)
        .await
        .expect("the session is still live in the surface");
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

/// A stored session whose record does not load fails the fire the same
/// typed way, with the store's own words as the reason. The record here was
/// rewritten in the session store behind the runtime that owns it, which
/// the store refuses to read as the session's committed state.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fire_into_a_stored_session_whose_record_does_not_load_fails_with_its_reason() {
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
        "a stored record that does not load",
        &occurrence,
        &session_id,
        "could not be loaded",
    );
    assert!(
        !surface.holds_live(&session_id).await,
        "the surface made no live copy of it"
    );
}

/// A scripted model whose call says that it was entered and then waits until
/// the row lets it go on.
struct HeldModel {
    entered: tokio::sync::watch::Sender<bool>,
    release: tokio::sync::watch::Receiver<bool>,
}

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
///
/// What this row does not show: no schedule fires while the command runs.
/// While the model call is held the session is busy, and a fire's probe
/// would answer so. That a fire into a registered session is delivered into
/// the run's own live session is shown by the rows above, whose rig
/// registers by the same two steps the command takes.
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
    let model: Arc<dyn LlmClient> = Arc::new(HeldModel {
        entered: entered_tx,
        release: release_rx,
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
        Some(model),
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

    // The command has returned and its registration is gone: a fire for its
    // session now makes the stored session live in the surface the command
    // built and is delivered there.
    let session_id = registered[0].clone();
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
        "the surface made the stored session live"
    );
    let texts = surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages after the command returned: {texts:?}");
    assert_eq!(times(&texts, "check after the command"), 1, "{texts:?}");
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
