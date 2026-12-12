//! `session/*` method handlers.

use std::collections::BTreeMap;
use std::sync::Arc;

use meerkat::AgentBuildConfig;
use meerkat_contracts::SkillsParams;
use meerkat_contracts::{EventReplayScope, EventsListSinceParams, ExportAtifParams};
// RPC-surface request/response types now live in meerkat-contracts (single
// source of truth, schema-emitted); the handlers consume them directly and
// re-export them so existing `handlers::session::*` paths keep resolving.
pub use meerkat_contracts::wire::{
    ArchiveSessionParams, DeferredCreateResult, InjectSystemContextParams,
    InjectSystemContextResult, ListSessionsParams, ListSessionsResult, ReadSessionHistoryParams,
    ReadSessionParams,
};
use meerkat_core::EventEnvelope;
use meerkat_core::event::AgentEvent;
use meerkat_core::event::EventSourceIdentity;
use meerkat_core::service::SessionQuery;
use meerkat_core::skills::{SkillKey, SkillRef};
use meerkat_core::{
    BudgetLimits, ContentInput, HookRunOverrides, OutputSchema, Provider, ToolCategoryOverride,
    ToolFilter,
};
use meerkat_runtime::SessionServiceRuntimeExt;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tokio::sync::mpsc;

use super::skills::reject_retired_skill_references;
use super::{RpcResponseExt, parse_params, parse_session_id_for_runtime};
use crate::NOTIFICATION_CHANNEL_CAPACITY;
use crate::error;
use crate::protocol::{RpcId, RpcResponse, bounded_collection_limit, bounded_collection_offset};
use crate::router::NotificationSink;
use crate::session_runtime::SessionRuntime;
use meerkat::surface::RequestContext;

// ---------------------------------------------------------------------------
// Param types
// ---------------------------------------------------------------------------

/// Replay-work bound on one `session/export_atif` request.
///
/// This counts events, and events are not the unit the response costs: measured
/// against real durable logs ~95% of events are streaming deltas carrying ~7
/// bytes of retained text each, while a non-delta event retains ~1,672, a ratio
/// that varies by two orders of magnitude with content mix. So this bound is
/// what guards a pathological all-delta log, where half a million events still
/// fold into a small document; the accumulated-byte bound below is what guards a
/// tool-heavy one, where the document outgrows the response long before the
/// event count does.
pub const ATIF_EXPORT_MAX_EVENTS: usize = 500_000;

/// Bounds one export replay. Both bounds are parameters of the operation rather
/// than constants buried in the replay loop, so each refusal is reachable
/// without a half-million-event fixture.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtifExportBounds {
    /// Events this replay may read.
    pub max_events: usize,
    /// Retained document bytes this replay may accumulate. The wire path sets
    /// this to the outbound message limit, which is the size the finished
    /// response is admitted against anyway.
    pub max_retained_bytes: usize,
}

impl AtifExportBounds {
    /// The bounds the wire path serves `session/export_atif` under.
    pub fn host_default() -> Self {
        Self {
            max_events: ATIF_EXPORT_MAX_EVENTS,
            max_retained_bytes: crate::protocol::RPC_OUTBOUND_MAX_MESSAGE_BYTES,
        }
    }
}

/// One export replay passed a bound. Crate-internal: each refusal reaches
/// callers as a wire code and message, not as a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AtifExportRefusal {
    /// The durable log holds more events than one response may replay. A
    /// property of the request, so it answers as a param rejection.
    TooManyEvents { limit: usize },
    /// The document the fold has already accumulated cannot be delivered. A
    /// property of the response, so it answers the way outbound admission
    /// answers an oversized result, only before the rest of the log is folded.
    ResultTooLarge { limit: usize, accumulated: usize },
}

impl AtifExportRefusal {
    fn error_code(&self) -> i32 {
        match self {
            Self::TooManyEvents { .. } => error::INVALID_PARAMS,
            Self::ResultTooLarge { .. } => error::BUDGET_EXHAUSTED,
        }
    }
}

impl std::fmt::Display for AtifExportRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyEvents { limit } => write!(
                f,
                "session_id names a session whose durable event log exceeds the \
                 {limit}-event bound for a single session/export_atif response; \
                 page the log with events/list_since, or export it to a file \
                 with `rkat session export-atif`"
            ),
            Self::ResultTooLarge { limit, accumulated } => write!(
                f,
                "session_id names a session whose exported trajectory passed the \
                 {limit}-byte outbound response limit after {accumulated} bytes \
                 of retained content, so the finished document could not be \
                 delivered; page the log with events/list_since, or export it to \
                 a file with `rkat session export-atif`"
            ),
        }
    }
}

/// Budget for one export replay: the only place the export bounds are applied.
struct AtifExportBudget {
    bounds: AtifExportBounds,
    consumed_events: usize,
}

impl AtifExportBudget {
    fn new(bounds: AtifExportBounds) -> Self {
        Self {
            bounds,
            consumed_events: 0,
        }
    }

    fn admit_events(&mut self, events: usize) -> Result<(), AtifExportRefusal> {
        self.consumed_events = self.consumed_events.saturating_add(events);
        if self.consumed_events > self.bounds.max_events {
            return Err(AtifExportRefusal::TooManyEvents {
                limit: self.bounds.max_events,
            });
        }
        Ok(())
    }

    /// Admit the document folded so far. `retained_bytes` is a lower bound on
    /// the serialized document, so passing this bound proves the finished
    /// response would be refused by outbound admission: refusing here is the
    /// same answer, before the rest of the log is folded into memory.
    fn admit_document(&mut self, retained_bytes: usize) -> Result<(), AtifExportRefusal> {
        if retained_bytes > self.bounds.max_retained_bytes {
            return Err(AtifExportRefusal::ResultTooLarge {
                limit: self.bounds.max_retained_bytes,
                accumulated: retained_bytes,
            });
        }
        Ok(())
    }
}

/// Export the currently projected event replay evidence as an ATIF trajectory
/// under this host's replay bounds.
pub async fn handle_export_atif(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    handle_export_atif_bounded(id, params, runtime, AtifExportBounds::host_default()).await
}

/// Export under explicit replay bounds. Test-facing: the wire path is
/// `handle_export_atif`, which supplies the host bounds.
#[doc(hidden)]
pub async fn handle_export_atif_bounded(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
    bounds: AtifExportBounds,
) -> RpcResponse {
    let params: ExportAtifParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(session_id) => session_id,
        Err(response) => return response,
    };
    let scope = EventReplayScope::Session {
        session_id: session_id.clone(),
    };
    let mut cursor = None;
    // The trajectory is folded page by page: a large durable log is never
    // materialized as a second in-memory copy of itself.
    let mut trajectory =
        meerkat_atif::TrajectoryBuilder::new().with_session_id(session_id.to_string());
    let mut budget = AtifExportBudget::new(bounds);
    loop {
        let page = match runtime
            .event_list_since(EventsListSinceParams {
                scope: scope.clone(),
                cursor,
                limit: Some(512),
            })
            .await
        {
            Ok(Some(page)) => page,
            // No durable replay projection is installed on this host. The
            // session's existence is not in question here, so this must not
            // masquerade as a missing session.
            Ok(None) => {
                return RpcResponse::error(
                    id,
                    crate::error::INVALID_REQUEST,
                    "event replay is not enabled for this runtime host",
                );
            }
            Err(error) => return RpcResponse::from_error(id, error),
        };
        let page_events = page.events;
        let has_more = page.has_more;
        let next_cursor = page_events
            .last()
            .map(|event| event.cursor.clone())
            .or_else(|| (!has_more).then_some(page.latest_cursor.clone()));
        if has_more && next_cursor.is_none() {
            return RpcResponse::error(
                id,
                crate::error::INTERNAL_ERROR,
                "durable event replay made no progress",
            );
        }
        cursor = next_cursor;
        if let Err(refusal) = budget.admit_events(page_events.len()) {
            return RpcResponse::error(id, refusal.error_code(), refusal.to_string());
        }
        for event in page_events {
            let mut envelope = EventEnvelope::new_with_source(
                EventSourceIdentity::session(session_id.clone()),
                event.cursor.sequence,
                event.mob_id,
                event.event,
            );
            envelope.timestamp_ms = event.timestamp_ms;
            if let Err(error) = trajectory.push(&envelope) {
                return RpcResponse::error(id, crate::error::INTERNAL_ERROR, error.to_string());
            }
        }
        // Checked per page, so an undeliverable document is refused while the
        // fold still holds one page of it rather than all of it.
        if let Err(refusal) = budget.admit_document(trajectory.retained_bytes()) {
            return RpcResponse::error(id, refusal.error_code(), refusal.to_string());
        }
        if !has_more {
            break;
        }
    }
    let model_name = match params.model_name {
        Some(model) => Some(model),
        None => match runtime.read_session_rich(&session_id).await {
            Ok(info) => info.map(|info| info.model),
            Err(error) => return RpcResponse::from_error(id, error),
        },
    };
    RpcResponse::success(
        id,
        trajectory.finish(meerkat_atif::Agent {
            name: params.agent_name.unwrap_or_else(|| "meerkat".to_string()),
            version: params
                .agent_version
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            model_name,
            tool_definitions: None,
            extra: None,
        }),
    )
}

fn parse_provider_param(provider: &str) -> Result<Provider, String> {
    Provider::parse_strict(provider).ok_or_else(|| {
        format!(
            "unknown provider '{provider}' (expected anthropic, openai, gemini, or self_hosted)"
        )
    })
}

/// Resolve a session's model for a session of `realm`: the realm whose
/// chain the build walks for the session's auth binding when the request
/// names none (`None` reads the reserved `global` realm).
fn resolve_rpc_create_session_model(
    config: &meerkat_core::Config,
    model: Option<String>,
    provider: Option<Provider>,
    auth_binding: Option<meerkat_core::AuthBindingRef>,
    realm: Option<&meerkat_core::RealmId>,
) -> Result<meerkat::CreateSessionModelResolution, meerkat::CreateSessionModelResolutionError> {
    meerkat::resolve_create_session_model_in_realm(
        config,
        meerkat::CreateSessionModelResolutionRequest {
            model,
            provider,
            auth_binding,
        },
        realm,
    )
}

/// Resolve a create's model for a session of this runtime's realm.
fn resolve_rpc_create_session_model_for_runtime(
    runtime: &crate::session_runtime::SessionRuntime,
    config: &meerkat_core::Config,
    model: Option<String>,
    provider: Option<Provider>,
    auth_binding: Option<meerkat_core::AuthBindingRef>,
) -> Result<meerkat::CreateSessionModelResolution, meerkat::CreateSessionModelResolutionError> {
    resolve_rpc_create_session_model(
        config,
        model,
        provider,
        auth_binding,
        runtime.realm_id().as_ref(),
    )
}

fn create_session_model_resolution_error_code(
    error: &meerkat::CreateSessionModelResolutionError,
) -> i32 {
    if error.is_configuration_fault() {
        error::INTERNAL_ERROR
    } else {
        error::INVALID_PARAMS
    }
}

/// Controls whether the first turn runs immediately on session creation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InitialTurn {
    /// Run the first turn immediately (default).
    #[default]
    RunImmediately,
    /// Create the session but defer the first turn.
    Deferred,
}

/// Parameters for `session/create`.
///
/// Mirrors the fields of [`AgentBuildConfig`] that are relevant for session
/// creation via the JSON-RPC surface. Optional fields default to `None`/`false`
/// so callers only need to provide `prompt`.
#[derive(Debug, Deserialize)]
pub struct CreateSessionParams {
    pub prompt: ContentInput,
    /// Host-attached injected context for the first turn. Each entry
    /// materializes as a separate typed injected-context user-channel
    /// message immediately before the first turn's user message, in order.
    /// Injected context is excluded from semantic-memory indexing.
    #[serde(default)]
    pub injected_context: Option<Vec<ContentInput>>,
    /// Request-only host context for the immediate first turn.
    #[serde(default)]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    /// `false`: the immediate first turn's events are not written as
    /// `session/event` notifications, as on `turn/start`. Absent or `true`
    /// keeps them; a deferred create runs no turn and ignores it. Since 0.9.5;
    /// an older server ignores the field.
    #[serde(default)]
    pub session_events: Option<bool>,
    /// Controls whether the first turn runs immediately or is deferred.
    /// Defaults to `run_immediately` when absent.
    #[serde(default)]
    pub initial_turn: Option<InitialTurn>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub system_prompt: meerkat::SystemPromptOverride,
    /// JSON schema for structured output extraction (wrapper or raw schema).
    #[serde(default)]
    pub output_schema: Option<serde_json::Value>,
    /// Max retries for structured output validation (default: 2).
    #[serde(default)]
    pub structured_output_retries: Option<u32>,
    /// Run-scoped hook overrides.
    #[serde(default)]
    pub hooks_override: Option<HookRunOverrides>,
    /// Enable built-in tools. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_builtins: Option<bool>,
    /// Enable shell tool. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_shell: Option<bool>,
    /// Keep the agent alive after the initial turn (enables comms drain loop).
    #[serde(default)]
    pub keep_alive: bool,
    /// Agent name for comms (required when keep_alive is true).
    #[serde(default)]
    pub comms_name: Option<String>,
    /// Friendly metadata for peer discovery (description, labels).
    #[serde(default)]
    pub peer_meta: Option<meerkat_core::PeerMeta>,
    /// Enable semantic memory. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_memory: Option<bool>,
    /// Enable schedule tools. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_schedule: Option<bool>,
    /// Enable mob tools. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_mob: Option<bool>,
    /// Enable Meerkat-owned fallback web search. Omit to keep hidden.
    #[serde(default)]
    pub enable_web_search: Option<bool>,
    /// Optional session-local tool visibility filter.
    #[serde(default)]
    pub tool_filter: Option<ToolFilter>,
    /// Scoped tool grant gate: built-in tool families and tool names the
    /// session mounts hidden and refuses at dispatch until a live
    /// `tool_grants/grant` opens them. The session records it, and a gate no
    /// grant could honour (an unknown or disabled family, a name nothing
    /// mounts) refuses the build with typed invalid-params data.
    #[serde(default)]
    pub grant_gated_tools: Option<meerkat_contracts::WireGrantGatedTools>,
    /// Enable WorkGraph tools. Omit to use runtime defaults.
    #[serde(default)]
    pub enable_workgraph: Option<bool>,
    /// Explicit budget limits for this session.
    #[serde(default)]
    pub budget_limits: Option<BudgetLimits>,
    /// Provider-specific parameters (e.g., thinking config).
    #[serde(default)]
    pub provider_params: Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    /// The session's provider-neutral reasoning effort level: `none`,
    /// `minimal`, `low`, `medium`, `high`, `xhigh` or `max`. The same
    /// setting as `provider_params.reasoning_effort`; a request that gives
    /// both must give the same level.
    #[serde(default)]
    pub reasoning_effort: Option<meerkat_core::model_profile::capabilities::EffortLevel>,
    /// Override the realm-scoped auth binding for this session.
    #[serde(default)]
    pub auth_binding: Option<meerkat_contracts::wire::WireAuthBindingRef>,
    /// Structured skill keys to preload into the system prompt.
    #[serde(default)]
    pub preload_skills: Option<Vec<SkillKey>>,
    /// Skill IDs to resolve and inject for the first turn.
    #[serde(default)]
    pub skill_refs: Option<Vec<SkillRef>>,
    /// Retired legacy string refs. Kept only to return a typed ingress error
    /// when old clients send the field.
    #[serde(default, deserialize_with = "reject_retired_skill_references")]
    pub skill_references: Option<Vec<String>>,
    /// Key-value labels attached to the session for filtering and metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    /// Additional instruction sections appended to the system prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<String>>,
    /// Opaque application context passed to custom session builders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_context: Option<serde_json::Value>,
    /// Per-agent environment variables injected into shell tool subprocesses.
    /// Set by the application — never visible to the LLM.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_env: Option<std::collections::HashMap<String, String>>,
    /// External tool definitions provided by the client (callback tools).
    /// These are merged with globally registered tools at build time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_tools: Option<Vec<meerkat_core::ToolDef>>,
}

impl CreateSessionParams {
    /// The provider params the session's build seats: the request's params
    /// with its `reasoning_effort` level folded in by Core's one rule. A
    /// request that names the level twice with two different levels is
    /// refused with the rule's text.
    fn build_provider_params(
        &self,
    ) -> Result<Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>, String>
    {
        meerkat_core::resolve_build_provider_params(
            self.provider_params.as_ref(),
            self.reasoning_effort
                .map(meerkat_core::lifecycle::run_primitive::TurnMetadataOverride::Set),
        )
        .map_err(|error| error.to_string())
    }
}

fn canonical_skill_ids(
    _runtime: &SessionRuntime,
    skill_refs: Option<Vec<SkillRef>>,
) -> Result<Option<Vec<SkillKey>>, meerkat_core::skills::SkillError> {
    let params = SkillsParams {
        preload_skills: None,
        skill_refs,
    };
    Ok(params.canonical_skill_keys())
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

/// Result for `session/create` — uses canonical wire type from contracts.
pub type CreateSessionResult = meerkat_contracts::WireRunResult;

/// What `session/create` answers when it runs a first turn: the
/// [`CreateSessionResult`] and, beside it, the skills the session's build
/// left out, for a request that did not take its turn's events
/// (`session_events: false`). With nothing to say it is the
/// [`CreateSessionResult`]'s own JSON.
pub type CreateSessionAnswer = meerkat_contracts::WireRunAnswer;

/// Result for `session/read` — uses canonical wire type from contracts.
pub type ReadSessionResult = meerkat_contracts::WireSessionInfo;

/// Result for `session/history` — uses canonical wire type from contracts.
pub type ReadSessionHistoryResult = meerkat_contracts::WireSessionHistory;

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Handle `session/create`.
pub async fn handle_create(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
    notification_sink: &NotificationSink,
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
) -> RpcResponse {
    let params: CreateSessionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let callback_route = runtime.default_callback_route();
    create_session_with_params_on_route(
        id,
        params,
        runtime,
        notification_sink,
        runtime_adapter,
        request_context,
        callback_route,
    )
    .await
}

/// Handle `session/create` for a connection that owns `callback_route`: the
/// session's callback tools route to that connection only.
pub async fn handle_create_on_route(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
    notification_sink: &NotificationSink,
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
    callback_route: Option<crate::callback_dispatcher::CallbackRoute>,
) -> RpcResponse {
    let params: CreateSessionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    create_session_with_params_on_route(
        id,
        params,
        runtime,
        notification_sink,
        runtime_adapter,
        request_context,
        callback_route,
    )
    .await
}

/// Typed `session/create` entrypoint shared with identity-native callers
/// (`help/ask`). Takes a fully-formed [`CreateSessionParams`] so callers
/// route typed params without re-serializing through a hand-shaped JSON
/// payload (K17: handlers speak typed params/results only).
/// Create a session on the process-default callback route.
pub async fn create_session_with_params(
    id: Option<RpcId>,
    params: CreateSessionParams,
    runtime: Arc<SessionRuntime>,
    notification_sink: &NotificationSink,
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
) -> RpcResponse {
    let callback_route = runtime.default_callback_route();
    create_session_with_params_on_route(
        id,
        params,
        runtime,
        notification_sink,
        runtime_adapter,
        request_context,
        callback_route,
    )
    .await
}

/// Create a session whose callback tools are bound to `callback_route` (the
/// requesting connection's route). With no route the session has no
/// callback tools; it never borrows another connection's route.
pub async fn create_session_with_params_on_route(
    id: Option<RpcId>,
    params: CreateSessionParams,
    runtime: Arc<SessionRuntime>,
    notification_sink: &NotificationSink,
    runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
    callback_route: Option<crate::callback_dispatcher::CallbackRoute>,
) -> RpcResponse {
    create_session_with_params_on_route_and_configured_mcp(
        id,
        params,
        runtime,
        notification_sink,
        runtime_adapter,
        request_context,
        callback_route,
        Vec::new(),
        None,
    )
    .await
}

/// [`create_session_with_params_on_route`] for a trusted host composition
/// that carries `configured_mcp_servers` (full descriptors) into the
/// session's build, where each connects through the governed configured
/// entry, and `host_tools` (the help session's tools, with the launch tool
/// access policy that admits only them) as the session's external tools in
/// place of callback tools, marking the session as a help session. Never
/// taken from wire parameters.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_session_with_params_on_route_and_configured_mcp(
    id: Option<RpcId>,
    params: CreateSessionParams,
    runtime: Arc<SessionRuntime>,
    notification_sink: &NotificationSink,
    _runtime_adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    request_context: Option<RequestContext>,
    callback_route: Option<crate::callback_dispatcher::CallbackRoute>,
    configured_mcp_servers: Vec<meerkat_core::McpServerConfig>,
    host_tools: Option<(
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        meerkat_core::ops::ToolAccessPolicy,
    )>,
) -> RpcResponse {
    if let Err(err) = meerkat::surface::validate_public_peer_meta(params.peer_meta.as_ref()) {
        return RpcResponse::error(id, error::INVALID_PARAMS, err);
    }
    if let Err(err) = meerkat::surface::validate_public_surface_metadata(
        params.labels.as_ref(),
        params.app_context.as_ref(),
    ) {
        return RpcResponse::error(id, error::INVALID_PARAMS, err);
    }
    if request_context
        .as_ref()
        .is_some_and(RequestContext::cancel_already_requested)
    {
        return RpcResponse::error(
            id,
            error::REQUEST_CANCELLED,
            "request cancelled before start",
        );
    }
    let model_was_explicit = params.model.is_some();
    let provider_was_explicit = params.provider.is_some();
    let reasoning_effort_was_explicit = params.reasoning_effort.is_some();
    // The level has one home, the build's provider params: both spellings
    // of it must agree before anything is built.
    let provider_params = match params.build_provider_params() {
        Ok(provider_params) => provider_params,
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let auth_binding_was_explicit = params.auth_binding.is_some();
    let provider = match params
        .provider
        .as_deref()
        .map(parse_provider_param)
        .transpose()
    {
        Ok(provider) => provider,
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let effective_config = match runtime.effective_config().await {
        Ok(config) => config,
        Err(err) => return RpcResponse::from_error(id, err),
    };
    // Reconstruct server-owned binding provenance before the shared resolver;
    // clients carry only realm/binding/profile atoms.
    let auth_binding = params.auth_binding.clone().map(Into::into);
    let model_resolution = match resolve_rpc_create_session_model_for_runtime(
        &runtime,
        &effective_config,
        params.model.clone(),
        provider,
        auth_binding,
    ) {
        Ok(resolution) => resolution,
        Err(err) => {
            return RpcResponse::error(
                id,
                create_session_model_resolution_error_code(&err),
                err.to_string(),
            );
        }
    };
    let model_name = model_resolution.model;

    // Parse output schema if provided
    let output_schema = match params.output_schema {
        Some(schema) => match OutputSchema::from_json_value(schema) {
            Ok(os) => Some(os),
            Err(e) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("Invalid output_schema: {e}"),
                );
            }
        },
        None => None,
    };

    let mut build_config = AgentBuildConfig::new(model_name);
    build_config.provider = Some(model_resolution.provider);
    build_config.resume_override_mask.model = model_was_explicit;
    build_config.resume_override_mask.provider = provider_was_explicit;
    build_config.max_tokens = params.max_tokens;
    build_config.system_prompt = params.system_prompt;
    build_config.output_schema = output_schema;
    build_config.structured_output_retries = params.structured_output_retries;
    build_config.hooks_override = params.hooks_override.unwrap_or_default();
    build_config.override_builtins = ToolCategoryOverride::from_override(params.enable_builtins);
    build_config.override_shell = ToolCategoryOverride::from_override(params.enable_shell);
    build_config.keep_alive = params.keep_alive;
    build_config.comms_name = params.comms_name;
    build_config.peer_meta = params.peer_meta;
    build_config.override_memory = ToolCategoryOverride::from_override(params.enable_memory);
    build_config.override_schedule = ToolCategoryOverride::from_override(params.enable_schedule);
    build_config.override_workgraph = ToolCategoryOverride::from_override(params.enable_workgraph);
    build_config.apply_generated_create_only_mob_operator_access(
        ToolCategoryOverride::from_override(params.enable_mob),
    );
    build_config.override_web_search =
        ToolCategoryOverride::from_override(params.enable_web_search);
    if let Some(tool_filter) = params.tool_filter {
        // The typed tool filter is carried directly now (no string side
        // channel that could fail to serialize), so this is infallible.
        build_config.set_initial_tool_filter(tool_filter);
    }
    build_config.grant_gated_tools = params.grant_gated_tools.map(Into::into);
    // Mob tools factory — injected via FactoryAgentBuilder.default_mob_tools or
    // AgentFactory.mob_tools. No per-handler wiring needed; the factory resolves
    // it at build time.
    build_config.budget_limits = params.budget_limits;
    build_config.provider_params = provider_params;
    build_config.resume_override_mask.reasoning_effort = reasoning_effort_was_explicit;
    build_config.resume_override_mask.auth_binding = auth_binding_was_explicit;
    build_config.auth_binding = model_resolution.auth_binding;
    build_config.additional_instructions = params.additional_instructions;
    build_config.app_context = params.app_context;
    build_config.shell_env = params.shell_env;
    build_config.preload_skills = params.preload_skills;
    build_config.mcp_servers = configured_mcp_servers;

    // Wire callback tools backed by the live registered_tools list.
    // Tools added later via tools/register are picked up dynamically at each
    // turn boundary (via poll_external_updates). Per-session inline tools
    // (from params.external_tools) are held separately inside the dispatcher
    // and take precedence on name collision with globals.
    {
        let inline_tools: Vec<meerkat_core::ToolDef> = params
            .external_tools
            .unwrap_or_default()
            .into_iter()
            .map(|t| meerkat_core::ToolDef {
                provenance: Some(meerkat_core::types::ToolProvenance {
                    kind: meerkat_core::types::ToolSourceKind::Callback,
                    source_id: "callback".into(),
                    artifact: None,
                }),
                ..t
            })
            .collect();
        if let Some(route) = callback_route.as_ref() {
            let dispatcher: Arc<dyn meerkat_core::AgentToolDispatcher> =
                Arc::new(runtime.callback_tool_dispatcher_for_route(route, inline_tools));
            build_config.external_tools = Some(dispatcher);
        }
    }
    // Host tools are the session's whole tool set: it gets no live MCP
    // adapter either. Their launch policy admits only them, and the help
    // marker makes every rebuild of the session from storage refuse it.
    let live_mcp = host_tools.is_none();
    if let Some((host_tools, tool_access_policy)) = host_tools {
        build_config.external_tools = Some(host_tools);
        build_config.tool_access_policy = Some(tool_access_policy);
        let (key, value) = meerkat::help::help_session_metadata_entry();
        build_config.initial_metadata_entries.insert(key, value);
    }

    // Validate and canonicalize skill refs before creating a pending session.
    // This prevents invalid requests from consuming session slots.
    let skill_refs = match canonical_skill_ids(&runtime, params.skill_refs) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(
                id,
                error::INVALID_PARAMS,
                format!("Invalid skill_refs: {e}"),
            );
        }
    };

    // Create the session. When deferred, stash the prompt (and any injected
    // context) for the first turn; both materialize at promotion.
    let injected_context = params.injected_context.unwrap_or_default();
    if params.initial_turn == Some(InitialTurn::Deferred) && params.transient_turn_context.is_some()
    {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            "transient_turn_context requires an immediate runtime input and is not supported on deferred create",
        );
    }
    let initial_turn_overrides =
        params
            .transient_turn_context
            .clone()
            .map(
                |transient_turn_context| crate::handlers::turn::TurnOverrides {
                    transient_turn_context: Some(transient_turn_context),
                    ..Default::default()
                },
            );
    let (deferred_prompt, deferred_injected_context, injected_context) =
        if params.initial_turn == Some(InitialTurn::Deferred) {
            (Some(params.prompt.clone()), injected_context, Vec::new())
        } else {
            (None, Vec::new(), injected_context)
        };
    let created = if live_mcp {
        runtime
            .create_session(
                build_config,
                params.labels,
                deferred_prompt,
                deferred_injected_context,
            )
            .await
    } else {
        runtime
            .create_session_without_live_mcp(
                build_config,
                params.labels,
                deferred_prompt,
                deferred_injected_context,
            )
            .await
    };
    let session_id = match created {
        Ok(sid) => sid,
        Err(rpc_err) => {
            return RpcResponse::from_error(id, rpc_err);
        }
    };
    // Later recovery or live orchestration of this session rebuilds its
    // callback tools from this exact route.
    if let Some(route) = callback_route {
        runtime.bind_session_callback_route(session_id.clone(), route);
    }
    // The creating connection holds the session's session/event route: the
    // turns no request waits on write their copies to it, and to no other
    // connection.
    runtime.hold_session_event_route(session_id.clone(), notification_sink.clone());

    // Immediate creates need a live runtime loop before the first turn starts.
    // Deferred creates register on-demand through the session/* router entry
    // points; eagerly attaching here is redundant and can recurse through the
    // runtime control path before the pending session has ever been exercised.
    if params.initial_turn != Some(InitialTurn::Deferred)
        && let Err(error) = runtime.ensure_runtime_executor(&session_id).await
    {
        // The registration failure keeps its typed code and data.
        let mut error = error;
        error.message = match runtime.archive_session(&session_id).await {
            Ok(()) => format!("runtime executor registration failed: {}", error.message),
            Err(cleanup_error) => format!(
                "runtime executor registration failed: {}; staged session cleanup failed: {}",
                error.message, cleanup_error.message
            ),
        };
        return RpcResponse::from_error(id, error);
    }

    if let Some(context) = request_context.as_ref() {
        // The session is already durably discoverable at this point. A
        // cancelled create may leave it resumable; before admission there is
        // no exact input/run owned by this request to interrupt or roll back.
        if context.cancel_already_requested() {
            return RpcResponse::error(
                id,
                error::REQUEST_CANCELLED,
                "request cancelled before start",
            );
        }
    }

    // Deferred mode: return session ID without running a turn.
    if params.initial_turn == Some(InitialTurn::Deferred) {
        let result = DeferredCreateResult {
            session_id: session_id.to_string(),
            session_ref: runtime
                .realm_id()
                .map(|realm| meerkat_contracts::format_session_ref(&realm, &session_id)),
        };
        return RpcResponse::success(id, result);
    }

    // This create runs the session's first turn, and when that turn is
    // refused before a build it leaves no session
    // (`leave_no_session_for_a_refused_level`). The session is listed
    // meanwhile, so another request can be waiting for the turn's build:
    // it takes the session over only once this create has answered.
    let _session_held_for_this_create = runtime.hold_staged_session_for_create(&session_id);

    // Set up MCP lifecycle event forwarding. Agent execution events flow
    // through SessionRuntimeExecutor's own channel, not this one.
    let (mcp_event_tx, mut mcp_event_rx) =
        mpsc::channel::<EventEnvelope<AgentEvent>>(NOTIFICATION_CHANNEL_CAPACITY);
    let sink = notification_sink.clone();
    let sid_clone = session_id.clone();
    tokio::spawn(async move {
        while let Some(event) = mcp_event_rx.recv().await {
            sink.emit_event(&sid_clone, &event).await;
        }
    });

    // Start the initial turn — route through runtime for V9 consistency
    let session_events = params.session_events.unwrap_or(true);
    let answer = if params.keep_alive {
        // The create answers once its first turn has built the session,
        // and that turn runs on. A turn that ends before its session was
        // built (a refused scoped tool grant gate, for example) answers the
        // create as it answers an immediate create.
        let mut first_build = runtime.first_build_wait(&session_id);
        let (first_turn_tx, mut first_turn) = tokio::sync::oneshot::channel();
        let runtime_for_turn = Arc::clone(&runtime);
        let sid_for_turn = session_id.clone();
        let event_tx_for_turn = mcp_event_tx.clone();
        let prompt_for_turn = params.prompt.clone();
        let injected_context_for_turn = injected_context.clone();
        let skill_refs_for_turn = skill_refs.clone();
        let request_context_for_turn = request_context.clone();
        let initial_turn_overrides_for_turn = initial_turn_overrides.clone();
        let connection_for_turn = notification_sink.clone();
        tokio::spawn(async move {
            let result = runtime_for_turn
                .start_turn_via_runtime_on_connection(
                    &sid_for_turn,
                    prompt_for_turn,
                    injected_context_for_turn,
                    event_tx_for_turn,
                    skill_refs_for_turn,
                    None,
                    None,
                    initial_turn_overrides_for_turn,
                    request_context_for_turn,
                    Some(connection_for_turn),
                    session_events,
                )
                .await;
            // Once the session was built the create has answered, and a
            // failure of the turn is only logged.
            if let Err(Err(rpc_err)) = first_turn_tx.send(result) {
                log_unanswered_first_turn_failure(&sid_for_turn, &rpc_err);
            }
        });

        // The promotion signals a successful build before it hands the
        // turn's result on, so with `biased` polling a signalled build wins
        // whenever it happened. A result that reaches the create unsignalled
        // means no promotion signalled this create: an error (a build that
        // failed) is answered as an immediate create answers it, and a
        // success (a session some other path built) answers the placeholder.
        // The create answers for what the build left out as well: the first
        // turn's own answer, which would carry it, is read by no one. A
        // create that took its events reads the report there and its answer
        // writes no list; one that did not is written the list, and that
        // answer settles what the build owes, so that no turn's answer
        // names the skills a second time when the first turn fails.
        let skill_resolution_failures = tokio::select! {
            biased;
            () = first_build.built() => {
                // The create answers the build. A turn that already ended
                // left its result here unread: log a failure as the turn's
                // task would, and close the channel so that the task logs a
                // later one itself.
                first_turn.close();
                if let Ok(Err(rpc_err)) = first_turn.try_recv() {
                    log_unanswered_first_turn_failure(&session_id, &rpc_err);
                }
                if session_events {
                    Vec::new()
                } else {
                    runtime.settle_build_skill_resolution_failures(&session_id).await
                }
            }
            outcome = &mut first_turn => match outcome {
                // Built by some other path than a promotion.
                Ok(Ok(first_turn_answer)) => first_turn_answer.skill_resolution_failures,
                Ok(Err(rpc_err)) => {
                    return RpcResponse::from_error(
                        id,
                        leave_no_session_for_a_refused_level(&runtime, &session_id, rpc_err).await,
                    );
                }
                Err(_) => {
                    return RpcResponse::error(
                        id,
                        error::INTERNAL_ERROR,
                        format!("the first turn of session {session_id} ended without a result"),
                    );
                }
            },
        };

        crate::session_runtime::RuntimeTurnAnswer {
            result: meerkat_core::RunResult {
                reasoning_effort: None,
                text: String::new(),
                session_id: session_id.clone(),
                usage: Default::default(),
                turns: 0,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            },
            skill_resolution_failures,
        }
    } else {
        match runtime
            .start_turn_via_runtime_on_connection(
                &session_id,
                params.prompt,
                injected_context,
                mcp_event_tx,
                skill_refs,
                None,
                None,
                initial_turn_overrides,
                request_context.clone(),
                Some(notification_sink.clone()),
                session_events,
            )
            .await
        {
            Ok(answer) => answer,
            Err(rpc_err) => {
                return RpcResponse::from_error(
                    id,
                    leave_no_session_for_a_refused_level(&runtime, &session_id, rpc_err).await,
                );
            }
        }
    };

    // A request that took its first turn's events read the build's report
    // there; one that did not reads it beside the run result.
    let response: CreateSessionAnswer = answer.into_wire(runtime.realm_id(), session_events);
    RpcResponse::success(id, response)
}

/// The answer of a create whose first turn failed. A first turn refused for
/// the session's reasoning effort level before the session was built leaves
/// no session: the create staged the session with the level before any
/// build judged it, and the refusal names no session a caller could turn
/// to, so the staged session is archived with everything prepared for it,
/// as a create that fails before its first turn leaves none. Only a session
/// that was never built is removed: the same refusal can be raised inside
/// the turn, after the build accepted the level (the route's levels are
/// read again before each provider request), and a built session stays,
/// with its transcript. The refusal keeps its typed code and data. Any
/// other failure is answered as it is, and so is a deferred create's first
/// turn, which never comes here: that create has answered its session id,
/// and its session stays for a turn that names another level.
async fn leave_no_session_for_a_refused_level(
    runtime: &SessionRuntime,
    session_id: &meerkat_core::SessionId,
    mut rpc_err: crate::protocol::RpcError,
) -> crate::protocol::RpcError {
    let refused_for_its_level = rpc_err
        .data
        .as_ref()
        .and_then(meerkat_core::SessionError::reasoning_effort_refusal_from_data)
        .is_some();
    #[cfg(test)]
    if refused_for_its_level {
        runtime.wait_refused_create_removal_hook().await;
    }
    // Still staged: the refused build put the staged session back. Its id
    // is listed, so a request can have waited for that build; such a
    // request takes the session over only once this create has answered
    // (`SessionRuntime::hold_staged_session_for_create`).
    if refused_for_its_level
        && runtime.pending_session_exists(session_id).await
        && let Err(cleanup_error) = runtime.archive_session(session_id).await
    {
        rpc_err.message = format!(
            "{}; staged session cleanup failed: {}",
            rpc_err.message, cleanup_error.message
        );
    }
    rpc_err
}

/// Log a failure of a `keep_alive` create's first turn that the create does
/// not answer: it answered once that turn had built the session.
fn log_unanswered_first_turn_failure(
    session_id: &meerkat_core::SessionId,
    rpc_err: &crate::protocol::RpcError,
) {
    tracing::error!(
        session_id = %session_id,
        error = %rpc_err.code,
        "Host-mode session start failed: {}",
        rpc_err.message
    );
}

/// Handle `session/list`.
pub async fn handle_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    // All fields are optional, so missing params is fine.
    let list_params: ListSessionsParams = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(p) => p,
            Err(e) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("Invalid params: {e}"),
                );
            }
        },
        None => ListSessionsParams::default(),
    };

    let limit = match bounded_collection_limit(list_params.limit) {
        Ok(limit) => limit,
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let offset = match bounded_collection_offset(list_params.offset) {
        Ok(offset) => offset,
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let query = SessionQuery {
        labels: list_params.labels,
        limit: Some(limit),
        offset: Some(offset),
    };

    let summaries = match runtime.list_sessions_rich(query).await {
        Ok(s) => s,
        Err(err) => return RpcResponse::from_error(id, err),
    };
    let sessions: Vec<meerkat_contracts::WireSessionSummary> = summaries
        .into_iter()
        .map(|mut ws| {
            ws.session_ref = runtime
                .realm_id()
                .map(|realm| meerkat_contracts::format_session_ref(&realm, &ws.session_id));
            ws
        })
        .collect();

    let result = ListSessionsResult { sessions };
    RpcResponse::success(id, result)
}

/// Handle `session/read`.
pub async fn handle_read(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    let params: ReadSessionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };

    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(sid) => sid,
        Err(resp) => return resp,
    };

    match runtime.read_session_rich(&session_id).await {
        // Row #98: a store fault must NOT be reported as SESSION_NOT_FOUND.
        Ok(Some(mut info)) => {
            info.session_ref = runtime
                .realm_id()
                .map(|realm| meerkat_contracts::format_session_ref(&realm, &info.session_id));
            RpcResponse::success(id, info)
        }
        Ok(None) => RpcResponse::error(
            id,
            error::SESSION_NOT_FOUND,
            format!("Session not found: {session_id}"),
        ),
        Err(err) => RpcResponse::from_error(id, err),
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::items_after_test_module,
    clippy::unwrap_used
)]
mod tests {
    use super::{
        ATIF_EXPORT_MAX_EVENTS, AtifExportBounds, AtifExportBudget, AtifExportRefusal,
        CreateSessionResult, create_session_model_resolution_error_code,
        resolve_rpc_create_session_model, resolve_rpc_create_session_model_for_runtime,
    };
    use std::collections::BTreeMap;
    use std::sync::Arc;

    fn test_bounds(max_events: usize) -> AtifExportBounds {
        AtifExportBounds {
            max_events,
            max_retained_bytes: usize::MAX,
        }
    }

    /// The bounds the wire path serves under are the reviewed numbers. Both are
    /// pinned here because every other test interpolates them symbolically, so
    /// nothing else notices if a bound moves.
    #[test]
    fn atif_export_host_bounds_are_the_reviewed_numbers() {
        assert_eq!(ATIF_EXPORT_MAX_EVENTS, 500_000);
        assert_eq!(
            AtifExportBounds::host_default(),
            AtifExportBounds {
                max_events: 500_000,
                max_retained_bytes: 32 * 1024 * 1024,
            },
            "the byte bound is the outbound message limit the response is admitted against"
        );
    }

    #[test]
    fn atif_export_budget_admits_up_to_the_limit_and_refuses_past_it() {
        let mut budget = AtifExportBudget::new(test_bounds(4));
        assert!(budget.admit_events(3).is_ok());
        assert!(
            budget.admit_events(1).is_ok(),
            "the limit itself is admissible"
        );
        let refusal = budget
            .admit_events(1)
            .expect_err("one event past the limit must be refused");
        assert_eq!(refusal, AtifExportRefusal::TooManyEvents { limit: 4 });
    }

    #[test]
    fn atif_export_refusal_names_the_limit_and_points_at_pagination() {
        let refusal = AtifExportBudget::new(test_bounds(ATIF_EXPORT_MAX_EVENTS))
            .admit_events(ATIF_EXPORT_MAX_EVENTS + 1)
            .expect_err("one event past the export ceiling must be refused");
        assert_eq!(refusal.error_code(), super::error::INVALID_PARAMS);
        let message = refusal.to_string();
        assert!(
            message.contains(&ATIF_EXPORT_MAX_EVENTS.to_string()),
            "refusal must name the limit: {message}"
        );
        assert!(
            message.contains("events/list_since"),
            "refusal must point at durable replay pagination: {message}"
        );
        assert!(
            message.contains("session_id"),
            "refusal must name the offending param: {message}"
        );
    }

    /// The accumulated-document bound is what guards a tool-heavy log, where the
    /// event count is nowhere near its own bound.
    #[test]
    fn atif_export_budget_refuses_an_undeliverable_document_mid_fold() {
        let mut budget = AtifExportBudget::new(AtifExportBounds {
            max_events: ATIF_EXPORT_MAX_EVENTS,
            max_retained_bytes: 1_024,
        });
        assert!(budget.admit_events(8).is_ok());
        assert!(
            budget.admit_document(1_024).is_ok(),
            "the byte bound itself is admissible"
        );
        let refusal = budget
            .admit_document(1_025)
            .expect_err("a document past the response limit must be refused");
        assert_eq!(
            refusal,
            AtifExportRefusal::ResultTooLarge {
                limit: 1_024,
                accumulated: 1_025,
            }
        );
        assert_eq!(
            refusal.error_code(),
            super::error::BUDGET_EXHAUSTED,
            "an undeliverable result is the answer outbound admission gives"
        );
        let message = refusal.to_string();
        assert!(
            message.contains("1024") && message.contains("1025"),
            "refusal must name the limit it enforced and what it saw: {message}"
        );
        assert!(
            message.contains("rkat session export-atif"),
            "refusal must point at the unbounded file export: {message}"
        );
    }

    #[test]
    fn create_session_result_preserves_skill_diagnostics() {
        let run = meerkat_core::RunResult {
            reasoning_effort: None,
            text: "ok".to_string(),
            session_id: meerkat_core::SessionId::new(),
            usage: Default::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: Some(meerkat_core::skills::SkillRuntimeDiagnostics {
                source_health: meerkat_core::skills::SourceHealthSnapshot {
                    state: meerkat_core::skills::SourceHealthState::Degraded,
                    invalid_ratio: 0.2,
                    invalid_count: 1,
                    total_count: 5,
                    failure_streak: 3,
                    handshake_failed: false,
                },
                quarantined: vec![],
                collection_fault: None,
            }),
            run_usage: None,
            request_usage: Vec::new(),
        };
        let wire: CreateSessionResult = run.into();
        assert!(wire.skill_diagnostics.is_some());
        assert_eq!(
            wire.skill_diagnostics.as_ref().unwrap().source_health.state,
            meerkat_core::skills::SourceHealthState::Degraded
        );
    }

    #[test]
    fn create_session_params_deferred_deserialization() {
        use super::{CreateSessionParams, InitialTurn};

        // With initial_turn: "deferred"
        let json = serde_json::json!({
            "prompt": "hello",
            "initial_turn": "deferred"
        });
        let params: CreateSessionParams = serde_json::from_value(json).unwrap();
        assert_eq!(params.initial_turn, Some(InitialTurn::Deferred));

        // With initial_turn: "run_immediately"
        let json = serde_json::json!({
            "prompt": "hello",
            "initial_turn": "run_immediately"
        });
        let params: CreateSessionParams = serde_json::from_value(json).unwrap();
        assert_eq!(params.initial_turn, Some(InitialTurn::RunImmediately));

        // Without initial_turn (default)
        let json = serde_json::json!({"prompt": "hello"});
        let params: CreateSessionParams = serde_json::from_value(json).unwrap();
        assert_eq!(params.initial_turn, None);
    }

    #[test]
    fn create_session_params_accept_injected_context() {
        use super::CreateSessionParams;
        use meerkat_core::ContentInput;

        // Optional injected_context parses as a list of content inputs; an
        // absent field stays None (pre-existing wire shape unchanged).
        let json = serde_json::json!({
            "prompt": "hello",
            "injected_context": [
                "ambient one",
                [{"type": "text", "text": "ambient two"}]
            ]
        });
        let params: CreateSessionParams = serde_json::from_value(json).unwrap();
        let entries = params.injected_context.unwrap();
        assert_eq!(entries.len(), 2);
        assert!(matches!(&entries[0], ContentInput::Text(text) if text == "ambient one"));
        assert!(matches!(&entries[1], ContentInput::Blocks(blocks) if blocks.len() == 1));

        let json = serde_json::json!({"prompt": "hello"});
        let params: CreateSessionParams = serde_json::from_value(json).unwrap();
        assert!(params.injected_context.is_none());
    }

    /// `session/create` and `turn/start` read the Claude effort in either
    /// spelling: `xhigh`, as the model catalog advertises it, and `x_high`.
    #[test]
    fn session_create_and_turn_start_params_read_claude_xhigh_in_either_spelling() {
        use super::CreateSessionParams;
        use crate::handlers::turn::StartTurnParams;
        use meerkat_core::lifecycle::run_primitive::{
            AnthropicEffort, AnthropicProviderTag, ProviderParamsOverride, ProviderTag,
        };

        let is_claude_xhigh = |params: Option<ProviderParamsOverride>| {
            matches!(
                params.and_then(|params| params.provider_tag),
                Some(ProviderTag::Anthropic(AnthropicProviderTag {
                    effort: Some(AnthropicEffort::XHigh),
                    ..
                }))
            )
        };
        for spelling in ["xhigh", "x_high"] {
            let provider_params = serde_json::json!({
                "provider_tag": {"provider": "anthropic", "effort": spelling}
            });
            let create: CreateSessionParams = serde_json::from_value(serde_json::json!({
                "prompt": "hello",
                "provider_params": provider_params,
            }))
            .expect("session/create reads the Claude effort in either spelling");
            assert!(is_claude_xhigh(create.provider_params), "{spelling}");
            let turn: StartTurnParams = serde_json::from_value(serde_json::json!({
                "session_id": "test-id",
                "prompt": "hello",
                "provider_params": provider_params,
            }))
            .expect("turn/start reads the Claude effort in either spelling");
            assert!(
                is_claude_xhigh(turn.provider_params.and_then(|params| params.into_set())),
                "{spelling}"
            );
        }
    }

    /// `session/create` takes the provider-neutral `reasoning_effort` level
    /// as a parameter of its own, in the one spelling per level.
    #[test]
    fn session_create_reads_the_reasoning_effort_level() {
        use super::CreateSessionParams;

        let create: CreateSessionParams = serde_json::from_value(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "high",
        }))
        .expect("session/create reads a level");
        assert!(
            format!("{create:?}").contains("reasoning_effort: Some(High)"),
            "the level is read, not ignored: {create:?}"
        );

        let absent: CreateSessionParams =
            serde_json::from_value(serde_json::json!({"prompt": "hello"}))
                .expect("session/create without a level");
        assert!(
            format!("{absent:?}").contains("reasoning_effort: None"),
            "no level is named: {absent:?}"
        );

        for not_a_level in ["x_high", "extreme"] {
            let error = serde_json::from_value::<CreateSessionParams>(serde_json::json!({
                "prompt": "hello",
                "reasoning_effort": not_a_level,
            }))
            .expect_err("a word outside the level vocabulary is refused")
            .to_string();
            assert!(error.contains("`xhigh`"), "{not_a_level}: {error}");
        }
    }

    /// The level of `session/create` reaches the build inside its provider
    /// params, where every other surface puts it; the nested key is the same
    /// setting, and two different levels are refused.
    #[test]
    fn session_create_folds_the_level_into_the_build_params() {
        use super::CreateSessionParams;
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let build_params = |request: serde_json::Value| {
            serde_json::from_value::<CreateSessionParams>(request)
                .expect("session/create params")
                .build_provider_params()
        };
        let level_of = |request: serde_json::Value| {
            build_params(request)
                .expect("the level is folded")
                .and_then(|params| params.reasoning_effort)
        };
        assert_eq!(
            level_of(serde_json::json!({"prompt": "hello", "reasoning_effort": "high"})),
            Some(EffortLevel::High)
        );
        assert_eq!(
            level_of(serde_json::json!({
                "prompt": "hello",
                "provider_params": {"reasoning_effort": "low"},
            })),
            Some(EffortLevel::Low)
        );
        let both = build_params(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "xhigh",
            "provider_params": {"temperature": 0.2, "reasoning_effort": "xhigh"},
        }))
        .expect("the same level in both is accepted")
        .expect("params");
        assert_eq!(both.reasoning_effort, Some(EffortLevel::Xhigh));
        assert_eq!(both.temperature, Some(0.2));
        assert_eq!(
            build_params(serde_json::json!({"prompt": "hello"})),
            Ok(None)
        );

        let refused = build_params(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "high",
            "provider_params": {"reasoning_effort": "low"},
        }))
        .expect_err("two different levels are refused");
        assert_eq!(
            refused,
            "reasoning_effort is 'high' but provider_params.reasoning_effort is 'low': set one \
             of them, or the same level in both"
        );
    }

    #[test]
    fn create_session_provider_param_fails_closed_for_unknown_provider() {
        let err = super::parse_provider_param("provider-shaped-cache-key").unwrap_err();

        assert!(err.contains("unknown provider"));
        assert!(err.contains("provider-shaped-cache-key"));
    }

    /// A runtime in the realm `team`, whose only OpenAI binding is a GitHub
    /// Copilot route while the reserved `global` realm holds no route: a
    /// create that names no model takes the Copilot route's default, the
    /// model a create that names that route takes.
    #[tokio::test]
    async fn rpc_create_session_resolution_reads_the_runtime_realm() {
        let temp = tempfile::tempdir().unwrap();
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime = crate::session_runtime::SessionRuntime::new(
            meerkat::AgentFactory::new(temp.path().join("sessions")),
            meerkat_core::Config::default(),
            10,
            meerkat::PersistenceBundle::new(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                blob_store,
            )
            .expect("construct runtime authority"),
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        let team = meerkat_core::RealmId::parse("team").unwrap();
        runtime.set_realm_context(Some(team.clone()), None, None);

        let config = meerkat_core::Config::from_persisted_toml(
            r#"
[realm.team.backend.copilot_openai]
provider = "openai"
backend_kind = "copilot"
[realm.team.auth.copilot_openai]
provider = "openai"
auth_method = "github_copilot_token"
source = { kind = "env", env = "COPILOT_GITHUB_TOKEN", fallback = ["GH_TOKEN", "GITHUB_TOKEN"] }
[realm.team.binding.copilot_openai]
backend_profile = "copilot_openai"
auth_profile = "copilot_openai"
credential_account = "github_copilot"
"#,
        )
        .unwrap()
        .0;
        let named = resolve_rpc_create_session_model_for_runtime(
            &runtime,
            &config,
            None,
            None,
            Some(meerkat_core::AuthBindingRef {
                realm: team,
                binding: meerkat_core::BindingId::parse("copilot_openai").unwrap(),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            }),
        )
        .expect("a create that names the route resolves");
        assert_eq!(
            named.model,
            meerkat_models::openai_route_default_model(
                meerkat_core::provider_matrix::OpenAiBackendKind::Copilot
            )
        );
        let unnamed =
            resolve_rpc_create_session_model_for_runtime(&runtime, &config, None, None, None)
                .expect("a create that names nothing resolves");
        assert_eq!(unnamed.model, named.model);
        assert_eq!(unnamed.provider, meerkat_core::Provider::OpenAI);
        assert_eq!(unnamed.auth_binding, None);
    }

    /// A create on a runtime in the realm `team`, whose only OpenAI binding
    /// is a GitHub Copilot route while the reserved `global` realm holds no
    /// route, that names no model, no provider and no auth binding records
    /// the Copilot route's default, the model a create that names that route
    /// takes: the create handler resolves the model in the runtime's realm.
    /// The create is deferred, so the session is read as the handler staged
    /// it: no turn runs, nothing is built and no credential is resolved.
    #[tokio::test]
    async fn rpc_create_that_names_no_model_records_the_default_of_the_runtime_realm_route() {
        let temp = tempfile::tempdir().unwrap();
        let config = meerkat_core::Config::from_persisted_toml(
            r#"
[realm.team.backend.copilot_openai]
provider = "openai"
backend_kind = "copilot"
[realm.team.auth.copilot_openai]
provider = "openai"
auth_method = "github_copilot_token"
source = { kind = "env", env = "MEERKAT_ROW_ABSENT_COPILOT_TOKEN" }
[realm.team.binding.copilot_openai]
backend_profile = "copilot_openai"
auth_profile = "copilot_openai"
credential_account = "github_copilot"
"#,
        )
        .unwrap()
        .0;
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let runtime = crate::session_runtime::SessionRuntime::new(
            meerkat::AgentFactory::new(temp.path().join("sessions")),
            config.clone(),
            10,
            meerkat::PersistenceBundle::new(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                blob_store,
            )
            .expect("construct runtime authority"),
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        let team = meerkat_core::RealmId::parse("team").unwrap();
        runtime.set_realm_context(Some(team.clone()), None, None);
        // The handler resolves against the runtime's effective configuration:
        // the document of its config runtime.
        let config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
            meerkat_core::MemoryConfigStore::new(config.clone(), meerkat_models::canonical()),
        );
        runtime.set_config_runtime(Arc::new(meerkat_core::ConfigRuntime::new(
            config_store,
            temp.path().join("config_state.json"),
        )));
        let runtime = Arc::new(runtime);

        let request = serde_json::json!({"prompt": "hello", "initial_turn": "deferred"});
        let params: super::CreateSessionParams = serde_json::from_value(request).unwrap();
        let sink = crate::router::NotificationSink::noop();
        let runtime_adapter = runtime.runtime_adapter();
        let response = Box::pin(super::create_session_with_params(
            Some(crate::protocol::RpcId::Num(1)),
            params,
            Arc::clone(&runtime),
            &sink,
            &runtime_adapter,
            None,
        ))
        .await;
        assert!(
            response.error.is_none(),
            "the create is taken: {:?}",
            response.error
        );
        let result = response.result.as_ref().expect("the create's result");
        let created: super::DeferredCreateResult = serde_json::from_str(result.get()).unwrap();
        let session_id = meerkat_core::SessionId::parse(&created.session_id).unwrap();
        let recorded = runtime
            .read_session_rich(&session_id)
            .await
            .expect("read the new session")
            .expect("the new session is readable");

        assert_eq!(
            recorded.model,
            meerkat_models::openai_route_default_model(
                meerkat_core::provider_matrix::OpenAiBackendKind::Copilot
            ),
            "the session records the default of the route its realm serves it on"
        );
        let named = resolve_rpc_create_session_model_for_runtime(
            &runtime,
            &config,
            None,
            None,
            Some(meerkat_core::AuthBindingRef {
                realm: team,
                binding: meerkat_core::BindingId::parse("copilot_openai").unwrap(),
                profile: None,
                origin: meerkat_core::BindingOrigin::Configured,
            }),
        )
        .expect("a create that names the route resolves");
        assert_eq!(recorded.model, named.model);
    }

    /// No production source of this crate resolves a session's model outside
    /// the realm the session is built in. The facade's realm-taking resolver
    /// is called in one place, the wrapper `resolve_rpc_create_session_model`;
    /// the wrapper is called in one place, the realm helper
    /// `resolve_rpc_create_session_model_for_runtime`, which hands it the
    /// runtime's realm; and the helper is called in one place, the create
    /// handler. The facade's realm-less resolver, which reads the routes of
    /// the reserved `global` realm, is called in one place, the start of the
    /// governed host (`main.rs`), for a request that names its auth binding:
    /// such a request is resolved by that binding alone. A file's production
    /// text is its text without its inline test modules: each runs from a
    /// line at column 0 that is `#[cfg(test)]` or starts `#[cfg(all(test,`,
    /// through any further attribute lines and the `mod` line that opens a
    /// block, to the next line that is exactly `}`. Test files (`tests.rs`,
    /// `*_tests.rs`) and test directories (`tests`, `*_tests`) are not read.
    #[test]
    fn no_production_source_resolves_a_session_model_outside_the_runtime_realm() {
        /// The calls that resolve a session's model in one file's production text.
        #[derive(Debug, Default, PartialEq, Eq)]
        struct Calls {
            /// Calls of the facade's realm-less resolver.
            facade_realm_less: usize,
            /// Those of them whose request names no auth binding.
            facade_realm_less_naming_no_binding: usize,
            /// Calls of the facade's realm-taking resolver.
            facade_realm_taking: usize,
            /// Calls of the crate's wrapper.
            wrapper: usize,
            /// Calls of the crate's realm helper.
            helper: usize,
        }

        /// A file's text without its inline test modules.
        fn production_text(text: &str) -> String {
            let lines: Vec<&str> = text.lines().collect();
            let mut production = String::with_capacity(text.len());
            let mut at = 0;
            while at < lines.len() {
                let line = lines[at];
                if line == "#[cfg(test)]" || line.starts_with("#[cfg(all(test,") {
                    // The item's further attribute lines, then the item.
                    let mut item = at + 1;
                    while item < lines.len() && lines[item].starts_with(['#', ' ', ')']) {
                        item += 1;
                    }
                    if item < lines.len()
                        && lines[item].starts_with("mod ")
                        && lines[item].ends_with('{')
                    {
                        // An inline test module: on to the line after its end.
                        at = item + 1;
                        while at < lines.len() && lines[at] != "}" {
                            at += 1;
                        }
                        at += 1;
                        continue;
                    }
                }
                production.push_str(line);
                production.push('\n');
                at += 1;
            }
            production
        }

        /// The production text of every source file under `directory`.
        fn visit(directory: &std::path::Path, sources: &mut Vec<(std::path::PathBuf, String)>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if path.is_dir() {
                    if name != "tests" && !name.ends_with("_tests") {
                        visit(&path, sources);
                    }
                    continue;
                }
                if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                sources.push((path, production_text(&text)));
            }
        }

        // Each call is spelled in parts, so that this file holds a call only
        // where it makes one.
        let facade = "resolve_create_session_model";
        let wrapper = "resolve_rpc_create_session_model";
        let realm_less = [facade, "("].concat();
        let realm_taking = [facade, "_in_realm", "("].concat();
        let wrapper_use = [wrapper, "("].concat();
        let wrapper_definition = ["fn ", wrapper, "("].concat();
        let helper_use = [wrapper, "_for_runtime", "("].concat();
        let helper_definition = ["fn ", wrapper, "_for_runtime", "("].concat();

        // Read when the test runs: cargo and nextest (also from an archive)
        // set CARGO_MANIFEST_DIR for the test process, so an archived test
        // binary never carries the builder's path.
        let source = std::path::PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR")
                .expect("CARGO_MANIFEST_DIR is set for test processes"),
        )
        .join("src");
        let mut sources = Vec::new();
        visit(&source, &mut sources);
        let mut found = BTreeMap::new();
        for (file, production) in sources {
            let count = |needle: &str| production.matches(needle).count();
            // A realm-less call's own text runs to the end of its statement.
            let naming_no_binding = production
                .match_indices(realm_less.as_str())
                .filter(|(at, _)| {
                    let call = &production[*at..];
                    let call = call.split(';').next().unwrap_or(call);
                    !call.contains("auth_binding: Some(")
                })
                .count();
            let calls = Calls {
                facade_realm_less: count(realm_less.as_str()),
                facade_realm_less_naming_no_binding: naming_no_binding,
                facade_realm_taking: count(realm_taking.as_str()),
                wrapper: count(wrapper_use.as_str()) - count(wrapper_definition.as_str()),
                helper: count(helper_use.as_str()) - count(helper_definition.as_str()),
            };
            if calls != Calls::default() {
                found.insert(file, calls);
            }
        }

        let expected = BTreeMap::from([
            (
                source.join("handlers").join("session.rs"),
                Calls {
                    facade_realm_less: 0,
                    facade_realm_less_naming_no_binding: 0,
                    facade_realm_taking: 1,
                    wrapper: 1,
                    helper: 1,
                },
            ),
            (
                source.join("main.rs"),
                Calls {
                    facade_realm_less: 1,
                    facade_realm_less_naming_no_binding: 0,
                    facade_realm_taking: 0,
                    wrapper: 0,
                    helper: 0,
                },
            ),
        ]);
        assert_eq!(
            found, expected,
            "calls that resolve a session's model, by production source file: a session's model \
             is resolved through the realm helper, which hands the facade the realm the session \
             is built in; a new call site goes through the helper, and then the expected count \
             in this row moves; the realm-less resolver is called only for a request that names \
             its auth binding"
        );
    }

    fn inherited_gemini_binding() -> (meerkat_core::Config, meerkat_core::AuthBindingRef) {
        let mut config = meerkat_core::Config::default();
        let mut global = meerkat_core::RealmConfigSection::default();
        global.backend.insert(
            "google".to_string(),
            meerkat_core::BackendProfileConfig {
                provider: "gemini".to_string(),
                backend_kind: "google_code_assist".to_string(),
                base_url: None,
                options: serde_json::Value::Null,
                server: None,
            },
        );
        global.auth.insert(
            "oauth".to_string(),
            meerkat_core::AuthProfileConfig {
                provider: "gemini".to_string(),
                auth_method: "google_oauth".to_string(),
                source: meerkat_core::CredentialSourceSpec::ManagedStore,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        global.binding.insert(
            "primary".to_string(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "google".to_string(),
                auth_profile: "oauth".to_string(),
                credential_account: None,
                default_model: Some("gemini-3.1-flash-lite-preview".to_string()),
                policy: Default::default(),
                provider_default: true,
            },
        );
        config.realm.insert("global".to_string(), global);
        config.realm.insert(
            "dev".to_string(),
            meerkat_core::RealmConfigSection {
                parent: Some(meerkat_core::RealmId::global()),
                ..Default::default()
            },
        );
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("dev").expect("realm"),
            binding: meerkat_core::BindingId::parse("primary").expect("binding"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        (config, binding)
    }

    #[test]
    fn rpc_create_session_resolution_preserves_supported_config_pin() {
        let mut config = meerkat_core::Config::default();
        config.agent.model = "claude-opus-4-7".to_string();
        config.models.anthropic = "claude-sonnet-4-6".to_string();

        let resolved = resolve_rpc_create_session_model(&config, None, None, None, None)
            .expect("RPC lowers through shared resolver");
        assert_eq!(resolved.model, "claude-opus-4-7");
        assert_eq!(resolved.provider, meerkat_core::Provider::Anthropic);
    }

    #[test]
    fn rpc_create_session_resolution_preserves_inherited_binding_owner() {
        let (config, binding) = inherited_gemini_binding();
        let resolved = resolve_rpc_create_session_model(&config, None, None, Some(binding), None)
            .expect("RPC resolves inherited binding");

        assert_eq!(resolved.model, "gemini-3.1-flash-lite-preview");
        assert_eq!(resolved.provider, meerkat_core::Provider::Gemini);
        let owner = resolved.auth_binding.expect("owner-stamped binding");
        assert_eq!(owner.realm.as_str(), "global");
    }

    #[test]
    fn rpc_create_session_resolution_rejects_explicit_model_binding_mismatch() {
        let (config, binding) = inherited_gemini_binding();
        let err = resolve_rpc_create_session_model(
            &config,
            Some("gpt-5.5".to_string()),
            None,
            Some(binding),
            None,
        )
        .expect_err("known model owner must match binding provider");

        assert!(err.to_string().contains("registered for provider 'openai'"));
    }

    #[test]
    fn rpc_create_session_resolution_preserves_config_fault_ownership() {
        let config_error = meerkat::CreateSessionModelResolutionError::Config(
            meerkat_core::ConfigError::Validation("broken model registry".to_string()),
        );
        assert_eq!(
            create_session_model_resolution_error_code(&config_error),
            crate::error::INTERNAL_ERROR
        );
        let binding_error =
            meerkat::CreateSessionModelResolutionError::BindingMissingProviderDefault {
                realm: meerkat_core::RealmId::parse("dev").expect("realm"),
                binding: meerkat_core::BindingId::parse("primary").expect("binding"),
                provider: meerkat_core::Provider::SelfHosted,
            };
        assert_eq!(
            create_session_model_resolution_error_code(&binding_error),
            crate::error::INTERNAL_ERROR
        );

        assert_eq!(
            create_session_model_resolution_error_code(
                &meerkat::CreateSessionModelResolutionError::EmptyExplicitModel,
            ),
            crate::error::INVALID_PARAMS
        );
        assert_eq!(
            create_session_model_resolution_error_code(
                &meerkat::CreateSessionModelResolutionError::MissingProviderDefault {
                    provider: meerkat_core::Provider::SelfHosted,
                },
            ),
            crate::error::INVALID_PARAMS
        );
    }

    #[test]
    fn create_session_rejects_reserved_mob_peer_meta_labels() {
        let result = meerkat::surface::validate_public_peer_meta(Some(
            &meerkat_core::PeerMeta::default().with_label("mob_id", "team"),
        ));
        assert!(result.is_err(), "reserved mob peer labels must be rejected");
        let Err(err) = result else {
            unreachable!("asserted reserved mob peer labels are rejected above");
        };
        assert!(err.contains("mob_id"));
    }

    #[test]
    fn create_session_rejects_reserved_surface_metadata_keys() {
        let labels = BTreeMap::from([("meerkat.runtime_id".to_string(), "spoof".to_string())]);
        let result = meerkat::surface::validate_public_surface_metadata(Some(&labels), None);

        assert!(
            result.is_err(),
            "reserved surface metadata labels must be rejected"
        );
        assert!(result.unwrap_err().contains("meerkat.runtime_id"));
    }
}

/// Handle `session/archive`.
pub async fn handle_archive(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    let params: ArchiveSessionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };

    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(sid) => sid,
        Err(resp) => return resp,
    };

    match runtime.archive_session(&session_id).await {
        Ok(()) => RpcResponse::success(id, serde_json::json!({"archived": true})),
        Err(rpc_err) => RpcResponse::from_error(id, rpc_err),
    }
}

/// Handle `session/compact`: ask a live session's next compaction check to
/// compact, without a rebuild. A session with no live runtime in this
/// process is refused, never loaded or woken.
pub async fn handle_compact(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    let params: meerkat_contracts::CompactSessionParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(sid) => sid,
        Err(resp) => return resp,
    };
    match runtime.request_compaction(&session_id).await {
        Ok(receipt) => RpcResponse::success(
            id,
            meerkat_contracts::CompactSessionResult {
                session_id: session_id.to_string(),
                outcome: receipt.wire_outcome(),
            },
        ),
        Err(rpc_err) => RpcResponse::from_error(id, rpc_err),
    }
}

/// Handle `session/recall_input`: withdraw one input only while it is still
/// queued. The typed answer says what the machine did (`abandoned`,
/// `not_queued`, `already_terminal`); a run that has taken the input is
/// never interrupted. An input the session does not hold and a malformed
/// input id are invalid params.
pub async fn handle_recall_input(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    let params: meerkat_contracts::RecallInputParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };
    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(sid) => sid,
        Err(resp) => return resp,
    };
    let recall = match runtime
        .recall_queued_input(&session_id, &params.selector)
        .await
    {
        Ok(recall) => recall,
        Err(rpc_err) => return RpcResponse::from_error(id, rpc_err),
    };
    match meerkat::surface::wire_queued_input_recall(&recall) {
        Ok(recall) => RpcResponse::success(
            id,
            meerkat_contracts::RecallInputResult {
                session_id: session_id.to_string(),
                recall,
            },
        ),
        Err(message) => RpcResponse::error(id, error::INTERNAL_ERROR, message),
    }
}

/// Handle `session/inject_context`.
pub async fn handle_inject_context(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: &SessionRuntime,
) -> RpcResponse {
    let params: InjectSystemContextParams = match parse_params(params) {
        Ok(p) => p,
        Err(resp) => return resp.with_id(id),
    };

    let session_id = match parse_session_id_for_runtime(id.clone(), &params.session_id, runtime) {
        Ok(sid) => sid,
        Err(resp) => return resp,
    };

    let req = meerkat_core::AppendSystemContextRequest {
        content: params.content,
        source: params.source,
        idempotency_key: params.idempotency_key,
    };

    match runtime.append_system_context(&session_id, req).await {
        Ok(result) => RpcResponse::success(
            id,
            InjectSystemContextResult {
                status: result.status,
            },
        ),
        Err(rpc_err) => RpcResponse::from_error(id, rpc_err),
    }
}
