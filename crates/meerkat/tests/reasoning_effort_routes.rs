//! The provider-neutral `reasoning_effort` level on every route, through a
//! real agent loop.
//!
//! Each row builds the facade's agent on the real provider client of a route
//! and runs it against a loopback stub that records every request. The
//! routes are the three direct provider APIs, a self-hosted server on both
//! of its APIs, and the Copilot backend of each provider family. No row
//! sends a request anywhere but the stub; the Copilot account and its model
//! list are hand-written, generic stand-ins.
//!
//! What the rows pin, for every route:
//!
//! - a level the route's facts admit reaches the provider in the route's own
//!   field on every request of the run (a tool call round trip, streamed
//!   text, a structured-output request), and the run reports it;
//! - a level the facts do not admit, and a level nothing states the facts
//!   for, is refused with the typed refusal before any request is sent;
//! - a route that changes between the resolution of a level and the
//!   preparation of its request is resolved again, never sent with the
//!   earlier route's field.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::{
    Router,
    extract::State,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use meerkat::{
    AgentBuilder, AgentFactory, AgentToolDispatcher, BuildAgentError, DynAgent, ToolDef, ToolError,
};
use meerkat_core::error::{LlmProviderErrorKind, LlmProviderErrorRetryability};
use meerkat_core::event::AgentErrorReason;
use meerkat_core::lifecycle::run_primitive::{
    AnthropicProviderTag, AnthropicThinkingConfig, ProviderParamsOverride, ProviderTag,
};
use meerkat_core::model_profile::capabilities::EffortLevel;
use meerkat_core::provider_matrix::{
    AnthropicBackendKind, GoogleBackendKind, OpenAiBackendKind, SelfHostedBackendKind,
};
use meerkat_core::{
    AgentError, AgentEvent, Config, ModelApi, OutputSchema, Provider, ReasoningBackend,
    ReasoningEffortDecidedBy, ReasoningEffortRefusal, ReasoningEffortRefusalReason,
    ReasoningEffortResolution, ReasoningFactsSource, ReasoningLevelFacts, ReasoningRoute,
    ReasoningRouteObservation, RetryPolicy, Session, ToolCallView, ToolDispatchOutcome, ToolResult,
    TurnErrorMetadata, TurnTerminalCauseKind,
};
use meerkat_llm_core::{
    LlmClient, LlmError, LlmReplayProjection, LlmRequest, LlmStream, PreparedLlmRequest,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[path = "support/test_session_store.rs"]
mod test_session_store;
use test_session_store::TestSessionStore;

// ---------------------------------------------------------------------------
// The stub: one loopback server for every provider API
// ---------------------------------------------------------------------------

const TOOL: &str = "lookup";
const ANSWER: [&str; 2] = ["The lookup ", "is done."];
const STRUCTURED: &str = r#"{"answer":"done"}"#;

/// What the stub answers one request with.
#[derive(Clone, Copy, Debug)]
enum Reply {
    /// One call of [`TOOL`].
    ToolCall,
    /// [`ANSWER`], streamed in two parts.
    Text,
    /// [`STRUCTURED`], the reply to a structured-output request.
    Json,
}

#[derive(Clone, Debug)]
struct Recorded {
    path: String,
    body: Value,
}

#[derive(Clone)]
struct StubState {
    script: Arc<Vec<Reply>>,
    /// An HTTP status and a JSON body to answer every request with, in
    /// place of the script.
    refusal: Option<(StatusCode, &'static str)>,
    recorded: Arc<Mutex<Vec<Recorded>>>,
}

struct Stub {
    base: String,
    recorded: Arc<Mutex<Vec<Recorded>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Stub {
    /// Serve `script` in order (the last reply repeats) on every provider
    /// API path, recording each request's path and body.
    async fn spawn(script: &[Reply]) -> Self {
        Self::serve_with(script, None).await
    }

    /// Answer every request on a provider API path with `status` and the
    /// JSON `body`, recording each request's path and body.
    async fn spawn_refusing(status: StatusCode, body: &'static str) -> Self {
        Self::serve_with(&[], Some((status, body))).await
    }

    async fn serve_with(script: &[Reply], refusal: Option<(StatusCode, &'static str)>) -> Self {
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new().fallback(serve).with_state(StubState {
            script: Arc::new(script.to_vec()),
            refusal,
            recorded: Arc::clone(&recorded),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
        let addr = listener.local_addr().expect("stub addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve stub");
        });
        Self {
            base: format!("http://{addr}"),
            recorded,
            server,
        }
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.recorded.lock().unwrap().clone()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// The provider API a request path belongs to.
fn api_of_path(path: &str) -> Option<ModelApi> {
    if path.ends_with("/chat/completions") {
        Some(ModelApi::ChatCompletions)
    } else if path.ends_with("/responses") {
        Some(ModelApi::Responses)
    } else if path.ends_with("/messages") {
        Some(ModelApi::Messages)
    } else if path.contains(":streamGenerateContent") {
        Some(ModelApi::GenerateContent)
    } else {
        None
    }
}

async fn serve(State(state): State<StubState>, uri: Uri, body: String) -> Response {
    let path = uri.path().to_string();
    let Some(api) = api_of_path(&path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let body = serde_json::from_str(&body).unwrap_or(Value::Null);
    let index = {
        let mut recorded = state.recorded.lock().unwrap();
        recorded.push(Recorded { path, body });
        recorded.len() - 1
    };
    if let Some((status, body)) = state.refusal {
        return (status, [("content-type", "application/json")], body).into_response();
    }
    let reply = state
        .script
        .get(index)
        .or_else(|| state.script.last())
        .copied()
        .unwrap_or(Reply::Text);
    ([("content-type", "text/event-stream")], render(api, reply)).into_response()
}

/// `data:` lines, each followed by `separator`.
fn sse(separator: &str, data: &[Value]) -> String {
    let mut body = String::new();
    for value in data {
        body.push_str("data: ");
        body.push_str(&value.to_string());
        body.push_str(separator);
    }
    body
}

/// The text parts a reply streams.
fn parts(reply: Reply) -> Vec<&'static str> {
    match reply {
        Reply::ToolCall => Vec::new(),
        Reply::Text => ANSWER.to_vec(),
        Reply::Json => vec![STRUCTURED],
    }
}

/// One scripted reply in the stream format of `api`.
fn render(api: ModelApi, reply: Reply) -> String {
    let parts = parts(reply);
    match api {
        ModelApi::Responses => {
            let usage = json!({"input_tokens": 10, "output_tokens": 3, "total_tokens": 13});
            let mut data: Vec<Value> = parts
                .iter()
                .map(|part| json!({"type": "response.output_text.delta", "delta": part}))
                .collect();
            let output = match reply {
                Reply::ToolCall => json!([{
                    "type": "function_call", "id": "fc_1", "call_id": "call_1",
                    "name": TOOL, "arguments": "{}", "status": "completed"
                }]),
                Reply::Text | Reply::Json => json!([]),
            };
            data.push(json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_1", "status": "completed", "output": output, "usage": usage
                }
            }));
            let mut body = sse("\n\n", &data);
            body.push_str("data: [DONE]\n\n");
            body
        }
        ModelApi::ChatCompletions => {
            let mut data: Vec<Value> = parts
                .iter()
                .map(|part| {
                    json!({"id": "c1", "choices": [{
                        "index": 0, "delta": {"content": part}, "finish_reason": null
                    }]})
                })
                .collect();
            let finish_reason = match reply {
                Reply::ToolCall => {
                    data.push(json!({"id": "c1", "choices": [{
                        "index": 0,
                        "delta": {"tool_calls": [{
                            "index": 0, "id": "call_1", "type": "function",
                            "function": {"name": TOOL, "arguments": "{}"}
                        }]},
                        "finish_reason": null
                    }]}));
                    "tool_calls"
                }
                Reply::Text | Reply::Json => "stop",
            };
            data.push(json!({
                "id": "c1",
                "choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}],
                "usage": {"prompt_tokens": 4, "completion_tokens": 1}
            }));
            let mut body = sse("\n\n", &data);
            body.push_str("data: [DONE]\n\n");
            body
        }
        ModelApi::Messages => {
            let mut data = vec![json!({
                "type": "message_start",
                "message": {"usage": {"input_tokens": 40, "output_tokens": 0}}
            })];
            let stop_reason = match reply {
                Reply::ToolCall => {
                    data.push(json!({
                        "type": "content_block_start",
                        "content_block": {"type": "tool_use", "id": "toolu_1", "name": TOOL}
                    }));
                    data.push(json!({
                        "type": "content_block_delta",
                        "delta": {"type": "input_json_delta", "partial_json": "{}"}
                    }));
                    "tool_use"
                }
                Reply::Text | Reply::Json => {
                    data.push(json!({
                        "type": "content_block_start",
                        "content_block": {"type": "text", "text": ""}
                    }));
                    for part in &parts {
                        data.push(json!({
                            "type": "content_block_delta",
                            "delta": {"type": "text_delta", "text": part}
                        }));
                    }
                    "end_turn"
                }
            };
            data.push(json!({"type": "content_block_stop"}));
            data.push(json!({
                "type": "message_delta",
                "usage": {"output_tokens": 3},
                "delta": {"stop_reason": stop_reason}
            }));
            data.push(json!({"type": "message_stop"}));
            sse("\n", &data)
        }
        ModelApi::GenerateContent => {
            let usage = json!({"promptTokenCount": 12, "candidatesTokenCount": 4});
            let chunk = |part: Value, last: bool| {
                let mut candidate = json!({"content": {"role": "model", "parts": [part]}});
                if last {
                    candidate["finishReason"] = json!("STOP");
                }
                json!({"candidates": [candidate], "usageMetadata": usage})
            };
            let data: Vec<Value> = match reply {
                Reply::ToolCall => vec![chunk(
                    json!({"functionCall": {"name": TOOL, "args": {}}}),
                    true,
                )],
                Reply::Text | Reply::Json => parts
                    .iter()
                    .enumerate()
                    .map(|(index, part)| chunk(json!({"text": part}), index + 1 == parts.len()))
                    .collect(),
            };
            sse("\n", &data)
        }
        ModelApi::Realtime => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

/// Offers [`TOOL`] and records each call of it.
#[derive(Default)]
struct RecordingTools {
    dispatched: Mutex<Vec<String>>,
}

#[async_trait]
impl AgentToolDispatcher for RecordingTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::new([Arc::new(ToolDef {
            audience: Default::default(),
            name: TOOL.into(),
            description: "Look something up".to_string(),
            input_schema: json!({"type": "object", "properties": {}}),
            provenance: None,
        })])
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatched.lock().unwrap().push(call.name.to_string());
        Ok(ToolDispatchOutcome::from(ToolResult::new(
            call.id.to_string(),
            "found".to_string(),
            false,
        )))
    }
}

struct NoTools;

#[async_trait]
impl AgentToolDispatcher for NoTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::from([])
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::not_found(call.name))
    }
}

// ---------------------------------------------------------------------------
// A seated Copilot account (hand-written list, loopback endpoint)
// ---------------------------------------------------------------------------

/// Signs like the Copilot authorizer and names the persistence the runtime
/// keys the account by.
struct SeatedAuthorizer {
    persistence_id: meerkat_core::auth::ProviderAuthPersistenceId,
}

#[async_trait]
impl meerkat_core::HttpAuthorizer for SeatedAuthorizer {
    async fn authorize(
        &self,
        request: &mut meerkat_core::HttpAuthorizationRequest<'_>,
    ) -> Result<(), meerkat_core::AuthError> {
        request.headers.push((
            "Authorization".to_string(),
            format!("Bearer {}-{}", "stub", "token"),
        ));
        Ok(())
    }

    fn label(&self) -> &str {
        meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL
    }

    fn persistence_authority_id(&self) -> Option<meerkat_core::auth::ProviderAuthPersistenceId> {
        Some(self.persistence_id)
    }
}

/// A Copilot runtime with one account whose model list the test writes. The
/// runtime resolves the list seated last; every seated state stays alive
/// with this value.
struct CopilotSeat {
    runtime: Arc<meerkat_copilot::CopilotRuntime>,
    persistence_id: meerkat_core::auth::ProviderAuthPersistenceId,
    account: meerkat_core::AuthCredentialIdentity,
    api_base: String,
    seated: Mutex<Vec<meerkat_copilot::CopilotSeatedAccount>>,
}

impl CopilotSeat {
    fn new(api_base: &str) -> Arc<Self> {
        let persistence_id = meerkat_core::auth::ProviderAuthPersistence::new(
            Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new()),
            Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
        )
        .authority_id();
        let account =
            meerkat_core::AuthCredentialIdentity::Account(meerkat_core::CredentialAccountRef {
                realm: meerkat_core::RealmId::global(),
                account: meerkat_core::CredentialAccountId::parse("github_copilot")
                    .expect("valid account"),
            });
        Arc::new(Self {
            runtime: Arc::new(meerkat_copilot::CopilotRuntime::new()),
            persistence_id,
            account,
            api_base: api_base.to_string(),
            seated: Mutex::new(Vec::new()),
        })
    }

    /// Give the account `entries` as its model list.
    fn seat(&self, entries: &[Value]) {
        let listed: meerkat_copilot::CopilotModelsEnvelope =
            serde_json::from_value(json!({"data": entries})).expect("the account's list");
        let seated = self
            .runtime
            .seat_account_for_tests(
                self.persistence_id,
                &self.account,
                &self.api_base,
                listed.data,
            )
            .expect("the account is seated");
        self.seated.lock().unwrap().push(seated);
    }

    /// The session's text client for `model` of `provider` on this account,
    /// built the way an agent build composes it.
    fn text_client(&self, provider: Provider, model: &str, config: &Config) -> Arc<dyn LlmClient> {
        use meerkat_llm_core::provider_runtime::binding::{
            DynamicLease, NormalizedBackendKind, ResolvedConnection, ResolvedTextTarget,
        };
        use meerkat_llm_core::provider_runtime::runtime::ProviderRuntime;

        let (binding, backend) = match provider {
            Provider::OpenAI => (
                "copilot_openai",
                NormalizedBackendKind::OpenAi(OpenAiBackendKind::Copilot),
            ),
            Provider::Anthropic => (
                "copilot_anthropic",
                NormalizedBackendKind::Anthropic(AnthropicBackendKind::Copilot),
            ),
            Provider::Gemini => (
                "copilot_gemini",
                NormalizedBackendKind::Google(GoogleBackendKind::Copilot),
            ),
            other => panic!("no Copilot backend for {other:?}"),
        };
        let identity = meerkat_core::SessionLlmIdentity {
            model: model.to_string(),
            provider,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: Some(meerkat_core::AuthBindingRef {
                realm: meerkat_core::RealmId::global(),
                binding: meerkat_core::BindingId::parse(binding).expect("valid binding"),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            }),
        };
        let profile = meerkat_core::ModelRegistry::from_config(config, meerkat_models::canonical())
            .expect("registry")
            .profile_witness_for_provider(provider, model)
            .expect("the registry defines the model");
        let connection = ResolvedConnection {
            provider,
            backend,
            backend_profile: Arc::new(meerkat_core::BackendProfile {
                id: binding.to_string(),
                provider,
                backend_kind: "copilot".to_string(),
                base_url: None,
                options: Value::Null,
                server: None,
            }),
            credential_identity: self.account.clone(),
            auth_lease: Arc::new(DynamicLease::from_authorizer(
                Arc::new(SeatedAuthorizer {
                    persistence_id: self.persistence_id,
                }),
                meerkat_core::AuthMetadata::default(),
                meerkat_copilot::GITHUB_COPILOT_AUTHORIZER_LABEL,
            )),
        };
        let target = ResolvedTextTarget::new(identity, profile, connection)
            .expect("the target names one provider");
        let runtime = Arc::clone(&self.runtime);
        match provider {
            Provider::OpenAI => meerkat_openai::OpenAiProviderRuntime::with_copilot(runtime)
                .build_text_client(target),
            Provider::Anthropic => {
                meerkat_anthropic::AnthropicProviderRuntime::with_copilot(runtime)
                    .build_text_client(target)
            }
            _ => meerkat_gemini::GoogleProviderRuntime::with_copilot(
                runtime,
                Arc::new(meerkat_openai::OpenAiCopilotChatCompletionsClientFactory),
            )
            .build_text_client(target),
        }
        .unwrap_or_else(|error| panic!("the session's text client builds: {error}"))
    }
}

// ---------------------------------------------------------------------------
// The parameter table
// ---------------------------------------------------------------------------

/// One route a session can be served on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Param {
    OpenAiDirect,
    ClaudeDirect,
    GeminiDirect,
    SelfHostedChat,
    SelfHostedResponses,
    /// Copilot, OpenAI family, Responses: an id the catalog also has.
    CopilotResponses,
    /// Copilot, OpenAI family, Responses: an id the catalog does not have.
    CopilotResponsesUncatalogued,
    /// Copilot, OpenAI family, Chat Completions: an id of the account's own.
    CopilotChat,
    /// Copilot, Claude, Messages: the catalog id, listed with a dot.
    CopilotClaude,
    /// Copilot, Gemini, Chat Completions.
    CopilotGemini,
}

const PARAMS: [Param; 10] = [
    Param::OpenAiDirect,
    Param::ClaudeDirect,
    Param::GeminiDirect,
    Param::SelfHostedChat,
    Param::SelfHostedResponses,
    Param::CopilotResponses,
    Param::CopilotResponsesUncatalogued,
    Param::CopilotChat,
    Param::CopilotClaude,
    Param::CopilotGemini,
];

const COPILOT_PARAMS: [Param; 5] = [
    Param::CopilotResponses,
    Param::CopilotResponsesUncatalogued,
    Param::CopilotChat,
    Param::CopilotClaude,
    Param::CopilotGemini,
];

/// What the source of the route's facts says about the fixture's model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The source states levels.
    Stated,
    /// No source states levels: a model without a catalog row on a direct
    /// route, no operator levels on a self-hosted route, an entry that
    /// states none (for a model the catalog has) on a Copilot route.
    Unknown,
    /// Copilot Messages only: the entry states levels and states that the
    /// model does not take adaptive thinking.
    NoAdaptiveThinking,
    /// Gemini direct only: a catalog row that records no levels.
    RowWithoutLevels,
}

const LADDER: [EffortLevel; 7] = [
    EffortLevel::None,
    EffortLevel::Minimal,
    EffortLevel::Low,
    EffortLevel::Medium,
    EffortLevel::High,
    EffortLevel::Xhigh,
    EffortLevel::Max,
];

/// A model id no catalog row and no account entry is written for.
const UNCATALOGUED: &str = "fixture-reasoner-1";
const SELF_HOSTED_MODEL: &str = "remote-model";
const OPERATOR_LEVELS: [EffortLevel; 2] = [EffortLevel::Low, EffortLevel::High];
/// What a Copilot entry of these fixtures states.
const ENTRY_LEVELS: [EffortLevel; 2] = [EffortLevel::Low, EffortLevel::Medium];

fn wire(levels: &[EffortLevel]) -> Vec<&'static str> {
    levels.iter().map(|level| level.as_wire_str()).collect()
}

/// What the catalog row of `model` states on the provider's direct route.
fn catalog_facts(provider: Provider, model: &str) -> ReasoningLevelFacts {
    meerkat_core::supported_reasoning_levels(
        provider,
        meerkat_core::direct_route_observation(provider).as_ref(),
        meerkat_models::canonical().capabilities_for(provider, model),
    )
}

/// The catalog models of `provider`, its default first.
fn catalog_models(provider: Provider) -> impl Iterator<Item = &'static str> {
    meerkat_models::default_model(provider)
        .into_iter()
        .chain(meerkat_models::allowed_models(provider))
}

/// A catalog model of `provider` whose row states some levels and not every
/// level, with those levels as the direct route can express them. `also`
/// narrows the choice.
fn catalog_model(provider: Provider, also: impl Fn(&str) -> bool) -> (String, Vec<EffortLevel>) {
    catalog_models(provider)
        .filter(|model| also(model))
        .find_map(|model| match catalog_facts(provider, model) {
            ReasoningLevelFacts::Stated { levels, .. }
                if levels.len() >= 2 && levels.len() < LADDER.len() =>
            {
                Some((model.to_string(), levels))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("the catalog has a {provider:?} model that states levels"))
}

/// A catalog id that ends in two short numbers, written with a dot between
/// them, the way an account can list it.
fn dotted(model: &str) -> Option<String> {
    let short_number = |part: &str| {
        !part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit())
    };
    let (head, minor) = model.rsplit_once('-')?;
    let (_, major) = head.rsplit_once('-')?;
    (short_number(major) && short_number(minor)).then(|| format!("{head}.{minor}"))
}

/// Whether the catalog row of the Anthropic `model` accepts the
/// `between_tools` thinking type beside `adaptive`.
fn between_tools_row(model: &str) -> bool {
    use meerkat_core::model_profile::capabilities::ThinkingSupport;
    meerkat_models::canonical()
        .capabilities_for(Provider::Anthropic, model)
        .is_some_and(|row| row.thinking == ThinkingSupport::AnthropicAdaptiveOrBetweenTools)
}

fn custom_model(config: &mut Config, id: &str, provider: Provider) {
    config.models.custom.insert(
        id.to_string(),
        meerkat_core::config::CustomModelConfig {
            provider,
            display_name: None,
            context_window: Some(200_000),
            max_input_tokens: None,
            max_output_tokens: Some(8_192),
            vision: None,
            web_search: None,
            call_timeout_secs: None,
        },
    );
}

fn stub_key() -> String {
    format!("{}-{}", "stub", "key")
}

/// One parameter of the table, staged: the session's model, the real client
/// of the route against the stub, and what the route's facts state.
struct Fixture {
    param: Param,
    provider: Provider,
    /// The model the session names.
    model: String,
    /// The model the provider request names.
    wire_model: String,
    route: ReasoningRoute,
    facts: ReasoningFactsSource,
    /// The levels the route accepts for the model, as it can express them.
    supported: Vec<EffortLevel>,
    /// The levels the catalog row states on the direct route, for a model
    /// the catalog has.
    catalog: Option<Vec<EffortLevel>>,
    client: Arc<dyn LlmClient>,
    config: Config,
    copilot: Option<Arc<CopilotSeat>>,
    /// The Copilot entry as seated.
    entry: Option<Value>,
}

impl Param {
    fn route(self) -> ReasoningRoute {
        let (backend, api) = match self {
            Self::OpenAiDirect => (
                ReasoningBackend::OpenAi(OpenAiBackendKind::OpenAiApi),
                ModelApi::Responses,
            ),
            Self::ClaudeDirect => (
                ReasoningBackend::Anthropic(AnthropicBackendKind::AnthropicApi),
                ModelApi::Messages,
            ),
            Self::GeminiDirect => (
                ReasoningBackend::Google(GoogleBackendKind::GoogleGenAi),
                ModelApi::GenerateContent,
            ),
            Self::SelfHostedChat => (
                ReasoningBackend::SelfHosted(SelfHostedBackendKind::SelfHosted),
                ModelApi::ChatCompletions,
            ),
            Self::SelfHostedResponses => (
                ReasoningBackend::SelfHosted(SelfHostedBackendKind::SelfHosted),
                ModelApi::Responses,
            ),
            Self::CopilotResponses | Self::CopilotResponsesUncatalogued => (
                ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
                ModelApi::Responses,
            ),
            Self::CopilotChat => (
                ReasoningBackend::OpenAi(OpenAiBackendKind::Copilot),
                ModelApi::ChatCompletions,
            ),
            Self::CopilotClaude => (
                ReasoningBackend::Anthropic(AnthropicBackendKind::Copilot),
                ModelApi::Messages,
            ),
            Self::CopilotGemini => (
                ReasoningBackend::Google(GoogleBackendKind::Copilot),
                ModelApi::ChatCompletions,
            ),
        };
        ReasoningRoute::new(backend, api)
    }

    fn is_copilot(self) -> bool {
        COPILOT_PARAMS.contains(&self)
    }

    /// The route's cell, under the name the row manifest of the reasoning
    /// effort execution receipt gives it.
    fn receipt_cell(self) -> &'static str {
        match self {
            Self::OpenAiDirect => "openai_direct",
            Self::ClaudeDirect => "claude_direct",
            Self::GeminiDirect => "gemini_direct",
            Self::SelfHostedChat => "self_hosted_chat",
            Self::SelfHostedResponses => "self_hosted_responses",
            Self::CopilotResponses => "copilot_responses",
            Self::CopilotResponsesUncatalogued => "copilot_responses_uncatalogued",
            Self::CopilotChat => "copilot_chat",
            Self::CopilotClaude => "copilot_claude",
            Self::CopilotGemini => "copilot_gemini",
        }
    }

    /// Says which model and level the row `test` uses on this route, one
    /// line on stdout. The rows pick both from the catalog when they run, so
    /// the generator of the execution receipt reads them from this line. It
    /// asserts nothing.
    fn report_cell(self, test: &str, model: &str, level: EffortLevel) {
        println!(
            "reasoning-effort-receipt-cell {}",
            json!({
                "test": test,
                "cell": self.receipt_cell(),
                "model": model,
                "level": level.as_wire_str(),
                "route": self.route().to_string(),
            })
        );
    }

    /// As `report_cell`, for a second thing the row `test` asserts on this
    /// route, which the row manifest lists as a row of its own under the
    /// word `case`: the line names the case too. It asserts nothing.
    fn report_case(self, test: &str, case: &str, model: &str, level: EffortLevel) {
        println!(
            "reasoning-effort-receipt-cell {}",
            json!({
                "test": test,
                "case": case,
                "cell": self.receipt_cell(),
                "model": model,
                "level": level.as_wire_str(),
                "route": self.route().to_string(),
            })
        );
    }

    /// The wire paths the route writes a level to.
    fn fields(self) -> Vec<String> {
        let fields: &[&str] = match self {
            Self::OpenAiDirect
            | Self::SelfHostedResponses
            | Self::CopilotResponses
            | Self::CopilotResponsesUncatalogued => &["reasoning.effort"],
            Self::SelfHostedChat | Self::CopilotChat | Self::CopilotGemini => {
                &["reasoning_effort", "reasoning.effort"]
            }
            Self::ClaudeDirect => &["output_config.effort"],
            Self::CopilotClaude => &["thinking.type", "output_config.effort"],
            Self::GeminiDirect => &["generationConfig.thinkingConfig.thinkingLevel"],
        };
        fields.iter().map(|field| (*field).to_string()).collect()
    }

    /// The route's own effort field, as a request body carries `level`.
    fn assert_golden(self, body: &Value, level: EffortLevel) {
        let wire = level.as_wire_str();
        let context = format!("{self:?}: {body}");
        match self {
            Self::OpenAiDirect | Self::SelfHostedResponses | Self::CopilotResponses => {
                assert_eq!(body["reasoning"]["effort"], wire, "{context}");
            }
            Self::CopilotResponsesUncatalogued => {
                assert_eq!(body["reasoning"], json!({"effort": wire}), "{context}");
                assert!(body.get("include").is_none(), "{context}");
            }
            Self::SelfHostedChat | Self::CopilotChat | Self::CopilotGemini => {
                assert_eq!(body["reasoning_effort"], wire, "{context}");
                assert_eq!(body["reasoning"]["effort"], wire, "{context}");
            }
            Self::ClaudeDirect => {
                assert_eq!(body["output_config"]["effort"], wire, "{context}");
            }
            Self::CopilotClaude => {
                assert_eq!(body["thinking"], json!({"type": "adaptive"}), "{context}");
                assert_eq!(body["output_config"]["effort"], wire, "{context}");
            }
            Self::GeminiDirect => {
                assert_eq!(
                    body["generationConfig"]["thinkingConfig"]["thinkingLevel"], wire,
                    "{context}"
                );
            }
        }
    }

    /// Stage this parameter against the stub at `base`. `None` when the
    /// stage does not exist for the parameter.
    fn fixture(self, stage: Stage, base: &str) -> Option<Fixture> {
        let route = self.route();
        let mut config = Config::default();
        let known = stage == Stage::Stated;
        let direct = |provider: Provider,
                      config: &mut Config|
         -> Option<(String, Vec<EffortLevel>, Option<Vec<EffortLevel>>)> {
            match stage {
                Stage::Stated => {
                    let (model, levels) = catalog_model(provider, |_| true);
                    Some((model, levels.clone(), Some(levels)))
                }
                Stage::Unknown => {
                    custom_model(config, UNCATALOGUED, provider);
                    Some((UNCATALOGUED.to_string(), Vec::new(), None))
                }
                Stage::RowWithoutLevels => catalog_models(provider)
                    .find(|model| {
                        matches!(catalog_facts(provider, model), ReasoningLevelFacts::Unknown)
                    })
                    .map(|model| (model.to_string(), Vec::new(), None)),
                Stage::NoAdaptiveThinking => None,
            }
        };
        match self {
            Self::OpenAiDirect => {
                if stage == Stage::RowWithoutLevels {
                    return None;
                }
                let (model, supported, catalog) = direct(Provider::OpenAI, &mut config)?;
                Some(Fixture {
                    param: self,
                    provider: Provider::OpenAI,
                    wire_model: model.clone(),
                    model,
                    route,
                    facts: ReasoningFactsSource::Catalog,
                    supported,
                    catalog,
                    client: Arc::new(meerkat::OpenAiClient::new_with_base_url(
                        stub_key(),
                        base.to_string(),
                    )),
                    config,
                    copilot: None,
                    entry: None,
                })
            }
            Self::ClaudeDirect => {
                if stage == Stage::RowWithoutLevels {
                    return None;
                }
                let (model, supported, catalog) = direct(Provider::Anthropic, &mut config)?;
                Some(Fixture {
                    param: self,
                    provider: Provider::Anthropic,
                    wire_model: model.clone(),
                    model,
                    route,
                    facts: ReasoningFactsSource::Catalog,
                    supported,
                    catalog,
                    client: Arc::new(
                        meerkat::AnthropicClient::new(stub_key())
                            .expect("a client")
                            .with_base_url(base.to_string()),
                    ),
                    config,
                    copilot: None,
                    entry: None,
                })
            }
            Self::GeminiDirect => {
                let (model, supported, catalog) = direct(Provider::Gemini, &mut config)?;
                Some(Fixture {
                    param: self,
                    provider: Provider::Gemini,
                    wire_model: model.clone(),
                    model,
                    route,
                    facts: ReasoningFactsSource::Catalog,
                    supported,
                    catalog,
                    client: Arc::new(meerkat::GeminiClient::new_with_base_url(
                        stub_key(),
                        base.to_string(),
                    )),
                    config,
                    copilot: None,
                    entry: None,
                })
            }
            Self::SelfHostedChat | Self::SelfHostedResponses => {
                use meerkat_openai::client_compatible::OpenAiCompatibleMode;
                if !matches!(stage, Stage::Stated | Stage::Unknown) {
                    return None;
                }
                let mode = if self == Self::SelfHostedChat {
                    OpenAiCompatibleMode::ChatCompletions
                } else {
                    OpenAiCompatibleMode::Responses
                };
                let client = meerkat_openai::OpenAiCompatibleClient::new_with_options(
                    mode,
                    SELF_HOSTED_MODEL.to_string(),
                    format!("{base}/v1"),
                    None,
                    meerkat_openai::OpenAiCompatibleClientOptions {
                        supports_temperature: true,
                        supports_thinking: true,
                        supports_reasoning: true,
                        supports_image_tool_results: false,
                    },
                )
                .with_self_hosted_backend(SelfHostedBackendKind::SelfHosted)
                .with_operator_reasoning_effort_levels(known.then(|| OPERATOR_LEVELS.to_vec()));
                // The operator's configuration of the same server and model.
                config.self_hosted.servers.insert(
                    "local".to_string(),
                    meerkat_core::config::SelfHostedServerConfig {
                        base_url: format!("{base}/v1"),
                        api_style: if self == Self::SelfHostedChat {
                            meerkat_core::config::SelfHostedApiStyle::ChatCompletions
                        } else {
                            meerkat_core::config::SelfHostedApiStyle::Responses
                        },
                        ..Default::default()
                    },
                );
                config.self_hosted.models.insert(
                    SELF_HOSTED_MODEL.to_string(),
                    meerkat_core::config::SelfHostedModelConfig {
                        server: "local".to_string(),
                        remote_model: SELF_HOSTED_MODEL.to_string(),
                        display_name: "Remote model".to_string(),
                        supports_temperature: true,
                        supports_thinking: true,
                        supports_reasoning: true,
                        reasoning_effort_levels: known.then(|| OPERATOR_LEVELS.to_vec()),
                        ..Default::default()
                    },
                );
                Some(Fixture {
                    param: self,
                    provider: Provider::SelfHosted,
                    model: SELF_HOSTED_MODEL.to_string(),
                    wire_model: SELF_HOSTED_MODEL.to_string(),
                    route,
                    facts: ReasoningFactsSource::Operator,
                    supported: if known {
                        OPERATOR_LEVELS.to_vec()
                    } else {
                        Vec::new()
                    },
                    catalog: None,
                    client: Arc::new(client),
                    config,
                    copilot: None,
                    entry: None,
                })
            }
            Self::CopilotResponses
            | Self::CopilotResponsesUncatalogued
            | Self::CopilotChat
            | Self::CopilotClaude
            | Self::CopilotGemini => {
                let provider = match self {
                    Self::CopilotClaude => Provider::Anthropic,
                    Self::CopilotGemini => Provider::Gemini,
                    _ => Provider::OpenAI,
                };
                match (stage, self) {
                    (Stage::Stated | Stage::Unknown, _)
                    | (Stage::NoAdaptiveThinking, Self::CopilotClaude) => {}
                    _ => return None,
                }
                // The session's model and the id the account lists it under.
                // An unknown-support stage always names a model the catalog
                // has: its row must not stand in for the entry's silence.
                let synthetic =
                    known && matches!(self, Self::CopilotResponsesUncatalogued | Self::CopilotChat);
                let (model, listed_id, catalog) = if synthetic {
                    custom_model(&mut config, UNCATALOGUED, provider);
                    (UNCATALOGUED.to_string(), UNCATALOGUED.to_string(), None)
                } else if provider == Provider::Anthropic {
                    // Prefer a model whose row accepts a second thinking
                    // type, so a session can set one.
                    let (model, levels) = catalog_models(provider)
                        .find(|model| dotted(model).is_some() && between_tools_row(model))
                        .map_or_else(
                            || catalog_model(provider, |model| dotted(model).is_some()),
                            |preferred| catalog_model(provider, |model| model == preferred),
                        );
                    let listed_id = dotted(&model).expect("a dotted spelling");
                    (model, listed_id, Some(levels))
                } else {
                    let (model, levels) = catalog_model(provider, |_| true);
                    (model.clone(), model, Some(levels))
                };
                if provider == Provider::Gemini {
                    // This build hands the factory a finished client, so
                    // the factory does not know the backend and would add
                    // the direct API's native search default, which the
                    // Chat Completions route refuses.
                    config.provider_tools.gemini.google_search = false;
                }
                let endpoint = match route.api {
                    ModelApi::Responses => "/responses",
                    ModelApi::Messages => "/v1/messages",
                    _ => "/chat/completions",
                };
                // The Gemini entry also states `minimal`, which the Chat
                // Completions effort field cannot express.
                let stated: Vec<&str> = if self == Self::CopilotGemini {
                    std::iter::once("minimal")
                        .chain(wire(&ENTRY_LEVELS))
                        .collect()
                } else {
                    wire(&ENTRY_LEVELS)
                };
                let mut supports = serde_json::Map::new();
                if stage != Stage::Unknown {
                    supports.insert("reasoning_effort".to_string(), json!(stated));
                }
                if self == Self::CopilotClaude {
                    supports.insert(
                        "adaptive_thinking".to_string(),
                        json!(stage != Stage::NoAdaptiveThinking),
                    );
                }
                let entry = json!({
                    "id": listed_id,
                    "supported_endpoints": [endpoint],
                    "capabilities": {"supports": supports}
                });
                let seat = CopilotSeat::new(base);
                seat.seat(std::slice::from_ref(&entry));
                let client = seat.text_client(provider, &model, &config);
                Some(Fixture {
                    param: self,
                    provider,
                    model,
                    wire_model: listed_id,
                    route,
                    facts: ReasoningFactsSource::Account,
                    supported: if known {
                        ENTRY_LEVELS.to_vec()
                    } else {
                        Vec::new()
                    },
                    catalog,
                    client,
                    config,
                    copilot: Some(seat),
                    entry: Some(entry),
                })
            }
        }
    }
}

impl Fixture {
    /// A level the route accepts for the model. Not `medium` where the set
    /// has another active level: `medium` is what some clients send by
    /// themselves, and the rows must tell the session's level from that.
    fn level(&self) -> EffortLevel {
        [EffortLevel::High, EffortLevel::Low]
            .into_iter()
            .find(|level| self.supported.contains(level))
            .or_else(|| {
                self.supported
                    .iter()
                    .copied()
                    .find(|level| *level >= EffortLevel::Low)
            })
            .or_else(|| self.supported.first().copied())
            .expect("the fixture states levels")
    }

    /// A level outside the fixture's set: the lowest active one where there
    /// is one.
    fn unsupported_level(&self) -> EffortLevel {
        let outside = |level: &EffortLevel| !self.supported.contains(level);
        LADDER
            .into_iter()
            .find(|level| *level >= EffortLevel::Low && outside(level))
            .or_else(|| LADDER.into_iter().find(outside))
            .expect("a level outside the set")
    }

    /// What a request sent with `level` reports.
    fn resolution(&self, level: EffortLevel) -> ReasoningEffortResolution {
        // Read from the wire form: the type is built only by the resolver.
        serde_json::from_value(json!({
            "requested": level,
            "level": level,
            "provider": self.provider,
            "model": self.model,
            "route": self.route,
            "fields": self.param.fields(),
            "facts": self.facts,
            "decided_by": ReasoningEffortDecidedBy::Request,
        }))
        .expect("a resolution reads from its wire form")
    }

    /// Every recorded request went to the route's API, named the route's
    /// wire model and carried `level` in the route's field.
    fn assert_requests(&self, recorded: &[Recorded], level: EffortLevel) {
        for request in recorded {
            assert_eq!(
                api_of_path(&request.path),
                Some(self.route.api),
                "{:?}: {}",
                self.param,
                request.path
            );
            if self.route.api == ModelApi::GenerateContent {
                assert!(
                    request.path.contains(&self.wire_model),
                    "{:?}: {}",
                    self.param,
                    request.path
                );
            } else {
                assert_eq!(request.body["model"], self.wire_model, "{:?}", self.param);
            }
            self.param.assert_golden(&request.body, level);
        }
    }
}

// ---------------------------------------------------------------------------
// Building and running
// ---------------------------------------------------------------------------

fn level_params(level: EffortLevel) -> ProviderParamsOverride {
    ProviderParamsOverride {
        reasoning_effort: Some(level),
        ..Default::default()
    }
}

fn answer_schema() -> OutputSchema {
    OutputSchema::new(json!({
        "type": "object",
        "properties": {"answer": {"type": "string"}},
        "required": ["answer"],
        "additionalProperties": false
    }))
    .expect("a schema")
}

#[derive(Default)]
struct Build {
    params: Option<ProviderParamsOverride>,
    tools: Option<Arc<dyn AgentToolDispatcher>>,
    schema: Option<OutputSchema>,
    resume: Option<Session>,
    /// Stands between the adapter and the fixture's client.
    client: Option<Arc<dyn LlmClient>>,
    /// Receives the adapter's live stream events (text deltas).
    live: Option<tokio::sync::mpsc::Sender<AgentEvent>>,
}

impl Build {
    fn level(level: EffortLevel) -> Self {
        Self {
            params: Some(level_params(level)),
            ..Self::default()
        }
    }
}

async fn build(fixture: &Fixture, build: Build) -> Result<DynAgent, BuildAgentError> {
    let factory = AgentFactory::new(".rkat/sessions");
    let client = build.client.unwrap_or_else(|| Arc::clone(&fixture.client));
    let llm = Arc::new(
        factory
            .build_llm_adapter_with_events(client, fixture.model.clone(), build.live)
            .await,
    );
    let store = Arc::new(
        factory
            .build_store_adapter(Arc::new(TestSessionStore::new()))
            .await,
    );
    let tools = build.tools.unwrap_or_else(|| Arc::new(NoTools));
    let mut builder = AgentBuilder::new()
        .with_config(fixture.config.clone())
        .model(fixture.model.clone())
        .max_tokens_per_turn(256)
        .retry_policy(RetryPolicy {
            max_retries: 2,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            ..RetryPolicy::default()
        });
    if let Some(params) = build.params {
        builder = builder.provider_params(params);
    }
    if let Some(schema) = build.schema {
        builder = builder.output_schema(schema);
    }
    if let Some(session) = build.resume {
        builder = builder.resume_session(session);
    }
    builder.build(llm, tools, store).await
}

async fn run(
    agent: &mut DynAgent,
    prompt: &str,
) -> (Result<meerkat::RunResult, AgentError>, Vec<AgentEvent>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let result = agent.run_with_events(prompt.to_string().into(), tx).await;
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    (result, events)
}

/// The per-request reports of a run, in order.
fn request_reports(events: &[AgentEvent]) -> Vec<ReasoningEffortResolution> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::RequestReasoningEffortResolved { resolution, .. } => {
                Some(resolution.clone())
            }
            _ => None,
        })
        .collect()
}

/// What `run_started` reported, once per `run_started` event.
fn run_started_reports(events: &[AgentEvent]) -> Vec<Option<ReasoningEffortResolution>> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::RunStarted {
                reasoning_effort, ..
            } => Some(reasoning_effort.clone()),
            _ => None,
        })
        .collect()
}

fn event_types(events: &[AgentEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            serde_json::to_value(event).expect("an event serializes")["type"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

fn stored_identity(agent: &DynAgent) -> Value {
    serde_json::to_value(agent.session().session_metadata()).expect("metadata serializes")
}

/// The refusal `fixture`'s route gives for `level`, read from its wire form
/// (the type is built only by the resolver). It names no conflict.
fn expected_refusal(
    fixture: &Fixture,
    level: EffortLevel,
    reason: ReasoningEffortRefusalReason,
    supported: Option<Vec<EffortLevel>>,
    facts: Option<ReasoningFactsSource>,
) -> ReasoningEffortRefusal {
    serde_json::from_value(json!({
        "requested": level,
        "provider": fixture.provider,
        "model": fixture.model,
        "route": fixture.route,
        "reason": reason,
        "supported": supported,
        "facts": facts,
    }))
    .expect("a refusal reads from its wire form")
}

/// A run that must fail with the typed refusal: nothing is reported as
/// sent, no model fallback is tried, the failure names the refusal, and the
/// session's stored identity is as it was.
async fn refused_run(agent: &mut DynAgent, context: &str) -> ReasoningEffortRefusal {
    let before = stored_identity(agent);
    let (result, events) = run(agent, "Look it up.").await;
    let refusal = match result {
        Err(AgentError::ReasoningEffortRefused(refusal)) => *refusal,
        other => panic!("{context}: expected the typed refusal, got {other:?}"),
    };
    assert_eq!(
        stored_identity(agent),
        before,
        "{context}: the stored identity is unchanged"
    );
    assert!(
        request_reports(&events).is_empty(),
        "{context}: no request is reported as sent"
    );
    let types = event_types(&events);
    assert!(
        !types.iter().any(|name| name.starts_with("model_fallback")),
        "{context}: no model fallback: {types:?}"
    );
    for event in &events {
        if let AgentEvent::RunFailed { error_report, .. } = event {
            assert_eq!(
                error_report.reason,
                Some(AgentErrorReason::ReasoningEffortRefused {
                    refusal: Box::new(refusal.clone()),
                }),
                "{context}"
            );
        }
    }
    refusal
}

/// Build and run a session that must be refused, at the build or by the
/// run, and return the typed refusal.
async fn refused(fixture: &Fixture, params: ProviderParamsOverride) -> ReasoningEffortRefusal {
    let context = format!("{:?}", fixture.param);
    let built = build(
        fixture,
        Build {
            params: Some(params),
            ..Build::default()
        },
    )
    .await;
    match built {
        Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
        Err(other) => panic!("{context}: expected the typed refusal, got {other}"),
        Ok(mut agent) => refused_run(&mut agent, &context).await,
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// A level the route's facts admit completes a run that calls a tool,
/// streams text and extracts structured output: every request carries the
/// level in the route's own field, and the run reports it at its start, per
/// request and in its result. A session that sets no level reports nothing.
#[tokio::test]
async fn supported_level_completes_with_tools_schema_and_streaming() {
    for param in PARAMS {
        let stub = Stub::spawn(&[Reply::ToolCall, Reply::Text, Reply::Json]).await;
        let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");
        let level = fixture.level();
        param.report_cell(
            "supported_level_completes_with_tools_schema_and_streaming",
            &fixture.model,
            level,
        );
        let expected = fixture.resolution(level);
        let tools = Arc::new(RecordingTools::default());
        let (live_tx, mut live_rx) = tokio::sync::mpsc::channel(4096);
        let mut agent = build(
            &fixture,
            Build {
                tools: Some(tools.clone()),
                schema: Some(answer_schema()),
                live: Some(live_tx),
                ..Build::level(level)
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{param:?}: the agent builds: {error}"));

        let (result, events) = run(&mut agent, "Look it up.").await;
        let result = result.unwrap_or_else(|error| panic!("{param:?}: the run completes: {error}"));
        let recorded = stub.recorded();

        // A tool call turn, the answer turn, the structured-output request.
        assert_eq!(recorded.len(), 3, "{param:?}: {recorded:?}");
        fixture.assert_requests(&recorded, level);
        assert_eq!(
            *tools.dispatched.lock().unwrap(),
            [TOOL.to_string()],
            "{param:?}: the tool ran"
        );
        assert_eq!(
            result.structured_output,
            Some(json!({"answer": "done"})),
            "{param:?}"
        );
        let mut streamed = String::new();
        while let Ok(event) = live_rx.try_recv() {
            if let AgentEvent::TextDelta { delta, .. } = event {
                streamed.push_str(&delta);
            }
        }
        assert!(
            streamed.contains(&ANSWER.concat()),
            "{param:?}: the answer streamed: {streamed:?}"
        );

        let report = result
            .reasoning_effort
            .unwrap_or_else(|| panic!("{param:?}: the result reports the level"));
        assert_eq!(report.requested, level, "{param:?}");
        assert_eq!(report.sent.len(), 1, "{param:?}: {report:?}");
        let sent = &report.sent[0];
        assert_eq!(
            (
                sent.level,
                sent.provider,
                sent.model.as_str(),
                &sent.route,
                &sent.fields,
                sent.facts,
                sent.decided_by,
            ),
            (
                level,
                fixture.provider,
                fixture.model.as_str(),
                &fixture.route,
                &fixture.param.fields(),
                fixture.facts,
                ReasoningEffortDecidedBy::Request,
            ),
            "{param:?}"
        );
        assert_eq!(sent.requests as usize, recorded.len(), "{param:?}");
        assert_eq!(
            request_reports(&events),
            vec![expected.clone(); recorded.len()],
            "{param:?}: one report per request"
        );
        assert_eq!(
            run_started_reports(&events),
            [Some(expected)],
            "{param:?}: the run start reports the same resolution"
        );

        // The same session without the level: one request, nothing reported.
        let control = Stub::spawn(&[Reply::Text]).await;
        let fixture = param.fixture(Stage::Stated, &control.base).expect("staged");
        let mut agent = build(&fixture, Build::default())
            .await
            .unwrap_or_else(|error| panic!("{param:?}: the control builds: {error}"));
        let (result, events) = run(&mut agent, "Hello.").await;
        let result = result.unwrap_or_else(|error| panic!("{param:?}: the control runs: {error}"));
        assert_eq!(control.recorded().len(), 1, "{param:?}");
        // Without a level no route's effort field is written. The
        // Responses clients of a model that takes reasoning send an effort
        // of their own; that default is theirs and is left alone here.
        let body = &control.recorded()[0].body;
        if !matches!(
            param,
            Param::OpenAiDirect | Param::SelfHostedResponses | Param::CopilotResponses
        ) {
            for field in [
                &body["reasoning"],
                &body["reasoning_effort"],
                &body["output_config"],
                &body["generationConfig"]["thinkingConfig"],
            ] {
                assert!(field.is_null(), "{param:?}: {body}");
            }
        }
        if param == Param::CopilotClaude {
            assert!(body["thinking"].is_null(), "{param:?}: {body}");
        }
        assert_eq!(result.reasoning_effort, None, "{param:?}");
        assert!(request_reports(&events).is_empty(), "{param:?}");
        assert_eq!(run_started_reports(&events), [None], "{param:?}");
    }
}

/// A level the route's facts do not admit is refused with the typed refusal,
/// which lists the levels the route accepts and their source, before any
/// request is sent.
#[tokio::test]
async fn unsupported_level_is_refused_before_any_provider_request() {
    for param in PARAMS {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");

        let mut levels = vec![fixture.unsupported_level()];
        // Claude takes no `none`.
        if fixture.provider == Provider::Anthropic {
            levels.push(EffortLevel::None);
        }
        // The Chat Completions effort field has no `minimal`, though the
        // Gemini entry states it.
        if param == Param::CopilotGemini {
            levels.push(EffortLevel::Minimal);
        }
        // On Copilot a level the catalog row lists and the entry does not:
        // the row is not a source there.
        if param.is_copilot()
            && let Some(row) = fixture.catalog.as_ref()
        {
            let level = row
                .iter()
                .find(|level| !fixture.supported.contains(level))
                .unwrap_or_else(|| panic!("{param:?}: the row lists more than the entry"));
            levels.push(*level);
        }
        levels.sort();
        levels.dedup();

        for level in levels {
            // One line for each level the row refuses on this route.
            param.report_cell(
                "unsupported_level_is_refused_before_any_provider_request",
                &fixture.model,
                level,
            );
            let refusal = refused(&fixture, level_params(level)).await;
            assert_eq!(
                refusal,
                expected_refusal(
                    &fixture,
                    level,
                    ReasoningEffortRefusalReason::UnsupportedLevel,
                    Some(fixture.supported.clone()),
                    Some(fixture.facts),
                ),
                "{param:?} at {level:?}"
            );
        }

        // Copilot Messages takes a level only with adaptive thinking: any
        // other thinking type the session sets conflicts, at a level and
        // on a model that accept that type on the direct API.
        if param == Param::CopilotClaude {
            assert!(
                between_tools_row(&fixture.model),
                "the catalog has a model that accepts a second thinking type"
            );
            let level = fixture.level();
            assert!(level <= EffortLevel::High);
            // The one line of this case: its own row of the receipt.
            param.report_case(
                "unsupported_level_is_refused_before_any_provider_request",
                "second_thinking_type",
                &fixture.model,
                level,
            );
            let refusal = refused(
                &fixture,
                ProviderParamsOverride {
                    provider_tag: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                        thinking: Some(AnthropicThinkingConfig::BetweenTools),
                        ..Default::default()
                    })),
                    ..level_params(level)
                },
            )
            .await;
            assert_eq!(
                (
                    refusal.reason,
                    refusal.requested,
                    refusal.route.as_ref(),
                    refusal.supported.as_deref(),
                    refusal.facts,
                ),
                (
                    ReasoningEffortRefusalReason::ConflictingThinkingType,
                    level,
                    Some(&fixture.route),
                    Some(fixture.supported.as_slice()),
                    Some(fixture.facts),
                ),
                "{param:?}"
            );
            assert!(refusal.conflicting_param.is_some(), "{param:?}");
        }

        assert_eq!(
            stub.recorded().len(),
            0,
            "{param:?}: nothing is sent: {:?}",
            stub.recorded()
        );
    }
}

const HYDROGEN: &str = "gemini-4-hydrogen";
const HELIUM: &str = "gemini-helium";

fn hydrogen_fixture(backend: GoogleBackendKind, supported: &[EffortLevel], base: &str) -> Fixture {
    gemini_fixture(HYDROGEN, backend, supported, base)
}

/// Exercise the real Gemini client of this backend against the local stub.
fn gemini_fixture(
    model: &str,
    backend: GoogleBackendKind,
    supported: &[EffortLevel],
    base: &str,
) -> Fixture {
    let mut fixture = Param::GeminiDirect
        .fixture(Stage::Stated, base)
        .expect("staged");
    fixture.model = model.to_string();
    fixture.wire_model = model.to_string();
    fixture.route =
        ReasoningRoute::new(ReasoningBackend::Google(backend), ModelApi::GenerateContent);
    fixture.supported = supported.to_vec();
    fixture.catalog = match catalog_facts(Provider::Gemini, model) {
        ReasoningLevelFacts::Stated {
            levels,
            source: ReasoningFactsSource::Catalog,
        } => Some(levels),
        other => panic!("the catalog row of {model} states levels: {other:?}"),
    };
    let client = meerkat::GeminiClient::new_with_base_url(stub_key(), base.to_string());
    fixture.client = Arc::new(match backend {
        GoogleBackendKind::GoogleCodeAssist => client.with_code_assist_wire(),
        GoogleBackendKind::GoogleGenAi
        | GoogleBackendKind::VertexAi
        | GoogleBackendKind::Copilot => client.with_google_backend_kind(backend),
    });
    fixture
}

#[tokio::test]
async fn gemini_helium_sends_all_five_levels_only_on_the_native_api() {
    let levels = [
        EffortLevel::Minimal,
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
    ];
    let stub = Stub::spawn(&[Reply::Text]).await;
    let fixture = gemini_fixture(HELIUM, GoogleBackendKind::GoogleGenAi, &levels, &stub.base);
    assert_eq!(fixture.catalog.as_deref(), Some(levels.as_slice()));
    for level in levels {
        let mut agent = build(&fixture, Build::level(level))
            .await
            .unwrap_or_else(|error| panic!("building Helium at {level:?}: {error}"));
        let (result, events) = run(&mut agent, "Hello.").await;
        result.unwrap_or_else(|error| panic!("running Helium at {level:?}: {error}"));
        assert_eq!(request_reports(&events), [fixture.resolution(level)]);
    }
    let requests = stub.recorded();
    assert_eq!(requests.len(), levels.len());
    for (request, level) in requests.iter().zip(levels) {
        assert!(request.path.contains(HELIUM), "{}", request.path);
        assert_eq!(
            request.body["generationConfig"]["thinkingConfig"],
            json!({"thinkingLevel": level.as_wire_str()}),
        );
    }

    for backend in [
        GoogleBackendKind::VertexAi,
        GoogleBackendKind::GoogleCodeAssist,
    ] {
        let fixture = gemini_fixture(HELIUM, backend, &[], &stub.base);
        for level in [EffortLevel::Minimal, EffortLevel::Xhigh] {
            let refusal = refused(&fixture, level_params(level)).await;
            assert_eq!(
                refusal,
                expected_refusal(
                    &fixture,
                    level,
                    ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                    None,
                    None,
                ),
                "{backend:?} at {level:?}"
            );
        }
    }
    assert_eq!(stub.recorded().len(), levels.len());
}

#[test]
fn gemini_helium_never_supplies_copilot_account_levels() {
    use meerkat_core::{
        AccountLevelStatement, ReasoningResolveInput, ReasoningResolveMode,
        resolve_reasoning_effort, supported_reasoning_levels,
    };

    let row = meerkat_models::canonical().capabilities_for(Provider::Gemini, HELIUM);
    let mut observation = ReasoningRouteObservation {
        backend: ReasoningBackend::Google(GoogleBackendKind::Copilot),
        api: ModelApi::ChatCompletions,
        account: AccountLevelStatement::Stated(ENTRY_LEVELS.to_vec()),
        operator_levels: None,
    };
    assert_eq!(
        supported_reasoning_levels(Provider::Gemini, Some(&observation), row),
        ReasoningLevelFacts::Stated {
            levels: ENTRY_LEVELS.to_vec(),
            source: ReasoningFactsSource::Account,
        }
    );
    for account in [
        AccountLevelStatement::NotStated,
        AccountLevelStatement::ListUnavailable,
    ] {
        observation.account = account;
        let input = ReasoningResolveInput::new(
            EffortLevel::Minimal,
            Provider::Gemini,
            HELIUM,
            Some(&observation),
            row,
            ReasoningEffortDecidedBy::Preference,
        );
        let mut params = None;
        let refusal =
            resolve_reasoning_effort(input, &mut params, ReasoningResolveMode::Preference)
                .expect_err("Helium's native levels cannot stand in for a silent account");
        assert_eq!(
            refusal.reason,
            ReasoningEffortRefusalReason::SupportedLevelsUnknown
        );
        assert!(params.is_none());
    }
}

/// Gemini 4 Hydrogen on the generateContent routes Google documents its
/// thinking levels for: the Gemini API and Google Cloud (Vertex AI).
/// Google's thinking guide lists low, medium, high (its default) and xhigh
/// for the model, and no minimal, and the catalog row states those four. A
/// session that asks for `xhigh` with the provider-neutral
/// `reasoning_effort` is built, sends `thinkingLevel: "xhigh"` and reports
/// the level at its start, per request and in its result. A session at
/// `high` sends `thinkingLevel: "high"`. A session without a level sends no
/// thinking config, as it always did, so the model thinks at its own
/// default. `minimal` is refused when the session is built, with the typed
/// refusal that lists the row's levels and names the catalog as their
/// source, and nothing is sent for it.
#[tokio::test]
async fn gemini_4_hydrogen_sends_low_to_xhigh_and_refuses_minimal_at_the_build() {
    const DOCUMENTED: [EffortLevel; 4] = [
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
    ];
    for backend in [GoogleBackendKind::GoogleGenAi, GoogleBackendKind::VertexAi] {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let fixture = hydrogen_fixture(backend, &DOCUMENTED, &stub.base);

        // The level this row is about, first.
        let mut agent = build(&fixture, Build::level(EffortLevel::Xhigh))
            .await
            .unwrap_or_else(|error| panic!("{backend:?}: the agent builds at xhigh: {error}"));
        let (result, events) = run(&mut agent, "Hello.").await;
        let result = result
            .unwrap_or_else(|error| panic!("{backend:?}: the run at xhigh completes: {error}"));
        let expected = fixture.resolution(EffortLevel::Xhigh);
        assert_eq!(
            request_reports(&events),
            std::slice::from_ref(&expected),
            "{backend:?}: the request reports the level"
        );
        assert_eq!(
            run_started_reports(&events),
            [Some(expected)],
            "{backend:?}: the run start reports the same resolution"
        );
        let report = result
            .reasoning_effort
            .unwrap_or_else(|| panic!("{backend:?}: the result reports the level"));
        assert_eq!(report.requested, EffortLevel::Xhigh, "{backend:?}");
        assert_eq!(
            report
                .sent
                .iter()
                .map(|sent| (sent.level, sent.requests as usize))
                .collect::<Vec<_>>(),
            [(EffortLevel::Xhigh, 1)],
            "{backend:?}: {report:?}"
        );
        assert_eq!(
            fixture.catalog.as_deref(),
            Some(DOCUMENTED.as_slice()),
            "the row states the four levels Google documents"
        );

        let mut agent = build(&fixture, Build::level(EffortLevel::High))
            .await
            .unwrap_or_else(|error| panic!("{backend:?}: the agent builds at high: {error}"));
        let (result, _) = run(&mut agent, "Hello.").await;
        result.unwrap_or_else(|error| panic!("{backend:?}: the run at high completes: {error}"));
        let mut agent = build(&fixture, Build::default())
            .await
            .unwrap_or_else(|error| {
                panic!("{backend:?}: the agent builds without a level: {error}")
            });
        let (result, _) = run(&mut agent, "Hello.").await;
        result.unwrap_or_else(|error| {
            panic!("{backend:?}: the run without a level completes: {error}")
        });

        let recorded = stub.recorded();
        assert_eq!(recorded.len(), 3, "{backend:?}: {recorded:?}");
        for request in &recorded {
            assert!(
                request.path.contains(HYDROGEN),
                "{backend:?}: {}",
                request.path
            );
        }
        assert_eq!(
            recorded[0].body["generationConfig"]["thinkingConfig"],
            json!({"thinkingLevel": "xhigh"}),
            "{backend:?}: {}",
            recorded[0].body
        );
        assert_eq!(
            recorded[1].body["generationConfig"]["thinkingConfig"],
            json!({"thinkingLevel": "high"}),
            "{backend:?}: {}",
            recorded[1].body
        );
        assert!(
            recorded[2].body["generationConfig"]["thinkingConfig"].is_null(),
            "{backend:?}: {}",
            recorded[2].body
        );

        let refusal = match build(&fixture, Build::level(EffortLevel::Minimal)).await {
            Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
            Err(other) => panic!("{backend:?}: expected the typed refusal, got {other}"),
            Ok(_) => panic!("{backend:?}: the build must refuse minimal"),
        };
        assert_eq!(
            refusal,
            expected_refusal(
                &fixture,
                EffortLevel::Minimal,
                ReasoningEffortRefusalReason::UnsupportedLevel,
                Some(fixture.supported.clone()),
                Some(fixture.facts),
            ),
            "{backend:?}"
        );
        assert_eq!(
            stub.recorded().len(),
            3,
            "{backend:?}: a refused build sends nothing"
        );
    }
}

/// Gemini 4 Hydrogen on the Code Assist backend, which reads the same
/// catalog row and has no public statement of the model's thinking levels:
/// the route keeps low, medium and high. A session that asks for `xhigh` is
/// refused when it is built, as `unsupported_level` with those three levels
/// and the catalog as their source, and nothing is sent. A session at `high`
/// is built.
#[tokio::test]
async fn gemini_4_hydrogen_refuses_xhigh_on_code_assist_at_the_build() {
    let stub = Stub::spawn(&[Reply::Text]).await;
    let fixture = hydrogen_fixture(
        GoogleBackendKind::GoogleCodeAssist,
        &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
        &stub.base,
    );

    let refusal = match build(&fixture, Build::level(EffortLevel::Xhigh)).await {
        Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
        Err(other) => panic!("expected the typed refusal, got {other}"),
        Ok(_) => panic!("the build must refuse xhigh on Code Assist"),
    };
    assert_eq!(
        refusal,
        expected_refusal(
            &fixture,
            EffortLevel::Xhigh,
            ReasoningEffortRefusalReason::UnsupportedLevel,
            Some(fixture.supported.clone()),
            Some(fixture.facts),
        )
    );
    if let Err(error) = build(&fixture, Build::level(EffortLevel::High)).await {
        panic!("the agent builds at high: {error}");
    }
    assert_eq!(
        stub.recorded().len(),
        0,
        "a build sends nothing: {:?}",
        stub.recorded()
    );
}

/// What a caller sees if Vertex AI does not take the level. The catalog row
/// of Gemini 4 Hydrogen follows Google Cloud's model page, which names XHIGH
/// for the model; the list of the field's values in Google Cloud's API
/// reference does not name it, and no live request has confirmed the level
/// on that route. If the route answers a request at `xhigh` with an HTTP 400,
/// the run ends with that answer: the turn's failure is `llm_failure`, not
/// retryable, with the reason `llm_provider_error` of the kind
/// `invalid_request` and the provider's body as its message (the facts a
/// surface answers the turn with, `-32010` on JSON-RPC). The request is sent
/// once although the retry policy of these rows allows two retries, no retry
/// is announced and no model fallback is tried. The same route answering 503
/// is sent three times and ends as `retry_exhausted`, so the single request
/// is the policy's judgement of the 400. Both bodies are hand-written
/// stand-ins in the shape of Google's error envelope.
#[tokio::test]
async fn a_400_from_vertex_ai_at_xhigh_is_an_invalid_request_and_is_not_retried() {
    const DOCUMENTED: [EffortLevel; 4] = [
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
    ];
    const REFUSED: &str = concat!(
        r#"{"error":{"code":400,"message":"Invalid value at "#,
        r#"'generation_config.thinking_config.thinking_level'.","#,
        r#""status":"INVALID_ARGUMENT"}}"#
    );
    const UNAVAILABLE: &str = concat!(
        r#"{"error":{"code":503,"message":"The service is currently unavailable.","#,
        r#""status":"UNAVAILABLE"}}"#
    );
    let count = |events: &[AgentEvent], kind: &str| {
        event_types(events)
            .iter()
            .filter(|name| *name == kind)
            .count()
    };
    // The typed failure of the run that just ended: what a surface publishes
    // as the failed turn's error.
    let typed_failure = |agent: &mut DynAgent| -> TurnErrorMetadata {
        agent
            .take_standalone_terminal_failure_witness()
            .unwrap_or_else(|error| panic!("the failed run's typed failure projects: {error}"))
            .unwrap_or_else(|| panic!("a failed run leaves its typed failure"))
    };

    let stub = Stub::spawn_refusing(StatusCode::BAD_REQUEST, REFUSED).await;
    let fixture = hydrogen_fixture(GoogleBackendKind::VertexAi, &DOCUMENTED, &stub.base);
    let mut agent = build(&fixture, Build::level(EffortLevel::Xhigh))
        .await
        .unwrap_or_else(|error| panic!("the agent builds at xhigh: {error}"));
    let (result, events) = run(&mut agent, "Hello.").await;
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("the run must end with the provider's 400"),
    };
    assert!(
        matches!(
            error.primary_error(),
            AgentError::TerminalFailure {
                cause_kind: TurnTerminalCauseKind::LlmFailure,
                ..
            }
        ),
        "the run ends as a provider failure, not as exhausted retries: {error:?}"
    );
    assert!(
        error.to_string().contains(REFUSED),
        "the error carries the provider's body: {error}"
    );
    let failure = typed_failure(&mut agent);
    assert_eq!(
        failure.kind,
        TurnTerminalCauseKind::LlmFailure,
        "{failure:?}"
    );
    assert_eq!(failure.retryable, Some(false), "{failure:?}");
    assert_eq!(failure.provider.as_deref(), Some("gemini"), "{failure:?}");
    assert_eq!(
        failure.reason,
        Some(AgentErrorReason::LlmProviderError {
            provider_error_kind: LlmProviderErrorKind::InvalidRequest,
            provider_error_retryability: LlmProviderErrorRetryability::NonRetryable,
            provider_error: json!({"message": REFUSED}),
        }),
        "the reason is the provider's answer, with its body as the message"
    );

    let recorded = stub.recorded();
    assert_eq!(recorded.len(), 1, "the request is sent once: {recorded:?}");
    assert!(recorded[0].path.contains(HYDROGEN), "{}", recorded[0].path);
    assert_eq!(
        recorded[0].body["generationConfig"]["thinkingConfig"],
        json!({"thinkingLevel": "xhigh"}),
        "{}",
        recorded[0].body
    );
    assert_eq!(
        request_reports(&events),
        [fixture.resolution(EffortLevel::Xhigh)],
        "the run reports the level of the request it sent"
    );
    let types = event_types(&events);
    assert_eq!(
        count(&events, "retrying"),
        0,
        "no retry is announced: {types:?}"
    );
    assert!(
        !types.iter().any(|name| name.starts_with("model_fallback")),
        "no model fallback: {types:?}"
    );
    assert_eq!(
        count(&events, "run_failed"),
        1,
        "the run reports its failure once: {types:?}"
    );

    // The control: the retry policy is live on this route.
    let stub = Stub::spawn_refusing(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE).await;
    let fixture = hydrogen_fixture(GoogleBackendKind::VertexAi, &DOCUMENTED, &stub.base);
    let mut agent = build(&fixture, Build::level(EffortLevel::Xhigh))
        .await
        .unwrap_or_else(|error| panic!("the agent builds at xhigh: {error}"));
    let (result, events) = run(&mut agent, "Hello.").await;
    assert!(result.is_err(), "the run must end with the provider's 503");
    let failure = typed_failure(&mut agent);
    assert_eq!(
        failure.kind,
        TurnTerminalCauseKind::RetryExhausted,
        "{failure:?}"
    );
    assert_eq!(failure.retryable, Some(true), "{failure:?}");
    assert_eq!(
        stub.recorded().len(),
        3,
        "one request and the two retries the policy allows"
    );
    assert_eq!(
        count(&events, "retrying"),
        2,
        "both retries are announced: {:?}",
        event_types(&events)
    );
}

/// A level a session stored is judged again for the route that serves the
/// session when it is resumed. A session built at `xhigh` on the Gemini API
/// and resumed by a build whose client serves Code Assist is refused with
/// the typed refusal of that route, and nothing is sent: the stored level
/// cannot reach a backend Google does not document it for. Resumed on the
/// Gemini API it is built, and its next request carries the level.
#[tokio::test]
async fn a_stored_xhigh_level_is_refused_when_resumed_on_code_assist() {
    let stub = Stub::spawn(&[Reply::Text]).await;
    let gemini_api = hydrogen_fixture(
        GoogleBackendKind::GoogleGenAi,
        &[
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
        ],
        &stub.base,
    );
    let mut agent = build(&gemini_api, Build::level(EffortLevel::Xhigh))
        .await
        .unwrap_or_else(|error| panic!("the agent builds at xhigh: {error}"));
    let (result, _) = run(&mut agent, "Hello.").await;
    result.unwrap_or_else(|error| panic!("the first turn completes: {error}"));
    assert_eq!(stub.recorded().len(), 1);
    let session = agent.session().clone();
    drop(agent);

    let code_assist = hydrogen_fixture(
        GoogleBackendKind::GoogleCodeAssist,
        &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
        &stub.base,
    );
    let refusal = match build(
        &code_assist,
        Build {
            resume: Some(session.clone()),
            ..Build::default()
        },
    )
    .await
    {
        Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
        Err(other) => panic!("expected the typed refusal, got {other}"),
        Ok(_) => panic!("the resumed build must refuse the stored level on Code Assist"),
    };
    assert_eq!(
        refusal,
        expected_refusal(
            &code_assist,
            EffortLevel::Xhigh,
            ReasoningEffortRefusalReason::UnsupportedLevel,
            Some(code_assist.supported.clone()),
            Some(code_assist.facts),
        )
    );
    assert_eq!(stub.recorded().len(), 1, "the refused resume sends nothing");

    let mut resumed = build(
        &gemini_api,
        Build {
            resume: Some(session),
            ..Build::default()
        },
    )
    .await
    .unwrap_or_else(|error| panic!("the session resumes on the Gemini API: {error}"));
    let (result, events) = run(&mut resumed, "And again.").await;
    result.unwrap_or_else(|error| panic!("the resumed turn completes: {error}"));
    let recorded = stub.recorded();
    assert_eq!(recorded.len(), 2, "one request after the resume");
    assert_eq!(
        recorded[1].body["generationConfig"]["thinkingConfig"],
        json!({"thinkingLevel": "xhigh"}),
        "{}",
        recorded[1].body
    );
    assert_eq!(
        request_reports(&events),
        [gemini_api.resolution(EffortLevel::Xhigh)]
    );
}

/// The xhigh support of Hydrogen and Helium leaves every other Gemini model as
/// it was. For each of them, on the Gemini API: a session that asks for
/// `xhigh` is refused when it is built, as `unsupported_level` with the
/// levels the model's row states, and a session at each of those levels
/// sends it as `thinkingLevel`, in lower case. The levels below are written
/// out, not read from the catalog.
#[tokio::test]
async fn every_other_gemini_model_keeps_its_levels_and_refuses_xhigh() {
    const LOW_TO_HIGH: &[EffortLevel] = &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];
    const MINIMAL_TO_HIGH: &[EffortLevel] = &[
        EffortLevel::Minimal,
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
    ];
    const SIBLINGS: [(&str, &[EffortLevel]); 11] = [
        ("gemini-4-carbon", LOW_TO_HIGH),
        ("gemini-4-argon", LOW_TO_HIGH),
        ("gemini-4-neon", LOW_TO_HIGH),
        ("gemini-3.8-flash", LOW_TO_HIGH),
        ("gemini-3.7-flash", LOW_TO_HIGH),
        ("gemini-3.6-flash", MINIMAL_TO_HIGH),
        ("gemini-3.5-flash", MINIMAL_TO_HIGH),
        ("gemini-3.5-flash-lite", MINIMAL_TO_HIGH),
        ("gemini-3.1-pro-preview", LOW_TO_HIGH),
        ("gemini-3.1-flash-lite", MINIMAL_TO_HIGH),
        ("gemini-3.1-flash-lite-preview", MINIMAL_TO_HIGH),
    ];

    // The list is every Gemini model of the catalog that states levels,
    // except Hydrogen and Helium.
    for model in catalog_models(Provider::Gemini) {
        if matches!(
            catalog_facts(Provider::Gemini, model),
            ReasoningLevelFacts::Stated { ref levels, .. } if !levels.is_empty()
        ) {
            assert!(
                matches!(model, HYDROGEN | HELIUM)
                    || SIBLINGS.iter().any(|(sibling, _)| *sibling == model),
                "{model} states levels and is not in this row's list"
            );
        }
    }

    for (model, levels) in SIBLINGS {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let mut fixture = Param::GeminiDirect
            .fixture(Stage::Stated, &stub.base)
            .expect("staged");
        fixture.model = model.to_string();
        fixture.wire_model = model.to_string();
        fixture.supported = levels.to_vec();
        fixture.catalog = Some(levels.to_vec());
        assert_eq!(
            catalog_facts(Provider::Gemini, model),
            ReasoningLevelFacts::Stated {
                levels: levels.to_vec(),
                source: ReasoningFactsSource::Catalog,
            },
            "{model}"
        );

        let refusal = match build(&fixture, Build::level(EffortLevel::Xhigh)).await {
            Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
            Err(other) => panic!("{model}: expected the typed refusal, got {other}"),
            Ok(_) => panic!("{model}: the build must refuse xhigh"),
        };
        assert_eq!(
            refusal,
            expected_refusal(
                &fixture,
                EffortLevel::Xhigh,
                ReasoningEffortRefusalReason::UnsupportedLevel,
                Some(fixture.supported.clone()),
                Some(fixture.facts),
            ),
            "{model}"
        );
        assert_eq!(
            stub.recorded().len(),
            0,
            "{model}: a refused build sends nothing"
        );

        for level in levels {
            let mut agent = build(&fixture, Build::level(*level))
                .await
                .unwrap_or_else(|error| panic!("{model}: the agent builds at {level:?}: {error}"));
            let (result, _) = run(&mut agent, "Hello.").await;
            result
                .unwrap_or_else(|error| panic!("{model}: the run at {level:?} completes: {error}"));
        }
        let recorded = stub.recorded();
        assert_eq!(recorded.len(), levels.len(), "{model}: {recorded:?}");
        for (request, level) in recorded.iter().zip(levels) {
            assert!(request.path.contains(model), "{model}: {}", request.path);
            assert_eq!(
                request.body["generationConfig"]["thinkingConfig"],
                json!({"thinkingLevel": level.as_wire_str()}),
                "{model} at {level:?}: {}",
                request.body
            );
        }
    }
}

/// A level nothing states the facts for is refused as unknown before any
/// request is sent: a model without a catalog row, a row that records no
/// levels, a self-hosted model without operator levels, a Copilot entry
/// that states none (whatever the catalog row of the same model lists), and
/// a Copilot Messages entry that refuses adaptive thinking.
#[tokio::test]
async fn unknown_support_is_refused_before_any_provider_request() {
    let mut cases = Vec::new();
    for param in PARAMS {
        cases.push((param, Stage::Unknown));
    }
    cases.push((Param::CopilotClaude, Stage::NoAdaptiveThinking));
    // Staged only when the catalog has a Gemini row that records no levels.
    cases.push((Param::GeminiDirect, Stage::RowWithoutLevels));

    for (param, stage) in cases {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let Some(fixture) = param.fixture(stage, &stub.base) else {
            assert_eq!(
                stage,
                Stage::RowWithoutLevels,
                "{param:?}: every other stage exists"
            );
            continue;
        };
        if param.is_copilot() {
            assert!(
                fixture.catalog.is_some(),
                "{param:?}: the catalog has a row for the model, and it is not used"
            );
        }
        let level = EffortLevel::Low;
        // One line per route: the case every route has. The two cases added
        // above run on a route that already has its line.
        if stage == Stage::Unknown {
            param.report_cell(
                "unknown_support_is_refused_before_any_provider_request",
                &fixture.model,
                level,
            );
        }
        let refusal = refused(&fixture, level_params(level)).await;
        assert_eq!(
            refusal,
            expected_refusal(
                &fixture,
                level,
                ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                None,
                None,
            ),
            "{param:?} ({stage:?})"
        );
        assert_eq!(
            stub.recorded().len(),
            0,
            "{param:?} ({stage:?}): nothing is sent"
        );
    }
}

// ---------------------------------------------------------------------------
// A route that changes between a level's resolution and its request
// ---------------------------------------------------------------------------

/// Forwards everything to the route's client and, right after it answered
/// the `at_read`-th route read since it was armed, runs `change`: the
/// account's list changes between the agent's read of the route and the
/// client's preparation of the request.
struct ChangingRoute {
    inner: Arc<dyn LlmClient>,
    armed: AtomicBool,
    reads: AtomicUsize,
    at_read: usize,
    answers: Mutex<Vec<Option<ReasoningRouteObservation>>>,
    change: Box<dyn Fn() + Send + Sync>,
}

impl ChangingRoute {
    fn new(
        inner: Arc<dyn LlmClient>,
        at_read: usize,
        change: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner,
            armed: AtomicBool::new(false),
            reads: AtomicUsize::new(0),
            at_read,
            answers: Mutex::new(Vec::new()),
            change: Box::new(change),
        })
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    /// The APIs the route reads since arming answered with, in order.
    fn answered_apis(&self) -> Vec<Option<ModelApi>> {
        self.answers
            .lock()
            .unwrap()
            .iter()
            .map(|answer| answer.as_ref().map(|observation| observation.api))
            .collect()
    }
}

#[async_trait]
impl LlmClient for ChangingRoute {
    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        self.inner.prepare_controller_credential().await
    }

    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        self.inner.controller_model_selection()
    }

    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        self.inner.plain_model_route(logical_model)
    }

    fn reasoning_route(&self) -> Option<ReasoningRouteObservation> {
        let answer = self.inner.reasoning_route();
        if self.armed.load(Ordering::SeqCst) {
            self.answers.lock().unwrap().push(answer.clone());
            if self.reads.fetch_add(1, Ordering::SeqCst) + 1 == self.at_read {
                (self.change)();
            }
        }
        answer
    }

    fn reasoning_route_of(
        &self,
        projection: &LlmReplayProjection,
    ) -> Option<ReasoningRouteObservation> {
        self.inner.reasoning_route_of(projection)
    }

    fn project_replay_request(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<LlmReplayProjection, LlmError> {
        self.inner.project_replay_request(messages)
    }

    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        self.inner.project_replay_messages(messages)
    }

    fn output_token_limit(&self) -> Option<u32> {
        self.inner.output_token_limit()
    }

    fn prompt_token_limit(&self, output_budget: u32) -> Option<u32> {
        self.inner.prompt_token_limit(output_budget)
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.request_pressure(request)
    }

    fn prepared_request_pressure(
        &self,
        request: &PreparedLlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.prepared_request_pressure(request)
    }

    fn authored_cache_breakpoints(
        &self,
        request: &LlmRequest,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.authored_cache_breakpoints(request, messages)
    }

    fn prepared_cache_breakpoints(
        &self,
        request: &PreparedLlmRequest,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.prepared_cache_breakpoints(request, messages)
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.inner.stream(request)
    }

    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        self.inner.stream_prepared(request)
    }

    fn provider(&self) -> Provider {
        self.inner.provider()
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        self.inner.health_check().await
    }

    fn compile_schema(
        &self,
        output_schema: &OutputSchema,
    ) -> Result<meerkat_core::schema::CompiledSchema, meerkat_core::schema::SchemaError> {
        self.inner.compile_schema(output_schema)
    }
}

/// The second route read of a run is the read of the first request's
/// resolution: the first is the run-start report's.
const READ_OF_THE_FIRST_REQUEST: usize = 2;

/// The fixture's Copilot entry with `change` applied, seated when the
/// agent has read the route for its first request.
fn changing_route(fixture: &Fixture, change: impl Fn(&mut Value)) -> Arc<ChangingRoute> {
    let seat = Arc::clone(fixture.copilot.as_ref().expect("a Copilot fixture"));
    let mut entry = fixture.entry.clone().expect("the seated entry");
    change(&mut entry);
    ChangingRoute::new(
        Arc::clone(&fixture.client),
        READ_OF_THE_FIRST_REQUEST,
        move || seat.seat(std::slice::from_ref(&entry)),
    )
}

/// The account's list moves the model from Responses to Chat Completions
/// after the agent resolved the level for Responses and before the client
/// prepared the request: the level is resolved again for the route as it is
/// now, and the one request that is sent carries the Chat Completions
/// fields on the Chat Completions endpoint.
#[tokio::test]
async fn copilot_route_change_re_resolves_before_sending() {
    let stub = Stub::spawn(&[Reply::Text]).await;
    let fixture = Param::CopilotResponses
        .fixture(Stage::Stated, &stub.base)
        .expect("staged");
    let level = fixture.level();
    // The route the one request is sent on.
    Param::CopilotChat.report_cell(
        "copilot_route_change_re_resolves_before_sending",
        &fixture.model,
        level,
    );
    let client = changing_route(&fixture, |entry| {
        entry["supported_endpoints"] = json!(["/chat/completions"]);
    });
    let mut agent = build(
        &fixture,
        Build {
            client: Some(client.clone()),
            ..Build::level(level)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("the agent builds: {error}"));

    client.arm();
    let (result, events) = run(&mut agent, "Hello.").await;
    let result = result.unwrap_or_else(|error| panic!("the run completes: {error}"));

    // The run start and the first resolution read Responses; the
    // preparation that was sent read Chat Completions.
    assert_eq!(
        client.answered_apis(),
        [
            Some(ModelApi::Responses),
            Some(ModelApi::Responses),
            Some(ModelApi::ChatCompletions),
        ]
    );
    let recorded = stub.recorded();
    assert_eq!(recorded.len(), 1, "exactly one request: {recorded:?}");
    assert!(
        recorded[0].path.ends_with("/chat/completions"),
        "{}",
        recorded[0].path
    );
    Param::CopilotChat.assert_golden(&recorded[0].body, level);

    let mut moved = fixture.resolution(level);
    moved.route = Param::CopilotChat.route();
    moved.fields = Param::CopilotChat.fields();
    assert_eq!(moved.route.to_string(), "copilot/chat_completions");
    assert_eq!(request_reports(&events), std::slice::from_ref(&moved));
    let report = result
        .reasoning_effort
        .expect("the result reports the level");
    assert_eq!(report.sent.len(), 1, "{report:?}");
    assert_eq!(
        (
            &report.sent[0].route,
            &report.sent[0].fields,
            report.sent[0].requests
        ),
        (&moved.route, &moved.fields, 1)
    );
}

/// The account's list changes only the levels the entry states, on the same
/// endpoint, after the agent resolved the level: the level is resolved
/// again against the new statement, which no longer holds it, and the turn
/// fails with the typed refusal that lists the new set. Nothing is sent.
#[tokio::test]
async fn a_refresh_that_changes_only_the_levels_re_resolves() {
    let stub = Stub::spawn(&[Reply::Text]).await;
    let fixture = Param::CopilotResponses
        .fixture(Stage::Stated, &stub.base)
        .expect("staged");
    let level = fixture.level();
    Param::CopilotResponses.report_cell(
        "a_refresh_that_changes_only_the_levels_re_resolves",
        &fixture.model,
        level,
    );
    let remaining: Vec<EffortLevel> = fixture
        .supported
        .iter()
        .copied()
        .filter(|stated| *stated != level)
        .collect();
    assert!(!remaining.is_empty(), "the entry keeps a level");
    let stated = wire(&remaining);
    let client = changing_route(&fixture, |entry| {
        entry["capabilities"]["supports"]["reasoning_effort"] = json!(stated);
    });
    let mut agent = build(
        &fixture,
        Build {
            client: Some(client.clone()),
            ..Build::level(level)
        },
    )
    .await
    .unwrap_or_else(|error| panic!("the agent builds: {error}"));

    client.arm();
    let refusal = refused_run(&mut agent, "levels changed").await;
    assert_eq!(
        refusal,
        expected_refusal(
            &fixture,
            level,
            ReasoningEffortRefusalReason::UnsupportedLevel,
            Some(remaining),
            Some(ReasoningFactsSource::Account),
        )
    );
    assert_eq!(
        client.answered_apis(),
        [Some(ModelApi::Responses); 3],
        "the endpoint did not change"
    );
    assert_eq!(stub.recorded().len(), 0, "nothing is sent");
}

// ---------------------------------------------------------------------------
// A session that lives across turns and builds
// ---------------------------------------------------------------------------

/// A session whose level was sent on one turn is refused on the next, once
/// the account's list no longer states the level: the turn fails with the
/// typed refusal that lists the new set, nothing is sent for it, and the
/// session error a surface answers the turn with carries the same refusal.
#[tokio::test]
async fn refusal_inside_a_turn_is_the_typed_refusal() {
    for param in COPILOT_PARAMS {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");
        let level = fixture.level();
        param.report_cell(
            "refusal_inside_a_turn_is_the_typed_refusal",
            &fixture.model,
            level,
        );
        let mut agent = build(&fixture, Build::level(level))
            .await
            .unwrap_or_else(|error| panic!("{param:?}: the agent builds: {error}"));

        let (result, events) = run(&mut agent, "Hello.").await;
        result.unwrap_or_else(|error| panic!("{param:?}: the first turn completes: {error}"));
        assert_eq!(
            request_reports(&events),
            [fixture.resolution(level)],
            "{param:?}"
        );
        let sent = stub.recorded();
        assert_eq!(sent.len(), 1, "{param:?}");
        fixture.assert_requests(&sent, level);

        // The account's list now states the other levels only.
        let remaining: Vec<EffortLevel> = fixture
            .supported
            .iter()
            .copied()
            .filter(|stated| *stated != level)
            .collect();
        assert!(!remaining.is_empty(), "{param:?}: the entry keeps a level");
        let mut entry = fixture.entry.clone().expect("the seated entry");
        entry["capabilities"]["supports"]["reasoning_effort"] = json!(wire(&remaining));
        fixture
            .copilot
            .as_ref()
            .expect("a Copilot fixture")
            .seat(std::slice::from_ref(&entry));

        let refusal = refused_run(&mut agent, &format!("{param:?}")).await;
        assert_eq!(
            refusal,
            expected_refusal(
                &fixture,
                level,
                ReasoningEffortRefusalReason::UnsupportedLevel,
                Some(remaining),
                Some(ReasoningFactsSource::Account),
            ),
            "{param:?}"
        );
        assert_eq!(
            stub.recorded().len(),
            1,
            "{param:?}: nothing is sent for the refused turn"
        );

        // The session error of the refused turn: the agent error's code,
        // and structured data that reads back as the same refusal.
        let error = meerkat_core::SessionError::Agent(AgentError::ReasoningEffortRefused(
            Box::new(refusal.clone()),
        ));
        assert_eq!(error.code(), "AGENT_ERROR", "{param:?}");
        let data = error
            .structured_data()
            .unwrap_or_else(|| panic!("{param:?}: the refusal has structured data"));
        assert_eq!(
            data["kind"],
            meerkat_core::SessionError::REASONING_EFFORT_REFUSED_KIND,
            "{param:?}"
        );
        assert_eq!(data["retryable"], false, "{param:?}");
        assert_eq!(
            meerkat_core::SessionError::reasoning_effort_refusal_from_data(&data),
            Some(refusal),
            "{param:?}"
        );
    }
}

/// A session built with a level, run once and resumed by a new build that
/// does not name the level again still resolves it: the first request after
/// the resume carries the route's field, and the run reports the level at
/// its start, per request and in its result.
#[tokio::test]
async fn a_resumed_session_resolves_and_reports_its_level() {
    for param in PARAMS {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");
        let level = fixture.level();
        param.report_cell(
            "a_resumed_session_resolves_and_reports_its_level",
            &fixture.model,
            level,
        );
        let expected = fixture.resolution(level);

        let mut agent = build(&fixture, Build::level(level))
            .await
            .unwrap_or_else(|error| panic!("{param:?}: the agent builds: {error}"));
        let (result, _) = run(&mut agent, "Hello.").await;
        result.unwrap_or_else(|error| panic!("{param:?}: the first turn completes: {error}"));
        assert_eq!(stub.recorded().len(), 1, "{param:?}");
        let session = agent.session().clone();
        drop(agent);

        let mut resumed = build(
            &fixture,
            Build {
                resume: Some(session),
                ..Build::default()
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{param:?}: the resumed session builds: {error}"));
        let (result, events) = run(&mut resumed, "And again.").await;
        let result =
            result.unwrap_or_else(|error| panic!("{param:?}: the resumed turn completes: {error}"));

        let recorded = stub.recorded();
        assert_eq!(recorded.len(), 2, "{param:?}: one request after the resume");
        fixture.assert_requests(&recorded[1..], level);
        assert_eq!(
            run_started_reports(&events),
            [Some(expected.clone())],
            "{param:?}"
        );
        assert_eq!(request_reports(&events), [expected], "{param:?}");
        let report = result
            .reasoning_effort
            .unwrap_or_else(|| panic!("{param:?}: the result reports the level"));
        assert_eq!(report.requested, level, "{param:?}");
        assert_eq!(report.sent.len(), 1, "{param:?}: {report:?}");
        assert_eq!(
            (
                report.sent[0].level,
                &report.sent[0].route,
                report.sent[0].requests
            ),
            (level, &fixture.route, 1),
            "{param:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// A client wrapper that answers for the route itself
// ---------------------------------------------------------------------------

/// What a [`ReportedRoute`] answers a route read with, given its client's
/// own answer.
type RouteReport =
    dyn Fn(Option<ReasoningRouteObservation>) -> Option<ReasoningRouteObservation> + Send + Sync;

/// Forwards everything to the route's client except what it reports about
/// its route: once armed, `report` decides the answer from the client's own.
/// Until then the client's answer is passed on unchanged.
struct ReportedRoute {
    inner: Arc<dyn LlmClient>,
    armed: AtomicBool,
    report: Box<RouteReport>,
}

impl ReportedRoute {
    fn new(
        inner: Arc<dyn LlmClient>,
        report: impl Fn(Option<ReasoningRouteObservation>) -> Option<ReasoningRouteObservation>
        + Send
        + Sync
        + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner,
            armed: AtomicBool::new(false),
            report: Box::new(report),
        })
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn reported(
        &self,
        answer: Option<ReasoningRouteObservation>,
    ) -> Option<ReasoningRouteObservation> {
        if self.armed.load(Ordering::SeqCst) {
            (self.report)(answer)
        } else {
            answer
        }
    }
}

#[async_trait]
impl LlmClient for ReportedRoute {
    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        self.inner.prepare_controller_credential().await
    }

    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        self.inner.controller_model_selection()
    }

    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        self.inner.plain_model_route(logical_model)
    }

    fn reasoning_route(&self) -> Option<ReasoningRouteObservation> {
        self.reported(self.inner.reasoning_route())
    }

    fn reasoning_route_of(
        &self,
        projection: &LlmReplayProjection,
    ) -> Option<ReasoningRouteObservation> {
        self.reported(self.inner.reasoning_route_of(projection))
    }

    fn project_replay_request(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<LlmReplayProjection, LlmError> {
        self.inner.project_replay_request(messages)
    }

    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        self.inner.project_replay_messages(messages)
    }

    fn output_token_limit(&self) -> Option<u32> {
        self.inner.output_token_limit()
    }

    fn prompt_token_limit(&self, output_budget: u32) -> Option<u32> {
        self.inner.prompt_token_limit(output_budget)
    }

    fn request_pressure(
        &self,
        request: &LlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.request_pressure(request)
    }

    fn prepared_request_pressure(
        &self,
        request: &PreparedLlmRequest,
    ) -> Result<Option<meerkat_core::ProviderRequestPressure>, LlmError> {
        self.inner.prepared_request_pressure(request)
    }

    fn authored_cache_breakpoints(
        &self,
        request: &LlmRequest,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.authored_cache_breakpoints(request, messages)
    }

    fn prepared_cache_breakpoints(
        &self,
        request: &PreparedLlmRequest,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::ProviderCacheBreakpointClaim>, LlmError> {
        self.inner.prepared_cache_breakpoints(request, messages)
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.inner.stream(request)
    }

    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        self.inner.stream_prepared(request)
    }

    fn provider(&self) -> Provider {
        self.inner.provider()
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        self.inner.health_check().await
    }

    fn compile_schema(
        &self,
        output_schema: &OutputSchema,
    ) -> Result<meerkat_core::schema::CompiledSchema, meerkat_core::schema::SchemaError> {
        self.inner.compile_schema(output_schema)
    }
}

/// A session that sets no level sends the request its client sends by
/// itself, on every route. Two pins: the request body is the same whether
/// or not the client reports a route (the same turn goes through a wrapper
/// that reports none), and on the three Responses routes of a model that
/// takes reasoning, whose clients send an effort of their own, that default
/// is exactly the one written here. Nothing is reported for either run.
#[tokio::test]
async fn a_session_without_a_level_sends_its_clients_own_request() {
    for param in PARAMS {
        let stub = Stub::spawn(&[Reply::Text]).await;
        let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");

        // The route's client as it is.
        let mut agent = build(&fixture, Build::default())
            .await
            .unwrap_or_else(|error| panic!("{param:?}: the agent builds: {error}"));
        let (result, events) = run(&mut agent, "Hello.").await;
        let result = result.unwrap_or_else(|error| panic!("{param:?}: the run completes: {error}"));
        assert_eq!(result.reasoning_effort, None, "{param:?}");
        assert!(request_reports(&events).is_empty(), "{param:?}");
        assert_eq!(run_started_reports(&events), [None], "{param:?}");

        // The same turn through a client that reports no route at all.
        let no_route = ReportedRoute::new(Arc::clone(&fixture.client), |_| None);
        no_route.arm();
        let mut agent = build(
            &fixture,
            Build {
                client: Some(no_route),
                ..Build::default()
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{param:?}: the agent builds without a route: {error}"));
        let (result, events) = run(&mut agent, "Hello.").await;
        let result = result.unwrap_or_else(|error| {
            panic!("{param:?}: the run without a route completes: {error}")
        });
        assert_eq!(result.reasoning_effort, None, "{param:?}");
        assert!(request_reports(&events).is_empty(), "{param:?}");

        let recorded = stub.recorded();
        assert_eq!(recorded.len(), 2, "{param:?}: {recorded:?}");
        assert_eq!(recorded[0].path, recorded[1].path, "{param:?}");
        assert_eq!(
            recorded[0].body, recorded[1].body,
            "{param:?}: a request without a level does not depend on the route the client reports"
        );

        // The Responses clients of a model that takes reasoning send this
        // effort by themselves; no other route's client writes an effort
        // field of its own.
        let body = &recorded[0].body;
        if matches!(
            param,
            Param::OpenAiDirect | Param::SelfHostedResponses | Param::CopilotResponses
        ) {
            assert_eq!(
                body["reasoning"],
                json!({"effort": "medium", "summary": "auto"}),
                "{param:?}: the client's own default: {body}"
            );
        } else {
            for field in [
                &body["reasoning"],
                &body["reasoning_effort"],
                &body["output_config"],
                &body["generationConfig"]["thinkingConfig"],
            ] {
                assert!(field.is_null(), "{param:?}: {body}");
            }
        }
    }
}

/// The routes outside Copilot: a level the session was built with and has
/// sent is refused by the RUN, not by the build, once the route stops
/// taking it. The client first stops reporting a route (the level's support
/// is then unknown), and on the self-hosted routes the operator's declared
/// levels change (the level is then unsupported, with the new set). The
/// turn fails with the typed refusal and nothing is sent for it.
#[tokio::test]
async fn a_level_the_route_stops_taking_is_refused_by_the_run() {
    for param in [
        Param::OpenAiDirect,
        Param::ClaudeDirect,
        Param::GeminiDirect,
        Param::SelfHostedChat,
        Param::SelfHostedResponses,
    ] {
        let self_hosted = matches!(param, Param::SelfHostedChat | Param::SelfHostedResponses);
        // What the client reports once armed: no route, and on a
        // self-hosted route also the operator's levels without the level.
        let mut cases: Vec<(&str, Option<Vec<EffortLevel>>)> = vec![("no route", None)];
        if self_hosted {
            cases.push(("other operator levels", Some(Vec::new())));
        }
        for (case, operator_levels) in cases {
            let context = format!("{param:?} ({case})");
            let stub = Stub::spawn(&[Reply::Text]).await;
            let fixture = param.fixture(Stage::Stated, &stub.base).expect("staged");
            let level = fixture.level();
            let remaining: Vec<EffortLevel> = fixture
                .supported
                .iter()
                .copied()
                .filter(|stated| *stated != level)
                .collect();
            let declared = operator_levels.map(|_| remaining.clone());
            let reported = declared.clone();
            let client = ReportedRoute::new(Arc::clone(&fixture.client), move |observation| {
                let levels = reported.clone()?;
                let mut observation = observation?;
                observation.operator_levels = Some(levels);
                Some(observation)
            });
            let mut agent = build(
                &fixture,
                Build {
                    client: Some(client.clone()),
                    ..Build::level(level)
                },
            )
            .await
            .unwrap_or_else(|error| panic!("{context}: the build accepts the level: {error}"));

            // The level is live: the first turn sends it.
            let (result, events) = run(&mut agent, "Hello.").await;
            result.unwrap_or_else(|error| panic!("{context}: the first turn completes: {error}"));
            assert_eq!(
                request_reports(&events),
                [fixture.resolution(level)],
                "{context}"
            );
            let sent = stub.recorded();
            assert_eq!(sent.len(), 1, "{context}");
            fixture.assert_requests(&sent, level);

            client.arm();
            let refusal = refused_run(&mut agent, &context).await;
            let expected = match declared {
                // No route is reported: nothing states the level's support.
                None => {
                    let mut expected = expected_refusal(
                        &fixture,
                        level,
                        ReasoningEffortRefusalReason::SupportedLevelsUnknown,
                        None,
                        None,
                    );
                    expected.route = None;
                    expected
                }
                // The operator now declares the other levels only.
                Some(remaining) => expected_refusal(
                    &fixture,
                    level,
                    ReasoningEffortRefusalReason::UnsupportedLevel,
                    Some(remaining),
                    Some(fixture.facts),
                ),
            };
            assert_eq!(refusal, expected, "{context}");
            assert_eq!(
                stub.recorded().len(),
                1,
                "{context}: nothing is sent for the refused turn"
            );
        }
    }
}
// ---------------------------------------------------------------------------
// A device sign-in resolved through the real Copilot runtime (scripted HTTP)
// ---------------------------------------------------------------------------

/// The clock the resolver environment reads; a row moves it.
#[derive(Clone)]
struct RowClock {
    base: chrono::DateTime<chrono::Utc>,
    offset_seconds: Arc<std::sync::atomic::AtomicI64>,
}

impl RowClock {
    fn new() -> Self {
        Self {
            base: chrono::Utc::now(),
            offset_seconds: Arc::new(std::sync::atomic::AtomicI64::new(0)),
        }
    }

    fn at(&self, seconds: i64) -> chrono::DateTime<chrono::Utc> {
        self.base + chrono::Duration::seconds(seconds)
    }

    fn set(&self, seconds: i64) {
        self.offset_seconds.store(seconds, Ordering::SeqCst);
    }

    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.at(self.offset_seconds.load(Ordering::SeqCst))
    }
}

/// Let work the code under test started in the background run until `done`
/// holds.
async fn settle(done: impl Fn() -> bool) {
    for _ in 0..10_000 {
        if done() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the background work did not settle");
}

/// The whole data a caller receives when a strict level `high` is refused on
/// `model` over a Copilot device sign-in that needs a new one: the kind, the
/// advisory `retryable`, and the refusal with its cause. The one place the
/// row below builds its expected document; it holds no member that names an
/// account, a token or a time.
fn told_to_sign_in_again_document(model: &str) -> Value {
    json!({
        "kind": "reasoning_effort_refused",
        "retryable": false,
        "reasoning_effort_refusal": {
            "requested": "high",
            "provider": "openai",
            "model": model,
            "route": {"backend": "copilot", "api": "responses"},
            "reason": "supported_levels_unavailable",
            "supported": null,
            "facts": null,
            "cause": "new_sign_in_required",
        },
    })
}

/// A live Copilot session on a device sign-in whose account never loaded its
/// model list, and whose later listings ask for an account action: the
/// sign-in then needs a new one while the account holds no list. A run that
/// carries a strict level is refused as a list that is not loaded, and the
/// refusal the caller receives names the cause, a new sign-in, with no time
/// and `retryable` false.
///
/// Everything between the scripted HTTP answers and the refusal is the
/// product's own: the Copilot runtime's resolution of the stored sign-in,
/// its routed client, the adapter, the agent's run-start judgment and the
/// session error's data. Nothing is sent to a provider.
#[tokio::test]
async fn a_live_session_on_an_account_without_a_list_is_told_to_sign_in_again() {
    use meerkat_copilot::CopilotScriptedAnswer;
    use meerkat_core::auth::{
        PersistedAuthMode, PersistedTokens, ProviderAuthPersistence, TokenKey, TokenStore,
    };
    use meerkat_core::provider_matrix::openai::OpenAiAuthMethod;
    use meerkat_llm_core::provider_runtime::binding::ResolvedTextTarget;
    use meerkat_llm_core::provider_runtime::runtime::ProviderRuntime;
    use meerkat_llm_core::provider_runtime::{ProviderRuntimeCatalog, ResolverEnvironment};

    let clock = RowClock::new();
    let token = |name: &str| CopilotScriptedAnswer {
        status: 200,
        body: json!({
            "token": name,
            "expires_at": clock.at(3600).timestamp(),
            "refresh_in": 1800,
            "endpoints": {"api": "https://copilot.example.test"}
        }),
    };
    let unavailable = || CopilotScriptedAnswer {
        status: 503,
        body: json!({"message": "temporary"}),
    };
    let needs_an_account_action = || CopilotScriptedAnswer {
        status: 403,
        body: json!({
            "message": "Copilot access needs an action on the account",
            "error_details": {"notification_id": "copilot_account_action"}
        }),
    };
    let (runtime, requests) =
        meerkat_copilot::CopilotRuntime::with_scripted_answers_for_tests(vec![
            token("derived-one"),
            // The first listing fails, and so does its one immediate retry.
            unavailable(),
            unavailable(),
            // The listing that is due 30 s later, and the next mint's.
            needs_an_account_action(),
            token("derived-two"),
            needs_an_account_action(),
        ]);
    let runtime = Arc::new(runtime);

    // The stored device sign-in, published to an auth lease.
    let identity =
        meerkat_core::AuthCredentialIdentity::Account(meerkat_core::CredentialAccountRef {
            realm: meerkat_core::RealmId::global(),
            account: meerkat_core::CredentialAccountId::parse("github_copilot_no_list")
                .expect("valid account"),
        });
    let auth_binding = meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::global(),
        binding: meerkat_core::BindingId::parse("copilot_openai").expect("valid binding"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    };
    let backend = meerkat_core::BackendProfile {
        id: "copilot".to_string(),
        provider: Provider::OpenAI,
        backend_kind: OpenAiBackendKind::Copilot.as_str().to_string(),
        base_url: None,
        options: Value::Null,
        server: None,
    };
    let auth = meerkat_core::AuthProfile {
        id: "copilot".to_string(),
        provider: Provider::OpenAI,
        auth_method: OpenAiAuthMethod::GitHubCopilotOauth.as_str().to_string(),
        source: meerkat_core::CredentialSourceSpec::ManagedStore,
        constraints: Default::default(),
        metadata_defaults: Default::default(),
    };
    let binding = ProviderRuntimeCatalog::validate_binding_with_credential_identity(
        &auth_binding,
        identity.clone(),
        &backend,
        &auth,
        &meerkat_core::BindingPolicy::default(),
    )
    .expect("a valid Copilot binding");
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let auth_lease = machine.generated_auth_lease_handle();
    let store = Arc::new(meerkat_providers::auth_store::EphemeralTokenStore::new());
    let persistence = ProviderAuthPersistence::new(
        store.clone(),
        Arc::new(meerkat_providers::auth_store::InMemoryCoordinator::new()),
    );
    let tokens = PersistedTokens {
        auth_mode: PersistedAuthMode::GithubCopilotOauth,
        primary_secret: Some(format!("{}-{}-{}", "stub", "source", "token")),
        refresh_token: None,
        id_token: None,
        expires_at: None,
        last_refresh: Some(chrono::Utc::now()),
        scopes: vec!["read:user".to_string()],
        account_id: None,
        metadata: Value::Null,
    };
    let transition = meerkat_core::publish_token_lifecycle_acquired_for_identity(
        &auth_lease,
        &identity,
        &tokens,
    )
    .expect("the sign-in is published to the lease");
    let key = TokenKey::from_credential_identity(&identity);
    let marked =
        meerkat_core::mark_tokens_lifecycle_published_for_transition(&key, &tokens, &transition)
            .expect("the stored sign-in carries its publication");
    store
        .save(&meerkat_core::AdmissionGuard::none(), &key, &marked)
        .await
        .expect("the sign-in is stored");
    let mut env = ResolverEnvironment::testing()
        .with_provider_auth_persistence(persistence)
        .with_auth_lease_handle(auth_lease.clone());
    let env_clock = clock.clone();
    env.now = Arc::new(move || env_clock.now());
    let phase = || {
        auth_lease
            .snapshot(&meerkat_core::handles::LeaseKey::from_credential_identity(
                &identity,
            ))
            .phase
    };

    // The session's text client, resolved and built as an agent build does.
    let config = Config::default();
    let (model, _) = catalog_model(Provider::OpenAI, |_| true);
    Param::CopilotResponses.report_cell(
        "a_live_session_on_an_account_without_a_list_is_told_to_sign_in_again",
        &model,
        EffortLevel::High,
    );
    let provider_runtime =
        meerkat_openai::OpenAiProviderRuntime::with_copilot(Arc::clone(&runtime));
    let connection = provider_runtime
        .resolve_binding(&binding, &env)
        .await
        .expect("the device sign-in resolves while its first listing fails");
    assert_eq!(requests.count(), 3, "one mint, two failed listings");
    let llm_identity = meerkat_core::SessionLlmIdentity {
        model: model.clone(),
        provider: Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: Some(auth_binding.clone()),
    };
    let profile = meerkat_core::ModelRegistry::from_config(&config, meerkat_models::canonical())
        .expect("registry")
        .profile_witness_for_provider(Provider::OpenAI, &model)
        .expect("the registry defines the model");
    let target = ResolvedTextTarget::new(llm_identity, profile, connection)
        .expect("the target names one provider");
    let client = provider_runtime
        .build_text_client(target)
        .unwrap_or_else(|error| panic!("the session's text client builds: {error}"));
    let stated_now = || client.reasoning_route().map(|observed| observed.account);
    assert_eq!(
        stated_now(),
        Some(meerkat_core::AccountLevelStatement::ListUnavailable),
        "the account serves on its token with no list"
    );

    // The listing is due again (30 s after it failed). Preparing the
    // session's credential starts it off the request path; it asks for an
    // account action, which refuses the token. The next preparation mints,
    // and that mint's listing asks again: the sign-in needs a new one.
    clock.set(31);
    client
        .prepare_controller_credential()
        .await
        .expect("the token is fresh");
    settle(|| requests.count() >= 4).await;
    let refused = client.prepare_controller_credential().await;
    assert!(
        refused.is_err(),
        "the mint whose listing asks for an account action fails"
    );
    // The witnesses of the scene: the listing's own answers, not the row,
    // marked the sign-in; the account still holds no list.
    assert_eq!(
        phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired)
    );
    assert_eq!(
        requests.count(),
        6,
        "one more listing, one mint, its listing"
    );
    assert_eq!(
        stated_now(),
        Some(meerkat_core::AccountLevelStatement::ListUnavailable)
    );

    // A run of the session at a strict level.
    let factory = AgentFactory::new(".rkat/sessions");
    let llm = Arc::new(
        factory
            .build_llm_adapter_with_events(Arc::clone(&client), model.clone(), None)
            .await,
    );
    let session_store = Arc::new(
        factory
            .build_store_adapter(Arc::new(TestSessionStore::new()))
            .await,
    );
    let tools: Arc<dyn AgentToolDispatcher> = Arc::new(NoTools);
    let built = AgentBuilder::new()
        .with_config(config.clone())
        .model(model.clone())
        .max_tokens_per_turn(256)
        .retry_policy(RetryPolicy {
            max_retries: 2,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            ..RetryPolicy::default()
        })
        .provider_params(level_params(EffortLevel::High))
        .build(llm, tools, session_store)
        .await;
    let refusal = match built {
        Err(BuildAgentError::ReasoningEffortRefused(refusal)) => *refusal,
        Err(other) => panic!("expected the typed refusal, got {other}"),
        Ok(mut agent) => refused_run(&mut agent, "an account without a list").await,
    };

    // What the caller receives: the session error's data, as every door
    // sends it.
    let data = meerkat_core::SessionError::Agent(AgentError::ReasoningEffortRefused(Box::new(
        refusal.clone(),
    )))
    .structured_data()
    .expect("a refused level has structured data");
    println!("data the caller receives: {data}");
    assert_eq!(
        refusal.reason,
        ReasoningEffortRefusalReason::SupportedLevelsUnavailable
    );
    assert_eq!(
        data["reasoning_effort_refusal"]["route"],
        json!({"backend": "copilot", "api": "responses"})
    );
    assert_eq!(
        data["reasoning_effort_refusal"]["cause"],
        json!("new_sign_in_required"),
        "the refusal names the new sign-in: {data}"
    );
    assert!(
        data["reasoning_effort_refusal"].get("not_before").is_none(),
        "a new sign-in has no time: {data}"
    );
    assert_eq!(
        data["retryable"],
        json!(false),
        "asking again cannot succeed before a new sign-in: {data}"
    );
    // The whole document, member for member: a member the expected document
    // lacks (an account identifier, a token, a time) fails here.
    assert_eq!(
        data,
        told_to_sign_in_again_document(&model),
        "the data the caller receives, whole"
    );
    assert_eq!(requests.count(), 6, "the judgment adds no request");
    assert_eq!(
        phase(),
        Some(meerkat_core::handles::AuthLeasePhase::ReauthRequired)
    );
}
