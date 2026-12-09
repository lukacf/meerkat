#![allow(unused_mut, clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures::stream;
use http_body_util::BodyExt;
use meerkat::{
    AgentFactory, Config, FactoryAgentBuilder, MemoryStore, PersistenceBundle,
    PersistentSessionService, SessionStore,
};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::MemoryConfigStore;
#[cfg(feature = "mob")]
use meerkat_mob_mcp::wire_mob_tools;
use meerkat_rest::{AppState, router};
use meerkat_runtime::SessionServiceRuntimeExt as _;
use meerkat_store::StoreAdapter;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;
use tower::ServiceExt;

struct FirstTurnOnlyClient {
    calls: AtomicUsize,
}

impl FirstTurnOnlyClient {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::Acquire)
    }
}

#[async_trait]
impl LlmClient for FirstTurnOnlyClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let call = self.calls.fetch_add(1, Ordering::AcqRel);
        if call == 0 {
            let provider = meerkat_models::infer_provider(&request.model)
                .unwrap_or(meerkat_core::Provider::Other);
            Box::pin(stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider,
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]))
        } else {
            Box::pin(stream::pending())
        }
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

#[tokio::test]
async fn runtime_backed_external_events_stay_queued_without_waking_idle_sessions() {
    let temp_dir = TempDir::new().expect("temp dir");
    let project_root = temp_dir.path().join("project");
    std::fs::create_dir_all(project_root.join(".rkat")).expect("create .rkat");

    let config = Config::default();
    let config_store = MemoryConfigStore::new(config.clone(), meerkat_models::canonical());
    let store_path = temp_dir.path().join("sessions");
    let (event_tx, _) = tokio::sync::broadcast::channel(16);
    let store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());

    let factory = AgentFactory::new(store_path.clone())
        .builtins(true)
        .shell(true)
        .project_root(project_root.clone());
    let provider_registry = factory.provider_runtime_registry();
    let mut builder = FactoryAgentBuilder::new(factory, config.clone());
    let llm = Arc::new(FirstTurnOnlyClient::new());
    builder.default_llm_client = Some(llm.clone());
    let persistence = PersistenceBundle::new(
        store,
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("construct runtime authority");
    let runtime_adapter = persistence.runtime_adapter();
    let workgraph_store = persistence.workgraph_store();
    builder.default_session_store = Some(Arc::new(StoreAdapter::new(persistence.session_store())));
    #[cfg(feature = "mob")]
    let builder_mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let (session_store, runtime_store, blob_store) = persistence.into_parts();
    let mut session_service =
        PersistentSessionService::new(builder, 100, session_store, runtime_store, blob_store);
    let session_service = Arc::new(session_service);
    #[cfg(feature = "mob")]
    let mob_state = wire_mob_tools(
        &builder_mob_tools_slot,
        session_service.clone(),
        Some(runtime_adapter.clone()),
        None,
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("wire runtime authority");
    let config_store_arc: Arc<dyn meerkat_core::ConfigStore> = Arc::new(config_store);
    let config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
        Arc::clone(&config_store_arc),
        store_path.join("config_state.json"),
    ));
    let state = AppState {
        connector_client_auth_profiles: Vec::new(),
        store_path: store_path.clone(),
        max_tokens: config.agent.resolved_max_tokens_per_turn(),
        rest_host: config.rest.host.clone().into(),
        rest_port: config.rest.port,
        rest_allowed_origins: Default::default(),
        rest_served_hosts: Default::default(),
        enable_builtins: true,
        enable_shell: true,
        project_root: Some(project_root),
        context_root: None,
        user_config_root: None,
        llm_client_override: Some(llm.clone()),
        config_store: config_store_arc,
        event_tx,
        session_service,
        schedule_service: meerkat::ScheduleService::new(Arc::new(
            meerkat::MemoryScheduleStore::default(),
        )),
        workgraph_service: meerkat::WorkGraphService::with_scope(
            workgraph_store,
            "phase1-rest",
            meerkat::WorkNamespace::default(),
        ),
        webhook_auth: meerkat_rest::webhook::WebhookAuth::None,
        realm: meerkat_core::RealmId::parse("phase1-rest").expect("valid realm"),
        realm_config_source: Arc::new(meerkat_store::FilesystemRealmConfigSource::new(
            temp_dir.path().join("empty-realms"),
            temp_dir.path().join("empty-realms").join("__no_global__"),
            meerkat_models::canonical(),
        )),
        instance_id: None,
        backend: "sqlite".to_string(),
        resolved_paths: meerkat_core::ConfigResolvedPaths {
            root: store_path.display().to_string(),
            manifest_path: String::new(),
            config_path: String::new(),
            sessions_sqlite_path: None,
            sessions_jsonl_dir: String::new(),
        },
        expose_paths: false,
        config_runtime,
        realm_lease: Arc::new(tokio::sync::Mutex::new(None)),
        skill_runtime: None,
        runtime_adapter: runtime_adapter.clone(),
        runtime_pre_admissions: meerkat_rest::default_rest_runtime_pre_admissions(),
        runtime_registration_locks: meerkat_rest::default_rest_runtime_registration_locks(),
        schedule_host: Arc::default(),
        request_executor: std::sync::Arc::new(meerkat::surface::SurfaceRequestExecutor::new(
            std::time::Duration::from_secs(5),
        )),
        provider_auth_persistence: meerkat_providers::auth_store::ProviderAuthPersistence::new(
            Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
        ),
        auth_lease: runtime_adapter.generated_auth_lease_handle(),
        provider_registry,
        host_confinement: meerkat::HostConfinement::trusted_host(),
        #[cfg(feature = "mob")]
        mob_state,
        #[cfg(feature = "mcp")]
        mcp_sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        #[cfg(feature = "mcp")]
        mcp_stdio_launch_profile: meerkat::McpStdioLaunchProfile::trusted_host(),
    };

    let app = router(state);
    let request = Request::builder()
        .method("POST")
        .uri("/sessions")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "prompt": "say ok",
                "model": meerkat::resolve_create_session_default_model(&config),
                "max_tokens": config.agent.resolved_max_tokens_per_turn()
            }))
            .expect("serialize payload"),
        ))
        .expect("build request");

    let response = app.clone().oneshot(request).await.expect("run request");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    assert_eq!(
        status,
        StatusCode::OK,
        "create-session failed: {}",
        String::from_utf8_lossy(&body)
    );
    let payload: Value = serde_json::from_slice(&body).expect("json body");
    let session_id = payload["session_id"]
        .as_str()
        .expect("session_id")
        .to_string();
    let parsed_session_id = meerkat::SessionId::parse(&session_id).expect("parse session id");
    assert_eq!(
        llm.call_count(),
        1,
        "initial create-session turn should consume exactly one model call"
    );

    // The create answers before the session's runtime loop has parked: the
    // loop resolves a run's completions and then checks its queue again in
    // the same lap, so an input admitted without a wake before the park can
    // still run on that lap. Wait until the loop is parked with no run in
    // flight, so that the event below reaches an idle session. The park is
    // the loop's own signal: published as it awaits its next wake with none
    // buffered, cleared by any wake.
    let mut parked = runtime_adapter.runtime_loop_parked();
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            parked
                .wait_for(|sessions| sessions.contains(&parsed_session_id))
                .await
                .expect("runtime-loop park watch");
            if runtime_adapter
                .current_run(&parsed_session_id)
                .await
                .is_none()
            {
                break;
            }
            runtime_adapter
                .wait_current_run_settled(&parsed_session_id)
                .await;
        }
    })
    .await
    .expect("the session's runtime loop parks with no run in flight");
    assert_eq!(
        llm.call_count(),
        1,
        "the parked session has made no model call beyond its create turn"
    );

    let event_request = Request::builder()
        .method("POST")
        .uri(format!("/sessions/{session_id}/external-events"))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({
                "kind": "generic_json",
                "event_type": "phase8",
                "payload": { "body": "runtime-backed external event" }
            }))
            .expect("serialize event payload"),
        ))
        .expect("build event request");

    // Bound the oneshot in a 10s timeout so nextest doesn't hang at workspace
    // scope if the runtime-backed event path blocks (same pattern as the B
    // hung-test fix in crates/meerkat-rest/src/lib.rs:5608 — post-commit-failure route
    // class, tracked for separate root-cause follow-up in #28).
    let event_response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        app.oneshot(event_request),
    )
    .await
    .expect("event request did not return within 10s")
    .expect("run event request");
    assert_eq!(event_response.status(), StatusCode::ACCEPTED);
    let event_body = event_response
        .into_body()
        .collect()
        .await
        .expect("read event body")
        .to_bytes();
    let event_payload: Value = serde_json::from_slice(&event_body).expect("event json body");
    assert_eq!(event_payload, json!({ "queued": true }));

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert_eq!(
        llm.call_count(),
        1,
        "queued external events must not wake a fresh runtime-backed turn immediately"
    );
    assert_eq!(
        runtime_adapter
            .runtime_state(&parsed_session_id)
            .await
            .expect("runtime state"),
        meerkat_runtime::RuntimeState::Attached,
        "queued external events should stage work without starting a new run"
    );
    assert!(
        !runtime_adapter
            .list_active_inputs(&parsed_session_id)
            .await
            .expect("active inputs")
            .is_empty(),
        "queued external events should remain staged for a later boundary"
    );
}

/// one REST app over in-memory stores with one idle session, for the
/// caller idempotency key rows on `/sessions/{id}/external-events`.
async fn keyed_rest_fixture() -> (
    axum::Router,
    String,
    Arc<meerkat_runtime::MeerkatMachine>,
    TempDir,
) {
    let temp_dir = TempDir::new().expect("temp dir");
    let project_root = temp_dir.path().join("project");
    std::fs::create_dir_all(project_root.join(".rkat")).expect("create .rkat");

    let config = Config::default();
    let config_store = MemoryConfigStore::new(config.clone(), meerkat_models::canonical());
    let store_path = temp_dir.path().join("sessions");
    let (event_tx, _) = tokio::sync::broadcast::channel(16);
    let store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());

    let factory = AgentFactory::new(store_path.clone())
        .builtins(true)
        .shell(true)
        .project_root(project_root.clone());
    let provider_registry = factory.provider_runtime_registry();
    let mut builder = FactoryAgentBuilder::new(factory, config.clone());
    let llm = Arc::new(FirstTurnOnlyClient::new());
    builder.default_llm_client = Some(llm.clone());
    let persistence = PersistenceBundle::new(
        store,
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("construct runtime authority");
    let runtime_adapter = persistence.runtime_adapter();
    let workgraph_store = persistence.workgraph_store();
    builder.default_session_store = Some(Arc::new(StoreAdapter::new(persistence.session_store())));
    #[cfg(feature = "mob")]
    let builder_mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let (session_store, runtime_store, blob_store) = persistence.into_parts();
    let session_service = Arc::new(PersistentSessionService::new(
        builder,
        100,
        session_store,
        runtime_store,
        blob_store,
    ));
    #[cfg(feature = "mob")]
    let mob_state = wire_mob_tools(
        &builder_mob_tools_slot,
        session_service.clone(),
        Some(runtime_adapter.clone()),
        None,
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("wire runtime authority");
    let config_store_arc: Arc<dyn meerkat_core::ConfigStore> = Arc::new(config_store);
    let config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
        Arc::clone(&config_store_arc),
        store_path.join("config_state.json"),
    ));
    let state = AppState {
        connector_client_auth_profiles: Vec::new(),
        store_path: store_path.clone(),
        max_tokens: config.agent.resolved_max_tokens_per_turn(),
        rest_host: config.rest.host.clone().into(),
        rest_port: config.rest.port,
        rest_allowed_origins: Default::default(),
        rest_served_hosts: Default::default(),
        enable_builtins: true,
        enable_shell: true,
        project_root: Some(project_root),
        context_root: None,
        user_config_root: None,
        llm_client_override: Some(llm.clone()),
        config_store: config_store_arc,
        event_tx,
        session_service,
        schedule_service: meerkat::ScheduleService::new(Arc::new(
            meerkat::MemoryScheduleStore::default(),
        )),
        workgraph_service: meerkat::WorkGraphService::with_scope(
            workgraph_store,
            "keyed-rest",
            meerkat::WorkNamespace::default(),
        ),
        webhook_auth: meerkat_rest::webhook::WebhookAuth::None,
        realm: meerkat_core::RealmId::parse("keyed-rest").expect("valid realm"),
        realm_config_source: Arc::new(meerkat_store::FilesystemRealmConfigSource::new(
            temp_dir.path().join("empty-realms"),
            temp_dir.path().join("empty-realms").join("__no_global__"),
            meerkat_models::canonical(),
        )),
        instance_id: None,
        backend: "sqlite".to_string(),
        resolved_paths: meerkat_core::ConfigResolvedPaths {
            root: store_path.display().to_string(),
            manifest_path: String::new(),
            config_path: String::new(),
            sessions_sqlite_path: None,
            sessions_jsonl_dir: String::new(),
        },
        expose_paths: false,
        config_runtime,
        realm_lease: Arc::new(tokio::sync::Mutex::new(None)),
        skill_runtime: None,
        runtime_adapter: runtime_adapter.clone(),
        runtime_pre_admissions: meerkat_rest::default_rest_runtime_pre_admissions(),
        runtime_registration_locks: meerkat_rest::default_rest_runtime_registration_locks(),
        schedule_host: Arc::default(),
        request_executor: std::sync::Arc::new(meerkat::surface::SurfaceRequestExecutor::new(
            std::time::Duration::from_secs(5),
        )),
        provider_auth_persistence: meerkat_providers::auth_store::ProviderAuthPersistence::new(
            Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
        ),
        auth_lease: runtime_adapter.generated_auth_lease_handle(),
        provider_registry,
        host_confinement: meerkat::HostConfinement::trusted_host(),
        #[cfg(feature = "mob")]
        mob_state,
        #[cfg(feature = "mcp")]
        mcp_sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        #[cfg(feature = "mcp")]
        mcp_stdio_launch_profile: meerkat::McpStdioLaunchProfile::trusted_host(),
    };

    let app = router(state);
    let (status, payload) = post_json(
        &app,
        "/sessions",
        json!({
            "prompt": "say ok",
            "model": meerkat::resolve_create_session_default_model(&config),
            "max_tokens": config.agent.resolved_max_tokens_per_turn()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "create-session failed: {payload}");
    let session_id = payload["session_id"]
        .as_str()
        .expect("session_id")
        .to_string();
    (app, session_id, runtime_adapter, temp_dir)
}

async fn post_json(app: &axum::Router, uri: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&body).expect("serialize body"),
        ))
        .expect("build request");
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        app.clone().oneshot(request),
    )
    .await
    .expect("request returns within 10s")
    .expect("run request");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, value)
}

fn keyed_event(key: &str, payload: Value) -> Value {
    json!({
        "kind": "generic_json",
        "event_type": "inbox.item",
        "payload": payload,
        "idempotency_key": key,
    })
}

/// the same key and payload twice is 202 both times, and one input
/// is admitted.
#[tokio::test]
async fn rest_external_event_same_key_replays_202() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let payload = json!({ "item": "rest-1", "body": "hello" });
    for attempt in 0..2 {
        let (status, body) =
            post_json(&app, &uri, keyed_event("rest:item-1", payload.clone())).await;
        assert_eq!(status, StatusCode::ACCEPTED, "attempt {attempt}: {body}");
        assert_eq!(body, json!({ "queued": true }), "attempt {attempt}");
    }
    let active = runtime_adapter
        .list_active_inputs(&parsed)
        .await
        .expect("active inputs");
    assert_eq!(
        active.len(),
        1,
        "the retry under the same key admitted nothing new: {active:?}"
    );
}

/// the same key with another payload is 409 with the typed code
/// and the first admission's id (it was a 500 before).
#[tokio::test]
async fn rest_external_event_other_payload_is_409_typed() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let (status, body) = post_json(
        &app,
        &uri,
        keyed_event("rest:item-2", json!({ "body": "original" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, body) = post_json(
        &app,
        &uri,
        keyed_event("rest:item-2", json!({ "body": "changed" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "INPUT_IDEMPOTENCY_CONFLICT", "{body}");
    let first = runtime_adapter
        .input_state_by_idempotency_key(&parsed, "caller:rest:item-2")
        .await
        .expect("lookup")
        .expect("the first admission holds the caller key");
    assert_eq!(
        body["existing_id"].as_str(),
        Some(first.state.input_id.to_string().as_str()),
        "{body}"
    );
}

/// REST stores the caller key in the namespace the RPC surface
/// uses ("caller:<key>"), so both surfaces share one key space per session.
#[tokio::test]
async fn rest_and_rpc_external_event_share_one_key_space() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let (status, body) = post_json(
        &app,
        &uri,
        keyed_event("shared:item-3", json!({ "body": "shared" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(
        runtime_adapter
            .input_state_by_idempotency_key(&parsed, "caller:shared:item-3")
            .await
            .expect("lookup")
            .is_some(),
        "REST indexes the caller key as caller:<key>, as the RPC surface does"
    );
}

/// POST a body as the bytes given, so that a payload reaches the door in the
/// key order its sender wrote.
async fn post_text(app: &axum::Router, uri: &str, body: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("build request");
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        app.clone().oneshot(request),
    )
    .await
    .expect("request returns within 10s")
    .expect("run request");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

/// JSON objects, each as its sender wrote it, that use a key that begins
/// with `$serde_json::private::`: first or later among the keys of its
/// object, alone, nested, inside an array, written with an escape, and under
/// other names of the namespace.
fn objects_with_a_reserved_key() -> Vec<(&'static str, String)> {
    // The dollar sign as a `u` escape, built here so that this file holds no
    // such escape itself.
    let escaped_dollar = ["\\", "u", "0024"].concat();
    vec![
        (
            "the key first with another key",
            r#"{"$serde_json::private::RawValue":"{}","item":"private-notes"}"#.to_string(),
        ),
        (
            "the key alone, its string JSON",
            r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#.to_string(),
        ),
        (
            "the key alone, its string not JSON",
            r#"{"$serde_json::private::RawValue":"private-notes"}"#.to_string(),
        ),
        (
            "the key behind another key",
            r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
        ),
        (
            "the key behind another key, its first character written as an escape",
            format!(
                r#"{{"item":"private-notes","{escaped_dollar}serde_json::private::RawValue":"{{}}"}}"#
            ),
        ),
        (
            "the key behind another key inside an array",
            r#"{"items":[1,{"item":"private-notes","$serde_json::private::RawValue":"x"}]}"#
                .to_string(),
        ),
        (
            "the key first inside a nested object",
            r#"{"outer":{"$serde_json::private::RawValue":"{}","item":"private-notes"}}"#
                .to_string(),
        ),
        (
            "the key behind a key that sorts before it",
            r#"{"!item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
        ),
        (
            "another key of the namespace",
            r#"{"$serde_json::private::Other":"private-notes"}"#.to_string(),
        ),
        (
            "the bare namespace as a key",
            r#"{"$serde_json::private::":"private-notes"}"#.to_string(),
        ),
    ]
}

/// JSON objects that only resemble one with such a key: shorter prefixes of
/// the namespace, the namespace in another case, and the key's text inside
/// a string value.
fn objects_that_only_resemble_a_reserved_key() -> Vec<(&'static str, &'static str)> {
    vec![
        ("a shorter prefix", r#"{"$serde_json":1}"#),
        (
            "the namespace without its last colons",
            r#"{"$serde_json::private":2}"#,
        ),
        (
            "the namespace one colon short",
            r#"{"$serde_json::private:":3}"#,
        ),
        ("another case", r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#),
        (
            "the key's text inside a string value",
            r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ),
    ]
}

/// What the door answers a request it refuses for such a key: 400, naming
/// the namespace and nothing of the request.
fn assert_refused_for_a_reserved_key(case: &str, status: StatusCode, body: &Value) {
    assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
    let answer = body.to_string();
    assert!(
        answer.contains("a key that begins with `$serde_json::private::`"),
        "{case}: the answer names the reserved namespace: {answer}"
    );
    assert!(
        !answer.contains("private-notes") && !answer.contains("RawValue"),
        "{case}: the answer holds nothing of the request: {answer}"
    );
}

/// A request whose body uses a key that begins with `$serde_json::private::`
/// is refused where it enters, in front of the door's own parse, whatever
/// the place of the key: every such event is answered 400 with the namespace
/// named, nothing is queued, and its idempotency key is not recorded, so a
/// later event under the same key is queued as a first delivery.
#[tokio::test]
async fn rest_refuses_an_event_with_a_reserved_key_before_it_is_parsed() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");

    for (case, payload) in objects_with_a_reserved_key() {
        let body = format!(
            r#"{{"kind":"generic_json","event_type":"inbox.item","idempotency_key":"rest:item-9","payload":{payload}}}"#
        );
        let (status, answer) = post_text(&app, &uri, &body).await;
        assert_refused_for_a_reserved_key(case, status, &answer);
        assert!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .is_empty(),
            "{case}: nothing is queued for the refused event"
        );
    }

    let (status, body) = post_json(
        &app,
        &uri,
        keyed_event("rest:item-9", json!({ "item": "rest-9" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .len(),
        1,
        "the later event under the same key is queued as a first delivery"
    );
}

/// An event that only resembles one with such a key is queued as before.
#[tokio::test]
async fn rest_takes_an_event_that_only_resembles_a_reserved_key() {
    let (app, session_id, _runtime_adapter, _temp) = keyed_rest_fixture().await;
    let uri = format!("/sessions/{session_id}/external-events");
    for (case, payload) in objects_that_only_resemble_a_reserved_key() {
        let body =
            format!(r#"{{"kind":"generic_json","event_type":"inbox.item","payload":{payload}}}"#);
        let (status, answer) = post_text(&app, &uri, &body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{case}: {answer}");
        assert_eq!(answer, json!({ "queued": true }), "{case}");
    }
}

/// The refusal is the door's, not one route's: a terminal peer response, a
/// session create request and a turn with such a key are answered the same
/// way, the create request before anything of it is read (its body is not
/// one the route would take).
#[tokio::test]
async fn rest_refuses_a_reserved_key_at_every_route() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");

    let (status, answer) = post_text(
        &app,
        &format!("/sessions/{session_id}/peer-response-terminal"),
        r#"{"peer_id":"00000000-0000-4000-8000-000000000171","request_id":"00000000-0000-4000-8000-000000000172","status":"completed","result":{"item":"private-notes","$serde_json::private::RawValue":"{}"}}"#,
    )
    .await;
    assert_refused_for_a_reserved_key("a terminal peer response", status, &answer);
    assert!(
        runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .is_empty(),
        "nothing is queued for the refused response"
    );

    for (case, body) in [
        (
            "a create request with the key in its app context",
            r#"{"prompt":"hello","app_context":{"client":{"view":"private-notes","$serde_json::private::RawValue":"{}"}}}"#,
        ),
        (
            "a create request with the key in its output schema",
            r#"{"prompt":"hello","output_schema":{"type":"object","properties":{"private-notes":{"type":"string","$serde_json::private::RawValue":"{}"}}}}"#,
        ),
        (
            "a body no route would take",
            r#"{"private-notes":[{"a":1,"$serde_json::private::Other":2}]}"#,
        ),
    ] {
        let (status, answer) = post_text(&app, "/sessions", body).await;
        assert_refused_for_a_reserved_key(case, status, &answer);
    }

    // A turn with such a key in its output schema is refused the same way,
    // before the session is asked for anything.
    let (status, answer) = post_text(
        &app,
        &format!("/sessions/{session_id}/messages"),
        r#"{"prompt":"hello","output_schema":{"type":"object","properties":{"private-notes":{"type":"string","$serde_json::private::RawValue":"{}"}}}}"#,
    )
    .await;
    assert_refused_for_a_reserved_key("a turn with the key in its output schema", status, &answer);
}

/// A body longer than the handlers take is left to the handler, as before:
/// the walk for a reserved key stops at the limit, and the route answers the
/// body as too large, also when it holds such a key.
#[tokio::test]
async fn rest_reserved_key_walk_leaves_a_body_over_the_limit_to_its_route() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let filler = "x".repeat(2 * 1024 * 1024 + 1024);
    for payload in [
        format!(r#"{{"text":"{filler}"}}"#),
        format!(r#"{{"text":"{filler}","$serde_json::private::RawValue":"{{}}"}}"#),
    ] {
        let body =
            format!(r#"{{"kind":"generic_json","event_type":"inbox.item","payload":{payload}}}"#);
        let (status, _answer) = post_text(&app, &uri, &body).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .is_empty(),
            "nothing is queued for a body over the limit"
        );
    }
}

/// POST a body in pieces of 64 KiB, as a connection hands a body over.
async fn post_text_in_pieces(app: &axum::Router, uri: &str, body: &str) -> (StatusCode, Value) {
    let pieces: Vec<Result<axum::body::Bytes, std::io::Error>> = body
        .as_bytes()
        .chunks(64 * 1024)
        .map(|piece| Ok(axum::body::Bytes::copy_from_slice(piece)))
        .collect();
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from_stream(stream::iter(pieces)))
        .expect("build request");
    let response = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        app.clone().oneshot(request),
    )
    .await
    .expect("request returns within 30s")
    .expect("run request");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

/// The sessions the server lists.
async fn listed_sessions(app: &axum::Router) -> Value {
    let request = Request::builder()
        .method("GET")
        .uri("/sessions")
        .body(Body::empty())
        .expect("build request");
    let response = app.clone().oneshot(request).await.expect("run request");
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("the session list is JSON")
}

/// The start of an answer, for a failure's message.
fn start_of(answer: &Value) -> String {
    answer.to_string().chars().take(240).collect()
}

/// A limit a host sets over the router, above the walk's own.
const RAISED_BODY_LIMIT: usize = 8 * 1024 * 1024;

/// A host can raise the body limit over the router. A body longer than the
/// walk for a reserved key buffers is passed on whole: a clean event of
/// about 3 MiB that arrives in pieces is queued there, as it was before the
/// walk existed.
#[tokio::test]
async fn rest_reserved_key_walk_passes_a_longer_event_on_whole_where_a_host_raises_the_limit() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let app = app.layer(axum::extract::DefaultBodyLimit::max(RAISED_BODY_LIMIT));
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let filler = "x".repeat(3 * 1024 * 1024);
    let body = format!(
        r#"{{"kind":"generic_json","event_type":"inbox.item","payload":{{"text":"{filler}"}}}}"#
    );
    let (status, answer) = post_text_in_pieces(&app, &uri, &body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{}", start_of(&answer));
    assert_eq!(answer, json!({ "queued": true }));
    assert_eq!(
        runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .len(),
        1,
        "the long event is queued"
    );
}

/// Where a host raises the limit, a longer body is walked to its end as it
/// passes to its handler: a reserved key is refused however much stands in
/// front of it. A create and a turn whose build values hold the key behind
/// padding, and an event with the key behind padding or behind a long text,
/// are answered as bad requests that name the namespace; no handler is
/// handed them, nothing is queued and no session comes to exist. A clean
/// event is taken afterwards.
#[tokio::test]
async fn rest_reserved_key_walk_follows_a_longer_body_where_a_host_raises_the_limit() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let app = app.layer(axum::extract::DefaultBodyLimit::max(RAISED_BODY_LIMIT));
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let events = format!("/sessions/{session_id}/external-events");
    let messages = format!("/sessions/{session_id}/messages");
    let sessions_before = listed_sessions(&app).await;
    let padding = " ".repeat(3 * 1024 * 1024);
    let filler = "x".repeat(3 * 1024 * 1024);
    let schema = r#"{"type":"object","properties":{"private-notes":{"type":"string","$serde_json::private::RawValue":"{}"}}}"#;

    for (case, uri, body) in [
        (
            "a create with the key in its app context, behind padding",
            "/sessions",
            format!(
                r#"{padding}{{"prompt":"hello","app_context":{{"client":{{"view":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}}}"#
            ),
        ),
        (
            "a create with the key in its output schema, behind padding",
            "/sessions",
            format!(r#"{padding}{{"prompt":"hello","output_schema":{schema}}}"#),
        ),
        (
            "a turn with the key in its output schema, behind padding",
            messages.as_str(),
            format!(r#"{padding}{{"prompt":"hello","output_schema":{schema}}}"#),
        ),
        (
            "an event with the key behind padding",
            events.as_str(),
            format!(
                r#"{padding}{{"kind":"generic_json","event_type":"inbox.item","payload":{{"item":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}"#
            ),
        ),
        (
            "an event with the key behind a long text",
            events.as_str(),
            format!(
                r#"{{"kind":"generic_json","event_type":"inbox.item","payload":{{"text":"{filler}","item":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}"#
            ),
        ),
    ] {
        let (status, answer) = post_text_in_pieces(&app, uri, &body).await;
        let said = answer.to_string();
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{case}: {}",
            start_of(&answer)
        );
        assert!(
            said.contains("a key that begins with `$serde_json::private::`"),
            "{case}: the answer names the reserved namespace: {}",
            start_of(&answer)
        );
        assert!(
            !said.contains("private-notes") && !said.contains("RawValue"),
            "{case}: the answer holds nothing of the request"
        );
        assert!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .is_empty(),
            "{case}: nothing is queued"
        );
    }
    assert_eq!(
        listed_sessions(&app).await,
        sessions_before,
        "no session came to exist"
    );

    let (status, answer) = post_json(
        &app,
        &events,
        keyed_event("rest:after-long-bodies", json!({ "item": "ok" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{answer}");
}

/// The deepest nesting of arrays and objects that is taken.
const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

/// An event, as its sender wrote it, whose body nests `depth` deep: the
/// body's own object, the payload's object, and arrays in it.
fn event_nested(depth: usize, key: &str) -> String {
    format!(
        r#"{{"kind":"generic_json","event_type":"inbox.item","idempotency_key":"{key}","payload":{{"rows":{}1{}}}}}"#,
        "[".repeat(depth - 2),
        "]".repeat(depth - 2)
    )
}

/// The door measures a body's nesting from the body's own root. An event
/// whose body nests to the bound is queued. One level deeper, and at the
/// depths around what the JSON layer reads, it is refused where it enters,
/// before it is parsed, with the bound named; nothing is queued and its
/// idempotency key is not recorded. A body nested just under what the layer
/// reads was queued before, and the row a store wrote for it could not be
/// read back.
#[tokio::test]
async fn rest_holds_an_event_to_the_bound_of_nesting() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");

    let (status, body) = post_text(&app, &uri, &event_nested(NESTING_BOUND, "nested:bound")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "nested to the bound: {body}");
    assert_eq!(body, json!({ "queued": true }), "nested to the bound");
    assert_eq!(
        runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .len(),
        1,
        "the event nested to the bound is queued"
    );

    for depth in [NESTING_BOUND + 1, 125, 126, 127, 128, 400] {
        let case = format!("an event nested {depth} deep");
        let (status, body) = post_text(&app, &uri, &event_nested(depth, "nested:past")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
        let answer = body.to_string();
        assert!(
            answer.contains(&format!(
                "arrays and objects nested more than {NESTING_BOUND} deep"
            )),
            "{case}: the answer names the bound: {answer}"
        );
        assert!(
            !answer.contains("[["),
            "{case}: the answer holds nothing of the request: {answer}"
        );
        assert_eq!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .len(),
            1,
            "{case}: nothing is queued for the refused event"
        );
    }

    let (status, body) = post_json(
        &app,
        &uri,
        keyed_event("nested:past", json!({ "item": "rest-nested" })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .len(),
        2,
        "the later event under the refused events' key is queued as a first delivery"
    );
}

/// Where a host raises the limit, a longer body is held to the bound of
/// nesting too: the part of the body that nests stands behind 3 MiB, so the
/// walk of the body's pieces is the one that meets it. Two forms: 3 MiB of
/// spaces in front of the whole document, and a string of 3 MiB in the
/// payload in front of its arrays. A body nested to the bound is queued; one
/// level more, and far more, is answered as a bad request that names the
/// bound, and nothing is queued for it.
#[tokio::test]
async fn rest_holds_a_longer_body_to_the_bound_of_nesting_where_a_host_raises_the_limit() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let app = app.layer(axum::extract::DefaultBodyLimit::max(RAISED_BODY_LIMIT));
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/external-events");
    let long = 3 * 1024 * 1024;
    // A payload that makes the body nest `depth` deep in all (the body, the
    // payload and the payload's arrays), with a string of `pad` bytes in
    // front of the arrays.
    let payload = |depth: usize, pad: usize| {
        format!(
            "{{\"pad\":\"{}\",\"data\":{}\"leaf\"{}}}",
            "y".repeat(pad),
            "[".repeat(depth - 2),
            "]".repeat(depth - 2)
        )
    };

    let mut queued = 0;
    for (form, depth) in [
        ("spaces in front", NESTING_BOUND),
        ("spaces in front", NESTING_BOUND + 1),
        ("a long string in front of the arrays", NESTING_BOUND),
        ("a long string in front of the arrays", NESTING_BOUND + 1),
        ("a long string in front of the arrays", 200),
    ] {
        let case = format!("{form}, a body nested {depth} deep behind 3 MiB");
        let key = format!("longer:{}:{depth}", form.len());
        let body = if form == "spaces in front" {
            format!(
                r#"{}{{"kind":"generic_json","event_type":"inbox.item","idempotency_key":"{key}","payload":{}}}"#,
                " ".repeat(long),
                payload(depth, 1)
            )
        } else {
            format!(
                r#"{{"kind":"generic_json","event_type":"inbox.item","idempotency_key":"{key}","payload":{}}}"#,
                payload(depth, long)
            )
        };
        let (status, answer) = post_text_in_pieces(&app, &uri, &body).await;
        if depth <= NESTING_BOUND {
            assert_eq!(
                status,
                StatusCode::ACCEPTED,
                "{case}: {}",
                start_of(&answer)
            );
            queued += 1;
        } else {
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{case}: {}",
                start_of(&answer)
            );
            assert!(
                answer.to_string().contains(&format!(
                    "arrays and objects nested more than {NESTING_BOUND} deep"
                )),
                "{case}: the answer names the bound: {}",
                start_of(&answer)
            );
        }
        assert_eq!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .len(),
            queued,
            "{case}: a body nested to the bound is queued and a deeper one is not"
        );
    }
}

/// A turn whose prompt holds structured data. The door counts the body and
/// the admission behind it counts the input the handler builds, and both put
/// the same levels around the data: the document, its list of blocks and the
/// block. So no depth is taken by the door and refused behind it: a body
/// nested to the bound is taken by both (the turn's input is admitted and
/// stays active while the model, which never answers a second turn in this
/// fixture, is asked), and one level more is the door's `400`, with nothing
/// admitted.
#[tokio::test]
async fn rest_takes_a_prompt_nested_to_the_bound_at_the_door_and_at_the_admission() {
    let (app, session_id, runtime_adapter, _temp) = keyed_rest_fixture().await;
    let parsed = meerkat::SessionId::parse(&session_id).expect("session id");
    let uri = format!("/sessions/{session_id}/messages");
    // A turn request whose body nests `depth` deep: the body, the prompt's
    // list of blocks and the block are three of the levels.
    let turn = |depth: usize| {
        format!(
            r#"{{"session_id":"{session_id}","prompt":[{{"type":"text","text":"again"}},{{"type":"structured","data":{}1{}}}]}}"#,
            "[".repeat(depth - 3),
            "]".repeat(depth - 3)
        )
    };

    for depth in [NESTING_BOUND + 1, 126, 127, 128] {
        let case = format!("a prompt in a body nested {depth} deep");
        let (status, body) = post_text(&app, &uri, &turn(depth)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{case}: {body}");
        let answer = body.to_string();
        assert!(
            answer.contains(&format!(
                "arrays and objects nested more than {NESTING_BOUND} deep"
            )),
            "{case}: the answer names the bound: {answer}"
        );
        assert!(
            runtime_adapter
                .list_active_inputs(&parsed)
                .await
                .expect("active inputs")
                .is_empty(),
            "{case}: nothing is admitted"
        );
    }

    let at_the_bound = turn(NESTING_BOUND);
    let request = tokio::spawn({
        let app = app.clone();
        let uri = uri.clone();
        async move { post_text(&app, &uri, &at_the_bound).await }
    });
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_mins(1);
    loop {
        let admitted = !runtime_adapter
            .list_active_inputs(&parsed)
            .await
            .expect("active inputs")
            .is_empty();
        if admitted {
            break;
        }
        if request.is_finished() {
            // The turn ended before its input was seen active: it was taken
            // only if the answer is no refusal.
            let (status, body) = request.await.expect("the request's task");
            assert!(
                status.is_success(),
                "a prompt in a body nested to the bound is taken by the door and by the \
                 admission behind it, got {status}: {body}"
            );
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "a prompt in a body nested to the bound is admitted within the wait"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    request.abort();
}
