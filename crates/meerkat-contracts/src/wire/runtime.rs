//! Runtime and input wire contracts.

use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Serialize};

use crate::wire::session::WireContentBlock;
use meerkat_core::PeerCorrelationId;
use meerkat_core::comms::{PeerId, PeerName};

fn deserialize_raw_json_box<'de, D>(
    deserializer: D,
) -> Result<Box<serde_json::value::RawValue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    serde_json::value::RawValue::from_string(value.to_string()).map_err(serde::de::Error::custom)
}

/// Terminal status for dedicated correlated peer-response ingress.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PeerResponseTerminalStatusWire {
    Completed,
    Failed,
    Cancelled,
}

/// Dedicated request payload for `session/peer_response_terminal`.
///
/// Not `PartialEq`: `result` is opaque peer-returned bytes carried as
/// `Box<RawValue>` (pass-through fidelity — the peer is the typed
/// authority over its own payload shape). Allow-listed per
/// `dogma-blind-spots` §7 alongside tool-call args.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SessionPeerResponseTerminalParams {
    pub session_id: String,
    pub peer_id: PeerId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<PeerName>,
    pub request_id: PeerCorrelationId,
    pub status: PeerResponseTerminalStatusWire,
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
    pub result: Box<serde_json::value::RawValue>,
}

/// Typed event envelope for the generic `session/external_event` and
/// `/sessions/{id}/external-events` surfaces.
///
/// Not `PartialEq`: the `GenericJson.payload` and
/// `PeerResponseTerminal.result` bodies ride as `Box<RawValue>` — opaque
/// caller-supplied JSON that never gets pattern-matched at this layer.
/// Allow-listed per `dogma-blind-spots` §7.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionExternalEventEnvelope {
    /// Generic external JSON event admitted as `Input::ExternalEvent`.
    GenericJson {
        event_type: String,
        #[serde(deserialize_with = "deserialize_raw_json_box")]
        #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
        payload: Box<serde_json::value::RawValue>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<WireContentBlock>>,
    },
    /// Reserved typed semantic. Callers must use the dedicated
    /// `session/peer_response_terminal` / `/peer-response-terminal` surface
    /// instead of routing terminal peer responses through the generic event
    /// ingress.
    PeerResponseTerminal {
        peer_id: PeerId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<PeerName>,
        request_id: PeerCorrelationId,
        status: PeerResponseTerminalStatusWire,
        #[serde(deserialize_with = "deserialize_raw_json_box")]
        #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))]
        result: Box<serde_json::value::RawValue>,
    },
}

/// Complete request payload for `session/external_event`.
///
/// The event envelope is flattened on the wire, but the session selector is
/// part of the RPC method contract and must therefore be present in the
/// catalogued params type rather than supplied by an undocumented wrapper
/// extension.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionExternalEventParams {
    pub session_id: String,
    /// Optional caller idempotency key. A retry under the same key admits
    /// nothing new and names the first admission (`deduplicated`, with its
    /// `existing_id`); the same key with other event content is refused as
    /// `INPUT_IDEMPOTENCY_CONFLICT`. Scoped to this session and kept for the
    /// session's life. Canonical text: non-empty, no surrounding whitespace,
    /// no control characters, at most 256 bytes. A server older than contract
    /// 0.9.5 ignores the field, so check `contract_version` before relying on
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(flatten)]
    pub event: SessionExternalEventEnvelope,
}

/// Public runtime state projection used by RPC surfaces.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireRuntimeState {
    Initializing,
    Idle,
    Attached,
    Running,
    Retired,
    Stopped,
    Destroyed,
}

/// Response payload for runtime-backed session status projections.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeStateResult {
    pub state: WireRuntimeState,
}

/// Discriminator for runtime-backed input submission responses.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeAcceptOutcomeType {
    Accepted,
    Deduplicated,
    Rejected,
}

/// Public input lifecycle state projection used by RPC surfaces.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireInputLifecycleState {
    Accepted,
    Queued,
    Staged,
    Applied,
    AppliedPendingConsumption,
    Consumed,
    Superseded,
    Coalesced,
    Abandoned,
}

/// Input transition history entry for RPC-facing snapshots.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireInputStateHistoryEntry {
    pub timestamp: String,
    pub from: WireInputLifecycleState,
    pub to: WireInputLifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Typed wire projection of the input admission policy.
///
/// Formerly `serde_json::Value`; wave-b retyped it so callers can pattern
/// match on admission behavior instead of parsing opaque JSON.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireInputPolicy {
    Stage,
    Queue,
    Immediate,
}

/// Typed wire projection of an input's terminal outcome.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireInputTerminalOutcome {
    Completed,
    Abandoned,
    Superseded,
    Coalesced,
    Cancelled,
}

/// Typed wire projection of an input's durability class.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireInputDurability {
    Durable,
    Volatile,
    Ephemeral,
}

/// Typed wire projection of where an input state was reconstructed from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireReconstructionSource {
    Live,
    EventStore,
    Snapshot,
    Replay,
}

/// Typed wire projection of the persisted input carrier.
///
/// The carrier is a structural discriminator. Untypeable provider-specific
/// body bytes should be projected via `StructuredProviderExtension` — a
/// typed opaque-bag newtype explicitly marked non-semantic.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WirePersistedInput {
    Prompt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_preview: Option<String>,
    },
    ExternalEvent {
        event_type: String,
    },
    PeerMessage {
        peer_name: PeerName,
    },
    Continuation,
    Other {
        carrier: String,
    },
}

/// Typed non-semantic opaque bag for wire fields that cannot be fully typed
/// without blocking Wave B. Explicitly marked non-semantic and RMAT-exempt.
///
/// Re-exported from `meerkat_core::lifecycle::run_primitive` so the wire
/// path (`meerkat_contracts::wire::runtime::StructuredProviderExtension`)
/// is preserved for external callers while the canonical definition lives
/// in core (C-1 / adversarial review flaw 5). Core needs to name the bag
/// to project `ProviderTag::Unknown { bag }` from V3 legacy rows without a
/// cross-crate cycle.
pub use meerkat_core::lifecycle::run_primitive::StructuredProviderExtension;

/// RPC-facing input state snapshot.
///
/// All fields are typed. Wave B replaced six former `serde_json::Value`
/// fields with typed projections so the wire carries no untyped carriers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireInputState {
    pub input_id: String,
    pub current_state: WireInputLifecycleState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<WireInputPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_outcome: Option<WireInputTerminalOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub durability: Option<WireInputDurability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub attempt_count: u32,
    #[serde(default)]
    pub recovery_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<WireInputStateHistoryEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconstruction_source: Option<WireReconstructionSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persisted_input: Option<WirePersistedInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_boundary_sequence: Option<u64>,
    pub created_at: String,
    pub updated_at: String,
}

/// Response payload for runtime-backed input submission.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RuntimeAcceptResult {
    pub outcome_type: RuntimeAcceptOutcomeType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<WireInputPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<WireInputState>,
}

// -----------------------------------------------------------------------
// V3 — Typed wire projection of `RuntimeTurnMetadata`.
//
// This is the typed projection part of the Wave B turn-metadata rewrite.
// -----------------------------------------------------------------------

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::KeepAliveMode`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireKeepAliveMode {
    Pinned,
    PolicyDriven,
}

impl From<meerkat_core::lifecycle::run_primitive::KeepAliveMode> for WireKeepAliveMode {
    fn from(value: meerkat_core::lifecycle::run_primitive::KeepAliveMode) -> Self {
        use meerkat_core::lifecycle::run_primitive::KeepAliveMode as Core;
        match value {
            Core::Pinned => Self::Pinned,
            Core::PolicyDriven => Self::PolicyDriven,
        }
    }
}

impl From<WireKeepAliveMode> for meerkat_core::lifecycle::run_primitive::KeepAliveMode {
    fn from(value: WireKeepAliveMode) -> Self {
        match value {
            WireKeepAliveMode::Pinned => Self::Pinned,
            WireKeepAliveMode::PolicyDriven => Self::PolicyDriven,
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::KeepAlivePolicy`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireKeepAlivePolicy {
    pub ttl_secs: u64,
    pub policy: WireKeepAliveMode,
}

impl From<meerkat_core::lifecycle::run_primitive::KeepAlivePolicy> for WireKeepAlivePolicy {
    fn from(value: meerkat_core::lifecycle::run_primitive::KeepAlivePolicy) -> Self {
        Self {
            ttl_secs: value.ttl.as_secs(),
            policy: value.policy.into(),
        }
    }
}

impl From<WireKeepAlivePolicy> for meerkat_core::lifecycle::run_primitive::KeepAlivePolicy {
    fn from(value: WireKeepAlivePolicy) -> Self {
        Self {
            ttl: std::time::Duration::from_secs(value.ttl_secs),
            policy: value.policy.into(),
        }
    }
}

/// Typed wire projection of
/// [`meerkat_core::lifecycle::run_primitive::KeepAliveDirective`].
///
/// Tri-state with the carrying `Option`: `enable` / `disable` / absent
/// (preserve). Dogma K13: the wire must carry the explicit `disable` intent
/// instead of collapsing it into absence.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "directive", rename_all = "snake_case")]
pub enum WireKeepAliveDirective {
    Enable(WireKeepAlivePolicy),
    Disable,
}

impl From<meerkat_core::lifecycle::run_primitive::KeepAliveDirective> for WireKeepAliveDirective {
    fn from(value: meerkat_core::lifecycle::run_primitive::KeepAliveDirective) -> Self {
        use meerkat_core::lifecycle::run_primitive::KeepAliveDirective as Core;
        match value {
            Core::Enable(policy) => Self::Enable(policy.into()),
            Core::Disable => Self::Disable,
        }
    }
}

impl From<WireKeepAliveDirective> for meerkat_core::lifecycle::run_primitive::KeepAliveDirective {
    fn from(value: WireKeepAliveDirective) -> Self {
        match value {
            WireKeepAliveDirective::Enable(policy) => Self::Enable(policy.into()),
            WireKeepAliveDirective::Disable => Self::Disable,
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::TurnInstructionKind`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireTurnInstructionKind {
    User,
    System,
    Host,
}

impl From<meerkat_core::lifecycle::run_primitive::TurnInstructionKind> for WireTurnInstructionKind {
    fn from(value: meerkat_core::lifecycle::run_primitive::TurnInstructionKind) -> Self {
        use meerkat_core::lifecycle::run_primitive::TurnInstructionKind as Core;
        match value {
            Core::User => Self::User,
            Core::System => Self::System,
            Core::Host => Self::Host,
        }
    }
}

impl From<WireTurnInstructionKind> for meerkat_core::lifecycle::run_primitive::TurnInstructionKind {
    fn from(value: WireTurnInstructionKind) -> Self {
        match value {
            WireTurnInstructionKind::User => Self::User,
            WireTurnInstructionKind::System => Self::System,
            WireTurnInstructionKind::Host => Self::Host,
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::TurnInstruction`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireTurnInstruction {
    pub kind: WireTurnInstructionKind,
    pub body: String,
}

impl From<meerkat_core::lifecycle::run_primitive::TurnInstruction> for WireTurnInstruction {
    fn from(value: meerkat_core::lifecycle::run_primitive::TurnInstruction) -> Self {
        Self {
            kind: value.kind.into(),
            body: value.body,
        }
    }
}

impl From<WireTurnInstruction> for meerkat_core::lifecycle::run_primitive::TurnInstruction {
    fn from(value: WireTurnInstruction) -> Self {
        Self {
            kind: value.kind.into(),
            body: value.body,
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ReasoningMode`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireReasoningMode {
    Emit,
    Silent,
    Off,
}

impl From<meerkat_core::lifecycle::run_primitive::ReasoningMode> for WireReasoningMode {
    fn from(value: meerkat_core::lifecycle::run_primitive::ReasoningMode) -> Self {
        use meerkat_core::lifecycle::run_primitive::ReasoningMode as Core;
        match value {
            Core::Emit => Self::Emit,
            Core::Silent => Self::Silent,
            Core::Off => Self::Off,
        }
    }
}

impl From<WireReasoningMode> for meerkat_core::lifecycle::run_primitive::ReasoningMode {
    fn from(value: WireReasoningMode) -> Self {
        match value {
            WireReasoningMode::Emit => Self::Emit,
            WireReasoningMode::Silent => Self::Silent,
            WireReasoningMode::Off => Self::Off,
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ReasoningEffort`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireReasoningEffort {
    None,
    Low,
    Medium,
    High,
    #[serde(rename = "xhigh")]
    XHigh,
    Max,
}

impl From<meerkat_core::lifecycle::run_primitive::ReasoningEffort> for WireReasoningEffort {
    fn from(value: meerkat_core::lifecycle::run_primitive::ReasoningEffort) -> Self {
        use meerkat_core::lifecycle::run_primitive::ReasoningEffort as Core;
        match value {
            Core::None => Self::None,
            Core::Low => Self::Low,
            Core::Medium => Self::Medium,
            Core::High => Self::High,
            Core::XHigh => Self::XHigh,
            Core::Max => Self::Max,
        }
    }
}

impl From<WireReasoningEffort> for meerkat_core::lifecycle::run_primitive::ReasoningEffort {
    fn from(value: WireReasoningEffort) -> Self {
        match value {
            WireReasoningEffort::None => Self::None,
            WireReasoningEffort::Low => Self::Low,
            WireReasoningEffort::Medium => Self::Medium,
            WireReasoningEffort::High => Self::High,
            WireReasoningEffort::XHigh => Self::XHigh,
            WireReasoningEffort::Max => Self::Max,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WireAnthropicThinkingConfig {
    Adaptive,
    Enabled {
        budget_tokens: u32,
    },
    /// No up-front thinking; progress updates between tool calls only.
    BetweenTools,
    /// Thinking turned off; accepted only by models whose catalog row admits
    /// it.
    Disabled,
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig>
    for WireAnthropicThinkingConfig
{
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig) -> Self {
        use meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig as Core;
        match value {
            Core::Adaptive => Self::Adaptive,
            Core::Enabled { budget_tokens } => Self::Enabled { budget_tokens },
            Core::BetweenTools => Self::BetweenTools,
            Core::Disabled => Self::Disabled,
        }
    }
}

impl From<WireAnthropicThinkingConfig>
    for meerkat_core::lifecycle::run_primitive::AnthropicThinkingConfig
{
    fn from(value: WireAnthropicThinkingConfig) -> Self {
        match value {
            WireAnthropicThinkingConfig::Adaptive => Self::Adaptive,
            WireAnthropicThinkingConfig::Enabled { budget_tokens } => {
                Self::Enabled { budget_tokens }
            }
            WireAnthropicThinkingConfig::BetweenTools => Self::BetweenTools,
            WireAnthropicThinkingConfig::Disabled => Self::Disabled,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireAnthropicEffort {
    Low,
    Medium,
    High,
    Max,
    // Written `xhigh`. `x_high`, the core type's written spelling, reads too.
    #[serde(rename = "xhigh", alias = "x_high")]
    XHigh,
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicEffort> for WireAnthropicEffort {
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicEffort) -> Self {
        use meerkat_core::lifecycle::run_primitive::AnthropicEffort as Core;
        match value {
            Core::Low => Self::Low,
            Core::Medium => Self::Medium,
            Core::High => Self::High,
            Core::Max => Self::Max,
            Core::XHigh => Self::XHigh,
        }
    }
}

impl From<WireAnthropicEffort> for meerkat_core::lifecycle::run_primitive::AnthropicEffort {
    fn from(value: WireAnthropicEffort) -> Self {
        match value {
            WireAnthropicEffort::Low => Self::Low,
            WireAnthropicEffort::Medium => Self::Medium,
            WireAnthropicEffort::High => Self::High,
            WireAnthropicEffort::Max => Self::Max,
            WireAnthropicEffort::XHigh => Self::XHigh,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireAnthropicInferenceGeo {
    Us,
    Global,
    Other { region: String },
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicInferenceGeo>
    for WireAnthropicInferenceGeo
{
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicInferenceGeo) -> Self {
        use meerkat_core::lifecycle::run_primitive::AnthropicInferenceGeo as Core;
        match value {
            Core::Us => Self::Us,
            Core::Global => Self::Global,
            Core::Other { region } => Self::Other { region },
        }
    }
}

impl From<WireAnthropicInferenceGeo>
    for meerkat_core::lifecycle::run_primitive::AnthropicInferenceGeo
{
    fn from(value: WireAnthropicInferenceGeo) -> Self {
        match value {
            WireAnthropicInferenceGeo::Us => Self::Us,
            WireAnthropicInferenceGeo::Global => Self::Global,
            WireAnthropicInferenceGeo::Other { region } => Self::Other { region },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WireAnthropicCompactionConfig {
    Auto,
    Custom { edit: serde_json::Value },
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicCompactionConfig>
    for WireAnthropicCompactionConfig
{
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicCompactionConfig) -> Self {
        use meerkat_core::lifecycle::run_primitive::AnthropicCompactionConfig as Core;
        match value {
            Core::Auto => Self::Auto,
            Core::Custom { edit } => Self::Custom {
                edit: edit.as_value(),
            },
        }
    }
}

impl From<WireAnthropicCompactionConfig>
    for meerkat_core::lifecycle::run_primitive::AnthropicCompactionConfig
{
    fn from(value: WireAnthropicCompactionConfig) -> Self {
        use meerkat_core::lifecycle::run_primitive::OpaqueProviderBody;
        match value {
            WireAnthropicCompactionConfig::Auto => Self::Auto,
            WireAnthropicCompactionConfig::Custom { edit } => Self::Custom {
                edit: OpaqueProviderBody::from_value(&edit),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireAnthropicContextWindow {
    OneMegabyte,
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicContextWindow>
    for WireAnthropicContextWindow
{
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicContextWindow) -> Self {
        match value {
            meerkat_core::lifecycle::run_primitive::AnthropicContextWindow::OneMegabyte => {
                Self::OneMegabyte
            }
        }
    }
}

impl From<WireAnthropicContextWindow>
    for meerkat_core::lifecycle::run_primitive::AnthropicContextWindow
{
    fn from(value: WireAnthropicContextWindow) -> Self {
        match value {
            WireAnthropicContextWindow::OneMegabyte => Self::OneMegabyte,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireAnthropicCacheControlPolicy {
    Disabled,
    Automatic,
    SystemPrefix,
    SystemAndConversation,
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicCacheControlPolicy>
    for WireAnthropicCacheControlPolicy
{
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicCacheControlPolicy) -> Self {
        use meerkat_core::lifecycle::run_primitive::AnthropicCacheControlPolicy as Core;
        match value {
            Core::Disabled => Self::Disabled,
            Core::Automatic => Self::Automatic,
            Core::SystemPrefix => Self::SystemPrefix,
            Core::SystemAndConversation => Self::SystemAndConversation,
        }
    }
}

impl From<WireAnthropicCacheControlPolicy>
    for meerkat_core::lifecycle::run_primitive::AnthropicCacheControlPolicy
{
    fn from(value: WireAnthropicCacheControlPolicy) -> Self {
        match value {
            WireAnthropicCacheControlPolicy::Disabled => Self::Disabled,
            WireAnthropicCacheControlPolicy::Automatic => Self::Automatic,
            WireAnthropicCacheControlPolicy::SystemPrefix => Self::SystemPrefix,
            WireAnthropicCacheControlPolicy::SystemAndConversation => Self::SystemAndConversation,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireAnthropicCacheTtl {
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl From<meerkat_core::lifecycle::run_primitive::AnthropicCacheTtl> for WireAnthropicCacheTtl {
    fn from(value: meerkat_core::lifecycle::run_primitive::AnthropicCacheTtl) -> Self {
        match value {
            meerkat_core::lifecycle::run_primitive::AnthropicCacheTtl::FiveMinutes => {
                Self::FiveMinutes
            }
            meerkat_core::lifecycle::run_primitive::AnthropicCacheTtl::OneHour => Self::OneHour,
        }
    }
}

impl From<WireAnthropicCacheTtl> for meerkat_core::lifecycle::run_primitive::AnthropicCacheTtl {
    fn from(value: WireAnthropicCacheTtl) -> Self {
        match value {
            WireAnthropicCacheTtl::FiveMinutes => Self::FiveMinutes,
            WireAnthropicCacheTtl::OneHour => Self::OneHour,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireOpenAiPromptCacheRetention {
    InMemory,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

impl From<meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention>
    for WireOpenAiPromptCacheRetention
{
    fn from(value: meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention) -> Self {
        use meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention as Core;
        match value {
            Core::InMemory => Self::InMemory,
            Core::TwentyFourHours => Self::TwentyFourHours,
        }
    }
}

impl From<WireOpenAiPromptCacheRetention>
    for meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheRetention
{
    fn from(value: WireOpenAiPromptCacheRetention) -> Self {
        match value {
            WireOpenAiPromptCacheRetention::InMemory => Self::InMemory,
            WireOpenAiPromptCacheRetention::TwentyFourHours => Self::TwentyFourHours,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireOpenAiReasoningMode {
    Standard,
    Pro,
}

impl From<meerkat_core::model_profile::capabilities::OpenAiReasoningMode>
    for WireOpenAiReasoningMode
{
    fn from(value: meerkat_core::model_profile::capabilities::OpenAiReasoningMode) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiReasoningMode as Core;
        match value {
            Core::Standard => Self::Standard,
            Core::Pro => Self::Pro,
        }
    }
}

impl From<WireOpenAiReasoningMode>
    for meerkat_core::model_profile::capabilities::OpenAiReasoningMode
{
    fn from(value: WireOpenAiReasoningMode) -> Self {
        match value {
            WireOpenAiReasoningMode::Standard => Self::Standard,
            WireOpenAiReasoningMode::Pro => Self::Pro,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireOpenAiReasoningContext {
    Auto,
    CurrentTurn,
    AllTurns,
}

impl From<meerkat_core::model_profile::capabilities::OpenAiReasoningContext>
    for WireOpenAiReasoningContext
{
    fn from(value: meerkat_core::model_profile::capabilities::OpenAiReasoningContext) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiReasoningContext as Core;
        match value {
            Core::Auto => Self::Auto,
            Core::CurrentTurn => Self::CurrentTurn,
            Core::AllTurns => Self::AllTurns,
        }
    }
}

impl From<WireOpenAiReasoningContext>
    for meerkat_core::model_profile::capabilities::OpenAiReasoningContext
{
    fn from(value: WireOpenAiReasoningContext) -> Self {
        match value {
            WireOpenAiReasoningContext::Auto => Self::Auto,
            WireOpenAiReasoningContext::CurrentTurn => Self::CurrentTurn,
            WireOpenAiReasoningContext::AllTurns => Self::AllTurns,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireOpenAiTextVerbosity {
    Low,
    Medium,
    High,
}

impl From<meerkat_core::model_profile::capabilities::OpenAiTextVerbosity>
    for WireOpenAiTextVerbosity
{
    fn from(value: meerkat_core::model_profile::capabilities::OpenAiTextVerbosity) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiTextVerbosity as Core;
        match value {
            Core::Low => Self::Low,
            Core::Medium => Self::Medium,
            Core::High => Self::High,
        }
    }
}

impl From<WireOpenAiTextVerbosity>
    for meerkat_core::model_profile::capabilities::OpenAiTextVerbosity
{
    fn from(value: WireOpenAiTextVerbosity) -> Self {
        match value {
            WireOpenAiTextVerbosity::Low => Self::Low,
            WireOpenAiTextVerbosity::Medium => Self::Medium,
            WireOpenAiTextVerbosity::High => Self::High,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireOpenAiPromptCacheMode {
    Implicit,
    Explicit,
}

impl From<meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode>
    for WireOpenAiPromptCacheMode
{
    fn from(value: meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode as Core;
        match value {
            Core::Implicit => Self::Implicit,
            Core::Explicit => Self::Explicit,
        }
    }
}

impl From<WireOpenAiPromptCacheMode>
    for meerkat_core::model_profile::capabilities::OpenAiPromptCacheMode
{
    fn from(value: WireOpenAiPromptCacheMode) -> Self {
        match value {
            WireOpenAiPromptCacheMode::Implicit => Self::Implicit,
            WireOpenAiPromptCacheMode::Explicit => Self::Explicit,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum WireOpenAiPromptCacheTtl {
    #[serde(rename = "30m")]
    ThirtyMinutes,
    #[serde(rename = "12h")]
    TwelveHours,
}

impl From<meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl>
    for WireOpenAiPromptCacheTtl
{
    fn from(value: meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl) -> Self {
        use meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl as Core;
        match value {
            Core::ThirtyMinutes => Self::ThirtyMinutes,
            Core::TwelveHours => Self::TwelveHours,
        }
    }
}

impl From<WireOpenAiPromptCacheTtl>
    for meerkat_core::model_profile::capabilities::OpenAiPromptCacheTtl
{
    fn from(value: WireOpenAiPromptCacheTtl) -> Self {
        match value {
            WireOpenAiPromptCacheTtl::ThirtyMinutes => Self::ThirtyMinutes,
            WireOpenAiPromptCacheTtl::TwelveHours => Self::TwelveHours,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireOpenAiPromptCacheOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<WireOpenAiPromptCacheMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl: Option<WireOpenAiPromptCacheTtl>,
}

impl From<meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions>
    for WireOpenAiPromptCacheOptions
{
    fn from(value: meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions) -> Self {
        Self {
            mode: value.mode.map(Into::into),
            ttl: value.ttl.map(Into::into),
        }
    }
}

impl From<WireOpenAiPromptCacheOptions>
    for meerkat_core::lifecycle::run_primitive::OpenAiPromptCacheOptions
{
    fn from(value: WireOpenAiPromptCacheOptions) -> Self {
        Self {
            mode: value.mode.map(Into::into),
            ttl: value.ttl.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireGeminiThinkingLevel {
    Minimal,
    Low,
    Medium,
    High,
}

impl From<meerkat_core::lifecycle::run_primitive::GeminiThinkingLevel> for WireGeminiThinkingLevel {
    fn from(value: meerkat_core::lifecycle::run_primitive::GeminiThinkingLevel) -> Self {
        use meerkat_core::lifecycle::run_primitive::GeminiThinkingLevel as Core;
        match value {
            Core::Minimal => Self::Minimal,
            Core::Low => Self::Low,
            Core::Medium => Self::Medium,
            Core::High => Self::High,
        }
    }
}

impl From<WireGeminiThinkingLevel> for meerkat_core::lifecycle::run_primitive::GeminiThinkingLevel {
    fn from(value: WireGeminiThinkingLevel) -> Self {
        match value {
            WireGeminiThinkingLevel::Minimal => Self::Minimal,
            WireGeminiThinkingLevel::Low => Self::Low,
            WireGeminiThinkingLevel::Medium => Self::Medium,
            WireGeminiThinkingLevel::High => Self::High,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireGeminiThinkingConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_thoughts: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<WireGeminiThinkingLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
}

impl From<meerkat_core::lifecycle::run_primitive::GeminiThinkingConfig>
    for WireGeminiThinkingConfig
{
    fn from(value: meerkat_core::lifecycle::run_primitive::GeminiThinkingConfig) -> Self {
        Self {
            include_thoughts: value.include_thoughts,
            thinking_level: value.thinking_level.map(Into::into),
            thinking_budget: value.thinking_budget,
        }
    }
}

impl From<WireGeminiThinkingConfig>
    for meerkat_core::lifecycle::run_primitive::GeminiThinkingConfig
{
    fn from(value: WireGeminiThinkingConfig) -> Self {
        Self {
            include_thoughts: value.include_thoughts,
            thinking_level: value.thinking_level.map(Into::into),
            thinking_budget: value.thinking_budget,
        }
    }
}

fn deserialize_present_json_value_option<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ProviderTag`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum WireProviderTag {
    Anthropic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking: Option<WireAnthropicThinkingConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_budget_tokens: Option<u32>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        web_search: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_k: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<WireAnthropicEffort>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<meerkat_core::OutputSchema>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        inference_geo: Option<WireAnthropicInferenceGeo>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compaction: Option<WireAnthropicCompactionConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<WireAnthropicContextWindow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_control: Option<WireAnthropicCacheControlPolicy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_ttl: Option<WireAnthropicCacheTtl>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supports_temperature_override: Option<bool>,
    },
    OpenAi {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_effort: Option<WireReasoningEffort>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_mode: Option<WireOpenAiReasoningMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning_context: Option<WireOpenAiReasoningContext>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_verbosity: Option<WireOpenAiTextVerbosity>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frequency_penalty: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        presence_penalty: Option<f32>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        web_search: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<meerkat_core::OutputSchema>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        reasoning: Option<serde_json::Value>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        chat_template_kwargs: Option<serde_json::Value>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        thinking: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_cache_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_cache_key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_cache_retention: Option<WireOpenAiPromptCacheRetention>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_cache_options: Option<WireOpenAiPromptCacheOptions>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supports_temperature_override: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        supports_reasoning_override: Option<bool>,
    },
    Gemini {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking: Option<WireGeminiThinkingConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_budget: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_level: Option<WireGeminiThinkingLevel>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_k: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top_p: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        structured_output: Option<meerkat_core::OutputSchema>,
        #[serde(
            default,
            deserialize_with = "deserialize_present_json_value_option",
            skip_serializing_if = "Option::is_none"
        )]
        google_search: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        candidate_count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cached_content_name: Option<String>,
    },
    /// Wire projection of `ProviderTag::Unknown { bag }` — the typed
    /// escape hatch for V3 legacy-row provider knobs that don't (yet) map
    /// to a typed variant.
    Unknown { bag: StructuredProviderExtension },
}

impl From<meerkat_core::lifecycle::run_primitive::ProviderTag> for WireProviderTag {
    fn from(value: meerkat_core::lifecycle::run_primitive::ProviderTag) -> Self {
        use meerkat_core::lifecycle::run_primitive::ProviderTag as Core;
        match value {
            Core::Anthropic(t) => Self::Anthropic {
                thinking: t.thinking.map(Into::into),
                thinking_budget_tokens: t.thinking_budget_tokens,
                web_search: t.web_search.map(|v| v.as_value()),
                top_k: t.top_k,
                effort: t.effort.map(Into::into),
                structured_output: t.structured_output,
                inference_geo: t.inference_geo.map(Into::into),
                compaction: t.compaction.map(Into::into),
                context: t.context.map(Into::into),
                cache_control: t.cache_control.map(Into::into),
                cache_ttl: t.cache_ttl.map(Into::into),
                supports_temperature_override: t.supports_temperature_override,
            },
            Core::OpenAi(t) => Self::OpenAi {
                reasoning_effort: t.reasoning_effort.map(Into::into),
                reasoning_mode: t.reasoning_mode.map(Into::into),
                reasoning_context: t.reasoning_context.map(Into::into),
                text_verbosity: t.text_verbosity.map(Into::into),
                seed: t.seed,
                frequency_penalty: t.frequency_penalty,
                presence_penalty: t.presence_penalty,
                web_search: t.web_search.map(|v| v.as_value()),
                structured_output: t.structured_output,
                reasoning: t.reasoning.map(|v| v.as_value()),
                chat_template_kwargs: t.chat_template_kwargs.map(|v| v.as_value()),
                thinking: t.thinking.map(|v| v.as_value()),
                store: t.store,
                prompt_cache_enabled: t.prompt_cache_enabled,
                prompt_cache_key: t.prompt_cache_key,
                prompt_cache_retention: t.prompt_cache_retention.map(Into::into),
                prompt_cache_options: t.prompt_cache_options.map(Into::into),
                supports_temperature_override: t.supports_temperature_override,
                supports_reasoning_override: t.supports_reasoning_override,
            },
            Core::Gemini(t) => Self::Gemini {
                thinking: t.thinking.map(Into::into),
                thinking_budget: t.thinking_budget,
                thinking_level: t.thinking_level.map(Into::into),
                top_k: t.top_k,
                top_p: t.top_p,
                structured_output: t.structured_output,
                google_search: t.google_search.map(|v| v.as_value()),
                candidate_count: t.candidate_count,
                cached_content_name: t.cached_content_name,
            },
            Core::Unknown { bag } => Self::Unknown { bag },
        }
    }
}

impl From<WireProviderTag> for meerkat_core::lifecycle::run_primitive::ProviderTag {
    fn from(value: WireProviderTag) -> Self {
        use meerkat_core::lifecycle::run_primitive::{
            AnthropicProviderTag, GeminiProviderTag, OpaqueProviderBody, OpenAiProviderTag,
        };
        match value {
            WireProviderTag::Anthropic {
                thinking,
                thinking_budget_tokens,
                web_search,
                top_k,
                effort,
                structured_output,
                inference_geo,
                compaction,
                context,
                cache_control,
                cache_ttl,
                supports_temperature_override,
            } => Self::Anthropic(AnthropicProviderTag {
                thinking: thinking.map(Into::into),
                thinking_budget_tokens,
                web_search: web_search.map(|v| OpaqueProviderBody::from_value(&v)),
                top_k,
                effort: effort.map(Into::into),
                structured_output,
                inference_geo: inference_geo.map(Into::into),
                compaction: compaction.map(Into::into),
                context: context.map(Into::into),
                cache_control: cache_control.map(Into::into),
                cache_ttl: cache_ttl.map(Into::into),
                supports_temperature_override,
            }),
            WireProviderTag::OpenAi {
                reasoning_effort,
                reasoning_mode,
                reasoning_context,
                text_verbosity,
                seed,
                frequency_penalty,
                presence_penalty,
                web_search,
                structured_output,
                reasoning,
                chat_template_kwargs,
                thinking,
                store,
                prompt_cache_enabled,
                prompt_cache_key,
                prompt_cache_retention,
                prompt_cache_options,
                supports_temperature_override,
                supports_reasoning_override,
            } => Self::OpenAi(OpenAiProviderTag {
                reasoning_effort: reasoning_effort.map(Into::into),
                reasoning_mode: reasoning_mode.map(Into::into),
                reasoning_context: reasoning_context.map(Into::into),
                text_verbosity: text_verbosity.map(Into::into),
                seed,
                frequency_penalty,
                presence_penalty,
                web_search: web_search.map(|v| OpaqueProviderBody::from_value(&v)),
                structured_output,
                reasoning: reasoning.map(|v| OpaqueProviderBody::from_value(&v)),
                chat_template_kwargs: chat_template_kwargs
                    .map(|v| OpaqueProviderBody::from_value(&v)),
                thinking: thinking.map(|v| OpaqueProviderBody::from_value(&v)),
                store,
                prompt_cache_enabled,
                prompt_cache_key,
                prompt_cache_retention: prompt_cache_retention.map(Into::into),
                prompt_cache_options: prompt_cache_options.map(Into::into),
                supports_temperature_override,
                supports_reasoning_override,
                // Request-local and never on a wire: a tag read from a wire
                // form is never marked.
                reasoning_effort_resolved: false,
            }),
            WireProviderTag::Gemini {
                thinking,
                thinking_budget,
                thinking_level,
                top_k,
                top_p,
                structured_output,
                google_search,
                candidate_count,
                cached_content_name,
            } => Self::Gemini(GeminiProviderTag {
                thinking: thinking.map(Into::into),
                thinking_budget,
                thinking_level: thinking_level.map(Into::into),
                top_k,
                top_p,
                structured_output,
                google_search: google_search.map(|v| OpaqueProviderBody::from_value(&v)),
                candidate_count,
                cached_content_name,
                // Request-local and never on a wire: a tag read from a wire
                // form never carries it.
                resolved_thinking_level: None,
            }),
            WireProviderTag::Unknown { bag } => Self::Unknown { bag },
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::ProviderParamsOverride`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WireProviderParamsOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<WireReasoningMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_tag: Option<WireProviderTag>,
    /// Provider-neutral reasoning effort level for the session's requests:
    /// `none`, `minimal`, `low`, `medium`, `high`, `xhigh` or `max` (one
    /// spelling each). A session keeps it across a replacement of its other
    /// provider params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<meerkat_core::model_profile::capabilities::EffortLevel>,
}

impl From<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>
    for WireProviderParamsOverride
{
    fn from(value: meerkat_core::lifecycle::run_primitive::ProviderParamsOverride) -> Self {
        Self {
            temperature: value.temperature,
            top_p: value.top_p,
            max_output_tokens: value.max_output_tokens,
            reasoning: value.reasoning.map(Into::into),
            thinking_budget_tokens: value.thinking_budget_tokens,
            provider_tag: value.provider_tag.map(Into::into),
            reasoning_effort: value.reasoning_effort,
        }
    }
}

impl From<WireProviderParamsOverride>
    for meerkat_core::lifecycle::run_primitive::ProviderParamsOverride
{
    fn from(value: WireProviderParamsOverride) -> Self {
        Self {
            reasoning_route_witness: None,
            temperature: value.temperature,
            top_p: value.top_p,
            max_output_tokens: value.max_output_tokens,
            reasoning: value.reasoning.map(Into::into),
            thinking_budget_tokens: value.thinking_budget_tokens,
            provider_tag: value.provider_tag.map(Into::into),
            reasoning_effort: value.reasoning_effort,
            // Tool choice is request-local (set by the agent loop from the
            // turn overlay's plan); a params override never carries one.
            tool_choice: None,
        }
    }
}

/// Wire tri-state override for per-turn runtime metadata fields.
///
/// `None` on the containing field means preserve, `Set` provides a new value,
/// and `Clear` removes the durable value for this turn.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "action", content = "value", rename_all = "snake_case")]
pub enum WireTurnMetadataOverride<T> {
    Set(T),
    Clear,
}

/// The schema of a request's `reasoning_effort` turn member
/// (`WireTurnMetadataOverride<EffortLevel>`), written out: a bare level,
/// `{"action": "set", "value": <level>}`, or `{"action": "clear"}`. The
/// generic type's derived schema has one name for every instance, so a
/// document that merges components by name would describe this member with
/// another instance's value type, and the derived schema has no bare form.
#[cfg(feature = "schema")]
pub(crate) fn reasoning_effort_turn_override_schema(
    generator: &mut schemars::SchemaGenerator,
) -> schemars::Schema {
    let level = generator.subschema_for::<meerkat_core::model_profile::capabilities::EffortLevel>();
    schemars::json_schema!({
        "anyOf": [
            level,
            {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "const": "set" },
                    "value": level
                },
                "required": ["action", "value"]
            },
            {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "const": "clear" }
                },
                "required": ["action"]
            }
        ]
    })
}

impl<'de, T> Deserialize<'de> for WireTurnMetadataOverride<T>
where
    T: DeserializeOwned,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = serde_json::Value::deserialize(deserializer)?;
        if let Some(object) = raw.as_object() {
            let Some(action_value) = object.get("action") else {
                return serde_json::from_value(raw)
                    .map(Self::Set)
                    .map_err(de::Error::custom);
            };
            let action = action_value.as_str().ok_or_else(|| {
                de::Error::custom("turn metadata override action must be a string")
            })?;
            return match action {
                "clear" => {
                    if object.contains_key("value") {
                        return Err(de::Error::custom("clear override cannot include value"));
                    }
                    Ok(Self::Clear)
                }
                "set" => {
                    let value = object
                        .get("value")
                        .ok_or_else(|| de::Error::custom("set override is missing value"))?;
                    serde_json::from_value(value.clone())
                        .map(Self::Set)
                        .map_err(de::Error::custom)
                }
                other => Err(de::Error::custom(format!(
                    "unknown turn metadata override action `{other}`"
                ))),
            };
        }

        serde_json::from_value(raw)
            .map(Self::Set)
            .map_err(de::Error::custom)
    }
}

impl<T, U> From<meerkat_core::lifecycle::run_primitive::TurnMetadataOverride<T>>
    for WireTurnMetadataOverride<U>
where
    U: From<T>,
{
    fn from(value: meerkat_core::lifecycle::run_primitive::TurnMetadataOverride<T>) -> Self {
        match value {
            meerkat_core::lifecycle::run_primitive::TurnMetadataOverride::Set(value) => {
                Self::Set(value.into())
            }
            meerkat_core::lifecycle::run_primitive::TurnMetadataOverride::Clear => Self::Clear,
        }
    }
}

impl<T, U> From<WireTurnMetadataOverride<T>>
    for meerkat_core::lifecycle::run_primitive::TurnMetadataOverride<U>
where
    U: From<T>,
{
    fn from(value: WireTurnMetadataOverride<T>) -> Self {
        match value {
            WireTurnMetadataOverride::Set(value) => Self::Set(value.into()),
            WireTurnMetadataOverride::Clear => Self::Clear,
        }
    }
}

/// Public turn input intent, separate from internal execution authority.
///
/// Skill identities use the same structured keys as the skill engine. Runtime
/// compositions validate their source capabilities before admitting the input.
/// Provider, tool-overlay, and response-terminal authority is not accepted by
/// this ingress contract.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireTurnInputOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handling_mode: Option<crate::wire::mob::WireHandlingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_references: Option<Vec<meerkat_core::skills::SkillKey>>,
}

impl From<WireTurnInputOptions> for meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    fn from(value: WireTurnInputOptions) -> Self {
        Self {
            handling_mode: value.handling_mode.map(Into::into),
            transient_turn_context: value.transient_turn_context,
            skill_references: value.skill_references,
            ..Self::default()
        }
    }
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata`].
///
/// The per-turn seam between control plane and core is fully typed —
/// `serde_json::Value` does not appear here. `provider_params`,
/// `reasoning_effort` and `auth_binding` carry the canonical
/// Inherit/Set/Clear tri-state via
/// [`WireTurnMetadataOverride`]; unknown fields (including the retired
/// `clear_*` split wire form) fail closed at the serde boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireRuntimeTurnMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handling_mode: Option<crate::wire::mob::WireHandlingMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_references: Option<Vec<meerkat_core::skills::SkillKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tool_overlay: Option<meerkat_core::TurnToolOverlay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_instructions: Option<Vec<WireTurnInstruction>>,
    /// Exact host-generated facts projected only into provider requests for
    /// this runtime-owned logical turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transient_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<meerkat_core::Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_hosted_server_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<WireTurnMetadataOverride<WireProviderParamsOverride>>,
    /// Set, clear, or preserve the session's provider-neutral reasoning
    /// effort level, for this turn and the turns after it. It is its own
    /// field: a turn that replaces or clears `provider_params` keeps the
    /// level unless it also names this field, or its new params name the
    /// nested `reasoning_effort` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort:
        Option<WireTurnMetadataOverride<meerkat_core::model_profile::capabilities::EffortLevel>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_binding: Option<WireTurnMetadataOverride<crate::wire::connection::WireAuthBindingRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_alive: Option<WireKeepAliveDirective>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<crate::wire::mob::WireRenderMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_kind: Option<WireRuntimeExecutionKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_response_terminal_apply_intent: Option<WirePeerResponseTerminalApplyIntent>,
}

/// Typed wire projection of [`meerkat_core::lifecycle::run_primitive::RuntimeExecutionKind`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WireRuntimeExecutionKind {
    ContentTurn,
    ResumePending,
    /// The continuation of a run a durable session left open. A dispatch
    /// kind only: no input is admitted with it.
    ResumeRun,
}

/// Typed wire projection of
/// [`meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum WirePeerResponseTerminalApplyIntent {
    AppendContentAndRun,
}

impl From<meerkat_core::lifecycle::run_primitive::RuntimeExecutionKind>
    for WireRuntimeExecutionKind
{
    fn from(value: meerkat_core::lifecycle::run_primitive::RuntimeExecutionKind) -> Self {
        use meerkat_core::lifecycle::run_primitive::RuntimeExecutionKind as Core;
        match value {
            Core::ContentTurn => Self::ContentTurn,
            Core::ResumePending => Self::ResumePending,
            Core::ResumeRun => Self::ResumeRun,
        }
    }
}

impl From<WireRuntimeExecutionKind>
    for meerkat_core::lifecycle::run_primitive::RuntimeExecutionKind
{
    fn from(value: WireRuntimeExecutionKind) -> Self {
        match value {
            WireRuntimeExecutionKind::ContentTurn => Self::ContentTurn,
            WireRuntimeExecutionKind::ResumePending => Self::ResumePending,
            WireRuntimeExecutionKind::ResumeRun => Self::ResumeRun,
        }
    }
}

impl From<meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent>
    for WirePeerResponseTerminalApplyIntent
{
    fn from(
        value: meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent,
    ) -> Self {
        match value {
            meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent::AppendContentAndRun => {
                Self::AppendContentAndRun
            }
        }
    }
}

impl From<WirePeerResponseTerminalApplyIntent>
    for meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent
{
    fn from(value: WirePeerResponseTerminalApplyIntent) -> Self {
        match value {
            WirePeerResponseTerminalApplyIntent::AppendContentAndRun => Self::AppendContentAndRun,
        }
    }
}

impl From<meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata> for WireRuntimeTurnMetadata {
    fn from(value: meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata) -> Self {
        Self {
            handling_mode: value.handling_mode.map(Into::into),
            skill_references: value.skill_references,
            turn_tool_overlay: value.turn_tool_overlay,
            additional_instructions: value
                .additional_instructions
                .map(|v| v.into_iter().map(Into::into).collect()),
            transient_turn_context: value.transient_turn_context,
            model: value.model.map(|m| m.as_str().to_string()),
            provider: value.provider,
            self_hosted_server_id: value.self_hosted_server_id,
            provider_params: value.provider_params.map(Into::into),
            reasoning_effort: value.reasoning_effort.map(Into::into),
            auth_binding: value.auth_binding.map(Into::into),
            keep_alive: value.keep_alive.map(Into::into),
            render_metadata: value.render_metadata.map(Into::into),
            execution_kind: value.execution_kind.map(Into::into),
            peer_response_terminal_apply_intent: value
                .peer_response_terminal_apply_intent
                .map(Into::into),
        }
    }
}

impl From<WireRuntimeTurnMetadata> for meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
    fn from(value: WireRuntimeTurnMetadata) -> Self {
        use meerkat_core::lifecycle::run_primitive::ModelId;
        Self {
            // A wire value cannot mint the trusted native work context.
            work_authorization: None,
            handling_mode: value.handling_mode.map(Into::into),
            skill_references: value.skill_references,
            turn_tool_overlay: value.turn_tool_overlay,
            additional_instructions: value
                .additional_instructions
                .map(|v| v.into_iter().map(Into::into).collect()),
            system_prompts: Vec::new(),
            transient_turn_context: value.transient_turn_context,
            transient_turn_context_appends: Vec::new(),
            // Request-only context lives only in the process that admitted
            // it; no wire value carries it.
            request_only_context: Vec::new(),
            model: value.model.map(ModelId::new),
            provider: value.provider,
            self_hosted_server_id: value.self_hosted_server_id,
            provider_params: value.provider_params.map(Into::into),
            reasoning_effort: value.reasoning_effort.map(Into::into),
            auth_binding: value.auth_binding.map(Into::into),
            keep_alive: value.keep_alive.map(Into::into),
            render_metadata: value.render_metadata.map(Into::into),
            execution_kind: value.execution_kind.map(Into::into),
            peer_response_terminal_apply_intent: value
                .peer_response_terminal_apply_intent
                .map(Into::into),
            // Directed interaction correlation is minted by the receiving
            // runtime from the stable delivery input ID; callers cannot send
            // or forge it through turn-metadata wire payloads.
            directed_interaction_ids: Vec::new(),
            transcript_identity: Default::default(),
            request_reasoning: None,
            request_reasoning_disposition: None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod turn_input_options_tests {
    use super::WireTurnInputOptions;
    use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
    use meerkat_core::skills::{SkillKey, SkillName};

    #[test]
    fn public_turn_options_preserve_structured_skills_and_transient_context() {
        let skill = SkillKey::builtin(SkillName::parse("task-workflow").expect("valid skill"));
        let options: WireTurnInputOptions = serde_json::from_value(serde_json::json!({
            "skill_references": [skill],
            "transient_turn_context": "exact host context",
        }))
        .expect("public typed intent");
        let metadata = RuntimeTurnMetadata::from(options);
        assert_eq!(metadata.skill_references, Some(vec![skill]));
        assert_eq!(
            metadata.transient_turn_context.expect("context").as_str(),
            "exact host context"
        );
        assert!(metadata.execution_kind.is_none());
        assert!(metadata.peer_response_terminal_apply_intent.is_none());
    }

    #[test]
    fn public_turn_options_reject_legacy_skills_and_internal_authority() {
        for request in [
            serde_json::json!({ "skill_references": ["task-workflow"] }),
            serde_json::json!({ "execution_kind": "resume_pending" }),
            serde_json::json!({ "peer_response_terminal_apply_intent": "append_content_and_run" }),
            serde_json::json!({ "provider": "anthropic" }),
            serde_json::json!({ "turn_tool_overlay": {} }),
        ] {
            assert!(serde_json::from_value::<WireTurnInputOptions>(request).is_err());
        }
    }
}

/// The Claude effort level above `high` is written `xhigh` by the wire type
/// (and sent to Anthropic so) and `x_high` by the core type. Every request
/// surface reads both spellings.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod claude_effort_spelling_tests {
    use super::WireAnthropicEffort;
    use meerkat_core::lifecycle::run_primitive::{
        AnthropicEffort, AnthropicProviderTag, ProviderParamsOverride, ProviderTag,
    };

    fn is_claude_xhigh(params: &ProviderParamsOverride) -> bool {
        matches!(
            params.provider_tag,
            Some(ProviderTag::Anthropic(AnthropicProviderTag {
                effort: Some(AnthropicEffort::XHigh),
                ..
            }))
        )
    }

    fn claude_params(spelling: &str) -> serde_json::Value {
        serde_json::json!({"provider_tag": {"provider": "anthropic", "effort": spelling}})
    }

    #[test]
    fn wire_claude_effort_reads_the_x_high_spelling() {
        let effort: WireAnthropicEffort = serde_json::from_value(serde_json::json!("x_high"))
            .expect("the core type's written spelling reads");
        assert_eq!(effort, WireAnthropicEffort::XHigh);
    }

    /// Pin: the wire type keeps writing `xhigh`.
    #[test]
    fn wire_claude_effort_keeps_writing_xhigh() {
        assert_eq!(
            serde_json::to_value(WireAnthropicEffort::XHigh).expect("serialize"),
            serde_json::json!("xhigh")
        );
        let effort: WireAnthropicEffort =
            serde_json::from_value(serde_json::json!("xhigh")).expect("written spelling reads");
        assert_eq!(effort, WireAnthropicEffort::XHigh);
    }

    /// Each type reads what the other writes, so a value read from one
    /// surface can be sent to any other.
    #[test]
    fn core_and_wire_claude_effort_read_each_other() {
        let core = serde_json::to_value(AnthropicEffort::XHigh).expect("serialize core");
        let wire = serde_json::to_value(WireAnthropicEffort::XHigh).expect("serialize wire");
        assert_eq!(
            serde_json::from_value::<WireAnthropicEffort>(core).expect("the wire type reads core"),
            WireAnthropicEffort::XHigh
        );
        assert_eq!(
            serde_json::from_value::<AnthropicEffort>(wire).expect("the core type reads wire"),
            AnthropicEffort::XHigh
        );
    }

    /// REST `POST /sessions` reads the Claude effort in either spelling and
    /// hands the build the same level.
    #[test]
    fn rest_create_session_reads_claude_xhigh_in_either_spelling() {
        for spelling in ["xhigh", "x_high"] {
            let request: crate::wire::RestCreateSessionRequest =
                serde_json::from_value(serde_json::json!({
                    "prompt": "hello",
                    "provider_params": claude_params(spelling),
                }))
                .unwrap_or_else(|error| panic!("REST create with `{spelling}`: {error}"));
            let params: ProviderParamsOverride =
                request.provider_params.expect("provider params").into();
            assert!(is_claude_xhigh(&params), "{spelling}");
        }
    }

    /// Mob profiles (inline `mob/create` profiles and `mob/spawn` profile
    /// overrides) read the Claude effort in either spelling.
    #[test]
    fn mob_profiles_read_claude_xhigh_in_either_spelling() {
        for spelling in ["xhigh", "x_high"] {
            let profile = serde_json::json!({
                "model": "claude-opus-4-8",
                "provider_params": claude_params(spelling),
            });
            let inline: crate::wire::MobProfileInput = serde_json::from_value(profile.clone())
                .unwrap_or_else(|error| panic!("inline mob profile with `{spelling}`: {error}"));
            let spawn: crate::wire::WireMobProfile = serde_json::from_value(profile)
                .unwrap_or_else(|error| panic!("spawn profile with `{spelling}`: {error}"));
            for params in [inline.provider_params, spawn.provider_params] {
                let params: ProviderParamsOverride = params.expect("provider params").into();
                assert!(is_claude_xhigh(&params), "{spelling}");
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod reasoning_effort_carrier_tests {
    use super::{WireProviderParamsOverride, WireRuntimeTurnMetadata, WireTurnMetadataOverride};
    use meerkat_core::lifecycle::run_primitive::{
        ProviderParamsOverride, RuntimeTurnMetadata, TurnMetadataOverride,
    };
    use meerkat_core::model_profile::capabilities::EffortLevel;

    #[test]
    fn reasoning_effort_round_trips_through_params_identity_and_wire() {
        // Params: core to wire to JSON and back, the level kept at each step.
        let core = ProviderParamsOverride {
            temperature: Some(0.5),
            reasoning_effort: Some(EffortLevel::Xhigh),
            ..Default::default()
        };
        let wire: WireProviderParamsOverride = core.clone().into();
        assert_eq!(wire.reasoning_effort, Some(EffortLevel::Xhigh));
        let json = serde_json::to_value(&wire).expect("serialize wire params");
        assert_eq!(
            json,
            serde_json::json!({"temperature": 0.5, "reasoning_effort": "xhigh"})
        );
        // The core type writes the same JSON: one spelling on every form.
        assert_eq!(serde_json::to_value(&core).expect("serialize core"), json);
        let read: WireProviderParamsOverride =
            serde_json::from_value(json).expect("deserialize wire params");
        assert_eq!(ProviderParamsOverride::from(read), core);

        // Wire params without the level read as no level and write the same
        // JSON again.
        let stored = serde_json::json!({"temperature": 0.5});
        let read: WireProviderParamsOverride =
            serde_json::from_value(stored.clone()).expect("params without the level read");
        assert_eq!(read.reasoning_effort, None);
        assert_eq!(serde_json::to_value(&read).expect("serialize"), stored);

        // `x_high` is not a level on the wire either.
        let error = serde_json::from_value::<WireProviderParamsOverride>(
            serde_json::json!({"reasoning_effort": "x_high"}),
        )
        .expect_err("`x_high` is not a level")
        .to_string();
        assert!(error.contains("`xhigh`"), "{error}");

        // Turn metadata: set, clear and absent, core to wire to JSON and
        // back.
        for (turn, json) in [
            (
                Some(TurnMetadataOverride::Set(EffortLevel::Medium)),
                serde_json::json!({"reasoning_effort": {"action": "set", "value": "medium"}}),
            ),
            (
                Some(TurnMetadataOverride::Clear),
                serde_json::json!({"reasoning_effort": {"action": "clear"}}),
            ),
            (None, serde_json::json!({})),
        ] {
            let core = RuntimeTurnMetadata {
                reasoning_effort: turn,
                ..Default::default()
            };
            let wire: WireRuntimeTurnMetadata = core.clone().into();
            assert_eq!(serde_json::to_value(&wire).expect("serialize"), json);
            let read: WireRuntimeTurnMetadata =
                serde_json::from_value(json).expect("deserialize wire turn metadata");
            assert_eq!(read, wire);
            assert_eq!(RuntimeTurnMetadata::from(read), core);
        }
        // A bare level is the set form on input.
        let read: WireRuntimeTurnMetadata =
            serde_json::from_value(serde_json::json!({"reasoning_effort": "low"}))
                .expect("a bare level reads");
        assert_eq!(
            read.reasoning_effort,
            Some(WireTurnMetadataOverride::Set(EffortLevel::Low))
        );
        let error = serde_json::from_value::<WireRuntimeTurnMetadata>(
            serde_json::json!({"reasoning_effort": "x_high"}),
        )
        .expect_err("`x_high` is not a level on a turn")
        .to_string();
        assert!(error.contains("`xhigh`"), "{error}");
    }
}
