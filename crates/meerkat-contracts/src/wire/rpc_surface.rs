//! RPC-surface request/response wire contracts.
//!
//! These are the canonical, schema-emitted shapes for JSON-RPC methods whose
//! request/response types were previously declared handler-local in
//! `meerkat-rpc` and therefore never landed in `params.json` / `wire-types.json`
//! (Generated-artifact-theater: the catalog named types with no emitted schema).
//! The handlers now deserialize/serialize these contracts types directly, so
//! the `rpc_catalog` type names resolve and SDK codegen can generate them.

use std::collections::BTreeMap;

use meerkat_core::{
    BudgetLimits, ContentInput, HookRunOverrides, ToolFilter,
    lifecycle::run_primitive::TurnMetadataOverride,
    service::PublicTurnToolOverlay,
    skills::{SkillKey, SkillRef},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::wire::WireSessionSummary;

/// Parameters for `session/list` (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListSessionsParams {
    /// Filter sessions by label key-value pairs (AND match).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    /// Maximum number of sessions to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Number of sessions to skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
}

/// Result for `session/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListSessionsResult {
    pub sessions: Vec<WireSessionSummary>,
}

/// Parameters for `session/read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReadSessionParams {
    pub session_id: String,
}

/// Parameters for `session/history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReadSessionHistoryParams {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Parameters for `session/export_atif`.
///
/// The result is the ATIF trajectory document itself; its schema authority is
/// the ATIF interchange format (owned by `meerkat-atif`), so it is carried as
/// an untyped `Value` on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportAtifParams {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
}

/// Parameters for `session/archive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ArchiveSessionParams {
    pub session_id: String,
}

/// Parameters for `session/inject_context`, which appends one ordinary durable
/// ordered System message at the admitted transcript boundary.
///
/// The injected body is the typed
/// [`CoreRenderable`](meerkat_core::lifecycle::run_primitive::CoreRenderable)
/// owner rather than a bare
/// `text` string: surfaces parse their inbound payload into the renderable at
/// the ingress boundary and the handler threads it straight through to
/// `AppendSystemContextRequest.content`. A plain-text client payload still
/// deserializes via `CoreRenderable`'s tagged `text` variant. The rendered
/// string is preserved exactly, including empty and whitespace-only content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InjectSystemContextParams {
    pub session_id: String,
    pub content: meerkat_core::lifecycle::run_primitive::CoreRenderable,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Typed selector for `session/input_status`: exactly one lookup key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case", tag = "by", content = "value")]
pub enum SessionInputStateSelector {
    /// Look up by the canonical runtime input id.
    InputId(String),
    /// Look up by the caller-supplied idempotency key (durable
    /// reconciliation: "did the interaction I submitted under this key reach
    /// a terminal state, and which?").
    IdempotencyKey(String),
}

/// Parameters for `session/input_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionInputStateParams {
    pub session_id: String,
    /// Exactly-one lookup key, carried as a tagged object (NOT flattened:
    /// the SDK codegen path drops flattened tagged enums from generated
    /// param types, which would leave raw SDK callers unable to express the
    /// required selector).
    pub selector: SessionInputStateSelector,
}

/// Result for `session/input_status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionInputStateResult {
    /// `None` when no input matches the selector (unknown id or key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<super::runtime::WireInputState>,
}

/// Result for `session/inject_context`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InjectSystemContextResult {
    pub status: meerkat_core::AppendSystemContextStatus,
}

/// Result for deferred `session/create` (no turn executed).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DeferredCreateResult {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ref: Option<String>,
}

/// Parameters for `turn/interrupt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InterruptParams {
    pub session_id: String,
}

/// Parameters for `blob/get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BlobGetParams {
    pub blob_id: String,
}

/// Result for `schedule/tools`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScheduleToolsResult {
    pub tools: Vec<Value>,
}

/// Public callback tool definition accepted by `tools/register`.
///
/// The server stamps callback provenance itself; clients provide only the
/// model-facing definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CallbackToolDefinition {
    pub name: meerkat_core::ToolName,
    pub description: String,
    #[cfg_attr(feature = "schema", schemars(with = "Value"))]
    pub input_schema: Value,
    /// Private host/gateway execution metadata. It is never copied into the
    /// provider-facing `ToolDef`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<super::jobs::CallbackToolExecution>,
}

impl From<CallbackToolDefinition> for meerkat_core::ToolDef {
    fn from(value: CallbackToolDefinition) -> Self {
        Self {
            audience: Default::default(),
            name: value.name,
            description: value.description,
            input_schema: value.input_schema,
            provenance: None,
        }
    }
}

/// Parameters for `tools/register`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolsRegisterParams {
    pub tools: Vec<CallbackToolDefinition>,
}

/// Result for `tools/register`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolsRegisterResult {
    pub registered: usize,
}

/// Parameters for `schedule/call`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScheduleToolCallParams {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Basic server identity advertised by the RPC `initialize` handshake.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

/// Capabilities returned by the RPC server during `initialize`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ServerCapabilities {
    pub server_info: ServerInfo,
    pub contract_version: String,
    pub methods: Vec<String>,
}

/// Controls whether the first turn runs immediately on session creation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
/// Mirrors the fields of `AgentBuildConfig` that are relevant for session
/// creation via the JSON-RPC surface. Optional fields default to `None`/`false`
/// so callers only need to provide `prompt`.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
// Keep unknown fields open, except the retired spelling rejected by serde.
#[cfg_attr(
    feature = "schema",
    schemars(extend("not" = {"required": ["skill_references"]}))
)]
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
    pub system_prompt: meerkat_core::SystemPromptOverride,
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
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<crate::wire::WireToolFilter>")
    )]
    pub tool_filter: Option<ToolFilter>,
    /// Scoped tool grant gate: built-in tool families and tool names the
    /// session mounts hidden and refuses at dispatch until a live
    /// `tool_grants/grant` opens them. The session records it, and a gate no
    /// grant could honour (an unknown or disabled family, a name nothing
    /// mounts) refuses the build with typed invalid-params data.
    #[serde(default)]
    pub grant_gated_tools: Option<crate::WireGrantGatedTools>,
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
    pub auth_binding: Option<crate::wire::WireAuthBindingRef>,
    /// Structured skill keys to preload into the system prompt.
    #[serde(default)]
    pub preload_skills: Option<Vec<SkillKey>>,
    /// Skill IDs to resolve and inject for the first turn.
    #[serde(default)]
    pub skill_refs: Option<Vec<SkillRef>>,
    /// Retired legacy string refs. Kept only to return a typed ingress error
    /// when old clients send the field.
    #[serde(default, deserialize_with = "reject_retired_skill_references")]
    #[cfg_attr(feature = "schema", schemars(skip))]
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
    pub fn build_provider_params(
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

/// Parameters for `turn/start`.
///
/// `provider_params`, `reasoning_effort` and `auth_binding` carry the
/// canonical Inherit/Set/Clear
/// tri-state via [`TurnMetadataOverride`]: `None` keeps the session's current
/// value, `Some(Set)` overrides it, `Some(Clear)` removes it. Unknown fields
/// (including the retired `clear_*` split wire form) fail closed at the serde
/// boundary. This prevents cross-realm credential bleed in multi-tenant
/// setups (deferral §2 / Dogma §10).
///
/// `max_tokens`, `output_schema` and `structured_output_retries` are build
/// settings, fixed when the session's agent is built: a runtime-routed turn
/// has no carrier for them. They are refused at the serde boundary, before
/// any session work; an explicit `null` keeps meaning "inherit". The fields
/// stay on the type for typed callers, which
/// `start_turn_with_params` refuses the same way.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartTurnParams {
    pub session_id: String,
    pub prompt: ContentInput,
    #[serde(default)]
    pub skill_refs: Option<Vec<SkillRef>>,
    #[serde(default, deserialize_with = "reject_retired_skill_references")]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub skill_references: Option<Vec<String>>,
    #[serde(default)]
    pub turn_tool_overlay: Option<PublicTurnToolOverlay>,
    #[serde(default)]
    pub additional_instructions: Option<Vec<String>>,
    #[serde(default)]
    pub keep_alive: Option<bool>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    /// Exact configured local-server route for a self-hosted model.
    #[serde(default)]
    pub self_hosted_server_id: Option<String>,
    /// Build setting: refused on a turn (see the type docs).
    #[serde(default, deserialize_with = "refuse_max_tokens_on_turn")]
    #[cfg_attr(feature = "schema", schemars(with = "()"))]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// Build setting: refused on a turn (see the type docs).
    #[serde(default, deserialize_with = "refuse_output_schema_on_turn")]
    #[cfg_attr(feature = "schema", schemars(with = "()"))]
    pub output_schema: Option<serde_json::Value>,
    /// Build setting: refused on a turn (see the type docs).
    #[serde(default, deserialize_with = "refuse_structured_output_retries_on_turn")]
    #[cfg_attr(feature = "schema", schemars(with = "()"))]
    pub structured_output_retries: Option<u32>,
    #[serde(default)]
    #[cfg_attr(
        feature = "schema",
        schemars(
            schema_with = "turn_override_schema::<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>"
        )
    )]
    pub provider_params: Option<
        TurnMetadataOverride<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    >,
    /// Set, clear, or keep the session's provider-neutral reasoning effort
    /// level, for this turn and the turns after it: a level (or
    /// `{"action":"set","value":<level>}`) sets it, `{"action":"clear"}`
    /// removes it, and omission keeps it. It is its own field: a turn that
    /// replaces or clears `provider_params` keeps the level unless it also
    /// names this field, or its new params name the nested
    /// `reasoning_effort` key. Since 0.9.15; an older server refuses the
    /// field.
    #[serde(default)]
    #[cfg_attr(
        feature = "schema",
        schemars(
            schema_with = "turn_override_schema::<meerkat_core::model_profile::capabilities::EffortLevel>"
        )
    )]
    pub reasoning_effort:
        Option<TurnMetadataOverride<meerkat_core::model_profile::capabilities::EffortLevel>>,
    #[serde(default)]
    #[cfg_attr(
        feature = "schema",
        schemars(schema_with = "turn_override_schema::<crate::wire::WireAuthBindingRef>")
    )]
    pub auth_binding: Option<TurnMetadataOverride<meerkat_core::AuthBindingRef>>,
    /// Host-attached injected context for this turn. Each entry materializes
    /// as a separate typed injected-context user-channel message immediately
    /// before the turn's user message, in order. Injected context is
    /// excluded from semantic-memory indexing.
    #[serde(default)]
    pub injected_context: Option<Vec<ContentInput>>,
    /// Request-only host context for this runtime-owned logical turn.
    #[serde(default)]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    /// `false`: this turn's events are not written as `session/event`
    /// notifications. A caller that reads them from a `session/stream_open`
    /// subscription, or not at all, sends it so each event reaches it once.
    /// Absent or `true` keeps today's behaviour. If another input shares the
    /// turn and its request wants the events, they are written. Since 0.9.5;
    /// an older server refuses the field.
    #[serde(default)]
    pub session_events: Option<bool>,
}

// The custom deserializer accepts the bare value as well as tagged set/clear.
#[cfg(feature = "schema")]
fn turn_override_schema<T: schemars::JsonSchema>(
    generator: &mut schemars::SchemaGenerator,
) -> schemars::Schema {
    let value = generator.subschema_for::<T>();
    let tagged = generator.subschema_for::<crate::wire::runtime::WireTurnMetadataOverride<T>>();
    schemars::json_schema!({"anyOf": [value, tagged, {"type": "null"}]})
}

/// Where a session's build settings are set, for a refusal on a turn.
pub const SET_BUILD_SETTINGS_ON_CREATE: &str =
    "set it on session/create, a deferred create included";

/// The refusal of build setting `setting` on a turn, naming where it is set.
pub fn build_setting_on_turn_message(setting: &str, remedy: &str) -> String {
    format!(
        "{setting} is a build setting fixed when the session's agent is built; \
         a turn cannot override it ({remedy})"
    )
}

/// Refuse a present build setting while the params are parsed. `null` is
/// "inherit", as it always was.
fn refuse_build_setting_on_turn<'de, D, T>(
    deserializer: D,
    setting: &'static str,
) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Option::<serde::de::IgnoredAny>::deserialize(deserializer)? {
        None => Ok(None),
        Some(_) => Err(serde::de::Error::custom(build_setting_on_turn_message(
            setting,
            SET_BUILD_SETTINGS_ON_CREATE,
        ))),
    }
}

fn refuse_max_tokens_on_turn<'de, D>(deserializer: D) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    refuse_build_setting_on_turn(deserializer, "max_tokens")
}

fn refuse_output_schema_on_turn<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    refuse_build_setting_on_turn(deserializer, "output_schema")
}

fn refuse_structured_output_retries_on_turn<'de, D>(
    deserializer: D,
) -> Result<Option<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    refuse_build_setting_on_turn(deserializer, "structured_output_retries")
}

fn reject_retired_skill_references<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let _ = serde::de::IgnoredAny::deserialize(deserializer)?;
    Err(serde::de::Error::custom(
        "skill_references is retired; use structured skill_refs",
    ))
}
