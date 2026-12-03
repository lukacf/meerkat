#![allow(
    unused_mut,
    clippy::redundant_clone,
    clippy::unwrap_used,
    clippy::expect_used
)]

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use futures::stream;
use http_body_util::BodyExt;
use meerkat::{
    AgentFactory, Config, FactoryAgentBuilder, MemoryStore, PersistenceBundle,
    PersistentSessionService, SessionId, SessionStore,
};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::MemoryConfigStore;
#[cfg(feature = "mob")]
use meerkat_mob_mcp::wire_mob_tools;
use meerkat_rest::{AppState, router};
use meerkat_store::StoreAdapter;
use serde_json::{Value, json};
use std::sync::Arc;
use tempfile::TempDir;
use tokio::time::{Duration, timeout};
use tower::ServiceExt;

/// Successful synthetic turns must carry accounting for the exact dispatched
/// request. These resume regressions intentionally reconstruct the host with a
/// different default provider, so a fixture pinned to the host default would
/// falsely certify the wrong provider/model pair.
struct RequestBoundTestClient;

#[async_trait]
impl LlmClient for RequestBoundTestClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let provider =
            meerkat_models::infer_provider(&request.model).unwrap_or(meerkat_core::Provider::Other);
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
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// An empty filesystem realm-config source rooted at a non-existent path, so
/// every realm (including `global`) resolves to `None` and the composed config
/// collapses to `Config::default()`. These regression tests assert structural
/// REST behavior, not realm-config inheritance.
fn empty_realm_config_source(base: &std::path::Path) -> Arc<dyn meerkat_core::RealmConfigSource> {
    let root = base.join("empty-realms");
    Arc::new(meerkat_store::FilesystemRealmConfigSource::new(
        root.clone(),
        root.join("__no_global__"),
        meerkat_models::canonical(),
    ))
}

/// Build an `AppState` backed by the given `MemoryStore`, with an optional
/// `max_tokens` override on the `AppState` itself.
///
/// There is deliberately NO default-model override knob: the create-session
/// default model is not an `AppState` fact — it is resolved per request from
/// the state's config store through the canonical
/// `meerkat::resolve_create_session_default_model` ladder. Tests that need a
/// divergent server default express it as a config fact (`config.agent.model`).
///
/// The `enable_builtins` / `enable_shell` flags default to `true` unless
/// overridden by the caller through the returned struct.
fn build_state(
    store: Arc<dyn SessionStore>,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    store_path: &std::path::Path,
    project_root: &std::path::Path,
    config: &Config,
    max_tokens: Option<u32>,
) -> AppState {
    build_state_with_client(
        store,
        runtime_store,
        store_path,
        project_root,
        config,
        max_tokens,
        Arc::new(RequestBoundTestClient),
    )
}

/// `build_state` with the model every session of the state is given.
fn build_state_with_client(
    store: Arc<dyn SessionStore>,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    store_path: &std::path::Path,
    project_root: &std::path::Path,
    config: &Config,
    max_tokens: Option<u32>,
    client: Arc<dyn LlmClient>,
) -> AppState {
    let factory = AgentFactory::new(store_path.to_path_buf())
        .builtins(true)
        .shell(true)
        .project_root(project_root.to_path_buf());
    let provider_registry = factory.provider_runtime_registry();
    let mut builder = FactoryAgentBuilder::new(factory, config.clone());
    builder.default_llm_client = Some(Arc::clone(&client));
    let persistence = PersistenceBundle::new_with_subsystem_stores(
        store,
        runtime_store,
        Arc::new(meerkat_store::MemoryBlobStore::new()),
        Arc::new(meerkat::MemoryScheduleStore::default()),
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
    )
    .expect("construct runtime authority");
    let runtime_adapter = persistence.runtime_adapter();
    let workgraph_store = persistence.workgraph_store();
    let workgraph_service = meerkat::WorkGraphService::with_scope(
        workgraph_store,
        "test-realm",
        meerkat::WorkNamespace::default(),
    );
    builder.default_session_store = Some(Arc::new(StoreAdapter::new(persistence.session_store())));
    meerkat::surface::set_default_workgraph_tools(
        &builder,
        Some(Arc::new(meerkat::WorkGraphToolSurface::new(
            workgraph_service.clone(),
        ))),
    );
    meerkat::surface::set_default_workgraph_namespace_grant(
        &builder,
        Some(workgraph_service.namespace_grant().clone()),
    );
    #[cfg(feature = "mob")]
    let builder_mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let (session_store_inner, runtime_store, blob_store) = persistence.into_parts();
    let mut session_service =
        PersistentSessionService::new(builder, 100, session_store_inner, runtime_store, blob_store);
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

    let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(MemoryConfigStore::new(
        config.clone(),
        meerkat_models::canonical(),
    ));
    let config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
        Arc::clone(&config_store),
        store_path.join("config_state.json"),
    ));
    let (event_tx, _) = tokio::sync::broadcast::channel(16);

    AppState {
        connector_client_auth_profiles: Vec::new(),
        store_path: store_path.to_path_buf(),
        max_tokens: max_tokens.unwrap_or(config.agent.resolved_max_tokens_per_turn()),
        rest_host: config.rest.host.clone().into(),
        rest_port: config.rest.port,
        rest_allowed_origins: Default::default(),
        rest_served_hosts: Default::default(),
        enable_builtins: true,
        enable_shell: true,
        project_root: Some(project_root.to_path_buf()),
        context_root: None,
        user_config_root: None,
        llm_client_override: Some(client),
        config_store,
        event_tx,
        session_service,
        schedule_service: meerkat::ScheduleService::new(Arc::new(
            meerkat::MemoryScheduleStore::default(),
        )),
        workgraph_service,
        webhook_auth: meerkat_rest::webhook::WebhookAuth::None,
        realm: meerkat_core::RealmId::parse("test-realm").expect("valid realm"),
        realm_config_source: empty_realm_config_source(store_path),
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
        #[cfg(feature = "mob")]
        mob_state,
        #[cfg(feature = "mcp")]
        mcp_sessions: Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
        #[cfg(feature = "mcp")]
        mcp_stdio_launch_profile: meerkat::McpStdioLaunchProfile::trusted_host(),
        provider_auth_persistence: meerkat_providers::auth_store::ProviderAuthPersistence::new(
            Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
        ),
        auth_lease: runtime_adapter.generated_auth_lease_handle(),
        provider_registry,
        host_confinement: meerkat::HostConfinement::trusted_host(),
    }
}

/// Scaffold: temp dir, project root with `.rkat/`, config, shared store.
struct Scaffold {
    store: Arc<dyn SessionStore>,
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    store_path: std::path::PathBuf,
    project_root: std::path::PathBuf,
    config: Config,
    _temp_dir: TempDir,
}

impl Scaffold {
    fn new() -> Self {
        Self::with_config(Config::default())
    }

    fn with_config(config: Config) -> Self {
        let temp_dir = TempDir::new().expect("temp dir");
        let project_root = temp_dir.path().join("project");
        std::fs::create_dir_all(project_root.join(".rkat")).expect("create .rkat");
        let store_path = temp_dir.path().join("sessions");
        let store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        Self {
            store,
            runtime_store,
            store_path,
            project_root,
            config,
            _temp_dir: temp_dir,
        }
    }

    fn state(&self) -> AppState {
        build_state(
            self.store.clone(),
            self.runtime_store.clone(),
            &self.store_path,
            &self.project_root,
            &self.config,
            None,
        )
    }

    /// State for a "reconstructed" server whose CONFIG carries a different
    /// global default model — the only place a server default exists; it is
    /// resolved per request via the canonical ladder, never cached on state.
    fn state_with_config_default_model(&self, default_model: &str) -> AppState {
        let mut config = self.config.clone();
        config.agent.model = default_model.to_string();
        build_state(
            self.store.clone(),
            self.runtime_store.clone(),
            &self.store_path,
            &self.project_root,
            &config,
            None,
        )
    }

    fn state_with_max_tokens(&self, max_tokens: u32) -> AppState {
        build_state(
            self.store.clone(),
            self.runtime_store.clone(),
            &self.store_path,
            &self.project_root,
            &self.config,
            Some(max_tokens),
        )
    }

    /// State whose sessions are answered by `client`.
    fn state_with_client(&self, client: Arc<dyn LlmClient>) -> AppState {
        build_state_with_client(
            self.store.clone(),
            self.runtime_store.clone(),
            &self.store_path,
            &self.project_root,
            &self.config,
            None,
            client,
        )
    }
}

/// POST /sessions with the given payload, return (session_id, response_json).
async fn create_session(state: AppState, payload: Value) -> (String, Value) {
    let app = router(state);
    let request = Request::builder()
        .method("POST")
        .uri("/sessions")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&payload).expect("serialize")))
        .expect("build request");
    let response = timeout(Duration::from_secs(30), app.oneshot(request))
        .await
        .expect("create timed out")
        .expect("create request");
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
        "create session failed: {}",
        String::from_utf8_lossy(&body)
    );
    let json: Value = serde_json::from_slice(&body).expect("parse response");
    let session_id = json["session_id"]
        .as_str()
        .expect("session_id field")
        .to_string();
    (session_id, json)
}

/// POST /sessions/{id}/messages to resume, return (status, response_json).
async fn resume_session(state: AppState, session_id: &str, payload: Value) -> (StatusCode, Value) {
    let app = router(state);
    let request = Request::builder()
        .method("POST")
        .uri(format!("/sessions/{session_id}/messages"))
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(&payload).expect("serialize")))
        .expect("build request");
    let response = timeout(Duration::from_secs(30), app.oneshot(request))
        .await
        .expect("resume timed out")
        .expect("resume request");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("read body")
        .to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

/// DELETE /sessions/{id} to archive, return status and response body.
async fn archive_session(state: AppState, session_id: &str) -> (StatusCode, Value) {
    let app = router(state);
    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/sessions/{session_id}"))
        .body(Body::empty())
        .expect("build request");
    let response = timeout(Duration::from_secs(10), app.oneshot(request))
        .await
        .expect("archive timed out")
        .expect("archive request");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("read archive body")
        .to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn resume_preserves_model_metadata() {
    let mut config = Config::default();
    config.agent.model = "claude-sonnet-4-5".to_string();
    let s = Scaffold::with_config(config);

    let (sid, _) = create_session(
        s.state(),
        json!({
            "prompt": "Say ok.",
            "model": "claude-sonnet-4-5",
            "max_tokens": 128
        }),
    )
    .await;

    // Reconstruct service with a DIFFERENT configured default model — resume
    // must preserve the original session model.
    let state2 = s.state_with_config_default_model("gpt-5.2");
    let session_service = Arc::clone(&state2.session_service);
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let session = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let metadata = session.session_metadata().expect("metadata present");
    assert_eq!(metadata.model, "claude-sonnet-4-5");
}

#[tokio::test]
async fn resume_preserves_max_tokens() {
    let s = Scaffold::new();

    let (sid, _) = create_session(
        s.state(),
        json!({
            "prompt": "Say ok.",
            "max_tokens": 128
        }),
    )
    .await;

    // Reconstruct with wildly different max_tokens on the server.
    let state2 = s.state_with_max_tokens(9999);
    let session_service = Arc::clone(&state2.session_service);
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let session = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let metadata = session.session_metadata().expect("metadata present");
    assert_eq!(metadata.max_tokens, 128);
}

#[tokio::test]
async fn resume_preserves_tooling_flags() {
    let s = Scaffold::new();

    let (sid, _) = create_session(
        s.state(),
        json!({
            "prompt": "Say ok.",
            "max_tokens": 128
        }),
    )
    .await;

    // Reconstruct service — a fresh AppState from the same store.
    let state2 = s.state();
    let session_service = Arc::clone(&state2.session_service);
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let session = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let metadata = session.session_metadata().expect("metadata present");
    // No explicit override was set → Inherit (follows factory default)
    assert_eq!(
        metadata.tooling.builtins,
        meerkat_core::ToolCategoryOverride::Inherit,
        "builtins should be Inherit (no explicit override)"
    );
    assert_eq!(
        metadata.tooling.shell,
        meerkat_core::ToolCategoryOverride::Inherit,
        "shell should be Inherit (no explicit override)"
    );
}

#[tokio::test]
async fn resume_preserves_provider() {
    let s = Scaffold::new();

    let state = s.state();
    let session_service = Arc::clone(&state.session_service);
    let (sid, _) = create_session(
        state,
        json!({
            "prompt": "Say ok.",
            "max_tokens": 128
        }),
    )
    .await;

    let session = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let original_provider = session.session_metadata().expect("metadata").provider;

    // Reconstruct with a different configured default model (which implies a
    // different provider).
    let state2 = s.state_with_config_default_model("gpt-5.2");
    let session_service = Arc::clone(&state2.session_service);
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let session = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let metadata = session.session_metadata().expect("metadata present");
    assert_eq!(metadata.provider, original_provider);
}

#[tokio::test]
async fn resume_message_count_increases() {
    let s = Scaffold::new();

    let state = s.state();
    let session_service = Arc::clone(&state.session_service);
    let (sid, _) = create_session(
        state,
        json!({
            "prompt": "Say ok.",
            "max_tokens": 128
        }),
    )
    .await;

    let session_before = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let count_before = session_before.messages().len();

    // Reconstruct and resume.
    let state2 = s.state();
    let session_service = Arc::clone(&state2.session_service);
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let session_after = session_service
        .load_authoritative_session(&SessionId::parse(&sid).expect("parse sid"))
        .await
        .expect("load")
        .expect("session exists");
    let count_after = session_after.messages().len();

    // Create adds user + assistant (2). Resume adds user + assistant (2 more). Total >= 4.
    assert!(
        count_after >= 4,
        "expected at least 4 messages after resume, got {count_after}"
    );
    assert!(
        count_after > count_before,
        "message count should increase: before={count_before}, after={count_after}"
    );
}

#[tokio::test]
async fn resume_after_archive_fails() {
    let s = Scaffold::new();

    let (sid, _) = create_session(
        s.state(),
        json!({
            "prompt": "Say ok.",
            "max_tokens": 128
        }),
    )
    .await;

    // Archive the session.
    let (delete_status, delete_body) = archive_session(s.state(), &sid).await;
    assert_eq!(
        delete_status,
        StatusCode::OK,
        "archive response body: {delete_body}"
    );

    // Reconstruct and attempt to resume the archived session.
    let state2 = s.state();
    let (status, _) = resume_session(
        state2,
        &sid,
        json!({ "prompt": "Continue.", "session_id": sid }),
    )
    .await;
    assert!(
        status == StatusCode::NOT_FOUND || status == StatusCode::INTERNAL_SERVER_ERROR,
        "expected error status after archive, got {status}"
    );
}

/// A model that calls `no_action` on the next request after it is armed and
/// answers every other request in prose. It keeps the tools each request
/// offered and the text of each tool result it was sent.
#[derive(Default)]
struct DeclaringClient {
    declare: std::sync::Mutex<Option<&'static str>>,
    offered: std::sync::Mutex<Vec<Vec<String>>>,
    tool_results: std::sync::Mutex<Vec<String>>,
}

const DECLARING_CLIENT_PROSE: &str = "The build is green.";

impl DeclaringClient {
    fn declare_next(&self, reason: &'static str) {
        *self.declare.lock().expect("declare lock") = Some(reason);
    }

    fn offered(&self) -> Vec<Vec<String>> {
        self.offered.lock().expect("offered lock").clone()
    }

    fn tool_results(&self) -> Vec<String> {
        self.tool_results.lock().expect("tool results lock").clone()
    }
}

#[async_trait]
impl LlmClient for DeclaringClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.offered.lock().expect("offered lock").push(
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        if let Some(meerkat_core::Message::ToolResults { results, .. }) = request.messages.last() {
            self.tool_results
                .lock()
                .expect("tool results lock")
                .extend(results.iter().map(meerkat_core::ToolResult::text_content));
        }
        let declared = self.declare.lock().expect("declare lock").take();
        let (event, stop_reason) = match declared {
            Some(reason) => (
                LlmEvent::ToolCallComplete {
                    id: "call_no_action".to_string(),
                    name: "no_action".to_string(),
                    args: json!({ "reason": reason }),
                    meta: None,
                },
                meerkat_core::StopReason::ToolUse,
            ),
            None => (
                LlmEvent::TextDelta {
                    delta: DECLARING_CLIENT_PROSE.to_string(),
                    meta: None,
                },
                meerkat_core::StopReason::EndTurn,
            ),
        };
        let provider =
            meerkat_models::infer_provider(&request.model).unwrap_or(meerkat_core::Provider::Other);
        Box::pin(stream::iter(vec![
            Ok(event),
            Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    provider,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop_reason),
            }),
        ]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// GET /sessions/{id}/no_action_record, return (status, response_json).
async fn read_no_action_record(state: AppState, session_id: &str) -> (StatusCode, Value) {
    let app = router(state);
    let request = Request::builder()
        .method("GET")
        .uri(format!("/sessions/{session_id}/no_action_record"))
        .body(Body::empty())
        .expect("build request");
    let response = timeout(Duration::from_secs(30), app.oneshot(request))
        .await
        .expect("the no-action read timed out")
        .expect("the no-action read answers");
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .expect("the answer's body is read")
        .to_bytes();
    let json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

/// A caller's prompt is answered. On the first turn of `POST /sessions` and
/// on a later `POST /sessions/{id}/messages`, a model that declares
/// `no_action` is refused with the typed word and asked again, so the
/// answer's text is its prose and the session keeps no record. The tool
/// stays among the tools every request is offered.
#[tokio::test]
async fn a_callers_prompt_is_answered_and_does_not_end_by_a_declaration_of_no_action() {
    let s = Scaffold::new();
    let client = Arc::new(DeclaringClient::default());
    let state = s.state_with_client(client.clone());

    client.declare_next("nothing_to_do");
    let (sid, created) = create_session(
        state.clone(),
        json!({ "prompt": "What is the state of the build?", "max_tokens": 128 }),
    )
    .await;
    assert_eq!(
        created["text"], DECLARING_CLIENT_PROSE,
        "the create's first turn answers the caller in prose: {created}"
    );

    client.declare_next("already_done");
    let (status, resumed) = resume_session(
        state.clone(),
        &sid,
        json!({ "prompt": "And the nightly check?", "session_id": sid }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resumed}");
    assert_eq!(
        resumed["text"], DECLARING_CLIENT_PROSE,
        "a later turn answers the caller in prose: {resumed}"
    );

    let offered = client.offered();
    assert_eq!(
        offered.len(),
        4,
        "each turn asks the model twice: the refused declaration and the answer"
    );
    for tools in &offered {
        assert!(
            tools.iter().any(|tool| tool == "no_action"),
            "the tool list does not change: {tools:?}"
        );
    }
    let results = client.tool_results();
    assert_eq!(
        results.len(),
        2,
        "each declaring call is answered: {results:?}"
    );
    for result in &results {
        // A result that is not JSON reads as null and fails the next line.
        let refusal: Value = serde_json::from_str(result).unwrap_or(Value::Null);
        assert_eq!(refusal["declared"], "no_action", "{result}");
        assert_eq!(refusal["recorded"], false, "{refusal}");
        assert_eq!(refusal["refusal"], "answers_operator_prompt", "{refusal}");
    }

    let (status, record) = read_no_action_record(state, &sid).await;
    assert_eq!(status, StatusCode::OK, "{record}");
    assert!(
        record["record"].is_null(),
        "a refused declaration leaves nothing on record: {record}"
    );
}
