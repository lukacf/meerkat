//! Rows of the schedule host for a session the server only stores: one an
//! earlier server process created, which the server that fires the schedule
//! holds as a stored record with no live actor.
//!
//! Each row builds a first server over a realm's stores, creates its
//! sessions there and drops it, and builds a second server over the same
//! stores, as a restart does. The schedule is created on the second server
//! and fires through its own schedule host, which the server starts.

use super::*;

/// How long a row waits for a due occurrence to end.
const DEADLINE: Duration = Duration::from_secs(45);

/// The prompt the stored-session rows schedule.
const SCHEDULED_PROMPT: &str = "the scheduled prompt of the stored session row";

/// The stores of one realm, which every server of a row is built over.
struct RealmStores {
    store: Arc<dyn SessionStore>,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
}

impl RealmStores {
    fn new() -> Self {
        Self {
            store: Arc::new(meerkat::MemoryStore::new()),
            runtime_store: Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        }
    }

    /// A server over these stores whose model is `llm`.
    async fn server(&self, llm: &Arc<ToolCallScriptLlmClient>) -> MeerkatMcpState {
        mcp_server_over(&self.store, &self.runtime_store, llm).await
    }

    /// A help session and an ordinary session that an earlier server
    /// created, each with one completed turn. That server is dropped.
    async fn sessions_of_an_earlier_server(&self) -> (meerkat::SessionId, meerkat::SessionId) {
        let first = self
            .server(&Arc::new(ToolCallScriptLlmClient::default()))
            .await;
        let sessions = help_and_ordinary_sessions(&first).await;
        drop(first);
        sessions
    }
}

/// `state` holds `session_id` as a stored record only: no live actor and no
/// runtime registration.
async fn assert_stored_only(state: &MeerkatMcpState, session_id: &meerkat::SessionId) {
    assert!(
        !state
            .service
            .has_live_session(session_id)
            .await
            .expect("read the session's liveness"),
        "the server holds the session as a stored record only"
    );
    assert!(
        !state.runtime_adapter.contains_session(session_id).await,
        "the server has no runtime registration for the stored session"
    );
}

/// How many messages of the saved transcript of `session_id` carry `text`.
async fn saved_messages_carrying(
    state: &MeerkatMcpState,
    session_id: &meerkat::SessionId,
    text: &str,
) -> usize {
    load_saved_session(state, session_id)
        .await
        .messages()
        .iter()
        .filter(|message| {
            serde_json::to_string(message)
                .expect("a transcript message serializes")
                .contains(text)
        })
        .count()
}

fn prompt_action(prompt: &str) -> Value {
    json!({ "type": "prompt", "prompt": prompt })
}

/// Create one `exact_session` schedule for `session_id` that is due now, as
/// the host's own schedule tool call.
async fn schedule_due_fire(
    state: &MeerkatMcpState,
    name: &str,
    session_id: &meerkat::SessionId,
    action: Value,
) -> meerkat::ScheduleId {
    use meerkat_core::AgentToolDispatcher as _;

    let tools = ScheduleToolDispatcher::new(state.schedule_service.clone());
    let args = serde_json::value::RawValue::from_string(
        json!({
            "name": name,
            "trigger": {
                "type": "once",
                "due_at_utc": (chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": "exact_session",
                "session_id": session_id,
                "action": action
            },
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1
        })
        .to_string(),
    )
    .expect("tool arguments");
    let created = tools
        .dispatch(ToolCallView {
            id: "stored-session-row-schedule",
            name: "meerkat_schedule_create",
            args: &args,
        })
        .await
        .expect("the schedule is created");
    let created: Value =
        serde_json::from_str(&created.result.text_content()).expect("the created schedule");
    meerkat::ScheduleId::parse(
        created["schedule_id"]
            .as_str()
            .expect("the created schedule's id"),
    )
    .expect("a schedule id")
}

/// The occurrence of `schedule_id` once it has ended. A row whose occurrence
/// has not ended at the deadline fails with what the occurrence last read.
async fn ended_occurrence(
    state: &MeerkatMcpState,
    schedule_id: &meerkat::ScheduleId,
) -> meerkat::Occurrence {
    let mut last_seen = Vec::new();
    let ended = timeout(DEADLINE, async {
        loop {
            let occurrences = state
                .schedule_service
                .list_occurrences(schedule_id)
                .await
                .expect("list the schedule's occurrences");
            if let Some(occurrence) = occurrences.iter().find(|occurrence| {
                matches!(
                    occurrence.phase,
                    meerkat::OccurrencePhase::Completed
                        | meerkat::OccurrencePhase::Skipped
                        | meerkat::OccurrencePhase::Misfired
                        | meerkat::OccurrencePhase::Superseded
                        | meerkat::OccurrencePhase::DeliveryFailed
                )
            }) {
                return occurrence.clone();
            }
            last_seen = occurrences
                .iter()
                .map(|occurrence| {
                    format!(
                        "phase {:?}, attempts {}, failure class {:?}, failure detail {:?}",
                        occurrence.phase,
                        occurrence.attempt_count,
                        occurrence.failure_class,
                        occurrence.failure_detail
                    )
                })
                .collect();
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    ended.unwrap_or_else(|_elapsed| {
        panic!("the due occurrence did not end within {DEADLINE:?}: it last read {last_seen:?}")
    })
}

/// Fire one `exact_session` schedule for `session_id` that is due now and
/// return its occurrence once it has ended.
async fn fire_into_session(
    state: &MeerkatMcpState,
    name: &str,
    session_id: &meerkat::SessionId,
    action: Value,
) -> meerkat::Occurrence {
    let schedule_id = schedule_due_fire(state, name, session_id, action).await;
    ended_occurrence(state, &schedule_id).await
}

/// The fire was delivered: its occurrence completed.
fn assert_delivered(occurrence: &meerkat::Occurrence) {
    assert_eq!(
        occurrence.phase,
        meerkat::OccurrencePhase::Completed,
        "the fire into the stored session is delivered: failure class {:?}, runtime outcome {:?}, failure detail {:?}",
        occurrence.failure_class,
        occurrence.runtime_outcome,
        occurrence.failure_detail
    );
}

/// The fire ended as a target that could not be materialized, with `reason`
/// in its detail: final, and typed by its failure class.
fn assert_not_made_live(occurrence: &meerkat::Occurrence, reason: &str) {
    assert_eq!(
        occurrence.phase,
        meerkat::OccurrencePhase::DeliveryFailed,
        "the fire ends as a failed delivery: {:?}",
        occurrence.failure_detail
    );
    assert_eq!(
        format!("{:?}", occurrence.failure_class),
        "Some(TargetMaterializationFailed)",
        "{:?}",
        occurrence.failure_detail
    );
    assert!(
        occurrence
            .failure_detail
            .as_deref()
            .is_some_and(|detail| detail.contains(reason)),
        "the failure says why the session was not made live: {:?}",
        occurrence.failure_detail
    );
}

/// A schedule's fire reaches a session the server only stores. An earlier
/// server created the session and completed one turn of it; the server that
/// fires the schedule holds it as a stored record with no live actor and no
/// runtime registration. A due `exact_session` prompt schedule fires through
/// the server's schedule host: the occurrence completes, the session was
/// built once, the model was asked once, and the saved transcript holds the
/// scheduled prompt once.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_fire_reaches_a_session_the_server_only_stores() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;
    assert_eq!(
        saved_messages_carrying(&second, &session_id, SCHEDULED_PROMPT).await,
        0,
        "the saved transcript does not hold the scheduled prompt before the fire"
    );

    let ended = fire_into_session(
        &second,
        "stored-session-fire",
        &session_id,
        prompt_action(SCHEDULED_PROMPT),
    )
    .await;
    assert_delivered(&ended);
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "the fire built the stored session once"
    );
    assert_eq!(
        llm.requests().len(),
        1,
        "the scheduled prompt ran one turn on this server's model"
    );
    assert_eq!(
        saved_messages_carrying(&second, &session_id, SCHEDULED_PROMPT).await,
        1,
        "the saved transcript holds the scheduled prompt once"
    );
    assert!(
        second
            .service
            .has_live_session(&session_id)
            .await
            .expect("read the session's liveness"),
        "the fire made the stored session live on this server"
    );
}

/// The event form of a delivery reaches a session the server only stores,
/// through the same ready step: the occurrence completes, the session was
/// built once and is live afterwards, and the saved transcript holds the
/// scheduled event once.
#[tokio::test(flavor = "multi_thread")]
async fn a_scheduled_event_reaches_a_session_the_server_only_stores() {
    const EVENT_MARK: &str = "the scheduled event of the stored session row";

    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let ended = fire_into_session(
        &second,
        "stored-session-event",
        &session_id,
        json!({
            "type": "event",
            "event_type": "stored_session_row",
            "payload": { "mark": EVENT_MARK }
        }),
    )
    .await;
    assert_delivered(&ended);
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "the scheduled event built the stored session once"
    );
    assert!(
        second
            .service
            .has_live_session(&session_id)
            .await
            .expect("read the session's liveness"),
        "the scheduled event made the stored session live on this server"
    );
    assert_eq!(
        saved_messages_carrying(&second, &session_id, EVENT_MARK).await,
        1,
        "the saved transcript holds the scheduled event once"
    );
}

/// A fire for a stored help session is final and typed: a help session is
/// not rebuilt from storage by `meerkat_resume`, and the schedule host makes
/// it live by that composition. The occurrence ends as a target that could
/// not be materialized, naming the help session; nothing is admitted, no
/// model is asked, nothing is built, the session is not live, and no MCP
/// router is published for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_for_a_stored_help_session_is_final_and_admits_nothing() {
    let realm = RealmStores::new();
    let (help_session, _ordinary) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &help_session).await;

    let ended = fire_into_session(
        &second,
        "stored-help-session-fire",
        &help_session,
        prompt_action(SCHEDULED_PROMPT),
    )
    .await;
    assert_not_made_live(&ended, "help session");
    assert_eq!(
        ended.attempt_count, 1,
        "a final refusal is not driven again"
    );
    assert_stored_only(&second, &help_session).await;
    assert_eq!(
        crate::schedule_host::stored_session_builds(&help_session),
        0,
        "a help session is not built"
    );
    assert!(llm.requests().is_empty(), "no model call");
    assert_eq!(
        saved_messages_carrying(&second, &help_session, SCHEDULED_PROMPT).await,
        0,
        "nothing is admitted for the help session"
    );
    assert!(
        second
            .runtime_ingress_context()
            .logical_router(&help_session)
            .await
            .is_none(),
        "no MCP router was published for the help session"
    );
}

/// A fire for a stored record with no session metadata is final, not owed:
/// `meerkat_resume` does not build from such a record, and the schedule host
/// does not either. The occurrence ends as a target that could not be
/// materialized after one attempt, with nothing built and no model asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_for_a_record_with_no_session_metadata_is_final_and_not_owed() {
    let realm = RealmStores::new();
    let record = Session::new();
    let session_id = record.id().clone();
    assert!(
        record.session_metadata().is_none(),
        "the record holds no session metadata"
    );
    seed_runtime_authority_session(&realm.runtime_store, &record).await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let ended = fire_into_session(
        &second,
        "stored-record-without-metadata-fire",
        &session_id,
        prompt_action(SCHEDULED_PROMPT),
    )
    .await;
    assert_not_made_live(&ended, "no session metadata");
    assert_eq!(
        ended.attempt_count, 1,
        "a final refusal is not driven again"
    );
    assert_stored_only(&second, &session_id).await;
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        0,
        "a record with no session metadata is not built"
    );
    assert!(llm.requests().is_empty(), "no model call");
}

/// Wait until `session_id` reads as not running a turn. The schedule host
/// skips a fire for a session whose turn is running (its probe answers
/// busy), so a row that fires twice into one session waits for this fact
/// between its fires.
async fn session_at_rest(state: &MeerkatMcpState, session_id: &meerkat::SessionId) {
    let at_rest = timeout(DEADLINE, async {
        loop {
            let view = state
                .service
                .read(session_id)
                .await
                .expect("read the session");
            if !view.state.is_active {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    at_rest.unwrap_or_else(|_elapsed| {
        panic!("session {session_id} was still running a turn after {DEADLINE:?}")
    });
}

/// Two fires for one stored session make one build. The later schedule is
/// created once the first fire's turn has ended, so its fire meets the
/// session the first one made live; each occurrence completes, the session
/// was built once, and the saved transcript holds each scheduled prompt
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn two_fires_for_one_stored_session_make_one_build() {
    const LATER_PROMPT: &str = "a later prompt for the session a fire made live";

    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let first = schedule_due_fire(
        &second,
        "stored-session-first-fire",
        &session_id,
        prompt_action(SCHEDULED_PROMPT),
    )
    .await;
    assert_delivered(&ended_occurrence(&second, &first).await);
    session_at_rest(&second, &session_id).await;
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "the first fire builds the stored session"
    );
    let later = schedule_due_fire(
        &second,
        "stored-session-later-fire",
        &session_id,
        prompt_action(LATER_PROMPT),
    )
    .await;
    assert_delivered(&ended_occurrence(&second, &later).await);
    session_at_rest(&second, &session_id).await;

    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "two fires for one stored session make one build"
    );
    for (text, what) in [
        (SCHEDULED_PROMPT, "the first scheduled prompt"),
        (LATER_PROMPT, "the later scheduled prompt"),
    ] {
        assert_eq!(
            saved_messages_carrying(&second, &session_id, text).await,
            1,
            "the saved transcript holds {what} once"
        );
    }
    assert_eq!(
        llm.requests().len(),
        2,
        "each scheduled prompt ran one turn on this server's model"
    );
}

/// Exercise the ordinary concurrent call without controlling which delivery advances.
#[tokio::test(flavor = "multi_thread")]
async fn two_deliveries_at_once_for_one_stored_session_make_one_build() {
    assert_two_deliveries_make_one_build(crate::schedule_host::DeliveryOverlap::Together).await;
}

/// Exercise the window where the first delivery has a live actor but no committed attachment.
#[tokio::test(flavor = "multi_thread")]
async fn delivery_during_attachment_commit_waits_for_the_stored_session_gate() {
    assert_two_deliveries_make_one_build(
        crate::schedule_host::DeliveryOverlap::DuringAttachmentCommit,
    )
    .await;
}

async fn assert_two_deliveries_make_one_build(overlap: crate::schedule_host::DeliveryOverlap) {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let (first, later) = timeout(
        DEADLINE,
        crate::schedule_host::deliver_two_prompts_at_once(&second, &session_id, overlap),
    )
    .await
    .expect("both deliveries finish after the stored session's attachment commits");
    assert_eq!(
        (first.as_deref(), later.as_deref()),
        (Ok("Some(AdmissionAccepted)"), Ok("Some(AdmissionAccepted)")),
        "each delivery admits its input"
    );
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "two deliveries at once for one stored session make one build"
    );
}

/// A fire whose rebuild meets a held claim stays owed, and the next ask
/// delivers. Another materialization of the session is in progress and holds
/// the runtime's claim of it, as a `meerkat_resume` does while it rebuilds.
/// The delivery for the stored session is answered as a deferred repair, so
/// the schedule driver leaves the occurrence owed: nothing is built and no
/// model is asked. Once the claim is released the same occurrence, asked
/// again, builds the session once and admits its input.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_that_meets_a_held_claim_stays_owed_and_the_next_ask_delivers() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let mut held = Some(
        prepare_mcp_actor_materialization(&second.service, &second.runtime_adapter, &session_id)
            .await
            .expect("another materialization takes the session's claim"),
    );
    let occurrence = crate::schedule_host::exact_session_occurrence_for_rows(&session_id, 0);
    let owed = crate::schedule_host::deliver_prompt_once(&second, &occurrence).await;
    assert!(
        matches!(
            owed,
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. })
        ),
        "a fire that meets a held claim stays owed: {owed:?}"
    );
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        0,
        "nothing is built while another materialization holds the claim"
    );
    assert!(llm.requests().is_empty(), "no model call");

    release_mcp_actor_materialization(&mut held, &session_id, "the row's held claim")
        .await
        .expect("the held claim is released");
    let delivered = crate::schedule_host::deliver_prompt_once(&second, &occurrence).await;
    assert_eq!(
        delivered.as_deref().ok(),
        Some("Some(AdmissionAccepted)"),
        "the next ask delivers: {delivered:?}"
    );
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "the next ask builds the stored session once"
    );
}

/// A rebuild that is refused the session's claim leaves the rebuild that
/// holds it whole. A fire's rebuild of the stored session is held after it
/// created the session's actor and before it committed its attachment. A
/// `meerkat_resume` of the session arrives then: it finds a live actor with
/// no committed attachment, so it rebuilds, and the runtime refuses it the
/// claim the fire holds. The fire's actor is still the live one, and the
/// fire, let go, commits its attachment and admits its input.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_refused_the_claim_leaves_the_fires_uncommitted_actor_whole() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let hold = hold_materialization_at(&session_id, MaterializationHoldPoint::BeforeCommit);
    let occurrence = crate::schedule_host::exact_session_occurrence_for_rows(&session_id, 0);
    let fire = crate::schedule_host::deliver_prompt_once(&second, &occurrence);
    tokio::pin!(fire);
    let held = timeout(DEADLINE, async {
        tokio::select! {
            ended = &mut fire => Err(ended),
            () = hold.reached() => Ok(()),
        }
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!("the fire's rebuild did not reach its commit within {DEADLINE:?}")
    });
    if let Err(ended) = held {
        panic!("the fire ended before its rebuild reached its commit: {ended:?}");
    }
    assert!(
        second
            .service
            .has_live_session(&session_id)
            .await
            .expect("read the session's liveness"),
        "the held fire has created the session's actor"
    );

    let mut resume = resume_input_naming_nothing(&session_id);
    resume.prompt = "a resume that arrives while the fire's rebuild is not committed".to_string();
    let resumed = handle_meerkat_resume(&second, resume, None, None).await;
    let live_after_resume = second
        .service
        .has_live_session(&session_id)
        .await
        .expect("read the session's liveness");

    hold.release();
    let delivered = timeout(DEADLINE, &mut fire)
        .await
        .unwrap_or_else(|_elapsed| panic!("the released fire did not end within {DEADLINE:?}"));
    let observed = format!(
        "the resume: {:?}; the fire's actor live after the resume: {live_after_resume}; the fire: {delivered:?}",
        resumed
            .as_ref()
            .map(|_answer| "answered")
            .map_err(|error| error.message.as_str()),
    );
    assert!(
        resumed.is_err(),
        "the resume is refused the claim the fire holds: {observed}"
    );
    assert!(
        live_after_resume,
        "the refused resume leaves the fire's uncommitted actor in place: {observed}"
    );
    assert_eq!(
        delivered.as_deref().ok(),
        Some("Some(AdmissionAccepted)"),
        "the fire commits its attachment and admits its input: {observed}"
    );
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        1,
        "the fire built the stored session once"
    );
}

/// The same with the two rebuilds the other way round: a fire that is
/// refused the session's claim leaves a `meerkat_resume`'s uncommitted actor
/// whole. The fire has looked at its stored session for the last time,
/// found no live actor, and is held before its rebuild. A `meerkat_resume`
/// of the session rebuilds it then, runs its turn, and is held before it
/// commits its attachment. The fire, let go, reaches its rebuild: the
/// runtime refuses it the claim the resume holds, and it stays owed. The
/// resume's actor is still the live one, and the resume, let go, commits
/// its attachment and answers.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_refused_the_claim_leaves_the_resumes_uncommitted_actor_whole() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let fire_hold =
        hold_materialization_at(&session_id, MaterializationHoldPoint::FireBeforeRebuild);
    let occurrence = crate::schedule_host::exact_session_occurrence_for_rows(&session_id, 0);
    let fire = crate::schedule_host::deliver_prompt_once(&second, &occurrence);
    tokio::pin!(fire);
    let fire_held = timeout(DEADLINE, async {
        tokio::select! {
            ended = &mut fire => Err(ended),
            () = fire_hold.reached() => Ok(()),
        }
    })
    .await
    .unwrap_or_else(|_elapsed| panic!("the fire did not reach its rebuild within {DEADLINE:?}"));
    if let Err(ended) = fire_held {
        panic!("the fire ended before its rebuild: {ended:?}");
    }

    let resume_hold = hold_materialization_at(&session_id, MaterializationHoldPoint::BeforeCommit);
    let mut resume = resume_input_naming_nothing(&session_id);
    resume.prompt = "a resume that rebuilds while the fire stands before its rebuild".to_string();
    let resume = handle_meerkat_resume(&second, resume, None, None);
    tokio::pin!(resume);
    let resume_held = timeout(DEADLINE, async {
        tokio::select! {
            ended = &mut resume => Err(ended),
            () = resume_hold.reached() => Ok(()),
        }
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!("the resume's rebuild did not reach its commit within {DEADLINE:?}")
    });
    if let Err(ended) = resume_held {
        panic!(
            "the resume ended before its rebuild reached its commit: {:?}",
            ended
                .as_ref()
                .map(|_answer| "answered")
                .map_err(|error| error.message.as_str())
        );
    }
    assert!(
        second
            .service
            .has_live_session(&session_id)
            .await
            .expect("read the session's liveness"),
        "the held resume has created the session's actor"
    );
    assert_eq!(
        llm.requests().len(),
        1,
        "the held resume has run its turn on this server's model"
    );

    fire_hold.release();
    let fired = timeout(DEADLINE, &mut fire)
        .await
        .unwrap_or_else(|_elapsed| panic!("the released fire did not end within {DEADLINE:?}"));
    let live_after_fire = second
        .service
        .has_live_session(&session_id)
        .await
        .expect("read the session's liveness");

    resume_hold.release();
    let resumed = timeout(DEADLINE, &mut resume)
        .await
        .unwrap_or_else(|_elapsed| panic!("the released resume did not end within {DEADLINE:?}"));
    let observed = format!(
        "the fire: {fired:?}; the resume's actor live after the fire: {live_after_fire}; the resume: {:?}",
        resumed
            .as_ref()
            .map(|_answer| "answered")
            .map_err(|error| error.message.as_str()),
    );
    assert!(
        matches!(
            fired,
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. })
        ),
        "the fire is refused the claim the resume holds and stays owed: {observed}"
    );
    assert!(
        live_after_fire,
        "the refused fire leaves the resume's uncommitted actor in place: {observed}"
    );
    assert!(
        resumed.is_ok(),
        "the resume commits its attachment and answers: {observed}"
    );
    assert_eq!(
        crate::schedule_host::stored_session_builds(&session_id),
        0,
        "the refused fire built nothing"
    );
}

/// A rebuild that retired the session's committed attachment and is then
/// refused the claim leaves the session stored only, not live without an
/// attachment: the retirement removes that attachment's actor itself (the
/// registration's cleanup after the runtime stop discards it), so the
/// rebuild's own discard, which waits for the claim, has nothing to leave
/// behind. A fire makes the stored session live and its turn ends. A
/// `meerkat_resume` that must rebuild it retires that committed attachment
/// and is held before it asks for the claim; another materialization takes
/// the claim, and the resume, let go, is refused it. The session then has no
/// live actor, so once the claim is released a later fire makes it live
/// again and delivers.
#[tokio::test(flavor = "multi_thread")]
async fn a_rebuild_refused_the_claim_after_its_retire_leaves_the_session_stored_only() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let first = crate::schedule_host::exact_session_occurrence_for_rows(&session_id, 0);
    let delivered = crate::schedule_host::deliver_prompt_once(&second, &first).await;
    assert_eq!(
        delivered.as_deref().ok(),
        Some("Some(AdmissionAccepted)"),
        "the first fire makes the stored session live: {delivered:?}"
    );
    timeout(DEADLINE, async {
        while llm.requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!("the first fire's turn did not ask the model within {DEADLINE:?}")
    });
    session_at_rest(&second, &session_id).await;

    let hold = hold_materialization_at(&session_id, MaterializationHoldPoint::AfterRetire);
    let mut resume = resume_input_naming_nothing(&session_id);
    resume.prompt = "a resume that must rebuild the live session".to_string();
    resume.max_tokens = Some(512);
    let resume = handle_meerkat_resume(&second, resume, None, None);
    tokio::pin!(resume);
    let held = timeout(DEADLINE, async {
        tokio::select! {
            ended = &mut resume => Err(ended),
            () = hold.reached() => Ok(()),
        }
    })
    .await
    .unwrap_or_else(|_elapsed| {
        panic!("the resume did not retire the committed attachment within {DEADLINE:?}")
    });
    if let Err(ended) = held {
        panic!(
            "the resume ended before it retired the committed attachment: {:?}",
            ended
                .as_ref()
                .map(|_answer| "answered")
                .map_err(|error| error.message.as_str())
        );
    }

    let live_after_retire = second
        .service
        .has_live_session(&session_id)
        .await
        .expect("read the session's liveness");

    let mut claim = second
        .runtime_adapter
        .prepare_session_materialization(session_id.clone())
        .await
        .expect("another materialization takes the session's claim");
    hold.release();
    let resumed = timeout(DEADLINE, &mut resume)
        .await
        .unwrap_or_else(|_elapsed| panic!("the released resume did not end within {DEADLINE:?}"));
    let live_after_resume = second
        .service
        .has_live_session(&session_id)
        .await
        .expect("read the session's liveness");
    claim
        .rollback_now()
        .await
        .expect("the other materialization releases the claim");

    let later = crate::schedule_host::exact_session_occurrence_for_rows(&session_id, 1);
    let fired = crate::schedule_host::deliver_prompt_once(&second, &later).await;
    let observed = format!(
        "a live actor after the retire: {live_after_retire}; the resume: {:?}; a live actor after the resume: {live_after_resume}; the later fire: {fired:?}",
        resumed
            .as_ref()
            .map(|_answer| "answered")
            .map_err(|error| error.message.as_str()),
    );
    assert!(
        !live_after_retire,
        "the retire of the committed attachment removes that attachment's actor: {observed}"
    );
    assert!(
        resumed.is_err(),
        "the resume is refused the claim another materialization holds: {observed}"
    );
    assert!(
        !live_after_resume,
        "the refused resume leaves no live actor behind the attachment it retired: {observed}"
    );
    assert_eq!(
        fired.as_deref().ok(),
        Some("Some(AdmissionAccepted)"),
        "a later fire makes the stored session live again and delivers: {observed}"
    );
}

/// The prompt of the wake the stored-session rows deliver.
const WAKE_PROMPT: &str = "the wake prompt of the stored session row";

/// The key the stored-session rows deliver a wake under.
const WAKE_KEY: &str = "workgraph-wait:stored-session-row:waiter";

/// How many messages of the saved transcript of `session_id` carry `text`,
/// once it is `wanted` or as last read at the deadline.
async fn saved_messages_carrying_once(
    state: &MeerkatMcpState,
    session_id: &meerkat::SessionId,
    text: &str,
    wanted: usize,
) -> usize {
    let deadline = tokio::time::Instant::now() + DEADLINE;
    loop {
        let carrying = saved_messages_carrying(state, session_id, text).await;
        if carrying == wanted || tokio::time::Instant::now() >= deadline {
            return carrying;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A wake's prompt reaches a session the server only stores, as a scheduled
/// prompt does: the session is made live once, by the same ready step, and
/// the wake's input is admitted. The saved transcript then holds the wake's
/// prompt once.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_reaches_a_session_the_server_only_stores() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let (answer, detail) =
        crate::schedule_host::deliver_wake_prompt_once(&second, &session_id, WAKE_KEY, WAKE_PROMPT)
            .await;
    let live = second
        .service
        .has_live_session(&session_id)
        .await
        .expect("read the session's liveness");
    assert_eq!(
        (
            answer,
            crate::schedule_host::stored_session_builds(&session_id),
            live,
            saved_messages_carrying_once(&second, &session_id, WAKE_PROMPT, 1).await,
        ),
        ("admitted", 1, true, 1),
        "what the delivery answered, how often the stored session was built, the session live \
         afterwards, the saved messages that carry the wake's prompt: {detail}"
    );
}

/// A wake whose rebuild meets a held claim stays owed as a deferral, and the
/// next ask delivers: another materialization of the session holds the
/// runtime's claim of it. Nothing is built and no model is asked while it
/// is held; once the claim is released the same wake, asked again, builds
/// the session once and is admitted.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_that_meets_a_held_claim_stays_owed_and_the_next_ask_delivers() {
    let realm = RealmStores::new();
    let (_help, session_id) = realm.sessions_of_an_earlier_server().await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let mut held = Some(
        prepare_mcp_actor_materialization(&second.service, &second.runtime_adapter, &session_id)
            .await
            .expect("another materialization takes the session's claim"),
    );
    let (while_held, held_detail) =
        crate::schedule_host::deliver_wake_prompt_once(&second, &session_id, WAKE_KEY, WAKE_PROMPT)
            .await;
    let built_while_held = crate::schedule_host::stored_session_builds(&session_id);
    let asked_while_held = llm.requests().len();

    release_mcp_actor_materialization(&mut held, &session_id, "the row's held claim")
        .await
        .expect("the held claim is released");
    let (once_released, released_detail) =
        crate::schedule_host::deliver_wake_prompt_once(&second, &session_id, WAKE_KEY, WAKE_PROMPT)
            .await;
    assert_eq!(
        (
            while_held,
            built_while_held,
            asked_while_held,
            once_released,
            crate::schedule_host::stored_session_builds(&session_id),
        ),
        ("deferred", 0, 0, "admitted", 1),
        "what the delivery answered while the claim was held, builds and model calls by then, \
         what it answered once the claim was released, builds at the end: {held_detail}; \
         {released_detail}"
    );
}

/// A wake for a stored record with no session metadata is answered as one
/// this server does not deliver, with the reason: `meerkat_resume` does not
/// build from such a record, and no later ask changes the record. Nothing is
/// built and no model is asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_for_a_record_with_no_session_metadata_is_never_delivered_here() {
    let realm = RealmStores::new();
    let record = Session::new();
    let session_id = record.id().clone();
    seed_runtime_authority_session(&realm.runtime_store, &record).await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let (answer, detail) =
        crate::schedule_host::deliver_wake_prompt_once(&second, &session_id, WAKE_KEY, WAKE_PROMPT)
            .await;
    assert_eq!(
        (
            answer,
            detail.contains("no session metadata"),
            crate::schedule_host::stored_session_builds(&session_id),
            llm.requests().len(),
        ),
        ("never delivered here", true, 0, 0),
        "what the delivery answered, its detail naming the reason, builds, model calls: {detail}"
    );
}

/// The server's standing states the same of a record with no session
/// metadata before any delivery is asked, from the committed record alone:
/// nothing is loaded for a resume, woken or built for it. An ordinary stored
/// session is present.
#[tokio::test(flavor = "multi_thread")]
async fn the_standing_states_a_record_with_no_session_metadata_is_never_delivered_here() {
    let realm = RealmStores::new();
    let (_help, ordinary) = realm.sessions_of_an_earlier_server().await;
    let record = Session::new();
    let session_id = record.id().clone();
    seed_runtime_authority_session(&realm.runtime_store, &record).await;
    let llm = Arc::new(ToolCallScriptLlmClient::default());
    let second = realm.server(&llm).await;
    assert_stored_only(&second, &session_id).await;

    let stated = crate::schedule_host::wake_session_standing_once(&second, &session_id).await;
    let of_the_ordinary =
        crate::schedule_host::wake_session_standing_once(&second, &ordinary).await;
    let said = |standing: &Result<meerkat::surface::WakeSessionStanding, String>| match standing {
        Ok(meerkat::surface::WakeSessionStanding::NeverDeliveredHere { detail }) => {
            format!(
                "never delivered here, naming the metadata: {}",
                detail.contains("no session metadata")
            )
        }
        Ok(other) => format!("{other:?}"),
        Err(error) => format!("unread: {error}"),
    };
    assert_eq!(
        (
            said(&stated),
            said(&of_the_ordinary),
            crate::schedule_host::stored_session_builds(&session_id),
            llm.requests().len(),
        ),
        (
            "never delivered here, naming the metadata: true".to_string(),
            "Present".to_string(),
            0,
            0,
        ),
        "the standing of the record with no session metadata, of an ordinary stored session, \
         builds, model calls"
    );
}
