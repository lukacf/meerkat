#![allow(clippy::large_futures)]

//! Integration tests for `AgentFactory::build_agent()`.
//!
//! These tests validate the consolidated agent construction pipeline without
//! requiring live API keys, using mock LLM clients injected via
//! `AgentBuildConfig::llm_client_override`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use futures::stream;
use meerkat::{AgentBuildConfig, AgentFactory, LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat::{AgentError, AgentLlmClient, BuildAgentError, CompiledSchema, LlmStreamResult};
use meerkat_client::{LlmClient, TestClient};
#[cfg(feature = "comms")]
use meerkat_comms::{CommsRuntime, ResolvedCommsConfig, identity::Keypair};
use meerkat_core::AssistantBlock;
use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
use meerkat_core::service::MobToolAuthorityContext;
use meerkat_core::web_search::{WEB_SEARCH_TOOL_NAME, WebSearchRequest, WebSearchResult};
use meerkat_core::{
    AgentToolDispatcher, Config, Provider, SelfHostedApiStyle, SelfHostedModelConfig,
    SelfHostedServerConfig, SelfHostedTransport, Session, SessionId, SessionLlmIdentity,
    SessionMetadata, SessionTooling, ToolCallView, ToolCategoryOverride, ToolDef,
    ToolDispatchOutcome, ToolError, UserMessage,
};
use meerkat_llm_core::WebSearchExecutor;
use meerkat_schedule::{MemoryScheduleStore, ScheduleService, ScheduleToolDispatcher};
use meerkat_store::{SessionFilter, SessionStore, SessionStoreError};
use serde_json::json;
use std::sync::Mutex;

fn normalized_llm_usage(provider: Provider, request: &LlmRequest) -> LlmEvent {
    LlmEvent::UsageUpdate {
        usage: meerkat_core::TurnUsage::host_declared(
            provider,
            &request.model,
            meerkat_core::Usage::default(),
        ),
    }
}

fn provider_for_successful_factory_test_model(model: &str) -> Provider {
    if model.starts_with("claude-") {
        Provider::Anthropic
    } else if model.starts_with("gpt-") || model.starts_with("o1-") {
        Provider::OpenAI
    } else if model.starts_with("gemini-") {
        Provider::Gemini
    } else if model.starts_with("gemma-") {
        Provider::SelfHosted
    } else {
        Provider::Other
    }
}

fn normalized_agent_usage(client: &dyn AgentLlmClient) -> meerkat_core::Usage {
    meerkat_core::TurnUsage::host_declared(
        client.provider(),
        client.model(),
        meerkat_core::Usage::default(),
    )
    .into_inner()
}

// ---------------------------------------------------------------------------
// Mock LLM client (returns a simple text response)
// ---------------------------------------------------------------------------

struct MockLlmClient;

#[async_trait]
impl LlmClient for MockLlmClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        Box::pin(stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "Hello from mock".to_string(),
                meta: None,
            }),
            Ok(normalized_llm_usage(
                provider_for_successful_factory_test_model(&request.model),
                request,
            )),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

struct MockAgentLlmClient {
    model: String,
}

#[async_trait]
impl AgentLlmClient for MockAgentLlmClient {
    async fn stream_response(
        &self,
        _messages: &[meerkat::Message],
        _tools: &[Arc<ToolDef>],
        _max_tokens: u32,
        _temperature: Option<f32>,
        _provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        Ok(LlmStreamResult::new(
            vec![AssistantBlock::Text {
                text: "Hello from agent override".to_string(),
                meta: None,
            }],
            meerkat_core::StopReason::EndTurn,
            normalized_agent_usage(self),
        ))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    fn model(&self) -> &str {
        &self.model
    }
}

struct CountingAgentLlmClient {
    inner: Arc<dyn AgentLlmClient>,
    stream_calls: Arc<AtomicUsize>,
}

struct CountingAgentLlmRequestAttempt {
    inner: Arc<dyn meerkat_core::AgentLlmRequestAttempt>,
    stream_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl meerkat_core::AgentLlmRequestAttempt for CountingAgentLlmRequestAttempt {
    fn request_pressure(
        &self,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, AgentError> {
        self.inner.request_pressure()
    }

    async fn stream_response(
        &self,
        assistant_message_id: meerkat_core::AssistantMessageId,
    ) -> Result<LlmStreamResult, AgentError> {
        self.stream_calls.fetch_add(1, Ordering::SeqCst);
        self.inner.stream_response(assistant_message_id).await
    }
}

#[async_trait]
impl AgentLlmClient for CountingAgentLlmClient {
    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        self.inner.controller_model_selection()
    }

    fn pin_controller(self: Arc<Self>) -> Option<meerkat_core::ControllerModelClient> {
        Some(meerkat_core::ControllerModelClient::new(
            self.controller_model_selection()?,
            self,
        ))
    }

    fn prepare_request_attempt(
        self: Arc<Self>,
        messages: Arc<Vec<meerkat::Message>>,
        tools: Arc<[Arc<ToolDef>]>,
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<ProviderParamsOverride>,
    ) -> Result<Arc<dyn meerkat_core::AgentLlmRequestAttempt>, AgentError> {
        let attempt = Arc::clone(&self.inner).prepare_request_attempt(
            messages,
            tools,
            max_tokens,
            temperature,
            provider_params,
        )?;
        Ok(Arc::new(CountingAgentLlmRequestAttempt {
            inner: attempt,
            stream_calls: Arc::clone(&self.stream_calls),
        }))
    }

    fn request_attempt_authority(&self) -> meerkat_core::RequestAttemptAuthority {
        self.inner.request_attempt_authority()
    }

    async fn stream_response(
        &self,
        messages: &[meerkat::Message],
        tools: &[Arc<ToolDef>],
        max_tokens: u32,
        temperature: Option<f32>,
        provider_params: Option<&ProviderParamsOverride>,
    ) -> Result<LlmStreamResult, AgentError> {
        self.stream_calls.fetch_add(1, Ordering::SeqCst);
        self.inner
            .stream_response(messages, tools, max_tokens, temperature, provider_params)
            .await
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.inner.provider()
    }

    fn model(&self) -> &str {
        self.inner.model()
    }

    fn compile_schema(
        &self,
        output_schema: &meerkat::OutputSchema,
    ) -> Result<CompiledSchema, meerkat::SchemaError> {
        self.inner.compile_schema(output_schema)
    }
}

fn counting_agent_llm_client_decorator(
    constructions: Arc<AtomicUsize>,
    stream_calls: Arc<AtomicUsize>,
) -> meerkat::AgentLlmClientDecorator {
    Arc::new(move |client| {
        constructions.fetch_add(1, Ordering::SeqCst);
        Arc::new(CountingAgentLlmClient {
            inner: client,
            stream_calls: Arc::clone(&stream_calls),
        })
    })
}

fn test_workgraph_tools() -> Arc<dyn AgentToolDispatcher> {
    Arc::new(meerkat::WorkGraphToolSurface::new(
        meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new())),
    ))
}

/// A timer a test lends to a WorkGraph store, as a host that fires wait
/// deadlines lends its own. It arms nothing.
struct TestWaitTimer;

#[async_trait]
impl meerkat_workgraph::WorkWaitTimer for TestWaitTimer {
    async fn arm(
        &self,
        _request: &meerkat_workgraph::WorkWaitTimerRequest,
    ) -> Result<meerkat_workgraph::WorkWaitTimerArmed, meerkat_workgraph::WorkWaitTimerError> {
        Ok(meerkat_workgraph::WorkWaitTimerArmed::new(
            "test-timer",
            meerkat_workgraph::WorkWaitWakeDelivery::Delivered,
            vec![meerkat_workgraph::WorkWaitWakeTargetKind::Session],
        ))
    }

    fn wakes_may_be_owed(&self) {}
}

/// WorkGraph tools over a store of their own, with the slot that store
/// keeps for the timer of the host that serves its waits.
fn test_workgraph_tools_and_timer_slot() -> (
    Arc<dyn AgentToolDispatcher>,
    meerkat_workgraph::WorkWaitTimerSlot,
) {
    let store: Arc<dyn meerkat_workgraph::WorkGraphStore> =
        Arc::new(meerkat::MemoryWorkGraphStore::new());
    let slot = store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .clone();
    let tools: Arc<dyn AgentToolDispatcher> = Arc::new(meerkat::WorkGraphToolSurface::new(
        meerkat::WorkGraphService::new(store),
    ));
    (tools, slot)
}

fn workgraph_build_config(tools: Arc<dyn AgentToolDispatcher>) -> AgentBuildConfig {
    AgentBuildConfig {
        workgraph_tools: Some(tools),
        workgraph_namespace_grant: Some(
            meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap(),
        ),
        realm_id: Some(meerkat_core::RealmId::parse("dev").expect("valid realm")),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    }
}

#[cfg(feature = "comms")]
async fn add_trusted_peer_with_generated_authority(
    runtime: Arc<CommsRuntime>,
    peer: meerkat_core::comms::TrustedPeerDescriptor,
) {
    let endpoint = meerkat_runtime::meerkat_machine::dsl::PeerEndpoint::from(&peer);
    let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("generated MeerkatMachine should prepare peer-comms bindings");
    bindings
        .install_peer_comms_on(runtime.as_ref())
        .expect("install generated peer-comms handle");
    let comms_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = runtime;
    machine
        .stage_add_direct_peer_endpoint(&session_id, endpoint, comms_runtime)
        .await
        .expect("generated peer projection should reconcile trusted peer");
}

struct CaptureClient {
    inner: TestClient,
    seen_tools: Mutex<Vec<String>>,
    seen_tool_defs: Mutex<Vec<ToolDef>>,
}

impl Default for CaptureClient {
    fn default() -> Self {
        Self {
            inner: TestClient::for_provider(Provider::Anthropic),
            seen_tools: Mutex::new(Vec::new()),
            seen_tool_defs: Mutex::new(Vec::new()),
        }
    }
}

impl CaptureClient {
    fn tool_names(&self) -> Vec<String> {
        self.seen_tools.lock().expect("capture lock").clone()
    }

    fn tool_defs(&self) -> Vec<ToolDef> {
        self.seen_tool_defs
            .lock()
            .expect("capture tool defs lock")
            .clone()
    }
}

#[async_trait]
impl LlmClient for CaptureClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        *self.seen_tools.lock().expect("capture lock") = request
            .tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        *self.seen_tool_defs.lock().expect("capture tool defs lock") =
            request.tools.iter().map(|tool| (**tool).clone()).collect();
        self.inner.stream(request)
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.inner.provider()
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        self.inner.health_check().await
    }
}

struct NoopWebSearchExecutor;

#[async_trait]
impl WebSearchExecutor for NoopWebSearchExecutor {
    async fn execute_web_search(
        &self,
        request: WebSearchRequest,
    ) -> Result<WebSearchResult, meerkat_llm_core::LlmError> {
        Ok(WebSearchResult::unavailable(request.query, "test executor"))
    }
}

// ---------------------------------------------------------------------------
// Helper: create a factory pointing at a temp directory
// ---------------------------------------------------------------------------

fn temp_factory(temp: &tempfile::TempDir) -> AgentFactory {
    AgentFactory::new(temp.path().join("sessions"))
}

struct EmptyDispatcher;

#[async_trait]
impl AgentToolDispatcher for EmptyDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Vec::<Arc<ToolDef>>::new().into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

#[cfg_attr(not(feature = "comms"), allow(dead_code))]
struct NamedDispatcher {
    tools: Arc<[Arc<ToolDef>]>,
}

impl NamedDispatcher {
    #[cfg_attr(not(feature = "comms"), allow(dead_code))]
    fn new(name: &str) -> Self {
        Self {
            tools: Arc::from(vec![Arc::new(ToolDef {
                audience: Default::default(),
                name: name.into(),
                description: format!("{name} test tool"),
                input_schema: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false,
                }),
                provenance: None,
            })]),
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for NamedDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

struct RecordingMobToolsFactory {
    observed_authority_context:
        Arc<std::sync::Mutex<Vec<Option<meerkat_core::service::MobToolAuthorityContext>>>>,
}

#[async_trait]
impl meerkat_core::service::MobToolsFactory for RecordingMobToolsFactory {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        self.observed_authority_context
            .lock()
            .expect("recording mutex")
            .push(args.authority_context);
        Ok(Arc::new(EmptyDispatcher))
    }
}

#[cfg(feature = "comms")]
#[derive(Debug, Default)]
struct RecordedMobToolCommsArgs {
    comms_name: Option<String>,
    comms_runtime_present: bool,
}

#[cfg(feature = "comms")]
struct RecordingMobCommsFactory {
    observed: Arc<std::sync::Mutex<Vec<RecordedMobToolCommsArgs>>>,
}

#[cfg(feature = "comms")]
#[async_trait]
impl meerkat_core::service::MobToolsFactory for RecordingMobCommsFactory {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        self.observed
            .lock()
            .expect("recording mutex")
            .push(RecordedMobToolCommsArgs {
                comms_name: args.comms_name,
                comms_runtime_present: args.comms_runtime.is_some(),
            });
        Ok(Arc::new(EmptyDispatcher))
    }
}

#[cfg_attr(not(feature = "comms"), allow(dead_code))]
struct StaticMobToolsFactory {
    dispatcher: Arc<dyn AgentToolDispatcher>,
}

#[async_trait]
impl meerkat_core::service::MobToolsFactory for StaticMobToolsFactory {
    async fn build_mob_tools(
        &self,
        _args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Arc::clone(&self.dispatcher))
    }
}

async fn run_and_capture_tool_names(
    factory: AgentFactory,
    mut build_config: AgentBuildConfig,
) -> Vec<String> {
    let capture: Arc<CaptureClient> = Arc::new(CaptureClient::default());
    build_config.llm_client_override = Some(capture.clone());
    let mut agent = factory
        .build_agent(build_config, &Config::default())
        .await
        .unwrap();
    agent.run("inspect tools".to_string().into()).await.unwrap();
    capture.tool_names()
}

async fn run_and_capture_tool_defs(
    factory: AgentFactory,
    mut build_config: AgentBuildConfig,
) -> Vec<ToolDef> {
    let capture: Arc<CaptureClient> = Arc::new(CaptureClient::default());
    build_config.llm_client_override = Some(capture.clone());
    let mut agent = factory
        .build_agent(build_config, &Config::default())
        .await
        .unwrap();
    agent.run("inspect tools".to_string().into()).await.unwrap();
    capture.tool_defs()
}

async fn build_and_capture_visible_tool_names(
    factory: AgentFactory,
    mut build_config: AgentBuildConfig,
) -> Vec<String> {
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));
    let agent = factory
        .build_agent(build_config, &Config::default())
        .await
        .unwrap();
    agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

#[tokio::test]
async fn explicit_web_search_fallback_is_visible_for_realtime_model() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let tool_names = build_and_capture_visible_tool_names(
        factory,
        AgentBuildConfig {
            web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
            override_web_search: ToolCategoryOverride::Enable,
            ..AgentBuildConfig::new("gpt-realtime-2")
        },
    )
    .await;

    assert!(
        tool_names.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "explicit fallback should be exposed for realtime models without native search; saw {tool_names:?}"
    );
}

#[tokio::test]
async fn explicit_web_search_enable_without_provider_errors() {
    // #108: an explicit web-search Enable with no executor override, a model
    // that lacks native search, and a default config (provider web search
    // disabled) must fail closed — never silently build tool-less.
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let mut build_config = AgentBuildConfig {
        override_web_search: ToolCategoryOverride::Enable,
        ..AgentBuildConfig::new("gpt-realtime-2")
    };
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));
    // OpenAI provider web search defaults to enabled; the #108 fail-closed path
    // only triggers when the capability is genuinely undeliverable, so disable
    // the provider-native fallback to match this test's stated premise (a model
    // that lacks native search AND no provider web search to fall back to).
    let mut config = Config::default();
    config.provider_tools.openai.web_search = false;
    let result = factory.build_agent(build_config, &config).await;
    let err = result
        .err()
        .expect("explicit web-search enable with no provider must fail closed");
    assert!(
        matches!(err, meerkat::BuildAgentError::CapabilityUnavailable { capability, .. } if capability == "web_search"),
        "expected CapabilityUnavailable(web_search), got: {err:?}"
    );
}

#[tokio::test]
async fn web_search_fallback_stays_hidden_on_inherit() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let tool_names = build_and_capture_visible_tool_names(
        factory,
        AgentBuildConfig {
            web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
            ..AgentBuildConfig::new("gpt-realtime-2")
        },
    )
    .await;

    assert!(
        !tool_names.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "fallback must be explicit, not inherited by default; saw {tool_names:?}"
    );
}

#[tokio::test]
async fn web_search_fallback_is_not_added_to_native_search_models() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let tool_names = build_and_capture_visible_tool_names(
        factory,
        AgentBuildConfig {
            web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
            override_web_search: ToolCategoryOverride::Enable,
            ..AgentBuildConfig::new("gpt-5.4")
        },
    )
    .await;

    assert!(
        !tool_names.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "models with native search capability must not receive the fallback; saw {tool_names:?}"
    );
}

#[tokio::test]
async fn restricted_enable_offers_governed_web_search_on_a_native_search_model() {
    // A non-unrestricted effective policy disables provider-native tools, so
    // native search is not available and the explicit Enable must reach the
    // model as the ordinary governed `web_search` tool.
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let tool_names = build_and_capture_visible_tool_names(
        factory,
        AgentBuildConfig {
            web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
            override_web_search: ToolCategoryOverride::Enable,
            tool_access_policy: Some(deny_list_policy(&["shell"])),
            ..AgentBuildConfig::new("gpt-5.4")
        },
    )
    .await;

    assert!(
        tool_names.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "restricted native-search model must receive the governed fallback; saw {tool_names:?}"
    );
}

/// Records, per request, whether provider-native search rode the request and
/// which ordinary tools were offered.
struct NativeSearchCapture {
    inner: TestClient,
    seen: Mutex<Vec<(bool, Vec<String>)>>,
}

#[async_trait]
impl LlmClient for NativeSearchCapture {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        let native = matches!(
            &request.provider_params,
            Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(openai))
                if openai.web_search.is_some()
        );
        self.seen.lock().expect("capture lock").push((
            native,
            request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        ));
        self.inner.stream(request)
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.inner.provider()
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        self.inner.health_check().await
    }
}

#[tokio::test]
async fn native_search_and_governed_fallback_are_one_exclusive_composition() {
    // Unrestricted control: native search rides the request and the ordinary
    // tool stays hidden. Restricted: native search is removed and the explicit
    // Enable is offered as the ordinary governed tool instead. Never both.
    let temp = tempfile::tempdir().unwrap();
    for (restriction, expect_native) in [(None, true), (Some(deny_list_policy(&["shell"])), false)]
    {
        let capture = Arc::new(NativeSearchCapture {
            inner: TestClient::for_provider(Provider::OpenAI),
            seen: Mutex::new(Vec::new()),
        });
        let mut agent = temp_factory(&temp)
            .builtins(true)
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(capture.clone()),
                    web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
                    override_web_search: ToolCategoryOverride::Enable,
                    tool_access_policy: restriction,
                    ..AgentBuildConfig::new("gpt-5.4")
                },
                &Config::default(),
            )
            .await
            .unwrap();
        agent.run("inspect tools".to_string().into()).await.unwrap();
        let seen = capture.seen.lock().expect("capture lock");
        let (native, tools) = seen.first().expect("one model request");
        assert_eq!(*native, expect_native, "native search; tools {tools:?}");
        assert_eq!(
            tools.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
            !expect_native,
            "ordinary web_search offered exactly when native search is not; saw {tools:?}"
        );
    }
}

/// Counts the searches it executes; answers each as unavailable.
struct CountingWebSearchExecutor(AtomicUsize);

#[async_trait]
impl WebSearchExecutor for CountingWebSearchExecutor {
    async fn execute_web_search(
        &self,
        request: WebSearchRequest,
    ) -> Result<WebSearchResult, meerkat_llm_core::LlmError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(WebSearchResult::unavailable(request.query, "test executor"))
    }
}

/// Tool families that an explicit web-search fallback must not open when
/// builtins, shell and image generation are all off.
const CLOSED_WITHOUT_BUILTINS: &[&str] = &[
    "task_list",
    "apply_patch",
    "browse_skills",
    "shell",
    "generate_image",
    "blob_save_file",
    "blob_load_file",
    "blob_inspect",
];

fn builtin_free_web_search_build(
    executor: Arc<CountingWebSearchExecutor>,
    override_web_search: ToolCategoryOverride,
) -> AgentBuildConfig {
    AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        web_search_executor_override: Some(executor),
        override_web_search,
        override_builtins: ToolCategoryOverride::Disable,
        override_shell: ToolCategoryOverride::Disable,
        ..AgentBuildConfig::new("gpt-realtime-2")
    }
}

#[tokio::test]
async fn explicit_web_search_fallback_is_composed_without_other_builtins() {
    // Builtins, shell and image generation are all off; web search is
    // explicitly enabled for a model without native search. The fallback is
    // still composed, and nothing else opens.
    let temp = tempfile::tempdir().unwrap();
    let executor = Arc::new(CountingWebSearchExecutor(AtomicUsize::new(0)));
    let mut agent = temp_factory(&temp)
        .builtins(false)
        .build_agent(
            builtin_free_web_search_build(executor.clone(), ToolCategoryOverride::Enable),
            &Config::default(),
        )
        .await
        .unwrap();
    let visible: Vec<String> = agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert!(
        visible.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "the explicit fallback must be offered; saw {visible:?}"
    );
    for closed in CLOSED_WITHOUT_BUILTINS {
        assert!(
            !visible.iter().any(|name| name == closed),
            "{closed} must stay closed; saw {visible:?}"
        );
    }

    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-search".to_string(),
            WEB_SEARCH_TOOL_NAME.to_string(),
            json!({"query": "fixture query"}),
        ))
        .await
        .expect("web_search dispatches");
    assert_eq!(
        executor.0.load(Ordering::SeqCst),
        1,
        "the composed tool reaches the supplied executor; result {}",
        outcome.result.text_content()
    );
}

#[tokio::test]
async fn builtin_free_build_without_explicit_web_search_offers_no_fallback() {
    // Paired control: the same build with web search left at Inherit keeps
    // the early return, so no fallback and no other family is offered.
    let temp = tempfile::tempdir().unwrap();
    let executor = Arc::new(CountingWebSearchExecutor(AtomicUsize::new(0)));
    let agent = temp_factory(&temp)
        .builtins(false)
        .build_agent(
            builtin_free_web_search_build(executor.clone(), ToolCategoryOverride::Inherit),
            &Config::default(),
        )
        .await
        .unwrap();
    let visible: Vec<String> = agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert!(
        !visible.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
        "Inherit must not offer the fallback; saw {visible:?}"
    );
    for closed in CLOSED_WITHOUT_BUILTINS {
        assert!(
            !visible.iter().any(|name| name == closed),
            "{closed} must stay closed; saw {visible:?}"
        );
    }
    assert_eq!(executor.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn restricted_without_enable_offers_no_web_search() {
    let temp = tempfile::tempdir().unwrap();
    for override_web_search in [ToolCategoryOverride::Inherit, ToolCategoryOverride::Disable] {
        let tool_names = build_and_capture_visible_tool_names(
            temp_factory(&temp).builtins(true),
            AgentBuildConfig {
                web_search_executor_override: Some(Arc::new(NoopWebSearchExecutor)),
                override_web_search,
                tool_access_policy: Some(deny_list_policy(&["shell"])),
                ..AgentBuildConfig::new("gpt-5.4")
            },
        )
        .await;

        assert!(
            !tool_names.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
            "{override_web_search:?} must not offer the fallback; saw {tool_names:?}"
        );
    }
}

// A test helper listed in host_launch_sites.rs: no mob runtime runs here.
#[allow(clippy::disallowed_methods)]
fn create_test_authority() -> MobToolAuthorityContext {
    let authority = meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
        .expect("generated create-only mob authority should be accepted");
    meerkat_runtime::mob_operator_authority::grant_manage_mob(
        &authority,
        "mob-a",
        meerkat_core::service::LiveMobIncarnation::witnessed(
            meerkat_core::service::MobIncarnationId::mint(),
        ),
    )
    .expect("generated mob authority should grant managed mob scope")
}

fn assert_generated_create_only_authority(authority: Option<&MobToolAuthorityContext>) {
    let authority = authority.expect("generated create-only authority");
    assert!(authority.can_create_mobs());
    assert!(authority.managed_mob_scope().is_empty());
    assert!(authority.caller_provenance().is_none());
    assert!(authority.audit_invocation_id().is_none());
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// 1. `build_agent` with a mock LLM client produces a DynAgent that can run.
#[tokio::test]
async fn build_agent_with_mock_client_produces_runnable_agent() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let mut agent = factory.build_agent(build_config, &config).await.unwrap();

    let result = agent.run("Hello".to_string().into()).await.unwrap();
    assert!(
        result.text.contains("Hello from mock"),
        "Agent should produce text from mock client, got: {}",
        result.text
    );
}

#[tokio::test]
async fn agent_llm_client_decorator_wraps_registry_resolved_provider_client() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    // The build omits `realm_id`, so the connection resolver heads to the
    // reserved `global` realm; the inline binding must live there to resolve via
    // the configured key (rather than falling through to an absent env key).
    config.realm.insert(
        meerkat_core::connection::GLOBAL_REALM_SLUG.to_string(),
        meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-openai-key")]),
    );
    config.model_fallback.enabled = Some(false);
    let constructions = Arc::new(AtomicUsize::new(0));
    let stream_calls = Arc::new(AtomicUsize::new(0));

    let agent = factory
        .build_agent(
            AgentBuildConfig {
                agent_llm_client_decorator: Some(counting_agent_llm_client_decorator(
                    Arc::clone(&constructions),
                    Arc::clone(&stream_calls),
                )),
                ..AgentBuildConfig::new("gpt-5.4")
            },
            &config,
        )
        .await
        .expect("registry-resolved provider client should build");

    drop(agent);
    assert_eq!(constructions.load(Ordering::SeqCst), 1);
    assert_eq!(
        stream_calls.load(Ordering::SeqCst),
        0,
        "registry test should prove construction without making a provider call"
    );
}

#[tokio::test]
async fn agent_llm_client_decorator_wraps_raw_llm_client_override() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let constructions = Arc::new(AtomicUsize::new(0));
    let stream_calls = Arc::new(AtomicUsize::new(0));

    let mut agent = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                agent_llm_client_decorator: Some(counting_agent_llm_client_decorator(
                    Arc::clone(&constructions),
                    Arc::clone(&stream_calls),
                )),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("raw llm override should build");

    let result = agent.run("Hello".to_string().into()).await.unwrap();
    assert!(result.text.contains("Hello from mock"));
    assert_eq!(constructions.load(Ordering::SeqCst), 1);
    assert_eq!(stream_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn agent_llm_client_decorator_wraps_agent_llm_client_override() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let constructions = Arc::new(AtomicUsize::new(0));
    let stream_calls = Arc::new(AtomicUsize::new(0));

    let mut agent = factory
        .build_agent(
            AgentBuildConfig {
                agent_llm_client_override: Some(Arc::new(MockAgentLlmClient {
                    model: "agent-override-model".to_string(),
                })),
                agent_llm_client_decorator: Some(counting_agent_llm_client_decorator(
                    Arc::clone(&constructions),
                    Arc::clone(&stream_calls),
                )),
                ..AgentBuildConfig::new("agent-override-model")
            },
            &Config::default(),
        )
        .await
        .expect("agent llm override should build");

    let result = agent.run("Hello".to_string().into()).await.unwrap();
    assert!(result.text.contains("Hello from agent override"));
    assert_eq!(constructions.load(Ordering::SeqCst), 1);
    assert_eq!(stream_calls.load(Ordering::SeqCst), 1);
}

// These fixtures are selected-client data producers only. They do not claim
// authentication, native admission, or permission to call a model.
mod controller_pair {
    use super::*;
    use meerkat_core::{AuthCredentialIdentity, ControllerModelSelection};

    fn fixture_selection(model: &str) -> ControllerModelSelection {
        ControllerModelSelection::new(
            SessionLlmIdentity {
                model: model.to_owned(),
                provider: Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
            },
            AuthCredentialIdentity::Binding(meerkat_core::AuthBindingRef {
                realm: meerkat_core::RealmId::parse("controller-fixture").unwrap(),
                binding: meerkat_core::BindingId::parse("fixture-only").unwrap(),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            }),
            "fixture-only".to_owned(),
            "anthropic".to_owned(),
        )
    }

    struct SelectedFixture {
        inner: MockLlmClient,
        selection: ControllerModelSelection,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl LlmClient for SelectedFixture {
        fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
            Some(self.selection.clone())
        }

        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            self.inner.project_replay_messages(messages)
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
        > {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.inner.stream(request)
        }

        fn provider(&self) -> Provider {
            Provider::Anthropic
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn registry_pair_pins_the_once_decorated_selected_client() {
        let temp = tempfile::tempdir().unwrap();
        let factory = temp_factory(&temp);
        let mut config = Config::default();
        config.realm.insert(
            meerkat_core::connection::GLOBAL_REALM_SLUG.to_owned(),
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[(
                "openai",
                "fixture-only-key",
            )]),
        );
        config.model_fallback.enabled = Some(false);
        let constructions = Arc::new(AtomicUsize::new(0));
        let stream_calls = Arc::new(AtomicUsize::new(0));
        let captured: Arc<Mutex<Option<Arc<dyn AgentLlmClient>>>> = Arc::default();
        let decorator = {
            let constructions = Arc::clone(&constructions);
            let stream_calls = Arc::clone(&stream_calls);
            let captured = Arc::clone(&captured);
            Arc::new(move |inner| {
                constructions.fetch_add(1, Ordering::SeqCst);
                let client: Arc<dyn AgentLlmClient> = Arc::new(CountingAgentLlmClient {
                    inner,
                    stream_calls: Arc::clone(&stream_calls),
                });
                *captured.lock().unwrap() = Some(Arc::clone(&client));
                client
            }) as meerkat::AgentLlmClientDecorator
        };
        let (agent, controller) = factory
            .build_agent_with_controller(
                AgentBuildConfig {
                    agent_llm_client_decorator: Some(decorator),
                    ..AgentBuildConfig::new("gpt-5.4")
                },
                &config,
            )
            .await
            .unwrap();
        assert_eq!(constructions.load(Ordering::SeqCst), 1);
        assert!(Arc::ptr_eq(
            controller.client(),
            captured.lock().unwrap().as_ref().unwrap(),
        ));
        assert_eq!(controller.selection().model(), "gpt-5.4");
        assert_eq!(controller.selection().provider(), Provider::OpenAI);
        let built_identity = agent
            .session()
            .try_session_metadata()
            .expect("factory session metadata decodes")
            .expect("factory session metadata is present")
            .llm_identity();
        assert_eq!(controller.selection().model(), built_identity.model);
        assert_eq!(controller.selection().provider(), built_identity.provider);
        assert_eq!(
            controller.selection().auth_binding(),
            built_identity.auth_binding.as_ref()
        );
        assert_eq!(stream_calls.load(Ordering::SeqCst), 0);
        drop(agent);
        assert_eq!(controller.client().model(), "gpt-5.4");
    }

    #[tokio::test]
    async fn facade_pair_runs_through_the_same_adapter_and_event_wiring() {
        let temp = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(64);
        let (mut agent, controller) = meerkat::AgentBuilder::new()
            .with_factory(temp_factory(&temp))
            .model("claude-sonnet-4-5")
            .llm_client(Arc::new(SelectedFixture {
                inner: MockLlmClient,
                selection: fixture_selection("claude-sonnet-4-5"),
                calls: Arc::clone(&calls),
            }))
            .with_default_event_tx(event_tx)
            .try_build_with_controller()
            .await
            .unwrap();
        let result = agent.run("agent call".to_owned().into()).await.unwrap();
        assert!(result.text.contains("Hello from mock"));
        let result = controller
            .client()
            .stream_response(&[], &[], 64, None, None)
            .await
            .unwrap();
        assert!(matches!(
            &result.blocks()[0],
            AssistantBlock::Text { text, .. } if text == "Hello from mock"
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let mut text_events = 0;
        while let Ok(event) = event_rx.try_recv() {
            if matches!(event, meerkat::AgentEvent::TextDelta { ref delta, .. } if delta == "Hello from mock")
            {
                text_events += 1;
            }
        }
        assert_eq!(text_events, 2, "both outputs retain the same event channel");
    }

    #[tokio::test]
    async fn unsupported_custom_client_refuses_only_the_required_pair() {
        let temp = tempfile::tempdir().unwrap();
        let factory = temp_factory(&temp);
        let build = || AgentBuildConfig {
            llm_client_override: Some(Arc::new(MockLlmClient)),
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        };
        assert!(matches!(
            factory
                .build_agent_with_controller(build(), &Config::default())
                .await,
            Err(BuildAgentError::ControllerUnavailable)
        ));
        let mut agent = factory
            .build_agent(build(), &Config::default())
            .await
            .unwrap();
        assert!(
            agent
                .run("legacy".to_owned().into())
                .await
                .unwrap()
                .text
                .contains("Hello from mock")
        );
    }

    #[tokio::test]
    async fn required_pair_rejects_selected_route_different_from_built_agent() {
        let temp = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let result = temp_factory(&temp)
            .build_agent_with_controller(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(SelectedFixture {
                        inner: MockLlmClient,
                        selection: fixture_selection("different-controller-route"),
                        calls: Arc::clone(&calls),
                    })),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await;
        assert!(matches!(
            result,
            Err(BuildAgentError::ControllerUnavailable)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn paired_builder_keeps_existing_unsupported_injection_refusal() {
        let temp = tempfile::tempdir().unwrap();
        let result = meerkat::AgentBuilder::new()
            .with_factory(temp_factory(&temp))
            .provider_tool_defaults(json!({ "forbidden-injection": true }))
            .try_build_with_controller()
            .await;
        assert!(
            matches!(result, Err(BuildAgentError::Config(message)) if message.contains("provider_tool_defaults"))
        );
    }
}

#[tokio::test]
async fn raw_llm_override_rejects_conflicting_fixed_provider_identity() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let build = AgentBuildConfig {
        llm_client_override: Some(Arc::new(meerkat_client::TestClient::for_provider(
            meerkat_core::Provider::OpenAI,
        ))),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let error = match factory.build_agent(build, &Config::default()).await {
        Err(error) => error,
        Ok(_) => panic!("a raw client claiming OpenAI cannot back Anthropic identity"),
    };
    assert!(
        error
            .to_string()
            .contains("raw LLM client override claims provider 'openai'"),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn agent_llm_override_rejects_conflicting_model_identity() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let build = AgentBuildConfig {
        agent_llm_client_override: Some(Arc::new(MockAgentLlmClient {
            model: "different-model".to_string(),
        })),
        ..AgentBuildConfig::new("agent-override-model")
    };

    let error = match factory.build_agent(build, &Config::default()).await {
        Err(error) => error,
        Ok(_) => panic!("typed agent override model must match canonical identity"),
    };
    assert!(
        error
            .to_string()
            .contains("does not match canonical session identity"),
        "unexpected error: {error}"
    );
}

/// 2. `build_agent` without LLM override fails when no API key is set.
///
/// Superseded by `build_agent_without_auth_binding_rejects_ambient_realm_config_api_key`
/// (test 2b below): the wave-c auth-seam cleanup deleted env-default realm
/// synthesis and first-matching-provider promotion, so `build_agent` now
/// rejects at the AuthBindingRef gate before ever reaching the API-key check.
/// This test's original path (config → ambient provider resolution → MissingApiKey)
/// is unreachable. Environments with `ANTHROPIC_API_KEY` set would early-return
/// "Skipping"; environments without it now hit a typed `LlmClient` resolution
/// refusal, not `MissingApiKey` — the assertion at line 309 fails. Ignored rather than
/// deleted so the pre-wave-c intent stays visible and a future reader can
/// confirm 2b replaced it.
#[ignore = "wave-c auth-seam cleanup removed the ambient MissingApiKey path; superseded by test 2b"]
#[tokio::test]
async fn build_agent_without_override_fails_missing_api_key() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    // Use an unusual model that infers to a known provider but has no API key set.
    // We use claude- prefix to infer Anthropic, but no ANTHROPIC_API_KEY.
    let build_config = AgentBuildConfig::new("claude-nonexistent-model");

    // This test relies on there being no ANTHROPIC_API_KEY in the test environment.
    // If it IS set, the test would not hit MissingApiKey, so we skip in that case.
    if std::env::var("ANTHROPIC_API_KEY").is_ok()
        || std::env::var("RKAT_ANTHROPIC_API_KEY").is_ok()
        || std::env::var("RKAT_TEST_CLIENT").ok().as_deref() == Some("1")
    {
        eprintln!("Skipping: API key is set in environment");
        return;
    }

    let result = factory.build_agent(build_config, &config).await;
    assert!(result.is_err(), "Should fail without API key");
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("Expected error, got Ok"),
    };
    let err_str = err.to_string();
    assert!(
        err_str.contains("API key"),
        "Error should mention API key, got: {err_str}"
    );
}

/// 2b. A missing auth_binding resolves through the reserved `global` realm
///     binding (the universal default head). This is a valid typed auth path,
///     distinct from first-provider ambient credential search.
#[tokio::test]
async fn build_agent_without_auth_binding_uses_global_realm_config_api_key() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    let section =
        meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-openai-key")]);
    config.realm.insert("global".to_string(), section);

    let build_config = AgentBuildConfig::new("gpt-5.4");
    assert!(build_config.auth_binding.is_none());
    let agent = factory
        .build_agent(build_config, &config)
        .await
        .expect("global realm config API key should resolve without explicit auth_binding");
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(metadata.provider, Provider::OpenAI);
    assert_eq!(
        metadata.auth_binding.as_ref().map(|conn_ref| {
            (
                conn_ref.realm.as_str().to_string(),
                conn_ref.binding.as_str().to_string(),
            )
        }),
        Some(("global".to_string(), "default_openai".to_string()))
    );
}

/// 3. `build_agent` with unknown provider model fails.
#[tokio::test]
async fn build_agent_unknown_provider_fails() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig::new("unknown-model-xyz");

    let result = factory.build_agent(build_config, &config).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("Expected error for unknown model"),
    };
    let err_str = err.to_string();
    assert!(
        err_str.contains("infer provider") || err_str.contains("unknown-model-xyz"),
        "Error should mention model inference failure, got: {err_str}"
    );
}

/// 4. `build_agent` sets SessionMetadata correctly.
#[tokio::test]
async fn build_agent_sets_session_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true).shell(true);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        max_tokens: Some(2048),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");

    assert_eq!(metadata.model, "claude-sonnet-4-5");
    assert_eq!(metadata.max_tokens, 2048);
    assert_eq!(metadata.provider, Provider::Anthropic);
    // No explicit override was set → Inherit (follows factory default)
    assert_eq!(metadata.tooling.builtins, ToolCategoryOverride::Inherit);
    assert_eq!(metadata.tooling.shell, ToolCategoryOverride::Inherit);
    // comms has no override field — always persisted as Inherit
    assert_eq!(metadata.tooling.comms, ToolCategoryOverride::Inherit);
    // Skills become active only when they were explicitly preloaded.
    #[cfg(feature = "skills")]
    assert!(metadata.tooling.active_skills.is_none());
    #[cfg(not(feature = "skills"))]
    assert!(metadata.tooling.active_skills.is_none());
    assert!(!metadata.keep_alive);
    assert!(metadata.comms_name.is_none());
}

#[tokio::test]
async fn build_agent_applies_configured_retry_schedule_without_call_timeout() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.retry.max_retries = 8;
    config.retry.initial_delay = std::time::Duration::from_millis(750);
    config.retry.max_delay = std::time::Duration::from_mins(2);
    config.retry.multiplier = 2.5;
    config.retry.call_timeout_override =
        meerkat_core::CallTimeoutOverride::Value(std::time::Duration::from_secs(90));

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let retry = agent.retry_policy();

    assert_eq!(retry.max_retries, 8);
    assert_eq!(retry.initial_delay, std::time::Duration::from_millis(750));
    assert_eq!(retry.max_delay, std::time::Duration::from_mins(2));
    assert_eq!(retry.multiplier, 2.5);
    assert_eq!(
        retry.call_timeout, None,
        "factory retry schedule wiring must not steal call-timeout ownership from call_timeout_override"
    );
}

/// 4b. Configured self-hosted aliases resolve as first-class model IDs.
#[tokio::test]
async fn build_agent_resolves_self_hosted_alias_from_registry() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.self_hosted.servers.insert(
        "local".to_string(),
        SelfHostedServerConfig {
            transport: SelfHostedTransport::OpenAiCompatible,
            base_url: "http://127.0.0.1:11434".to_string(),
            api_style: SelfHostedApiStyle::Responses,
        },
    );
    config.self_hosted.models.insert(
        "gemma-4-31b".to_string(),
        SelfHostedModelConfig {
            server: "local".to_string(),
            remote_model: "gemma4:31b".to_string(),
            display_name: "Gemma 4 31B".into(),
            family: "gemma-4".to_string(),
            tier: meerkat_core::model_profile::catalog::ModelTier::Supported,
            context_window: Some(256_000),
            max_input_tokens: None,
            max_output_tokens: Some(8_192),
            vision: true,
            image_tool_results: true,
            inline_video: false,
            supports_temperature: true,
            supports_thinking: false,
            supports_reasoning: false,
            supports_web_search: false,
            call_timeout_secs: Some(600),
            stream_inactivity_timeout_secs: None,
            reasoning_effort_levels: None,
        },
    );

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("gemma-4-31b")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");

    assert_eq!(metadata.model, "gemma-4-31b");
    assert_eq!(metadata.provider, Provider::SelfHosted);
    assert_eq!(metadata.self_hosted_server_id.as_deref(), Some("local"));
}

/// Answers the first stream with silence (no event ever arrives) and every
/// later stream like [`MockLlmClient`].
struct StallOnceLlmClient {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl LlmClient for StallOnceLlmClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Box::pin(stream::pending());
        }
        static ANSWER: MockLlmClient = MockLlmClient;
        ANSWER.stream(request)
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Other
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A model's own stream-inactivity window reaches the agent loop's
/// watchdog: a self-hosted model that declares
/// `stream_inactivity_timeout_secs` has a silent stream aborted after that
/// window, not the global 300 s default, and the ordinary retry succeeds.
/// The clock is paused, so the window (the per-model minimum) passes in
/// virtual time.
#[tokio::test(start_paused = true)]
async fn a_model_stream_inactivity_window_reaches_the_watchdog() {
    let window = meerkat_core::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT;
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.self_hosted.servers.insert(
        "local".to_string(),
        SelfHostedServerConfig {
            transport: SelfHostedTransport::OpenAiCompatible,
            base_url: "http://127.0.0.1:11434".to_string(),
            api_style: SelfHostedApiStyle::ChatCompletions,
        },
    );
    let model: SelfHostedModelConfig = serde_json::from_value(json!({
        "server": "local",
        "remote_model": "gemma4:31b",
        "display_name": "Gemma 4 31B",
        "family": "gemma-4",
        "context_window": 256_000,
        "max_output_tokens": 8_192,
        "stream_inactivity_timeout_secs": window.as_secs()
    }))
    .expect("self-hosted model config");
    config
        .self_hosted
        .models
        .insert("gemma-4-31b".to_string(), model);
    config.retry.max_retries = 1;
    config.retry.initial_delay = std::time::Duration::ZERO;
    config.retry.max_delay = std::time::Duration::ZERO;
    config.retry.multiplier = 1.0;

    let calls = Arc::new(AtomicUsize::new(0));
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(StallOnceLlmClient {
            calls: Arc::clone(&calls),
        })),
        ..AgentBuildConfig::new("gemma-4-31b")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();

    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(
        // Shorter than the global 300 s default, so only the model's own
        // window can end the silent stream in time.
        std::time::Duration::from_secs(280),
        agent.run("Hello".to_string().into()),
    )
    .await
    .expect(
        "the model's inactivity window must abort the silent stream before the global \
         300 s default",
    )
    .expect("the retry after the stall succeeds");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= window && elapsed < window * 2,
        "the silent stream must end at the model's {window:?} window, not after {elapsed:?}"
    );
    assert!(result.text.contains("Hello from mock"), "{}", result.text);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "one stall, one retry");
}

#[tokio::test]
async fn build_llm_client_for_identity_rejects_self_hosted_server_mismatch() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.self_hosted.servers.insert(
        "local".to_string(),
        SelfHostedServerConfig {
            transport: SelfHostedTransport::OpenAiCompatible,
            base_url: "http://127.0.0.1:11434".to_string(),
            api_style: SelfHostedApiStyle::ChatCompletions,
        },
    );
    config.self_hosted.models.insert(
        "gemma-4-e2b".to_string(),
        SelfHostedModelConfig {
            server: "local".to_string(),
            remote_model: "gemma4:e2b".to_string(),
            display_name: "Gemma 4 E2B".into(),
            family: "gemma-4".to_string(),
            tier: meerkat_core::model_profile::catalog::ModelTier::Supported,
            context_window: Some(128_000),
            max_input_tokens: None,
            max_output_tokens: Some(8_192),
            vision: true,
            image_tool_results: true,
            inline_video: false,
            supports_temperature: true,
            supports_thinking: true,
            supports_reasoning: true,
            supports_web_search: false,
            call_timeout_secs: Some(600),
            stream_inactivity_timeout_secs: None,
            reasoning_effort_levels: None,
        },
    );

    let err = match factory
        .build_llm_client_for_identity(
            &config,
            &SessionLlmIdentity {
                model: "gemma-4-e2b".to_string(),
                provider: Provider::SelfHosted,
                self_hosted_server_id: Some("other".to_string()),
                provider_params: None,
                auth_binding: None,
            },
        )
        .await
    {
        Ok(_) => panic!("mismatched server binding should be rejected"),
        Err(err) => err,
    };

    let message = err.to_string();
    assert!(message.contains("bound to server 'other'"));
    assert!(message.contains("resolves to 'local'"));
}

/// 5. `build_agent` with `enable_builtins=true` produces agent with builtin tools.
#[tokio::test]
async fn build_agent_with_builtins_has_tools() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(true);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    // The agent should have builtin tools registered.
    // We can't directly inspect tools on a DynAgent, but we verify via session metadata.
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    // No explicit override → Inherit (builtins are active via factory default)
    assert_eq!(
        metadata.tooling.builtins,
        ToolCategoryOverride::Inherit,
        "builtins should be Inherit when no explicit override was set"
    );
}

#[tokio::test]
async fn build_agent_with_scheduler_has_tools_when_enabled_and_injected() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).schedule(true);
    let tool_defs = run_and_capture_tool_defs(
        factory,
        AgentBuildConfig {
            schedule_tools: Some(Arc::new(ScheduleToolDispatcher::new(ScheduleService::new(
                Arc::new(MemoryScheduleStore::default()),
            )))),
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        },
    )
    .await;
    let tool_names = tool_defs
        .iter()
        .map(|tool| tool.name.to_string())
        .collect::<Vec<_>>();

    assert!(
        tool_names
            .iter()
            .any(|name| name == "meerkat_schedule_create")
    );
    assert!(
        tool_names
            .iter()
            .any(|name| name == "meerkat_schedule_list")
    );
    let create_tool = tool_defs
        .iter()
        .find(|tool| tool.name == "meerkat_schedule_create")
        .expect("schedule create tool should be visible");
    let target_types =
        &create_tool.input_schema["properties"]["target"]["oneOf"][0]["properties"]["type"]["enum"];
    assert!(
        target_types
            .as_array()
            .expect("target type enum")
            .iter()
            .any(|value| value.as_str() == Some("current_session")),
        "agent-facing schedule tools should expose current_session"
    );
}

/// The WorkGraph tools an agent is built with are bound to the session being
/// built: the wait it is offered takes no waiter, because the waiter is that
/// session and no name the agent supplies. The wait is offered because a
/// host has lent its timer to the store.
#[tokio::test]
async fn build_agent_workgraph_wait_is_bound_to_the_building_session() {
    let (raw_tools, slot) = test_workgraph_tools_and_timer_slot();
    slot.install(Arc::new(TestWaitTimer));
    let raw_wait = raw_tools
        .tools()
        .iter()
        .find(|tool| tool.name == "workgraph_wait")
        .map(|tool| tool.input_schema.clone())
        .expect("the raw WorkGraph tools define workgraph_wait");
    assert!(
        raw_wait["properties"].get("waiter").is_some(),
        "the raw WorkGraph wait takes the waiter as an argument: {raw_wait}"
    );

    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).workgraph(true);
    let tool_defs = run_and_capture_tool_defs(factory, workgraph_build_config(raw_tools)).await;

    let wait = tool_defs
        .iter()
        .find(|tool| tool.name == "workgraph_wait")
        .expect("an agent built with WorkGraph tools is offered workgraph_wait");
    assert!(
        wait.input_schema["properties"].get("waiter").is_none(),
        "the agent must not be offered a waiter argument: {}",
        wait.input_schema
    );
    let required = wait.input_schema["required"]
        .as_array()
        .expect("required arguments of workgraph_wait");
    assert!(
        !required.iter().any(|name| name == "waiter"),
        "the agent must not be required to name a waiter: {}",
        wait.input_schema
    );
    for argument in ["id", "until", "deadline_at"] {
        assert!(
            required.iter().any(|name| name == argument),
            "workgraph_wait still requires `{argument}`: {}",
            wait.input_schema
        );
    }
}

/// Nothing fires, nothing is offered: an agent built over a store that no
/// host has lent a timer to gets the WorkGraph tools without the wait.
#[tokio::test]
async fn build_agent_over_a_store_without_a_timer_is_not_offered_workgraph_wait() {
    let (tools, _slot) = test_workgraph_tools_and_timer_slot();
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).workgraph(true);
    let tool_names = run_and_capture_tool_names(factory, workgraph_build_config(tools)).await;

    assert!(
        tool_names.iter().any(|name| name == "workgraph_create"),
        "the agent has the WorkGraph tools: {tool_names:?}"
    );
    assert!(
        !tool_names.iter().any(|name| name == "workgraph_wait"),
        "no host fires a deadline for this store, so no wait is offered: {tool_names:?}"
    );
}

/// An agent built before a host lends its timer is offered the wait from
/// the next turn after the timer is installed, and no longer once the host
/// has taken the timer back: the tools of a turn are listed for that turn.
#[tokio::test]
async fn an_agent_built_before_the_timer_is_installed_is_offered_the_wait_while_it_is() {
    let (tools, slot) = test_workgraph_tools_and_timer_slot();
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).workgraph(true);
    let capture: Arc<CaptureClient> = Arc::new(CaptureClient::default());
    let mut build_config = workgraph_build_config(tools);
    build_config.llm_client_override = Some(capture.clone());
    let mut agent = factory
        .build_agent(build_config, &Config::default())
        .await
        .unwrap();
    let offered = |capture: &CaptureClient| {
        capture
            .tool_names()
            .iter()
            .any(|name| name == "workgraph_wait")
    };

    agent
        .run("a turn before any host".to_string().into())
        .await
        .unwrap();
    assert!(!offered(&capture), "{:?}", capture.tool_names());

    let timer: Arc<dyn meerkat_workgraph::WorkWaitTimer> = Arc::new(TestWaitTimer);
    slot.install(Arc::clone(&timer));
    agent
        .run("a turn while a host serves".to_string().into())
        .await
        .unwrap();
    assert!(
        offered(&capture),
        "the wait is offered once a timer is installed: {:?}",
        capture.tool_names()
    );

    assert!(slot.clear_if(&timer));
    agent
        .run("a turn after the host stopped".to_string().into())
        .await
        .unwrap();
    assert!(
        !offered(&capture),
        "the wait is no longer offered once the timer is gone: {:?}",
        capture.tool_names()
    );
}

#[tokio::test]
async fn build_agent_without_scheduler_keeps_injected_scheduler_tools_hidden() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).schedule(false);
    let tool_names = run_and_capture_tool_names(
        factory,
        AgentBuildConfig {
            override_mob: ToolCategoryOverride::Enable,
            schedule_tools: Some(Arc::new(ScheduleToolDispatcher::new(ScheduleService::new(
                Arc::new(MemoryScheduleStore::default()),
            )))),
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        },
    )
    .await;

    assert!(
        !tool_names
            .iter()
            .any(|name| name == "meerkat_schedule_create")
    );
}

#[cfg(feature = "comms")]
#[tokio::test]
async fn build_agent_composes_scheduler_alongside_comms_and_mob() {
    let temp = tempfile::tempdir().unwrap();
    let comms_config = ResolvedCommsConfig {
        enabled: true,
        name: "test-scheduler-comms".into(),
        inproc_namespace: None,
        listen_tcp: None,
        listen_uds: None,
        advertise_address: None,
        event_listen_tcp: None,
        #[cfg(unix)]
        event_listen_uds: None,
        identity_dir: temp.path().join("identity"),
        trusted_peers_path: temp.path().join("trusted_peers.json"),
        comms_config: Default::default(),
        auth: Default::default(),
        require_peer_auth: false,
        allow_external_unauthenticated: false,
        pairing_password: None,
    };
    let comms_runtime = Arc::new(
        CommsRuntime::new_with_silent_intents(comms_config, Arc::new(Default::default()))
            .await
            .unwrap(),
    );
    let peer_a_pubkey = Keypair::generate().public_key();
    add_trusted_peer_with_generated_authority(
        Arc::clone(&comms_runtime),
        meerkat_core::comms::TrustedPeerDescriptor::unsigned_with_pubkey(
            "peer-a",
            peer_a_pubkey.to_peer_id().to_string(),
            *peer_a_pubkey.as_bytes(),
            "tcp://127.0.0.1:9999",
        )
        .expect("trusted peer descriptor"),
    )
    .await;
    let factory = temp_factory(&temp)
        .comms(true)
        .with_comms_runtime(comms_runtime)
        .schedule(true)
        .mob(true)
        .mob_tools_factory(Arc::new(StaticMobToolsFactory {
            dispatcher: Arc::new(NamedDispatcher::new("mob_probe")),
        }));

    let tool_names = run_and_capture_tool_names(
        factory,
        AgentBuildConfig {
            mob_tool_authority_context: Some(create_test_authority()),
            schedule_tools: Some(Arc::new(ScheduleToolDispatcher::new(ScheduleService::new(
                Arc::new(MemoryScheduleStore::default()),
            )))),
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        },
    )
    .await;

    assert!(tool_names.iter().any(|name| name == "send_message"));
    assert!(tool_names.iter().any(|name| name == "peers"));
    assert!(
        tool_names
            .iter()
            .any(|name| name == "meerkat_schedule_create")
    );
    assert!(tool_names.iter().any(|name| name == "mob_probe"));
}

/// 6. `build_agent` with `resume_session` preserves existing session messages.
#[tokio::test]
async fn build_agent_with_resume_preserves_messages() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    // Create a session with existing messages
    let mut session = Session::new();
    session.push(meerkat_core::Message::User(UserMessage::text(
        "Previous question".to_string(),
    )));
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Inherit,
                shell: ToolCategoryOverride::Inherit,
                comms: ToolCategoryOverride::Inherit,
                mob: ToolCategoryOverride::Inherit,
                memory: ToolCategoryOverride::Inherit,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    // The session should contain the previous user message (and a system prompt)
    let messages = agent.session().messages();
    let has_previous = messages.iter().any(|m| {
        if let meerkat_core::Message::User(u) = m {
            u.text_content() == "Previous question"
        } else {
            false
        }
    });
    assert!(
        has_previous,
        "Resumed session should preserve prior messages"
    );
}

/// 7. `build_agent` with `resume_session` uses stored metadata as defaults.
#[tokio::test]
async fn build_agent_with_resume_uses_stored_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    // Create a session with metadata already set
    let mut session = Session::new();
    let original_metadata = SessionMetadata {
        model_fallback: None,
        schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
        model: "claude-sonnet-4-5".to_string(),
        max_tokens: 4096,
        structured_output_retries: 2,
        provider: Provider::Anthropic,
        // K2: durable metadata carries the typed override directly.
        provider_params: Some(meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
            provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::Anthropic(
                meerkat_core::lifecycle::run_primitive::AnthropicProviderTag {
                    thinking: Some(
                        meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig::Enabled {
                            budget_tokens: 2048,
                        },
                    ),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
        self_hosted_server_id: None,
        tooling: SessionTooling {
            builtins: ToolCategoryOverride::Enable,
            shell: ToolCategoryOverride::Disable,
            comms: ToolCategoryOverride::Disable,
            mob: ToolCategoryOverride::Disable,
            memory: ToolCategoryOverride::Disable,
            schedule: ToolCategoryOverride::Enable,
            workgraph: ToolCategoryOverride::Enable,
            image_generation: ToolCategoryOverride::Inherit,
            web_search: ToolCategoryOverride::Inherit,
            tool_access_policy: None,
            spawn_tool_access_policy: None,
            application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
            active_skills: None,
            grant_gated: Default::default(),
        },
        keep_alive: false,
        comms_name: Some("persisted-resume-name".to_string()),
        peer_meta: Some(
            meerkat_core::PeerMeta::default()
                .with_label("mob_id", "mob-a")
                .with_label("role", "worker")
                .with_label("meerkat_id", "w-1"),
        ),
        realm_id: None,
        instance_id: None,
        backend: None,
        config_generation: None,
        auth_binding: None,
        mob_member_binding: None,
    };
    session.set_session_metadata(original_metadata).unwrap();

    // Resume with the same model (simulating the normal resume flow).
    // The resumed metadata enables WorkGraph (tooling.workgraph = Enable);
    // post-#109 an explicit WorkGraph enable must be deliverable, so the build
    // is realm-scoped (the typed RealmId owns the WorkGraph store scope) rather
    // than relying on the removed "default" slug fallback.
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        provider: Some(Provider::OpenAI),
        max_tokens: Some(1024),
        workgraph_tools: Some(test_workgraph_tools()),
        workgraph_namespace_grant: Some(
            meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap(),
        ),
        provider_params: Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                temperature: Some(0.1),
                ..Default::default()
            },
        ),
        realm_id: Some(meerkat_core::RealmId::parse("dev").expect("valid realm")),
        ..AgentBuildConfig::new("gpt-5.4")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(metadata.model, "claude-sonnet-4-5");
    assert_eq!(metadata.max_tokens, 4096);
    assert_eq!(metadata.provider, Provider::Anthropic);
    assert_eq!(
        metadata.provider_params,
        Some(meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
            provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::Anthropic(
                meerkat_core::lifecycle::run_primitive::AnthropicProviderTag {
                    thinking: Some(
                        meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig::Enabled {
                            budget_tokens: 2048,
                        },
                    ),
                    ..Default::default()
                },
            )),
            ..Default::default()
        })
    );
    assert_eq!(
        metadata.comms_name.as_deref(),
        Some("persisted-resume-name"),
        "resumed durable comms identity should win over current build defaults"
    );
    assert_eq!(
        metadata.tooling.schedule,
        ToolCategoryOverride::Enable,
        "resumed durable schedule exposure intent should survive the factory metadata merge"
    );
    assert_eq!(
        metadata.tooling.workgraph,
        ToolCategoryOverride::Enable,
        "resumed durable WorkGraph exposure intent should survive the factory metadata merge"
    );
    assert_eq!(
        metadata
            .peer_meta
            .as_ref()
            .and_then(|meta| meta.labels.get("meerkat_id")),
        Some(&"w-1".to_string()),
        "resumed durable peer metadata should be preserved"
    );
}

/// Fail-closed contract (post-#850): a WorkGraph-enabled non-wasm build with
/// no supplied dispatcher (and no surface-installed default) must refuse to
/// build with the typed Config error instead of silently falling back to an
/// in-memory store.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn build_agent_workgraph_enabled_without_dispatcher_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Disable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Disable,
                workgraph: ToolCategoryOverride::Enable,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        provider: Some(Provider::Anthropic),
        max_tokens: Some(1024),
        realm_id: Some(meerkat_core::RealmId::parse("dev").expect("valid realm")),
        workgraph_namespace_grant: Some(
            meerkat::WorkGraphNamespaceGrant::new("dev", "default").unwrap(),
        ),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let Err(error) = factory.build_agent(build_config, &config).await else {
        panic!("WorkGraph enable without a dispatcher must fail the build closed");
    };
    assert!(
        error.to_string().contains("without a supplied dispatcher"),
        "expected the typed fail-closed Config error, got: {error}"
    );
}

/// A dispatcher does not imply namespace authority. Any profile that resolves
/// WorkGraph on without a host-issued grant must fail loudly at build time.
#[tokio::test]
async fn build_agent_workgraph_enabled_without_namespace_grant_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        provider: Some(Provider::Anthropic),
        max_tokens: Some(1024),
        realm_id: Some(meerkat_core::RealmId::parse("dev").expect("valid realm")),
        override_workgraph: ToolCategoryOverride::Enable,
        workgraph_tools: Some(test_workgraph_tools()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let Err(error) = factory.build_agent(build_config, &config).await else {
        panic!("WorkGraph enable without a namespace grant must fail the build closed");
    };
    assert!(
        matches!(error, BuildAgentError::Config(_))
            && error.to_string().contains("host-issued namespace grant"),
        "expected the typed missing-grant Config error, got: {error}"
    );
}

/// The whole text of that refusal. A mob says the same words where it
/// refuses to place a member that would be given the work order tools while
/// the mob holds no WorkGraph service (meerkat-mob's
/// `placed_work_orders_without_a_workgraph`): such a member has no build on
/// the controlling host, so the mob repeats what a local member's build
/// ends with. A change of this text is a change of that one.
#[tokio::test]
async fn the_missing_namespace_grant_refusal_keeps_its_whole_text() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        provider: Some(Provider::Anthropic),
        max_tokens: Some(1024),
        realm_id: Some(meerkat_core::RealmId::parse("dev").expect("valid realm")),
        override_workgraph: ToolCategoryOverride::Enable,
        workgraph_tools: Some(test_workgraph_tools()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let Err(error) = factory.build_agent(build_config, &config).await else {
        panic!("WorkGraph enable without a namespace grant must fail the build closed");
    };
    assert_eq!(
        error.to_string(),
        "Config error: WorkGraph tools enabled without a host-issued namespace grant"
    );
}

#[tokio::test]
async fn build_agent_with_resume_preserves_explicit_override_masked_fields() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: Some(
                meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                    thinking_budget_tokens: Some(2048),
                    ..Default::default()
                },
            ),
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Disable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: true,
            comms_name: Some("persisted-name".to_string()),
            peer_meta: Some(meerkat_core::PeerMeta::default().with_label("role", "persisted")),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let mut build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        provider: Some(Provider::OpenAI),
        max_tokens: Some(1024),
        // The specific knob doesn't matter for the override-mask contract
        // this test exercises; the typed override carries it directly (K2).
        provider_params: Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(
                    meerkat_core::lifecycle::run_primitive::OpenAiProviderTag {
                        reasoning_effort: Some(
                            meerkat_core::lifecycle::run_primitive::ReasoningEffort::Low,
                        ),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            },
        ),
        keep_alive: false,
        comms_name: Some("explicit-name".to_string()),
        peer_meta: Some(meerkat_core::PeerMeta::default().with_label("role", "explicit")),
        ..AgentBuildConfig::new("gpt-5.4")
    };
    build_config.resume_override_mask.model = true;
    build_config.resume_override_mask.provider = true;
    build_config.resume_override_mask.max_tokens = true;
    build_config.resume_override_mask.provider_params = true;
    build_config.resume_override_mask.keep_alive = true;
    build_config.resume_override_mask.comms_name = true;
    build_config.resume_override_mask.peer_meta = true;

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");

    assert_eq!(metadata.model, "gpt-5.4");
    assert_eq!(metadata.provider, Provider::OpenAI);
    assert_eq!(metadata.max_tokens, 1024);
    assert_eq!(
        metadata.provider_params,
        Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(
                    meerkat_core::lifecycle::run_primitive::OpenAiProviderTag {
                        reasoning_effort: Some(
                            meerkat_core::lifecycle::run_primitive::ReasoningEffort::Low,
                        ),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            }
        )
    );
    assert!(!metadata.keep_alive);
    assert_eq!(metadata.comms_name.as_deref(), Some("explicit-name"));
    assert_eq!(
        metadata
            .peer_meta
            .as_ref()
            .and_then(|meta| meta.labels.get("role")),
        Some(&"explicit".to_string())
    );
}

#[tokio::test]
async fn explicit_resume_prompts_append_without_rewriting_prior_systems() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.agent.system_prompt = Some("Current config prompt should not be applied".to_string());

    let mut session = Session::new();
    session.append_system_message("Persisted system prompt".to_string());
    session.push(meerkat_core::Message::User(UserMessage::text(
        "durable conversation".to_string(),
    )));
    session.append_system_message("ordinary later System fact".to_string());
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .unwrap();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let original_messages = session.messages().to_vec();
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        system_prompt: meerkat::SystemPromptOverride::Set("Persisted system prompt".to_string()),
        ..AgentBuildConfig::new("gpt-5.4")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    assert_eq!(
        &agent.session().messages()[..original_messages.len()],
        original_messages.as_slice(),
        "explicit resume prompt must preserve every prior transcript row"
    );
    assert_eq!(
        agent.session().messages().len(),
        original_messages.len() + 1
    );
    assert!(matches!(
        agent.session().messages().last(),
        Some(meerkat_core::Message::System(message))
            if message.content.contains("Persisted system prompt")
    ));

    let once_resumed_messages = agent.session().messages().to_vec();
    let rematerialized = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                resume_session: Some(agent.session().clone()),
                system_prompt: meerkat::SystemPromptOverride::Set(
                    "host config changed while the process was down".to_string(),
                ),
                ..AgentBuildConfig::new("gpt-5.4")
            },
            &config,
        )
        .await
        .unwrap();
    assert_eq!(
        &rematerialized.session().messages()[..once_resumed_messages.len()],
        once_resumed_messages.as_slice(),
        "a later explicit resume prompt must append without replacing or deduplicating"
    );
    assert_eq!(
        rematerialized.session().messages().len(),
        once_resumed_messages.len() + 1
    );
    assert!(matches!(
        rematerialized.session().messages().last(),
        Some(meerkat_core::Message::System(message))
            if message
                .content
                .contains("host config changed while the process was down")
    ));
}

#[tokio::test]
async fn build_agent_with_resume_preserves_explicit_inherit_tool_override() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).builtins(false);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Inherit,
                comms: ToolCategoryOverride::Inherit,
                mob: ToolCategoryOverride::Inherit,
                memory: ToolCategoryOverride::Inherit,
                schedule: ToolCategoryOverride::Enable,
                workgraph: ToolCategoryOverride::Enable,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let mut build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        override_builtins: ToolCategoryOverride::Inherit,
        override_schedule: ToolCategoryOverride::Disable,
        override_workgraph: ToolCategoryOverride::Disable,
        ..AgentBuildConfig::new("gpt-5.4")
    };
    build_config.resume_override_mask.override_builtins = true;
    build_config.resume_override_mask.override_schedule = true;
    build_config.resume_override_mask.override_workgraph = true;

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");

    assert_eq!(metadata.tooling.builtins, ToolCategoryOverride::Inherit);
    assert_eq!(metadata.tooling.schedule, ToolCategoryOverride::Disable);
    assert_eq!(metadata.tooling.workgraph, ToolCategoryOverride::Disable);
}

// Regression for dogma row #76: the facade must carry `override_comms`
// through the full resume-override pipeline — apply_build copy, mask-OR
// (explicit override wins over persisted), and mask-rehydration (persisted
// value survives when the caller did not set the mask). Comms previously had
// the typed field plumbed in core + on the build struct, but the facade
// dropped it at all three seams, so a resumed turn silently re-derived comms
// tooling from the build default instead of honoring the explicit override.
#[tokio::test]
async fn build_agent_with_resume_carries_explicit_comms_override_and_rehydrates() {
    fn session_with_comms(comms: ToolCategoryOverride) -> Session {
        let mut session = Session::new();
        session
            .set_session_metadata(SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
                model: "claude-sonnet-4-5".to_string(),
                max_tokens: 4096,
                structured_output_retries: 2,
                provider: Provider::Anthropic,
                provider_params: None,
                self_hosted_server_id: None,
                tooling: SessionTooling {
                    builtins: ToolCategoryOverride::Enable,
                    shell: ToolCategoryOverride::Inherit,
                    comms,
                    mob: ToolCategoryOverride::Inherit,
                    memory: ToolCategoryOverride::Inherit,
                    schedule: ToolCategoryOverride::Inherit,
                    workgraph: ToolCategoryOverride::Inherit,
                    image_generation: ToolCategoryOverride::Inherit,
                    web_search: ToolCategoryOverride::Inherit,
                    tool_access_policy: None,
                    spawn_tool_access_policy: None,
                    application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                    active_skills: None,
                    grant_gated: Default::default(),
                },
                keep_alive: false,
                comms_name: None,
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: None,
            })
            .unwrap();
        session
    }

    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    // Explicit-override leg: caller sets override_comms + its mask bit, so the
    // explicit Disable must win over the persisted Enable.
    let mut explicit = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session_with_comms(ToolCategoryOverride::Enable)),
        override_comms: ToolCategoryOverride::Disable,
        ..AgentBuildConfig::new("gpt-5.4")
    };
    explicit.resume_override_mask.override_comms = true;

    let agent = factory.build_agent(explicit, &config).await.unwrap();
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(
        metadata.tooling.comms,
        ToolCategoryOverride::Disable,
        "explicit override_comms must win over the persisted comms tooling on resume"
    );

    // Rehydration leg: caller leaves override_comms at Inherit with no mask
    // bit, so the persisted Enable must survive instead of collapsing to the
    // build default.
    let rehydrate = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session_with_comms(ToolCategoryOverride::Enable)),
        ..AgentBuildConfig::new("gpt-5.4")
    };

    let agent = factory.build_agent(rehydrate, &config).await.unwrap();
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(
        metadata.tooling.comms,
        ToolCategoryOverride::Enable,
        "persisted comms tooling must rehydrate when the caller sets no explicit override"
    );
}

#[cfg(feature = "comms")]
#[tokio::test]
async fn build_agent_with_resume_preserves_session_scoped_inproc_peer_id() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).runtime_root(temp.path());
    let mut config = Config::default();
    config.comms.mode = meerkat_core::CommsRuntimeMode::Inproc;

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Enable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: Some("resume-peer".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session.clone()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let peer_id = agent
        .comms_arc()
        .and_then(|runtime| runtime.public_key())
        .expect("resumed agent should have inproc comms identity");
    drop(agent);

    let rebuilt = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                resume_session: Some(session),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &config,
        )
        .await
        .unwrap();
    let rebuilt_peer_id = rebuilt
        .comms_arc()
        .and_then(|runtime| runtime.public_key())
        .expect("rebuilt resumed agent should have inproc comms identity");

    assert_eq!(
        rebuilt_peer_id, peer_id,
        "same resumed session_id should preserve the inproc comms peer_id"
    );
}

#[cfg(feature = "comms")]
#[tokio::test]
async fn build_agent_with_resume_preserves_session_scoped_inproc_peer_id_across_runtime_roots() {
    let identity_home = tempfile::tempdir().unwrap();
    let temp_a = tempfile::tempdir().unwrap();
    let factory_a = temp_factory(&temp_a)
        .runtime_root(temp_a.path())
        .user_config_root(identity_home.path());
    let temp_b = tempfile::tempdir().unwrap();
    let factory_b = temp_factory(&temp_b)
        .runtime_root(temp_b.path())
        .user_config_root(identity_home.path());
    let mut config = Config::default();
    config.comms.mode = meerkat_core::CommsRuntimeMode::Inproc;

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Enable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: Some("resume-peer-across-roots".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build = |session: Session| AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(session),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent_a = factory_a
        .build_agent(build(session.clone()), &config)
        .await
        .unwrap();
    let peer_id_a = agent_a
        .comms_arc()
        .and_then(|runtime| runtime.public_key())
        .expect("first resumed agent should have inproc comms identity");
    drop(agent_a);

    let agent_b = factory_b
        .build_agent(build(session), &config)
        .await
        .unwrap();
    let peer_id_b = agent_b
        .comms_arc()
        .and_then(|runtime| runtime.public_key())
        .expect("second resumed agent should have inproc comms identity");

    assert_eq!(
        peer_id_b, peer_id_a,
        "same resumed session_id should preserve peer_id even when runtime roots differ"
    );
}

/// The comms identity root a factory reports
/// (`AgentFactory::session_comms_identity_root`, which a session service over
/// it reports for a mob's dormant seats) is the root its builds keep each
/// session's key pair under: a build with a comms name keys its session-scoped
/// in-process runtime from `<root>/<session id>`.
#[cfg(feature = "comms")]
#[tokio::test]
async fn the_reported_session_comms_identity_root_is_where_a_build_keeps_the_key() {
    let identity_home = tempfile::tempdir().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp)
        .runtime_root(temp.path())
        .user_config_root(identity_home.path());
    let mut config = Config::default();
    config.comms.mode = meerkat_core::CommsRuntimeMode::Inproc;

    let meerkat_core::SessionCommsIdentityRoot::Durable(root) =
        factory.session_comms_identity_root()
    else {
        panic!("a factory with a user config root reports a durable root")
    };
    assert_eq!(
        root,
        identity_home
            .path()
            .join(".rkat")
            .join("session_comms_identity")
    );

    let agent = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                comms_name: Some("reported-root-peer".to_string()),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &config,
        )
        .await
        .unwrap();
    let public_key = agent
        .comms_arc()
        .and_then(|runtime| runtime.public_key_bytes())
        .expect("a build with a comms name has a session-scoped comms identity");
    let keys = root.join(agent.session().id().to_string());
    assert!(
        keys.join("identity.key").is_file(),
        "the build keeps the session's key pair under the reported root"
    );
    assert_eq!(
        std::fs::read(keys.join("identity.pub")).unwrap(),
        public_key.to_vec(),
        "the key under the reported root is the one the built runtime uses"
    );
}

/// 8. `build_agent` applies system_prompt override.
#[tokio::test]
async fn build_agent_applies_system_prompt_override() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let custom_prompt = "You are a helpful test assistant.".to_string();
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        system_prompt: meerkat::SystemPromptOverride::Set(custom_prompt.clone()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    let messages = agent.session().messages();
    assert!(!messages.is_empty(), "Session should have messages");
    match &messages[0] {
        meerkat_core::Message::System(sys) => {
            assert!(
                sys.content.contains("You are a helpful test assistant"),
                "System prompt should contain override, got: {}",
                sys.content
            );
        }
        other => panic!("First message should be System, got: {other:?}"),
    }
}

/// 9. `build_agent` with keep_alive but no comms_name fails.
#[cfg(feature = "comms")]
#[tokio::test]
async fn build_agent_keep_alive_without_comms_name_fails() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        keep_alive: true,
        comms_name: None,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let result = factory.build_agent(build_config, &config).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("Expected KeepAliveRequiresCommsName error"),
    };
    assert!(
        matches!(err, BuildAgentError::KeepAliveRequiresCommsName),
        "Should be KeepAliveRequiresCommsName, got: {err:?}"
    );
}

#[tokio::test]
async fn build_agent_rejects_invalid_inline_peer_notification_threshold() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        max_inline_peer_notifications: Some(-2),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let result = factory.build_agent(build_config, &config).await;
    let err = match result {
        Err(e) => e,
        Ok(_) => panic!("Expected Config error for invalid threshold"),
    };
    assert!(
        matches!(err, BuildAgentError::Config(_)),
        "Should be Config error, got: {err:?}"
    );
    assert!(
        err.to_string()
            .contains("max_inline_peer_notifications=-2 is invalid")
    );
}

/// 10. `build_agent` with explicit provider skips inference.
#[tokio::test]
async fn build_agent_with_explicit_provider() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        provider: Some(Provider::Anthropic),
        ..AgentBuildConfig::new("my-custom-model")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(metadata.provider, Provider::Anthropic);
    assert_eq!(metadata.model, "my-custom-model");
}

/// 11. `build_agent` uses the catalog output cap for an unpinned thinking model.
#[tokio::test]
async fn build_agent_uses_model_aware_default_max_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let expected_max_tokens = 64_000;

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        // max_tokens: None -- should use the catalog-owned thinking-model cap
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();

    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(
        metadata.max_tokens, expected_max_tokens,
        "Should use catalog max_output_tokens for an unpinned thinking model"
    );
}

// ---------------------------------------------------------------------------
// Phase 6: Skills Factory Wiring Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_preload_none_generates_inventory() {
    let factory = AgentFactory::new("/tmp/test-store");
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        preload_skills: None, // No pre-loading → inventory mode
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    // Agent should build successfully even with no skills on disk
    // (empty directories produce empty inventory, which is fine)
    let _ = agent;
}

#[tokio::test]
async fn test_enabled_false_skips_skills() {
    let factory = AgentFactory::new("/tmp/test-store");
    let mut config = Config::default();
    config.skills.enabled = false;

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent.session().session_metadata().unwrap();
    // Skills should not be active when disabled
    assert!(metadata.tooling.active_skills.is_none());
}

#[cfg(feature = "skills")]
#[tokio::test]
async fn test_preload_missing_skill_fails_build() {
    let factory = AgentFactory::new("/tmp/test-store");
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        preload_skills: Some(vec![meerkat_core::skills::SkillKey::builtin(
            meerkat_core::skills::SkillName::parse("nonexistent-skill").expect("valid skill name"),
        )]),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let result = factory.build_agent(build_config, &config).await;
    assert!(
        result.is_err(),
        "Should fail when preloading a nonexistent skill"
    );
}

#[cfg(feature = "skills")]
#[tokio::test]
async fn test_mixed_validity_skills_quarantine_preserves_valid_preload() {
    let temp = tempfile::tempdir().unwrap();
    let skills_root = temp.path().join(".rkat/skills");
    tokio::fs::create_dir_all(skills_root.join("valid-skill"))
        .await
        .unwrap();
    tokio::fs::create_dir_all(skills_root.join("broken-skill"))
        .await
        .unwrap();
    tokio::fs::write(
        skills_root.join("valid-skill/SKILL.md"),
        "---\nname: valid-skill\ndescription: Valid skill\n---\n\n# Valid",
    )
    .await
    .unwrap();
    // Invalid on purpose: frontmatter name does not match directory slug.
    tokio::fs::write(
        skills_root.join("broken-skill/SKILL.md"),
        "---\nname: wrong-name\ndescription: Invalid skill\n---\n\n# Invalid",
    )
    .await
    .unwrap();

    let factory = temp_factory(&temp).project_root(temp.path());
    let config = Config::default();

    let valid_build = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        preload_skills: Some(vec![meerkat_core::skills::SkillKey::new(
            meerkat_core::skills::SourceUuid::project_local(),
            meerkat_core::skills::SkillName::parse("valid-skill").expect("valid skill name"),
        )]),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let valid_result = factory.build_agent(valid_build, &config).await;
    assert!(
        valid_result.is_ok(),
        "Expected valid skill preload to succeed despite quarantined sibling; got: {:?}",
        valid_result.err()
    );
    let metadata = valid_result
        .unwrap()
        .session()
        .session_metadata()
        .expect("valid preload session metadata");
    assert_eq!(
        metadata.tooling.active_skills,
        Some(vec![meerkat_core::skills::SkillKey::new(
            meerkat_core::skills::SourceUuid::project_local(),
            meerkat_core::skills::SkillName::parse("valid-skill").expect("valid skill name"),
        )]),
        "session metadata should persist only the explicitly preloaded skills"
    );

    let invalid_build = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        preload_skills: Some(vec![meerkat_core::skills::SkillKey::new(
            meerkat_core::skills::SourceUuid::project_local(),
            meerkat_core::skills::SkillName::parse("broken-skill").expect("valid skill name"),
        )]),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let invalid_result = factory.build_agent(invalid_build, &config).await;
    assert!(
        invalid_result.is_err(),
        "Expected quarantined invalid skill preload to fail deterministically"
    );
}

#[cfg(feature = "skills")]
#[tokio::test]
async fn test_resume_does_not_mutate_persisted_active_skills_when_current_surface_cannot_load_them()
{
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let mut resumed = Session::new();
    resumed.push(meerkat::Message::User(UserMessage::text(
        "Remember the codename ResumeOtter.",
    )));
    resumed
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".into(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Disable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: Some(vec![meerkat_core::skills::SkillKey::builtin(
                    meerkat_core::skills::SkillName::parse("nonexistent-legacy-skill")
                        .expect("valid skill name"),
                )]),
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .expect("resume metadata");

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        resume_session: Some(resumed),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory
        .build_agent(build_config, &config)
        .await
        .expect("resume should drop incompatible persisted active skills");
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session should have metadata");
    assert_eq!(
        metadata.tooling.active_skills,
        Some(vec![meerkat_core::skills::SkillKey::builtin(
            meerkat_core::skills::SkillName::parse("nonexistent-legacy-skill")
                .expect("valid skill name"),
        )]),
        "resume may drop unavailable skills from the live surface projection, but it must not rewrite durable session behavior truth"
    );
}

/// Every `skill_resolution_failed` the build queued on its event channel:
/// the key it names and its reason, in order.
#[cfg(feature = "skills")]
fn skill_resolution_failures(
    events: &mut tokio::sync::mpsc::Receiver<meerkat::AgentEvent>,
) -> Vec<(
    Option<meerkat_core::skills::SkillKey>,
    meerkat_core::SkillResolutionFailureReason,
)> {
    let mut failures = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let meerkat::AgentEvent::SkillResolutionFailed { skill_key, reason } = event {
            failures.push((skill_key, reason));
        }
    }
    failures
}

/// A project with one skill, `valid-skill`, in its `.rkat/skills`.
#[cfg(feature = "skills")]
async fn project_with_one_skill() -> (tempfile::TempDir, meerkat_core::skills::SkillKey) {
    let temp = tempfile::tempdir().unwrap();
    let skill = temp.path().join(".rkat/skills/valid-skill");
    tokio::fs::create_dir_all(&skill).await.unwrap();
    tokio::fs::write(
        skill.join("SKILL.md"),
        "---\nname: valid-skill\ndescription: Valid skill\n---\n\n# Valid",
    )
    .await
    .unwrap();
    let key = meerkat_core::skills::SkillKey::new(
        meerkat_core::skills::SourceUuid::project_local(),
        meerkat_core::skills::SkillName::parse("valid-skill").expect("valid skill name"),
    );
    (temp, key)
}

/// A preloaded skill that does not resolve does not fail a build that is
/// given a session to build on, and every stock surface gives a new session
/// one: it mints under an id assigned beforehand. The session starts with
/// the preloaded skills that resolve. The build reports each one it left
/// out with a typed `skill_resolution_failed` event that carries the key as
/// it was asked for, and its warning names that key.
#[cfg(feature = "skills")]
#[tokio::test]
async fn a_mint_on_a_carried_session_leaves_an_unresolvable_preload_out_and_reports_it() {
    let sink = LogSink::default();
    let make_subscriber = |sink: LogSink| {
        tracing_subscriber::fmt()
            .with_writer(sink)
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .finish()
    };
    // Register both dispatchers through the same concrete subscriber factory.
    let _anchor = tracing::Dispatch::new(make_subscriber(LogSink::default()));
    let _guard = tracing::subscriber::set_default(make_subscriber(sink.clone()));

    let (temp, valid) = project_with_one_skill().await;
    let factory = temp_factory(&temp).project_root(temp.path());
    let missing = meerkat_core::skills::SkillKey::builtin(
        meerkat_core::skills::SkillName::parse("nonexistent-skill").expect("valid skill name"),
    );
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(64);
    // The session a runtime-backed surface assigns before the build: empty,
    // with its runtime's bindings.
    let session = Session::new();
    let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
    let bindings = machine
        .prepare_bindings(session.id().clone())
        .await
        .expect("runtime bindings");

    let agent = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                resume_session: Some(session),
                resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                preload_skills: Some(vec![valid.clone(), missing.clone()]),
                event_tx: Some(event_tx),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("the build leaves the unresolvable skill out and builds");

    assert_eq!(
        agent
            .session()
            .session_metadata()
            .expect("session metadata")
            .tooling
            .active_skills,
        Some(vec![valid]),
        "the session starts with the preloaded skill that resolves"
    );
    assert_eq!(
        skill_resolution_failures(&mut event_rx),
        vec![(
            Some(missing.clone()),
            meerkat_core::SkillResolutionFailureReason::NotFound {
                key: missing.clone()
            }
        )],
        "the build reports the skill it left out, once"
    );
    let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains(&missing.to_string()),
        "the warning names the skill that was left out: {log}"
    );
}

/// A true resume is as lenient: a stored active skill the current surface
/// cannot load is left out of the rebuilt agent and reported with the same
/// typed event, and the build does not fail.
#[cfg(feature = "skills")]
#[tokio::test]
async fn a_resume_leaves_an_unresolvable_stored_skill_out_and_reports_it() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let stored = meerkat_core::skills::SkillKey::builtin(
        meerkat_core::skills::SkillName::parse("nonexistent-legacy-skill")
            .expect("valid skill name"),
    );
    let mut resumed = Session::new();
    resumed.push(meerkat::Message::User(UserMessage::text(
        "Remember the codename ResumeOtter.",
    )));
    resumed
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".into(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Disable,
                shell: ToolCategoryOverride::Disable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: Some(vec![stored.clone()]),
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .expect("resume metadata");
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(64);

    factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                resume_session: Some(resumed),
                event_tx: Some(event_tx),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("the resume leaves the unresolvable stored skill out and builds");

    assert_eq!(
        skill_resolution_failures(&mut event_rx),
        vec![(
            Some(stored.clone()),
            meerkat_core::SkillResolutionFailureReason::NotFound { key: stored }
        )],
        "the resume reports the stored skill it left out, once"
    );
}

/// A build that is given no session to build on keeps the strict rule: a
/// preloaded skill that does not resolve fails it, and nothing is reported
/// as left out, because nothing was built.
#[cfg(feature = "skills")]
#[tokio::test]
async fn a_build_on_no_session_refuses_an_unresolvable_preload() {
    let (temp, valid) = project_with_one_skill().await;
    let factory = temp_factory(&temp).project_root(temp.path());
    let missing = meerkat_core::skills::SkillKey::builtin(
        meerkat_core::skills::SkillName::parse("nonexistent-skill").expect("valid skill name"),
    );
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(64);

    let refused = factory
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                preload_skills: Some(vec![valid, missing]),
                event_tx: Some(event_tx),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await;

    match refused {
        Err(BuildAgentError::Config(message)) => assert!(
            message.starts_with("Failed to preload skill"),
            "the refusal says a preload failed: {message}"
        ),
        Err(other) => panic!("a preload refusal is a configuration error, got {other}"),
        Ok(_) => panic!("a build on no session refuses an unresolvable preload"),
    }
    assert!(
        skill_resolution_failures(&mut event_rx).is_empty(),
        "a refused build reports no skill as left out"
    );
}

// ---------------------------------------------------------------------------
// Custom SessionStore tests
// ---------------------------------------------------------------------------

/// A custom session store that tracks save calls.
struct TrackingSessionStore {
    save_count: std::sync::atomic::AtomicU32,
}

impl TrackingSessionStore {
    fn new() -> Self {
        Self {
            save_count: std::sync::atomic::AtomicU32::new(0),
        }
    }

    fn save_count(&self) -> u32 {
        self.save_count.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl SessionStore for TrackingSessionStore {
    async fn save(&self, _session: &Session) -> Result<(), SessionStoreError> {
        self.save_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    async fn load(&self, _id: &SessionId) -> Result<Option<Session>, SessionStoreError> {
        Ok(None)
    }

    async fn list(
        &self,
        _filter: SessionFilter,
    ) -> Result<Vec<meerkat_core::SessionMeta>, SessionStoreError> {
        Ok(vec![])
    }

    async fn delete(&self, _id: &SessionId) -> Result<(), SessionStoreError> {
        Ok(())
    }

    async fn delete_if_current_revision(
        &self,
        _id: &SessionId,
        _expected_current_revision: &str,
    ) -> Result<bool, SessionStoreError> {
        Ok(false)
    }
}

/// 12. `build_agent` with custom session store uses the provided store.
#[tokio::test]
async fn build_agent_with_custom_session_store() {
    let store = Arc::new(TrackingSessionStore::new());
    let factory = AgentFactory::new("/unused/path").session_store(store.clone());
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let mut agent = factory.build_agent(build_config, &config).await.unwrap();

    // Store should not have been called yet (no save before run)
    assert_eq!(store.save_count(), 0);

    // Run the agent — the agent loop saves the session on completion
    let result = agent.run("Hello".to_string().into()).await.unwrap();
    assert!(result.text.contains("Hello from mock"));

    // The custom store should have received at least one save call
    assert!(
        store.save_count() > 0,
        "Custom store should have been used for saving, got {} saves",
        store.save_count()
    );
}

// ---------------------------------------------------------------------------
// Regression tests: ToolCategoryOverride upgrade semantics on resume
// ---------------------------------------------------------------------------

/// Regression: a session created before mob tools existed (mob=Inherit via
/// serde default) should NOT suppress mob tools on resume. The factory's
/// current runtime default should win.
#[tokio::test]
async fn resume_with_inherit_mob_allows_factory_default() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).mob(true); // factory enables mob
    let config = Config::default();

    // Simulate a session from a pre-mob Meerkat version:
    // mob field is Inherit (the serde default for missing/false fields).
    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Inherit, // <-- key: no opinion
                memory: ToolCategoryOverride::Inherit,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let mut build_config = AgentBuildConfig::new("claude-sonnet-4-5".to_string());
    build_config.resume_session = Some(session);
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent.session().session_metadata().unwrap();

    // Mob should stay Inherit — the session has no opinion, so it continues to
    // follow whatever the factory default is at each future resume.
    assert_eq!(
        metadata.tooling.mob,
        ToolCategoryOverride::Inherit,
        "Inherit mob must be preserved through save/resume, not collapsed to Enable"
    );
}

/// Regression: a session with mob=Disable should remain disabled on resume,
/// even if the factory now enables mob by default.
#[tokio::test]
async fn resume_with_disable_mob_stays_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).mob(true); // factory enables mob
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable, // <-- explicitly off
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let mut build_config = AgentBuildConfig::new("claude-sonnet-4-5".to_string());
    build_config.resume_session = Some(session);
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent.session().session_metadata().unwrap();

    assert_eq!(
        metadata.tooling.mob,
        ToolCategoryOverride::Disable,
        "Disable mob should be preserved on resume despite factory enabling it"
    );
}

/// Regression: metadata-only mob=Enable is a compatibility mirror on resume.
/// Without generated authority or explicit fresh override, it must not survive
/// as active build intent when the factory default disables mob.
#[tokio::test]
async fn resume_with_metadata_mob_enable_becomes_inherit() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).mob(false); // factory disables mob
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Enable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let mut build_config = AgentBuildConfig::new("claude-sonnet-4-5".to_string());
    build_config.resume_session = Some(session);
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let metadata = agent.session().session_metadata().unwrap();

    assert_eq!(
        metadata.tooling.mob,
        ToolCategoryOverride::Inherit,
        "metadata-only mob enablement must not be preserved as active authority"
    );
}

#[tokio::test]
async fn ambient_factory_mob_enable_does_not_imply_operator_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp).mob(true).mob_tools_factory(mob_factory);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(
        observed.is_empty(),
        "ambient mob defaults must not invoke a mob factory without generated authority"
    );
}

#[tokio::test]
async fn ambient_factory_mob_enable_does_not_mount_mob_dispatcher() {
    let temp = tempfile::tempdir().unwrap();
    let factory =
        temp_factory(&temp)
            .mob(true)
            .mob_tools_factory(Arc::new(StaticMobToolsFactory {
                dispatcher: Arc::new(NamedDispatcher::new("mob_probe")),
            }));

    let tool_names =
        run_and_capture_tool_names(factory, AgentBuildConfig::new("claude-sonnet-4-5")).await;

    assert!(
        !tool_names.iter().any(|name| name == "mob_probe"),
        "ambient mob defaults must not mount a mob dispatcher without generated authority"
    );
}

#[tokio::test]
async fn resumed_enable_mob_metadata_does_not_imply_operator_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp).mob(true).mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Enable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        resume_session: Some(session),
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(
        observed.is_empty(),
        "resumed metadata-only mob enablement must not invoke a mob factory without generated authority"
    );
}

#[tokio::test]
async fn resumed_enable_mob_metadata_does_not_mount_mob_surface() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Enable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        resume_session: Some(session),
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(
        observed.is_empty(),
        "metadata-only mob enablement must not request a mob surface when factory defaults disable it"
    );
    assert_eq!(
        agent.session().session_metadata().unwrap().tooling.mob,
        ToolCategoryOverride::Inherit,
        "metadata-only mob enablement must not be repersisted as active build intent"
    );
}

#[tokio::test]
async fn recovered_create_request_mob_metadata_enable_does_not_mint_operator_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp).mob(true).mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Enable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .unwrap();

    let recovered = meerkat_core::build_recovered_session(
        session,
        &meerkat_core::SurfaceSessionRecoveryOverrides::default(),
        meerkat_core::SurfaceSessionRecoveryContext::default(),
    )
    .unwrap();
    assert_eq!(
        recovered.build.override_mob,
        ToolCategoryOverride::Inherit,
        "metadata-only mob enablement must not become an explicit build override"
    );

    let request = recovered.into_deferred_create_request();
    let (event_tx, _event_rx) = tokio::sync::mpsc::channel(16);
    let mut build_config = AgentBuildConfig::from_create_session_request(&request, event_tx);
    build_config.llm_client_override = Some(Arc::new(MockLlmClient));

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(
        observed.is_empty(),
        "recovered metadata-only mob enablement must not invoke a mob factory without generated authority"
    );
}

#[tokio::test]
async fn explicit_mob_override_generates_create_only_operator_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        override_mob: ToolCategoryOverride::Enable,
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert_eq!(observed.len(), 1);
    assert_generated_create_only_authority(observed[0].as_ref());
}

/// The owning agent's model and the provider route its build resolved for
/// it, as a mob tools factory receives them.
type RecordedModelRoute = (String, Provider, Option<String>);

struct RecordingModelRouteFactory {
    observed: Arc<std::sync::Mutex<Vec<RecordedModelRoute>>>,
}

#[async_trait]
impl meerkat_core::service::MobToolsFactory for RecordingModelRouteFactory {
    async fn build_mob_tools(
        &self,
        args: meerkat_core::service::MobToolsBuildArgs,
    ) -> Result<Arc<dyn AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
        self.observed.lock().expect("recording mutex").push((
            args.model,
            args.provider,
            args.self_hosted_server_id,
        ));
        Ok(Arc::new(EmptyDispatcher))
    }
}

/// The mob tools get the provider route the agent's build resolved for its
/// model, which implicit mob helpers inherit with the model: a realm
/// `[models.<id>]` entry's provider, and a self-hosted alias's provider and
/// server.
#[tokio::test]
async fn explicit_mob_override_passes_the_resolved_provider_route_to_the_mob_tools() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let factory =
        temp_factory(&temp)
            .mob(false)
            .mob_tools_factory(Arc::new(RecordingModelRouteFactory {
                observed: Arc::clone(&observed),
            }));
    let mut config = Config::default();
    config.models.custom.insert(
        "realm-gateway-model".to_string(),
        meerkat_core::config::CustomModelConfig {
            provider: Provider::OpenAI,
            display_name: None,
            context_window: Some(200_000),
            max_input_tokens: None,
            max_output_tokens: Some(8_192),
            vision: None,
            web_search: None,
            call_timeout_secs: None,
        },
    );
    config.self_hosted.servers.insert(
        "local".to_string(),
        SelfHostedServerConfig {
            transport: SelfHostedTransport::OpenAiCompatible,
            base_url: "http://127.0.0.1:11434".to_string(),
            api_style: SelfHostedApiStyle::Responses,
        },
    );
    config.self_hosted.models.insert(
        "gemma-4-31b".to_string(),
        SelfHostedModelConfig {
            server: "local".to_string(),
            remote_model: "gemma4:31b".to_string(),
            display_name: "Gemma 4 31B".into(),
            family: "gemma-4".to_string(),
            tier: meerkat_core::model_profile::catalog::ModelTier::Supported,
            context_window: Some(256_000),
            max_input_tokens: None,
            max_output_tokens: Some(8_192),
            vision: true,
            image_tool_results: true,
            inline_video: false,
            supports_temperature: true,
            supports_thinking: false,
            supports_reasoning: false,
            supports_web_search: false,
            call_timeout_secs: Some(600),
            stream_inactivity_timeout_secs: None,
            reasoning_effort_levels: None,
        },
    );

    for model in ["realm-gateway-model", "gemma-4-31b"] {
        let build_config = AgentBuildConfig {
            override_mob: ToolCategoryOverride::Enable,
            llm_client_override: Some(Arc::new(MockLlmClient)),
            ..AgentBuildConfig::new(model)
        };
        let _agent = factory.build_agent(build_config, &config).await.unwrap();
    }
    assert_eq!(
        *observed.lock().expect("recording mutex"),
        [
            ("realm-gateway-model".to_string(), Provider::OpenAI, None),
            (
                "gemma-4-31b".to_string(),
                Provider::SelfHosted,
                Some("local".to_string())
            ),
        ]
    );
}

#[cfg(feature = "comms")]
#[tokio::test]
async fn explicit_mob_override_builds_parent_comms_identity_for_delegate_wiring() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobCommsFactory {
        observed: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .comms(true)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        override_mob: ToolCategoryOverride::Enable,
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert_eq!(observed.len(), 1);
    assert!(
        observed[0].comms_name.is_some(),
        "mob-enabled parent sessions must get a canonical comms_name so delegate() can wire helpers"
    );
    assert!(
        observed[0].comms_runtime_present,
        "mob-enabled parent sessions must get a comms runtime so delegate() can install parent<->child trust"
    );
}

#[cfg(feature = "comms")]
#[tokio::test]
async fn ambient_mob_enable_without_authority_does_not_create_parent_comms_identity() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobCommsFactory {
        observed: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .comms(true)
        .mob(true)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(
        observed.is_empty(),
        "ambient mob availability without generated authority must not invoke a mob factory"
    );
}

#[tokio::test]
async fn resumed_explicit_mob_override_generates_create_only_operator_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();

    let build_config = AgentBuildConfig {
        override_mob: ToolCategoryOverride::Enable,
        resume_session: Some(session),
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert_eq!(observed.len(), 1);
    assert_generated_create_only_authority(observed[0].as_ref());
}

#[tokio::test]
async fn explicit_mob_authority_is_forwarded_to_mob_tools_factory() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp).mob(true).mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let expected_authority = create_test_authority();
    build_config.mob_tool_authority_context = Some(expected_authority.clone());

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert_eq!(observed.as_slice(), &[Some(expected_authority)]);
    assert_eq!(
        agent.session().session_metadata().unwrap().tooling.mob,
        ToolCategoryOverride::Enable,
        "generated authority handoff should update the durable visibility mirror explicitly"
    );
}

#[tokio::test]
async fn resumed_explicit_mob_authority_is_not_erased_by_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Disable,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();
    let expected_authority = create_test_authority();

    let build_config = AgentBuildConfig {
        resume_session: Some(session),
        mob_tool_authority_context: Some(expected_authority.clone()),
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert_eq!(observed.as_slice(), &[Some(expected_authority)]);
}

#[tokio::test]
async fn explicit_mob_authority_persists_only_non_authoritative_projection() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();

    let mut build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let expected_authority = create_test_authority();
    let incarnation = expected_authority.mob_incarnations()["mob-a"];
    build_config.mob_tool_authority_context = Some(expected_authority.clone());

    let agent = factory.build_agent(build_config, &config).await.unwrap();
    assert!(agent.session().mob_tool_authority_context().is_none());
    let persisted = agent
        .session()
        .build_state()
        .and_then(|state| state.mob_tool_authority_context)
        .expect("mob authority projection should be stored");
    assert!(!persisted.is_generated_authority_context());
    assert!(!persisted.can_manage_mob("mob-a", incarnation));
}

#[tokio::test]
async fn resumed_persisted_mob_authority_is_not_forwarded_as_behavior_authority() {
    let temp = tempfile::tempdir().unwrap();
    let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mob_factory = Arc::new(RecordingMobToolsFactory {
        observed_authority_context: Arc::clone(&observed),
    });
    let factory = temp_factory(&temp)
        .mob(false)
        .mob_tools_factory(mob_factory);
    let config = Config::default();

    let mut session = Session::new();
    session
        .set_session_metadata(SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "claude-sonnet-4-5".to_string(),
            max_tokens: 2048,
            structured_output_retries: 2,
            provider: Provider::Anthropic,
            provider_params: None,
            self_hosted_server_id: None,
            tooling: SessionTooling {
                builtins: ToolCategoryOverride::Enable,
                shell: ToolCategoryOverride::Enable,
                comms: ToolCategoryOverride::Disable,
                mob: ToolCategoryOverride::Inherit,
                memory: ToolCategoryOverride::Disable,
                schedule: ToolCategoryOverride::Inherit,
                workgraph: ToolCategoryOverride::Inherit,
                image_generation: ToolCategoryOverride::Inherit,
                web_search: ToolCategoryOverride::Inherit,
                tool_access_policy: None,
                spawn_tool_access_policy: None,
                application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                active_skills: None,
                grant_gated: Default::default(),
            },
            keep_alive: false,
            comms_name: None,
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        })
        .unwrap();
    session
        .set_build_state(meerkat_core::SessionBuildState::default())
        .unwrap();
    let expected_authority = create_test_authority();
    session
        .set_mob_tool_authority_context(Some(expected_authority.clone()))
        .unwrap();

    let build_config = AgentBuildConfig {
        resume_session: Some(session),
        llm_client_override: Some(Arc::new(MockLlmClient)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let _agent = factory.build_agent(build_config, &config).await.unwrap();
    let observed = observed.lock().expect("recording mutex");
    assert!(observed.is_empty());
}

// ---------------------------------------------------------------------------
// Shared comms runtime vs per-session comms_name
// ---------------------------------------------------------------------------

/// When `with_comms_runtime` is set and the build has `comms_name`, the factory
/// must NOT use the shared runtime — it must create a per-session runtime so the
/// member gets its own keypair, inbox, and trusted-peer set. Sharing the surface
/// runtime with mob members would collapse their PeerCommsMachine state into one
/// instance, breaking peer-to-peer addressing.
///
/// This test validates both paths:
/// 1. No comms_name → build succeeds using the shared runtime
/// 2. comms_name set → build succeeds using a fresh per-session runtime
///
/// The two agents must have different peer identities (different public keys).
#[cfg(feature = "comms")]
#[tokio::test]
async fn shared_comms_runtime_skipped_when_comms_name_set() {
    let temp = tempfile::tempdir().unwrap();
    let comms_config = meerkat_comms::ResolvedCommsConfig {
        enabled: true,
        name: "shared-parent".into(),
        inproc_namespace: None,
        listen_tcp: None,
        listen_uds: None,
        advertise_address: None,
        event_listen_tcp: None,
        #[cfg(unix)]
        event_listen_uds: None,
        identity_dir: temp.path().join("identity"),
        trusted_peers_path: temp.path().join("trusted_peers.json"),
        comms_config: Default::default(),
        auth: Default::default(),
        require_peer_auth: false,
        allow_external_unauthenticated: false,
        pairing_password: None,
    };
    let shared_runtime = Arc::new(
        meerkat_comms::CommsRuntime::new_with_silent_intents(
            comms_config,
            Arc::new(std::collections::HashSet::new()),
        )
        .await
        .unwrap(),
    );
    let _shared_pubkey = shared_runtime.public_key().to_peer_id();

    // Add a sentinel peer to the shared runtime so we can detect reuse.
    let sentinel_pubkey = meerkat_comms::identity::Keypair::generate().public_key();
    add_trusted_peer_with_generated_authority(
        Arc::clone(&shared_runtime),
        meerkat_core::comms::TrustedPeerDescriptor::unsigned_with_pubkey(
            "sentinel",
            sentinel_pubkey.to_peer_id().to_string(),
            *sentinel_pubkey.as_bytes(),
            "tcp://127.0.0.1:9999",
        )
        .expect("trusted peer descriptor"),
    )
    .await;

    let factory = temp_factory(&temp).with_comms_runtime(shared_runtime);
    let config = Config::default();

    // 1. Build WITHOUT comms_name — should reuse the shared runtime.
    //    The sentinel peer should be visible.
    let parent_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        comms_name: None,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let parent_agent = factory
        .build_agent(parent_config, &config)
        .await
        .expect("parent build (no comms_name) should succeed");

    // 2. Build WITH comms_name — should get a fresh per-session runtime.
    //    The sentinel peer should NOT be visible.
    let member_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        comms_name: Some("mob/delegate/helper".to_string()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let member_agent = factory
        .build_agent(member_config, &config)
        .await
        .expect("member build (with comms_name) should succeed");

    // Verify identities differ via the session metadata stored on the agent's session.
    let parent_meta = parent_agent.session().session_metadata();
    let member_meta = member_agent.session().session_metadata();

    // The parent has no comms_name (surface identity).
    assert!(
        parent_meta
            .as_ref()
            .and_then(|m| m.comms_name.as_ref())
            .is_none(),
        "parent session should have no comms_name in metadata"
    );

    // The member has a comms_name (per-session identity).
    assert_eq!(
        member_meta
            .as_ref()
            .and_then(|m| m.comms_name.as_ref())
            .map(String::as_str),
        Some("mob/delegate/helper"),
        "member session should have its own comms_name in metadata"
    );
}

// ============================================================================
// Provider web search default tests
// ============================================================================

/// Mock client that captures provider_params from LlmRequest.
struct ParamsCaptureClient {
    /// Captured provider_params (empty object if None was passed).
    captured: Mutex<serde_json::Value>,
    provider: meerkat_core::Provider,
}

impl ParamsCaptureClient {
    fn new() -> Self {
        Self::for_provider(meerkat_core::Provider::Anthropic)
    }

    fn for_provider(provider: meerkat_core::Provider) -> Self {
        Self {
            captured: Mutex::new(serde_json::json!(null)),
            provider,
        }
    }

    fn captured_params(&self) -> Option<serde_json::Value> {
        let val = self.captured.lock().unwrap().clone();
        if val.is_null() { None } else { Some(val) }
    }
}

#[async_trait]
impl LlmClient for ParamsCaptureClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        *self.captured.lock().unwrap() = request
            .provider_params
            .as_ref()
            .map(|tag| serde_json::to_value(tag).unwrap_or(serde_json::json!({})))
            .unwrap_or(serde_json::json!({}));
        Box::pin(stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "ok".to_string(),
                meta: None,
            }),
            Ok(normalized_llm_usage(self.provider, request)),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ]))
    }
    fn provider(&self) -> meerkat_core::Provider {
        self.provider
    }
    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

#[tokio::test]
async fn web_search_default_injected_for_anthropic() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let client = Arc::new(ParamsCaptureClient::new());
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        ..AgentBuildConfig::new("claude-sonnet-4-6")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client
        .captured_params()
        .expect("should have provider_params");
    assert!(
        params.get("web_search").is_some(),
        "Anthropic catalog model should have web_search default: {params}"
    );
}

#[tokio::test]
async fn web_search_not_injected_when_config_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.provider_tools.anthropic.web_search = false;
    let client = Arc::new(ParamsCaptureClient::new());
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        ..AgentBuildConfig::new("claude-sonnet-4-6")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client.captured_params();
    let has_web_search = params.as_ref().and_then(|p| p.get("web_search")).is_some();
    assert!(
        !has_web_search,
        "web_search should not be injected when config disabled: {params:?}"
    );
}

#[tokio::test]
async fn web_search_opt_out_via_null() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let client = Arc::new(ParamsCaptureClient::new());
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        provider_params: Some(meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
            provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::Anthropic(
                meerkat_core::lifecycle::run_primitive::AnthropicProviderTag {
                    web_search: Some(
                        meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                            &serde_json::Value::Null,
                        ),
                    ),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }),
        ..AgentBuildConfig::new("claude-sonnet-4-6")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client.captured_params();
    let has_web_search = params.as_ref().and_then(|p| p.get("web_search")).is_some();
    assert!(
        !has_web_search,
        "web_search should be removed by null override: {params:?}"
    );
}

#[tokio::test]
async fn web_search_explicit_params_merged_with_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let client = Arc::new(ParamsCaptureClient::new());
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        provider_params: Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                thinking_budget_tokens: Some(5000),
                ..Default::default()
            },
        ),
        ..AgentBuildConfig::new("claude-sonnet-4-6")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client
        .captured_params()
        .expect("should have provider_params");
    assert!(
        params.get("web_search").is_some(),
        "web_search default should survive explicit param merge: {params}"
    );
    assert!(
        params.get("thinking_budget_tokens").is_some(),
        "explicit thinking_budget should project into typed Anthropic budget: {params}"
    );
}

#[tokio::test]
async fn explicit_meerkat_tool_policy_preserves_provider_search_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let client = Arc::new(ParamsCaptureClient::for_provider(
        meerkat_core::Provider::OpenAI,
    ));
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        override_builtins: ToolCategoryOverride::Disable,
        ..AgentBuildConfig::new("gpt-5.4")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client.captured_params();
    let has_web_search = params.as_ref().and_then(|p| p.get("web_search")).is_some();
    assert!(
        has_web_search,
        "explicit Meerkat tool policy should not suppress provider web_search defaults: {params:?}"
    );
}

#[tokio::test]
async fn explicit_provider_search_param_can_reenable_search_under_tool_policy() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let client = Arc::new(ParamsCaptureClient::for_provider(
        meerkat_core::Provider::OpenAI,
    ));
    let build_config = AgentBuildConfig {
        llm_client_override: Some(client.clone()),
        override_builtins: ToolCategoryOverride::Disable,
        provider_params: Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(
                    meerkat_core::lifecycle::run_primitive::OpenAiProviderTag {
                        web_search: Some(
                            meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                                &serde_json::json!({"type": "web_search"}),
                            ),
                        ),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            },
        ),
        ..AgentBuildConfig::new("gpt-5.4")
    };
    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let _ = agent.run("test".to_string().into()).await.unwrap();
    let params = client
        .captured_params()
        .expect("should have provider_params");
    assert!(
        params.get("web_search").is_some(),
        "explicit provider search override should still be honored under explicit tool policy: {params}"
    );
}

// ---------------------------------------------------------------------------
// Deferral §2: auth_binding hot-swap mid-session
// ---------------------------------------------------------------------------
//
// Dogma §12 (dynamic policy follows dynamic identity) requires that when a
// session persists a `auth_binding`, `build_llm_client_for_identity`
// pins the credential resolve to that specific realm + binding — not a
// synthesized env-default realm. The tests below cover the three failure
// modes we most care about preventing: silent realm substitution,
// swallowing of unknown realms, and ignoring a per-hot-swap override.

#[tokio::test]
async fn hot_swap_scopes_resolve_to_session_auth_binding() {
    // identity.auth_binding = Some(ref) but config.realm has no matching
    // realm → typed error. Confirms the factory no longer falls through to
    // synthesize_realm_from_config + env-default, which would have silently
    // resolved credentials belonging to a different realm in multi-tenant
    // setups.
    //
    // Assumes RKAT_TEST_CLIENT is not set in the test process env — if it
    // were, the factory would short-circuit to TestClient before even
    // reaching the auth_binding branch. Nothing else in this test file
    // sets that variable, so this assumption holds.
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let config = Config::default();
    let identity = SessionLlmIdentity {
        model: "claude-opus-4-8".to_string(),
        provider: Provider::Anthropic,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: Some(meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("tenant_a").expect("valid realm"),
            binding: meerkat_core::BindingId::parse("default").expect("valid binding"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        }),
    };
    let err = match factory
        .build_llm_client_for_identity(&config, &identity)
        .await
    {
        Ok(_) => panic!("hot-swap against unknown realm must error, not fall through"),
        Err(e) => e,
    };
    let message = err.to_string();
    assert!(
        message.contains("realm 'tenant_a' not found"),
        "expected 'realm tenant_a not found' in error, got: {message}"
    );
}

#[test]
fn session_metadata_projects_auth_binding_into_llm_identity() {
    // Dogma §1/§13: SessionMetadata is the canonical owner;
    // SessionLlmIdentity is a read/write projection. Verify round-trip.
    let conn_ref = meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::parse("prod").expect("valid realm"),
        binding: meerkat_core::BindingId::parse("openai_default").expect("valid binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    };
    let mut metadata = SessionMetadata {
        model_fallback: None,
        schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
        model: "gpt-5.4".to_string(),
        max_tokens: 1024,
        structured_output_retries: 2,
        provider: Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        tooling: SessionTooling::default(),
        keep_alive: false,
        comms_name: None,
        peer_meta: None,
        realm_id: None,
        instance_id: None,
        backend: None,
        config_generation: None,
        auth_binding: Some(conn_ref.clone()),
        mob_member_binding: None,
    };
    let identity = metadata.llm_identity();
    assert_eq!(identity.auth_binding, Some(conn_ref));

    // Overwrite via apply_llm_identity — auth_binding should change.
    let swapped_ref = meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::parse("tenant_b").expect("valid realm"),
        binding: meerkat_core::BindingId::parse("default").expect("valid binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    };
    let new_identity = SessionLlmIdentity {
        model: "gpt-5.4".to_string(),
        provider: Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: Some(swapped_ref.clone()),
    };
    metadata.apply_llm_identity(&new_identity);
    assert_eq!(metadata.auth_binding, Some(swapped_ref));
}

/// Memory enabled at the factory level (config truth) must fail closed when
/// the memory store cannot open — even with an `Inherit` per-build override.
/// Building an agent without the promised `memory_search` tool would silently
/// misreport the session's capability truth.
#[cfg(feature = "memory-store-session")]
#[tokio::test]
async fn factory_enabled_memory_open_failure_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("sessions");
    std::fs::create_dir_all(&store_path).unwrap();
    // Occupy the memory dir path with a plain file so HnswMemoryStore::open fails.
    std::fs::write(store_path.join("memory"), b"not a directory").unwrap();

    let factory = AgentFactory::new(store_path.clone()).memory(true);
    let config = Config::default();
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        // Inherit resolves against the factory-level enable: still effective.
        override_memory: ToolCategoryOverride::Inherit,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let err = factory
        .build_agent(build_config, &config)
        .await
        .err()
        .expect("enabled memory with an unopenable store must fail the build");
    match err {
        BuildAgentError::CapabilityUnavailable { capability, .. } => {
            assert_eq!(capability, "memory");
        }
        other => panic!("expected CapabilityUnavailable for memory, got: {other:?}"),
    }
}

/// Sibling of the open-failure arm: a meerkat build WITHOUT the
/// `memory-store-session` feature can never deliver the promised
/// `memory_search` tool, so an effective memory enable must fail the build
/// typed (`CapabilityUnavailable`) instead of silently producing a
/// memory-less agent.
#[cfg(not(feature = "memory-store-session"))]
#[tokio::test]
async fn factory_enabled_memory_without_feature_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp).memory(true);
    let config = Config::default();
    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        // Inherit resolves against the factory-level enable: still effective.
        override_memory: ToolCategoryOverride::Inherit,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let err = factory
        .build_agent(build_config, &config)
        .await
        .err()
        .expect("enabled memory without the memory-store-session feature must fail the build");
    match err {
        BuildAgentError::CapabilityUnavailable { capability, reason } => {
            assert_eq!(capability, "memory");
            assert!(
                reason.contains("memory-store-session"),
                "reason must name the missing feature, got: {reason}"
            );
        }
        other => panic!("expected CapabilityUnavailable for memory, got: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Config-owned tool execution policy reaches factory-built agents
// ---------------------------------------------------------------------------

/// `Config.tools` (per-call timeout policy) must be honored by an agent built
/// through `AgentFactory::build_agent()` — not only by direct `AgentBuilder`
/// composition. Regression pin for the dead `with_tools_config` seam: without
/// the factory wiring, every factory-built agent silently ran on
/// `ToolsConfig::default()` and this hanging tool would stall the turn for the
/// default timeout instead of the configured 50ms.
#[tokio::test]
async fn factory_built_agent_honors_config_tools_timeout() {
    struct ToolCallingThenDoneClient {
        calls: Mutex<u32>,
    }

    #[async_trait]
    impl AgentLlmClient for ToolCallingThenDoneClient {
        async fn stream_response(
            &self,
            _messages: &[meerkat::Message],
            _tools: &[Arc<ToolDef>],
            _max_tokens: u32,
            _temperature: Option<f32>,
            _provider_params: Option<&ProviderParamsOverride>,
        ) -> Result<LlmStreamResult, AgentError> {
            let mut calls = self.calls.lock().unwrap();
            let response = if *calls == 0 {
                LlmStreamResult::new(
                    vec![AssistantBlock::ToolUse {
                        id: "slow-call-1".to_string(),
                        name: "slow_tool".to_string(),
                        args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
                        meta: None,
                    }],
                    meerkat_core::StopReason::ToolUse,
                    normalized_agent_usage(self),
                )
            } else {
                LlmStreamResult::new(
                    vec![AssistantBlock::Text {
                        text: "done".to_string(),
                        meta: None,
                    }],
                    meerkat_core::StopReason::EndTurn,
                    normalized_agent_usage(self),
                )
            };
            *calls += 1;
            Ok(response)
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Anthropic
        }

        fn model(&self) -> &'static str {
            "claude-sonnet-4-5"
        }
    }

    struct HangingToolDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
    }

    #[async_trait]
    impl AgentToolDispatcher for HangingToolDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            _call: ToolCallView<'_>,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            std::future::pending().await
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let mut config = Config::default();
    config.tools.default_timeout = std::time::Duration::from_millis(50);

    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(64);
    let build_config = AgentBuildConfig {
        agent_llm_client_override: Some(Arc::new(ToolCallingThenDoneClient {
            calls: Mutex::new(0),
        })),
        external_tools: Some(Arc::new(HangingToolDispatcher {
            tools: Arc::from([Arc::new(ToolDef::new(
                "slow_tool",
                "hangs until the per-call timeout fires",
                json!({ "type": "object" }),
            ))]),
        })),
        event_tx: Some(event_tx),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let mut agent = factory.build_agent(build_config, &config).await.unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        agent.run("use the slow tool".to_string().into()),
    )
    .await
    .expect("run must complete promptly once the configured per-call timeout fires")
    .expect("agent run should succeed after timeout terminalization");
    assert_eq!(result.turns, 2);

    let mut saw_timeout_completion = false;
    while let Ok(event) = event_rx.try_recv() {
        if let meerkat::AgentEvent::ToolResultReceived {
            name,
            is_error,
            content,
            ..
        } = event
            && name == "slow_tool"
        {
            assert!(is_error, "timed-out tool result must be an error");
            let text = meerkat_core::types::text_content(&content);
            assert!(
                text.contains("\"error\":\"timeout\""),
                "timed-out tool result must carry the canonical timeout payload, got: {text}"
            );
            saw_timeout_completion = true;
        }
    }
    assert!(
        saw_timeout_completion,
        "factory-built agent must apply Config.tools.default_timeout to tool dispatch"
    );
}

// ---------------------------------------------------------------------------
// Ask 6: call-level tool access policy (execution gate)
// ---------------------------------------------------------------------------

/// Dispatcher that records which calls actually reach it and succeeds on all
/// of them — the probe for asserting the execution gate sits OUTSIDE it.
struct PolicyProbeDispatcher {
    tools: Arc<[Arc<ToolDef>]>,
    dispatched: Arc<Mutex<Vec<String>>>,
}

impl PolicyProbeDispatcher {
    fn new(names: &[&str], dispatched: Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            tools: names
                .iter()
                .map(|name| {
                    Arc::new(ToolDef::new(
                        *name,
                        format!("{name} policy probe tool"),
                        json!({ "type": "object" }),
                    ))
                })
                .collect(),
            dispatched,
        }
    }
}

#[async_trait]
impl AgentToolDispatcher for PolicyProbeDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatched.lock().unwrap().push(call.name.to_string());
        Ok(ToolDispatchOutcome::from(meerkat_core::ToolResult::new(
            call.id.to_string(),
            "ok".to_string(),
            false,
        )))
    }
}

fn visible_tool_names(agent: &meerkat::DynAgent) -> Vec<String> {
    agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

fn allow_list_policy(names: &[&str]) -> meerkat_core::ops::ToolAccessPolicy {
    meerkat_core::ops::ToolAccessPolicy::AllowList(names.iter().copied().collect())
}

/// The factory applies the resolved tool access policy as the OUTERMOST
/// dispatcher composition: a denied call surfaces as an ordinary
/// `access_denied` is_error result and never reaches the inner dispatcher,
/// and the effective policy is persisted into the session metadata tooling
/// section. A tool outside the allow list is unreachable by name, so session
/// visibility hides it (#1807); the gate itself stays list-preserving and
/// still refuses the call.
#[tokio::test]
async fn build_agent_gates_dispatch_and_persists_tool_access_policy() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let policy = allow_list_policy(&["alpha"]);

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
            &["alpha", "beta"],
            Arc::clone(&dispatched),
        ))),
        tool_access_policy: Some(policy.clone()),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let mut agent = factory
        .build_agent(build_config, &Config::default())
        .await
        .expect("gated build must succeed");

    // The effective policy is persisted for children to inherit.
    let metadata = agent
        .session()
        .session_metadata()
        .expect("session metadata must be set");
    assert_eq!(metadata.tooling.tool_access_policy, Some(policy));

    // The allow list's complement is unreachable by name: hidden from the
    // visible scope (and so from the model's tool array).
    let visible = visible_tool_names(&agent);
    assert!(
        visible.iter().any(|name| name == "alpha"),
        "saw {visible:?}"
    );
    assert!(
        !visible.iter().any(|name| name == "beta"),
        "a tool outside the allow list is hidden; saw {visible:?}"
    );

    // Denied call: ordinary is_error result, inner dispatcher never reached.
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-denied".to_string(),
            "beta".to_string(),
            json!({}),
        ))
        .await
        .expect("policy denial is a tool result, not a dispatch fault");
    assert!(outcome.result.is_error);
    assert!(
        outcome
            .result
            .text_content()
            .contains("\"error\":\"access_denied\""),
        "denied call must carry the canonical access_denied payload, got: {}",
        outcome.result.text_content()
    );
    assert!(
        dispatched.lock().unwrap().is_empty(),
        "denied call must never reach the inner dispatcher"
    );

    // Allowed call flows through to the inner dispatcher.
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-allowed".to_string(),
            "alpha".to_string(),
            json!({}),
        ))
        .await
        .expect("allowed call must dispatch");
    assert!(!outcome.result.is_error);
    assert_eq!(*dispatched.lock().unwrap(), vec!["alpha".to_string()]);
}

/// #1807: a deny-listed tool is hidden from the visible scope and the
/// model's tool array, and a call to it is still refused by the gate.
#[tokio::test]
async fn deny_listed_tool_is_hidden_and_still_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let capture: Arc<CaptureClient> = Arc::new(CaptureClient::default());
    let mut agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(capture.clone()),
                tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["alpha", "spawn_member"],
                    Arc::clone(&dispatched),
                ))),
                tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::DenyList(
                    ["spawn_member"].into_iter().collect(),
                )),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("gated build must succeed");

    let visible = visible_tool_names(&agent);
    assert!(
        visible.iter().any(|name| name == "alpha"),
        "saw {visible:?}"
    );
    assert!(
        !visible.iter().any(|name| name == "spawn_member"),
        "a deny-listed tool is hidden; saw {visible:?}"
    );
    agent.run("inspect tools".to_string().into()).await.unwrap();
    let offered = capture.tool_names();
    assert!(
        !offered.iter().any(|name| name == "spawn_member"),
        "the model is not offered a deny-listed tool; offered {offered:?}"
    );

    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-denied".to_string(),
            "spawn_member".to_string(),
            json!({}),
        ))
        .await
        .expect("policy denial is a tool result, not a dispatch fault");
    assert!(outcome.result.is_error);
    assert!(
        outcome
            .result
            .text_content()
            .contains("\"error\":\"access_denied\""),
        "{}",
        outcome.result.text_content()
    );
    assert!(dispatched.lock().unwrap().is_empty());
}

/// #1807: read-only intent is conditional (it decides per call on each
/// tool's declared mutation class), so it hides nothing: the undeclared
/// tools stay visible and are refused at call time.
#[tokio::test]
async fn read_only_intent_leaves_tools_visible_and_refuses_at_call_time() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["alpha", "beta"],
                    Arc::clone(&dispatched),
                ))),
                tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("read-only build must succeed");
    let visible = visible_tool_names(&agent);
    assert!(
        visible.iter().any(|name| name == "alpha") && visible.iter().any(|name| name == "beta"),
        "read-only intent hides nothing; saw {visible:?}"
    );
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-undeclared".to_string(),
            "beta".to_string(),
            json!({}),
        ))
        .await
        .expect("policy denial is a tool result, not a dispatch fault");
    assert!(
        outcome.result.is_error,
        "an undeclared tool is refused at call time"
    );
    assert!(dispatched.lock().unwrap().is_empty());
}

/// A session outside a mob on a stock host's WorkGraph tools
/// (`session_workgraph_tools`), built under a read-only tool access policy:
/// a WorkGraph call that only reads is answered, because the WorkGraph tools
/// declare it read-only and every dispatcher between them and the gate hands
/// the declaration on; a call that writes is refused with `access_denied`
/// and writes nothing. Without the policy the same session's write is taken.
#[tokio::test]
async fn a_read_only_session_reads_the_workgraph_and_is_refused_a_write() {
    let store: Arc<dyn meerkat_workgraph::WorkGraphStore> =
        Arc::new(meerkat::MemoryWorkGraphStore::new());
    let host = meerkat::WorkGraphService::new(Arc::clone(&store));
    // How many items the host's own read lists.
    let items = || async {
        meerkat::handle_unscoped_workgraph_tools_call(&host, "workgraph_list", &json!({}))
            .await
            .expect("the host lists its items")["items"]
            .as_array()
            .map(Vec::len)
    };
    let read = || {
        meerkat_core::ToolCall::new(
            "call-read".to_string(),
            "workgraph_list".to_string(),
            json!({}),
        )
    };
    let write = || {
        meerkat_core::ToolCall::new(
            "call-write".to_string(),
            "workgraph_create".to_string(),
            json!({ "title": "an item a session asks for" }),
        )
    };

    let temp = tempfile::tempdir().unwrap();
    let mut read_only = temp_factory(&temp)
        .workgraph(true)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly),
                ..workgraph_build_config(meerkat::surface::session_workgraph_tools(host.clone()))
            },
            &Config::default(),
        )
        .await
        .expect("a read-only session with the WorkGraph tools builds");
    let visible = visible_tool_names(&read_only);
    assert!(
        visible.iter().any(|name| name == "workgraph_list")
            && visible.iter().any(|name| name == "workgraph_create"),
        "read-only intent hides no WorkGraph tool; saw {visible:?}"
    );

    let answered = read_only
        .dispatch_external_tool_call(read())
        .await
        .expect("the read dispatches");
    assert!(
        !answered.result.is_error,
        "a read-only session's WorkGraph read is answered: {}",
        answered.result.text_content()
    );

    let refused = read_only
        .dispatch_external_tool_call(write())
        .await
        .expect("policy denial is a tool result, not a dispatch fault");
    assert!(
        refused.result.is_error
            && refused
                .result
                .text_content()
                .contains("\"error\":\"access_denied\""),
        "a read-only session's WorkGraph write is refused: {}",
        refused.result.text_content()
    );
    assert_eq!(items().await, Some(0), "the refused write wrote nothing");

    let second_temp = tempfile::tempdir().unwrap();
    let mut unrestricted = temp_factory(&second_temp)
        .workgraph(true)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                ..workgraph_build_config(meerkat::surface::session_workgraph_tools(host.clone()))
            },
            &Config::default(),
        )
        .await
        .expect("a session with the WorkGraph tools builds");
    let written = unrestricted
        .dispatch_external_tool_call(write())
        .await
        .expect("the write dispatches");
    assert!(
        !written.result.is_error,
        "without the policy the write is taken: {}",
        written.result.text_content()
    );
    assert_eq!(
        items().await,
        Some(1),
        "the write without the policy is listed"
    );
}

/// An unresolved `Inherit` reaching the factory is a wiring fault (the spawn
/// chain owns Inherit resolution) and must fail the build closed with a typed
/// error — never silently build an ungated agent or persist `Inherit`.
#[tokio::test]
async fn build_agent_fails_closed_on_unresolved_inherit_tool_access_policy() {
    let temp = tempfile::tempdir().unwrap();
    let factory = temp_factory(&temp);

    let build_config = AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        tool_dispatcher_override: Some(Arc::new(EmptyDispatcher)),
        tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::Inherit),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let err = factory
        .build_agent(build_config, &Config::default())
        .await
        .err()
        .expect("unresolved Inherit must fail the build closed");
    assert!(
        matches!(&err, BuildAgentError::Config(message) if message.contains("inherit")),
        "expected typed unresolved-inherit config error, got: {err:?}"
    );
}

/// Resume-escape regression: a resumed session with a persisted tool access
/// policy and no explicit override must rebuild WITH the gate — resuming is
/// not a policy escape hatch.
#[tokio::test]
async fn resumed_session_restores_persisted_tool_access_policy_gate() {
    let temp = tempfile::tempdir().unwrap();
    let policy = allow_list_policy(&["alpha"]);
    let dispatched = Arc::new(Mutex::new(Vec::new()));

    let agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["alpha", "beta"],
                    Arc::clone(&dispatched),
                ))),
                tool_access_policy: Some(policy.clone()),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("gated build must succeed");
    let persisted_session = agent.session().clone();
    drop(agent);

    let mut resumed = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["alpha", "beta"],
                    Arc::clone(&dispatched),
                ))),
                resume_session: Some(persisted_session),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("resumed gated build must succeed");

    let metadata = resumed
        .session()
        .session_metadata()
        .expect("resumed session metadata must be set");
    assert_eq!(
        metadata.tooling.tool_access_policy,
        Some(policy),
        "persisted effective policy must survive resume"
    );

    let visible = visible_tool_names(&resumed);
    assert!(
        !visible.iter().any(|name| name == "beta"),
        "a resumed session recomputes the policy filter: the gated tool stays hidden; \
         saw {visible:?}"
    );

    let outcome = resumed
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            "call-denied-after-resume".to_string(),
            "beta".to_string(),
            json!({}),
        ))
        .await
        .expect("policy denial is a tool result, not a dispatch fault");
    assert!(
        outcome.result.is_error,
        "resumed session must keep denying gated tools"
    );
    assert!(
        dispatched.lock().unwrap().is_empty(),
        "denied call must never reach the inner dispatcher after resume"
    );
}

// ---------------------------------------------------------------------------
// Declared tool restriction (mob profile read_only / deny)
// ---------------------------------------------------------------------------

fn declared_restriction(
    deny: &[&str],
    read_only: bool,
) -> meerkat_core::ops::DeclaredToolRestriction {
    meerkat_core::ops::DeclaredToolRestriction {
        declared_by: "profile 'worker'".to_string(),
        enabled_families: vec!["builtins".to_string(), "comms".to_string()],
        read_only,
        deny: deny.iter().copied().collect(),
        vocabulary: std::collections::BTreeMap::new(),
        deferred_mcp_servers: std::collections::BTreeSet::new(),
    }
}

fn recorded_launch(
    policy: Option<meerkat_core::ops::ToolAccessPolicy>,
) -> meerkat_core::ops::SpawnToolAccessPolicy {
    meerkat_core::ops::SpawnToolAccessPolicy::from_launch(policy)
}

fn deny_list_policy(names: &[&str]) -> meerkat_core::ops::ToolAccessPolicy {
    meerkat_core::ops::ToolAccessPolicy::DenyList(names.iter().copied().collect())
}

fn declared_probe_config(
    names: &[&str],
    dispatched: &Arc<Mutex<Vec<String>>>,
    launch: Option<meerkat_core::ops::ToolAccessPolicy>,
    declared: Option<meerkat_core::ops::DeclaredToolRestriction>,
    resume: Option<Session>,
) -> AgentBuildConfig {
    AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        tool_dispatcher_override: Some(Arc::new(PolicyProbeDispatcher::new(
            names,
            Arc::clone(dispatched),
        ))),
        tool_access_policy: launch,
        declared_tool_restriction: declared,
        resume_session: resume,
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    }
}

/// Dispatch one call through the agent's outermost gate and report whether
/// the gate admitted it (denials are ordinary `access_denied` results).
async fn gate_admits(agent: &mut meerkat::DynAgent, tool: &str) -> bool {
    let outcome = agent
        .dispatch_external_tool_call(meerkat_core::ToolCall::new(
            format!("call-{tool}"),
            tool.to_string(),
            json!({}),
        ))
        .await
        .expect("a gate decision is a tool result, not a dispatch fault");
    if outcome.result.is_error {
        assert!(
            outcome
                .result
                .text_content()
                .contains("\"error\":\"access_denied\""),
            "a rejected call must be a gate denial, got: {}",
            outcome.result.text_content()
        );
    }
    !outcome.result.is_error
}

fn persisted_tooling(agent: &meerkat::DynAgent) -> SessionTooling {
    agent
        .session()
        .session_metadata()
        .expect("session metadata must be set")
        .tooling
}

/// The declared deny list gates dispatch on top of the launch policy; the
/// effective policy and the launch part are persisted separately.
#[tokio::test]
async fn declared_deny_gates_dispatch_and_persists_launch_part_separately() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let launch = allow_list_policy(&["alpha", "beta"]);
    let declared = declared_restriction(&["beta"], false);

    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha", "beta", "gamma"],
                &dispatched,
                Some(launch.clone()),
                Some(declared.clone()),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("declared deny build must succeed");

    let tooling = persisted_tooling(&agent);
    assert_eq!(
        tooling.tool_access_policy,
        declared
            .conjoin_with_launch_policy(Some(launch.clone()))
            .expect("declaration composes"),
        "the effective policy (launch AND declaration) is what children inherit"
    );
    assert_eq!(
        tooling.spawn_tool_access_policy,
        Some(recorded_launch(Some(launch)))
    );

    // #1807: both statically unreachable tools are hidden.
    let visible = visible_tool_names(&agent);
    assert!(visible.contains(&"alpha".to_string()), "saw {visible:?}");
    assert!(
        !visible.contains(&"beta".to_string()) && !visible.contains(&"gamma".to_string()),
        "saw {visible:?}"
    );

    assert!(gate_admits(&mut agent, "alpha").await);
    assert!(!gate_admits(&mut agent, "beta").await, "declared deny");
    assert!(!gate_admits(&mut agent, "gamma").await, "launch allow list");
    assert_eq!(*dispatched.lock().unwrap(), vec!["alpha".to_string()]);
}

/// Adding and removing a deny entry both take effect on resume, the resumed
/// session re-persists the recomputed effective policy, and a child that
/// inherits from the resumed parent's persisted policy (the field the spawn
/// seams read) gets the updated restriction.
#[tokio::test]
async fn declared_deny_changes_take_effect_on_resume_and_reach_new_children() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let names = ["alpha", "beta"];

    let agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                None,
                Some(declared_restriction(&["beta"], false)),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("initial build");
    assert_eq!(
        persisted_tooling(&agent).tool_access_policy,
        Some(deny_list_policy(&["beta"]))
    );
    assert_eq!(
        persisted_tooling(&agent).spawn_tool_access_policy,
        Some(recorded_launch(None))
    );
    let persisted = agent.session().clone();
    drop(agent);

    // Remove: the profile no longer denies anything.
    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(&names, &dispatched, None, None, Some(persisted)),
            &Config::default(),
        )
        .await
        .expect("resume without the deny entry");
    assert!(
        visible_tool_names(&resumed).contains(&"beta".to_string()),
        "the policy filter is recomputed on resume, never restored: a removed deny unhides"
    );
    assert!(
        gate_admits(&mut resumed, "beta").await,
        "removed deny entry"
    );
    assert_eq!(persisted_tooling(&resumed).tool_access_policy, None);
    let persisted = resumed.session().clone();
    drop(resumed);

    // Add: the profile now denies alpha.
    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                None,
                Some(declared_restriction(&["alpha"], false)),
                Some(persisted),
            ),
            &Config::default(),
        )
        .await
        .expect("resume with a new deny entry");
    let visible = visible_tool_names(&resumed);
    assert!(
        !visible.contains(&"alpha".to_string()) && visible.contains(&"beta".to_string()),
        "an added deny hides the tool after resume; saw {visible:?}"
    );
    assert!(
        !gate_admits(&mut resumed, "alpha").await,
        "added deny entry"
    );
    assert!(gate_admits(&mut resumed, "beta").await);
    let parent_effective = persisted_tooling(&resumed).tool_access_policy;
    assert_eq!(parent_effective, Some(deny_list_policy(&["alpha"])));
    assert_eq!(
        persisted_tooling(&resumed).spawn_tool_access_policy,
        Some(recorded_launch(None))
    );

    // A new child resolves `Inherit` to the parent's persisted effective
    // policy, so it carries the updated restriction.
    let mut child = temp_factory(&temp)
        .build_agent(
            declared_probe_config(&names, &dispatched, parent_effective, None, None),
            &Config::default(),
        )
        .await
        .expect("child build");
    assert!(
        !gate_admits(&mut child, "alpha").await,
        "inherited updated deny"
    );
    assert!(
        gate_admits(&mut child, "beta").await,
        "removed deny not inherited"
    );
}

/// A launch narrowing (the spawn-site policy) survives resume independently
/// of the declaration, which is recomputed.
#[tokio::test]
async fn launch_narrowing_survives_resume_when_declaration_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let names = ["alpha", "beta", "gamma"];
    let launch = deny_list_policy(&["gamma"]);

    let agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                Some(launch.clone()),
                Some(declared_restriction(&["beta"], false)),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("initial build");
    let persisted = agent.session().clone();
    drop(agent);

    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(&names, &dispatched, None, None, Some(persisted)),
            &Config::default(),
        )
        .await
        .expect("resume without the declaration");
    assert!(
        !gate_admits(&mut resumed, "gamma").await,
        "launch narrowing kept"
    );
    assert!(
        gate_admits(&mut resumed, "beta").await,
        "declaration recomputed"
    );
    assert!(gate_admits(&mut resumed, "alpha").await);
    let tooling = persisted_tooling(&resumed);
    assert_eq!(
        tooling.spawn_tool_access_policy,
        Some(recorded_launch(Some(launch.clone())))
    );
    assert_eq!(tooling.tool_access_policy, Some(launch));
}

/// `read_only` toggled on and off between resumes takes effect each time.
#[tokio::test]
async fn declared_read_only_toggle_takes_effect_on_resume() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let names = ["alpha"];

    // The probe declares no mutation class, so read-only denies it.
    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                None,
                Some(declared_restriction(&[], true)),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("read-only build");
    assert!(!gate_admits(&mut agent, "alpha").await, "read-only on");
    let persisted = agent.session().clone();
    drop(agent);

    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(&names, &dispatched, None, None, Some(persisted)),
            &Config::default(),
        )
        .await
        .expect("resume with read-only off");
    assert!(gate_admits(&mut resumed, "alpha").await, "read-only off");
    let persisted = resumed.session().clone();
    drop(resumed);

    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                None,
                Some(declared_restriction(&[], true)),
                Some(persisted),
            ),
            &Config::default(),
        )
        .await
        .expect("resume with read-only on again");
    assert!(
        !gate_admits(&mut resumed, "alpha").await,
        "read-only on again"
    );
}

/// Metadata persisted before the launch part was recorded separately has only
/// the effective policy. It loads, is treated as the launch policy (it may
/// still contain the older declaration: contained, possibly narrower), and the
/// current declaration is conjoined on top.
#[tokio::test]
async fn legacy_metadata_without_launch_part_loads_as_launch_policy() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let names = ["alpha", "beta", "gamma"];

    let agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(&names, &dispatched, None, None, None),
            &Config::default(),
        )
        .await
        .expect("initial build");
    let mut legacy = agent.session().clone();
    drop(agent);
    let mut metadata = legacy.session_metadata().expect("metadata");
    // Legacy shape: effective only (launch gamma + an older declared beta).
    metadata.tooling.tool_access_policy = Some(deny_list_policy(&["beta", "gamma"]));
    metadata.tooling.spawn_tool_access_policy = None;
    legacy
        .set_session_metadata(metadata)
        .expect("legacy metadata encodes");
    let legacy_json = serde_json::to_value(legacy.session_metadata().expect("metadata").tooling)
        .expect("tooling encodes");
    assert!(
        legacy_json.get("spawn_tool_access_policy").is_none(),
        "an absent launch part encodes as the legacy shape"
    );

    let mut resumed = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &names,
                &dispatched,
                None,
                Some(declared_restriction(&["alpha"], false)),
                Some(legacy),
            ),
            &Config::default(),
        )
        .await
        .expect("legacy metadata resumes");
    assert!(
        !gate_admits(&mut resumed, "alpha").await,
        "current declaration"
    );
    assert!(
        !gate_admits(&mut resumed, "beta").await,
        "legacy effective kept"
    );
    assert!(
        !gate_admits(&mut resumed, "gamma").await,
        "legacy effective kept"
    );
    assert_eq!(
        persisted_tooling(&resumed).spawn_tool_access_policy,
        Some(recorded_launch(Some(deny_list_policy(&["beta", "gamma"])))),
        "the legacy effective policy becomes the recorded launch part"
    );
}

/// A deny name no statically composed tool provides is a typed error naming
/// the declaring profile, the tool, and the families the profile enabled.
/// Validation reads the composed surface, so a tool a family adds later is
/// deniable without any catalog update while a stale name keeps failing.
#[tokio::test]
async fn declared_deny_validates_against_the_composed_tool_surface() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let declared = declared_restriction(&["gamma"], false);

    let err = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha", "beta"],
                &dispatched,
                None,
                Some(declared.clone()),
                None,
            ),
            &Config::default(),
        )
        .await
        .err()
        .expect("an unknown deny name must fail the build");
    match &err {
        BuildAgentError::DeclaredToolUnknown(unknown) => {
            assert!(
                unknown
                    .vocabulary
                    .iter()
                    .any(|source| source == "shell tools"),
                "the built-in family vocabularies are named: {:?}",
                unknown.vocabulary
            );
            assert_eq!(unknown.declared_by, "profile 'worker'");
            assert_eq!(unknown.tool, "gamma");
            assert_eq!(unknown.enabled_families, declared.enabled_families);
        }
        other => panic!("expected DeclaredToolUnknown, got: {other:?}"),
    }
    let message = err.to_string();
    for needle in ["profile 'worker'", "'gamma'", "builtins, comms"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }

    // The family now provides gamma: the same declaration builds and gates it.
    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha", "beta", "gamma"],
                &dispatched,
                None,
                Some(declared),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("a composed tool is deniable");
    assert!(!gate_admits(&mut agent, "gamma").await);
    assert!(gate_admits(&mut agent, "alpha").await);
}

/// Real builtin family: a builtin is deniable by name and a near-miss is not.
#[tokio::test]
async fn declared_deny_resolves_real_builtin_family_tools() {
    let temp = tempfile::tempdir().unwrap();
    let build = |deny: &'static str| AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        declared_tool_restriction: Some(declared_restriction(&[deny], false)),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };

    let mut agent = temp_factory(&temp)
        .builtins(true)
        .build_agent(build("task_create"), &Config::default())
        .await
        .expect("a builtin is deniable");
    assert!(!gate_admits(&mut agent, "task_create").await);

    let err = temp_factory(&temp)
        .builtins(true)
        .build_agent(build("task_creat"), &Config::default())
        .await
        .err()
        .expect("a near-miss builtin name must fail");
    assert!(
        matches!(&err, BuildAgentError::DeclaredToolUnknown(unknown) if unknown.tool == "task_creat"),
        "got: {err:?}"
    );
}

fn vocabulary_restriction(
    deny: &[&str],
    vocabulary: &[(meerkat_core::ToolVocabularySource, &[&str])],
) -> meerkat_core::ops::DeclaredToolRestriction {
    let mut restriction = declared_restriction(deny, false);
    restriction.vocabulary = vocabulary
        .iter()
        .map(|(source, names)| (source.clone(), names.iter().copied().collect()))
        .collect();
    restriction
}

/// A known tool the build does not mount is an inert deny entry: a built-in
/// family that is off and an agent mob tool no factory mounted both build.
#[tokio::test]
async fn declared_deny_of_a_known_unmounted_tool_is_inert() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha"],
                &dispatched,
                None,
                Some(vocabulary_restriction(
                    &["shell", "mob_create"],
                    &[(
                        meerkat_core::ToolVocabularySource::AgentMob,
                        &["mob_create"],
                    )],
                )),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("known but unmounted deny entries build");
    assert!(gate_admits(&mut agent, "alpha").await);
}

/// A declared MCP server's exposed tool is deniable: the build accepts the
/// name, the tool is hidden from the visible scope (#1807), and calling it is
/// still an `access_denied` result that never reaches the server.
#[tokio::test]
async fn declared_deny_refuses_a_mounted_declared_mcp_tool() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["lookup", "echo"],
                    Arc::clone(&dispatched),
                ))),
                declared_tool_restriction: Some(vocabulary_restriction(
                    &["lookup"],
                    &[(
                        meerkat_core::ToolVocabularySource::McpServer("lookup-server".into()),
                        &["lookup"],
                    )],
                )),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("a declared MCP tool name is deniable");
    let visible: Vec<String> = agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert!(!visible.iter().any(|name| name == "lookup"), "{visible:?}");
    assert!(visible.iter().any(|name| name == "echo"), "{visible:?}");
    assert!(!gate_admits(&mut agent, "lookup").await);
    assert!(gate_admits(&mut agent, "echo").await);
    assert_eq!(*dispatched.lock().unwrap(), ["echo"]);
}

/// A stock tool the build's host names as one of its host tools is
/// deniable on every build of that host, whether or not the build carries
/// it. With no tool of that name the entry is inert. With an external tool
/// of that name the deny does what it does to every tool: the tool leaves
/// the visible scope and its call is an `access_denied` result that never
/// reaches it. A name in no vocabulary still fails the build, and the
/// refusal lists the host tools among the vocabularies it checked.
#[tokio::test]
async fn declared_deny_of_a_host_tools_name_is_known_mounted_or_not() {
    let host_tools = || {
        [(
            meerkat_core::ToolVocabularySource::HostTools,
            &["stock_probe"][..],
        )]
    };
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha"],
                &dispatched,
                None,
                Some(vocabulary_restriction(&["stock_probe"], &host_tools())),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("a host tools name the build does not carry is an inert deny entry");
    assert!(gate_admits(&mut agent, "alpha").await);

    let external = |deny: &'static str| AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
            &["stock_probe", "echo"],
            Arc::clone(&dispatched),
        ))),
        declared_tool_restriction: Some(vocabulary_restriction(&[deny], &host_tools())),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    dispatched.lock().unwrap().clear();
    let mut agent = temp_factory(&temp)
        .build_agent(external("stock_probe"), &Config::default())
        .await
        .expect("an external tool that carries a host tools name is deniable by that name");
    let visible: Vec<String> = agent
        .tool_scope()
        .visible_tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect();
    assert!(
        !visible.iter().any(|name| name == "stock_probe"),
        "{visible:?}"
    );
    assert!(visible.iter().any(|name| name == "echo"), "{visible:?}");
    assert!(!gate_admits(&mut agent, "stock_probe").await);
    assert!(gate_admits(&mut agent, "echo").await);
    assert_eq!(*dispatched.lock().unwrap(), ["echo"]);

    let err = temp_factory(&temp)
        .build_agent(external("stock_prob"), &Config::default())
        .await
        .err()
        .expect("a name in no vocabulary must fail");
    assert!(
        matches!(
            &err,
            BuildAgentError::DeclaredToolUnknown(unknown)
                if unknown.tool == "stock_prob"
                    && unknown.vocabulary.iter().any(|source| source == "host tools")
        ),
        "got: {err:?}"
    );
}

/// Every provider-owned family is vocabulary whatever the build composes:
/// with comms and the builtin utilities off, denying `send_message` and
/// `apply_patch` is inert, not `DeclaredToolUnknown`.
#[tokio::test]
async fn declared_deny_of_unmounted_comms_and_utility_tools_is_inert() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            declared_probe_config(
                &["alpha"],
                &dispatched,
                None,
                Some(declared_restriction(
                    &["send_message", "apply_patch", "memory_search"],
                    false,
                )),
                None,
            ),
            &Config::default(),
        )
        .await
        .expect("known but unmounted family tools are inert deny entries");
    assert!(gate_admits(&mut agent, "alpha").await);
}

#[derive(Clone, Default)]
struct LogSink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogSink {
    type Writer = LogSink;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// A declared MCP server without a tool list may provide any name once it
/// connects, so a deny name in no vocabulary is deferred to the gate: the
/// build logs the deferral and a call is refused.
#[tokio::test]
async fn declared_deny_defers_unknown_names_while_a_declared_mcp_server_maps_no_tools() {
    let sink = LogSink::default();
    let make_subscriber = |sink: LogSink| {
        tracing_subscriber::fmt()
            .with_writer(sink)
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .finish()
    };
    // Register both dispatchers through the same concrete subscriber factory.
    let _anchor = tracing::Dispatch::new(make_subscriber(LogSink::default()));
    let _guard = tracing::subscriber::set_default(make_subscriber(sink.clone()));

    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut restriction = declared_restriction(&["raw_lookup"], false);
    restriction
        .deferred_mcp_servers
        .insert("lookup-server".to_string());
    let mut agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["raw_lookup", "echo"],
                    Arc::clone(&dispatched),
                ))),
                declared_tool_restriction: Some(restriction),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("a deny name is deferred while a declared server maps no tools");
    let log = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains(
            "deny name raw_lookup deferred to runtime (server lookup-server declares no tool list)"
        ),
        "{log}"
    );
    assert!(!gate_admits(&mut agent, "raw_lookup").await);
    assert!(gate_admits(&mut agent, "echo").await);
    assert_eq!(*dispatched.lock().unwrap(), ["echo"]);

    // A callsite first reached on an unsubscribed thread must still be
    // visible to this capture on its own thread.
    fn capture_probe() {
        tracing::info!(
            "facade capture probe: declared_deny_defers_unknown_names_while_a_declared_mcp_server_maps_no_tools"
        );
    }
    std::thread::spawn(capture_probe)
        .join()
        .expect("unsubscribed capture probe");
    capture_probe();
    let captured = String::from_utf8(
        sink.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    )
    .expect("capture probe is text");
    assert_eq!(
        captured.matches("facade capture probe: declared_deny_defers_unknown_names_while_a_declared_mcp_server_maps_no_tools").count(),
        1,
        "the capture sees the probe exactly once: {captured}"
    );
}

/// External tools outside every vocabulary (a host's undeclared MCP or
/// provider tools) stay unknown: denying one by name is a typed error.
#[tokio::test]
async fn declared_deny_rejects_external_tool_names() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let err = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["mcp_lookup"],
                    Arc::clone(&dispatched),
                ))),
                declared_tool_restriction: Some(declared_restriction(&["mcp_lookup"], false)),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .err()
        .expect("an external tool name must fail");
    assert!(
        matches!(&err, BuildAgentError::DeclaredToolUnknown(unknown) if unknown.tool == "mcp_lookup"),
        "got: {err:?}"
    );
}

fn bundle_restriction(
    deny: &[&str],
    bundle: &str,
    bundle_tools: &[&str],
) -> meerkat_core::ops::DeclaredToolRestriction {
    let mut restriction = declared_restriction(deny, false);
    restriction.vocabulary.insert(
        meerkat_core::ToolVocabularySource::Bundle(bundle.to_string()),
        bundle_tools.iter().copied().collect(),
    );
    restriction
}

/// A tool of the profile's own resolved bundle that the build composed is
/// deniable by name, and the gate refuses it.
#[tokio::test]
async fn declared_deny_may_name_a_composed_bundle_tool() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let mut agent = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
                    &["bundle_write", "bundle_read"],
                    Arc::clone(&dispatched),
                ))),
                declared_tool_restriction: Some(bundle_restriction(
                    &["bundle_write"],
                    "probe",
                    &["bundle_write", "bundle_read"],
                )),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("a composed bundle tool is deniable");
    assert!(!gate_admits(&mut agent, "bundle_write").await);
    assert!(gate_admits(&mut agent, "bundle_read").await);
}

/// While a bundle the configuration opted into is withheld, its tool names
/// cannot be known: a deny name in no vocabulary is deferred to the execution
/// gate instead of failing the build, and the gate still refuses it by name
/// should a tool of that name be dispatched. Without the withheld entry the
/// same deny name fails the build.
#[tokio::test]
async fn declared_deny_defers_unknown_names_while_an_opted_bundle_is_withheld() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let build = |withheld: bool| {
        let mut restriction = declared_restriction(&["withheld_lookup"], false);
        if withheld {
            restriction.vocabulary.insert(
                meerkat_core::ToolVocabularySource::WithheldBundle("withdrawn".to_string()),
                meerkat_core::ToolNameSet::new(),
            );
        }
        AgentBuildConfig {
            llm_client_override: Some(Arc::new(MockLlmClient)),
            external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
                &["echo", "withheld_lookup"],
                Arc::clone(&dispatched),
            ))),
            declared_tool_restriction: Some(restriction),
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        }
    };
    let mut agent = temp_factory(&temp)
        .build_agent(build(true), &Config::default())
        .await
        .expect("a deny name of a withheld bundle is deferred, not a build error");
    assert!(!gate_admits(&mut agent, "withheld_lookup").await);
    assert!(gate_admits(&mut agent, "echo").await);
    assert_eq!(*dispatched.lock().unwrap(), ["echo".to_string()]);

    let err = temp_factory(&temp)
        .build_agent(build(false), &Config::default())
        .await
        .err()
        .expect("with nothing withheld the unknown deny name fails the build");
    assert!(
        matches!(&err, BuildAgentError::DeclaredToolUnknown(unknown) if unknown.tool == "withheld_lookup"),
        "{err:?}"
    );
}

/// A bundle tool in the restriction's vocabulary that the build did not
/// mount (for example a bundle whose registration changed) is an inert deny
/// entry, while a name in no vocabulary fails the build and the error names
/// the bundle vocabulary it checked.
#[tokio::test]
async fn declared_deny_of_an_unmounted_bundle_tool_is_inert_and_unknown_names_fail() {
    let temp = tempfile::tempdir().unwrap();
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    let build = |deny: &'static [&'static str]| AgentBuildConfig {
        llm_client_override: Some(Arc::new(MockLlmClient)),
        external_tools: Some(Arc::new(PolicyProbeDispatcher::new(
            &["bundle_read"],
            Arc::clone(&dispatched),
        ))),
        declared_tool_restriction: Some(bundle_restriction(
            deny,
            "probe",
            &["bundle_ghost", "bundle_read"],
        )),
        ..AgentBuildConfig::new("claude-sonnet-4-5")
    };
    let mut agent = temp_factory(&temp)
        .build_agent(build(&["bundle_ghost"]), &Config::default())
        .await
        .expect("a known bundle tool the build did not mount is inert");
    assert!(gate_admits(&mut agent, "bundle_read").await);

    let err = temp_factory(&temp)
        .build_agent(build(&["bundle_typo"]), &Config::default())
        .await
        .err()
        .expect("a name in no vocabulary must fail");
    match &err {
        BuildAgentError::DeclaredToolUnknown(unknown) => {
            assert_eq!(unknown.tool, "bundle_typo");
            assert!(
                unknown
                    .vocabulary
                    .iter()
                    .any(|source| source == "tool bundle 'probe'"),
                "{:?}",
                unknown.vocabulary
            );
        }
        other => panic!("expected DeclaredToolUnknown, got: {other:?}"),
    }
    let message = err.to_string();
    for needle in ["'bundle_typo'", "tool bundle 'probe'", "builtins, comms"] {
        assert!(message.contains(needle), "{needle} missing from: {message}");
    }
}

/// One visible tool plus one deferred catalog entry from `source`.
struct DeferredCatalogProbe {
    visible: PolicyProbeDispatcher,
    deferred: Arc<ToolDef>,
    source: meerkat_core::types::ToolSourceKind,
}

#[async_trait::async_trait]
impl AgentToolDispatcher for DeferredCatalogProbe {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.visible.tools()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.visible
            .tools()
            .iter()
            .map(|tool| meerkat_core::ToolCatalogEntry::session_inline(Arc::clone(tool), true))
            .chain(std::iter::once(
                meerkat_core::ToolCatalogEntry::session_deferred(
                    Arc::clone(&self.deferred),
                    true,
                    meerkat_core::types::ToolProvenance {
                        kind: self.source.clone(),
                        source_id: "probe".into(),
                        artifact: None,
                    },
                ),
            ))
            .collect()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.visible.dispatch(call).await
    }
}

fn deferred_probe(source: meerkat_core::types::ToolSourceKind) -> Arc<DeferredCatalogProbe> {
    Arc::new(DeferredCatalogProbe {
        visible: PolicyProbeDispatcher::new(&["bundle_read"], Arc::new(Mutex::new(Vec::new()))),
        deferred: Arc::new(ToolDef::new(
            "bundle_deferred",
            "deferred catalog tool",
            json!({"type": "object"}),
        )),
        source,
    })
}

/// A bundle's deferred catalog tool is composed like a visible one and is
/// deniable the same way.
#[tokio::test]
async fn declared_deny_may_name_a_deferred_bundle_catalog_tool() {
    let temp = tempfile::tempdir().unwrap();
    temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(deferred_probe(
                    meerkat_core::types::ToolSourceKind::RustBundle,
                )),
                declared_tool_restriction: Some(bundle_restriction(
                    &["bundle_deferred"],
                    "probe",
                    &["bundle_read", "bundle_deferred"],
                )),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .expect("a deferred bundle catalog tool is deniable");
}

/// A deferred external catalog tool that is not one of the profile's bundle
/// tools (for example a deferred MCP tool) stays undeniable.
#[tokio::test]
async fn declared_deny_rejects_a_deferred_non_bundle_external_tool() {
    let temp = tempfile::tempdir().unwrap();
    let err = temp_factory(&temp)
        .build_agent(
            AgentBuildConfig {
                llm_client_override: Some(Arc::new(MockLlmClient)),
                external_tools: Some(deferred_probe(meerkat_core::types::ToolSourceKind::Mcp)),
                declared_tool_restriction: Some(declared_restriction(&["bundle_deferred"], false)),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            &Config::default(),
        )
        .await
        .err()
        .expect("a deferred external tool outside the bundles must fail");
    assert!(
        matches!(&err, BuildAgentError::DeclaredToolUnknown(unknown) if unknown.tool == "bundle_deferred"),
        "got: {err:?}"
    );
}

/// Scoped tool grants at the factory: a build's grant gate mounts its gated
/// families closed, refuses a gate no grant could honour, and is restored on
/// resume.
mod scoped_tool_grants {
    use super::*;
    use meerkat::{GrantGateBuildError, tool_family_names};
    use meerkat_core::tool_grant::{
        GatedToolView, GrantGatedTools, SessionToolGrants, ToolGrantIssuer, ToolGrantSubject,
        ToolGrantTarget,
    };
    use meerkat_core::types::ToolName;
    use meerkat_runtime::MeerkatMachine;
    use meerkat_runtime::tool_grant::{ToolGrantRequest, ToolGrantWindow};
    use std::collections::{BTreeMap, BTreeSet};

    fn shell_names() -> BTreeSet<ToolName> {
        tool_family_names("shell")
            .expect("shell is a built-in tool family")
            .into_iter()
            .map(ToolName::from)
            .collect()
    }

    fn shell_gate() -> GrantGatedTools {
        GrantGatedTools::default().with_family("shell")
    }

    /// A runtime-backed build of a fresh session on `machine`, the shell
    /// family gated.
    async fn gated_runtime_build(
        machine: &Arc<MeerkatMachine>,
        session: Session,
        intent: meerkat_core::SessionBuildIntent,
        grant_gated_tools: Option<GrantGatedTools>,
    ) -> AgentBuildConfig {
        let bindings = machine
            .prepare_bindings(session.id().clone())
            .await
            .expect("runtime bindings");
        AgentBuildConfig {
            llm_client_override: Some(Arc::new(MockLlmClient)),
            resume_session: Some(session),
            resume_session_intent: intent,
            runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
            grant_gated_tools,
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        }
    }

    fn names(agent: &meerkat::DynAgent) -> (Vec<String>, BTreeSet<ToolName>) {
        let base = agent
            .tool_scope()
            .base_tools_snapshot()
            .expect("base tools")
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        let visible = agent.tool_scope().visible_tool_names().expect("visible");
        (base, visible)
    }

    /// One model-request boundary over the session's grants: no MCP server
    /// serves the shell family, so the view is its gated names.
    async fn boundary(agent: &meerkat::DynAgent, grants: &Arc<dyn SessionToolGrants>) {
        let view = GatedToolView::new(shell_names(), BTreeMap::new());
        let open = grants.open_names(&view, None).await.expect("grants read");
        agent
            .tool_scope()
            .apply_tool_grant_open_set(open.into_inner().into_iter().collect())
            .expect("the open set applies");
    }

    #[tokio::test]
    async fn read_only_workgraph_list_stays_closed_without_a_tool_grant() {
        const READ: &str = "workgraph_list";
        let temp = tempfile::tempdir().unwrap();
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let mut build = gated_runtime_build(
            &machine,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            Some(GrantGatedTools::default().with_tool(READ)),
        )
        .await;
        let graph = workgraph_build_config(test_workgraph_tools());
        build.workgraph_tools = graph.workgraph_tools;
        build.workgraph_namespace_grant = graph.workgraph_namespace_grant;
        build.realm_id = graph.realm_id;
        build.tool_access_policy = Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly);
        let mut agent = temp_factory(&temp)
            .workgraph(true)
            .build_agent(build, &Config::default())
            .await
            .expect("a read-only policy permits a grant gate on a WorkGraph read");

        let (base, visible) = names(&agent);
        assert!(base.iter().any(|name| name == READ));
        assert!(!visible.contains(READ));
        let refused = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "call-closed-read".to_string(),
                READ.to_string(),
                json!({}),
            ))
            .await
            .expect("a closed gate returns a tool result");
        assert!(refused.result.is_error);
        let payload: serde_json::Value =
            serde_json::from_str(&refused.result.text_content()).expect("grant refusal");
        assert_eq!(payload["error"], "policy_denied");
        assert_eq!(payload["data"]["code"], "tool_grant_required");
    }

    #[tokio::test]
    async fn grant_gated_shell_family_is_mounted_closed() {
        let temp = tempfile::tempdir().unwrap();
        // The factory's own default leaves the shell family off.
        let factory = temp_factory(&temp);
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session = Session::new();
        let session_id = session.id().clone();
        let build = gated_runtime_build(
            &machine,
            session,
            meerkat_core::SessionBuildIntent::Mint,
            Some(shell_gate()),
        )
        .await;
        let RuntimeBuildModeGrants(grants) = RuntimeBuildModeGrants::of(&build);
        let agent = factory
            .build_agent(build, &Config::default())
            .await
            .expect("a gated build builds");

        let (base, visible) = names(&agent);
        assert!(
            base.iter().any(|name| name == "shell"),
            "the gated family is mounted: {base:?}"
        );
        assert!(
            !visible.contains("shell") && !visible.contains("shell_job_status"),
            "and closed: {visible:?}"
        );
        let metadata = agent.session().session_metadata().expect("metadata");
        assert_eq!(metadata.tooling.grant_gated, shell_gate());
        assert_eq!(
            metadata.tooling.shell,
            ToolCategoryOverride::Inherit,
            "the session records the caller's override, not the gate's mount"
        );

        // A live grant of the family opens it at the next boundary.
        machine
            .grant_tool(
                ToolGrantRequest {
                    subject: ToolGrantSubject::session(session_id),
                    target: ToolGrantTarget::Family {
                        family: "shell".to_string(),
                        names: shell_names(),
                    },
                    issuer: ToolGrantIssuer::operator(),
                    reason: None,
                    window: ToolGrantWindow::For(std::time::Duration::from_mins(10)),
                    run_scope: None,
                },
                None,
            )
            .await
            .expect("grant");
        boundary(&agent, &grants).await;
        let (_, visible) = names(&agent);
        assert!(visible.contains("shell"), "the grant opens it: {visible:?}");
    }

    /// A mob member's role entries never refuse its build. A role
    /// family the build does not mount and a role name the build's tool
    /// policy refuses are ignored outright; a role tool name nothing mounts
    /// is installed all the same (it is gated from the moment it appears); a
    /// role family the build mounts is installed closed. The session records
    /// its own entries and the role entries the build installed.
    #[tokio::test]
    async fn role_entries_never_refuse_the_build_and_install_where_mounted() {
        let temp = tempfile::tempdir().unwrap();
        let factory = temp_factory(&temp);
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let role = GrantGatedTools::default()
            .with_family("shell")
            .with_tool("deploy")
            .with_tool("refused_by_policy");

        // The shell family stays off (the factory's default), so the role's
        // shell entry is ignored; `deploy` is installed though nothing mounts
        // it; the policy refuses `refused_by_policy`, so it is ignored.
        let mut build = gated_runtime_build(
            &machine,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            Some(GrantGatedTools::default()),
        )
        .await;
        build.grant_gated_tools_where_mounted = Some(role.clone());
        build.tool_access_policy = Some(meerkat_core::ops::ToolAccessPolicy::DenyList(
            ["refused_by_policy"].into_iter().collect(),
        ));
        let agent = factory
            .build_agent(build, &Config::default())
            .await
            .expect("role entries never refuse the build");
        let metadata = agent.session().session_metadata().expect("metadata");
        assert_eq!(
            metadata.tooling.grant_gated,
            GrantGatedTools::default().with_tool("deploy"),
            "only the installed role entry is recorded"
        );
        let (base, _) = names(&agent);
        assert!(
            !base.iter().any(|name| name == "shell"),
            "a role entry never mounts a family: {base:?}"
        );

        // With its switch on, the role family is mounted, and gated closed.
        let mut build = gated_runtime_build(
            &machine,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            Some(GrantGatedTools::default()),
        )
        .await;
        build.override_shell = ToolCategoryOverride::Enable;
        build.grant_gated_tools_where_mounted = Some(role);
        let agent = factory
            .build_agent(build, &Config::default())
            .await
            .expect("a mounted role family installs closed");
        let (base, visible) = names(&agent);
        assert!(base.iter().any(|name| name == "shell"), "{base:?}");
        assert!(!visible.contains("shell"), "closed: {visible:?}");
        let metadata = agent.session().session_metadata().expect("metadata");
        assert_eq!(
            metadata.tooling.grant_gated,
            GrantGatedTools::default()
                .with_family("shell")
                .with_tool("deploy")
                .with_tool("refused_by_policy"),
        );
    }

    /// The session's grants, taken from a runtime-backed build's bindings
    /// before the build consumes them.
    struct RuntimeBuildModeGrants(Arc<dyn SessionToolGrants>);

    impl RuntimeBuildModeGrants {
        fn of(build: &AgentBuildConfig) -> Self {
            match &build.runtime_build_mode {
                meerkat_core::RuntimeBuildMode::SessionOwned(bindings) => Self(Arc::clone(
                    bindings
                        .tool_grants()
                        .expect("the runtime carries the session's grants"),
                )),
                meerkat_core::RuntimeBuildMode::StandaloneEphemeral => {
                    panic!("a runtime-backed build")
                }
            }
        }
    }

    /// A host's tools with an exact catalog, for the discovery rows below:
    /// each may wait behind the deferred catalog, or none does.
    struct DeskTools {
        tools: Arc<[Arc<ToolDef>]>,
        may_wait: bool,
    }

    impl DeskTools {
        fn source() -> meerkat_core::types::ToolProvenance {
            meerkat_core::types::ToolProvenance {
                kind: meerkat_core::types::ToolSourceKind::Callback,
                source_id: "order-desk-host".into(),
                artifact: None,
            }
        }

        fn of(names: &[&str], may_wait: bool) -> Arc<dyn AgentToolDispatcher> {
            Arc::new(Self {
                tools: names
                    .iter()
                    .map(|name| {
                        let mut tool = ToolDef::new(
                            *name,
                            format!("{name} of the order desk"),
                            json!({"type": "object"}),
                        );
                        tool.provenance = Some(Self::source());
                        Arc::new(tool)
                    })
                    .collect::<Vec<_>>()
                    .into(),
                may_wait,
            })
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for DeskTools {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
            meerkat_core::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
            self.tools
                .iter()
                .map(|tool| {
                    if self.may_wait {
                        meerkat_core::ToolCatalogEntry::session_deferred(
                            Arc::clone(tool),
                            true,
                            Self::source(),
                        )
                    } else {
                        meerkat_core::ToolCatalogEntry::session_inline(Arc::clone(tool), true)
                    }
                })
                .collect::<Vec<_>>()
                .into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Err(ToolError::not_found(call.name))
        }
    }

    const GATED: &str = "orders_refund";

    /// A runtime-backed build whose gate names one of a host's four
    /// deferrable tools and whose host states `discovery`. Before a grant,
    /// the tools in `beside` are offered (the choice is in force), those in
    /// `waiting` are not, and the gated tool is not offered either: the
    /// session's filters hide a gated name before they look at whether it
    /// may wait. A grant then opens it, and it is offered without a load.
    async fn a_gated_tool_is_offered_only_once_a_grant_opens_it(
        label: &str,
        discovery: meerkat_core::ToolDiscovery,
        beside: &[&str],
        waiting: &[&str],
    ) {
        let temp = tempfile::tempdir().unwrap();
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session = Session::new();
        let session_id = session.id().clone();
        let mut build = gated_runtime_build(
            &machine,
            session,
            meerkat_core::SessionBuildIntent::Mint,
            Some(GrantGatedTools::default().with_tool(GATED)),
        )
        .await;
        // One external tool that never waits gives the build a base with an
        // exact catalog; the four that may wait are the host's own. Four, so
        // that two are left behind the catalog when two are pinned: the
        // catalog does not defer a single small tool.
        build.external_tools = Some(DeskTools::of(&["desk_status"], false));
        build.host_tools = Some(DeskTools::of(
            &["orders_lookup", GATED, "stock_count", "stock_reserve"],
            true,
        ));
        build.tool_discovery = discovery;
        let RuntimeBuildModeGrants(grants) = RuntimeBuildModeGrants::of(&build);
        let agent = temp_factory(&temp)
            .build_agent(build, &Config::default())
            .await
            .expect("a gated build with a discovery choice builds");

        let (base, visible) = names(&agent);
        assert!(
            base.iter().any(|name| name == GATED),
            "{label}: the gated tool is mounted: {base:?}"
        );
        for name in beside {
            assert!(
                visible.contains(*name),
                "{label}: {name} is offered, so the choice is in force: {visible:?}"
            );
        }
        for name in waiting {
            assert!(
                !visible.contains(*name),
                "{label}: {name} waits: {visible:?}"
            );
        }
        assert!(
            !visible.contains(GATED),
            "{label}: the gated tool is not offered while its gate is closed: {visible:?}"
        );

        machine
            .grant_tool(
                ToolGrantRequest {
                    subject: ToolGrantSubject::session(session_id),
                    target: ToolGrantTarget::Tool {
                        name: ToolName::from(GATED),
                    },
                    issuer: ToolGrantIssuer::operator(),
                    reason: None,
                    window: ToolGrantWindow::For(std::time::Duration::from_mins(10)),
                    run_scope: None,
                },
                None,
            )
            .await
            .expect("grant");
        let view = GatedToolView::new(BTreeSet::from([ToolName::from(GATED)]), BTreeMap::new());
        let open = grants.open_names(&view, None).await.expect("grants read");
        agent
            .tool_scope()
            .apply_tool_grant_open_set(open.into_inner().into_iter().collect())
            .expect("the open set applies");
        let (_, visible) = names(&agent);
        assert!(
            visible.contains(GATED),
            "{label}: the grant opens it, and it is offered without a load: {visible:?}"
        );
    }

    /// Tool discovery opens no gate: a gated tool that the build's host pins
    /// inline is offered only once a grant opens it, while the pinned tool
    /// beside it that has no gate is offered from the start.
    #[tokio::test]
    async fn a_pinned_gated_tool_is_offered_only_once_a_grant_opens_it() {
        let mut pinned = meerkat_core::ToolDiscovery::default();
        pinned.inline.insert(GATED);
        pinned.inline.insert("orders_lookup");
        a_gated_tool_is_offered_only_once_a_grant_opens_it(
            "pinned",
            pinned,
            &["orders_lookup"],
            &["stock_count", "stock_reserve"],
        )
        .await;
    }

    /// The same under mode `inline`: every tool that has no gate is offered
    /// from the start, and the gated tool only once a grant opens it.
    #[tokio::test]
    async fn a_gated_tool_under_mode_inline_is_offered_only_once_a_grant_opens_it() {
        a_gated_tool_is_offered_only_once_a_grant_opens_it(
            "mode inline",
            meerkat_core::ToolDiscovery::with_mode(Some(meerkat_core::ToolDiscoveryMode::Inline)),
            &["orders_lookup", "stock_count", "stock_reserve"],
            &[],
        )
        .await;
    }

    #[tokio::test]
    async fn explicit_disable_and_grant_gate_conflict_fails_typed() {
        let temp = tempfile::tempdir().unwrap();
        let err = temp_factory(&temp)
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(MockLlmClient)),
                    override_shell: ToolCategoryOverride::Disable,
                    grant_gated_tools: Some(shell_gate()),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .err()
            .expect("a disabled family cannot be gated");
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::FamilyDisabled { family })
                    if family == "shell"
            ),
            "got: {err:?}"
        );

        let err = temp_factory(&temp)
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(MockLlmClient)),
                    grant_gated_tools: Some(GrantGatedTools::default().with_family("shel")),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .err()
            .expect("an unknown family cannot be gated");
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::UnknownFamily { family })
                    if family == "shel"
            ),
            "got: {err:?}"
        );
    }

    /// A gate that names a family or a tool the final dispatcher does not
    /// mount could never open, so the build refuses it.
    async fn standalone_gate_error(
        factory: AgentFactory,
        gate: GrantGatedTools,
    ) -> BuildAgentError {
        factory
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(MockLlmClient)),
                    grant_gated_tools: Some(gate),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .err()
            .expect("the gate is refused")
    }

    #[tokio::test]
    async fn a_gated_comms_family_without_a_comms_runtime_is_refused() {
        // Comms tools mount only with a comms runtime, which this build has
        // not: the gate does not mount the family itself.
        let temp = tempfile::tempdir().unwrap();
        let err = standalone_gate_error(
            temp_factory(&temp),
            GrantGatedTools::default().with_family("comms"),
        )
        .await;
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::FamilyNotMounted { family })
                    if family == "comms"
            ),
            "got: {err:?}"
        );
    }

    #[tokio::test]
    async fn an_unmounted_builtin_name_cannot_be_grant_gated() {
        // The factory's own default leaves the shell family off, and a gated
        // name (unlike a gated family) mounts nothing.
        let temp = tempfile::tempdir().unwrap();
        let err = standalone_gate_error(
            temp_factory(&temp),
            GrantGatedTools::default().with_tool("shell"),
        )
        .await;
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::ToolNotMounted { tool })
                    if tool == "shell"
            ),
            "got: {err:?}"
        );
    }

    #[tokio::test]
    async fn a_gated_family_the_build_does_not_mount_is_refused() {
        // The tasks family shares the builtins' category, so the gate does not
        // mount it: with the builtins off it mounts nowhere.
        let temp = tempfile::tempdir().unwrap();
        let err = standalone_gate_error(
            temp_factory(&temp),
            GrantGatedTools::default().with_family("tasks"),
        )
        .await;
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::FamilyNotMounted { family })
                    if family == "tasks"
            ),
            "got: {err:?}"
        );

        // With the builtins on the family is mounted, and only the missing
        // grant service refuses this standalone build.
        let err = standalone_gate_error(
            temp_factory(&temp).builtins(true),
            GrantGatedTools::default().with_family("tasks"),
        )
        .await;
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::NoGrantService)
            ),
            "got: {err:?}"
        );
    }

    #[tokio::test]
    async fn a_statically_denied_or_read_only_refused_name_cannot_be_grant_gated() {
        let temp = tempfile::tempdir().unwrap();
        for policy in [
            deny_list_policy(&["shell"]),
            meerkat_core::ops::ToolAccessPolicy::ReadOnly,
        ] {
            let err = temp_factory(&temp)
                .build_agent(
                    AgentBuildConfig {
                        llm_client_override: Some(Arc::new(MockLlmClient)),
                        tool_access_policy: Some(policy.clone()),
                        grant_gated_tools: Some(shell_gate()),
                        ..AgentBuildConfig::new("claude-sonnet-4-5")
                    },
                    &Config::default(),
                )
                .await
                .err()
                .expect("a name no grant could open cannot be gated");
            assert!(
                matches!(
                    &err,
                    BuildAgentError::GrantGate(GrantGateBuildError::PolicyRefused { .. })
                ),
                "{policy:?}: got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_gated_web_search_disables_provider_native_search() {
        // gpt-5.4 serves web search natively, and the session's provider
        // params ask for it. A gate that covers web search disables every
        // provider-native tool for the build, so the session's (and every
        // later turn's) native search is stripped from each request and the
        // gated `web_search` tool is the only search path: mounted, and
        // closed until a grant opens it.
        let temp = tempfile::tempdir().unwrap();
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let mut build = gated_runtime_build(
            &machine,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            Some(GrantGatedTools::default().with_family("web_search")),
        )
        .await;
        build.model = "gpt-5.4".to_string();
        build.web_search_executor_override = Some(Arc::new(NoopWebSearchExecutor));
        build.provider_params = Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(
                    meerkat_core::lifecycle::run_primitive::OpenAiProviderTag {
                        web_search: Some(
                            meerkat_core::lifecycle::run_primitive::OpaqueProviderBody::from_value(
                                &serde_json::json!({"type": "web_search"}),
                            ),
                        ),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            },
        );
        let agent = temp_factory(&temp)
            .build_agent(build, &Config::default())
            .await
            .expect("a gated web search builds on a native-search model");
        let (base, visible) = names(&agent);
        assert!(
            base.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
            "the gated tool is the search path, so native search is off: {base:?}"
        );
        assert!(
            !visible.contains(WEB_SEARCH_TOOL_NAME),
            "and it starts closed: {visible:?}"
        );
    }

    #[tokio::test]
    async fn a_gate_that_does_not_cover_web_search_leaves_an_enabled_search_ungoverned() {
        // claude-sonnet-4-5 serves web search natively. A gate that covers
        // something else leaves the provider's own tools on, so an explicit
        // enable keeps the provider's own search and no ordinary
        // `web_search` tool is added, exactly as without a gate.
        for gate in [
            None,
            Some(GrantGatedTools::default().with_mcp_server("later")),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let machine = Arc::new(MeerkatMachine::ephemeral());
            let mut build = gated_runtime_build(
                &machine,
                Session::new(),
                meerkat_core::SessionBuildIntent::Mint,
                gate.clone(),
            )
            .await;
            build.override_web_search = meerkat_core::ToolCategoryOverride::Enable;
            build.web_search_executor_override = Some(Arc::new(NoopWebSearchExecutor));
            let agent = temp_factory(&temp)
                .build_agent(build, &Config::default())
                .await
                .expect("an enabled web search builds on a native-search model");
            let (base, _visible) = names(&agent);
            assert!(
                !base.iter().any(|name| name == WEB_SEARCH_TOOL_NAME),
                "{gate:?}: the provider's own search serves the enable: {base:?}"
            );
        }
    }

    #[tokio::test]
    async fn standalone_build_without_grant_service_refuses_a_grant_gate() {
        let temp = tempfile::tempdir().unwrap();
        let err = temp_factory(&temp)
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(MockLlmClient)),
                    grant_gated_tools: Some(shell_gate()),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .err()
            .expect("a standalone build has no grant service");
        assert!(
            matches!(
                &err,
                BuildAgentError::GrantGate(GrantGateBuildError::NoGrantService)
            ),
            "got: {err:?}"
        );

        // An empty gate is no gate: the standalone build builds.
        temp_factory(&temp)
            .build_agent(
                AgentBuildConfig {
                    llm_client_override: Some(Arc::new(MockLlmClient)),
                    grant_gated_tools: Some(GrantGatedTools::default()),
                    ..AgentBuildConfig::new("claude-sonnet-4-5")
                },
                &Config::default(),
            )
            .await
            .expect("an empty gate needs no grant service");
    }

    #[tokio::test]
    async fn resume_restores_the_session_grant_gate() {
        let temp = tempfile::tempdir().unwrap();
        let first = Arc::new(MeerkatMachine::ephemeral());
        let build = gated_runtime_build(
            &first,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            Some(shell_gate()),
        )
        .await;
        let agent = temp_factory(&temp)
            .build_agent(build, &Config::default())
            .await
            .expect("a gated build builds");
        let session = agent.session().clone();
        drop(agent);

        // Another runtime resumes the session, naming no gate.
        let second = Arc::new(MeerkatMachine::ephemeral());
        let resume = gated_runtime_build(
            &second,
            session,
            meerkat_core::SessionBuildIntent::Resume,
            None,
        )
        .await;
        let agent = temp_factory(&temp)
            .build_agent(resume, &Config::default())
            .await
            .expect("the resume builds");
        let (base, visible) = names(&agent);
        assert!(
            base.iter().any(|name| name == "shell"),
            "the restored gate mounts its family: {base:?}"
        );
        assert!(
            !visible.contains("shell"),
            "and the resumed session starts closed: {visible:?}"
        );
        assert_eq!(
            agent
                .session()
                .session_metadata()
                .expect("metadata")
                .tooling
                .grant_gated,
            shell_gate()
        );
    }

    /// `request_tool_grant` is mounted by every gated build, visible (the
    /// tool itself is not gated), and by no ungated build.
    #[tokio::test]
    async fn request_tool_grant_is_mounted_only_by_a_gated_build() {
        use meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL;

        let temp = tempfile::tempdir().unwrap();
        let factory = temp_factory(&temp);
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let on_machine = &machine;
        let build = move |gate: Option<GrantGatedTools>| {
            gated_runtime_build(
                on_machine,
                Session::new(),
                meerkat_core::SessionBuildIntent::Mint,
                gate,
            )
        };
        let mounted = |agent: &meerkat::DynAgent| {
            let (base, visible) = names(agent);
            (
                base.iter().any(|name| name == REQUEST_TOOL_GRANT_TOOL),
                visible.contains(REQUEST_TOOL_GRANT_TOOL),
            )
        };

        let agent = factory
            .build_agent(build(Some(shell_gate())).await, &Config::default())
            .await
            .expect("a gated build builds");
        assert_eq!(
            mounted(&agent),
            (true, true),
            "a gated build mounts it open"
        );

        let agent = factory
            .build_agent(build(None).await, &Config::default())
            .await
            .expect("an ungated build builds");
        assert_eq!(mounted(&agent), (false, false), "nothing is gated");
    }

    /// A deny list may name a tool no vocabulary declares while the gate
    /// names an MCP server the build does not configure, or gates every
    /// server it does not configure: such a server may be attached later and
    /// provide any name, so the name is enforced by name at call time instead
    /// of failing the build. Without such a gate the build refuses it.
    #[tokio::test]
    async fn a_gated_unconfigured_server_defers_an_unknown_deny_name() {
        let temp = tempfile::tempdir().unwrap();
        let machine = Arc::new(MeerkatMachine::ephemeral());
        for gate in [
            GrantGatedTools::default().with_mcp_server("tickets"),
            GrantGatedTools::default().with_unconfigured_mcp_servers(),
        ] {
            let mut build = gated_runtime_build(
                &machine,
                Session::new(),
                meerkat_core::SessionBuildIntent::Mint,
                Some(gate.clone()),
            )
            .await;
            build.declared_tool_restriction = Some(declared_restriction(&["open_ticket"], false));
            temp_factory(&temp)
                .build_agent(build, &Config::default())
                .await
                .unwrap_or_else(|err| panic!("{gate:?} defers the name: {err:?}"));
        }

        let mut build = gated_runtime_build(
            &machine,
            Session::new(),
            meerkat_core::SessionBuildIntent::Mint,
            None,
        )
        .await;
        build.declared_tool_restriction = Some(declared_restriction(&["open_ticket"], false));
        let err = temp_factory(&temp)
            .build_agent(build, &Config::default())
            .await
            .err()
            .expect("without a gated unconfigured server the name is unknown");
        assert!(
            matches!(&err, BuildAgentError::DeclaredToolUnknown(unknown) if unknown.tool == "open_ticket"),
            "got: {err:?}"
        );
    }
}

/// Named secret slots through the factory: the host's policy names a
/// session's slots at every build, the session's shell commands launch with
/// the values its realm's credential custody holds, and nothing of either is
/// stored with the session.
#[cfg(unix)]
mod shell_secret_slots {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    use meerkat_core::auth::{
        ShellSecretSlotCustody, ShellSecretSlotGrant, ShellSecretSlotName, ShellSecretSlotPolicy,
        ShellSecretSlotRefusal, ShellSecretSlotSubject, ShellSecretSlotValues,
    };

    /// A synthetic value the rows keep in the host's store.
    const CANARY: &str = "facade-slot-canary-4a1d";
    const REALM: &str = "slot-realm";
    const SHOW_SLOT: &str = "printf 'len:%s out:%s:end\\n' \"${#ROW_SLOT}\" \"$ROW_SLOT\"";
    const SHOW_HOME: &str = "printf 'home:%s\\n' \"${HOME+set}\"";

    fn slot(name: &str) -> ShellSecretSlotName {
        ShellSecretSlotName::parse(name).expect("slot name")
    }

    fn realm() -> meerkat_core::RealmId {
        meerkat_core::RealmId::parse(REALM).expect("realm id")
    }

    /// A host configuration whose shell is `sh`, unrestricted.
    fn sh_host_config() -> Config {
        let mut config = Config::default();
        config.shell.program = "sh".to_string();
        config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
        config
    }

    /// The host's own secret store, for the rows: each value under a
    /// reference only this store knows. It is the custody a grant names, and
    /// it records the slot names it was asked for.
    #[derive(Default)]
    struct HostStore {
        values: Mutex<BTreeMap<String, String>>,
        asked: Mutex<Vec<Vec<String>>>,
    }

    impl HostStore {
        /// Where this store keeps a slot's value: its own knowledge.
        fn reference(slot: &str) -> String {
            format!("host-store/shell/{slot}")
        }

        fn put(&self, slot: &str, value: &str) {
            self.values
                .lock()
                .expect("the store")
                .insert(Self::reference(slot), value.to_owned());
        }

        fn asked(&self) -> Vec<Vec<String>> {
            self.asked.lock().expect("the record").clone()
        }
    }

    #[async_trait]
    impl ShellSecretSlotCustody for HostStore {
        async fn resolve(
            &self,
            slots: &BTreeSet<ShellSecretSlotName>,
        ) -> Result<ShellSecretSlotValues, ShellSecretSlotRefusal> {
            self.asked
                .lock()
                .expect("the record")
                .push(slots.iter().map(|slot| slot.as_str().to_owned()).collect());
            let stored = self.values.lock().expect("the store");
            let mut values = ShellSecretSlotValues::new();
            for slot in slots {
                match stored.get(&Self::reference(slot.as_str())) {
                    Some(value) => values.insert(slot, value.clone()),
                    None => return Err(ShellSecretSlotRefusal::NotStored { slot: slot.clone() }),
                }
            }
            Ok(values)
        }
    }

    /// The grant of `ROW_SLOT` over the host's store.
    fn row_grant(store: &Arc<HostStore>) -> ShellSecretSlotGrant {
        ShellSecretSlotGrant::new(BTreeSet::from([slot("ROW_SLOT")]), store.clone())
    }

    /// The rows' host policy: `ROW_SLOT`, from the host's store, for a
    /// session of the rows' realm (and, with `without_a_realm`, for a
    /// session that has none), no grant for any other session. It records
    /// who it was asked about.
    struct RowPolicy {
        store: Arc<HostStore>,
        without_a_realm: bool,
        asked: Mutex<Vec<(Option<meerkat_core::RealmId>, meerkat_core::SessionId)>>,
    }

    impl RowPolicy {
        fn over(store: &Arc<HostStore>) -> Self {
            Self {
                store: store.clone(),
                without_a_realm: false,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<(Option<meerkat_core::RealmId>, meerkat_core::SessionId)> {
            self.asked.lock().expect("the record").clone()
        }
    }

    impl ShellSecretSlotPolicy for RowPolicy {
        fn grant_for(
            &self,
            subject: &ShellSecretSlotSubject<'_>,
        ) -> Result<Option<ShellSecretSlotGrant>, ShellSecretSlotRefusal> {
            self.asked
                .lock()
                .expect("the record")
                .push((subject.realm.cloned(), subject.session_id.clone()));
            let granted = match subject.realm {
                Some(asked) => asked == &realm(),
                None => self.without_a_realm,
            };
            Ok(granted.then(|| row_grant(&self.store)))
        }
    }

    /// A host policy that cannot decide.
    struct UndecidedPolicy;

    impl ShellSecretSlotPolicy for UndecidedPolicy {
        fn grant_for(
            &self,
            _subject: &ShellSecretSlotSubject<'_>,
        ) -> Result<Option<ShellSecretSlotGrant>, ShellSecretSlotRefusal> {
            Err(ShellSecretSlotRefusal::Unavailable)
        }
    }

    /// A factory as a stock host makes it: no secret slot policy.
    fn stock_factory(temp: &tempfile::TempDir) -> AgentFactory {
        temp_factory(temp).project_root(temp.path())
    }

    /// A build with the shell on, in `realm`. It names no slot: no build
    /// input can.
    fn build_in(realm: Option<meerkat_core::RealmId>, resume: Option<Session>) -> AgentBuildConfig {
        AgentBuildConfig {
            llm_client_override: Some(Arc::new(MockLlmClient)),
            override_shell: ToolCategoryOverride::Enable,
            realm_id: realm,
            resume_session: resume,
            ..AgentBuildConfig::new("claude-sonnet-4-5")
        }
    }

    /// One shell call through the agent's own dispatcher: whether it is an
    /// error result, and the text the model reads.
    async fn shell_call(agent: &mut meerkat::DynAgent, command: &str) -> (bool, String) {
        let outcome = agent
            .dispatch_external_tool_call(meerkat_core::ToolCall::new(
                "call-shell".to_string(),
                "shell".to_string(),
                json!({ "command": command }),
            ))
            .await
            .expect("a shell call answers with a tool result");
        (outcome.result.is_error, outcome.result.text_content())
    }

    #[tokio::test]
    async fn a_session_the_hosts_policy_grants_launches_with_values_from_the_hosts_custody() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(HostStore::default());
        let policy = Arc::new(RowPolicy::over(&store));
        let factory = stock_factory(&temp).with_shell_secret_slot_policy(policy.clone());
        store.put("ROW_SLOT", CANARY);

        let mut agent = factory
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
            .expect("the session builds");
        assert_eq!(
            policy.asked(),
            [(Some(realm()), agent.session().id().clone())],
            "the policy was asked once, about this session in its realm"
        );
        assert!(
            store.asked().is_empty(),
            "a build reads no value: the custody is asked at a launch"
        );
        let (is_error, text) = shell_call(&mut agent, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!("len:{} out:[REDACTED]:end", CANARY.len())),
            "the command received the slot's value from the host's custody, hidden: {text}"
        );
        assert!(!text.contains(CANARY), "the result holds the slot's value");
        assert_eq!(
            store.asked(),
            [vec!["ROW_SLOT".to_owned()]],
            "the launch asked the host's custody once, by the slot's name alone"
        );

        // Nothing of the slot is stored with the session: not its value and
        // not its name.
        let stored = serde_json::to_string(agent.session()).expect("the session's document");
        assert!(
            !stored.contains(CANARY) && !stored.contains("ROW_SLOT"),
            "the stored session holds the slot's value or its name"
        );

        // A rebuild of the session asks the policy again and reads the value
        // the host's store holds then.
        store.put("ROW_SLOT", &format!("{CANARY}-rotated"));
        let session = agent.session().clone();
        let session_id = session.id().clone();
        let mut resumed = factory
            .build_agent(build_in(Some(realm()), Some(session)), &sh_host_config())
            .await
            .expect("the session resumes");
        let (is_error, text) = shell_call(&mut resumed, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!(
                "len:{} out:[REDACTED]:end",
                CANARY.len() + "-rotated".len()
            )),
            "the rebuilt session receives the slot again and reads its current value: {text}"
        );
        assert!(!text.contains(CANARY), "the result holds the slot's value");
        assert_eq!(
            policy.asked(),
            [
                (Some(realm()), session_id.clone()),
                (Some(realm()), session_id),
            ],
            "the rebuild asked the policy again about the same session"
        );

        // A session the policy grants nothing launches as one without
        // slots: it inherits the host's environment and receives no slot.
        let other = meerkat_core::RealmId::parse("other-realm").expect("realm id");
        let mut ungranted = factory
            .build_agent(build_in(Some(other), None), &sh_host_config())
            .await
            .expect("the session builds");
        let (is_error, text) = shell_call(&mut ungranted, SHOW_HOME).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("home:set"),
            "a session with no slot inherits the host's environment: {text}"
        );
        let (is_error, text) = shell_call(&mut ungranted, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("len:0 out::end"),
            "a session the policy grants nothing receives no slot: {text}"
        );

        // The host stamps who a session is, with or without a realm: a
        // session without a realm that the policy grants is served by the
        // custody its grant names.
        let realmless = stock_factory(&temp).with_shell_secret_slot_policy(Arc::new(RowPolicy {
            without_a_realm: true,
            ..RowPolicy::over(&store)
        }));
        let mut served = realmless
            .build_agent(build_in(None, None), &sh_host_config())
            .await
            .expect("the session builds");
        let (is_error, text) = shell_call(&mut served, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!(
                "len:{} out:[REDACTED]:end",
                CANARY.len() + "-rotated".len()
            )),
            "a granted session without a realm is served by its grant's custody: {text}"
        );
    }

    /// A host policy that grants `ROW_SLOT` to the sessions it was told,
    /// and records which sessions it was asked about.
    struct NamedSessionsPolicy {
        store: Arc<HostStore>,
        named: Mutex<BTreeSet<String>>,
        asked: Mutex<Vec<String>>,
    }

    impl NamedSessionsPolicy {
        fn over(store: &Arc<HostStore>) -> Self {
            Self {
                store: store.clone(),
                named: Mutex::new(BTreeSet::new()),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl ShellSecretSlotPolicy for NamedSessionsPolicy {
        fn grant_for(
            &self,
            subject: &ShellSecretSlotSubject<'_>,
        ) -> Result<Option<ShellSecretSlotGrant>, ShellSecretSlotRefusal> {
            let session = subject.session_id.to_string();
            let named = self.named.lock().expect("the list").contains(&session);
            self.asked.lock().expect("the record").push(session);
            Ok(named.then(|| row_grant(&self.store)))
        }
    }

    #[tokio::test]
    async fn a_fork_child_is_judged_by_the_policy_for_itself() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(HostStore::default());
        let policy = Arc::new(NamedSessionsPolicy::over(&store));
        let factory = stock_factory(&temp).with_shell_secret_slot_policy(policy.clone());
        store.put("ROW_SLOT", CANARY);

        // The source session, first built before the host named it.
        let source = factory
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
            .expect("the source builds");
        let source_session = source.session().clone();
        let source_id = source_session.id().to_string();
        drop(source);
        policy
            .named
            .lock()
            .expect("the list")
            .insert(source_id.clone());

        // The host names the source: its rebuild receives the slot.
        let mut source = factory
            .build_agent(
                build_in(Some(realm()), Some(source_session.clone())),
                &sh_host_config(),
            )
            .await
            .expect("the source rebuilds");
        let (is_error, text) = shell_call(&mut source, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!("len:{} out:[REDACTED]:end", CANARY.len())),
            "the session the host names receives the slot: {text}"
        );

        // A fork child of that session is another session: the policy is
        // asked about the child, and what the source receives is not handed
        // down to it. The child is seated as a durable fork seats it: its
        // own id over its source's session metadata.
        let mut child_session = source_session.fork();
        child_session
            .set_session_metadata(
                source_session
                    .session_metadata()
                    .expect("the source holds its session metadata"),
            )
            .expect("the child takes its source's session metadata");
        let child_id = child_session.id().to_string();
        assert_ne!(child_id, source_id, "a fork child has its own id");
        let mut child = factory
            .build_agent(
                build_in(Some(realm()), Some(child_session)),
                &sh_host_config(),
            )
            .await
            .expect("the child builds");
        assert_eq!(
            *policy.asked.lock().expect("the record"),
            [source_id.clone(), source_id, child_id],
            "the policy was asked about the source twice and then about the child itself"
        );
        let (is_error, text) = shell_call(&mut child, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("len:0 out::end"),
            "a fork child the host does not name receives no slot of its source: {text}"
        );
    }

    /// A host policy that grants `ROW_SLOT` whenever it can find its word in
    /// anything the subject shows of itself: the row's stand-in for every
    /// way a policy could read a name out of its subject.
    struct GrantsWhereItFinds(&'static str, Arc<HostStore>);

    impl ShellSecretSlotPolicy for GrantsWhereItFinds {
        fn grant_for(
            &self,
            subject: &ShellSecretSlotSubject<'_>,
        ) -> Result<Option<ShellSecretSlotGrant>, ShellSecretSlotRefusal> {
            Ok(format!("{subject:?}")
                .contains(self.0)
                .then(|| row_grant(&self.1)))
        }
    }

    /// The build of a spawned mob member as the mob runtime makes it: the
    /// binding names the mob, the profile, and the identity name the spawn
    /// request gave. (The row judges that build; it runs no spawn through a
    /// live mob.)
    fn spawned_member_build() -> AgentBuildConfig {
        let mut build = build_in(Some(realm()), None);
        build.mob_member_binding = Some(meerkat_core::MobMemberBinding {
            mob_id: "home".to_owned(),
            role: "worker".to_owned(),
            member: "payments-1".to_owned(),
        });
        build
    }

    #[tokio::test]
    async fn no_name_of_a_spawned_members_binding_can_key_a_grant() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(HostStore::default());
        store.put("ROW_SLOT", CANARY);

        // The identity name a spawn supplied, the profile and the mob id: a
        // policy keyed by any of them finds it nowhere in its subject, and
        // the member launches as a session without slots.
        for word in ["payments-1", "worker", "home"] {
            let by_name = stock_factory(&temp)
                .with_shell_secret_slot_policy(Arc::new(GrantsWhereItFinds(word, store.clone())));
            let mut member = by_name
                .build_agent(spawned_member_build(), &sh_host_config())
                .await
                .expect("the member builds");
            let (is_error, text) = shell_call(&mut member, SHOW_SLOT).await;
            assert!(!is_error, "the command ran: {text}");
            assert!(
                text.contains("len:0 out::end"),
                "a member received a slot granted by `{word}`, a name of its binding: {text}"
            );
        }
        assert!(
            store.asked().is_empty(),
            "the host's custody was asked for a session the policy granted nothing"
        );

        // The realm is what the host stamped: a policy keyed by it grants
        // the same member its slot.
        let by_realm = stock_factory(&temp)
            .with_shell_secret_slot_policy(Arc::new(GrantsWhereItFinds(REALM, store.clone())));
        let mut member = by_realm
            .build_agent(spawned_member_build(), &sh_host_config())
            .await
            .expect("the member builds");
        let (is_error, text) = shell_call(&mut member, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!("len:{} out:[REDACTED]:end", CANARY.len())),
            "a policy keyed by the realm grants the member its slot: {text}"
        );
    }

    #[tokio::test]
    async fn a_granted_slot_without_a_value_is_refused_and_an_undecided_policy_refuses_the_build() {
        let temp = tempfile::tempdir().unwrap();

        // The host's store holds no value for the granted slot: the call is
        // refused by slot name, and nothing is launched.
        let store = Arc::new(HostStore::default());
        let factory =
            stock_factory(&temp).with_shell_secret_slot_policy(Arc::new(RowPolicy::over(&store)));
        let mut unstored = factory
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
            .expect("the session builds");
        let (is_error, text) = shell_call(&mut unstored, "printf ran > ran").await;
        assert!(is_error, "a slot with no value refuses the call: {text}");
        assert!(
            text.contains("shell_secret_slot_refused") && text.contains("not_stored"),
            "the refusal is typed and names its kind: {text}"
        );
        assert!(
            text.contains("ROW_SLOT"),
            "the refusal names the slot: {text}"
        );
        assert!(
            !temp.path().join("ran").exists(),
            "a refused call ran its command"
        );

        // A policy that cannot decide refuses the build of that session, and
        // the build's error is the refusal's kind and nothing after it.
        let undecided =
            stock_factory(&temp).with_shell_secret_slot_policy(Arc::new(UndecidedPolicy));
        match undecided
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
        {
            Ok(_) => panic!("a session the policy does not answer for was built"),
            Err(error) => assert_eq!(
                error.to_string(),
                "Config error: the shell secret slot policy refused this session: unavailable",
                "the build is refused by the refusal's kind alone"
            ),
        }
    }

    /// Default deny. A host that installs no policy, as every stock host
    /// does, grants no slot: neither a stored name nor a restored session is
    /// a grant, whatever a host's store holds. A session's record that names
    /// a slot (in its build state and as a metadata record of its own) is
    /// restored from that record while the host's store holds the slot's
    /// value: on a factory with no policy, and on one whose policy does not
    /// name the session, it launches as a session without slots, and the
    /// host's custody is never asked. Only a policy's grant at that build
    /// gives it the slot.
    #[tokio::test]
    async fn a_restored_session_whose_record_names_a_slot_receives_none_without_the_policy() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(HostStore::default());
        store.put("ROW_SLOT", CANARY);

        // A stock host's own session: no slot, the host's environment, and
        // nothing about slots in its record.
        let stock = stock_factory(&temp);
        let mut plain = stock
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
            .expect("the session builds");
        let (is_error, text) = shell_call(&mut plain, SHOW_HOME).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("home:set"),
            "a session with no slot inherits the host's environment: {text}"
        );
        let (is_error, text) = shell_call(&mut plain, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("len:0 out::end"),
            "a stock host's session received a slot: {text}"
        );
        let stored = serde_json::to_string(plain.session()).expect("the session's document");
        assert!(
            !stored.contains("secret_slot"),
            "a session with no slot stores something about slots"
        );

        // The session, first built while a host's policy granted it.
        let granting =
            stock_factory(&temp).with_shell_secret_slot_policy(Arc::new(RowPolicy::over(&store)));
        let mut agent = granting
            .build_agent(build_in(Some(realm()), None), &sh_host_config())
            .await
            .expect("the session builds");
        let (is_error, text) = shell_call(&mut agent, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains(&format!("len:{} out:[REDACTED]:end", CANARY.len())),
            "the session the policy grants receives the slot: {text}"
        );
        let asked_while_granted = store.asked();

        // Its stored record, with the slot's name written into it twice: as
        // a member of the build state and as a metadata record of its own.
        let mut document = serde_json::to_value(agent.session()).expect("the session's document");
        assert!(
            document["metadata"]["session_build_state"].is_object(),
            "the row writes into the session's own build state"
        );
        document["metadata"]["session_build_state"]["shell_secret_slots"] = json!(["ROW_SLOT"]);
        document["metadata"]["shell_secret_slots"] = json!(["ROW_SLOT"]);
        let restored: Session =
            serde_json::from_value(document).expect("the record is read as a session");
        assert!(
            serde_json::to_string(&restored)
                .expect("the restored session's document")
                .contains("ROW_SLOT"),
            "the restored session's record names the slot"
        );

        // Restored on a stock host: no slot, the host's environment.
        let mut unpoliced = stock
            .build_agent(
                build_in(Some(realm()), Some(restored.clone())),
                &sh_host_config(),
            )
            .await
            .expect("the session is restored");
        let (is_error, text) = shell_call(&mut unpoliced, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("len:0 out::end"),
            "a restored session received a slot its record names, with no policy: {text}"
        );
        assert!(!text.contains(CANARY), "the result holds the slot's value");
        let (is_error, text) = shell_call(&mut unpoliced, SHOW_HOME).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("home:set"),
            "it launches as a session without slots: {text}"
        );

        // Restored on a host whose policy does not name it: no slot either.
        let unnaming = Arc::new(NamedSessionsPolicy::over(&store));
        let unnaming_factory = stock_factory(&temp).with_shell_secret_slot_policy(unnaming.clone());
        let mut unnamed = unnaming_factory
            .build_agent(
                build_in(Some(realm()), Some(restored.clone())),
                &sh_host_config(),
            )
            .await
            .expect("the session is restored");
        assert_eq!(
            *unnaming.asked.lock().expect("the record"),
            [restored.id().to_string()],
            "the policy was asked about the restored session"
        );
        let (is_error, text) = shell_call(&mut unnamed, SHOW_SLOT).await;
        assert!(!is_error, "the command ran: {text}");
        assert!(
            text.contains("len:0 out::end"),
            "a restored session received a slot its record names, against the policy: {text}"
        );
        assert_eq!(
            store.asked(),
            asked_while_granted,
            "the host's custody was asked for a session nothing granted"
        );
    }
}
