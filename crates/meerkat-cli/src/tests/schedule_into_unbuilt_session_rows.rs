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

/// Compose as `rkat run` does over `persistence` (a deferred create under
/// the session's own runtime bindings, the CLI runtime executor registered,
/// the prompt admitted through the runtime), and run one turn.
async fn a_run_with_one_turn(
    scope: &RuntimeScope,
    persistence: PersistenceBundle,
) -> RunComposition {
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
    let llm: Arc<dyn LlmClient> = Arc::new(CapturingLlmClient::new(
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(None)),
    ));
    let session = Session::new();
    let session_id = session.id().clone();
    let bindings = runtime_adapter
        .prepare_bindings(session_id.clone())
        .await
        .expect("prepare the session's runtime bindings");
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
            build: Some(SessionBuildOptions {
                resume_session: Some(session),
                resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                llm_client_override: Some(meerkat::encode_llm_client_override_for_service(llm)),
                ..SessionBuildOptions::default()
            }),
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

/// Fire one schedule whose session target is `target` through a persistent
/// surface over `persistence` (rkat's schedule host), and answer its
/// occurrence once it is terminal.
async fn fire_through_the_persistent_surface(
    scope: &RuntimeScope,
    manifest: meerkat_store::RealmManifest,
    persistence: PersistenceBundle,
    name: &str,
    target: meerkat::SessionTargetBinding,
) -> meerkat::Occurrence {
    let schedules = meerkat::ScheduleService::new(persistence.schedule_store());
    let _surface = get_or_create_cli_persistent_surface_from_bundle(
        scope,
        Config::default(),
        manifest,
        persistence,
    )
    .await
    .expect("the persistent surface starts its schedule host");
    let schedule = schedules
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
        let occurrence = schedules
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

fn check_in() -> meerkat::ScheduledSessionAction {
    meerkat::ScheduledSessionAction::Prompt {
        prompt: meerkat_core::ContentInput::Text("scheduled check".to_string()),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
    }
}

/// Whether a fire's delivery was admitted to its session: the runtime
/// answered for an admitted input. What the session's turn then did is
/// another matter (a later process of these rows has no model). A delivery
/// the host could not make ends as a failed delivery with no answer of the
/// runtime; that it was dispatched says only that the host tried. The
/// occurrence is printed either way.
fn delivery_was_admitted(case: &str, occurrence: &meerkat::Occurrence) -> bool {
    eprintln!(
        "{case}: phase={:?} failure_class={} dispatched={} runtime_outcome={} detail={:?}",
        occurrence.phase,
        serde_json::to_value(occurrence.failure_class).expect("failure class"),
        occurrence.dispatched_at_utc.is_some(),
        serde_json::to_value(&occurrence.runtime_outcome).expect("runtime outcome"),
        occurrence.failure_detail,
    );
    occurrence.runtime_outcome.is_some()
}

/// A session an earlier rkat process ran and stored; that process has
/// ended. Answers the stored session's id.
async fn a_session_an_earlier_process_stored(scope: &RuntimeScope) -> SessionId {
    let (_, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    let run = a_run_with_one_turn(scope, persistence).await;
    unregister_cli_runtime_session(&run.runtime_adapter, &run.session_id)
        .await
        .expect("the earlier process releases its session");
    let RunComposition {
        service,
        runtime_adapter,
        session_id,
    } = run;
    drop(service);
    drop(runtime_adapter);
    session_id
}

/// A schedule with an `exact_session` target on a session an earlier rkat
/// process stored, fired in a later rkat process of the realm, delivers its
/// prompt to that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_session_fire_reaches_a_session_an_earlier_rkat_process_stored() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "stored-session-exact");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens again");
    let occurrence = fire_through_the_persistent_surface(
        &scope,
        manifest,
        persistence,
        "exact",
        meerkat::SessionTargetBinding::ExactSession {
            session_id: session_id.clone(),
            action: check_in(),
        },
    )
    .await;
    assert!(
        delivery_was_admitted("exact_session into a stored session", &occurrence),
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
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens again");
    let occurrence = fire_through_the_persistent_surface(
        &scope,
        manifest,
        persistence,
        "resumable",
        meerkat::SessionTargetBinding::ResumableSession {
            session_id: session_id.clone(),
            action: check_in(),
        },
    )
    .await;
    assert!(
        delivery_was_admitted("resumable_session into a stored session", &occurrence),
        "the stored session {session_id} gets the scheduled prompt: phase {:?}, detail {:?}",
        occurrence.phase,
        occurrence.failure_detail
    );
}

/// A schedule with an `exact_session` target on the session an `rkat run`
/// holds live, fired by the persistent surface of the same process over
/// the same persistence (as a run with the mob tools composes both),
/// delivers its prompt to that session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_exact_session_fire_reaches_the_session_of_a_run_in_the_same_process() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "run-session-exact");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let run = a_run_with_one_turn(&scope, persistence.clone()).await;
    let occurrence = fire_through_the_persistent_surface(
        &scope,
        manifest,
        persistence,
        "run",
        meerkat::SessionTargetBinding::ExactSession {
            session_id: run.session_id.clone(),
            action: check_in(),
        },
    )
    .await;
    assert!(
        delivery_was_admitted("exact_session into a run's live session", &occurrence),
        "the run's session {} gets the scheduled prompt: phase {:?}, detail {:?}",
        run.session_id,
        occurrence.phase,
        occurrence.failure_detail
    );
    unregister_cli_runtime_session(&run.runtime_adapter, &run.session_id)
        .await
        .expect("test runtime cleanup");
    drop(run.service);
}
