#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use meerkat::{
    AgentFactory, AttentionListRequest, Config, CreateWorkItemRequest, WorkAttentionBinding,
    WorkEdge, WorkGraphError, WorkGraphEvent, WorkGraphEventFilter, WorkGraphFact,
    WorkGraphService, WorkGraphStore, WorkGraphStoreKind, WorkItem, WorkItemFilter, WorkItemId,
    WorkNamespace, build_ephemeral_service,
};
use meerkat_client::TestClient;
use meerkat_meta::access::{
    ACTION_WORKGRAPH_VIEW, AccessControlConfig, AccessController, AccessRule,
};
use meerkat_meta::http_sse::{WORKGRAPH_FACTS_STREAM_PATH, workgraph_facts_sse_router};
use meerkat_meta::workgraph_events::{
    WORKGRAPH_FACT_EVENT_TYPE, WORKGRAPH_RESYNC_REQUIRED_EVENT_TYPE, WorkGraphFactEnvelope,
    WorkGraphFactHub, WorkGraphFactTailOptions, poll_workgraph_facts, spawn_workgraph_fact_tail,
};
use meerkat_meta::{
    AuthPolicy, AuthProvider, BigQueryNaming, ConsolePolicy, DiscoverySpec, MetaConfig,
    MobBootstrapOptions, MobBootstrapSpec, RuntimeDecisionInputs, RuntimeDecisionState,
    RuntimeOpsPolicy, TrustedOidcRuntimeConfig, UnifiedRuntime, build_runtime_decision_state,
};
use meerkat_mob::{MobDefinition, MobStorage};
use serde_json::{Value, json};
use tower::ServiceExt;

#[derive(Default)]
struct CountingReadStore {
    frontier_reads: AtomicUsize,
    page_reads: AtomicUsize,
    frontier_seq: AtomicI64,
    last_page_after_seq: AtomicI64,
    block_frontier: AtomicBool,
    frontier_entered: tokio::sync::Notify,
    frontier_release: tokio::sync::Notify,
}

fn unused_store_operation<T>() -> Result<T, WorkGraphError> {
    Err(WorkGraphError::UnsupportedBackend(
        "counting-read-test-store".to_string(),
    ))
}

#[async_trait::async_trait]
impl WorkGraphStore for CountingReadStore {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Memory
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        unused_store_operation()
    }

    async fn insert_item(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        unused_store_operation()
    }

    async fn update_item_cas(
        &self,
        _item: WorkItem,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        unused_store_operation()
    }

    async fn update_item_and_attention_cas(
        &self,
        _item: WorkItem,
        _expected_previous_revision: u64,
        _item_event: WorkGraphEvent,
        _attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        unused_store_operation()
    }

    async fn get_item(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        unused_store_operation()
    }

    async fn list_items(&self, _filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        unused_store_operation()
    }

    async fn list_attention_matching_bounded(
        &self,
        _filter: AttentionListRequest,
        _observed_at: DateTime<Utc>,
        _limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        unused_store_operation()
    }

    async fn insert_edge(
        &self,
        _edge: WorkEdge,
        _event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        unused_store_operation()
    }

    async fn list_edges(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        unused_store_operation()
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.page_reads.fetch_add(1, Ordering::SeqCst);
        self.last_page_after_seq
            .store(filter.after_seq.unwrap_or(0), Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn latest_event_seq(
        &self,
        _filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        self.frontier_reads.fetch_add(1, Ordering::SeqCst);
        if self.block_frontier.load(Ordering::SeqCst) {
            self.frontier_entered.notify_one();
            self.frontier_release.notified().await;
        }
        let frontier = self.frontier_seq.load(Ordering::SeqCst);
        Ok((frontier > 0).then_some(frontier))
    }
}

fn require_auth_decisions() -> RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "workgraph_facts_sse".to_string(),
            table: "events".to_string(),
        },
        trusted_meta_toml: "modules = []\n".to_string(),
        auth: AuthPolicy {
            default_provider: AuthProvider::GoogleOAuth,
            email_allowlist: vec![],
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.local","jwks_uri":"https://trusted.meta.local/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json:
                r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                    .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: ConsolePolicy {
            require_app_auth: true,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state")
}

fn workgraph_access(allow: bool) -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["admin@example.test".to_string()],
        rules: if allow {
            vec![AccessRule {
                id: "workgraph-view".to_string(),
                actions: vec![ACTION_WORKGRAPH_VIEW.to_string()],
                ..AccessRule::default()
            }]
        } else {
            Vec::new()
        },
        ..AccessControlConfig::default()
    })
    .expect("access controller")
}

fn fact(seq: i64, item: &str) -> WorkGraphFactEnvelope {
    let item_id = WorkItemId::new(item).expect("item id");
    WorkGraphFactEnvelope {
        seq,
        realm_id: "mob.workgraph-facts-sse".to_string(),
        namespace: WorkNamespace::default(),
        item_id: Some(item_id.clone()),
        fact: WorkGraphFact::ItemReady {
            item_id,
            item_revision: 1,
        },
    }
}

fn mob_spec(
    temp_dir: &tempfile::TempDir,
    workgraph: Option<meerkat::WorkGraphService>,
) -> MobBootstrapSpec {
    let session_path = temp_dir.path().join("sessions");
    std::fs::create_dir_all(&session_path).expect("session path");
    let session_service = Arc::new(build_ephemeral_service(
        AgentFactory::new(&session_path).comms(true),
        Config::default(),
        8,
    ));
    let definition = MobDefinition::from_toml(
        r#"
[mob]
id = "workgraph-facts-sse-runtime"

[profiles.lead]
model = "gpt-5.5"

[profiles.lead.tools]
comms = true
"#,
    )
    .expect("mob definition");
    MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
        .with_options(MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(TestClient::default())),
        })
        .with_workgraph_service(workgraph)
}

fn module_config() -> MetaConfig {
    MetaConfig {
        modules: Vec::new(),
        discovery: DiscoverySpec {
            namespace: "workgraph-facts-sse".to_string(),
            modules: Vec::new(),
        },
        pre_spawn: Vec::new(),
    }
}

async fn next_sse_frame(body: &mut BodyDataStream) -> String {
    let bytes = body
        .next()
        .await
        .expect("SSE frame")
        .expect("SSE body frame");
    String::from_utf8(bytes.to_vec()).expect("UTF-8 SSE")
}

fn data_json(frame: &str) -> Value {
    let data = frame
        .lines()
        .find_map(|line| line.strip_prefix("data:").map(str::trim))
        .expect("SSE data line");
    serde_json::from_str(data).expect("SSE JSON")
}

#[tokio::test]
async fn initial_sync_precedes_facts_and_sse_never_claims_replay_authority() {
    let hub = WorkGraphFactHub::with_capacity(8);
    let app = workgraph_facts_sse_router(hub.clone(), None, None);
    let response = app
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();

    let initial = next_sse_frame(&mut body).await;
    assert!(initial.lines().any(|line| {
        line.strip_prefix("event:").map(str::trim) == Some("workgraph.resync_required")
    }));
    assert!(!initial.lines().any(|line| line.starts_with("id:")));
    let initial = data_json(&initial);
    assert_eq!(initial["kind"], "module");
    assert_eq!(initial["module"], "meta.workgraph");
    assert_eq!(initial["event_type"], WORKGRAPH_RESYNC_REQUIRED_EVENT_TYPE);
    assert_eq!(initial["payload"]["reason"], "initial_sync");
    assert_eq!(initial["payload"]["authority"], "durable_workgraph_pull");

    assert!(hub.publish_fact(&fact(41, "ready-after-sync")));
    let wake = next_sse_frame(&mut body).await;
    assert!(
        wake.lines()
            .any(|line| line.strip_prefix("event:").map(str::trim) == Some("workgraph.fact"))
    );
    assert!(!wake.lines().any(|line| line.starts_with("id:")));
    let wake = data_json(&wake);
    assert_eq!(wake["kind"], "module");
    assert_eq!(wake["module"], "meta.workgraph");
    assert_eq!(wake["event_type"], WORKGRAPH_FACT_EVENT_TYPE);
    assert_eq!(wake["payload"]["seq"], 41);
    for forbidden in ["status", "owner", "claim", "evidence", "title"] {
        assert!(wake["payload"].get(forbidden).is_none());
    }
}

#[tokio::test]
async fn activation_window_transition_is_absorbed_by_frontier_after_initial_sync() {
    let store = Arc::new(CountingReadStore::default());
    store.block_frontier.store(true, Ordering::SeqCst);
    let hub = WorkGraphFactHub::new();
    let task = spawn_workgraph_fact_tail(
        WorkGraphService::new(store.clone()),
        hub.clone(),
        WorkGraphFactTailOptions {
            poll_interval: Duration::from_secs(1),
            page_limit: 32,
        },
    );
    let response = workgraph_facts_sse_router(hub.clone(), None, None)
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    let mut body = response.into_body().into_data_stream();

    store.frontier_entered.notified().await;
    let initial = next_sse_frame(&mut body).await;
    assert_eq!(data_json(&initial)["payload"]["reason"], "initial_sync");

    // Model a durable transition after initial_sync delivery but before the
    // tail's frontier read completes. The tail deliberately absorbs this
    // sequence into its starting cursor instead of claiming lossless replay.
    store.frontier_seq.store(7, Ordering::SeqCst);
    store.frontier_release.notify_one();
    hub.wait_for_tail_ready().await;
    assert_eq!(store.last_page_after_seq.load(Ordering::SeqCst), 7);

    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn broadcast_lag_becomes_an_explicit_module_resync_event() {
    let hub = WorkGraphFactHub::with_capacity(1);
    let app = workgraph_facts_sse_router(hub.clone(), None, None);
    let response = app
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(hub.publish_fact(&fact(1, "first")));
    assert!(hub.publish_fact(&fact(2, "second")));

    let mut body = response.into_body().into_data_stream();
    let initial = next_sse_frame(&mut body).await;
    assert_eq!(data_json(&initial)["payload"]["reason"], "initial_sync");
    let lagged = next_sse_frame(&mut body).await;
    let lagged = data_json(&lagged);
    assert_eq!(lagged["kind"], "module");
    assert_eq!(lagged["module"], "meta.workgraph");
    assert_eq!(lagged["event_type"], WORKGRAPH_RESYNC_REQUIRED_EVENT_TYPE);
    assert_eq!(lagged["payload"]["reason"], "lagged");
    assert_eq!(lagged["payload"]["skipped"], 1);
}

#[tokio::test]
async fn route_uses_shared_app_auth_before_subscribing() {
    let hub = WorkGraphFactHub::new();
    let app = workgraph_facts_sse_router(hub.clone(), Some(require_auth_decisions()), None);
    let response = app
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(hub.receiver_count(), 0, "auth refusal precedes subscribe");
}

#[tokio::test]
async fn route_requires_workgraph_view_abac_before_subscribing() {
    let denied_hub = WorkGraphFactHub::new();
    let denied =
        workgraph_facts_sse_router(denied_hub.clone(), None, Some(workgraph_access(false)))
            .oneshot(
                Request::builder()
                    .uri(WORKGRAPH_FACTS_STREAM_PATH)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("denied response");
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied_hub.receiver_count(), 0);

    let allowed =
        workgraph_facts_sse_router(WorkGraphFactHub::new(), None, Some(workgraph_access(true)))
            .oneshot(
                Request::builder()
                    .uri(WORKGRAPH_FACTS_STREAM_PATH)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("allowed response");
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn open_stream_ends_when_the_committed_policy_drops_workgraph_view() {
    let access = workgraph_access(true);
    let hub = WorkGraphFactHub::with_capacity(8);
    let app = workgraph_facts_sse_router(hub.clone(), None, Some(access.clone()));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let initial = next_sse_frame(&mut body).await;
    assert_eq!(data_json(&initial)["payload"]["reason"], "initial_sync");
    assert!(hub.publish_fact(&fact(1, "before-change")));
    assert_eq!(
        data_json(&next_sse_frame(&mut body).await)["payload"]["seq"],
        1
    );

    access
        .delete_rule("workgraph-view")
        .expect("commit the change");
    // The stream still holds its subscription, so this fact is queued on it.
    assert!(hub.publish_fact(&fact(2, "after-change")));
    let next = tokio::time::timeout(Duration::from_secs(20), body.next())
        .await
        .expect("the stream ends");
    assert!(
        next.is_none(),
        "a frame sent after the committed change: {:?}",
        next.map(|frame| frame.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    );
    // A reconnect is decided under the committed policy as well.
    let reconnect = app
        .oneshot(
            Request::builder()
                .uri(WORKGRAPH_FACTS_STREAM_PATH)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("reconnect response");
    assert_eq!(reconnect.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn zero_subscribers_perform_zero_frontier_and_page_reads() {
    let store = Arc::new(CountingReadStore::default());
    let service = WorkGraphService::new(store.clone());
    let hub = WorkGraphFactHub::new();
    let task = spawn_workgraph_fact_tail(
        service,
        hub.clone(),
        WorkGraphFactTailOptions {
            poll_interval: Duration::from_secs(1),
            page_limit: 32,
        },
    );

    tokio::task::yield_now().await;
    assert_eq!(store.frontier_reads.load(Ordering::SeqCst), 0);
    assert_eq!(store.page_reads.load(Ordering::SeqCst), 0);

    let _receiver = hub.subscribe();
    hub.wait_for_tail_ready().await;
    assert_eq!(store.frontier_reads.load(Ordering::SeqCst), 1);
    assert_eq!(store.page_reads.load(Ordering::SeqCst), 1);

    task.abort();
    let _ = task.await;
}

#[tokio::test(start_paused = true)]
async fn tail_is_idle_until_notified_then_discovers_cursor_before_live_facts() {
    let service =
        meerkat_meta::workgraph_wiring::ephemeral_workgraph_service("workgraph-facts-sse");
    service
        .create(CreateWorkItemRequest {
            title: "historical before any subscriber".to_string(),
            ..Default::default()
        })
        .await
        .expect("historical item");

    let hub = WorkGraphFactHub::with_capacity(8);
    let task = spawn_workgraph_fact_tail(
        service.clone(),
        hub.clone(),
        WorkGraphFactTailOptions {
            poll_interval: Duration::from_secs(1),
            page_limit: 32,
        },
    );
    tokio::task::yield_now().await;
    assert_eq!(hub.receiver_count(), 0);

    let mut receiver = hub.subscribe();
    hub.wait_for_tail_ready().await;
    assert!(
        receiver.try_recv().is_err(),
        "cursor discovery must discard historical wake facts"
    );

    let live = service
        .create(CreateWorkItemRequest {
            title: "live after cursor discovery".to_string(),
            ..Default::default()
        })
        .await
        .expect("live item");
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    let event = receiver.recv().await.expect("live fact event");
    let meerkat_meta::UnifiedEvent::Module(module) = event else {
        panic!("WorkGraph tail emitted a non-module event");
    };
    assert_eq!(module.module, "meta.workgraph");
    assert_eq!(module.event_type, WORKGRAPH_FACT_EVENT_TYPE);
    assert_eq!(module.payload["item_id"], json!(live.id));

    task.abort();
    let _ = task.await;
}

#[tokio::test(start_paused = true)]
async fn unified_runtime_owns_tail_only_with_workgraph_and_shutdown_stops_it() {
    let workgraph =
        meerkat_meta::workgraph_wiring::ephemeral_workgraph_service("workgraph-facts-sse-runtime");
    let configured_dir = tempfile::tempdir().expect("configured temp dir");
    let configured = UnifiedRuntime::bootstrap(
        mob_spec(&configured_dir, Some(workgraph.clone())),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("configured runtime");
    let hub = configured
        .workgraph_fact_hub()
        .expect("WorkGraph runtime owns one fact hub");
    let mut receiver = hub.subscribe();
    hub.wait_for_tail_ready().await;
    configured.shutdown().await;

    workgraph
        .create(CreateWorkItemRequest {
            title: "after runtime shutdown".to_string(),
            ..Default::default()
        })
        .await
        .expect("post-shutdown WorkGraph mutation");
    tokio::time::advance(Duration::from_secs(10)).await;
    tokio::task::yield_now().await;
    assert!(
        receiver.try_recv().is_err(),
        "joined runtime tail must not project facts after shutdown",
    );

    let absent_dir = tempfile::tempdir().expect("absent temp dir");
    let absent = UnifiedRuntime::bootstrap(
        mob_spec(&absent_dir, None),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("runtime without WorkGraph");
    assert!(
        absent.workgraph_fact_hub().is_none(),
        "no WorkGraph means no hub and no tail",
    );
    absent.shutdown().await;
}

/// The person the audience rows sign in.
const SIGNED_IN: &str = "alice@example.test";
const OTHER_PERSON: &str = "bob@example.test";

/// The decisions of a console that requires sign-in and takes the tokens
/// [`bearer`] signs for [`SIGNED_IN`]. The issuer is a development host: a
/// console honors a token signed with a shared secret for no other.
fn signed_in_decisions() -> RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "workgraph_facts_sse".to_string(),
            table: "events".to_string(),
        },
        trusted_meta_toml: "modules = []\n".to_string(),
        auth: AuthPolicy {
            default_provider: AuthProvider::GoogleOAuth,
            email_allowlist: vec![SIGNED_IN.to_string(), OTHER_PERSON.to_string()],
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.localhost","jwks_uri":"https://trusted.meta.localhost/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json:
                r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                    .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: ConsolePolicy {
            require_app_auth: true,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state")
}

/// A bearer token of the issuer [`signed_in_decisions`] trusts, for the
/// person `subject`.
fn bearer(subject: &str) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    header.kid = Some("kid-current".to_string());
    let token = jsonwebtoken::encode(
        &header,
        &json!({
            "iss": "https://trusted.meta.localhost",
            "aud": "meerkat-console",
            "sub": subject,
            "email": subject,
            "provider": "google_oauth",
            "exp": 4_000_000_000_u64,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
    )
    .expect("signed fixture token");
    format!("Bearer {token}")
}

fn tail_options() -> WorkGraphFactTailOptions {
    WorkGraphFactTailOptions {
        poll_interval: Duration::from_secs(1),
        page_limit: 32,
    }
}

/// A store whose host opted it into named audiences.
async fn store_that_keeps_audiences() -> Arc<dyn WorkGraphStore> {
    let store = meerkat::MemoryWorkGraphStore::new();
    WorkGraphStore::opt_into_named_audiences(&store)
        .await
        .expect("the host's opt-in");
    Arc::new(store)
}

/// A WorkGraph value over `store` that states nothing of audiences, in the
/// realm of the mob [`mob_spec`] launches: where that mob's WorkGraph lives.
fn in_the_launch_realm(store: &Arc<dyn WorkGraphStore>) -> WorkGraphService {
    let realm = meerkat_core::mob_realm_id("workgraph-facts-sse-runtime").expect("the mob's realm");
    WorkGraphService::with_scope(Arc::clone(store), realm.as_str(), WorkNamespace::default())
}

/// The key a Console caller signed in as [`SIGNED_IN`] is bound as where
/// the Console binds its caller to the WorkGraph: the person's principal.
fn signed_in_person() -> meerkat::WorkOwnerKey {
    meerkat::WorkOwnerKey::principal(SIGNED_IN).expect("the person's key")
}

/// A runtime whose launch was handed `workgraph`, and its WorkGraph facts
/// stream as [`SIGNED_IN`] reads it: a signed-in person who may watch
/// WorkGraph facts. The stream is open and synchronized, and the runtime's
/// tail is ready.
async fn runtime_and_its_facts_stream(
    dir: &tempfile::TempDir,
    workgraph: WorkGraphService,
) -> (UnifiedRuntime, BodyDataStream) {
    let mut runtime = UnifiedRuntime::bootstrap(
        mob_spec(dir, Some(workgraph)),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("runtime");
    runtime.set_access_controller(workgraph_access(true));
    let body = open_facts_stream(
        runtime.build_reference_app_router(signed_in_decisions()),
        Some(&bearer(SIGNED_IN)),
    )
    .await;
    runtime
        .workgraph_fact_hub()
        .expect("the runtime's fact hub")
        .wait_for_tail_ready()
        .await;
    (runtime, body)
}

/// The router is consumed by the request. Holding the response open must
/// not keep an otherwise idle launch mob alive after its last owner leaves.
#[tokio::test(start_paused = true)]
async fn an_open_facts_response_does_not_own_the_launch_mob() {
    let dir = tempfile::tempdir().expect("runtime");
    let graph = in_the_launch_realm(&store_that_keeps_audiences().await);
    let (runtime, body) = runtime_and_its_facts_stream(&dir, graph).await;
    let owner = runtime.mob_handle();
    assert!(owner.is_public_owner());
    let mut closed = owner.admission_closed();
    drop(runtime);
    tokio::task::yield_now().await;
    assert!(
        closed.borrow().is_none(),
        "the public handle still owns the mob"
    );
    drop(owner);

    let reason = *tokio::time::timeout(Duration::from_secs(10), closed.wait_for(Option::is_some))
        .await
        .expect("the open response must not retain the launch mob's public owner")
        .expect("the actor reports why admission closed");
    assert_eq!(
        reason,
        Some(meerkat_mob::MobAdmissionCloseReason::LastOwnerReleased)
    );
    drop(body);
}

/// Open the facts stream of `app`, as the caller `authorization` signs in
/// or as a caller with no sign-in, and read its initial synchronization.
async fn open_facts_stream(app: axum::Router, authorization: Option<&str>) -> BodyDataStream {
    let mut request = Request::builder().uri(WORKGRAPH_FACTS_STREAM_PATH);
    if let Some(authorization) = authorization {
        request = request.header("authorization", authorization);
    }
    let response = app
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the caller may watch WorkGraph facts"
    );
    let mut body = response.into_body().into_data_stream();
    let initial = next_sse_frame(&mut body).await;
    assert_eq!(data_json(&initial)["payload"]["reason"], "initial_sync");
    body
}

/// The items the stream's fact frames name, in the order it carries them,
/// read until it carries a fact of `last`.
async fn fact_items_through(body: &mut BodyDataStream, last: &WorkItemId) -> Vec<String> {
    let last = last.to_string();
    let read = async {
        let mut named = Vec::new();
        loop {
            let frame = next_sse_frame(body).await;
            for data in frame
                .lines()
                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
            {
                let Ok(event) = serde_json::from_str::<Value>(data) else {
                    continue;
                };
                if event["event_type"] != WORKGRAPH_FACT_EVENT_TYPE {
                    continue;
                }
                let Some(item) = event["payload"]["item_id"].as_str() else {
                    continue;
                };
                named.push(item.to_string());
                if item == last {
                    return named;
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_mins(2), read)
        .await
        .expect("the fact of the last item written reaches the stream")
}

fn item_titled(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

/// A caller that belongs to no audience is handed no fact of an item that
/// is confidential to a named audience.
///
/// The stream hands every fact its hub holds to every caller that may watch
/// WorkGraph facts, and asks nothing about the item a fact names. Here a
/// host composed the tail and the router by hand, over a value that reads
/// every audience. The tail reads as a reader of no audience whatever its
/// value's grant, so the hub never holds a fact of the confidential item
/// and no caller is told its id or its revision.
#[tokio::test(start_paused = true)]
async fn a_caller_of_no_audience_is_handed_no_fact_of_an_item_with_an_audience() {
    let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
    // The host's own value: every audience, and the right to set this one.
    let host = WorkGraphService::with_scope(
        store_that_keeps_audiences().await,
        "workgraph-facts-audience",
        WorkNamespace::default(),
    )
    .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
    let hub = WorkGraphFactHub::with_capacity(8);
    let task = spawn_workgraph_fact_tail(host.clone(), hub.clone(), tail_options());
    // A caller that may watch WorkGraph facts and is not signed in: it is
    // bound to no WorkGraph caller, so it belongs to no audience.
    let mut body = open_facts_stream(
        workgraph_facts_sse_router(hub.clone(), None, Some(workgraph_access(true))),
        None,
    )
    .await;
    hub.wait_for_tail_ready().await;

    let confidential = host
        .create_with_audience(item_titled("confidential to finance"), finance)
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open to every reader"))
        .await
        .expect("an item with no audience");

    let handed = fact_items_through(&mut body, &open.id).await;
    task.abort();
    let _ = task.await;
    assert!(
        !handed.contains(&confidential.id.to_string()),
        "a caller that belongs to no audience was handed a fact of an item confidential to a \
         named audience; the facts it was handed name {handed:?}"
    );
}

/// The row above on the runtime's own stream: a signed-in person who may
/// watch WorkGraph facts, and whom the host puts in no audience, is handed
/// no fact of an item that is confidential to a named audience.
///
/// The launch was handed a WorkGraph value with the host's own reach set by
/// hand (every audience). The runtime's tail reads as a reader of no
/// audience whatever that value's grant, so its hub holds no fact of the
/// item and the stream hands none. The same person, bound as a WorkGraph
/// caller, is not given the item.
#[tokio::test(start_paused = true)]
async fn the_runtimes_stream_hands_a_caller_outside_an_items_audience_no_fact_of_it() {
    let store = store_that_keeps_audiences().await;
    let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
    // The host's own value: every audience, and the right to set this one.
    let host = in_the_launch_realm(&store)
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, host.clone()).await;

    let confidential = host
        .create_with_audience(item_titled("confidential to finance"), finance)
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open to every reader"))
        .await
        .expect("an item with no audience");
    // No membership source: the person belongs to no audience, and a read
    // bound to the person is answered that way.
    let as_the_person = host
        .for_caller(signed_in_person())
        .await
        .expect("the value bound to the person");
    assert!(
        as_the_person
            .get(None, None, confidential.id.clone())
            .await
            .is_err(),
        "the row's premise: the person is not given the item"
    );

    let handed = fact_items_through(&mut body, &open.id).await;
    runtime.shutdown().await;
    assert!(
        !handed.contains(&confidential.id.to_string()),
        "a signed-in caller outside the item's audience was handed a fact of the item; the facts \
         it was handed name {handed:?}"
    );
}

fn finance() -> meerkat::WorkAudience {
    meerkat::WorkAudience::new("finance").expect("an audience name")
}

/// A membership source that puts exactly one caller into one audience for
/// as long as `gives` holds: a host's source answers each time it is asked,
/// and what it answers may change between two asks.
struct OneMemberOf {
    member: meerkat::WorkOwnerKey,
    audience: meerkat::WorkAudience,
    gives: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl meerkat::WorkGraphAudienceMembership for OneMemberOf {
    async fn grant_for(
        &self,
        caller: &meerkat::WorkOwnerKey,
    ) -> Result<meerkat::WorkGraphAudienceGrant, WorkGraphError> {
        Ok(
            if *caller == self.member && self.gives.load(Ordering::SeqCst) {
                meerkat::WorkGraphAudienceGrant::member_of([self.audience.clone()])
            } else {
                meerkat::WorkGraphAudienceGrant::outside_every_audience()
            },
        )
    }
}

/// Two values over `store`: the host's own, which writes with every
/// audience, and the one a launch is handed where its host installed a
/// membership source that puts `member`, and nobody else, in `finance`
/// while `gives` holds.
fn the_host_and_a_sourced_launch(
    store: &Arc<dyn WorkGraphStore>,
    member: meerkat::WorkOwnerKey,
    gives: &Arc<AtomicBool>,
) -> (WorkGraphService, WorkGraphService) {
    let host = in_the_launch_realm(store)
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance()]));
    let handed_to_the_launch =
        in_the_launch_realm(store).with_audience_membership(Arc::new(OneMemberOf {
            member,
            audience: finance(),
            gives: Arc::clone(gives),
        }));
    (host, handed_to_the_launch)
}

async fn fact_items_pulled(app: axum::Router) -> Vec<String> {
    facts_pulled(app)
        .await
        .into_iter()
        .filter_map(|fact| fact.item_id.map(|id| id.to_string()))
        .collect()
}

/// The Console's projection for the same signed-in person as the stream.
async fn facts_pulled(app: axum::Router) -> Vec<WorkGraphFactEnvelope> {
    facts_pulled_as(app, SIGNED_IN).await
}

async fn facts_pulled_as(app: axum::Router, person: &str) -> Vec<WorkGraphFactEnvelope> {
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header("content-type", "application/json")
                .header("authorization", bearer(person))
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": "pull",
                        "method": "meta/workgraph/facts",
                        "params": {},
                    })
                    .to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("console rpc response");
    assert_eq!(response.status(), StatusCode::OK, "the pull was dispatched");
    let body = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    let mut answer: Value = serde_json::from_slice(&body).expect("console rpc json");
    assert!(answer["error"].is_null(), "{answer:#?}");
    serde_json::from_value(answer["result"]["facts"].take()).expect("facts")
}

/// An item the caller can read may have a lease whose former owner is a
/// private member. Compare the full payloads, including visible expiries.
async fn lease_owners_match_the_pull(sourced: bool) {
    use meerkat_meta::access::{AgentResourceAttributes, PRIVATE_TO_LABEL};
    let store = store_that_keeps_audiences().await;
    let (host, graph) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &Arc::new(AtomicBool::new(true)));
    let graph = if sourced {
        graph
    } else {
        in_the_launch_realm(&store)
    };
    let dir = tempfile::tempdir().expect("runtime");
    let mut runtime = UnifiedRuntime::bootstrap(
        mob_spec(&dir, Some(graph)),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("runtime");
    let access = workgraph_access(true);
    runtime.set_access_controller(access.clone());
    let app = runtime.build_reference_app_router(signed_in_decisions());
    let mut body = open_facts_stream(app.clone(), Some(&bearer(SIGNED_IN))).await;
    runtime
        .workgraph_fact_hub()
        .expect("hub")
        .wait_for_tail_ready()
        .await;
    let mut hidden = AgentResourceAttributes {
        identity: "private".to_string(),
        ..Default::default()
    };
    hidden
        .labels
        .insert(PRIVATE_TO_LABEL.to_string(), "another-person".to_string());
    access.record_agent_attributes(hidden);
    assert!(
        access
            .view_for_subject(Some(SIGNED_IN))
            .hides_agent("private")
    );
    let owner = |member| {
        meerkat::WorkOwnerKey::mob_agent("workgraph-facts-sse-runtime", member).expect("owner")
    };
    for member in ["private", "visible"] {
        let item = if sourced {
            host.create_with_audience(item_titled("leased report"), finance())
                .await
        } else {
            host.create(item_titled("leased report")).await
        }
        .expect("item");
        expire_lease(&host, item, owner(member)).await;
    }
    let last = host
        .create(item_titled("end of page"))
        .await
        .expect("last item");
    let owners = |facts: &[WorkGraphFactEnvelope]| {
        facts
            .iter()
            .filter_map(|entry| match &entry.fact {
                WorkGraphFact::LeaseExpired { expired_owner, .. } => Some(expired_owner.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let raw = poll_workgraph_facts(&host, None, 32)
        .await
        .expect("host page");
    assert_eq!(owners(&raw.facts), [owner("private"), owner("visible")]);
    let expected = facts_pulled(app).await;
    assert_eq!(
        owners(&expected),
        [owner("visible")],
        "the Console omits only the private expiry"
    );
    let received = facts_through(&mut body, &last.id).await;
    runtime.shutdown().await;
    assert_eq!(
        received, expected,
        "stream and pull must agree on lease owners and order"
    );
}

async fn expire_lease(host: &WorkGraphService, item: WorkItem, owner: meerkat::WorkOwnerKey) {
    let claimed = host
        .claim(meerkat::ClaimWorkItemRequest {
            id: item.id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: meerkat::WorkOwner::new(owner),
            lease_seconds: Some(60),
            lease_expires_at: None,
        })
        .await
        .expect("claim");
    host.observe_lease_expiry(meerkat::ObserveLeaseExpiryRequest {
        id: claimed.id,
        realm_id: None,
        namespace: None,
        expected_revision: claimed.revision,
        observed_at: Utc::now() + chrono::Duration::minutes(2),
    })
    .await
    .expect("expire the claim");
}

async fn facts_through(body: &mut BodyDataStream, last: &WorkItemId) -> Vec<WorkGraphFactEnvelope> {
    tokio::time::timeout(Duration::from_secs(15), async {
        let mut received = Vec::new();
        loop {
            let bytes = next_sse_frame(body).await;
            if bytes
                .lines()
                .all(|line| line.is_empty() || line.starts_with(':'))
            {
                continue; // SSE keep-alive, not a fact
            }
            let mut frame = data_json(&bytes);
            assert_eq!(frame["event_type"], WORKGRAPH_FACT_EVENT_TYPE);
            let envelope: WorkGraphFactEnvelope =
                serde_json::from_value(frame["payload"].take()).expect("fact");
            let done = envelope.item_id.as_ref() == Some(last);
            received.push(envelope);
            if done {
                return received;
            }
        }
    })
    .await
    .expect("last visible fact")
}

/// Neither stream shares a controller with the Console. The private member
/// joins after both subscriptions open, and neither pull can prime a stream.
async fn cold_lease_views(sourced: bool) {
    let store = store_that_keeps_audiences().await;
    let (host, graph) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &Arc::new(AtomicBool::new(true)));
    let graph = if sourced {
        graph
    } else {
        in_the_launch_realm(&store)
    };
    let dir = tempfile::tempdir().expect("runtime");
    let runtime = UnifiedRuntime::bootstrap(
        mob_spec(&dir, Some(graph)),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("runtime");
    let app = runtime.build_reference_app_router(signed_in_decisions());
    let mut mine = open_facts_stream(app.clone(), Some(&bearer(SIGNED_IN))).await;
    let mut theirs = open_facts_stream(app.clone(), Some(&bearer(OTHER_PERSON))).await;
    runtime
        .workgraph_fact_hub()
        .expect("hub")
        .wait_for_tail_ready()
        .await;

    let handle = runtime.mob_handle();
    let name = "private-worker";
    handle
        .spawn_spec(meerkat_mob::SpawnMemberSpec::new("lead", name).with_labels(
            std::collections::BTreeMap::from([(
                meerkat_meta::access::PRIVATE_TO_LABEL.to_string(),
                meerkat_meta::private_owner_key("https://trusted.meta.localhost", SIGNED_IN),
            )]),
        ))
        .await
        .expect("private member on the live roster");
    let session = handle
        .resolve_bridge_session_id_observation(&meerkat_mob::AgentIdentity::from(name))
        .await
        .expect("the private member's session");
    let owners = [
        meerkat::WorkOwnerKey::mob_agent(handle.mob_id().as_str(), name).expect("member key"),
        meerkat::WorkOwnerKey::session(session.to_string()).expect("session key"),
    ];
    // Both people can read the items. Only the reference to their former
    // lease holder distinguishes what the two people may see.
    for owner in &owners {
        let item = host
            .create(item_titled("shared report"))
            .await
            .expect("item");
        expire_lease(&host, item, owner.clone()).await;
    }
    let last = host
        .create(item_titled("end of page"))
        .await
        .expect("last item");
    let received = facts_through(&mut mine, &last.id).await;
    let other_received = facts_through(&mut theirs, &last.id).await;
    let expected = facts_pulled_as(app.clone(), SIGNED_IN).await;
    let other_expected = facts_pulled_as(app, OTHER_PERSON).await;
    runtime.shutdown().await;

    let expiries = |facts: &[WorkGraphFactEnvelope]| {
        facts
            .iter()
            .filter_map(|entry| match &entry.fact {
                WorkGraphFact::LeaseExpired { expired_owner, .. } => Some(expired_owner.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        expiries(&expected),
        owners,
        "the owner sees both references by pull"
    );
    assert!(expiries(&other_expected).is_empty());
    assert_eq!(
        other_received, other_expected,
        "no private lease for another person"
    );
    assert_eq!(
        received, expected,
        "the cold stream must include the owner's member and session leases"
    );
}

#[tokio::test(start_paused = true)]
async fn cold_caller_page_includes_only_the_owners_private_lease_references() {
    cold_lease_views(true).await;
}

#[tokio::test(start_paused = true)]
async fn cold_resolved_hub_includes_only_the_owners_private_lease_references() {
    cold_lease_views(false).await;
}

#[tokio::test(start_paused = true)]
async fn caller_page_filters_lease_owners_as_the_console_pull_does() {
    lease_owners_match_the_pull(true).await;
}

#[tokio::test(start_paused = true)]
async fn resolved_hub_filters_lease_owners_as_the_console_pull_does() {
    lease_owners_match_the_pull(false).await;
}

#[tokio::test(start_paused = true)]
async fn revoking_workgraph_view_between_facts_stops_the_rest_of_the_page() {
    let store = store_that_keeps_audiences().await;
    let (host, graph) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &Arc::new(AtomicBool::new(true)));
    let dir = tempfile::tempdir().expect("runtime");
    let mut runtime = UnifiedRuntime::bootstrap(
        mob_spec(&dir, Some(graph)),
        module_config(),
        Duration::from_secs(2),
    )
    .await
    .expect("runtime");
    let access = workgraph_access(true);
    runtime.set_access_controller(access.clone());
    let mut body = open_facts_stream(
        runtime.build_reference_app_router(signed_in_decisions()),
        Some(&bearer(SIGNED_IN)),
    )
    .await;
    runtime
        .workgraph_fact_hub()
        .expect("hub")
        .wait_for_tail_ready()
        .await;
    let first = host
        .create_with_audience(item_titled("first"), finance())
        .await
        .expect("first");
    host.create_with_audience(item_titled("second"), finance())
        .await
        .expect("second");
    let frame = data_json(&next_sse_frame(&mut body).await);
    assert_eq!(frame["payload"]["item_id"], first.id.as_str());
    access
        .delete_rule("workgraph-view")
        .expect("revoke the view");
    let next = tokio::time::timeout(Duration::from_secs(10), body.next())
        .await
        .expect("stream closes");
    runtime.shutdown().await;
    assert!(next.is_none(), "no second fact after revocation");
}

/// A signed-in person whom the host's membership source puts in an item's
/// audience is handed the facts of that item by the runtime's stream: each
/// fact once, in the ledger's order with the facts of the items that have
/// no audience, and exactly the facts the person's own pull is answered.
///
/// The hub holds no fact of an item with an audience. What such a caller
/// is handed is read for the caller alone, as the caller's own pull reads
/// it, each time the ledger moves.
#[tokio::test(start_paused = true)]
async fn a_caller_in_an_items_audience_receives_its_facts_from_the_runtimes_stream() {
    let store = store_that_keeps_audiences().await;
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) =
        runtime_and_its_facts_stream(&dir, handed_to_the_launch.clone()).await;

    let confidential = host
        .create_with_audience(item_titled("confidential to finance"), finance())
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open to every reader"))
        .await
        .expect("an item with no audience");
    let as_the_person = handed_to_the_launch
        .for_caller(signed_in_person())
        .await
        .expect("the value bound to the person");
    let read = as_the_person
        .get(None, None, confidential.id.clone())
        .await
        .expect("the row's premise: the person is given the item");
    assert_eq!(read.title, "confidential to finance");

    let handed = fact_items_through(&mut body, &open.id).await;
    let pulled = fact_items_pulled(runtime.build_reference_app_router(signed_in_decisions())).await;
    runtime.shutdown().await;
    assert_eq!(
        handed,
        [confidential.id.to_string(), open.id.to_string()],
        "a signed-in caller the host's membership source puts in the item's audience is handed \
         the item's fact, and every fact once, in the ledger's order"
    );
    assert_eq!(
        handed, pulled,
        "the stream hands the caller the facts the caller's own pull is answered"
    );
}

/// The row above for a person the source puts in no audience: on the same
/// kind of launch the stream hands that person the facts of the items that
/// have no audience, and no fact of an item with one.
#[tokio::test(start_paused = true)]
async fn a_caller_its_hosts_source_puts_in_no_audience_receives_no_fact_of_an_item_with_one() {
    let store = store_that_keeps_audiences().await;
    let gives = Arc::new(AtomicBool::new(true));
    // The source puts another person in the audience, and not the caller.
    let another = meerkat::WorkOwnerKey::principal("carol@example.test").expect("a person's key");
    let (host, handed_to_the_launch) = the_host_and_a_sourced_launch(&store, another, &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    let confidential = host
        .create_with_audience(item_titled("confidential to finance"), finance())
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open to every reader"))
        .await
        .expect("an item with no audience");

    let handed = fact_items_through(&mut body, &open.id).await;
    runtime.shutdown().await;
    assert_eq!(
        handed,
        [open.id.to_string()],
        "a signed-in caller the source puts in no audience is handed the fact of the item with \
         no audience and nothing of the confidential item {}",
        confidential.id
    );
}

/// The host's source is asked again each time the ledger moves: what a
/// caller is handed follows what the source says of the caller then, and
/// not what it said when the stream opened.
///
/// A fact the stream passed over while the caller was outside the audience
/// is not handed later, as on every stream of this route.
#[tokio::test(start_paused = true)]
async fn the_stream_judges_its_caller_again_each_time_the_ledger_moves() {
    let store = store_that_keeps_audiences().await;
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    let mut rounds = Vec::new();
    for (round, in_the_audience) in [true, false, true].into_iter().enumerate() {
        gives.store(in_the_audience, Ordering::SeqCst);
        let confidential = host
            .create_with_audience(
                item_titled(&format!("confidential, round {round}")),
                finance(),
            )
            .await
            .expect("an item confidential to the audience");
        let open = host
            .create(item_titled(&format!("open, round {round}")))
            .await
            .expect("an item with no audience");
        let handed = fact_items_through(&mut body, &open.id).await;
        let expected = if in_the_audience {
            vec![confidential.id.to_string(), open.id.to_string()]
        } else {
            vec![open.id.to_string()]
        };
        rounds.push((in_the_audience, handed, expected));
    }
    runtime.shutdown().await;
    for (round, (in_the_audience, handed, expected)) in rounds.into_iter().enumerate() {
        assert_eq!(
            handed, expected,
            "round {round}, where the source puts the caller in the audience: {in_the_audience}"
        );
    }
}

/// The items the stream's fact frames name within `within`, in the order it
/// carries them: what a caller that goes on reading is handed in that time.
async fn fact_items_within(body: &mut BodyDataStream, within: Duration) -> Vec<String> {
    let until = tokio::time::Instant::now() + within;
    let mut named = Vec::new();
    while let Ok(frame) = tokio::time::timeout_at(until, next_sse_frame(body)).await {
        for data in frame
            .lines()
            .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        {
            let Ok(event) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if event["event_type"] != WORKGRAPH_FACT_EVENT_TYPE {
                continue;
            }
            if let Some(item) = event["payload"]["item_id"].as_str() {
                named.push(item.to_string());
            }
        }
    }
    named
}

/// A membership source that cannot be read while `unreadable` holds, and
/// that puts `member`, and nobody else, in `audience` otherwise.
struct MemberUnlessUnreadable {
    member: meerkat::WorkOwnerKey,
    audience: meerkat::WorkAudience,
    unreadable: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl meerkat::WorkGraphAudienceMembership for MemberUnlessUnreadable {
    async fn grant_for(
        &self,
        caller: &meerkat::WorkOwnerKey,
    ) -> Result<meerkat::WorkGraphAudienceGrant, WorkGraphError> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err(WorkGraphError::Store(
                "the host's membership source is not reachable".to_string(),
            ));
        }
        Ok(if *caller == self.member {
            meerkat::WorkGraphAudienceGrant::member_of([self.audience.clone()])
        } else {
            meerkat::WorkGraphAudienceGrant::outside_every_audience()
        })
    }
}

/// While the host's membership source cannot be read, the stream hands its
/// caller nothing and passes over nothing: what the caller is given is not
/// known then, so the stream keeps its place and reads again. Once the
/// source answers, the caller is handed what was written meanwhile, in the
/// ledger's order.
///
/// A stream that read on as a caller of no audience would hand the caller
/// the facts of the items that have no audience and pass over, for good,
/// every fact of an item the caller is in fact given.
#[tokio::test(start_paused = true)]
async fn while_the_hosts_source_cannot_be_read_the_stream_hands_nothing_and_passes_over_nothing() {
    let store = store_that_keeps_audiences().await;
    let unreadable = Arc::new(AtomicBool::new(true));
    let host = in_the_launch_realm(&store)
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance()]));
    let handed_to_the_launch =
        in_the_launch_realm(&store).with_audience_membership(Arc::new(MemberUnlessUnreadable {
            member: signed_in_person(),
            audience: finance(),
            unreadable: Arc::clone(&unreadable),
        }));
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    let confidential = host
        .create_with_audience(
            item_titled("confidential, written while the source cannot be read"),
            finance(),
        )
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open, written while the source cannot be read"))
        .await
        .expect("an item with no audience");
    // The caller goes on reading for many poll intervals of the stream.
    let while_unreadable = fact_items_within(&mut body, Duration::from_mins(1)).await;
    assert_eq!(
        while_unreadable,
        Vec::<String>::new(),
        "the stream handed its caller facts while the caller's membership could not be read"
    );

    unreadable.store(false, Ordering::SeqCst);
    let once_readable = fact_items_through(&mut body, &open.id).await;
    runtime.shutdown().await;
    assert_eq!(
        once_readable,
        [confidential.id.to_string(), open.id.to_string()],
        "once the source answers, the caller is handed what was written meanwhile, each fact \
         once, in the ledger's order"
    );
}

/// A caller that reads its own facts is handed nothing that was written
/// before its stream opened: its place in the ledger is taken at the
/// opening, as a hub's subscriber's is.
#[tokio::test(start_paused = true)]
async fn a_caller_that_reads_its_own_facts_is_handed_nothing_written_before_its_stream_opened() {
    let store = store_that_keeps_audiences().await;
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let before = host
        .create_with_audience(
            item_titled("confidential, written before the stream opened"),
            finance(),
        )
        .await
        .expect("an item confidential to the audience");
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;
    let after = host
        .create_with_audience(
            item_titled("confidential, written after the stream opened"),
            finance(),
        )
        .await
        .expect("an item confidential to the audience");

    let handed = fact_items_through(&mut body, &after.id).await;
    runtime.shutdown().await;
    assert_eq!(
        handed,
        [after.id.to_string()],
        "the fact of {}, written before the stream opened, was handed to its caller",
        before.id
    );
}

/// The judging of a caller each time the ledger moves, over the SQLite
/// store: a signed-in person the host's source puts in an audience reads
/// its own facts from a SQLite store that keeps audiences, and the person's
/// own pull, made at the end as a member, answers every item in the
/// ledger's order, the one the stream passed over included.
#[tokio::test(start_paused = true)]
async fn the_stream_judges_its_caller_again_over_the_sqlite_store() {
    let store_dir = tempfile::tempdir().expect("temp dir of the store");
    let sqlite = meerkat::SqliteWorkGraphStore::open(store_dir.path().join("workgraph.sqlite3"))
        .expect("open the SQLite store");
    WorkGraphStore::opt_into_named_audiences(&sqlite)
        .await
        .expect("the host's opt-in");
    let store: Arc<dyn WorkGraphStore> = Arc::new(sqlite);
    assert!(matches!(store.kind(), WorkGraphStoreKind::Sqlite));
    assert!(matches!(
        store.audience_keeping(),
        meerkat::WorkGraphAudienceKeeping::Kept
    ));
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    let mut rounds = Vec::new();
    let mut every_item = Vec::new();
    for (round, in_the_audience) in [true, false, true].into_iter().enumerate() {
        gives.store(in_the_audience, Ordering::SeqCst);
        let confidential = host
            .create_with_audience(
                item_titled(&format!("confidential, round {round}")),
                finance(),
            )
            .await
            .expect("an item confidential to the audience");
        let open = host
            .create(item_titled(&format!("open, round {round}")))
            .await
            .expect("an item with no audience");
        let handed = fact_items_through(&mut body, &open.id).await;
        let expected = if in_the_audience {
            vec![confidential.id.to_string(), open.id.to_string()]
        } else {
            vec![open.id.to_string()]
        };
        every_item.push(confidential.id.to_string());
        every_item.push(open.id.to_string());
        rounds.push((in_the_audience, handed, expected));
    }
    let pulled = fact_items_pulled(runtime.build_reference_app_router(signed_in_decisions())).await;
    runtime.shutdown().await;
    for (round, (in_the_audience, handed, expected)) in rounds.into_iter().enumerate() {
        assert_eq!(
            handed, expected,
            "round {round} over the SQLite store, where the source puts the caller in the \
             audience: {in_the_audience}"
        );
    }
    assert_eq!(
        pulled, every_item,
        "the person's own pull, made as a member, answers every item in the ledger's order"
    );
}

/// A stream opened while the store keeps no named audiences reads the hub,
/// and goes on reading it after the host opts the store in: it is handed
/// the facts of the items that have no audience and no fact of an item with
/// one, until its caller opens it again. A stream the same person opens
/// after the opt-in reads its own facts, beside the first: the tail that
/// was active across the opt-in reads the ledger's newest sequence for it.
#[tokio::test(start_paused = true)]
async fn a_stream_opened_before_the_hosts_opt_in_reads_the_hub_beside_one_opened_after_it() {
    let store: Arc<dyn WorkGraphStore> = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    // Opened before the opt-in: the store keeps no audience, so the stream
    // reads the hub, and the tail takes its place for a store that keeps
    // none.
    let (runtime, mut opened_before) =
        runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let mut opened_after = open_facts_stream(
        runtime.build_reference_app_router(signed_in_decisions()),
        Some(&bearer(SIGNED_IN)),
    )
    .await;

    let confidential = host
        .create_with_audience(item_titled("confidential to finance"), finance())
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(item_titled("open to every reader"))
        .await
        .expect("an item with no audience");

    let after = fact_items_through(&mut opened_after, &open.id).await;
    let before = fact_items_through(&mut opened_before, &open.id).await;
    runtime.shutdown().await;
    assert_eq!(
        after,
        [confidential.id.to_string(), open.id.to_string()],
        "the stream opened after the opt-in reads its caller's own facts"
    );
    assert_eq!(
        before,
        [open.id.to_string()],
        "the stream opened before the opt-in reads the hub, which holds no fact of an item \
         with an audience"
    );
}

/// A burst larger than one page of a caller's own read is handed to the
/// caller whole: every fact once, in the ledger's order. The host writes 300
/// items in one go, every second one confidential to the caller's audience,
/// which is more than the 256 events one read takes. The facts behind the
/// first page are read by the reads after it: the caller's place moves with
/// each page it is handed, to that page's own end and no further.
#[tokio::test(start_paused = true)]
async fn a_burst_larger_than_one_page_of_a_callers_own_read_is_handed_whole_and_in_order() {
    let store = store_that_keeps_audiences().await;
    let gives = Arc::new(AtomicBool::new(true));
    let (host, handed_to_the_launch) =
        the_host_and_a_sourced_launch(&store, signed_in_person(), &gives);
    let dir = tempfile::tempdir().expect("temp dir");
    let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;

    let mut written = Vec::new();
    for index in 0..300 {
        let item = if index % 2 == 0 {
            host.create_with_audience(item_titled(&format!("confidential {index}")), finance())
                .await
        } else {
            host.create(item_titled(&format!("open {index}"))).await
        }
        .expect("an item of the burst");
        written.push(item.id);
    }
    let last = written.last().expect("the burst's last item").clone();
    let handed = fact_items_through(&mut body, &last).await;
    runtime.shutdown().await;
    let written: Vec<String> = written.iter().map(ToString::to_string).collect();
    assert_eq!(
        handed.len(),
        written.len(),
        "every fact of the burst is handed once"
    );
    assert_eq!(handed, written, "in the ledger's order");
}

/// The fact hub is handed across tasks as it was released: what it is of
/// `Send`, `Sync`, `Unpin`, `UnwindSafe` and `RefUnwindSafe` does not
/// change. It is `Send`, `Sync` and `Unpin`. It is neither `UnwindSafe`
/// nor `RefUnwindSafe`, and was not before it gained a member: the two are
/// stated so that a change of either is seen, not because a caller needs
/// them.
#[test]
fn the_fact_hub_keeps_its_auto_traits() {
    use std::marker::PhantomData;
    use std::panic::{RefUnwindSafe, UnwindSafe};

    // The answer for a type that does not meet a bound: an inherent
    // constant of the same name, where the bound is met, is taken first.
    #[allow(dead_code)]
    trait BoundNotMet {
        const MET: bool = false;
    }
    impl<T: ?Sized> BoundNotMet for T {}
    macro_rules! met {
        ($type:ty: $bound:path) => {{
            #[allow(dead_code)]
            struct Probe<T: ?Sized>(PhantomData<T>);
            #[allow(dead_code)]
            impl<T: ?Sized + $bound> Probe<T> {
                const MET: bool = true;
            }
            <Probe<$type>>::MET
        }};
    }

    let held = [
        ("Send", met!(WorkGraphFactHub: Send)),
        ("Sync", met!(WorkGraphFactHub: Sync)),
        ("Unpin", met!(WorkGraphFactHub: Unpin)),
        ("UnwindSafe", met!(WorkGraphFactHub: UnwindSafe)),
        ("RefUnwindSafe", met!(WorkGraphFactHub: RefUnwindSafe)),
    ];
    assert_eq!(
        held,
        [
            ("Send", true),
            ("Sync", true),
            ("Unpin", true),
            ("UnwindSafe", false),
            ("RefUnwindSafe", false),
        ]
    );
}

/// The control of the rows above: where no item has an audience, a
/// caller that may watch WorkGraph facts is handed the fact of every item,
/// as in every release. That holds for a tail and a router a host composed
/// by hand, and for the runtime's own whatever the WorkGraph value its
/// launch was handed says of audiences: nothing (a deployment that
/// configures none), the host's reach set by hand, or a membership source.
/// A tail that reads as a reader of no audience changes none of these
/// answers.
#[tokio::test(start_paused = true)]
async fn without_an_audience_every_view_holder_receives_an_items_fact_as_before() {
    struct NobodyIsAMember;

    #[async_trait::async_trait]
    impl meerkat::WorkGraphAudienceMembership for NobodyIsAMember {
        async fn grant_for(
            &self,
            _caller: &meerkat::WorkOwnerKey,
        ) -> Result<meerkat::WorkGraphAudienceGrant, WorkGraphError> {
            Ok(meerkat::WorkGraphAudienceGrant::outside_every_audience())
        }
    }

    // A tail and a router a host composed by hand, a caller with no sign-in.
    let service =
        meerkat_meta::workgraph_wiring::ephemeral_workgraph_service("workgraph-facts-audience");
    let hub = WorkGraphFactHub::with_capacity(8);
    let task = spawn_workgraph_fact_tail(service.clone(), hub.clone(), tail_options());
    let mut body = open_facts_stream(
        workgraph_facts_sse_router(hub.clone(), None, Some(workgraph_access(true))),
        None,
    )
    .await;
    hub.wait_for_tail_ready().await;
    let item = service
        .create(item_titled("open, on a hand-composed stream"))
        .await
        .expect("an item with no audience");
    assert_eq!(
        fact_items_through(&mut body, &item.id).await,
        [item.id.to_string()]
    );
    task.abort();
    let _ = task.await;

    // The runtime's own tail and router, a signed-in caller.
    let plain_store: Arc<dyn WorkGraphStore> = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let granted_store = store_that_keeps_audiences().await;
    let sourced_store = store_that_keeps_audiences().await;
    let launches = [
        (
            "a value that states nothing of audiences",
            in_the_launch_realm(&plain_store),
            in_the_launch_realm(&plain_store),
        ),
        (
            "a value with the host's reach set by hand",
            in_the_launch_realm(&granted_store),
            in_the_launch_realm(&granted_store)
                .with_audience_grant(meerkat::WorkGraphAudienceGrant::host()),
        ),
        (
            "a value with a membership source",
            in_the_launch_realm(&sourced_store),
            in_the_launch_realm(&sourced_store).with_audience_membership(Arc::new(NobodyIsAMember)),
        ),
    ];
    for (what, writer, handed_to_the_launch) in launches {
        let dir = tempfile::tempdir().expect("temp dir");
        let (runtime, mut body) = runtime_and_its_facts_stream(&dir, handed_to_the_launch).await;
        let item = writer
            .create(item_titled("open, on the runtime's stream"))
            .await
            .expect("an item with no audience");
        assert_eq!(
            fact_items_through(&mut body, &item.id).await,
            [item.id.to_string()],
            "{what}"
        );
        runtime.shutdown().await;
    }
}

// ---- The tail's own place in the ledger, on a store that keeps audiences ----

/// The realm the rows of the tail's cursor write to.
const CURSOR_ROWS_REALM: &str = "workgraph-facts-cursor";

/// A store that keeps audiences, with its reads counted and one seam.
///
/// The rows are those of a memory store its host opted into named
/// audiences, and every read is handed on to it. The judged read of the
/// event feed is left to the store trait's own provided form, which reads
/// the ledger in batches through [`WorkGraphStore::list_public_events`]: so
/// every event a judged read passes over is one row counted here, whether
/// the reader is given it or not.
///
/// A row can hold the next batch read where it starts, or after it read its
/// rows, and so commit an event between the tail's read of the ledger's
/// newest sequence and its read of the page, on either side of the page's
/// own read.
///
/// It answers the kind a row gives it: a built-in store's, as a store that
/// wraps one does, or `Custom`, as a host's own store does.
struct JudgedReadsCounted {
    rows: Arc<dyn WorkGraphStore>,
    kind: WorkGraphStoreKind,
    /// How often the ledger's newest sequence was read.
    newest_reads: AtomicUsize,
    /// How often a batch of the event ledger was read.
    batch_reads: AtomicUsize,
    /// How many event rows those batches handed to their reader.
    rows_read: AtomicUsize,
    /// While set, the next batch read waits before it reads its rows.
    hold_before_batch: AtomicBool,
    /// While set, the next batch read waits after it read its rows.
    hold_after_batch: AtomicBool,
    held: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl JudgedReadsCounted {
    fn over(rows: Arc<dyn WorkGraphStore>, kind: WorkGraphStoreKind) -> Self {
        Self {
            rows,
            kind,
            newest_reads: AtomicUsize::new(0),
            batch_reads: AtomicUsize::new(0),
            rows_read: AtomicUsize::new(0),
            hold_before_batch: AtomicBool::new(false),
            hold_after_batch: AtomicBool::new(false),
            held: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        }
    }

    /// Wait where a row armed `hold`, until the row releases it.
    async fn wait_where_held(&self, hold: &AtomicBool) {
        if hold.swap(false, Ordering::SeqCst) {
            self.held.notify_one();
            self.release.notified().await;
        }
    }

    fn rows_read(&self) -> usize {
        self.rows_read.load(Ordering::SeqCst)
    }

    fn batch_reads(&self) -> usize {
        self.batch_reads.load(Ordering::SeqCst)
    }

    fn newest_reads(&self) -> usize {
        self.newest_reads.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl WorkGraphStore for JudgedReadsCounted {
    fn kind(&self) -> WorkGraphStoreKind {
        self.kind
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.rows.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.rows
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.rows.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.rows.list_items(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.rows
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.rows.insert_edge(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.rows.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.rows.list_events(filter).await
    }

    async fn list_public_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.batch_reads.fetch_add(1, Ordering::SeqCst);
        self.wait_where_held(&self.hold_before_batch).await;
        let batch = self.rows.list_public_events(filter).await?;
        self.rows_read.fetch_add(batch.len(), Ordering::SeqCst);
        self.wait_where_held(&self.hold_after_batch).await;
        Ok(batch)
    }

    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        self.newest_reads.fetch_add(1, Ordering::SeqCst);
        self.rows.latest_event_seq(filter).await
    }

    fn keeps_audiences(&self) -> bool {
        self.rows.keeps_audiences()
    }
}

/// What the rows of the tail's cursor share: a store that keeps audiences
/// with its reads counted, the host's own value over its rows (every
/// audience, and the right to set `finance`), a tail over the counted store
/// that is active and has made its first poll, and the hub's subscriber.
/// The ledger is empty when the tail takes its place in it.
struct TailOverCountedReads {
    counted: Arc<JudgedReadsCounted>,
    host: WorkGraphService,
    finance: meerkat::WorkAudience,
    task: tokio::task::JoinHandle<()>,
    facts: tokio::sync::broadcast::Receiver<meerkat_meta::UnifiedEvent>,
}

impl TailOverCountedReads {
    /// Over a store that answers the memory store's kind, as a store that
    /// wraps a built-in one does.
    async fn ready() -> Self {
        Self::ready_over_a_store_of_kind(WorkGraphStoreKind::Memory).await
    }

    async fn ready_over_a_store_of_kind(kind: WorkGraphStoreKind) -> Self {
        let rows = store_that_keeps_audiences().await;
        let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
        let host = WorkGraphService::with_scope(
            Arc::clone(&rows),
            CURSOR_ROWS_REALM,
            WorkNamespace::default(),
        )
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
        let counted = Arc::new(JudgedReadsCounted::over(rows, kind));
        let hub = WorkGraphFactHub::with_capacity(64);
        let task =
            spawn_workgraph_fact_tail(counted_service(&counted), hub.clone(), tail_options());
        let facts = hub.subscribe();
        hub.wait_for_tail_ready().await;
        Self {
            counted,
            host,
            finance,
            task,
            facts,
        }
    }

    /// The public events the ledger of the rows' realm holds.
    async fn public_events(&self) -> usize {
        self.counted
            .rows
            .list_public_events(WorkGraphEventFilter {
                realm_id: Some(CURSOR_ROWS_REALM.to_string()),
                namespace: Some(WorkNamespace::default()),
                all_namespaces: false,
                after_seq: None,
                limit: None,
            })
            .await
            .expect("the ledger's public events")
            .len()
    }

    /// Let the tail make `polls` more polls.
    async fn polls(&self, polls: u32) {
        tokio::time::sleep(tail_options().poll_interval * polls + Duration::from_millis(500)).await;
    }

    async fn stop(self) -> Arc<JudgedReadsCounted> {
        self.task.abort();
        let _ = self.task.await;
        self.counted
    }
}

/// A WorkGraph value over the counted store, in the realm of its rows.
fn counted_service(counted: &Arc<JudgedReadsCounted>) -> WorkGraphService {
    let store: Arc<dyn WorkGraphStore> = Arc::clone(counted) as Arc<dyn WorkGraphStore>;
    WorkGraphService::with_scope(store, CURSOR_ROWS_REALM, WorkNamespace::default())
}

/// The item the next fact the hub hands its subscriber names.
async fn next_fact_item(
    facts: &mut tokio::sync::broadcast::Receiver<meerkat_meta::UnifiedEvent>,
) -> String {
    let read = async {
        loop {
            let meerkat_meta::UnifiedEvent::Module(module) =
                facts.recv().await.expect("a fact event")
            else {
                continue;
            };
            if module.event_type != WORKGRAPH_FACT_EVENT_TYPE {
                continue;
            }
            if let Some(item) = module.payload["item_id"].as_str() {
                return item.to_string();
            }
        }
    };
    tokio::time::timeout(Duration::from_mins(2), read)
        .await
        .expect("a fact reaches the hub's subscriber")
}

/// `item` with a new title: one more event of the item.
async fn retitled(host: &WorkGraphService, item: WorkItem, title: String) -> WorkItem {
    let request: meerkat::UpdateWorkItemRequest = serde_json::from_value(json!({
        "id": item.id,
        "expected_revision": item.revision,
        "title": title,
    }))
    .expect("an update request");
    host.update(request).await.expect("the item, retitled")
}

/// A tail over a store that keeps audiences does not read again, at each
/// poll, the events it does not send.
///
/// Forty writes go to an item that is confidential to a named audience and
/// none to an item with no audience, and the tail then polls five times.
/// The store hands the tail's judged read those events once: the first poll
/// passes over them and leaves the tail's cursor at the ledger's newest
/// sequence, and the four polls after it are handed nothing.
///
/// The rule the tail had before, each poll from the last event it sent, is
/// then replayed by hand over the same rows through the tail's own read
/// ([`poll_workgraph_facts`]): it is handed all of them at each of its five
/// polls.
#[tokio::test(start_paused = true)]
async fn a_tail_does_not_read_again_at_each_poll_the_events_it_does_not_send() {
    const CONFIDENTIAL_WRITES: usize = 40;
    const POLLS: usize = 5;

    let mut tail = TailOverCountedReads::ready().await;
    let (batches_at_rest, newest_at_rest) =
        (tail.counted.batch_reads(), tail.counted.newest_reads());
    assert_eq!(
        tail.counted.rows_read(),
        0,
        "an empty ledger hands the tail no row"
    );

    let mut item = tail
        .host
        .create_with_audience(item_titled("confidential to finance"), tail.finance.clone())
        .await
        .expect("an item confidential to the audience");
    for revision in 1..CONFIDENTIAL_WRITES {
        item = retitled(
            &tail.host,
            item,
            format!("confidential to finance, revision {revision}"),
        )
        .await;
    }
    let not_sent = tail.public_events().await;
    assert_eq!(
        not_sent, CONFIDENTIAL_WRITES,
        "each write to the confidential item is one event of the ledger"
    );

    tail.polls(u32::try_from(POLLS).expect("a small count"))
        .await;
    assert!(
        tail.facts.try_recv().is_err(),
        "no fact of an item with an audience is sent"
    );
    assert_eq!(
        tail.counted.batch_reads() - batches_at_rest,
        POLLS,
        "the tail polled five times"
    );
    assert_eq!(
        tail.counted.newest_reads() - newest_at_rest,
        POLLS,
        "it read the ledger's newest sequence once before each poll"
    );
    assert_eq!(
        tail.counted.rows_read(),
        not_sent,
        "over five polls the store handed the tail the events it does not send once"
    );
    let counted = tail.stop().await;

    // The rule the tail had before: each poll reads on from the last event
    // it sent. The tail took its place in an empty ledger and sent nothing.
    let replayed = counted_service(&counted)
        .with_audience_grant(meerkat::WorkGraphAudienceGrant::outside_every_audience());
    let mut cursor = None;
    for _ in 0..POLLS {
        let page = poll_workgraph_facts(&replayed, cursor, tail_options().page_limit)
            .await
            .expect("a poll by the earlier rule");
        assert!(page.is_empty(), "nothing is sent by either rule");
        cursor = page.next_after_seq;
    }
    assert_eq!(
        counted.rows_read() - not_sent,
        POLLS * not_sent,
        "by the earlier rule the store hands over the same events at every poll"
    );
}

/// A tail over a host's own store that keeps audiences keeps the page's own
/// cursor and never reads a newest sequence: such a store promises nothing
/// of the order its events are committed in, so its tail does not move past
/// an event it was not handed. Its poll therefore reads again, at each
/// poll, the events written since the last event it sent.
///
/// The forty writes and the five polls of the row above, over the same
/// kind of rows behind a store that answers `Custom`: the newest sequence
/// is read at no time, and the store hands the tail the forty events at
/// each of the five polls.
#[tokio::test(start_paused = true)]
async fn a_tail_over_a_hosts_own_store_keeps_the_pages_cursor_and_reads_no_newest_sequence() {
    const CONFIDENTIAL_WRITES: usize = 40;
    const POLLS: usize = 5;

    let mut tail =
        TailOverCountedReads::ready_over_a_store_of_kind(WorkGraphStoreKind::Custom).await;
    assert_eq!(
        (tail.counted.newest_reads(), tail.counted.rows_read()),
        (0, 0),
        "the tail took its place in an empty ledger without reading a newest sequence"
    );

    let mut item = tail
        .host
        .create_with_audience(item_titled("confidential to finance"), tail.finance.clone())
        .await
        .expect("an item confidential to the audience");
    for revision in 1..CONFIDENTIAL_WRITES {
        item = retitled(
            &tail.host,
            item,
            format!("confidential to finance, revision {revision}"),
        )
        .await;
    }
    let not_sent = tail.public_events().await;
    assert_eq!(
        not_sent, CONFIDENTIAL_WRITES,
        "each write to the confidential item is one event of the ledger"
    );

    tail.polls(u32::try_from(POLLS).expect("a small count"))
        .await;
    assert!(
        tail.facts.try_recv().is_err(),
        "no fact of an item with an audience is sent"
    );
    assert_eq!(
        tail.counted.newest_reads(),
        0,
        "a host's own store is never asked for its newest sequence"
    );
    assert_eq!(
        tail.counted.rows_read(),
        POLLS * not_sent,
        "each of the five polls is handed again the events the tail does not send"
    );
    tail.stop().await;
}

/// Nothing the tail sends is skipped by its cursor. An event of an item
/// with no audience that is committed between the tail's read of the
/// ledger's newest sequence and its read of the page is sent in that poll
/// or in the next, once.
///
/// The first event is committed before the page reads its rows: the page
/// holds it and it is sent in that poll. The second is committed after the
/// page read its rows and before the cursor moves: the newest sequence was
/// read before it, so the cursor stays below it and the next poll sends it.
/// A cursor that took the newest sequence after the page would pass it.
///
/// The ledger holds one event before the two reads, so the newest sequence
/// read before the first page is below the page's last event: a cursor
/// taken as that sequence alone would send the page's event again.
#[tokio::test(start_paused = true)]
async fn an_event_committed_between_the_tails_two_reads_is_sent_in_that_poll_or_the_next() {
    let mut tail = TailOverCountedReads::ready().await;

    let already_there = tail
        .host
        .create(item_titled("open, written before the two reads"))
        .await
        .expect("an item with no audience");
    assert_eq!(
        next_fact_item(&mut tail.facts).await,
        already_there.id.to_string(),
        "the fact of an item written between two polls is sent"
    );

    tail.counted.hold_before_batch.store(true, Ordering::SeqCst);
    tail.counted.held.notified().await;
    let before_the_page = tail
        .host
        .create(item_titled("open, committed before the page read its rows"))
        .await
        .expect("an item with no audience");
    tail.counted.release.notify_one();
    assert_eq!(
        next_fact_item(&mut tail.facts).await,
        before_the_page.id.to_string(),
        "an event committed before the page read its rows is sent in that poll"
    );

    tail.counted.hold_after_batch.store(true, Ordering::SeqCst);
    tail.counted.held.notified().await;
    let after_the_page = tail
        .host
        .create(item_titled("open, committed after the page read its rows"))
        .await
        .expect("an item with no audience");
    tail.counted.release.notify_one();
    assert_eq!(
        next_fact_item(&mut tail.facts).await,
        after_the_page.id.to_string(),
        "an event committed after the page read its rows is sent in the next poll"
    );

    tail.polls(3).await;
    assert!(
        tail.facts.try_recv().is_err(),
        "each of the three facts is sent once"
    );
    tail.stop().await;
}

/// The mirror of the row above: an event the tail does not send, committed
/// between its two reads, is not read at every poll. It is passed over in
/// the poll it was committed in and once more in the next, and in none
/// after that. The newest sequence was read before the event was committed,
/// so the cursor stays below it for one more poll: that is the price of
/// never passing an event the tail would send.
#[tokio::test(start_paused = true)]
async fn an_event_the_tail_does_not_send_committed_between_its_two_reads_is_read_twice_and_not_again()
 {
    let mut tail = TailOverCountedReads::ready().await;

    tail.counted.hold_before_batch.store(true, Ordering::SeqCst);
    tail.counted.held.notified().await;
    tail.host
        .create_with_audience(
            item_titled("confidential, committed between the two reads"),
            tail.finance.clone(),
        )
        .await
        .expect("an item confidential to the audience");
    let not_sent = tail.public_events().await;
    tail.counted.release.notify_one();

    tail.polls(5).await;
    assert!(
        tail.facts.try_recv().is_err(),
        "no fact of an item with an audience is sent"
    );
    assert_eq!(
        tail.counted.rows_read(),
        2 * not_sent,
        "the event is handed to the tail in the poll it was committed in and in the next, and \
         in none of the four after"
    );
    tail.stop().await;
}

/// A full page moves the tail's cursor to the page's own last event and no
/// further, as it always did. Events the tail sends lie between that event
/// and the ledger's newest sequence, and the polls after it send them.
///
/// Forty items with no audience are written between two polls of a tail
/// whose page holds thirty-two. The fact of each reaches the subscriber,
/// once and in the order written. A cursor moved to the newest sequence
/// behind a full page would pass the last eight.
#[tokio::test(start_paused = true)]
async fn a_full_page_leaves_the_events_behind_it_to_the_polls_after_it() {
    let mut tail = TailOverCountedReads::ready().await;

    let mut written = Vec::new();
    for item in 0..tail_options().page_limit + 8 {
        let item = tail
            .host
            .create(item_titled(&format!("open, item {item}")))
            .await
            .expect("an item with no audience");
        written.push(item.id.to_string());
    }

    let mut sent = Vec::new();
    while sent.len() < written.len() {
        sent.push(next_fact_item(&mut tail.facts).await);
    }
    assert_eq!(
        sent, written,
        "the fact of every item written reaches the subscriber, in the order written"
    );

    tail.polls(3).await;
    assert!(tail.facts.try_recv().is_err(), "each fact is sent once");
    tail.stop().await;
}
