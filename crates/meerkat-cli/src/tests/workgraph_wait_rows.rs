//! `workgraph_wait` on rkat's own schedule host.
//!
//! rkat's schedule host runs in the persistent surface of a process. While
//! it runs it lends the realm's WorkGraph store its timer, so an agent of
//! that process is offered `workgraph_wait`; at a wait's deadline it
//! delivers the wake to the waiter's session as one turn of that session,
//! made live as a scheduled delivery makes it live. A wake it cannot
//! deliver stays owed in the store, under its key; the wake of a session
//! that was archived ends. The wake of a member of a mob that rkat's mob
//! host states it does not hold is left to age, and ends at the fixed age.

use super::schedule_into_unbuilt_session_rows::{
    Surface, a_help_session_an_earlier_process_stored, a_run_and_the_surface_it_builds,
    a_session_an_earlier_process_stored,
    a_session_an_earlier_process_stored_with_the_workgraph_tools, the_persistent_surface_over,
    the_persistent_surface_with,
};
use super::*;

const WAIT: &str = "workgraph_wait";

/// The realm's persistence, rkat's persistent surface over it with its
/// schedule host started, and the realm's WorkGraph service over the same
/// store.
struct WaitHost {
    surface: Surface,
    workgraph: meerkat::WorkGraphService,
    waits: meerkat::WorkWaitHost,
}

async fn the_wait_host(scope: &RuntimeScope) -> WaitHost {
    let (manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    let workgraph = scoped_workgraph_service(
        scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let waits = meerkat::WorkWaitHost::new(persistence.workgraph_store());
    let surface = the_persistent_surface_over(scope, manifest, persistence).await;
    WaitHost {
        surface,
        workgraph,
        waits,
    }
}

fn wait_is_offered(service: &meerkat::WorkGraphService) -> bool {
    meerkat::offered_workgraph_tools_list(service)
        .iter()
        .any(|tool| tool["name"] == WAIT)
}

/// An open item of the realm and a wait of `waiter` on it that ends `after`
/// from now, opened through the timer the realm's schedule host lends.
async fn a_wait_in(
    workgraph: &meerkat::WorkGraphService,
    waiter: serde_json::Value,
    after: std::time::Duration,
) -> meerkat::WorkWait {
    let created = meerkat::handle_unscoped_workgraph_tools_call(
        workgraph,
        "workgraph_create",
        &serde_json::json!({ "title": "an item that stays open" }),
    )
    .await
    .expect("the item is created");
    let request: meerkat::OpenWorkWaitRequest = serde_json::from_value(serde_json::json!({
        "id": created["item"]["id"],
        "until": "closed",
        "deadline_at": (chrono::Utc::now()
            + chrono::Duration::from_std(after).expect("a short duration"))
        .to_rfc3339(),
        "waiter": waiter,
    }))
    .expect("wait request");
    workgraph
        .open_wait_with_timer(request)
        .await
        .expect("the wait is opened while rkat's schedule host lends its timer")
        .wait
}

/// How the wait stands now, read by its id.
async fn the_row_of(
    workgraph: &meerkat::WorkGraphService,
    wait: &meerkat::WorkWait,
) -> meerkat::WorkWaitStatusRow {
    let mut request = meerkat::WorkWaitStatusRequest::default();
    request.wait_id = Some(wait.wait_id.clone());
    workgraph
        .wait_status(request)
        .await
        .expect("the wait is read by its id")
        .waits
        .into_iter()
        .next()
        .expect("the wait's row")
}

/// Read the wait until its waiter's wake stands as `wanted`, for at most a
/// minute, and answer the row as last read.
async fn the_row_once_the_waiter_wake_is(
    workgraph: &meerkat::WorkGraphService,
    wait: &meerkat::WorkWait,
    wanted: meerkat::WorkWaitWakeState,
) -> meerkat::WorkWaitStatusRow {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    loop {
        let row = the_row_of(workgraph, wait).await;
        if row.waiter_wake == wanted || tokio::time::Instant::now() >= deadline {
            return row;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// The wakes the store still owes.
async fn the_wakes_owed(waits: &meerkat::WorkWaitHost) -> Vec<String> {
    waits
        .owed_wakes(None, 10)
        .await
        .expect("the owed wakes")
        .wakes
        .into_iter()
        .map(|owed| owed.wake.wake_key)
        .collect()
}

impl WaitHost {
    /// An open item and a wait of `waiter` on it that ends `after` from now,
    /// opened through the timer the host lends.
    async fn a_wait_of(&self, waiter: &SessionId, after: std::time::Duration) -> meerkat::WorkWait {
        a_wait_in(
            &self.workgraph,
            serde_json::json!({ "kind": "session", "session_id": waiter.to_string() }),
            after,
        )
        .await
    }

    /// How the wait stands now, read by its id.
    async fn row_of(&self, wait: &meerkat::WorkWait) -> meerkat::WorkWaitStatusRow {
        the_row_of(&self.workgraph, wait).await
    }

    /// Read the wait until its waiter's wake stands as `wanted`, for at most
    /// a minute, and answer the row as last read.
    async fn row_once_the_waiter_wake_is(
        &self,
        wait: &meerkat::WorkWait,
        wanted: meerkat::WorkWaitWakeState,
    ) -> meerkat::WorkWaitStatusRow {
        the_row_once_the_waiter_wake_is(&self.workgraph, wait, wanted).await
    }

    /// The wakes the store still owes.
    async fn owed(&self) -> Vec<String> {
        the_wakes_owed(&self.waits).await
    }

    /// The wakes the store still owes, each with the carrier schedule its
    /// wait's record names.
    async fn owed_carriers(&self) -> Vec<(String, Option<String>)> {
        self.waits
            .owed_wakes(None, 10)
            .await
            .expect("the owed wakes")
            .wakes
            .into_iter()
            .map(|owed| (owed.wake.wake_key, owed.carrier_schedule_id))
            .collect()
    }
}

/// A realm no rkat schedule host serves offers no `workgraph_wait`: nothing
/// would fire its deadline. Once rkat's schedule host runs over the realm's
/// store, the wait is offered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rkat_offers_the_wait_once_its_schedule_host_runs() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-offered");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let workgraph = scoped_workgraph_service(
        &scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    assert!(
        !wait_is_offered(&workgraph),
        "no host serves the realm's waits before rkat's schedule host starts"
    );
    let _surface = the_persistent_surface_over(&scope, manifest, persistence).await;
    assert!(
        wait_is_offered(&workgraph),
        "rkat's schedule host lends the wait its timer while it runs"
    );
}

/// A session an earlier rkat process stored waits on an item. At the
/// deadline rkat's schedule host makes the session live, as it does for a
/// scheduled delivery, and delivers the wake as one turn of it: the
/// transcript then holds what it held and the wake, once, and the wait's
/// waiter wake reads as delivered. Later delivery passes add nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wait_of_a_stored_session_ends_at_its_deadline_as_one_turn_of_that_session() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-one-turn");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let host = the_wait_host(&scope).await;
    let before = host.surface.stored_user_texts(&session_id).await;
    assert_eq!(
        before,
        vec!["seed".to_string()],
        "what the earlier process stored"
    );

    let wait = host
        .a_wait_of(&session_id, std::time::Duration::from_millis(300))
        .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Delivered)
        .await;
    eprintln!("the wait once its wake was delivered: {row:?}");
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Delivered,
        "the waiter's wake is delivered: {row:?}"
    );
    assert_eq!(row.state, meerkat::WorkWaitState::TimedOut, "{row:?}");

    // The turn the wake started ends; the host delivers again and again.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    let mut after = host.surface.stored_user_texts(&session_id).await;
    while after.len() < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        after = host.surface.stored_user_texts(&session_id).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let after = host.surface.stored_user_texts(&session_id).await;
    eprintln!("stored user messages after the wake: {after:?}");
    assert_eq!(
        after.len(),
        2,
        "the seed and the wake, exactly one turn: {after:?}"
    );
    assert_eq!(after[0], "seed", "{after:?}");
    assert!(
        host.owed().await.is_empty(),
        "nothing is owed once the wake was delivered"
    );
}

/// A wait whose waiter is a session the realm does not hold: the wait ends
/// at its deadline and its waiter's wake stays owed in the store, the same
/// one under its key, through the host's further delivery passes. The host
/// makes no session for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_rkat_cannot_deliver_stays_owed_under_its_key() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-undelivered");
    let host = the_wait_host(&scope).await;
    let nobody = SessionId::new();
    let wait = host
        .a_wait_of(&nobody, std::time::Duration::from_millis(300))
        .await;

    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Owed)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the timed-out wait owes its waiter a wake: {row:?}"
    );
    let owed = host.owed().await;
    assert_eq!(owed.len(), 1, "one wake is owed: {owed:?}");

    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let later = host.owed().await;
    eprintln!("owed after further delivery passes: {later:?}");
    assert_eq!(later, owed, "nothing is lost: the same wake under its key");
    assert_eq!(
        host.row_of(&wait).await.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the wake still reads as owed"
    );
    assert!(
        !host.surface.holds_live(&nobody).await,
        "no session was made for the wake"
    );
}

/// A waiter that is durably gone: a stored session waits and is archived, as
/// `rkat session delete` archives it, before the wait's deadline. Its wake
/// can never be delivered, so it ends: it reads as undeliverable, nothing
/// stays owed, and the archived session is not made live.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wake_of_a_waiter_archived_before_the_deadline_ends_on_rkat() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-archived");
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let host = the_wait_host(&scope).await;
    let wait = host
        .a_wait_of(&session_id, std::time::Duration::from_millis(1500))
        .await;
    host.surface
        .state
        .service
        .archive_with_machine_protocol(
            &session_id,
            meerkat::MachineSessionArchiveProtocol::from_machine(
                host.surface.state.runtime_adapter.as_ref(),
            ),
        )
        .await
        .expect("the session is archived before the deadline");

    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Undeliverable)
        .await;
    let still_owed = host.owed().await;
    eprintln!("the archived waiter's wait: {row:?} still_owed={still_owed:?}");
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Undeliverable,
        "the wake of an archived session ends: {row:?}"
    );
    assert!(still_owed.is_empty(), "nothing stays owed: {still_owed:?}");
    assert!(
        !host.surface.holds_live(&session_id).await,
        "the archived session is not made live for the wake"
    );
}

/// A run of the same process waits. The wake is delivered into the session
/// the run holds live, as a scheduled prompt for it is: one turn of that
/// session, and the host builds no second live copy of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_the_session_of_a_run_in_the_same_process_is_delivered_into_it() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-run-session");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let workgraph = scoped_workgraph_service(
        &scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let waits = meerkat::WorkWaitHost::new(persistence.workgraph_store());
    let (surface, run) = a_run_and_the_surface_it_builds(&scope, manifest, persistence).await;
    let registration = surface.state.run_sessions.register(
        run.session_id.clone(),
        CliRunSessionServing {
            service: Arc::clone(&run.service),
            runtime_adapter: Arc::clone(&run.runtime_adapter),
        },
    );
    let host = WaitHost {
        surface,
        workgraph,
        waits,
    };

    let wait = host
        .a_wait_of(&run.session_id, std::time::Duration::from_millis(300))
        .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Delivered)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Delivered,
        "the wake of the run's session is delivered: {row:?}"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    let mut texts = host.surface.stored_user_texts(&run.session_id).await;
    while texts.len() < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        texts = host.surface.stored_user_texts(&run.session_id).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    let texts = host.surface.stored_user_texts(&run.session_id).await;
    eprintln!("the run's stored user messages after the wake: {texts:?}");
    assert_eq!(
        texts.len(),
        2,
        "the seed and the wake, exactly one turn: {texts:?}"
    );
    assert!(
        !host.surface.holds_live(&run.session_id).await,
        "the host built no second live copy of the run's session"
    );
    drop(registration);
    run.end().await;
}

/// rkat's schedule host over the realm, a wait of the stored session
/// `session_id` that ends at once, and the names of the tools the turn of
/// its wake was offered: the session is only stored, so the host makes it
/// live for the wake, and its model records what it was sent.
async fn the_tools_of_the_turn_a_wake_starts(
    scope: &RuntimeScope,
    session_id: &SessionId,
) -> (WaitHost, Vec<String>) {
    let (manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    let workgraph = scoped_workgraph_service(
        scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let waits = meerkat::WorkWaitHost::new(persistence.workgraph_store());
    let offered = Arc::new(Mutex::new(Vec::<String>::new()));
    let model: Arc<dyn LlmClient> = Arc::new(CapturingLlmClient::new(
        Arc::clone(&offered),
        Arc::new(Mutex::new(None)),
    ));
    let surface = the_persistent_surface_with(
        scope,
        manifest,
        persistence,
        CliScheduledResumeSeams {
            llm_override: Some(model),
            load: None,
        },
    )
    .await;
    let host = WaitHost {
        surface,
        workgraph,
        waits,
    };
    assert!(
        wait_is_offered(&host.workgraph),
        "the store the host opened has its timer"
    );

    let wait = host
        .a_wait_of(session_id, std::time::Duration::from_millis(300))
        .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Delivered)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Delivered,
        "the waiter's wake is delivered: {row:?}"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    let mut texts = host.surface.stored_user_texts(session_id).await;
    while texts.len() < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        texts = host.surface.stored_user_texts(session_id).await;
    }
    assert_eq!(texts.len(), 2, "the wake's turn ran: {texts:?}");
    assert!(
        host.surface.holds_live(session_id).await,
        "the host made the stored session live for the wake"
    );

    let offered = offered.lock().expect("the captured tool names").clone();
    eprintln!("the tools the woken turn was offered: {offered:?}");
    (host, offered)
}

/// A session rkat makes live for a wake has the tools its record names. One
/// stored with the WorkGraph tools on is offered them in the turn its wake
/// starts, over the store that holds the host's timer: the read of its
/// waits, and the wait itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_stored_with_the_workgraph_tools_is_offered_the_wait_once_rkat_makes_it_live() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-resumed-tools");
    let session_id = a_session_an_earlier_process_stored_with_the_workgraph_tools(&scope).await;

    let (host, offered) = the_tools_of_the_turn_a_wake_starts(&scope, &session_id).await;

    assert_eq!(
        host.surface.stored_workgraph_tools(&session_id).await,
        meerkat_core::ToolCategoryOverride::Enable,
        "the session's record holds the WorkGraph tools as on"
    );
    let missing: Vec<&str> = ["workgraph_wait_status", WAIT]
        .into_iter()
        .filter(|wanted| !offered.iter().any(|name| name == wanted))
        .collect();
    assert!(
        missing.is_empty(),
        "the woken turn is offered the read of its waits and the wait; missing {missing:?} of {offered:?}"
    );
}

/// A stored session whose record holds no choice for the WorkGraph tools
/// follows the realm's configuration when rkat makes it live. The default
/// configuration leaves them off: the turn its wake starts is offered the
/// schedule tools and no WorkGraph tool, the wait among those it lacks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_stored_with_no_choice_for_the_workgraph_tools_is_made_live_without_them() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-resumed-no-tools");
    let session_id = a_session_an_earlier_process_stored(&scope).await;

    let (host, offered) = the_tools_of_the_turn_a_wake_starts(&scope, &session_id).await;

    assert_eq!(
        host.surface.stored_workgraph_tools(&session_id).await,
        meerkat_core::ToolCategoryOverride::Inherit,
        "the session's record holds no choice for the WorkGraph tools"
    );
    assert!(
        offered.iter().any(|name| name == "meerkat_schedule_list"),
        "the woken turn's tools were recorded, the schedule tools among them: {offered:?}"
    );
    let workgraph: Vec<&String> = offered
        .iter()
        .filter(|name| name.starts_with("workgraph_"))
        .collect();
    assert!(
        workgraph.is_empty(),
        "under the default configuration the woken turn is offered no WorkGraph tool: {workgraph:?}"
    );
}

/// A stored session rkat does not resume, by a typed fact of its record, is
/// one its schedule host never delivers a wake to, and the host states so
/// when it is asked how the session stands, before any delivery. A help
/// session is such a session: its tools exist only in the live session that
/// ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rkat_states_that_it_never_delivers_a_wake_to_a_stored_help_session() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-standing-help");
    let session_id = a_help_session_an_earlier_process_stored(&scope).await;
    let host = the_wait_host(&scope).await;

    let standing = host.surface.wake_standing(&session_id).await;
    eprintln!("the standing of a stored help session: {standing:?}");
    let meerkat::surface::WakeSessionStanding::NeverDeliveredHere { detail } = standing else {
        panic!("the host states it never delivers a wake to a stored help session: {standing:?}");
    };
    assert!(
        detail.contains(&session_id.to_string()) && detail.contains("cannot be resumed"),
        "the detail names the session and the reason: {detail}"
    );
    assert!(
        !host.surface.holds_live(&session_id).await,
        "stating it made nothing live"
    );
}

/// A load of the stored record that answers with `refusal`, whatever the
/// store holds.
fn a_load_that_answers(refusal: fn(&SessionId) -> CliResumeLoadRefusal) -> CliResumeLoad {
    Arc::new(move |_store, session_id| Box::pin(async move { Err(refusal(session_id)) }))
}

/// rkat's schedule host over a realm with one stored session, the load of a
/// stored record answered by `load` (`None`: the realm's store), and what
/// the host states about that session.
async fn the_standing_of_a_stored_session(
    realm: &str,
    load: Option<CliResumeLoad>,
) -> (SessionId, meerkat::surface::WakeSessionStanding) {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), realm);
    let session_id = a_session_an_earlier_process_stored(&scope).await;
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let surface = the_persistent_surface_with(
        &scope,
        manifest,
        persistence,
        CliScheduledResumeSeams {
            llm_override: None,
            load,
        },
    )
    .await;
    let standing = surface.wake_standing(&session_id).await;
    assert!(
        !surface.holds_live(&session_id).await,
        "stating it made nothing live"
    );
    (session_id, standing)
}

/// The other facts of a stored record by which rkat does not resume a
/// session, each put in the way of the record's load: a record with no
/// session metadata, a mob member's session, and a record the store says it
/// cannot read. For each the host states that it never delivers a wake to
/// the session. A stored session it resumes, and a store that does not
/// answer the load, are not such a statement: the session stands as present.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rkat_states_the_same_for_each_record_it_does_not_resume_and_for_no_other() {
    let never: [(&str, fn(&SessionId) -> CliResumeLoadRefusal, &str); 3] = [
        (
            "cli-wait-standing-no-metadata",
            |_| CliResumeLoadRefusal::MissingMetadata,
            "holds no session metadata",
        ),
        (
            "cli-wait-standing-member",
            |_| CliResumeLoadRefusal::MobMember {
                member: "worker".to_string(),
                mob_id: "team".to_string(),
            },
            "belongs to member 'worker' of mob 'team'",
        ),
        (
            "cli-wait-standing-unreadable",
            |session_id| {
                CliResumeLoadRefusal::Load(meerkat::SessionStoreError::Corrupted(
                    session_id.clone(),
                ))
            },
            "cannot be read",
        ),
    ];
    for (realm, refusal, words) in never {
        let (session_id, standing) =
            the_standing_of_a_stored_session(realm, Some(a_load_that_answers(refusal))).await;
        eprintln!("{realm}: {standing:?}");
        let meerkat::surface::WakeSessionStanding::NeverDeliveredHere { detail } = standing else {
            panic!("{realm}: the host states it never delivers a wake here: {standing:?}");
        };
        assert!(
            detail.contains(&session_id.to_string()) && detail.contains(words),
            "{realm}: the detail names the session and the reason: {detail}"
        );
    }

    let (_, resumed) = the_standing_of_a_stored_session("cli-wait-standing-resumed", None).await;
    assert_eq!(
        resumed,
        meerkat::surface::WakeSessionStanding::Present,
        "a stored session the host resumes is present"
    );
    let (_, busy) = the_standing_of_a_stored_session(
        "cli-wait-standing-busy",
        Some(a_load_that_answers(|_| {
            CliResumeLoadRefusal::Load(meerkat::SessionStoreError::Io(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "database is locked",
            )))
        })),
    )
    .await;
    assert_eq!(
        busy,
        meerkat::surface::WakeSessionStanding::Present,
        "a store that does not answer the load says nothing final about the session"
    );
}

/// A wait of a stored help session on rkat. At the deadline the wait times
/// out and owes the wake; rkat asks no delivery for it and makes nothing
/// live, the session gets no turn, the wake stays owed, and the wait's
/// carrier is armed for the time the wake may end at, seven days after the
/// deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_a_stored_help_session_stays_owed_and_waits_for_its_age_on_rkat() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-help-ages");
    let session_id = a_help_session_an_earlier_process_stored(&scope).await;
    let host = the_wait_host(&scope).await;
    let wait = host
        .a_wait_of(&session_id, std::time::Duration::from_millis(300))
        .await;

    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Owed)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the timed-out wait owes its waiter a wake: {row:?}"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut owed = host.owed_carriers().await;
    while owed.iter().all(|(_, carrier)| carrier.is_none())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        owed = host.owed_carriers().await;
    }
    eprintln!("the owed wake and the carrier its wait names: {owed:?}");
    let [(_, Some(carrier))] = &owed[..] else {
        panic!("one wake is owed and its wait names an armed carrier: {owed:?}");
    };
    let due = host
        .surface
        .next_due(carrier)
        .await
        .expect("the carrier has an occurrence yet to fire");
    let age = due - wait.deadline_at;
    assert!(
        age >= chrono::Duration::days(7)
            && age < chrono::Duration::days(7) + chrono::Duration::minutes(1),
        "the carrier is armed for seven days after the deadline, not for now: due {due}, deadline {}",
        wait.deadline_at
    );

    let texts = host.surface.stored_user_texts(&session_id).await;
    assert_eq!(texts.len(), 1, "the help session got no turn: {texts:?}");
    assert!(
        !host.surface.holds_live(&session_id).await,
        "nothing was made live for the wake"
    );
    assert_eq!(
        host.row_of(&wait).await.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the wake still reads as owed"
    );
}

/// One call of a schedule tool over `service`, answered as text: the
/// result's JSON, or the refusal as it is rendered.
async fn a_schedule_tool_call(
    service: &meerkat::ScheduleService,
    name: &str,
    arguments: serde_json::Value,
) -> Result<String, String> {
    meerkat::handle_schedule_tools_call(service, name, &arguments)
        .await
        .map(|value| value.to_string())
        .map_err(|error| format!("{error:?}"))
}

/// The schedule tools of a run stand on a schedule service the run makes
/// for itself, beside the one its schedule host holds. Over the run's
/// service, as over the host's, the host's carrier is not listed, a read
/// and every write of it answer as for an id that names nothing, and a
/// create on the carrier's name is refused.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_schedule_tools_of_a_run_do_not_show_or_write_the_hosts_carrier() {
    let carrier = meerkat::surface::WORKGRAPH_WAIT_CARRIER_RUNNABLE;
    let on_the_carrier = || {
        serde_json::json!({
            "name": "a schedule on the carrier's name",
            "trigger": {
                "type": "once",
                "due_at_utc": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
            },
            "target": { "target_kind": "host_runnable", "runnable": carrier },
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1,
        })
    };
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-run-tools");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    // The service a run's schedule tools stand on, as the run makes it.
    let run_service = persistence.schedule_service();
    let surface = the_persistent_surface_over(&scope, manifest, persistence).await;
    let host_service = surface
        .state
        .mob_state_cache
        .schedule_service
        .clone()
        .expect("the surface's schedule service");

    let request: meerkat::CreateScheduleRequest =
        serde_json::from_value(on_the_carrier()).expect("create request");
    let own = host_service
        .create(request)
        .await
        .expect("the host's own schedule, through its service");
    let own_id = own.schedule_id.to_string();
    let unknown_id = meerkat::ScheduleId::new().to_string();

    for (whose, service) in [("the host's", &host_service), ("the run's", &run_service)] {
        let listed = a_schedule_tool_call(service, "meerkat_schedule_list", serde_json::json!({}))
            .await
            .expect("the list");
        assert!(
            !listed.contains(&own_id),
            "over {whose} service the carrier is not listed: {listed}"
        );
        for (tool, arguments) in [
            ("meerkat_schedule_get", serde_json::json!({})),
            (
                "meerkat_schedule_update",
                serde_json::json!({ "name": "renamed by a caller" }),
            ),
            ("meerkat_schedule_pause", serde_json::json!({})),
            ("meerkat_schedule_resume", serde_json::json!({})),
            ("meerkat_schedule_delete", serde_json::json!({})),
        ] {
            let of = |id: &str| {
                let mut arguments = arguments.clone();
                arguments["schedule_id"] = serde_json::json!(id);
                arguments
            };
            let nothing = a_schedule_tool_call(service, tool, of(&unknown_id))
                .await
                .expect_err("an id that names nothing");
            let hidden = a_schedule_tool_call(service, tool, of(&own_id)).await;
            assert_eq!(
                hidden,
                Err(nothing),
                "over {whose} service {tool} of the carrier answers as for an id that names nothing"
            );
        }
        let created =
            a_schedule_tool_call(service, "meerkat_schedule_create", on_the_carrier()).await;
        assert!(
            created.is_err(),
            "over {whose} service a create on the carrier's name is refused: {created:?}"
        );
    }
    assert_eq!(
        host_service.get(&own.schedule_id).await.expect("stored"),
        own,
        "the host's carrier is as it was"
    );
}

/// A wait opened on rkat's schedule host, over the realm's own stores. The
/// schedule tools of a run, which stand on a schedule service the run makes
/// for itself over the realm's schedule store, list no schedule of the wait:
/// the timer the host armed for its deadline is the host's own. The wait is
/// still read by its id, waiting, with the deadline it was opened with.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_schedule_tools_of_a_run_do_not_list_a_waits_timer_and_the_wait_reads_its_deadline() {
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-timer-hidden");
    let (manifest, persistence) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    // The service a run's schedule tools stand on, as the run makes it.
    let run_service = persistence.schedule_service();
    let workgraph = scoped_workgraph_service(
        &scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let _surface = the_persistent_surface_over(&scope, manifest, persistence).await;

    let waiter = SessionId::new();
    let wait = a_wait_in(
        &workgraph,
        serde_json::json!({ "kind": "session", "session_id": waiter.to_string() }),
        std::time::Duration::from_hours(1),
    )
    .await;
    assert_eq!(
        run_service
            .list()
            .await
            .expect("the schedules of the realm's store")
            .len(),
        1,
        "the host armed one schedule for the wait: its timer"
    );

    let listed = a_schedule_tool_call(&run_service, "meerkat_schedule_list", serde_json::json!({}))
        .await
        .expect("the list");
    let listed: serde_json::Value = serde_json::from_str(&listed).expect("the list as JSON");
    assert_eq!(
        listed["schedules"],
        serde_json::json!([]),
        "the schedule tools list no schedule of the wait: {listed}"
    );

    let row = the_row_of(&workgraph, &wait).await;
    assert_eq!(row.state, meerkat::WorkWaitState::Waiting, "{row:?}");
    assert_eq!(
        row.deadline_at, wait.deadline_at,
        "the wait reads the deadline it was opened with: {row:?}"
    );
}

/// A realm whose store answers no session hosting claims (the locks beside
/// it cannot be trusted on its filesystem): rkat cannot tell whether another
/// process serves a stored session there, so it makes none live, for a
/// scheduled prompt or for a wake. Its schedule host states that for an
/// ordinary stored session that is not live in the process: the wake of a
/// wait of that session stays owed, the session gets no turn, and the wait's
/// carrier is armed for seven days after the deadline. A session a run of
/// the process holds live is present on the same realm.
///
/// The realm is opened as the facade opens a SQLite realm, with one
/// difference: its runtime store is given no hosting paths, which is what a
/// store on such a filesystem answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_a_realm_without_hosting_claims_a_stored_sessions_wake_stays_owed_and_waits_for_its_age()
{
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-no-claims");
    let session_id = a_session_an_earlier_process_stored(&scope).await;

    let (manifest, opened) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    drop(opened);
    let paths =
        meerkat_store::realm_paths_in(&scope.locator.state_root, scope.locator.realm.as_str());
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new_head_canonical(
            paths.sessions_sqlite_path.clone(),
        )
        .expect("the realm's runtime store, with no hosting paths"),
    );
    assert!(
        matches!(
            runtime_store.hosting_capability(),
            meerkat_runtime::HostingCapability::None
        ),
        "the store answers no hosting claims"
    );
    let persistence = PersistenceBundle::new_with_subsystem_stores(
        Arc::new(
            meerkat::SqliteSessionStore::open(paths.sessions_sqlite_path.clone())
                .expect("the realm's session store"),
        ),
        runtime_store,
        Arc::new(meerkat_store::FsBlobStore::new(paths.root.join("blobs"))),
        Arc::new(
            meerkat::SqliteScheduleStore::open(paths.sessions_sqlite_path.clone())
                .expect("the realm's schedule store"),
        ),
        Arc::new(
            meerkat::SqliteWorkGraphStore::open(paths.root.join("workgraph.sqlite3"))
                .expect("the realm's WorkGraph store"),
        ),
    )
    .expect("the realm composed over a store without hosting claims");
    let workgraph = scoped_workgraph_service(
        &scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let waits = meerkat::WorkWaitHost::new(persistence.workgraph_store());
    let (surface, run) = a_run_and_the_surface_it_builds(&scope, manifest, persistence).await;
    let registration = surface.state.run_sessions.register(
        run.session_id.clone(),
        CliRunSessionServing {
            service: Arc::clone(&run.service),
            runtime_adapter: Arc::clone(&run.runtime_adapter),
        },
    );
    let host = WaitHost {
        surface,
        workgraph,
        waits,
    };

    let standing = host.surface.wake_standing(&session_id).await;
    eprintln!("the standing of a stored session on a realm without hosting claims: {standing:?}");
    let meerkat::surface::WakeSessionStanding::NeverDeliveredHere { detail } = standing else {
        panic!("the host states it never delivers a wake to a stored session here: {standing:?}");
    };
    assert!(
        detail.contains(&session_id.to_string()) && detail.contains("no session hosting claims"),
        "the detail names the session and the reason: {detail}"
    );
    assert_eq!(
        host.surface.wake_standing(&run.session_id).await,
        meerkat::surface::WakeSessionStanding::Present,
        "a session a run of the process holds live is present"
    );

    let wait = host
        .a_wait_of(&session_id, std::time::Duration::from_millis(300))
        .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Owed)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the timed-out wait owes its waiter a wake: {row:?}"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut owed = host.owed_carriers().await;
    while owed.iter().all(|(_, carrier)| carrier.is_none())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        owed = host.owed_carriers().await;
    }
    eprintln!("the owed wake and the carrier its wait names: {owed:?}");
    let [(_, Some(carrier))] = &owed[..] else {
        panic!("one wake is owed and its wait names an armed carrier: {owed:?}");
    };
    let due = host
        .surface
        .next_due(carrier)
        .await
        .expect("the carrier has an occurrence yet to fire");
    let age = due - wait.deadline_at;
    assert!(
        age >= chrono::Duration::days(7)
            && age < chrono::Duration::days(7) + chrono::Duration::minutes(1),
        "the carrier is armed for seven days after the deadline, not for now: due {due}, deadline {}",
        wait.deadline_at
    );
    let texts = host.surface.stored_user_texts(&session_id).await;
    assert_eq!(texts.len(), 1, "the stored session got no turn: {texts:?}");
    assert!(
        !host.surface.holds_live(&session_id).await,
        "nothing was made live for the wake"
    );
    drop(registration);
    run.end().await;
}

/// The waiter of a wait that is `member` of the mob `mob_id`.
#[cfg(feature = "mob")]
fn a_member_as_waiter(mob_id: &str, member: &str) -> serde_json::Value {
    serde_json::to_value(meerkat::GoalAttentionTarget::Owner {
        owner_key: meerkat::WorkOwnerKey::mob_agent(mob_id, member).expect("member key"),
    })
    .expect("the waiter as JSON")
}

/// The identity of `member` of the mob `mob_id` as the delivery of a wake
/// names it to a mob host.
#[cfg(feature = "mob")]
fn the_identity_a_members_wake_names(mob_id: &str, member: &str) -> meerkat::IdentityTargetBinding {
    meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: String::new(),
            member: member.to_string(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::ContentInput::Text("Your wait ended.".to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    )
}

/// Whether rkat's mob state cache holds a hydrated mob state.
#[cfg(feature = "mob")]
async fn holds_a_hydrated_mob_state(cache: &CliMobStateCache) -> bool {
    cache.state.lock().await.is_some()
}

/// A wait whose waiter is a member of a mob no host holds, on rkat's
/// persistent surface. Asked before anything was delivered, rkat's mob host
/// cannot say whether it holds the member's mob, and the question hydrates
/// nothing. At the deadline the wait times out. The first delivery of the
/// wake hydrates rkat's mob state and reads the stores: no record names the
/// mob, nothing is begun and nobody is woken. The occurrence after that one
/// is answered from the hydrated state that the mob is not held here, and
/// the wake is left to age, as on the stock mob host: it stays owed, and
/// its wait's carrier is armed for the time the wake may end at, seven days
/// after the deadline, not for another delivery.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_a_member_of_a_mob_no_host_holds_is_left_to_age_on_rkat() {
    use meerkat::surface::MobIdentityHolding;

    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-member-ages");
    let host = the_wait_host(&scope).await;
    let cache = Arc::clone(&host.surface.state.mob_state_cache);
    // rkat's mob host over the surface's own service, runtime and cache, as
    // the surface builds the one its schedule host asks.
    let mob_host = build_cli_schedule_mob_host(
        scope.clone(),
        Arc::clone(&host.surface.state.service),
        Arc::clone(&host.surface.state.runtime_adapter),
        Arc::clone(&cache),
    );
    let member = the_identity_a_members_wake_names("never-made", "scout");
    assert_eq!(
        mob_host.identity_holding(&member).await,
        MobIdentityHolding::CannotSay,
        "before a delivery hydrated its mob state rkat's mob host cannot say"
    );
    assert!(
        !holds_a_hydrated_mob_state(&cache).await,
        "the question hydrated nothing"
    );

    let wait = a_wait_in(
        &host.workgraph,
        a_member_as_waiter("never-made", "scout"),
        std::time::Duration::from_millis(300),
    )
    .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Owed)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the timed-out wait owes its waiter a wake: {row:?}"
    );

    // The wait's carrier, once its occurrence yet to fire is due at the
    // age: a carrier armed for another delivery is due within minutes.
    let age_of = |due: chrono::DateTime<chrono::Utc>| due - wait.deadline_at;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    let mut owed = host.owed_carriers().await;
    let mut due = None;
    loop {
        if let [(_, Some(carrier))] = &owed[..] {
            due = host.surface.next_due(carrier).await.or(due);
        }
        if due.is_some_and(|due| age_of(due) >= chrono::Duration::days(7))
            || tokio::time::Instant::now() >= deadline
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        owed = host.owed_carriers().await;
    }
    eprintln!("the owed wake, its wait's carrier and when that is due: {owed:?} {due:?}");
    let [(_, Some(_))] = &owed[..] else {
        panic!("one wake is owed and its wait names an armed carrier: {owed:?}");
    };
    assert!(
        due.is_some_and(|due| {
            age_of(due) >= chrono::Duration::days(7)
                && age_of(due) < chrono::Duration::days(7) + chrono::Duration::minutes(1)
        }),
        "the carrier is armed for seven days after the deadline, not for another delivery: due {due:?}, deadline {}",
        wait.deadline_at
    );
    assert_eq!(
        host.row_of(&wait).await.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the wake is owed until the age"
    );
    assert!(
        holds_a_hydrated_mob_state(&cache).await,
        "the delivery hydrated rkat's mob state"
    );
    assert_eq!(
        mob_host.identity_holding(&member).await,
        MobIdentityHolding::NotHeldHere,
        "over its hydrated state rkat's mob host states what the stock mob host states"
    );
}

/// rkat's schedule host over a realm and what a row reads of it: the
/// realm's WorkGraph service, the host's read of the waits of its store,
/// rkat's mob host and the mob state cache it answers from.
#[cfg(feature = "mob")]
struct WaitHostObservingAt {
    workgraph: meerkat::WorkGraphService,
    waits: meerkat::WorkWaitHost,
    mob_host: Arc<dyn SurfaceScheduleMobHost>,
    mob_state_cache: Arc<CliMobStateCache>,
    schedule_host: meerkat::surface::ScheduleHostHandle,
}

/// rkat's schedule host over the realm, composed as rkat's persistent
/// surface composes it: the realm's stores, rkat's session host, and rkat's
/// mob host over a mob state cache that holds nothing yet. One difference:
/// its wait host observes the waits at the time `clock` answers, where the
/// surface's reads the system clock, so a row reaches what depends on a
/// wait's age without waiting for it.
#[cfg(feature = "mob")]
async fn the_wait_host_observing_at(
    scope: &RuntimeScope,
    clock: meerkat::surface::WorkGraphWaitClock,
) -> WaitHostObservingAt {
    let (_manifest, persistence) = create_persistence_bundle(scope)
        .await
        .expect("the realm's persistence opens");
    let workgraph = scoped_workgraph_service(
        scope,
        &persistence,
        &meerkat_core::WorkGraphAttentionHostKeys::default(),
    );
    let waits = meerkat::WorkWaitHost::new(persistence.workgraph_store());
    let schedule_service = persistence.schedule_service();
    let workgraph_store = persistence.workgraph_store();
    let stored_sessions = persistence.session_store();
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
    let mob_state_cache = Arc::new(CliMobStateCache {
        state: tokio::sync::Mutex::new(None),
        schedule_service: Some(schedule_service.clone()),
    });
    let mob_host = build_cli_schedule_mob_host(
        scope.clone(),
        Arc::clone(&service),
        Arc::clone(&runtime_adapter),
        Arc::clone(&mob_state_cache),
    );
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = Arc::new(CliScheduleSessionHost {
        service,
        runtime_adapter,
        workgraph_service: workgraph.clone(),
        stored_sessions,
        run_sessions: Arc::new(CliRunSessions::default()),
        resume: CliScheduledResume {
            scope: scope.clone(),
            seams: CliScheduledResumeSeams::default(),
        },
        resumed: Arc::new(CliHostResumedSessions::default()),
    });
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(
            schedule_service.clone(),
            session_host,
            Arc::clone(&mob_host),
        )
        .with_workgraph_waits_observed_by(workgraph_store, clock),
    );
    let schedule_host = spawn_schedule_host(
        schedule_service,
        adapter,
        format!("rkat:{}", scope.locator.realm.as_str()),
    );
    WaitHostObservingAt {
        workgraph,
        waits,
        mob_host,
        mob_state_cache,
        schedule_host,
    }
}

/// The same wake where the host observes the waits thirty days ahead, so
/// the wait is past its deadline plus the age a wake whose owner is never
/// found ends at. The row composes rkat's schedule host as rkat's
/// persistent surface composes it, with the time its wait host observes
/// the waits at as the one difference. The composition is repeated here by
/// hand: a change of the surface's composition is followed by the row that
/// runs on the persistent surface itself, not by this one. Asked before
/// anything was delivered, rkat's mob host cannot say and hydrates
/// nothing. The first delivery
/// hydrates rkat's mob state and reads the stores; the occurrence after it
/// is answered that the mob is not held here, and the wake ends as it ends
/// on the stock mob host: its waiter's wake reads as one whose owner was
/// never found, and nothing stays owed. Stand-in: the time source of the
/// wait host's passes.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_a_member_of_a_mob_no_host_holds_ends_at_the_age_on_rkat() {
    use meerkat::surface::MobIdentityHolding;

    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-member-aged");
    let host = the_wait_host_observing_at(
        &scope,
        Arc::new(|| chrono::Utc::now() + chrono::Duration::days(30)),
    )
    .await;
    let member = the_identity_a_members_wake_names("never-made", "scout");
    assert_eq!(
        host.mob_host.identity_holding(&member).await,
        MobIdentityHolding::CannotSay,
        "before a delivery hydrated its mob state rkat's mob host cannot say"
    );
    assert!(
        !holds_a_hydrated_mob_state(&host.mob_state_cache).await,
        "the question hydrated nothing"
    );

    let wait = a_wait_in(
        &host.workgraph,
        a_member_as_waiter("never-made", "scout"),
        std::time::Duration::from_millis(300),
    )
    .await;
    let row = the_row_once_the_waiter_wake_is(
        &host.workgraph,
        &wait,
        meerkat::WorkWaitWakeState::OwnerNotFound,
    )
    .await;
    let still_owed = the_wakes_owed(&host.waits).await;
    eprintln!("the wait of a member of a mob no host holds: {row:?} still_owed={still_owed:?}");
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::OwnerNotFound,
        "past the age the wake ends as one whose owner was never found: {row:?}"
    );
    assert_eq!(row.state, meerkat::WorkWaitState::TimedOut, "{row:?}");
    assert!(still_owed.is_empty(), "nothing stays owed: {still_owed:?}");
    assert!(
        holds_a_hydrated_mob_state(&host.mob_state_cache).await,
        "the delivery hydrated rkat's mob state"
    );
    assert_eq!(
        host.mob_host.identity_holding(&member).await,
        MobIdentityHolding::NotHeldHere,
        "over its hydrated state rkat's mob host states what the stock mob host states"
    );
    host.schedule_host.shutdown().await;
}

/// The form of the answer at rkat's mob host. While its cache holds no
/// hydrated mob state it cannot say, and the question hydrates nothing.
/// While the cache's lock is held, as a hydration under way holds it, it
/// cannot say either and does not wait for the lock. Once the cache holds a
/// state, the answer is the stock mob host's over that state: a mob the
/// state holds is held here.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rkats_mob_host_answers_the_holding_question_from_its_hydrated_state_and_loads_nothing() {
    use meerkat::surface::MobIdentityHolding;

    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-holding-form");
    let host = the_wait_host_observing_at(&scope, Arc::new(chrono::Utc::now)).await;
    let member = the_identity_a_members_wake_names("crew", "scout");

    assert_eq!(
        host.mob_host.identity_holding(&member).await,
        MobIdentityHolding::CannotSay,
        "with no hydrated mob state rkat's mob host cannot say"
    );
    assert!(
        !holds_a_hydrated_mob_state(&host.mob_state_cache).await,
        "the question hydrated nothing"
    );

    let hydrating = host.mob_state_cache.state.lock().await;
    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        host.mob_host.identity_holding(&member),
    )
    .await;
    assert_eq!(
        answer.ok(),
        Some(MobIdentityHolding::CannotSay),
        "while the cache's lock is held the question is answered at once, and not from the cache"
    );
    assert!(hydrating.is_none(), "the question hydrated nothing");
    drop(hydrating);

    let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
    let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
        "id": "crew",
        "profiles": {
            "worker": {
                "model": "gpt-5.4",
                "external_addressable": true,
                "tools": {
                    "comms": true
                }
            }
        }
    }))
    .expect("the mob's definition decodes");
    mob_state
        .mob_create_definition(definition)
        .await
        .expect("the mob the hydrated state holds");
    *host.mob_state_cache.state.lock().await = Some(Arc::clone(&mob_state));
    assert_eq!(
        host.mob_host.identity_holding(&member).await,
        MobIdentityHolding::HeldHere,
        "over a hydrated state the answer is the stock mob host's: the state holds the mob"
    );
    host.schedule_host.shutdown().await;
}

/// Which member of a mob a name names, at rkat's mob host. The question is
/// put for a delivery, inside a fired occurrence, so rkat hydrates its mob
/// state for it as a delivery does and passes the question on to the stock
/// mob host over that state: a holder named by its name is woken on rkat.
/// A mob state that cannot be hydrated now is no statement about the name:
/// rkat answers that the mob's members cannot be read now, and keeps
/// nothing. Over a state that holds the mob, the member is named by its
/// name and a name the mob holds nothing for names no member; a mob the
/// state never held is not rkat's to speak of.
#[cfg(feature = "mob")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rkats_mob_host_hydrates_its_mob_state_to_say_which_member_a_name_names() {
    use meerkat::surface::MobMemberNamed;

    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-naming-form");
    let host = the_wait_host_observing_at(&scope, Arc::new(chrono::Utc::now)).await;

    // The realm's config document does not parse, so rkat's mob state
    // cannot be hydrated.
    let document =
        meerkat_store::realm_paths_in(&scope.locator.state_root, scope.locator.realm.as_str())
            .config_path;
    let as_it_was = std::fs::read(&document).ok();
    if let Some(directory) = document.parent() {
        std::fs::create_dir_all(directory).expect("the realm's directory");
    }
    std::fs::write(&document, "this is [no config document").expect("write the document");
    assert_eq!(
        host.mob_host.member_named("crew-naming", "scout").await,
        MobMemberNamed::NotNow,
        "a mob state that cannot be hydrated is no statement about the name"
    );
    assert!(
        !holds_a_hydrated_mob_state(&host.mob_state_cache).await,
        "a hydration that failed keeps nothing"
    );
    match as_it_was {
        Some(bytes) => std::fs::write(&document, bytes).expect("put the document back"),
        None => std::fs::remove_file(&document).expect("remove the document"),
    }

    assert_eq!(
        host.mob_host.member_named("never-made", "scout").await,
        MobMemberNamed::CannotSay,
        "a mob rkat's mob state never held is not its to speak of"
    );
    assert!(
        holds_a_hydrated_mob_state(&host.mob_state_cache).await,
        "the question hydrated rkat's mob state, as a delivery does"
    );

    let mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory();
    let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
        "id": "crew-naming",
        "profiles": {
            "worker": {
                "model": "gpt-5.4",
                "external_addressable": true,
                "tools": {
                    "comms": true
                }
            }
        }
    }))
    .expect("the mob's definition decodes");
    let mob_id = mob_state
        .mob_create_definition(definition)
        .await
        .expect("the mob the hydrated state holds");
    mob_state
        .mob_spawn(
            &mob_id,
            meerkat_mob::ProfileName::from("worker"),
            meerkat_mob::AgentIdentity::from("scout"),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            None,
            None,
        )
        .await
        .expect("the member is seated");
    *host.mob_state_cache.state.lock().await = Some(Arc::clone(&mob_state));
    assert_eq!(
        host.mob_host.member_named("crew-naming", "scout").await,
        MobMemberNamed::Member {
            member_id: "scout".to_string()
        },
        "over a hydrated state the answer is the stock mob host's: the member is named"
    );
    assert_eq!(
        host.mob_host
            .member_named("crew-naming", "nobody-of-that-name")
            .await,
        MobMemberNamed::NoMember,
        "and a name the mob holds nothing for names no member"
    );
    host.schedule_host.shutdown().await;
}

/// The text of `rkat workgraph waits` says what a wait is for after its
/// item, from the row's typed members: nothing for a wait for the close of
/// the item itself, whose line is what it was, and the subject, the
/// condition and the evidence count a wait was opened at for the others.
#[test]
fn the_text_of_a_wait_says_what_it_is_for_when_that_is_not_the_items_close() {
    let row = |members: serde_json::Value| -> meerkat::WorkWaitStatusRow {
        let mut row = serde_json::json!({
            "wait_id": "wait_text",
            "item_id": "work_text",
            "until": "closed",
            "deadline_at": "2026-12-02T12:00:00Z",
            "created_at": "2026-12-02T11:00:00Z",
            "state": "waiting",
            "waiter_wake": "not_owed",
            "owner_wake": "not_owed",
        });
        for (name, value) in members.as_object().expect("members").clone() {
            row[name] = value;
        }
        serde_json::from_value(row).expect("a status row")
    };
    let note = |members: serde_json::Value| {
        workgraph_wait_subject_note(&row(members)).expect("the note of a row")
    };
    assert_eq!(note(serde_json::json!({})), "");
    assert_eq!(note(serde_json::json!({ "on": "item" })), "");
    assert_eq!(
        note(serde_json::json!({ "on": "checklist" })),
        " (on checklist)"
    );
    assert_eq!(
        note(serde_json::json!({ "until": "evidence", "evidence_count_at_open": 2 })),
        " (until evidence, above 2)"
    );
    assert_eq!(
        note(serde_json::json!({
            "on": "checklist",
            "until": "evidence",
            "evidence_count_at_open": 1,
        })),
        " (on checklist, until evidence, above 1)"
    );
    // An ended wait says what ended it, in the row's own word; a wait for
    // the close of the item itself carries no such member and adds nothing.
    assert_eq!(
        note(serde_json::json!({
            "until": "evidence",
            "evidence_count_at_open": 2,
            "state": "item_closed",
            "ended_at": "2026-12-02T11:30:00Z",
            "ended_by": "item_closed_first",
        })),
        " (until evidence, above 2, ended by item_closed_first)"
    );
    assert_eq!(
        note(serde_json::json!({
            "on": "checklist",
            "state": "satisfied",
            "ended_at": "2026-12-02T11:30:00Z",
            "ended_by": "condition_met",
        })),
        " (on checklist, ended by condition_met)"
    );
    assert_eq!(
        note(serde_json::json!({
            "state": "satisfied",
            "ended_at": "2026-12-02T11:30:00Z",
        })),
        ""
    );
}

/// What rkat answers a wake whose session cannot be readied, by the cause.
///
/// A cause no later pass of this host mends is answered as a session this
/// host does not deliver the wake to, so the wait is told and the wake ends
/// at its age: another runtime owner serves the session (that owner's host
/// delivers the wake itself), the realm's store has no hosting claims, or
/// the session's record is one rkat does not resume (no session metadata, a
/// mob member's session, a record the store says it cannot read). A cause
/// that can pass is the deferral, and the wake is asked again: a session
/// the store does not hold yet, a store that does not answer the load, a
/// session that cannot be readied now, and a session whose build failed
/// after its record loaded (a durable run withheld from resume fails
/// there). Any other failure is answered as it is.
#[test]
fn rkat_answers_a_wake_for_a_session_it_cannot_ready_by_the_cause() {
    let session_id = SessionId::new();
    let said = |unready: CliScheduledSessionUnready| match unready.into_wake_answer(&session_id) {
        Ok(meerkat::surface::WakePromptDelivery::NeverDeliveredHere { .. }) => {
            "never delivered here"
        }
        Ok(_) => "another answer",
        Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. }) => "deferred",
        Err(meerkat::ScheduleDomainError::InvalidSchedule(_)) => "invalid schedule",
        Err(meerkat::ScheduleDomainError::Internal(_)) => "internal",
        Err(_) => "another error",
    };
    let of_the_load = |refusal: CliResumeLoadRefusal| {
        CliScheduledSessionUnready::from_load_refusal(refusal, &session_id)
    };
    assert_eq!(
        [
            said(CliScheduledSessionUnready::ServedElsewhere),
            said(CliScheduledSessionUnready::NoHostingClaims),
            said(of_the_load(CliResumeLoadRefusal::MissingMetadata)),
            said(of_the_load(CliResumeLoadRefusal::MobMember {
                member: "worker".to_string(),
                mob_id: "team".to_string(),
            })),
            said(of_the_load(CliResumeLoadRefusal::Load(
                meerkat::SessionStoreError::Corrupted(session_id.clone()),
            ))),
            said(of_the_load(CliResumeLoadRefusal::NotFound)),
            said(of_the_load(CliResumeLoadRefusal::Load(
                meerkat::SessionStoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "database is locked",
                )),
            ))),
            said(CliScheduledSessionUnready::NotNow {
                detail: "its hosting claim is unavailable".to_string(),
            }),
            said(CliScheduledSessionUnready::NotBuilt {
                detail: "its durable run is withheld from resume".to_string(),
            }),
            said(CliScheduledSessionUnready::Failed(
                meerkat::ScheduleDomainError::Internal("another failure".to_string()),
            )),
        ],
        [
            "never delivered here",
            "never delivered here",
            "never delivered here",
            "never delivered here",
            "never delivered here",
            "deferred",
            "deferred",
            "deferred",
            "deferred",
            "internal",
        ],
        "another runtime owner, a store without hosting claims, a record with no session \
         metadata, a mob member's session, a record the store cannot read, a session the \
         store does not hold, a store that does not answer the load, a session not ready \
         now, a build that failed after the record loaded, another failure"
    );
}

/// A stored session another runtime owner serves: another runtime on the
/// realm holds the session's hosting claim. rkat makes no second live copy
/// of it, and that owner's host delivers the wake itself. The standing holds
/// no typed fact against the session (its record loads), so the delivery is
/// asked, and it answers that this host does not deliver the wake: the wait
/// is told, the wake stays owed, the session gets no turn here, and the
/// wait's carrier is armed for seven days after the deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_for_a_stored_session_another_runtime_owner_serves_stays_owed_and_waits_for_its_age()
{
    let state_root = tempfile::tempdir().expect("tempdir");
    let scope = test_scope(state_root.path().to_path_buf(), "cli-wait-served-elsewhere");
    let session_id = a_session_an_earlier_process_stored(&scope).await;

    // Another runtime owner of the realm holds the session's hosting claim.
    let (_manifest, realm) = create_persistence_bundle(&scope)
        .await
        .expect("the realm's persistence opens");
    let _other_owners_claim = meerkat_runtime::SessionHostingAuthority::new(
        realm
            .runtime_adapter()
            .hosting_authority()
            .capability()
            .clone(),
        meerkat_runtime::HostingOwner::mint(),
    )
    .grant(&session_id)
    .expect("another runtime owner takes the session's hosting claim");
    drop(realm);

    let host = the_wait_host(&scope).await;
    assert_eq!(
        host.surface.wake_standing(&session_id).await,
        meerkat::surface::WakeSessionStanding::Present,
        "the standing holds no typed fact against a session whose record loads"
    );

    let wait = host
        .a_wait_of(&session_id, std::time::Duration::from_millis(300))
        .await;
    let row = host
        .row_once_the_waiter_wake_is(&wait, meerkat::WorkWaitWakeState::Owed)
        .await;
    assert_eq!(
        row.waiter_wake,
        meerkat::WorkWaitWakeState::Owed,
        "the timed-out wait owes its waiter a wake: {row:?}"
    );
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut owed = host.owed_carriers().await;
    while owed.iter().all(|(_, carrier)| carrier.is_none())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        owed = host.owed_carriers().await;
    }
    let [(_, Some(carrier))] = &owed[..] else {
        panic!("one wake is owed and its wait names an armed carrier: {owed:?}");
    };
    let due = host
        .surface
        .next_due(carrier)
        .await
        .expect("the carrier has an occurrence yet to fire");
    let age = due - wait.deadline_at;
    assert!(
        age >= chrono::Duration::days(7)
            && age < chrono::Duration::days(7) + chrono::Duration::minutes(1),
        "the carrier is armed for seven days after the deadline, not for now: due {due}, deadline {}",
        wait.deadline_at
    );
    let texts = host.surface.stored_user_texts(&session_id).await;
    assert_eq!(texts.len(), 1, "the stored session got no turn: {texts:?}");
    assert!(
        !host.surface.holds_live(&session_id).await,
        "nothing was made live for the wake"
    );
}
