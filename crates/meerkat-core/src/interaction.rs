//! Interaction types for the core agent loop.
//!
//! These types provide a simplified adapter layer in core (no comms dependency).
//! `CommsContent` in meerkat-comms remains canonical with richer types.
//! The comms runtime converts at the boundary.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

use crate::comms::{
    PeerId, PeerLifecycleKind, PeerName, PeerRoute, SUPERVISOR_BRIDGE_INTENT, SenderContentTaint,
    TrustedPeerDescriptor,
};
use crate::types::{ContentBlock, HandlingMode, RenderMetadata};

/// Unique identifier for an interaction.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct InteractionId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

#[allow(
    clippy::new_without_default,
    reason = "default construction must not silently mint a durable interaction identity"
)]
impl InteractionId {
    /// Mint an identity before the first canonical mutation of an interaction.
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl std::fmt::Display for InteractionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Durable correlation identity for one delegated objective.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjectiveId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

impl ObjectiveId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ObjectiveId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for ObjectiveId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Typed status for response interactions.
///
/// Mirrors `CommsStatus` from `meerkat-comms` — the comms runtime converts at the boundary.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    Accepted,
    Completed,
    Failed,
}

/// Terminality projection for a typed `ResponseStatus`.
///
/// Runtime-backed peer ingress receives this as part of the typed
/// `PeerIngressClassification` emitted by the machine authority. Downstream
/// runtime/public projections must consume that carried terminality instead of
/// re-matching raw response status after admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TerminalityClass {
    Progress,
    Terminal { disposition: TerminalDisposition },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TerminalDisposition {
    Completed,
    Failed,
}

/// Simplified interaction content for the core agent loop.
///
/// This is an adapter type — `CommsContent` in meerkat-comms has richer types
/// (`MessageIntent`, `CommsStatus`, etc.). The comms runtime converts at the boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InteractionContent {
    /// A simple text message.
    Message {
        body: String,
        /// Optional multimodal content blocks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        /// The delivery this message answers, as its sender declared it in
        /// the signed envelope (`reply_to_peer` sets it). Advisory: it labels
        /// the message and never routes or authorizes anything.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<InteractionId>,
    },
    /// Authenticated peer message whose signed envelope carried an exact
    /// recipient residency. Runtime admission validates the mandatory fence
    /// before projecting this to ordinary peer-message work semantics.
    IncarnationFencedMessage {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        expected_recipient: crate::comms::PeerRecipientIncarnation,
    },
    /// A request for the agent to perform an action.
    Request {
        intent: String,
        params: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
    },
    /// A response to a previous request.
    Response {
        in_reply_to: InteractionId,
        status: ResponseStatus,
        result: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
    },
}

/// An interaction drained from the inbox, ready for classification.
#[derive(Debug, Clone)]
pub struct InboxInteraction {
    /// Unique identifier for this interaction.
    pub id: InteractionId,
    /// Machine route identity for peer senders. Plain external events leave
    /// this unset because they are source-labelled, not peer-routed.
    pub from_route: Option<PeerId>,
    /// Who sent this interaction (peer display name or source label).
    pub from: String,
    /// The interaction content.
    pub content: InteractionContent,
    /// Pre-rendered text suitable for injection into an LLM session.
    pub rendered_text: String,
    /// Runtime-owned handling hint for ordinary work admitted from plain events.
    pub handling_mode: HandlingMode,
    /// Optional normalized rendering metadata carried alongside the interaction.
    pub render_metadata: Option<RenderMetadata>,
    /// Sender-declared content taint carried inside the signed envelope, when
    /// the sender made a declaration. `None` means "no declaration" — a real
    /// third state that must never be coalesced into
    /// [`SenderContentTaint::Clean`]. This is content-adjacent payload (like
    /// `render_metadata`): it makes no admission or routing decision.
    pub sender_taint: Option<SenderContentTaint>,
    /// Durable objective causality carried by host injection or a signed peer
    /// envelope. This is correlation only; it grants no conclusion authority.
    pub objective_id: Option<ObjectiveId>,
}

/// Canonical model-facing text projection for an external event.
///
/// The visible identity of an external event is its source label
/// (`webhook`, `rpc`, `stdin`, etc.). Optional body text may follow, but
/// structured payload remains typed metadata rather than prompt text.
pub fn format_external_event_projection(source_name: &str, body: Option<&str>) -> String {
    let label = format!("External event via {source_name}");
    let body = body.map(str::trim).filter(|body| !body.is_empty());

    match body {
        Some(body) => format!("{label}: {body}"),
        None => label,
    }
}

/// The line a model reads after peer content whose sender declared it
/// tainted.
pub const SENDER_TAINT_MARKER: &str = "[sender declared this content tainted]";

/// Canonical model-facing text projection for a peer message.
pub fn format_peer_message_projection(from_peer: &str, body: &str) -> String {
    format!("Peer message from {from_peer}:\n{body}")
}

/// Schema-shaped model-facing `send_response` call affordance.
///
/// This helper owns the field names used when a prompt tells a model how to
/// answer a correlated peer request. The MCP `SendResponseInput` schema must
/// accept the object rendered here; comms tests pin that boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendResponseCallProjection {
    pub peer_id: PeerId,
    pub display_name: Option<String>,
    pub in_reply_to: String,
}

impl SendResponseCallProjection {
    pub const TOOL_NAME: &'static str = "send_response";
    pub const PEER_ID_FIELD: &'static str = "peer_id";
    pub const DISPLAY_NAME_FIELD: &'static str = "display_name";
    pub const IN_REPLY_TO_FIELD: &'static str = "in_reply_to";
    pub const STATUS_FIELD: &'static str = "status";
    pub const RESULT_FIELD: &'static str = "result";

    pub fn new(
        peer_id: PeerId,
        display_name: Option<&str>,
        in_reply_to: impl Into<String>,
    ) -> Self {
        Self {
            peer_id,
            display_name: display_name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned),
            in_reply_to: in_reply_to.into(),
        }
    }

    /// A concrete, schema-valid example argument object for a completed reply.
    ///
    /// The model may replace `status` with `"failed"`. Public result payloads
    /// are typed by the comms contract, so the generic projection omits a
    /// result body instead of advertising arbitrary JSON.
    pub fn completed_example_args(&self) -> Value {
        let mut args = serde_json::Map::new();
        args.insert(
            Self::PEER_ID_FIELD.to_string(),
            Value::String(self.peer_id.to_string()),
        );
        if let Some(display_name) = &self.display_name {
            args.insert(
                Self::DISPLAY_NAME_FIELD.to_string(),
                Value::String(display_name.clone()),
            );
        }
        args.insert(
            Self::IN_REPLY_TO_FIELD.to_string(),
            Value::String(self.in_reply_to.clone()),
        );
        args.insert(
            Self::STATUS_FIELD.to_string(),
            Value::String("completed".to_string()),
        );
        Value::Object(args)
    }

    pub fn instruction_text(&self) -> String {
        let args = serde_json::to_string(&self.completed_example_args())
            .unwrap_or_else(|_| "{}".to_string());
        format!(
            "Reply with {} with arguments {args}. Use status=\"failed\" instead of \"completed\" when the request cannot be fulfilled, and include result only when the request contract provides a typed result payload.",
            Self::TOOL_NAME
        )
    }
}

/// Canonical model-facing text projection for a correlated peer request.
pub fn format_peer_request_projection(
    from_peer_id: PeerId,
    display_name: Option<&str>,
    request_id: impl std::fmt::Display,
    intent: &str,
    params: &Value,
) -> String {
    let params_str = if params.is_null() || matches!(params, Value::Object(map) if map.is_empty()) {
        String::new()
    } else {
        format!(
            "\nParams: {}",
            serde_json::to_string_pretty(params).unwrap_or_default()
        )
    };
    let request_id = request_id.to_string();
    let display_suffix = display_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| format!(" (display_name: {name})"))
        .unwrap_or_default();
    let response_call =
        SendResponseCallProjection::new(from_peer_id, display_name, request_id.clone());

    format!(
        "Peer request from peer_id {from_peer_id}{display_suffix} (id: {request_id})\n\
         Intent: {intent}{params_str}\n\
         Request ID: {request_id}\n\
         \n\
         This is a correlated peer request. {} \
         Do not answer this request with send_message.",
        response_call.instruction_text()
    )
}

/// Canonical model-facing text projection for a one-way peer lifecycle notice
/// (member-kickoff status). Unlike a request it names no request id and asks
/// for no reply: the notice is status the agent may use, not work it owes.
pub fn format_peer_lifecycle_projection(
    from_peer_id: Option<PeerId>,
    display_name: Option<&str>,
    kind: &str,
    params: &Value,
) -> String {
    let params_str = if params.is_null() || matches!(params, Value::Object(map) if map.is_empty()) {
        String::new()
    } else {
        format!(
            "\nParams: {}",
            serde_json::to_string_pretty(params).unwrap_or_default()
        )
    };
    let display_name = display_name.map(str::trim).filter(|name| !name.is_empty());
    let sender = match (from_peer_id, display_name) {
        (Some(peer_id), Some(name)) => format!("peer_id {peer_id} (display_name: {name})"),
        (Some(peer_id), None) => format!("peer_id {peer_id}"),
        (None, Some(name)) => name.to_string(),
        (None, None) => "peer".to_string(),
    };
    format!(
        "Peer lifecycle notice from {sender}\n\
         Kind: {kind}{params_str}\n\
         \n\
         This is a one-way status notice, not a request. No peer reply is required. \
         Do not call send_response or send_message for it. Complete the current \
         local turn with a short, nonempty final response recording any action \
         taken, or that no action is needed."
    )
}

/// Canonical model-facing text projection for a peer response.
pub fn format_peer_response_projection(
    from_peer: &str,
    in_reply_to: impl std::fmt::Display,
    status: ResponseStatus,
    result: &Value,
) -> String {
    let status_str = match status {
        ResponseStatus::Accepted => "accepted",
        ResponseStatus::Completed => "completed",
        ResponseStatus::Failed => "failed",
    };
    let result_str = if result.is_null() || matches!(result, Value::Object(map) if map.is_empty()) {
        String::new()
    } else {
        format!(
            "\nResult: {}",
            serde_json::to_string_pretty(result).unwrap_or_default()
        )
    };

    format!(
        "Peer response from {from_peer} (to request: {in_reply_to})\n\
         Status: {status_str}{result_str}"
    )
}

/// Canonical model-facing text projection for a peer ack.
pub fn format_peer_ack_projection(from_peer: &str, in_reply_to: impl std::fmt::Display) -> String {
    format!("Peer ack from {from_peer} (to request: {in_reply_to})")
}

/// Classification result for incoming peer/event traffic.
///
/// Stored with each inbox entry at ingress time. Downstream consumers
/// switch on this enum instead of re-classifying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerInputClass {
    /// A peer message that should route through canonical runtime admission.
    ActionableMessage,
    /// A peer request that should route through canonical runtime admission.
    ActionableRequest,
    /// A non-terminal response to a previous outbound request.
    ResponseProgress,
    /// A terminal response to a previous outbound request.
    ResponseTerminal,
    /// Peer added lifecycle event.
    PeerLifecycleAdded,
    /// Peer retired lifecycle event.
    PeerLifecycleRetired,
    /// Peer unwired lifecycle event.
    PeerLifecycleUnwired,
    /// Member kickoff status notice (any `mob.kickoff_*` lifecycle kind; the
    /// classification's `lifecycle_kind` names which). Visible to the
    /// receiving agent, never a request: no inbound request record, no reply.
    PeerLifecycleKickoff,
    /// A request whose intent is in the silent-intents set (inline-only, no LLM turn).
    SilentRequest,
    /// An ack envelope (filtered at ingress, never reaches agent loop).
    Ack,
    /// A plain (unauthenticated) event from an external source.
    PlainEvent,
}

/// Pure typed mirror of the actionable grouping the MeerkatMachine PeerIngress
/// region encodes on its classification effect. This is NOT consumed by the
/// live admission path (comms mirrors the machine-emitted `actionable` bit on
/// `PeerIngressClassification`); it exists only so the core-side
/// [`PeerIngressClassification`] constructors stay coherent with the machine
/// and so the parity test can assert agreement. The many-to-one
/// class->actionable POLICY lives in the canonical machine DSL, not here —
/// mirroring the `work_graph_error_kind` precedent where the variant map is a
/// pure projection while the grouping policy is machine-owned.
const fn peer_input_class_actionable_grouping(class: PeerInputClass) -> bool {
    matches!(
        class,
        PeerInputClass::ActionableMessage
            | PeerInputClass::ActionableRequest
            | PeerInputClass::ResponseProgress
            | PeerInputClass::ResponseTerminal
            | PeerInputClass::PlainEvent
            | PeerInputClass::PeerLifecycleKickoff
    )
}

/// Typed auth exemption recognized by peer ingress authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PeerIngressAuthExemption {
    /// Supervisor bridge bootstrap request.
    SupervisorBridge,
}

impl PeerIngressAuthExemption {
    pub const fn intent(self) -> &'static str {
        match self {
            Self::SupervisorBridge => SUPERVISOR_BRIDGE_INTENT,
        }
    }

    pub fn matches_intent(self, intent: &str) -> bool {
        self.intent() == intent
    }
}

/// Auth decision attached to a classified peer ingress item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeerIngressAuthDecision {
    /// Sender must be trusted when peer auth is required.
    Required,
    /// The item is allowed through the trust gate for a typed bootstrap reason.
    Exempt(PeerIngressAuthExemption),
}

impl PeerIngressAuthDecision {
    pub const fn is_exempt(self) -> bool {
        matches!(self, Self::Exempt(_))
    }
}

/// How the transport established the sender of one queued peer ingress
/// item, as the comms layer observed it when it admitted the item. A fact,
/// never a trust decision: trust and routing still come from the admitted
/// ingress fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PeerIngressSenderAuthentication {
    /// Nothing established the sender: an open-auth listener (which never
    /// checks a signature, so the envelope's own `from` is a claim), a plain
    /// event, or an item admitted without transport evidence.
    #[default]
    Unverified,
    /// The listener verified the envelope's signature against the sender key
    /// it names before the item was admitted.
    SignatureVerified,
    /// An in-process delivery: the sending runtime built the envelope from
    /// its own keypair in this process, so no remote party chose the sender.
    InProcess,
}

impl PeerIngressSenderAuthentication {
    /// Whether the sender's identity was established by the transport, not
    /// only claimed by the envelope.
    pub const fn is_established(self) -> bool {
        matches!(self, Self::SignatureVerified | Self::InProcess)
    }
}

/// The governed work a peer send was made under, carried with an
/// in-process delivery to its receiver.
///
/// The native runtime mints it from the admitted associations of the run it
/// stages, attaches it to that run's work authorization, and reads it back
/// at the receiver (`meerkat_runtime::input_authority::GovernedPeerOrigin`).
/// Everything between holds it opaque: a comms tool takes it only from its
/// dispatch context, never from its arguments, and the comms layer carries it
/// unchanged through the in-process lane only. It is never serialized, so a
/// delivery over a network carries none. It is no permission: the
/// receiver's host binds and admits the delivery under its own owners.
#[derive(Clone)]
pub struct GovernedSendOrigin(Arc<dyn std::any::Any + Send + Sync>);

impl GovernedSendOrigin {
    /// Wrap the native runtime's own facts. Only the native runtime mints
    /// one; a receiver reads back only the runtime's own type.
    #[doc(hidden)]
    pub fn __from_runtime_facts(facts: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        Self(facts)
    }

    /// The native runtime's facts, for the runtime to read back.
    #[doc(hidden)]
    pub fn __runtime_facts(&self) -> &Arc<dyn std::any::Any + Send + Sync> {
        &self.0
    }
}

impl std::fmt::Debug for GovernedSendOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GovernedSendOrigin([process-local])")
    }
}

/// Typed peer convention admitted at the peer-ingress seam.
///
/// This is the core-side ingress convention, not a rendered prompt. Runtime
/// prompt/schema projections derive from it after admission so `InboxInteraction::from`
/// never has to carry both display and canonical identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerIngressConvention {
    Message,
    Request {
        request_id: String,
        intent: String,
    },
    Response {
        in_reply_to: InteractionId,
        status: ResponseStatus,
    },
    Ack {
        in_reply_to: InteractionId,
    },
    Lifecycle {
        kind: PeerLifecycleKind,
        peer: String,
    },
    PlainEvent {
        source_name: String,
        input_identity: Option<crate::service::StartTurnInputIdentity>,
    },
}

/// Typed fact admitted at the peer-ingress seam.
///
/// The legacy `InboxInteraction::from` field remains a compatibility display
/// label. Runtime routing, trust, bridge response resolution, and prompt/schema
/// projection must consume the matching typed field on this fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressFact {
    /// Interaction/correlation identifier stamped at ingress.
    pub interaction_id: InteractionId,
    /// Pre-computed ingress class.
    pub class: PeerInputClass,
    /// Coarse admitted kind.
    pub kind: PeerIngressKind,
    /// Canonical comms peer id. This is the runtime prompt/schema peer id.
    pub canonical_peer_id: Option<PeerId>,
    /// Human-facing display label for diagnostics and legacy rendered text.
    pub display_name: Option<PeerName>,
    /// Ed25519 signing public key / trust subject when ingress was signed.
    pub signing_pubkey: Option<[u8; 32]>,
    /// Resolved route/binding handle for replies to this sender.
    pub route: Option<PeerRoute>,
    /// Source-confined callback endpoint for a response to this exact
    /// request. This is populated only for signature-verified TCP ingress by
    /// combining the kernel-observed source IP with the signed, nonzero
    /// `reply_endpoint` port. The sender-selected host is discarded; payload
    /// addresses, UDS, and open-auth ingress never populate this field. It is
    /// not a durable trust route.
    pub declared_reply_endpoint: Option<crate::comms::PeerAddress>,
    /// Auth decision used by peer ingress admission.
    pub auth: Option<PeerIngressAuthDecision>,
    /// Typed peer convention admitted at ingress.
    pub convention: PeerIngressConvention,
}

/// Sender identity admitted with a peer ingress fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressIdentity {
    pub canonical_peer_id: PeerId,
    pub display_label: String,
    pub signing_pubkey: Option<[u8; 32]>,
    pub convention: PeerIngressConvention,
}

impl PeerIngressIdentity {
    pub fn new(
        canonical_peer_id: PeerId,
        display_label: impl Into<String>,
        convention: PeerIngressConvention,
    ) -> Self {
        Self {
            canonical_peer_id,
            display_label: display_label.into(),
            signing_pubkey: None,
            convention,
        }
    }

    pub fn with_signing_pubkey(mut self, signing_pubkey: [u8; 32]) -> Self {
        self.signing_pubkey = Some(signing_pubkey);
        self
    }
}

impl PeerIngressFact {
    pub fn peer(
        interaction_id: InteractionId,
        class: PeerInputClass,
        kind: PeerIngressKind,
        auth: Option<PeerIngressAuthDecision>,
        identity: PeerIngressIdentity,
    ) -> Self {
        let PeerIngressIdentity {
            canonical_peer_id,
            display_label,
            signing_pubkey,
            convention,
        } = identity;
        let display_name = PeerName::new(display_label).ok();
        let route = Some(match &display_name {
            Some(name) => PeerRoute::with_display_name(canonical_peer_id, name.clone()),
            None => PeerRoute::new(canonical_peer_id),
        });
        Self {
            interaction_id,
            class,
            kind,
            canonical_peer_id: Some(canonical_peer_id),
            display_name,
            signing_pubkey,
            route,
            declared_reply_endpoint: None,
            auth,
            convention,
        }
    }

    pub fn plain_event(
        interaction_id: InteractionId,
        source_name: impl Into<String>,
        class: PeerInputClass,
        kind: PeerIngressKind,
        input_identity: Option<crate::service::StartTurnInputIdentity>,
    ) -> Self {
        let source_name = source_name.into();
        Self {
            interaction_id,
            class,
            kind,
            canonical_peer_id: None,
            display_name: None,
            signing_pubkey: None,
            route: None,
            declared_reply_endpoint: None,
            auth: None,
            convention: PeerIngressConvention::PlainEvent {
                source_name,
                input_identity,
            },
        }
    }

    /// Attach the source-confined callback projected from a signature-verified
    /// TCP Request. Kept as a builder so non-request ingress constructors
    /// cannot accidentally inherit endpoint state. Callers must never pass a
    /// raw envelope, decoded payload, or sender-selected address here.
    pub fn with_declared_reply_endpoint(
        mut self,
        endpoint: Option<crate::comms::PeerAddress>,
    ) -> Self {
        self.declared_reply_endpoint = endpoint;
        self
    }

    pub fn canonical_peer_id_string(&self) -> Option<String> {
        self.canonical_peer_id.map(|peer_id| peer_id.as_str())
    }

    pub fn display_label(&self) -> Option<String> {
        self.display_name.as_ref().map(PeerName::as_string)
    }

    pub fn diagnostic_label(&self) -> String {
        self.display_label()
            .or_else(|| self.canonical_peer_id_string())
            .unwrap_or_else(|| "<unknown-peer-ingress>".to_string())
    }

    pub fn plain_event_source_name(&self) -> Option<&str> {
        match &self.convention {
            PeerIngressConvention::PlainEvent { source_name, .. } => Some(source_name.as_str()),
            _ => None,
        }
    }
}

/// Typed output of machine-owned peer ingress classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressClassification {
    pub class: PeerInputClass,
    /// Machine-owned actionable grouping verdict. The MeerkatMachine PeerIngress
    /// region encodes which input classes wake the actionable runtime-ingress
    /// consumer and emits this bit on its classification effect; downstream
    /// shells mirror it rather than re-deriving the many-to-one
    /// class->actionable POLICY.
    pub actionable: bool,
    pub kind: PeerIngressKind,
    pub auth: PeerIngressAuthDecision,
    pub lifecycle_kind: Option<PeerLifecycleKind>,
    pub response_terminality: Option<TerminalityClass>,
}

impl PeerIngressClassification {
    pub const fn required(class: PeerInputClass, kind: PeerIngressKind) -> Self {
        Self {
            class,
            actionable: peer_input_class_actionable_grouping(class),
            kind,
            auth: PeerIngressAuthDecision::Required,
            lifecycle_kind: None,
            response_terminality: None,
        }
    }
}

/// Parsed transport facts for one peer-envelope ingress item.
///
/// This is intentionally a typed adapter shape: comms may parse the envelope
/// mechanics into this struct, but generated peer-ingress authority owns all
/// semantic classification derived from it.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerIngressEnvelopeFacts {
    pub item_id: String,
    pub from_peer: String,
    pub from_peer_id: PeerId,
    pub kind: PeerIngressEnvelopeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PeerIngressEnvelopeKind {
    Message {
        body: String,
    },
    Request {
        intent: String,
        params: Value,
    },
    Lifecycle {
        kind: PeerLifecycleKind,
        params: Value,
    },
    Response {
        in_reply_to: String,
        status: ResponseStatus,
        result: Value,
    },
    Ack {
        in_reply_to: String,
    },
}

/// Parsed transport facts for one plain external event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressPlainEventFacts {
    pub source_name: String,
    pub body: String,
}

/// Complete typed admission facts produced by peer-ingress classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressAdmission {
    pub classification: PeerIngressClassification,
    /// Canonical sender peer id echoed by the machine classification effect
    /// (the `from_peer_id` fact on `ClassifyExternalEnvelope`). `None` only
    /// for plain-event classification, which has no peer sender identity.
    /// Consumers must build the admitted sender identity from this fact, not
    /// from a shell-local copy of the transport input.
    pub from_peer_id: Option<PeerId>,
    pub lifecycle_peer: Option<String>,
    pub request_id: Option<String>,
    pub rendered_text: String,
}

/// Admission-time observations for one classified peer envelope.
///
/// The shell may observe these facts while holding the classified queue lock,
/// but the peer-ingress authority owns the derived admission outcome and public
/// phase emitted from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressReceiveFacts {
    pub kind: PeerIngressKind,
    pub current_phase: PeerIngressAuthorityPhase,
    pub auth_required: bool,
    pub auth_exempt: bool,
    pub trusted: bool,
    pub queued_work_present: bool,
    pub queue_closed: bool,
    pub queue_capacity_available: bool,
}

/// Machine-owned receive/admission result for a classified peer envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressReceiveAuthority {
    pub outcome: PeerIngressReceiveOutcome,
    pub admission_diagnostic: Option<PeerIngressAdmissionDiagnostic>,
    pub authority_phase: PeerIngressAuthorityPhase,
}

/// Machine-owned admission outcome for peer ingress receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerIngressReceiveOutcome {
    Admitted,
    DroppedUntrustedSender,
    DroppedSessionClosed,
    DroppedInboxFull,
}

/// Dequeue-time observations for one classified ingress entry.
///
/// These are queue mechanics only. The peer-ingress authority owns whether the
/// observation changes the public phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressDequeueFacts {
    pub kind: PeerIngressKind,
    pub auth: PeerIngressAuthDecision,
    pub queued_work_remaining: bool,
}

/// Machine-owned phase result after a classified dequeue observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressDequeueAuthority {
    pub authority_phase: PeerIngressAuthorityPhase,
}

/// Derive model-facing text after typed peer ingress admission.
///
/// Classification is the authority. This renderer only projects already
/// admitted facts into prompt text, so callers cannot change routing or auth
/// by editing prose formatting.
pub fn render_peer_ingress_admitted_text(
    facts: &PeerIngressEnvelopeFacts,
    classification: &PeerIngressClassification,
) -> String {
    match &facts.kind {
        PeerIngressEnvelopeKind::Message { body } => {
            format_peer_message_projection(&facts.from_peer, body)
        }
        PeerIngressEnvelopeKind::Request { intent, params } => {
            if classification.lifecycle_kind.is_some() {
                String::new()
            } else {
                format_peer_request_projection(
                    facts.from_peer_id,
                    Some(&facts.from_peer),
                    facts.item_id.as_str(),
                    intent,
                    params,
                )
            }
        }
        // Topology notices are consumed silently; only the visible kickoff
        // notices render model-facing text.
        PeerIngressEnvelopeKind::Lifecycle { kind, params }
            if classification.class == PeerInputClass::PeerLifecycleKickoff =>
        {
            format_peer_lifecycle_projection(
                Some(facts.from_peer_id),
                Some(&facts.from_peer),
                kind.as_str(),
                params,
            )
        }
        PeerIngressEnvelopeKind::Lifecycle { .. } => String::new(),
        PeerIngressEnvelopeKind::Response {
            in_reply_to,
            status,
            result,
        } => format_peer_response_projection(&facts.from_peer, in_reply_to, *status, result),
        PeerIngressEnvelopeKind::Ack { in_reply_to } => {
            format_peer_ack_projection(&facts.from_peer, in_reply_to)
        }
    }
}

/// Canonical peer/event ingress candidate handed to runtime admission.
///
/// This is the typed, machine-authored drain unit for runtime-backed peer
/// ingress. It preserves ingress classification so downstream code does not
/// re-derive semantics after drain.
#[derive(Debug, Clone)]
pub struct PeerInputCandidate {
    /// The original interaction data.
    pub interaction: InboxInteraction,
    /// Typed admitted ingress fact. Consumers must use this for canonical peer
    /// identity, display labels, trust subjects, route handles, and convention.
    pub ingress: PeerIngressFact,
    /// For lifecycle events, the peer name that was added/retired.
    pub lifecycle_peer: Option<String>,
    /// For response events, the machine-owned progress/terminal classifier.
    pub response_terminality: Option<TerminalityClass>,
}

impl PeerInputCandidate {
    pub fn new(
        interaction: InboxInteraction,
        ingress: PeerIngressFact,
        lifecycle_peer: Option<String>,
    ) -> Self {
        Self {
            interaction,
            ingress,
            lifecycle_peer,
            response_terminality: None,
        }
    }

    pub fn class(&self) -> PeerInputClass {
        self.ingress.class
    }

    pub fn kind(&self) -> PeerIngressKind {
        self.ingress.kind
    }

    pub fn auth(&self) -> Option<PeerIngressAuthDecision> {
        self.ingress.auth
    }

    /// Canonical sender peer id admitted at ingress.
    ///
    /// Delegates to the single owner on the admitted ingress fact
    /// (`PeerIngressFact::canonical_peer_id`), which runtime-backed ingress
    /// populates from the machine-echoed `PeerIngressClassified` effect.
    /// `None` only for plain events, which have no peer sender identity.
    pub fn from_peer_id(&self) -> Option<PeerId> {
        self.ingress.canonical_peer_id
    }
}

/// Coarse source kind for a queued peer-ingress item.
///
/// This is a diagnostic shape for MeerkatMachine mapping work. It records the
/// kind that was admitted at ingress without exposing transport internals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerIngressKind {
    Message,
    Request,
    Response,
    Ack,
    PlainEvent,
}

/// Display-only peer or source label captured for ingress diagnostics.
///
/// This is deliberately not a routing, trust, or admission identity. Canonical
/// peer authority lives in the admitted ingress fact and runtime/machine
/// admission state; snapshot rows only expose this label so operators can read
/// queue diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressDiagnosticDisplay(String);

impl PeerIngressDiagnosticDisplay {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PeerIngressDiagnosticDisplay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Diagnostic copy of the admission-time trust observation for a queued item.
///
/// This records what admission observed when the item was queued. It is not a
/// live trust oracle and must not be used to reconstruct routing or admission
/// authority from a snapshot row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerIngressAdmissionDiagnostic {
    TrustedAtAdmission,
    UntrustedAtAdmission,
}

impl PeerIngressAdmissionDiagnostic {
    pub const fn from_trusted(trusted: bool) -> Self {
        if trusted {
            Self::TrustedAtAdmission
        } else {
            Self::UntrustedAtAdmission
        }
    }

    pub const fn trusted_at_admission(self) -> bool {
        matches!(self, Self::TrustedAtAdmission)
    }
}

/// Snapshot of one queued peer-ingress item.
///
/// Snapshot rows are diagnostics derived from the canonical admitted ingress
/// candidate. They are intentionally incomplete for route/trust reconstruction:
/// peer labels are display-only, correlation ids are typed, and admission
/// details are diagnostic copies rather than authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressEntrySnapshot {
    /// Stable typed ingress-time identity for this queued raw item.
    pub raw_item_id: InteractionId,
    /// Interaction/correlation identifier when one exists.
    pub interaction_id: Option<InteractionId>,
    /// Pre-computed ingress classification.
    pub class: PeerInputClass,
    /// Machine-owned actionable grouping verdict carried at ingress time.
    /// Mirrors the MeerkatMachine PeerIngress classification effect; consumers
    /// filter on this bit instead of re-deriving the class->actionable grouping.
    pub actionable: bool,
    /// Sender-visible completion contract fixed at classification time.
    pub delivery_contract: PeerIngressDeliveryContract,
    /// Coarse admitted kind.
    pub kind: PeerIngressKind,
    /// Display-only sender label, if applicable. Not route/trust authority.
    pub from_peer_display: Option<PeerIngressDiagnosticDisplay>,
    /// Canonical sender peer id fixed at ingress time, if applicable.
    pub canonical_peer_id: Option<PeerId>,
    /// Display peer name fixed at ingress time, if applicable.
    pub display_name: Option<PeerName>,
    /// Signing public key / trust subject fixed at ingress time, if applicable.
    pub signing_pubkey: Option<[u8; 32]>,
    /// Resolved reply route fixed at ingress time, if applicable.
    pub route: Option<PeerRoute>,
    /// Display-only lifecycle peer label, if applicable. Not route/trust authority.
    pub lifecycle_peer_display: Option<PeerIngressDiagnosticDisplay>,
    /// Request envelope id or reply-to correlation when one exists.
    pub request_correlation_id: Option<InteractionId>,
    /// Auth decision used by peer ingress admission, if this queued entry came
    /// from authenticated peer transport. Plain events leave this unset.
    pub auth: Option<PeerIngressAuthDecision>,
    /// Admission-time trust diagnostic, when peer authority owns the entry.
    /// Plain external events leave this unset.
    pub admission_diagnostic: Option<PeerIngressAdmissionDiagnostic>,
    /// Machine-owned response progress/terminal classifier when this entry is
    /// a response.
    pub response_terminality: Option<TerminalityClass>,
}

/// How a peer-ingress item left the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PeerIngressDeliveredOutcome {
    /// The runtime's durable admission answered the exact queue claim with
    /// this typed outcome.
    Runtime(PeerIngressTerminalOutcomeKind),
    /// The item was handed to the volatile control consumer. No runtime
    /// admission stands behind it.
    VolatileHandedOff,
}

/// One item the queue handed off, as the queue's owner recorded it at the
/// exact hand-off: who sent it, what it was, when it entered and left the
/// queue, and how it left. It holds no content.
///
/// These rows are typed state of the queue, written at claim commit. They are
/// diagnostics: the sender labels are the ones fixed at ingress, and nothing
/// here is route, trust or dequeue authority.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerIngressDeliveredSnapshot {
    /// Stable typed ingress-time identity of the raw item.
    pub raw_item_id: InteractionId,
    /// Interaction/correlation identifier when one exists.
    pub interaction_id: Option<InteractionId>,
    /// Ingress classification fixed when the item was queued.
    pub class: PeerInputClass,
    /// Coarse admitted kind.
    pub kind: PeerIngressKind,
    /// Canonical sender peer id fixed at ingress time, if applicable.
    pub canonical_peer_id: Option<PeerId>,
    /// Display peer name fixed at ingress time, if applicable.
    pub display_name: Option<PeerName>,
    /// The runtime input the item became, where the runtime named one.
    pub runtime_input_id: Option<crate::lifecycle::InputId>,
    /// Wall-clock time at which the item entered the queue.
    pub enqueued_at: crate::time_compat::SystemTime,
    /// Wall-clock time at which the queue handed the item off.
    pub delivered_at: crate::time_compat::SystemTime,
    /// How the item left the queue.
    pub outcome: PeerIngressDeliveredOutcome,
}

impl PeerIngressDeliveredSnapshot {
    /// The row of one hand-off that names no sender, no interaction and no
    /// runtime input; the caller sets the ones the hand-off has.
    pub const fn new(
        raw_item_id: InteractionId,
        class: PeerInputClass,
        kind: PeerIngressKind,
        enqueued_at: crate::time_compat::SystemTime,
        delivered_at: crate::time_compat::SystemTime,
        outcome: PeerIngressDeliveredOutcome,
    ) -> Self {
        Self {
            raw_item_id,
            interaction_id: None,
            class,
            kind,
            canonical_peer_id: None,
            display_name: None,
            runtime_input_id: None,
            enqueued_at,
            delivered_at,
            outcome,
        }
    }
}

/// What a queue keeps of one sender's hand-offs: that sender's own most
/// recent ones, recorded by the queue's owner at the exact hand-off.
///
/// Each sender has its own entry and its own bound on its rows: however much
/// one sender sends, only its own oldest rows leave. An entry exists only
/// while it holds a row, and a queue keeps entries for at most
/// [`PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED`] senders, so whether a
/// sender has an entry can depend on how many other senders handed off
/// since. There is no count over a sender's whole life. A peer lifecycle
/// notice is no sender's item here: it has no row in an entry (see
/// [`PeerIngressInboxSnapshot::recent_delivered_lifecycle`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerIngressSenderDelivered {
    /// Canonical sender peer id fixed at ingress time.
    pub canonical_peer_id: PeerId,
    /// The display name the sender's most recent item carried, if any.
    pub display_name: Option<PeerName>,
    /// This sender's most recent hand-offs, oldest first: at least one and
    /// at most [`PEER_INGRESS_RECENT_DELIVERED_PER_SENDER`] of them.
    pub recent: Vec<PeerIngressDeliveredSnapshot>,
}

impl PeerIngressSenderDelivered {
    /// The entry of `canonical_peer_id` with no row yet.
    pub const fn new(canonical_peer_id: PeerId) -> Self {
        Self {
            canonical_peer_id,
            display_name: None,
            recent: Vec::new(),
        }
    }
}

/// How many handed-off items that name no sender peer a queue keeps in
/// [`PeerIngressInboxSnapshot::recent_delivered_without_sender`], and how
/// many peer lifecycle notices in
/// [`PeerIngressInboxSnapshot::recent_delivered_lifecycle`].
pub const PEER_INGRESS_RECENT_DELIVERED_CAPACITY: usize = 64;

/// How many of one sender's handed-off items a queue keeps in that sender's
/// [`PeerIngressSenderDelivered::recent`].
pub const PEER_INGRESS_RECENT_DELIVERED_PER_SENDER: usize = 16;

/// How many senders a queue keeps handed-off rows of at once. When one more
/// sender hands off, the queue drops everything it keeps of the sender whose
/// own last hand-off is the oldest: that sender has no entry any more. How
/// much one sender sends never decides that: only how many different senders
/// hand off.
pub const PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED: usize = 256;

/// When one queued item entered the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PeerIngressQueuedAt {
    /// The queued item: [`PeerIngressEntrySnapshot::raw_item_id`].
    pub raw_item_id: InteractionId,
    /// Wall-clock time of the receiving process at which the item entered
    /// the queue. A reader derives the item's queue age from it. It is a
    /// diagnostic clock, not an ordering authority: the FIFO order is.
    pub enqueued_at: crate::time_compat::SystemTime,
}

impl PeerIngressQueuedAt {
    pub const fn new(
        raw_item_id: InteractionId,
        enqueued_at: crate::time_compat::SystemTime,
    ) -> Self {
        Self {
            raw_item_id,
            enqueued_at,
        }
    }
}

/// The peer-ingress queue as a reader of a member's inbox needs it, taken in
/// one reading: the queued surface, when each queued item entered the queue,
/// the queue's bound, and what the queue handed off.
///
/// This is the type to use for a read of the queue.
/// [`PeerIngressQueueSnapshot`] keeps answering what it answered and is the
/// `queue` member here, unchanged; the facts beside it are new and live in
/// this type, so that the released type did not have to grow.
///
/// Everything here is a read-only projection of typed state the queue's owner
/// writes: it holds no content of any message, and nothing in it is route,
/// trust or dequeue authority. It lives in the process: a restart starts the
/// delivered record empty.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct PeerIngressInboxSnapshot {
    /// The queued surface, exactly as
    /// `CommsRuntime::peer_ingress_queue_snapshot` answers it.
    pub queue: PeerIngressQueueSnapshot,
    /// When each item of `queue.queued_entries` entered the queue, in the
    /// queue's order: one per queued item.
    pub queued_at: Vec<PeerIngressQueuedAt>,
    /// How many items the queue holds at most: the bound `queue.total_count`
    /// is read against. Zero only in a snapshot no queue produced.
    pub capacity: usize,
    /// The most recently handed-off items that name NO sender peer (a plain
    /// external event), oldest first: at most
    /// [`PEER_INGRESS_RECENT_DELIVERED_CAPACITY`] of them. An item with a
    /// sender is kept in that sender's own entry of `delivered_by_sender`,
    /// never here, so no sender's traffic moves a row of this list.
    pub recent_delivered_without_sender: Vec<PeerIngressDeliveredSnapshot>,
    /// The most recently handed-off peer lifecycle notices (a peer was added,
    /// retired or unwired), oldest first: at most
    /// [`PEER_INGRESS_RECENT_DELIVERED_CAPACITY`] of them. A notice is about
    /// another peer than the one that carried it, so it is kept here and in
    /// no sender's entry of `delivered_by_sender`.
    pub recent_delivered_lifecycle: Vec<PeerIngressDeliveredSnapshot>,
    /// What the queue keeps of each sender's hand-offs: that sender's own
    /// bounded recent rows, the sender whose last hand-off is the oldest
    /// first. An entry is made only for a sender the queue's trust held when
    /// the item was admitted, and exists only while it holds a row: at most
    /// [`PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED`] entries. Nothing is
    /// kept of a sender beyond that bound, and nothing here counts a
    /// sender's hand-offs over the queue's life.
    pub delivered_by_sender: Vec<PeerIngressSenderDelivered>,
    /// Hand-offs of items whose sender peer the queue's trust did not hold at
    /// admission: counted together, with no row and no name.
    pub delivered_from_uncounted_senders: u64,
}

impl PeerIngressInboxSnapshot {
    /// The snapshot of a queue: its queued surface, when each queued item
    /// entered it and its bound, with an empty delivered record.
    pub fn new(
        queue: PeerIngressQueueSnapshot,
        queued_at: Vec<PeerIngressQueuedAt>,
        capacity: usize,
    ) -> Self {
        Self {
            queue,
            queued_at,
            capacity,
            ..Self::default()
        }
    }

    /// The same snapshot with what the queue handed off.
    #[must_use]
    pub fn with_delivered(
        mut self,
        without_sender: Vec<PeerIngressDeliveredSnapshot>,
        lifecycle: Vec<PeerIngressDeliveredSnapshot>,
        by_sender: Vec<PeerIngressSenderDelivered>,
        from_uncounted_senders: u64,
    ) -> Self {
        self.recent_delivered_without_sender = without_sender;
        self.recent_delivered_lifecycle = lifecycle;
        self.delivered_by_sender = by_sender;
        self.delivered_from_uncounted_senders = from_uncounted_senders;
        self
    }

    /// When the queued item `raw_item_id` entered the queue.
    pub fn enqueued_at(
        &self,
        raw_item_id: InteractionId,
    ) -> Option<crate::time_compat::SystemTime> {
        self.queued_at
            .iter()
            .find(|queued| queued.raw_item_id == raw_item_id)
            .map(|queued| queued.enqueued_at)
    }
}

/// Immutable sender-visible contract for one classified ingress item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerIngressDeliveryContract {
    /// Success requires an exact opaque receipt from runtime durable admission.
    DurableRuntime,
    /// Success proves only exact FIFO handoff to a volatile control consumer.
    VolatileControl,
}

/// Non-destructive snapshot of the queued peer-ingress surface.
///
/// This is intentionally queue-shaped rather than a second PeerComms model.
/// It projects the canonical FIFO and exact claim commits without providing a
/// mutation path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeerIngressQueueSnapshot {
    /// Current number of queued peer-ingress entries. This is a read-only
    /// projection of the canonical FIFO, not admission or dequeue authority.
    pub total_count: usize,
    pub actionable_count: usize,
    pub response_count: usize,
    pub lifecycle_count: usize,
    pub silent_request_count: usize,
    pub ack_count: usize,
    pub plain_event_count: usize,
    /// Current FIFO-head claim, if the runtime handover task owns one.
    pub outstanding_claim: Option<PeerIngressClaimSnapshot>,
    /// Number of FIFO-head claim acquisitions. Cancellation and reacquisition
    /// intentionally count as another acquisition.
    pub claim_acquired_count: u64,
    /// Number of exact queue heads successfully handed to either the volatile
    /// control consumer or the durable runtime admission consumer.
    pub handed_off_count: u64,
    /// Number of exact machine receipts that reached Accepted or Deduplicated.
    pub durably_admitted_count: u64,
    /// Number of exact machine receipts that reached any typed terminal
    /// outcome, including Rejected.
    pub runtime_handover_count: u64,
    /// Typed terminal outcomes observed at exact queue-claim commit.
    pub terminal_outcomes: PeerIngressTerminalOutcomeCounts,
    /// Most recent stable raw/runtime correlation committed by the queue. This
    /// is diagnostic evidence, not an idempotency or dequeue capability.
    pub last_delivery_correlation: Option<PeerIngressDeliveryCorrelation>,
    pub queued_entries: Vec<PeerIngressEntrySnapshot>,
}

impl PeerIngressQueueSnapshot {
    /// Current queue depth, derived from the canonical FIFO snapshot.
    pub const fn queue_depth(&self) -> usize {
        self.total_count
    }

    /// Age of the currently outstanding head claim, when one exists.
    pub fn oldest_claim_age(&self) -> Option<Duration> {
        self.outstanding_claim.map(|claim| claim.age)
    }

    /// Completed handoffs to the volatile control consumer, derived from
    /// total completed handoffs minus machine-terminal runtime handovers.
    pub const fn volatile_handed_off_count(&self) -> u64 {
        self.handed_off_count
            .saturating_sub(self.runtime_handover_count)
    }

    /// Current runtime handover state derived from the outstanding claim.
    pub const fn handover_state(&self) -> PeerIngressHandoverState {
        match self.outstanding_claim {
            None => PeerIngressHandoverState::Idle,
            Some(claim) => PeerIngressHandoverState::Claimed {
                claim_id: claim.claim_id,
                raw_item_id: claim.raw_item_id,
                delivery_contract: claim.delivery_contract,
            },
        }
    }
}

/// Read-only projection of the peer-ingress handover state.
///
/// Claim identities here are diagnostic correlation facts. They cannot commit,
/// release, or otherwise authorize mutation of the canonical FIFO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerIngressHandoverState {
    Idle,
    Claimed {
        claim_id: PeerIngressClaimId,
        raw_item_id: InteractionId,
        delivery_contract: PeerIngressDeliveryContract,
    },
}

/// Read-only projection of the one outstanding FIFO-head claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressClaimSnapshot {
    pub claim_id: PeerIngressClaimId,
    pub raw_item_id: InteractionId,
    pub delivery_contract: PeerIngressDeliveryContract,
    pub age: Duration,
}

/// Opaque identity minted for one acquisition of the current queue head.
///
/// This is deliberately distinct from `raw_item_id`: release and reacquire
/// mints a new claim so a stale committer cannot win an ABA race.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PeerIngressClaimId(pub Uuid);

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerIngressClaimCommitFacts {
    pub claim_id: PeerIngressClaimId,
    pub raw_item_id: InteractionId,
    pub class: PeerInputClass,
}

/// Projection-only counters derived from successful exact claim commits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeerIngressTerminalOutcomeCounts {
    pub accepted: u64,
    pub deduplicated: u64,
    pub rejected: u64,
}

/// Stable correlation emitted by the latest exact queue-claim commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressDeliveryCorrelation {
    pub raw_item_id: InteractionId,
    pub interaction_id: Option<InteractionId>,
    pub runtime_input_id: Option<crate::lifecycle::InputId>,
    pub existing_runtime_input_id: Option<crate::lifecycle::InputId>,
    pub outcome: PeerIngressTerminalOutcomeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PeerIngressTerminalOutcomeKind {
    Accepted,
    Deduplicated,
    Rejected,
}

impl PeerIngressTerminalOutcomeKind {
    pub fn is_durable_admission(self) -> bool {
        matches!(self, Self::Accepted | Self::Deduplicated)
    }
}

/// Terminal fact that permits removal of one exact claimed FIFO head.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub enum PeerIngressClaimTerminalOutcome {
    RuntimeAccepted {
        input_id: crate::lifecycle::InputId,
    },
    RuntimeDeduplicated {
        input_id: crate::lifecycle::InputId,
        existing_id: crate::lifecycle::InputId,
    },
    RuntimeRejected {
        input_id: crate::lifecycle::InputId,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[doc(hidden)]
pub enum PeerIngressClaimCommitError {
    #[error("peer ingress has no outstanding claim")]
    NoOutstandingClaim,
    #[error("peer ingress claim id does not own the outstanding claim")]
    ClaimMismatch,
    #[error("peer ingress claimed raw item is no longer the FIFO head")]
    HeadMismatch,
    #[error("peer ingress terminal receipt was rejected by runtime authority: {0}")]
    AuthorityRejected(String),
}

/// Concrete queue lease implemented by the comms crate.
///
/// The synchronous release is load-bearing: dropping an in-flight future must
/// make the same head claimable again without awaiting cleanup.
#[doc(hidden)]
pub trait PeerIngressClaimLease: Send + Sync {
    fn commit(
        &self,
        claim_id: PeerIngressClaimId,
        receipt: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Result<(), PeerIngressClaimCommitError>;
    fn handoff_volatile(
        &self,
        claim_id: PeerIngressClaimId,
    ) -> Result<(), PeerIngressClaimCommitError>;
    fn release(&self, claim_id: PeerIngressClaimId);
}

/// Cancellation-safe ownership of one non-destructively claimed queue head.
#[must_use = "dropping the claim releases the head; durably finalize or explicitly hand off the exact head"]
pub struct PeerIngressQueueClaim {
    claim_id: PeerIngressClaimId,
    raw_item_id: InteractionId,
    class: PeerInputClass,
    delivery_contract: PeerIngressDeliveryContract,
    candidate: Option<PeerInputCandidate>,
    sender_authentication: PeerIngressSenderAuthentication,
    governed_send_origin: Option<GovernedSendOrigin>,
    message_marks: crate::comms::PeerMessageMarks,
    lease: Option<Arc<dyn PeerIngressClaimLease>>,
}

impl std::fmt::Debug for PeerIngressQueueClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerIngressQueueClaim")
            .field("claim_id", &self.claim_id)
            .field("raw_item_id", &self.raw_item_id)
            .field("class", &self.class)
            .field("delivery_contract", &self.delivery_contract)
            .field("candidate", &self.candidate)
            .finish_non_exhaustive()
    }
}

impl PeerIngressQueueClaim {
    #[doc(hidden)]
    pub fn from_comms_queue(
        claim_id: PeerIngressClaimId,
        raw_item_id: InteractionId,
        class: PeerInputClass,
        delivery_contract: PeerIngressDeliveryContract,
        candidate: Option<PeerInputCandidate>,
        lease: Arc<dyn PeerIngressClaimLease>,
    ) -> Self {
        Self {
            claim_id,
            raw_item_id,
            class,
            delivery_contract,
            candidate,
            sender_authentication: PeerIngressSenderAuthentication::Unverified,
            governed_send_origin: None,
            message_marks: crate::comms::PeerMessageMarks::default(),
            lease: Some(lease),
        }
    }

    /// The same claim with the sender authentication the comms queue
    /// recorded for its item when the transport admitted it. A claim whose
    /// sender is not authenticated keeps no delivery marks.
    #[doc(hidden)]
    pub fn with_sender_authentication(
        mut self,
        authentication: PeerIngressSenderAuthentication,
    ) -> Self {
        self.sender_authentication = authentication;
        if !authentication.is_established() {
            self.message_marks = crate::comms::PeerMessageMarks::default();
        }
        self
    }

    /// How the transport established this item's sender (see
    /// [`PeerIngressSenderAuthentication`]). A claim built without that
    /// evidence reads `Unverified`.
    pub fn sender_authentication(&self) -> PeerIngressSenderAuthentication {
        self.sender_authentication
    }

    /// The same claim with the governed origin the comms queue received
    /// with its item from an in-process sender.
    #[doc(hidden)]
    pub fn with_governed_send_origin(mut self, origin: Option<GovernedSendOrigin>) -> Self {
        self.governed_send_origin = origin;
        self
    }

    /// The governed work the item was sent under, when an in-process sender
    /// carried one with it (see [`GovernedSendOrigin`]). A claim built
    /// without it has none.
    pub fn governed_send_origin(&self) -> Option<&GovernedSendOrigin> {
        self.governed_send_origin.as_ref()
    }

    /// The same claim with the delivery marks the comms queue took from the
    /// envelope of its item. The claim keeps them only when its sender is
    /// authenticated (see [`PeerIngressSenderAuthentication::is_established`]):
    /// marks given to a claim of any other sender are dropped, so set the
    /// sender authentication first.
    #[doc(hidden)]
    pub fn with_message_marks(mut self, marks: crate::comms::PeerMessageMarks) -> Self {
        if self.sender_authentication.is_established() {
            self.message_marks = marks;
        }
        self
    }

    /// The optional delivery marks an authenticated sender put on its
    /// message (see [`crate::comms::PeerMessageMarks`]): a sender whose
    /// signature the listener verified, or a sender in the same process. A
    /// claim built without them, a claim of any other sender, and every item
    /// that is not a peer message, has none.
    pub fn message_marks(&self) -> &crate::comms::PeerMessageMarks {
        &self.message_marks
    }

    pub fn claim_id(&self) -> PeerIngressClaimId {
        self.claim_id
    }

    pub fn raw_item_id(&self) -> InteractionId {
        self.raw_item_id
    }

    pub fn class(&self) -> PeerInputClass {
        self.class
    }

    pub fn delivery_contract(&self) -> PeerIngressDeliveryContract {
        self.delivery_contract
    }

    pub fn candidate(&self) -> Option<&PeerInputCandidate> {
        self.candidate.as_ref()
    }

    /// Finalize with an opaque receipt whose concrete type is private to the
    /// runtime that owns AcceptWithCompletion.
    /// The installed generated PeerCommsHandle validates the receipt type and
    /// exact claim/raw identities before the comms queue may dequeue.
    #[doc(hidden)]
    pub fn __finalize_with_runtime_receipt(
        mut self,
        receipt: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Result<(), PeerIngressClaimCommitError> {
        let Some(lease) = self.lease.as_ref() else {
            return Err(PeerIngressClaimCommitError::NoOutstandingClaim);
        };
        lease.commit(self.claim_id, receipt)?;
        self.lease = None;
        Ok(())
    }

    /// Commit an explicitly volatile handoff of this exact queue head.
    ///
    /// This is not durable admission and creates no terminal runtime fact. It
    /// exists only for control traffic whose consumer is outside the runtime
    /// input ledger. The queue reports that weaker fact to the sender before
    /// handler progress and removes the head by exact claim-id CAS.
    #[doc(hidden)]
    pub fn __handoff_volatile(
        mut self,
    ) -> Result<Option<PeerInputCandidate>, PeerIngressClaimCommitError> {
        let Some(lease) = self.lease.as_ref() else {
            return Err(PeerIngressClaimCommitError::NoOutstandingClaim);
        };
        lease.handoff_volatile(self.claim_id)?;
        self.lease = None;
        Ok(self.candidate.take())
    }
}

impl Drop for PeerIngressQueueClaim {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            lease.release(self.claim_id);
        }
    }
}

/// Canonical phase of the peer-ingress authority.
///
/// This is distinct from the raw classified queue snapshot: plain external
/// events can be queued while the peer authority itself remains `Absent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerIngressAuthorityPhase {
    #[default]
    Absent,
    Received,
    Dropped,
    Delivered,
}

/// Runtime-owned peer snapshot for the current Meerkat session.
///
/// This wraps the queued ingress surface with the trust membership observed by
/// the runtime. It is a read-only projection: consumers must not use it to
/// reconstruct trust, admission, claim, or dequeue authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIngressRuntimeSnapshot {
    /// This runtime's public peer identity.
    pub self_peer_id: crate::comms::PeerId,
    /// Whether unauthenticated peer envelopes are rejected at ingress.
    pub auth_required: bool,
    /// Current phase of the peer-ingress authority.
    pub authority_phase: PeerIngressAuthorityPhase,
    /// Current trusted peer set visible to this runtime.
    pub trusted_peers: Vec<TrustedPeerDescriptor>,
    /// Non-destructive snapshot of the queued ingress surface.
    pub queue: PeerIngressQueueSnapshot,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    struct NoopClaimLease;

    impl PeerIngressClaimLease for NoopClaimLease {
        fn commit(
            &self,
            _claim_id: PeerIngressClaimId,
            _receipt: Arc<dyn std::any::Any + Send + Sync>,
        ) -> Result<(), PeerIngressClaimCommitError> {
            Ok(())
        }

        fn handoff_volatile(
            &self,
            _claim_id: PeerIngressClaimId,
        ) -> Result<(), PeerIngressClaimCommitError> {
            Ok(())
        }

        fn release(&self, _claim_id: PeerIngressClaimId) {}
    }

    fn a_claim() -> PeerIngressQueueClaim {
        PeerIngressQueueClaim::from_comms_queue(
            PeerIngressClaimId(Uuid::new_v4()),
            InteractionId(Uuid::new_v4()),
            PeerInputClass::ActionableMessage,
            PeerIngressDeliveryContract::DurableRuntime,
            None,
            Arc::new(NoopClaimLease),
        )
    }

    /// A queue claim of an authenticated sender reads back the delivery
    /// marks the comms queue gave it, and a claim built without any has none.
    #[test]
    fn a_queue_claim_reads_back_the_marks_it_was_given_and_has_none_by_default() {
        assert!(a_claim().message_marks().is_empty());

        let marks =
            crate::comms::PeerMessageMarks::default().with_brief(crate::comms::PeerBrief::new(
                crate::comms::PeerBriefTopic::parse("status").expect("a topic"),
            ));
        for authentication in [
            PeerIngressSenderAuthentication::SignatureVerified,
            PeerIngressSenderAuthentication::InProcess,
        ] {
            let claim = a_claim()
                .with_sender_authentication(authentication)
                .with_message_marks(marks.clone());
            assert_eq!(claim.message_marks(), &marks, "{authentication:?}");
        }
    }

    /// A claim whose sender nothing established keeps no marks, whichever
    /// way it is built: marks given to it are dropped, and marks it held are
    /// dropped when its sender authentication is set to unverified.
    #[test]
    fn a_queue_claim_of_an_unverified_sender_keeps_no_marks() {
        let marks =
            crate::comms::PeerMessageMarks::default().with_brief(crate::comms::PeerBrief::new(
                crate::comms::PeerBriefTopic::parse("status").expect("a topic"),
            ));

        // A claim is unverified until its sender authentication is set.
        let claim = a_claim().with_message_marks(marks.clone());
        assert!(claim.message_marks().is_empty());

        let claim = a_claim()
            .with_sender_authentication(PeerIngressSenderAuthentication::Unverified)
            .with_message_marks(marks.clone());
        assert!(claim.message_marks().is_empty());

        let claim = a_claim()
            .with_sender_authentication(PeerIngressSenderAuthentication::SignatureVerified)
            .with_message_marks(marks)
            .with_sender_authentication(PeerIngressSenderAuthentication::Unverified);
        assert!(claim.message_marks().is_empty());
    }

    #[test]
    fn kickoff_lifecycle_projection_preserves_no_peer_reply_and_local_completion() {
        let peer_id = PeerId::new();
        for kind in ["mob.kickoff_starting", "mob.kickoff_started"] {
            let projection = format_peer_lifecycle_projection(
                Some(peer_id),
                Some("review_orchestrator"),
                kind,
                &serde_json::json!({ "peer": "review_orchestrator" }),
            );

            assert!(projection.contains(&peer_id.to_string()));
            assert!(projection.contains("review_orchestrator"));
            assert!(projection.contains(&format!("Kind: {kind}")));
            assert!(projection.contains("not a request. No peer reply is required."));
            assert!(projection.contains("Do not call send_response or send_message for it."));
            assert!(projection.contains("Complete the current local turn"));
            assert!(projection.contains("short, nonempty final response"));
            assert!(projection.contains("or that no action is needed."));
            assert!(!projection.contains("There is nothing to answer"));
            assert!(!projection.contains("Request ID:"));
        }
    }

    #[test]
    fn interaction_id_json_roundtrip() {
        let id = InteractionId(Uuid::new_v4());
        let json = serde_json::to_string(&id).unwrap();
        let parsed: InteractionId = serde_json::from_str(&json).unwrap();
        assert_eq!(id, parsed);
    }

    #[test]
    fn interaction_content_message_json_roundtrip() {
        let content = InteractionContent::Message {
            body: "hello".to_string(),
            blocks: None,
            in_reply_to: None,
        };
        let json = serde_json::to_value(&content).unwrap();
        assert_eq!(json["type"], "message");
        let parsed: InteractionContent = serde_json::from_value(json).unwrap();
        assert_eq!(content, parsed);
    }

    #[test]
    fn interaction_content_request_json_roundtrip() {
        let content = InteractionContent::Request {
            intent: "review".to_string(),
            params: serde_json::json!({"pr": 42}),
            blocks: None,
        };
        let json = serde_json::to_value(&content).unwrap();
        assert_eq!(json["type"], "request");
        let parsed: InteractionContent = serde_json::from_value(json).unwrap();
        assert_eq!(content, parsed);
    }

    #[test]
    fn interaction_content_response_json_roundtrip() {
        let id = InteractionId(Uuid::new_v4());
        let content = InteractionContent::Response {
            in_reply_to: id,
            status: ResponseStatus::Completed,
            result: serde_json::json!({"ok": true}),
            blocks: None,
        };
        let json = serde_json::to_value(&content).unwrap();
        assert_eq!(json["type"], "response");
        assert_eq!(json["status"], "completed");
        let parsed: InteractionContent = serde_json::from_value(json).unwrap();
        assert_eq!(content, parsed);
    }

    #[test]
    fn response_status_json_roundtrip_all_variants() {
        for (variant, expected_str) in [
            (ResponseStatus::Accepted, "accepted"),
            (ResponseStatus::Completed, "completed"),
            (ResponseStatus::Failed, "failed"),
        ] {
            let json = serde_json::to_value(variant).unwrap();
            assert_eq!(json, expected_str);
            let parsed: ResponseStatus = serde_json::from_value(json).unwrap();
            assert_eq!(variant, parsed);
        }
    }

    #[test]
    fn interaction_message_with_blocks_roundtrip() {
        let content = InteractionContent::Message {
            body: "hello".to_string(),
            blocks: Some(vec![
                ContentBlock::Text {
                    text: "hello".to_string(),
                },
                ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "iVBORw0KGgo=".into(),
                },
            ]),
            in_reply_to: None,
        };
        let json = serde_json::to_value(&content).unwrap();
        assert_eq!(json["type"], "message");
        assert!(json["blocks"].is_array());
        let parsed: InteractionContent = serde_json::from_value(json).unwrap();
        assert_eq!(content, parsed);
    }

    #[test]
    fn inbox_interaction_preserves_runtime_hints() {
        let interaction = InboxInteraction {
            objective_id: None,
            id: InteractionId(Uuid::new_v4()),
            from_route: None,
            from: "event:webhook".into(),
            content: InteractionContent::Message {
                body: "hello".into(),
                blocks: None,
                in_reply_to: None,
            },
            rendered_text: "External event via webhook: hello".into(),
            handling_mode: HandlingMode::Steer,
            render_metadata: Some(RenderMetadata {
                class: crate::types::RenderClass::SystemNotice,
                salience: crate::types::RenderSalience::Urgent,
            }),
            sender_taint: None,
        };

        assert_eq!(interaction.handling_mode, HandlingMode::Steer);
        assert!(interaction.render_metadata.is_some());
    }

    #[test]
    fn interaction_message_without_blocks_compat() {
        // Old format (no blocks field) should deserialize with blocks: None
        let old_json = r#"{"type":"message","body":"hello"}"#;
        let parsed: InteractionContent = serde_json::from_str(old_json).unwrap();
        match parsed {
            InteractionContent::Message {
                body,
                blocks,
                in_reply_to,
            } => {
                assert_eq!(body, "hello");
                assert_eq!(blocks, None);
                assert_eq!(in_reply_to, None);
            }
            other => panic!("Expected Message, got {other:?}"),
        }

        // Serialize with blocks: None should omit the field
        let content = InteractionContent::Message {
            body: "test".to_string(),
            blocks: None,
            in_reply_to: None,
        };
        let json = serde_json::to_string(&content).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(
            value.get("blocks").is_none(),
            "blocks: None should not appear in JSON"
        );
        assert!(
            value.get("in_reply_to").is_none(),
            "in_reply_to: None should not appear in JSON"
        );
    }

    /// Parity: the core-side actionable grouping mirror must agree with the
    /// MeerkatMachine PeerIngress grouping for every one of the 11
    /// `PeerInputClass` variants (the 6-of-11 actionable set). The machine
    /// emits the live `actionable` bit; this asserts the mirror used by the
    /// `PeerIngressClassification` constructors stays in lock-step with that
    /// grouping so neither drifts.
    #[test]
    fn actionable_grouping_mirror_matches_machine_grouping_for_all_variants() {
        // Exhaustive match forces this test to break if a variant is added,
        // so the grouping verdict for every class stays explicit.
        for (class, expected_actionable) in [
            (PeerInputClass::ActionableMessage, true),
            (PeerInputClass::ActionableRequest, true),
            (PeerInputClass::ResponseProgress, true),
            (PeerInputClass::ResponseTerminal, true),
            (PeerInputClass::PlainEvent, true),
            (PeerInputClass::PeerLifecycleKickoff, true),
            (PeerInputClass::PeerLifecycleAdded, false),
            (PeerInputClass::PeerLifecycleRetired, false),
            (PeerInputClass::PeerLifecycleUnwired, false),
            (PeerInputClass::SilentRequest, false),
            (PeerInputClass::Ack, false),
        ] {
            assert_eq!(
                peer_input_class_actionable_grouping(class),
                expected_actionable,
                "actionable grouping verdict drifted for {class:?}"
            );
        }
        // Compile-time exhaustiveness guard: if a variant is added without a
        // grouping decision in the explicit list above, this exhaustive match
        // fails to compile, forcing the new variant's grouping to be declared.
        fn assert_variant_covered(class: PeerInputClass) {
            match class {
                PeerInputClass::ActionableMessage
                | PeerInputClass::ActionableRequest
                | PeerInputClass::ResponseProgress
                | PeerInputClass::ResponseTerminal
                | PeerInputClass::PlainEvent
                | PeerInputClass::PeerLifecycleKickoff
                | PeerInputClass::PeerLifecycleAdded
                | PeerInputClass::PeerLifecycleRetired
                | PeerInputClass::PeerLifecycleUnwired
                | PeerInputClass::SilentRequest
                | PeerInputClass::Ack => (),
            }
        }
        assert_variant_covered(PeerInputClass::Ack);
    }
}
