//! Facade-built surfaces apply durable job deliveries by default.
//!
//! The hosted composition every product surface uses arms the bundle's
//! delivery owner, and its sink admits an `Event` delivery through the
//! runtime's waking path, so an idle session runs it.

#![cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use meerkat::surface::{
    SessionServiceDeliveryHost, SessionServiceDeliverySink,
    build_runtime_backed_service_with_default_reconfigure_host, default_persistent_executor,
};
use meerkat::{
    AgentFactory, Config, CreateSessionRequest, FactoryAgentBuilder, JobDeliveryApplication,
    JobDeliveryContent, JobDeliverySink, PersistentSessionService,
};
use meerkat_client::TestClient;
use meerkat_core::SessionBuildOptions;
use meerkat_runtime::terminal_status::InputTerminalReceiptWait;
use meerkat_runtime::{MeerkatMachine, RuntimeDeliveryOwnerAlreadyArmed, SessionServiceRuntimeExt};
use tokio::time::Duration;

async fn build_service(
    root: &std::path::Path,
) -> (
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
    Arc<MeerkatMachine>,
    meerkat::PersistenceBundle,
) {
    let (builder, persistence) = builder_and_persistence(root).await;
    let observer = persistence.clone();
    let (service, adapter) = build_runtime_backed_service_with_default_reconfigure_host(
        builder,
        4,
        persistence,
        root.join("config_state.json"),
    )
    .expect("compose the runtime-backed service");
    (service, adapter, observer)
}

/// As [`build_service`], with no delivery owner armed over the bundle: a row
/// that arms an owner of its own over the bundle's job store is then the
/// only one that applies that store's deliveries.
async fn build_service_without_a_delivery_owner(
    root: &std::path::Path,
) -> (
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
    Arc<MeerkatMachine>,
    meerkat::PersistenceBundle,
) {
    let (builder, persistence) = builder_and_persistence(root).await;
    let observer = persistence.clone();
    let (service, adapter) =
        meerkat::surface::build_runtime_backed_service(builder, 4, persistence)
            .expect("compose the runtime-backed service");
    (Arc::new(service), adapter, observer)
}

async fn builder_and_persistence(
    root: &std::path::Path,
) -> (FactoryAgentBuilder, meerkat::PersistenceBundle) {
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        root,
        "delivery-realm",
        Some(meerkat_store::RealmBackend::Sqlite),
        Some(meerkat_store::RealmOrigin::Explicit),
    )
    .await
    .expect("open realm persistence");
    let factory = AgentFactory::new(root.join("sessions"));
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_llm_client = Some(Arc::new(TestClient::for_provider(
        meerkat_core::Provider::OpenAI,
    )));
    (builder, persistence)
}

fn create_request() -> CreateSessionRequest {
    CreateSessionRequest {
        injected_context: Vec::new(),
        model: "gpt-5.4".to_string(),
        prompt: meerkat_core::ContentInput::Text(String::new()),
        system_prompt: meerkat::SystemPromptOverride::Set("delivery contract".to_string()),
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
        build: Some(SessionBuildOptions::default()),
        labels: None,
    }
}

#[tokio::test]
async fn the_hosted_composition_arms_the_bundle_delivery_owner() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_service, _adapter, observer) = build_service(temp.path()).await;
    assert_eq!(
        observer
            .runtime_delivery_inbox()
            .claim_delivery_ownership()
            .err(),
        Some(RuntimeDeliveryOwnerAlreadyArmed),
        "the composition already owns the bundle's delivery inbox"
    );
    assert!(
        observer
            .runtime_delivery_owner()
            .arm(Arc::new(NoHost))
            .is_err(),
        "a second owner over the same bundle is refused"
    );
}

struct NoHost;

#[async_trait::async_trait]
impl meerkat::RuntimeDeliveryHost for NoHost {
    async fn delivery_route(
        &self,
        _session_id: &meerkat::SessionId,
    ) -> Option<meerkat::DeliveryRoute> {
        None
    }

    async fn claim_cold_delivery(
        &self,
        _session_id: &meerkat::SessionId,
    ) -> Option<Result<meerkat_runtime::HostingClaim, meerkat_runtime::HostingRefused>> {
        None
    }
}

#[tokio::test]
async fn an_event_delivery_wakes_an_idle_facade_session() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (service, adapter, _observer) = build_service(temp.path()).await;
    let session = meerkat::Session::new();
    let session_id = session.id().clone();
    let service_for_executor = Arc::clone(&service);
    let adapter_for_executor = Arc::clone(&adapter);
    Box::pin(meerkat::surface::materialize_session(
        &service,
        &adapter,
        session,
        create_request(),
        move |session_id| {
            default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
        },
    ))
    .await
    .expect("materialize an idle session");

    let job_id = meerkat::JobId::new("job-facade-event").expect("job id");
    let subscription = meerkat::JobSubscription::new(
        meerkat::JobSubscriptionId::new("watcher").expect("subscription id"),
        session_id.clone(),
        meerkat::JobDeliveryKind::Event {
            handling_mode: meerkat_core::types::HandlingMode::Queue,
        },
    );
    let sink = SessionServiceDeliverySink::new(Arc::clone(&service), Arc::clone(&adapter));
    sink.apply(JobDeliveryApplication::Event {
        job_id: job_id.clone(),
        delivery_sequence: 1,
        subscription,
        interaction_lineage_id: meerkat::InteractionLineageId::new(),
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        content: JobDeliveryContent::Terminal(meerkat::JobTerminalResult::Succeeded {
            result_ref: None,
        }),
    })
    .await
    .expect("event delivery applies");

    let admitted = adapter
        .input_state_by_idempotency_key(&session_id, &format!("job:{job_id}:1:watcher"))
        .await
        .expect("idempotency lookup")
        .expect("the event input is admitted under its delivery key");
    let wait = tokio::time::timeout(
        Duration::from_secs(20),
        adapter.wait_input_terminal_receipt(&session_id, &admitted.state.input_id),
    )
    .await
    .expect("the woken session runs the event input to a terminal")
    .expect("terminal receipt wait");
    assert!(
        matches!(wait, Some(InputTerminalReceiptWait::Resolved(_))),
        "the event input reached its terminal receipt: {wait:?}"
    );
}

/// The realm of the job rows below.
const DELIVERY_REALM: &str = "delivery-realm";

/// A session that awaited a detached job and has no registration: the job,
/// claimed, still running and subscribed to by the session as a `Record`;
/// the operations registry the session's last registration held, with the
/// wait; and that registry's snapshot, stored as the session's operations
/// row.
struct AwaitedWithoutARegistration {
    session_id: meerkat::SessionId,
    job_store: Arc<dyn meerkat::DetachedJobStore>,
    jobs: meerkat::DetachedJobService,
    job_id: meerkat::JobId,
    claim: meerkat::AttemptClaimReceipt,
    reference: meerkat::JobReference,
    /// The registry of the session's last registration.
    left: Arc<meerkat_runtime::RuntimeOpsLifecycleRegistry>,
    /// The wait on the job.
    wait: meerkat_core::OperationId,
}

impl AwaitedWithoutARegistration {
    /// A session of its own, whose job is in a job store of the row's own.
    async fn stored_in(store: &dyn meerkat_runtime::RuntimeStore) -> Self {
        Self::stored_for(
            store,
            meerkat::SessionId::new(),
            Arc::new(meerkat::MemoryDetachedJobStore::new()),
        )
        .await
    }

    /// The session `session_id`, whose job is in `job_store`.
    async fn stored_for(
        store: &dyn meerkat_runtime::RuntimeStore,
        session_id: meerkat::SessionId,
        job_store: Arc<dyn meerkat::DetachedJobStore>,
    ) -> Self {
        let jobs = meerkat::DetachedJobService::new(job_store.clone());
        let receipt = jobs
            .submit(meerkat::JobSpec::new(
                DELIVERY_REALM,
                session_id.clone(),
                meerkat::ExecutionIntentId::new(),
                meerkat::InteractionLineageId::new(),
                meerkat::ToolIdentity::new("scan", "v1").expect("tool"),
                meerkat::RunnerIdentity::new("runner.scan", "v1").expect("runner"),
                meerkat::RestartClass::Adoptable,
                meerkat::CanonicalArgumentsHash::new("sha256:scan").expect("hash"),
                meerkat::JobSubmissionKey::new("awaited-without-a-registration").expect("key"),
            ))
            .await
            .expect("submit");
        jobs.subscribe(&receipt.job_id, Self::subscription(&session_id))
            .await
            .expect("the session subscribes to the job");
        let claim = jobs
            .claim_attempt(
                &receipt.job_id,
                meerkat::AttemptClaim::new(
                    meerkat::WorkerId::new("worker-awaited").expect("worker"),
                    1,
                    1_000,
                    meerkat::RunnerHandleRef::new("runner:awaited").expect("handle"),
                ),
            )
            .await
            .expect("claim");
        let reference =
            meerkat::JobReference::new(DELIVERY_REALM, receipt.job_id.clone()).expect("reference");

        let left = Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let waiting = meerkat::JobAwaitCoordinator::new(DELIVERY_REALM, jobs.clone(), left.clone())
            .await_job(&session_id, &reference)
            .await
            .expect("the session awaits the job");
        let snapshot = left
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .expect("the registry is captured");
        store
            .persist_ops_lifecycle(
                &meerkat_runtime::LogicalRuntimeId::for_session(&session_id),
                &snapshot,
            )
            .await
            .expect("the operations row is stored");

        Self {
            session_id,
            job_store,
            jobs,
            job_id: receipt.job_id,
            claim,
            reference,
            left,
            wait: waiting.operation_id,
        }
    }

    /// The session's subscription to the job: a `Record`.
    fn subscription(session_id: &meerkat::SessionId) -> meerkat::JobSubscription {
        meerkat::JobSubscription::new(
            meerkat::JobSubscriptionId::new("origin-record").expect("subscription id"),
            session_id.clone(),
            meerkat::JobDeliveryKind::Record,
        )
    }

    /// The job succeeds. Answers its end.
    async fn the_job_succeeds(&self) -> meerkat::JobTerminalResult {
        self.jobs
            .complete_attempt(
                &self.job_id,
                meerkat::AttemptWriteAuthority::from(&self.claim),
                2,
                None,
            )
            .await
            .expect("the job succeeds")
            .terminal_result
            .expect("terminal result")
    }

    /// What a registration that starts from the session's stored operations
    /// row holds for the wait.
    async fn stored_wait(
        &self,
        store: &dyn meerkat_runtime::RuntimeStore,
    ) -> Option<meerkat_core::ops_lifecycle::OperationStatus> {
        use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;

        let stored = store
            .load_ops_lifecycle(&meerkat_runtime::LogicalRuntimeId::for_session(
                &self.session_id,
            ))
            .await
            .expect("the operations row is read")
            .expect("the session has an operations row");
        meerkat_runtime::RuntimeOpsLifecycleRegistry::from_recovered(stored)
            .expect("the stored operations row recovers")
            .snapshot(&self.wait)
            .expect("snapshot")
            .map(|wait| wait.status)
    }

    /// The wait as a registration that starts from the session's stored
    /// operations row holds it, once that row holds the wait as ended. A
    /// registration stores its operations after the wait's end was told, so
    /// this waits for the row, with a bound.
    async fn stored_wait_once_ended(
        &self,
        store: &dyn meerkat_runtime::RuntimeStore,
    ) -> meerkat_core::ops_lifecycle::OperationLifecycleSnapshot {
        use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;

        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&self.session_id);
        let mut last = None;
        let ended = tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                let stored = store
                    .load_ops_lifecycle(&runtime_id)
                    .await
                    .expect("the operations row is read")
                    .expect("the session has an operations row");
                let held = meerkat_runtime::RuntimeOpsLifecycleRegistry::from_recovered(stored)
                    .expect("the stored operations row recovers")
                    .snapshot(&self.wait)
                    .expect("snapshot");
                if held.as_ref().is_some_and(|held| held.terminal) {
                    return held;
                }
                last = held.map(|held| held.status);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        match ended {
            Ok(Some(held)) => held,
            _ => panic!(
                "a minute after the session's build its stored operations row holds the wait \
                 as {last:?}"
            ),
        }
    }

    /// The job's end as the job store holds it.
    async fn job_end(&self) -> Option<meerkat::JobTerminalResult> {
        self.jobs
            .get_authorized_for_session(&self.reference, &self.session_id)
            .await
            .expect("the job is read")
            .terminal_result
    }
}

/// What a delivery does for a session that has no registration.
///
/// A session awaited a detached job, and the operations row its last
/// registration stored holds that wait, still running. The job ends. The
/// session has no registration, so the host routes the delivery to its base
/// sink alone and no operations registry is asked. A `Record` delivery, the
/// subscription kind this row uses, is acknowledged there with nothing
/// applied. Afterwards the job store holds the job's end, and the stored
/// operations row still holds the wait as running, as does a registry
/// recovered from it. No delivery tells that end a second time: the session's
/// next build asks the wait's job and ends it, as the delivery owner's row
/// below goes on to show.
#[tokio::test]
async fn a_record_delivery_for_a_session_without_a_registration_leaves_its_stored_wait_running() {
    use meerkat_core::ops_lifecycle::OperationStatus;

    let temp = tempfile::tempdir().expect("tempdir");
    let (service, adapter, observer) = build_service(temp.path()).await;
    let store = observer.runtime_store();
    let awaited = AwaitedWithoutARegistration::stored_in(store.as_ref()).await;
    let terminal = awaited.the_job_succeeds().await;

    // The delivery, as the host routes it for a session with no registration.
    assert!(!adapter.contains_session(&awaited.session_id).await);
    let host = SessionServiceDeliveryHost::new(
        &service,
        &adapter,
        awaited.jobs.clone(),
        Some(DELIVERY_REALM.to_string()),
    );
    let route = meerkat::RuntimeDeliveryHost::delivery_route(&host, &awaited.session_id).await;
    let Some(meerkat::DeliveryRoute::Unserved(sink)) = route else {
        panic!("a session this process does not hold is routed as unserved");
    };
    let answered = sink
        .apply(JobDeliveryApplication::Record {
            job_id: awaited.job_id.clone(),
            delivery_sequence: 1,
            subscription: AwaitedWithoutARegistration::subscription(&awaited.session_id),
            content: JobDeliveryContent::Terminal(terminal.clone()),
        })
        .await;

    assert_eq!(
        (
            answered,
            awaited.stored_wait(store.as_ref()).await,
            awaited.job_end().await
        ),
        (Ok(()), Some(OperationStatus::Running), Some(terminal)),
        "the delivery is acknowledged, the stored wait still runs, and the job store holds the \
         job's end"
    );
}

/// A delivery host for one session whose delivery was routed while a
/// registration stood that has since been removed: the first route it hands
/// out is the one built then, and every later one is the stock host's for
/// the session as it is at that moment, applied as a served session's.
struct RoutedBeforeTheRemoval {
    routed: std::sync::Mutex<Option<Arc<dyn JobDeliverySink>>>,
    stock: SessionServiceDeliveryHost<PersistentSessionService<FactoryAgentBuilder>>,
}

#[async_trait::async_trait]
impl meerkat::RuntimeDeliveryHost for RoutedBeforeTheRemoval {
    async fn delivery_route(
        &self,
        session_id: &meerkat::SessionId,
    ) -> Option<meerkat::DeliveryRoute> {
        let routed = self.routed.lock().expect("route lock").take();
        match routed {
            Some(sink) => Some(meerkat::DeliveryRoute::ServedHere(sink)),
            None => {
                match meerkat::RuntimeDeliveryHost::delivery_route(&self.stock, session_id).await? {
                    meerkat::DeliveryRoute::ServedHere(sink)
                    | meerkat::DeliveryRoute::Unserved(sink) => {
                        Some(meerkat::DeliveryRoute::ServedHere(sink))
                    }
                    other => Some(other),
                }
            }
        }
    }

    async fn claim_cold_delivery(
        &self,
        session_id: &meerkat::SessionId,
    ) -> Option<Result<meerkat_runtime::HostingClaim, meerkat_runtime::HostingRefused>> {
        Some(meerkat_runtime::grant_session_hosting(
            &meerkat_runtime::HostingCapability::ProcessLocal,
            &meerkat_runtime::HostingOwner::mint(),
            session_id,
        ))
    }
}

/// The delivery owner's first pass that reaches `reached`.
async fn pass_where(
    passes: &mut tokio::sync::watch::Receiver<meerkat::RuntimeDeliveryPass>,
    what: &str,
    reached: impl FnMut(&meerkat::RuntimeDeliveryPass) -> bool,
) -> meerkat::RuntimeDeliveryPass {
    tokio::time::timeout(Duration::from_secs(20), passes.wait_for(reached))
        .await
        .unwrap_or_else(|_| panic!("the delivery owner never reached {what}"))
        .expect("owner pass channel open")
        .clone()
}

/// How long a delivery left pending by a sealed registration stays pending,
/// at the delivery owner, and what ends the wait when the delivery was
/// acknowledged for a session without a registration.
///
/// A delivery is routed while a registration stands. The registration is
/// removed without an unregister before the delivery is applied: the sink
/// meets its sealed registry, the session shows no other, and the delivery
/// is left pending. The owner's pass reports the session blocked and applies
/// nothing. The owner keeps no route. At its next wake it routes the
/// delivery again, the session still has no registration, and the stock host
/// hands out its base sink alone: the `Record` delivery is acknowledged with
/// nothing applied, and the stored operations row still holds the wait as
/// running. So a registration that comes before that wake is told the job's
/// end, and one that comes after it recovers a wait that no delivery ends.
///
/// The session is then built through the hosted composition. Its
/// registration recovers the wait as running, and the build asks the wait's
/// job in the composition's job store and tells the wait the job's end. The
/// row reads that end in the session's stored operations row, which is what
/// every later registration of the session recovers.
///
/// The composition arms no delivery owner of its own here, so that the row's
/// owner is the only one over the bundle's job store.
#[tokio::test]
async fn a_delivery_a_sealed_registration_left_pending_is_acknowledged_at_the_owners_next_wake() {
    use meerkat_core::ops_lifecycle::{OperationStatus, OperationTerminalOutcome};

    let temp = tempfile::tempdir().expect("tempdir");
    let (service, adapter, observer) = build_service_without_a_delivery_owner(temp.path()).await;
    let store = observer.runtime_store();
    let session = meerkat::Session::new();
    let awaited = AwaitedWithoutARegistration::stored_for(
        store.as_ref(),
        session.id().clone(),
        observer.job_store(),
    )
    .await;
    let terminal = awaited.the_job_succeeds().await;

    // The route as it was built while the registration stood, whose registry
    // the removal has sealed since.
    awaited
        .left
        .seal_owner_for_reload_required_discard_for_test()
        .expect("seal the registry");
    let runtime: Arc<MeerkatMachine> = Arc::clone(&adapter);
    let routed: Arc<dyn JobDeliverySink> =
        Arc::new(meerkat::JobAwaitDeliverySink::with_registration_now(
            meerkat::JobAwaitCoordinator::new(
                DELIVERY_REALM,
                awaited.jobs.clone(),
                awaited.left.clone(),
            ),
            runtime,
            Arc::new(SessionServiceDeliverySink::new(
                Arc::clone(&service),
                Arc::clone(&adapter),
            )),
        ));
    let host = Arc::new(RoutedBeforeTheRemoval {
        routed: std::sync::Mutex::new(Some(routed)),
        stock: SessionServiceDeliveryHost::new(
            &service,
            &adapter,
            awaited.jobs.clone(),
            Some(DELIVERY_REALM.to_string()),
        ),
    });

    // An owner of the row's own over the job's store, woken only by the row.
    let (wakes, attachment_commits) = tokio::sync::watch::channel(0_u64);
    let handle = meerkat::RuntimeDeliveryOwner::new(
        awaited.job_store.clone(),
        meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        )),
    )
    .with_attachment_commits(attachment_commits)
    .arm(host)
    .expect("arm the row's delivery owner");
    let mut passes = handle.subscribe_passes();

    let pending = pass_where(&mut passes, "its first pass", |pass| pass.generation >= 1).await;
    assert_eq!(
        (
            pending.projected,
            pending.applied,
            pending.blocked_sessions.clone()
        ),
        (1, 0, vec![awaited.session_id.clone()]),
        "the delivery that met the sealed registry is left pending: {pending:?}"
    );
    assert!(!adapter.contains_session(&awaited.session_id).await);

    wakes.send_modify(|generation| *generation += 1);
    let after = pass_where(&mut passes, "the pass of its next wake", |pass| {
        pass.generation >= 2
    })
    .await;

    assert_eq!(
        (
            after.applied,
            after.blocked_sessions.clone(),
            awaited.stored_wait(store.as_ref()).await,
            awaited.job_end().await
        ),
        (
            1,
            Vec::new(),
            Some(OperationStatus::Running),
            Some(terminal.clone())
        ),
        "at the next wake the delivery is acknowledged for a session without a registration, \
         the stored wait still runs, and the job store holds the job's end: {after:?}"
    );

    // The session is built: registered, which recovers the wait as running,
    // and built session-owned by the composition's builder.
    let service_for_executor = Arc::clone(&service);
    let adapter_for_executor = Arc::clone(&adapter);
    Box::pin(meerkat::surface::materialize_session(
        &service,
        &adapter,
        session,
        create_request(),
        move |session_id| {
            default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
        },
    ))
    .await
    .expect("the session is built");

    // The stored row is read, and no registry of the session's registration:
    // the row holds the end once the registration has stored its operations,
    // and holds it from then on, whatever becomes of that registration.
    let built = awaited.stored_wait_once_ended(store.as_ref()).await;
    let encoded = serde_json::to_string(&terminal).expect("the job's end encodes");
    assert!(
        built.status == OperationStatus::Completed
            && matches!(
                &built.terminal_outcome,
                Some(OperationTerminalOutcome::Completed(result))
                    if !result.is_error && result.content == encoded
            ),
        "the session's build left the recovered wait as {:?} in the stored operations row, \
         while its job ended as {terminal:?}",
        (built.status, &built.terminal_outcome)
    );
}

// This service injects an already-decided typed control result. The test below
// exercises the actual Notification sink, not native review adjudication or
// authenticated context-control admission.
struct ReviewControlService {
    refusal: Option<meerkat_core::approval::review::OperationReviewRefusal>,
    calls: std::sync::Mutex<Vec<(meerkat::SessionId, meerkat_core::AppendSystemContextRequest)>>,
}

#[async_trait::async_trait]
impl meerkat_core::SessionService for ReviewControlService {
    async fn create_session(
        &self,
        _req: CreateSessionRequest,
    ) -> Result<meerkat_core::RunResult, meerkat_core::SessionError> {
        panic!("Notification must not create a session")
    }

    async fn start_turn(
        &self,
        _id: &meerkat::SessionId,
        _req: meerkat_core::StartTurnRequest,
    ) -> Result<meerkat_core::RunResult, meerkat_core::SessionError> {
        panic!("Notification must not start a turn")
    }

    async fn interrupt(&self, _id: &meerkat::SessionId) -> Result<(), meerkat_core::SessionError> {
        panic!("Notification must not interrupt a turn")
    }

    async fn read(
        &self,
        _id: &meerkat::SessionId,
    ) -> Result<meerkat_core::SessionView, meerkat_core::SessionError> {
        panic!("Notification must use the control owner")
    }

    async fn list(
        &self,
        _query: meerkat_core::SessionQuery,
    ) -> Result<Vec<meerkat_core::SessionSummary>, meerkat_core::SessionError> {
        panic!("Notification must not search for another recipient")
    }

    async fn archive(&self, _id: &meerkat::SessionId) -> Result<(), meerkat_core::SessionError> {
        panic!("Notification must not archive a recipient")
    }
}

#[async_trait::async_trait]
impl meerkat_core::SessionServiceControlExt for ReviewControlService {
    async fn append_system_context(
        &self,
        id: &meerkat::SessionId,
        request: meerkat_core::AppendSystemContextRequest,
    ) -> Result<meerkat_core::AppendSystemContextResult, meerkat_core::SessionControlError> {
        self.calls
            .lock()
            .expect("control calls")
            .push((id.clone(), request));
        if let Some(refusal) = self.refusal {
            return Err(meerkat_core::SessionControlError::Review(refusal));
        }
        Ok(meerkat_core::AppendSystemContextResult {
            status: meerkat_core::AppendSystemContextStatus::Applied,
        })
    }
}

#[tokio::test]
async fn notification_sink_preserves_exact_review_refusal_and_permitted_control() {
    use meerkat_core::approval::review::{
        OperationReviewRefusal, ReviewUnavailableKind, ReviewUnsatisfiedKind,
    };

    let runtime = Arc::new(MeerkatMachine::ephemeral());
    for refusal in [
        None,
        Some(OperationReviewRefusal::Unavailable {
            kind: ReviewUnavailableKind::UnsupportedEntry,
        }),
        Some(OperationReviewRefusal::Unsatisfied {
            kind: ReviewUnsatisfiedKind::HumanConsentRequired,
        }),
    ] {
        let service = Arc::new(ReviewControlService {
            refusal,
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let sink = SessionServiceDeliverySink::new(service.clone(), runtime.clone());
        let session_id = meerkat::SessionId::new();
        let job_id = meerkat::JobId::new("job-review-notification").expect("job id");
        let subscription = meerkat::JobSubscription::new(
            meerkat::JobSubscriptionId::new("watcher").expect("subscription id"),
            session_id.clone(),
            meerkat::JobDeliveryKind::Notification,
        );
        let content = JobDeliveryContent::Terminal(meerkat::JobTerminalResult::Succeeded {
            result_ref: None,
        });
        let expected_request =
            meerkat::job_delivery_notification_request(&job_id, 1, &subscription, &content);
        let result = sink
            .apply(JobDeliveryApplication::Notification {
                job_id,
                delivery_sequence: 1,
                subscription,
                content,
            })
            .await;
        assert_eq!(
            result,
            refusal.map_or(Ok(()), |error| {
                Err(meerkat::JobDeliveryApplyError::Review(error))
            })
        );
        let calls = service.calls.lock().expect("control calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, session_id);
        assert_eq!(
            serde_json::to_value(&calls[0].1).expect("actual request"),
            serde_json::to_value(&expected_request).expect("expected request"),
            "the exact recipient and Notification request reach the control owner"
        );
    }
}

/// The incarnation of the mob `team` the member rows below are bound to.
fn team_incarnation() -> meerkat_core::service::MobIncarnationId {
    "6a1d3c58-2f0e-4b7a-9c41-8e5d2b0f7a13"
        .parse()
        .expect("canonical mob incarnation id")
}

/// A mob member resolver double, as a host's mob runtime binds one: every
/// member address is served by `session`, and the member's mob refuses
/// external work for it, as a mob refuses it for a member that became an
/// identity entry.
struct RefusesExternalWork {
    session: meerkat::SessionId,
}

#[async_trait::async_trait]
impl meerkat::ContinuationAddressResolver for RefusesExternalWork {
    async fn current_address(
        &self,
        owner: &meerkat::ContinuationOwner,
    ) -> Result<Option<meerkat_runtime::LogicalRuntimeId>, String> {
        let meerkat::ContinuationOwner::Member { mob_id, identity } = owner else {
            return Err("a member resolver".into());
        };
        meerkat::member_delivery_address(mob_id, team_incarnation(), identity, 1)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    async fn resolve_address(
        &self,
        address: &meerkat_runtime::LogicalRuntimeId,
    ) -> Result<meerkat::AddressResolution, String> {
        Ok(
            match address
                .member_address()
                .map_err(|error| error.to_string())?
            {
                Some(_) => meerkat::AddressResolution::Session(self.session.clone()),
                None => meerkat::default_address_resolution(address),
            },
        )
    }

    async fn external_work_refusal(
        &self,
        _address: &meerkat_runtime::LogicalRuntimeId,
    ) -> Result<Option<meerkat_runtime::RuntimeDeliveryRefusalReason>, String> {
        Ok(Some(
            meerkat_runtime::RuntimeDeliveryRefusalReason::AuthorityDenied,
        ))
    }
}

/// A job owner that owns no job.
struct NoRetainedJobs;

#[async_trait::async_trait]
impl meerkat::RetainedJobSource for NoRetainedJobs {
    async fn retained_job(
        &self,
        _producer: &meerkat::ContinuationProducer,
        _job_id: &str,
    ) -> meerkat::RetainedJobLookup {
        meerkat::RetainedJobLookup::Absent
    }
}

/// External work a caller committed to a mob member (a keyed member send
/// through a surface's external door) is asked again at its delivery by the
/// hosted composition's delivery host, which forwards the question to the
/// continuation services the host's mob runtime binds. A refusal settles the
/// row refused for good, and nothing is admitted into the member's session.
#[tokio::test]
async fn external_work_a_member_resolver_refuses_settles_refused_through_the_hosted_composition() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (service, adapter, observer) = build_service(temp.path()).await;
    let session = meerkat::Session::new();
    let session_id = session.id().clone();
    let service_for_executor = Arc::clone(&service);
    let adapter_for_executor = Arc::clone(&adapter);
    Box::pin(meerkat::surface::materialize_session(
        &service,
        &adapter,
        session,
        create_request(),
        move |session_id| {
            default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
        },
    ))
    .await
    .expect("materialize the member's idle session");

    let resolver = Arc::new(RefusesExternalWork {
        session: session_id.clone(),
    });
    let _binding = observer
        .continuation_bindings()
        .bind(resolver.clone(), Arc::new(NoRetainedJobs))
        .expect("the host binds its continuation services");
    let continuations = meerkat::ContinuationOwnerService::new(
        observer.runtime_delivery_inbox(),
        resolver,
        Arc::clone(&adapter),
    );
    let owner = meerkat::ContinuationOwner::Member {
        mob_id: "team".into(),
        identity: "worker".into(),
    };
    let key = meerkat::ContinuationKey::new("external-1").expect("key");
    let receipt = continuations
        .submit_external_work_for_member_incarnation(
            &owner,
            team_incarnation(),
            meerkat::ContinuationDelivery {
                key: key.clone(),
                result: meerkat::ContinuationResultRef {
                    producer: meerkat::ContinuationProducer::Host {
                        namespace: "tasks".into(),
                    },
                    producer_id: "op-1".into(),
                    result_digest: "sha256:result".into(),
                    summary: None,
                },
                body: "external work".into(),
                handling: meerkat::ContinuationHandling::Queue,
            },
            1,
        )
        .await
        .expect("the external work commits");

    let settled = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            let status = continuations
                .continuation_status(&owner, &key)
                .await
                .expect("status");
            if !matches!(status, meerkat::ContinuationStatus::Pending { .. }) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the row settles");
    assert!(
        matches!(
            &settled,
            meerkat::ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::AuthorityDenied,
                ..
            }
        ),
        "the delivery host asks the bound resolver, and its refusal settles the row: {settled:?}"
    );
    assert!(
        adapter
            .input_state_by_idempotency_key(&session_id, &receipt.delivery_id)
            .await
            .expect("idempotency lookup")
            .is_none(),
        "nothing was admitted into the member's session"
    );
}

/// A mob member resolver double, as a host's mob runtime binds one: every
/// member address is served by `session`.
struct ServesMember {
    session: meerkat::SessionId,
}

#[async_trait::async_trait]
impl meerkat::ContinuationAddressResolver for ServesMember {
    async fn current_address(
        &self,
        owner: &meerkat::ContinuationOwner,
    ) -> Result<Option<meerkat_runtime::LogicalRuntimeId>, String> {
        let meerkat::ContinuationOwner::Member { mob_id, identity } = owner else {
            return Err("a member resolver".into());
        };
        meerkat::member_delivery_address(mob_id, team_incarnation(), identity, 1)
            .map(Some)
            .map_err(|error| error.to_string())
    }

    async fn resolve_address(
        &self,
        address: &meerkat_runtime::LogicalRuntimeId,
    ) -> Result<meerkat::AddressResolution, String> {
        Ok(
            match address
                .member_address()
                .map_err(|error| error.to_string())?
            {
                Some(_) => meerkat::AddressResolution::Session(self.session.clone()),
                None => meerkat::default_address_resolution(address),
            },
        )
    }
}

fn member_send(key: &meerkat::ContinuationKey, text: &str) -> meerkat::ContinuationDelivery {
    meerkat::ContinuationDelivery {
        key: key.clone(),
        result: meerkat::ContinuationResultRef {
            producer: meerkat::ContinuationProducer::Host {
                namespace: "member-send".into(),
            },
            producer_id: key.as_str().to_string(),
            result_digest: format!("sha256:{text}"),
            summary: None,
        },
        body: text.into(),
        handling: meerkat::ContinuationHandling::Queue,
    }
}

/// An urgent operator notice the member's host commits for its member (the
/// host's keyed send with the operator's mark) is delivered through the
/// hosted composition as a notice: the member's session admits it through
/// the runtime's notice entry, its turn is told of it, and its stored row
/// reads told. The host's plain keyed send beside it is ordinary work. The
/// mark is part of what the key is bound to: the same key and delivery
/// without the mark, or with it over a plain first commit, is a conflict,
/// and a replay answers the first receipt. A notice that steers is refused
/// and nothing is committed.
#[tokio::test]
async fn an_operator_notice_committed_for_a_member_is_delivered_as_a_notice_through_the_hosted_composition()
 {
    let temp = tempfile::tempdir().expect("tempdir");
    let (service, adapter, observer) = build_service(temp.path()).await;
    let session = meerkat::Session::new();
    let session_id = session.id().clone();
    let service_for_executor = Arc::clone(&service);
    let adapter_for_executor = Arc::clone(&adapter);
    Box::pin(meerkat::surface::materialize_session(
        &service,
        &adapter,
        session,
        create_request(),
        move |session_id| {
            default_persistent_executor(service_for_executor, adapter_for_executor, session_id)
        },
    ))
    .await
    .expect("materialize the member's idle session");

    let resolver = Arc::new(ServesMember {
        session: session_id.clone(),
    });
    let _binding = observer
        .continuation_bindings()
        .bind(resolver.clone(), Arc::new(NoRetainedJobs))
        .expect("the host binds its continuation services");
    let continuations = meerkat::ContinuationOwnerService::new(
        observer.runtime_delivery_inbox(),
        resolver,
        Arc::clone(&adapter),
    );
    let owner = meerkat::ContinuationOwner::Member {
        mob_id: "team".into(),
        identity: "worker".into(),
    };
    let urgent = meerkat_runtime::OperatorNoticeMark::Urgent;

    let notice_key = meerkat::ContinuationKey::new("notice-1").expect("key");
    let notice = continuations
        .submit_operator_notice_for_member_incarnation(
            &owner,
            team_incarnation(),
            member_send(&notice_key, "stop the rollout"),
            urgent,
            1,
        )
        .await
        .expect("the notice commits");
    let plain_key = meerkat::ContinuationKey::new("plain-1").expect("key");
    let plain = continuations
        .submit_for_member_incarnation(
            &owner,
            team_incarnation(),
            member_send(&plain_key, "ordinary work"),
            2,
        )
        .await
        .expect("the plain send commits");

    let admitted_input = |key: meerkat::ContinuationKey| {
        let continuations = &continuations;
        let owner = &owner;
        async move {
            tokio::time::timeout(Duration::from_mins(1), async {
                loop {
                    match continuations
                        .continuation_status(owner, &key)
                        .await
                        .expect("status")
                    {
                        meerkat::ContinuationStatus::Applied { input, .. } => return input,
                        meerkat::ContinuationStatus::Pending { .. } => {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                        other => panic!("the send is delivered, got {other:?}"),
                    }
                }
            })
            .await
            .expect("the send is delivered")
        }
    };
    let notice_input = admitted_input(notice_key.clone()).await;
    let plain_input = admitted_input(plain_key.clone()).await;
    for input in [&notice_input, &plain_input] {
        let wait = tokio::time::timeout(
            Duration::from_secs(20),
            adapter.wait_input_terminal_receipt(&session_id, input),
        )
        .await
        .expect("the member's session runs the input to a terminal")
        .expect("terminal receipt wait");
        assert!(
            matches!(wait, Some(InputTerminalReceiptWait::Resolved(_))),
            "the input reached its terminal receipt: {wait:?}"
        );
    }

    let stored_notice = adapter
        .input_state(&session_id, &notice_input)
        .await
        .expect("input state read")
        .expect("the notice's row");
    assert!(
        stored_notice
            .state
            .operator_notice
            .is_some_and(|notice| notice.told_at.is_some()),
        "the member's admitted input is a notice its turn told the member of: {:?}",
        stored_notice.state.operator_notice
    );
    let stored_plain = adapter
        .input_state(&session_id, &plain_input)
        .await
        .expect("input state read")
        .expect("the plain send's row");
    assert_eq!(
        stored_plain.state.operator_notice, None,
        "the host's plain keyed send is ordinary work"
    );

    let replay = continuations
        .submit_operator_notice_for_member_incarnation(
            &owner,
            team_incarnation(),
            member_send(&notice_key, "stop the rollout"),
            urgent,
            3,
        )
        .await
        .expect("a replay of the notice answers the first receipt");
    assert_eq!(replay, notice);
    let without_the_mark = continuations
        .submit_for_member_incarnation(
            &owner,
            team_incarnation(),
            member_send(&notice_key, "stop the rollout"),
            4,
        )
        .await;
    assert!(
        matches!(
            &without_the_mark,
            Err(meerkat::ContinuationSubmitError::Conflict { existing }) if **existing == notice
        ),
        "the notice's key and delivery without the mark is a conflict: {without_the_mark:?}"
    );
    let with_the_mark = continuations
        .submit_operator_notice_for_member_incarnation(
            &owner,
            team_incarnation(),
            member_send(&plain_key, "ordinary work"),
            urgent,
            5,
        )
        .await;
    assert!(
        matches!(
            &with_the_mark,
            Err(meerkat::ContinuationSubmitError::Conflict { existing }) if **existing == plain
        ),
        "a plain send's key and delivery with the mark is a conflict: {with_the_mark:?}"
    );

    let steer_key = meerkat::ContinuationKey::new("notice-steer").expect("key");
    let mut steering = member_send(&steer_key, "urgent and now");
    steering.handling = meerkat::ContinuationHandling::Steer;
    let steered = continuations
        .submit_operator_notice_for_member_incarnation(
            &owner,
            team_incarnation(),
            steering,
            urgent,
            6,
        )
        .await;
    assert!(
        matches!(&steered, Err(meerkat::ContinuationSubmitError::Invalid(_))),
        "a notice that steers is refused: {steered:?}"
    );
    assert_eq!(
        continuations
            .continuation_status(&owner, &steer_key)
            .await
            .expect("status"),
        meerkat::ContinuationStatus::NotCommitted,
        "nothing is committed for the refused notice"
    );
}
