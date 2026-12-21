//! §8 Input types — the 6 input variants accepted by the runtime layer.
//!
//! Core never sees these. Generated admission authority resolves each accepted
//! Input to a PolicyDecision, then the runtime translates accepted Inputs into
//! RunPrimitive for core consumption.

use chrono::{DateTime, Utc};
use meerkat_core::lifecycle::InputId;
use meerkat_core::lifecycle::run_primitive::{
    ConversationAppend, ConversationAppendRole, CoreRenderable, RuntimeTurnMetadata,
};
use meerkat_core::ops::{OpEvent, OperationId};
use meerkat_core::service::TurnToolOverlay;
use meerkat_core::types::{
    ContentInput, HandlingMode, ImageData, SystemNoticeBlock, SystemNoticeDirection,
    SystemNoticeKind, SystemNoticePeer,
};
use meerkat_core::{
    BlobStore, BlobStoreError, MissingBlobBehavior, PeerConversationProjection,
    PeerResponseProgressProjectionPhase, PeerResponseTerminalCorrelationId,
    PeerResponseTerminalDisplayIdentity, PeerResponseTerminalFact, PeerResponseTerminalFactError,
    PeerResponseTerminalProjectionStatus, PeerResponseTerminalRenderPayload,
    PeerResponseTerminalRouteIdentity, PeerResponseTerminalSource,
    PeerResponseTerminalTransportIdentity, externalize_content_blocks, hydrate_content_blocks,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::identifiers::{
    CorrelationId, IdempotencyKey, InputKind, KindId, LogicalRuntimeId, SupersessionKey,
};
use meerkat_core::types::RenderMetadata;

/// Common header for all input variants.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputHeader {
    /// Actual process-only ingress observation from the trusted transport.
    /// Wire decoding never constructs it; retained rows keep only historical
    /// association data and accepted native custody.
    #[serde(skip)]
    pub ingress_context: Option<std::sync::Arc<crate::input_authority::NativeIngressContext>>,
    /// Process-only custody for a governed resume of retained work, minted by
    /// the runtime from the committed delivery that carries the resume. Wire
    /// decoding never constructs it, and nothing outside the runtime can.
    #[serde(skip)]
    pub retained_resume: Option<std::sync::Arc<crate::retained_work::RetainedResumeGrant>>,
    /// Untrusted native attribution claims. Only the installed host ingress
    /// authenticator can bind them to actual accepted work. Absence never
    /// inherits another input's requester or an external account owner's rights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_association:
        Option<meerkat_authorization_contracts::work_association::InputAuthorityAssociation>,
    /// Unique ID for this input.
    pub id: InputId,
    /// When the input was created.
    pub timestamp: DateTime<Utc>,
    /// Source of the input.
    pub source: InputOrigin,
    /// Durability requirement.
    pub durability: InputDurability,
    /// Visibility controls.
    pub visibility: InputVisibility,
    /// Optional idempotency key for dedup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<IdempotencyKey>,
    /// Optional supersession key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supersession_key: Option<SupersessionKey>,
    /// Optional correlation ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<CorrelationId>,
    /// The original requester of this input: an opaque, qualified principal
    /// the host supplies from the caller it authenticated (never from a
    /// request body, a tool argument or model output). Core never interprets
    /// it. A governed input's requester is its work association's; one that
    /// also carries this field must name the same principal. Read it through
    /// [`Input::requester`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requester: Option<meerkat_core::PrincipalRef>,
}

/// Where the input originated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputOrigin {
    /// Human operator / external API caller.
    Operator,
    /// Peer agent (comms).
    Peer {
        /// Canonical comms peer id used by machine/runtime policy and schema
        /// projection.
        peer_id: String,
        /// Optional display/source label admitted at peer ingress. This is
        /// presentation metadata only; routing and trust must use typed ingress
        /// facts before the runtime input seam or the canonical `peer_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_identity: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        runtime_id: Option<LogicalRuntimeId>,
    },
    /// Flow engine (mob orchestration).
    Flow { flow_id: String, step_index: usize },
    /// System-generated (compaction, projection, etc.).
    System,
    /// External event source.
    External { source_name: String },
}

/// Durability requirement for an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum InputDurability {
    /// Must be persisted before acknowledgment.
    Durable,
    /// In-memory only, may be lost on crash.
    Ephemeral,
    /// Derived from other inputs (can be reconstructed).
    Derived,
}

/// Visibility controls for an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputVisibility {
    /// Whether this input appears in the conversation transcript.
    pub transcript_eligible: bool,
    /// Whether this input is visible to operator surfaces.
    pub operator_eligible: bool,
}

impl Default for InputVisibility {
    fn default() -> Self {
        Self {
            transcript_eligible: true,
            operator_eligible: true,
        }
    }
}

/// The 6 input variants accepted by the runtime layer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "input_type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Input {
    /// User/operator prompt.
    Prompt(PromptInput),
    /// Peer-originated input (comms).
    Peer(PeerInput),
    /// Flow step input (mob orchestration).
    FlowStep(FlowStepInput),
    /// External event input.
    ExternalEvent(ExternalEventInput),
    /// Explicit runtime continuation work.
    Continuation(ContinuationInput),
    /// Explicit non-content operation/lifecycle input.
    Operation(OperationInput),
}

impl Input {
    /// Get the input header.
    pub fn header(&self) -> &InputHeader {
        match self {
            Input::Prompt(i) => &i.header,
            Input::Peer(i) => &i.header,
            Input::FlowStep(i) => &i.header,
            Input::ExternalEvent(i) => &i.header,
            Input::Continuation(i) => &i.header,
            Input::Operation(i) => &i.header,
        }
    }

    /// Mutable access to the input header.
    ///
    /// Crate-internal on purpose: the only in-tree mutator is the bounded
    /// submit path, which stamps the caller-supplied idempotency key so a
    /// retryable hand-off cannot be built without one.
    pub(crate) fn header_mut(&mut self) -> &mut InputHeader {
        match self {
            Input::Prompt(i) => &mut i.header,
            Input::Peer(i) => &mut i.header,
            Input::FlowStep(i) => &mut i.header,
            Input::ExternalEvent(i) => &mut i.header,
            Input::Continuation(i) => &mut i.header,
            Input::Operation(i) => &mut i.header,
        }
    }

    /// Attach the trusted producer's observation for this exact final input.
    /// This does not authenticate a wire association or admit the work.
    pub fn with_ingress_context(
        mut self,
        ingress: crate::input_authority::NativeIngressContext,
    ) -> Result<Self, crate::RuntimeDriverError> {
        ingress.verify_submission(&self)?;
        self.header_mut().ingress_context = Some(std::sync::Arc::new(ingress));
        Ok(self)
    }

    /// Get the input ID.
    pub fn id(&self) -> &InputId {
        &self.header().id
    }

    /// The original requester of this input: the one accessor over the two
    /// places a requester lives.
    ///
    /// - A governed input's requester is its work association's (a resume of
    ///   retained work takes its canonical original's).
    /// - Any other input's is the requester its host supplied
    ///   ([`InputHeader::requester`]), if any.
    ///
    /// Admission refuses an input that carries both with different values,
    /// so the two never disagree on an admitted input.
    pub fn requester(&self) -> Option<&meerkat_core::PrincipalRef> {
        match self.governed_requester_association() {
            Some(association) => Some(&association.candidate().requester),
            None => self.header().requester.as_ref(),
        }
    }

    /// The original requester of this input and whether it reached the
    /// input directly ([`meerkat_core::types::TurnRequester`]): a requester
    /// its host supplied is direct, and so is a governed one whose
    /// association names it as its own ingress actor. A governed requester
    /// another actor brought (another agent's peer send, another owner's
    /// admission) is carried.
    pub fn turn_requester(&self) -> Option<meerkat_core::types::TurnRequester> {
        match self.governed_requester_association() {
            Some(association) => {
                let claims = association.candidate();
                Some(if claims.ingress_actor == claims.requester {
                    meerkat_core::types::TurnRequester::direct(claims.requester.clone())
                } else {
                    meerkat_core::types::TurnRequester::carried(claims.requester.clone())
                })
            }
            None => self
                .header()
                .requester
                .clone()
                .map(meerkat_core::types::TurnRequester::direct),
        }
    }

    /// The work association that names this input's requester, when it is
    /// governed work: its own, or its retained resume's canonical original.
    fn governed_requester_association(
        &self,
    ) -> Option<&meerkat_authorization_contracts::work_association::InputAuthorityAssociation> {
        let header = self.header();
        if let Some(association) = header.authority_association.as_ref() {
            return Some(association);
        }
        header
            .retained_resume
            .as_ref()
            .and_then(|grant| grant.evidence().contributors.first())
            .map(crate::input_authority::RetainedInputAuthority::association)
    }

    /// Typed kind for policy dispatch.
    pub fn kind(&self) -> InputKind {
        match self {
            Input::Prompt(_) => InputKind::Prompt,
            Input::Peer(p) => match &p.convention {
                Some(PeerConvention::Message) | None => InputKind::PeerMessage,
                // A one-way lifecycle notice shares the peer-request
                // admission row (as the kickoff notices did when they were
                // requests) and, like a request, mints no message-reply
                // capability.
                Some(PeerConvention::Request { .. } | PeerConvention::Lifecycle { .. }) => {
                    InputKind::PeerRequest
                }
                Some(PeerConvention::ResponseProgress { .. }) => InputKind::PeerResponseProgress,
                Some(PeerConvention::ResponseTerminal { .. }) => InputKind::PeerResponseTerminal,
            },
            Input::FlowStep(_) => InputKind::FlowStep,
            Input::ExternalEvent(_) => InputKind::ExternalEvent,
            Input::Continuation(_) => InputKind::Continuation,
            Input::Operation(_) => InputKind::Operation,
        }
    }

    /// Wrapped kind identifier (for newtype-discipline call sites).
    pub fn kind_id(&self) -> KindId {
        KindId::new(self.kind())
    }

    /// Handling-mode hint for ordinary work admitted through the runtime.
    pub fn handling_mode(&self) -> Option<HandlingMode> {
        match self {
            Input::Prompt(prompt) => prompt.turn_metadata.as_ref()?.handling_mode,
            Input::FlowStep(flow_step) => flow_step.turn_metadata.as_ref()?.handling_mode,
            Input::ExternalEvent(event) => Some(event.handling_mode),
            Input::Continuation(continuation) => Some(continuation.handling_mode),
            Input::Peer(peer) => peer.handling_mode,
            Input::Operation(_) => None,
        }
    }

    /// Typed continuation discriminant threaded into admission. Only
    /// continuations carry a non-ordinary kind; every other input family is
    /// [`ContinuationKind::Ordinary`]. This is a typed pass-through of the
    /// producer-declared fact — admission never re-classifies continuation
    /// routing from reason strings or overlay dispatch-context keys.
    pub fn continuation_kind(&self) -> ContinuationKind {
        match self {
            Input::Continuation(continuation) => continuation.continuation_kind,
            _ => ContinuationKind::Ordinary,
        }
    }

    /// Whether this input is the continuation a job's end gives the agent
    /// that started the job, read from its typed turn append
    /// ([`ContinuationInput::starter_job_end_appends`]).
    pub(crate) fn is_starter_job_end(&self) -> bool {
        match self {
            Input::Continuation(continuation) => continuation.is_starter_job_end(),
            _ => false,
        }
    }
}

/// Fail closed on the retired external-event shape that smuggled multimodal
/// blocks inside the payload JSON object. The typed [`ExternalEventInput::blocks`]
/// field is the only content owner; a payload-level `blocks` key is rejected
/// with a typed error instead of being migrated or silently passed through.
fn reject_legacy_payload_blocks(event: &ExternalEventInput) -> Result<(), BlobStoreError> {
    if event
        .payload
        .as_object()
        .is_some_and(|obj| obj.contains_key("blocks"))
    {
        return Err(BlobStoreError::Internal(format!(
            "external-event payload for event_type `{}` carries the retired payload-level \
             `blocks` key; multimodal content must use the typed `ExternalEventInput.blocks` owner",
            event.event_type
        )));
    }
    Ok(())
}

pub async fn externalize_input_images(
    blob_store: &dyn BlobStore,
    input: &mut Input,
) -> Result<(), BlobStoreError> {
    match input {
        Input::Prompt(prompt) => {
            if let ContentInput::Blocks(blocks) = &mut prompt.content {
                externalize_content_blocks(blob_store, blocks).await?;
            }
        }
        Input::Peer(peer) => {
            if let ContentInput::Blocks(blocks) = &mut peer.content {
                externalize_content_blocks(blob_store, blocks).await?;
            }
        }
        Input::FlowStep(flow_step) => {
            if let ContentInput::Blocks(blocks) = &mut flow_step.content {
                externalize_content_blocks(blob_store, blocks).await?;
            }
        }
        Input::ExternalEvent(event) => {
            reject_legacy_payload_blocks(event)?;
            if let Some(blocks) = event.blocks.as_mut() {
                externalize_content_blocks(blob_store, blocks).await?;
            }
        }
        Input::Continuation(_) | Input::Operation(_) => {}
    }
    Ok(())
}

pub async fn hydrate_input_images(
    blob_store: &dyn BlobStore,
    input: &mut Input,
    missing_behavior: MissingBlobBehavior,
) -> Result<(), BlobStoreError> {
    match input {
        Input::Prompt(prompt) => {
            if let ContentInput::Blocks(blocks) = &mut prompt.content {
                hydrate_content_blocks(blob_store, blocks, missing_behavior).await?;
            }
        }
        Input::Peer(peer) => {
            if let ContentInput::Blocks(blocks) = &mut peer.content {
                hydrate_content_blocks(blob_store, blocks, missing_behavior).await?;
            }
        }
        Input::FlowStep(flow_step) => {
            if let ContentInput::Blocks(blocks) = &mut flow_step.content {
                hydrate_content_blocks(blob_store, blocks, missing_behavior).await?;
            }
        }
        Input::ExternalEvent(event) => {
            reject_legacy_payload_blocks(event)?;
            if let Some(blocks) = event.blocks.as_mut() {
                hydrate_content_blocks(blob_store, blocks, missing_behavior).await?;
            }
        }
        Input::Continuation(_) | Input::Operation(_) => {}
    }
    Ok(())
}

/// User/operator prompt input.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptInput {
    pub header: InputHeader,
    /// The prompt content — the single typed owner of this input's content
    /// fact (plain text or multimodal blocks). The text projection is derived
    /// at read time via [`ContentInput::text_content`]; it is never stored
    /// separately.
    pub content: ContentInput,
    /// Runtime-authored typed transcript appends that travel with this turn.
    ///
    /// These are not operator-authored prompt content. The runtime projects
    /// them into model-facing text only when building the provider request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub typed_turn_appends: Vec<ConversationAppend>,
    /// Host-attached injected context delivered alongside (not inside) this
    /// turn's prompt. Each entry lowers into a separate
    /// [`ConversationAppendRole::InjectedContext`] transcript append placed
    /// immediately BEFORE the turn's user append, in order — the typed slot
    /// the content arrived in mints the transcript role. Additive on durable
    /// input persistence (absent on older persisted inputs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub injected_context: Vec<ContentInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_metadata: Option<RuntimeTurnMetadata>,
}

/// A host operator's mark on a prompt it sends to a member.
///
/// A small closed vocabulary, so a send cannot invent urgency words. It is
/// an argument of the host's notice entries
/// ([`crate::MeerkatMachine::accept_operator_notice_with_completion`] and
/// its siblings), never a member of an input: only a host-bound send path
/// can make a prompt a notice, from a typed field of the send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OperatorNoticeMark {
    /// An urgent notice: the member's next turn takes it before every other
    /// queued input, the turn names the notice by its input id, and the
    /// operator can read whether the member was told of it and whether the
    /// member acknowledged it.
    Urgent,
}

impl PromptInput {
    /// Create a new operator prompt with default header.
    pub fn new(text: impl Into<String>, turn_metadata: Option<RuntimeTurnMetadata>) -> Self {
        Self {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::Operator,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: ContentInput::Text(text.into()),
            typed_turn_appends: Vec::new(),
            injected_context: Vec::new(),
            turn_metadata,
        }
    }

    /// Deliver one detached job's durable completion record to its owner.
    ///
    /// The record (a `BackgroundJob` system notice with `persisted: true`) is
    /// the turn's only content, carried as a typed runtime append with no user
    /// text. An idle owner therefore runs one real turn that sees it. A
    /// running owner takes it as a durable steer: it joins the running turn
    /// and the turn's next model call sees it; only if the turn ends before
    /// another model call does the owner get one follow-up turn with it. The
    /// append is committed to the transcript with the run, like any turn
    /// content. `idempotency_key` names the job, so
    /// the record is admitted and written exactly once however often delivery
    /// is retried, and the durable input survives a restart once admitted.
    pub fn detached_job_completed(
        idempotency_key: impl Into<String>,
        notice: meerkat_core::types::SystemNoticeMessage,
    ) -> Self {
        Self {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::System,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: Some(IdempotencyKey::new(idempotency_key)),
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: ContentInput::Text(String::new()),
            typed_turn_appends: vec![ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::SystemNotice,
                content: CoreRenderable::SystemNotice {
                    kind: notice.kind,
                    body: notice.body,
                    blocks: notice.blocks,
                },
                identity: None,
            }],
            injected_context: Vec::new(),
            turn_metadata: Some(crate::runtime_loop::for_detached_job_completed()),
        }
    }

    /// [`Self::detached_job_completed`] under the handling its producer
    /// declares instead of `Steer`: the same durable notice record, keyed
    /// the same way. With `Queue` it joins no running turn: it waits in the
    /// queue lane for the owner's next turn, where a graceful requeue stop
    /// keeps it for the next start instead of ending it. For a notice whose
    /// producer must not lose it to such a stop (a human consent decision's
    /// notice); a detached job's own completion keeps steering.
    pub fn detached_job_completed_with_handling(
        idempotency_key: impl Into<String>,
        notice: meerkat_core::types::SystemNoticeMessage,
        handling_mode: HandlingMode,
    ) -> Self {
        let mut prompt = Self::detached_job_completed(idempotency_key, notice);
        // The same turn metadata a continuation under that handling carries.
        prompt.turn_metadata = Some(crate::runtime_loop::for_continuation(handling_mode));
        prompt
    }

    /// Tell the sender of a plain peer message that its addressee accepted
    /// the message and that it then ended there as `outcome`, before a run
    /// finished with it.
    ///
    /// The receiver's runtime answers such a message once, and the sender's
    /// machine admits the answer only from the peer the message was sent to
    /// (`PeerMessageEndAnswerArrived`). This is the sender's own runtime
    /// telling its model, in the words of that outcome
    /// ([`meerkat_core::PeerInputEndOutcome::message_sender_notice`]): a
    /// durable system notice that names the addressee and no interaction
    /// id, delivered like a detached job's completion record (an idle
    /// sender runs one turn that sees it; a running one takes it as a
    /// steer). `idempotency_key` names the answered send.
    pub(crate) fn peer_message_ended(
        idempotency_key: impl Into<String>,
        addressee: &str,
        outcome: meerkat_core::PeerInputEndOutcome,
    ) -> Self {
        Self::detached_job_completed(
            idempotency_key,
            meerkat_core::types::SystemNoticeMessage::new(
                meerkat_core::types::SystemNoticeKind::Generic,
                outcome.message_sender_notice(addressee),
            ),
        )
    }

    /// An original-task continuation admitted to its owner: a durable,
    /// system-originated content input under an exact admission key, with an
    /// explicit input id so a crash between admission and the delivery
    /// acknowledgement can be recovered by key.
    ///
    /// It carries no authority association and no ingress context: the
    /// System origin creates no mandate, and a continuation holds no retained
    /// native work binding yet. Only a host without a native work
    /// authorization host admits it; a governed host refuses it.
    pub fn continuation(
        input_id: meerkat_core::lifecycle::InputId,
        admission_key: impl Into<String>,
        content: ContentInput,
        handling_mode: meerkat_core::types::HandlingMode,
    ) -> Self {
        Self {
            header: InputHeader {
                id: input_id,
                timestamp: chrono::Utc::now(),
                source: InputOrigin::System,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: Some(IdempotencyKey::new(admission_key)),
                supersession_key: None,
                correlation_id: None,
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                requester: None,
            },
            content,
            typed_turn_appends: Vec::new(),
            injected_context: Vec::new(),
            turn_metadata: Some(crate::runtime_loop::for_continuation(handling_mode)),
        }
    }

    /// Create a prompt from `ContentInput` (text or multimodal blocks).
    pub fn from_content_input(
        input: ContentInput,
        turn_metadata: Option<RuntimeTurnMetadata>,
    ) -> Self {
        Self {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::Operator,
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            content: input,
            typed_turn_appends: Vec::new(),
            injected_context: Vec::new(),
            turn_metadata,
        }
    }

    /// Attach host-attached injected context to this prompt input.
    pub fn with_injected_context(mut self, injected_context: Vec<ContentInput>) -> Self {
        self.injected_context = injected_context;
        self
    }
}

/// Peer-originated input from comms.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInput {
    pub header: InputHeader,
    /// Exact per-input interaction identity for a host-residency-fenced
    /// supervisor-bridge delivery. Ordinary peer traffic and peer-only legacy
    /// bridge deliveries leave this absent.
    ///
    /// This persisted field is capability-adjacent data, not authority. The
    /// runtime validates its independently carried input, correlation,
    /// idempotency, durability, and peer-shape facts before admission and
    /// mints terminal-publication metadata from the validated value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directed_interaction_id: Option<meerkat_core::interaction::InteractionId>,
    /// The peer convention (message, request, response).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub convention: Option<PeerConvention>,
    /// The peer content — the single typed owner of this input's content fact
    /// (plain text or multimodal blocks). Message-style peer traffic uses this
    /// directly. Request/response prompt projection is runtime-owned and must
    /// be reconstructed from `convention + payload + source` rather than
    /// helper-rendered prose. The text projection is derived at read time via
    /// [`ContentInput::text_content`]; it is never stored separately.
    pub content: ContentInput,
    /// Structured peer payload, when one exists.
    ///
    /// For `Request`, this is the request params. For `Response*`, this is the
    /// response result payload. Message traffic leaves this unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
    /// Optional handling-mode override for actionable peer inputs.
    /// When present on Message/Request/no-convention, overrides kind-based
    /// policy defaults. Forbidden on ResponseProgress; ResponseTerminal may
    /// carry a typed override for requester reaction urgency (enforced by
    /// [`validate_peer_handling_mode`](crate::peer_handling_mode::validate_peer_handling_mode)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handling_mode: Option<HandlingMode>,
    /// Sender-declared content taint carried inside the signed comms
    /// envelope, when the sender made a declaration. `None` means "no
    /// declaration" — a real third state that must never be coalesced into
    /// [`meerkat_core::comms::SenderContentTaint::Clean`]. Content-adjacent
    /// payload only: it makes no admission or routing decision. Additive on
    /// durable input persistence (absent on older persisted inputs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_taint: Option<meerkat_core::comms::SenderContentTaint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<meerkat_core::interaction::ObjectiveId>,
    /// Ordinary System messages authored for this exact peer-delivered turn.
    ///
    /// This is per-turn transcript content, not immutable session
    /// configuration. The runtime preserves exact bytes, duplicates, and
    /// admission order when merging a batch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system_prompts: Vec<String>,
    /// Host-attached injected context carried by supervisor-authored work
    /// deliveries (remote mob members over the supervisor bridge). Each entry
    /// lowers into a separate
    /// [`ConversationAppendRole::InjectedContext`] transcript append placed
    /// immediately BEFORE this input's peer append, in order. Forbidden on
    /// steer-mode deliveries (the steer realization path carries no
    /// transcript appends — enforced by
    /// [`crate::peer_handling_mode::validate_peer_handling_mode`]). Additive
    /// on durable input persistence (absent on older persisted inputs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub injected_context: Vec<ContentInput>,
    /// The delivery a peer message says it answers: the sender's signed
    /// `in_reply_to` (set by its `reply_to_peer`). Rendered on the message
    /// notice as `In reply to`; never routing or authority. Additive on
    /// durable input persistence (absent on older persisted inputs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<meerkat_core::interaction::InteractionId>,
}

/// Peer communication conventions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "convention_type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerConvention {
    /// Simple peer-to-peer message.
    Message,
    /// Request expecting a response.
    Request { request_id: String, intent: String },
    /// Progress update for an ongoing response.
    ResponseProgress {
        request_id: String,
        phase: ResponseProgressPhase,
    },
    /// Terminal response (completed or failed).
    ResponseTerminal {
        request_id: String,
        status: ResponseTerminalStatus,
    },
    /// One-way lifecycle notice (member-kickoff status). Not a request: it
    /// carries no request id, opens no inbound request lifecycle and asks for
    /// no reply.
    Lifecycle {
        kind: meerkat_core::comms::PeerLifecycleKind,
    },
}

/// Phase of a response progress update. This is the core projection enum, not
/// a runtime-local duplicate.
pub type ResponseProgressPhase = PeerResponseProgressProjectionPhase;

/// Terminal status of a response. This is the core projection enum, not a
/// runtime-local duplicate.
pub type ResponseTerminalStatus = PeerResponseTerminalProjectionStatus;

pub fn response_terminal_status_from_wire(
    status: meerkat_contracts::PeerResponseTerminalStatusWire,
) -> ResponseTerminalStatus {
    match status {
        meerkat_contracts::PeerResponseTerminalStatusWire::Completed => {
            PeerResponseTerminalProjectionStatus::Completed
        }
        meerkat_contracts::PeerResponseTerminalStatusWire::Failed => {
            PeerResponseTerminalProjectionStatus::Failed
        }
        meerkat_contracts::PeerResponseTerminalStatusWire::Cancelled => {
            PeerResponseTerminalProjectionStatus::Cancelled
        }
    }
}

pub fn peer_response_terminal_input(
    peer_id: meerkat_core::comms::PeerId,
    display_name: Option<meerkat_core::comms::PeerName>,
    request_id: meerkat_core::PeerCorrelationId,
    status: meerkat_contracts::PeerResponseTerminalStatusWire,
    result: serde_json::Value,
) -> Input {
    let idempotency_key = peer_response_terminal_idempotency_key(peer_id, request_id);
    let correlation_id = CorrelationId::from_uuid(request_id.as_uuid());
    let request_id = request_id.to_string();
    let peer_id = peer_id.to_string();
    let display_identity = display_name.map_or_else(|| peer_id.clone(), |name| name.as_string());

    Input::Peer(PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Peer {
                peer_id,
                display_identity: Some(display_identity),
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: Some(idempotency_key),
            supersession_key: None,
            correlation_id: Some(correlation_id),
            requester: None,
        },
        convention: Some(PeerConvention::ResponseTerminal {
            request_id,
            status: response_terminal_status_from_wire(status),
        }),
        content: ContentInput::Text(String::new()),
        // A result that is JSON null is no payload: a stored JSON null reads
        // back as absent.
        payload: (!result.is_null()).then_some(result),
        handling_mode: None,
        // Bridge-projected terminal responses carry no comms envelope, so no
        // sender declaration exists.
        sender_taint: None,
        in_reply_to: None,
    })
}

pub(crate) fn peer_response_terminal_idempotency_key(
    peer_id: meerkat_core::comms::PeerId,
    request_id: meerkat_core::PeerCorrelationId,
) -> IdempotencyKey {
    let route_identity = PeerResponseTerminalRouteIdentity::from_peer_id(peer_id);
    let correlation_id = PeerResponseTerminalCorrelationId::from_peer_correlation_id(request_id);
    IdempotencyKey::new(PeerResponseTerminalFact::context_key_for(
        &route_identity,
        correlation_id,
    ))
}

/// Flow step input from mob orchestration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlowStepInput {
    pub header: InputHeader,
    /// Flow step identifier.
    pub step_id: String,
    /// Step instructions — the single typed owner of this input's content
    /// fact (plain text or multimodal blocks). The text projection is derived
    /// at read time via [`ContentInput::text_content`]; it is never stored
    /// separately.
    pub content: ContentInput,
    /// Exact per-input interaction identity for a directed cross-host flow
    /// delivery. Ordinary/local flow steps leave this absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directed_interaction_id: Option<meerkat_core::interaction::InteractionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_metadata: Option<RuntimeTurnMetadata>,
}

fn validate_directed_interaction_header(
    header: &InputHeader,
    interaction_id: meerkat_core::interaction::InteractionId,
    input_kind: &str,
) -> Result<(), String> {
    if header.id.0 != interaction_id.0 {
        return Err(format!(
            "directed {input_kind} interaction id does not match input id"
        ));
    }
    if header.correlation_id.as_ref().map(|id| id.0) != Some(interaction_id.0) {
        return Err(format!(
            "directed {input_kind} correlation id does not match interaction id"
        ));
    }
    let canonical_id = interaction_id.to_string();
    if header
        .idempotency_key
        .as_ref()
        .map(ToString::to_string)
        .as_deref()
        != Some(canonical_id.as_str())
    {
        return Err(format!(
            "directed {input_kind} idempotency key does not match interaction id"
        ));
    }
    if header.durability != InputDurability::Durable {
        return Err(format!("directed {input_kind} input must be durable"));
    }
    Ok(())
}

/// Validate the capability-bearing correlation on a directed flow-step.
///
/// The optional field is persisted as data, not trusted as authority. A
/// directed correlation is admitted only when every independently-carried
/// identity fact agrees with the runtime input ID and the input has the
/// durable flow-origin shape minted by [`crate::mob_adapter::create_tracked_flow_step_input`].
pub(crate) fn validate_directed_flow_step_correlation(input: &Input) -> Result<(), String> {
    let Input::FlowStep(flow_step) = input else {
        return Ok(());
    };
    let Some(interaction_id) = flow_step.directed_interaction_id else {
        return Ok(());
    };
    let header = &flow_step.header;
    validate_directed_interaction_header(header, interaction_id, "flow-step")?;
    match &header.source {
        InputOrigin::Flow {
            flow_id,
            step_index: 0,
        } if !flow_id.trim().is_empty() => Ok(()),
        _ => Err(
            "directed flow-step input must carry a non-empty flow origin with remote step index 0"
                .to_string(),
        ),
    }
}

/// Refuse an input that holds a key that begins with
/// `$serde_json::private::` anywhere in what a store writes of it (in a
/// free value it carries, or as a key of one of its typed maps), or whose
/// arrays and objects, as the input is written, nest deeper than
/// [`meerkat_core::MAX_JSON_NESTING`]. The JSON layer keeps that namespace
/// for itself: a value with such a key is not read back as it was written,
/// so the row a store writes for the input could not be read again. And the
/// layer reads a document only to a fixed depth, while the row a store
/// writes nests the input deeper: an input nested near that depth is
/// written into a row that cannot be read again, and a runtime with such a
/// row does not recover its inputs after a restart. The input is walked as
/// it would be written, which covers every member of every input kind
/// without a list of them, and the depth is that of the whole written
/// input.
///
/// A surface refuses such a request where it enters; this is the guard for
/// an input that reaches the runtime another way, from a host in process.
/// It runs once for an admission, in the resolution: the accept and its
/// preview take the resolution as their proof, as they take its input id.
///
/// An input that cannot be written as JSON at all is refused here too: a
/// content block of structured data whose canonical form the JSON layer
/// refuses is one, and no store could keep the input or the turn it starts.
pub(crate) fn refuse_reserved_json_key(input: &Input) -> Result<(), crate::RuntimeDriverError> {
    #[cfg(any(test, feature = "test-support"))]
    reserved_json_key_walks::count(input.id());
    let Ok(written) = serde_json::to_vec(input) else {
        return Err(crate::RuntimeDriverError::ValidationFailed {
            reason: "the input cannot be written as JSON; it was not admitted".to_string(),
        });
    };
    match meerkat_core::JsonEntryFault::in_request_bytes(&written) {
        Some(found) => Err(crate::RuntimeDriverError::ValidationFailed {
            reason: format!("the input holds {found}; it was not admitted"),
        }),
        None => Ok(()),
    }
}

/// How often each input was walked by [`refuse_reserved_json_key`], for the
/// rows that pin how many times an admission walks its input. Test support
/// only: no shipped build counts.
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod reserved_json_key_walks {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use meerkat_core::lifecycle::InputId;

    static WALKS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

    pub(super) fn count(input: &InputId) {
        if let Ok(mut walks) = WALKS.lock() {
            *walks.entry(input.to_string()).or_default() += 1;
        }
    }

    /// The walks counted for the input `input` so far.
    pub(crate) fn of(input: &InputId) -> usize {
        WALKS
            .lock()
            .ok()
            .and_then(|walks| walks.get(&input.to_string()).copied())
            .unwrap_or_default()
    }
}

/// Validate and return the runtime-tracked interaction identity carried by an
/// input. Both tracked flow steps and placed supervisor-bridge peer deliveries
/// use the same terminal-publication machinery; every other input returns
/// `None`.
pub(crate) fn validated_directed_interaction_id(
    input: &Input,
) -> Result<Option<meerkat_core::interaction::InteractionId>, String> {
    match input {
        Input::FlowStep(flow_step) => {
            validate_directed_flow_step_correlation(input)?;
            Ok(flow_step.directed_interaction_id)
        }
        Input::Peer(peer) => {
            let Some(interaction_id) = peer.directed_interaction_id else {
                return Ok(None);
            };
            validate_directed_interaction_header(&peer.header, interaction_id, "peer input")?;
            match &peer.header.source {
                InputOrigin::Peer {
                    peer_id,
                    runtime_id: Some(runtime_id),
                    ..
                } if !peer_id.trim().is_empty() && !runtime_id.0.trim().is_empty() => {}
                _ => {
                    return Err(
                        "directed peer input must carry a non-empty peer origin and runtime id"
                            .to_string(),
                    );
                }
            }
            if !matches!(peer.convention, Some(PeerConvention::Message)) {
                return Err("directed peer input must use the message convention".to_string());
            }
            if peer.payload.is_some() {
                return Err("directed peer input must not carry a structured peer payload".into());
            }
            if peer.sender_taint.is_some() {
                return Err("directed peer input must not carry sender-declared taint".into());
            }
            if peer.header.supersession_key.is_some() {
                return Err("directed peer input must not carry a supersession key".into());
            }
            Ok(Some(interaction_id))
        }
        _ => Ok(None),
    }
}

/// External event input.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalEventInput {
    pub header: InputHeader,
    /// Event type/name.
    pub event_type: String,
    /// Event payload. Uses `Value` because the runtime layer may inspect/merge
    /// payloads during coalescing and projection — not a pure pass-through.
    /// Multimodal content does NOT live here canonically; use `blocks`.
    pub payload: serde_json::Value,
    /// Optional multimodal blocks carried by the external event. This is the
    /// canonical owner for multimodal external-event content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<meerkat_core::types::ContentBlock>>,
    /// Runtime-owned handling hint for this external event.
    #[serde(default)]
    pub handling_mode: HandlingMode,
    /// Optional normalized render metadata carried with the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_metadata: Option<RenderMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub objective_id: Option<meerkat_core::interaction::ObjectiveId>,
}

/// Typed continuation discriminant carried on a [`ContinuationInput`].
///
/// The producer of a continuation declares how the runtime must re-enter the
/// session: an ordinary continuation resumes the pending run, while a WorkGraph
/// attention continuation re-enters as a fresh queued content turn. This is a
/// typed fact owned by the producer; admission threads it into
/// `MeerkatMachine::ResolveAdmissionPlan`, which owns the lane and run-apply
/// semantics derived from it. No downstream consumer re-classifies continuation
/// routing from continuation reason strings or overlay dispatch-context keys.
///
/// One continuation is told from the others by its typed content and has no
/// kind of its own: the continuation a job's end gives the agent that started
/// the job is an ordinary continuation whose runtime-owned turn append is the
/// jobs' durable completion records ([`ContinuationInput::starter_job_ended`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinuationKind {
    /// Ordinary continuation: resume the pending run at the run boundary.
    #[default]
    Ordinary,
    /// WorkGraph attention continuation: re-enter as a fresh queued content turn.
    WorkgraphAttention,
}

/// Explicit continuation request that asks the runtime to keep draining
/// ordinary work after a boundary-local event (for example, terminal peer
/// responses injected into session state).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContinuationInput {
    pub header: InputHeader,
    /// Stable reason for the continuation request.
    pub reason: String,
    /// Typed continuation discriminant owned by the producer. Admission threads
    /// it into `MeerkatMachine::ResolveAdmissionPlan` so the machine owns the
    /// lane and run-apply semantics for WorkGraph attention re-entry.
    #[serde(default)]
    pub continuation_kind: ContinuationKind,
    /// Ordinary-work handling mode for the continuation.
    #[serde(default)]
    pub handling_mode: HandlingMode,
    /// Optional request/correlation handle tied to the continuation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Optional per-turn tool visibility overlay for scoped continuations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_tool_overlay: Option<TurnToolOverlay>,
    /// Optional runtime-owned turn append used to force a continuation turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_append: Option<ConversationAppend>,
}

impl ContinuationInput {
    /// Build a continuation for waking an idle session after a detached
    /// background operation reaches terminal state.
    ///
    /// Properties: `Derived` durability, invisible to transcript and operator,
    /// `System` origin, `Steer` handling mode.
    pub fn detached_background_op_completed() -> Self {
        Self {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::System,
                durability: InputDurability::Derived,
                visibility: InputVisibility {
                    transcript_eligible: false,
                    operator_eligible: false,
                },
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            reason: "detached_background_op_completed".to_string(),
            continuation_kind: ContinuationKind::Ordinary,
            handling_mode: HandlingMode::Steer,
            request_id: None,
            turn_tool_overlay: None,
            turn_append: None,
        }
    }

    /// The continuation that gives a session a turn of its own under a
    /// WorkGraph attention projection.
    ///
    /// `idempotency_key` names the projection: the same projection handed
    /// over twice is one input. `supersession_key` names the binding the
    /// projection is of: a later continuation of the same binding
    /// supersedes an earlier one that still waits, and is admitted beside
    /// one that was already staged or runs. `turn_tool_overlay` carries the
    /// projection and the turn's tools, and `turn_append` is the notice the
    /// turn starts from.
    ///
    /// Properties: `System` origin, the attention kind (admitted as a queued
    /// content turn at a run's start), `Queue` handling mode, `Durable`,
    /// invisible to transcript and operator.
    ///
    /// It is `Durable` where [`Self::detached_background_op_completed`] is
    /// `Derived`, on purpose: nothing makes this continuation again once it
    /// is handed over, so it is not derived from anything the runtime keeps.
    /// The class does not decide what a restart keeps: a runtime that stores
    /// its inputs recovers a queued continuation of either class after a
    /// crash, and an orderly stop that keeps queued inputs for the next
    /// start keeps prompts only, so it ends a queued continuation.
    pub fn workgraph_attention(
        idempotency_key: IdempotencyKey,
        supersession_key: SupersessionKey,
        turn_tool_overlay: TurnToolOverlay,
        turn_append: ConversationAppend,
    ) -> Self {
        Self {
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: InputOrigin::System,
                durability: InputDurability::Durable,
                visibility: InputVisibility {
                    transcript_eligible: false,
                    operator_eligible: false,
                },
                idempotency_key: Some(idempotency_key),
                supersession_key: Some(supersession_key),
                correlation_id: None,
                requester: None,
            },
            reason: "workgraph_attention".to_string(),
            continuation_kind: ContinuationKind::WorkgraphAttention,
            handling_mode: HandlingMode::Queue,
            request_id: None,
            turn_tool_overlay: Some(turn_tool_overlay),
            turn_append: Some(turn_append),
        }
    }

    /// Build the continuation that gives an idle session a turn for the
    /// background jobs its own agent started.
    ///
    /// `record` and `further_records` are the jobs' durable completion
    /// records, one per ended job (each a `BackgroundJob` notice whose block
    /// is `persisted`, as `SystemNoticeMessage::persisted_background_job`
    /// builds it). They ride the one turn append: a `BackgroundJob` notice
    /// that holds one persisted block per ended job, in order. That typed
    /// append is what makes this the job-end continuation: its kind is
    /// [`ContinuationKind::Ordinary`], and the runtime reads the append, never
    /// the reason text. When the turn is applied each block becomes a
    /// transcript record of its own, so the model's next request holds each
    /// job's id, terminal status and result, and each job has its own record.
    ///
    /// It is built on the ordinary detached wake
    /// ([`Self::detached_background_op_completed`]) with two more
    /// differences. It asks for the queue lane: admission makes it a queued
    /// content turn of its own, and past the chain bound admits it with the
    /// policy and semantics of that ordinary wake. And it is `Ephemeral`,
    /// not `Derived`: a restart discards it. Recovery keeps a derived input
    /// and replays its admission stamp, and refuses a continuation stamped
    /// as a content turn, so a derived job-end continuation left unfinished
    /// by a stop would keep its session from loading again, on this release
    /// and on an earlier one. Discarded, it costs only the wake: the job's
    /// end is told after the restart by the shell's own notice.
    ///
    /// Stored, it is an ordinary continuation with a turn append and holds
    /// no member an earlier release does not know.
    pub fn starter_job_ended(
        record: meerkat_core::types::SystemNoticeMessage,
        further_records: Vec<meerkat_core::types::SystemNoticeMessage>,
    ) -> Self {
        let several = !further_records.is_empty();
        let mut blocks = record.blocks;
        for further in further_records {
            blocks.extend(further.blocks);
        }
        let mut continuation = Self::detached_background_op_completed();
        continuation.reason = "starter_job_ended".to_string();
        continuation.header.durability = InputDurability::Ephemeral;
        continuation.handling_mode = HandlingMode::Queue;
        continuation.turn_append = Some(ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::SystemNotice {
                kind: record.kind,
                // One job: the append is that job's record as it stands.
                // Several: each block becomes its own record when the turn
                // is applied, with the body its record had.
                body: if several { None } else { record.body },
                blocks,
            },
            identity: None,
        });
        continuation
    }

    /// The transcript appends a job-end continuation carries, one durable
    /// completion record per ended job, in order; `None` for every other
    /// continuation.
    ///
    /// This is the one place that tells the job-end continuation from the
    /// others, by typed structure only: an ordinary continuation whose turn
    /// append is a `BackgroundJob` notice made of persisted job blocks and
    /// nothing else. A single block is the append as it stands; several are
    /// one record each, built as the released record constructor builds it.
    pub(crate) fn starter_job_end_appends(&self) -> Option<Vec<ConversationAppend>> {
        use meerkat_core::types::{SystemNoticeBlock, SystemNoticeKind, SystemNoticeMessage};
        if self.continuation_kind != ContinuationKind::Ordinary {
            return None;
        }
        let append = self.turn_append.as_ref()?;
        if append.role != ConversationAppendRole::SystemNotice {
            return None;
        }
        let CoreRenderable::SystemNotice { kind, blocks, .. } = &append.content else {
            return None;
        };
        if *kind != SystemNoticeKind::BackgroundJob || blocks.is_empty() {
            return None;
        }
        let every_block_is_a_job_record = blocks.iter().all(|block| {
            matches!(
                block,
                SystemNoticeBlock::BackgroundJob {
                    persisted: true,
                    ..
                }
            )
        });
        if !every_block_is_a_job_record {
            return None;
        }
        if blocks.len() == 1 {
            return Some(vec![append.clone()]);
        }
        Some(
            blocks
                .iter()
                .map(|block| {
                    let record = match block {
                        SystemNoticeBlock::BackgroundJob {
                            job_id,
                            display_name: Some(display_name),
                            status,
                            detail: Some(detail),
                            persisted: true,
                        } => SystemNoticeMessage::persisted_background_job(
                            display_name,
                            job_id,
                            *status,
                            detail.clone(),
                        ),
                        other => SystemNoticeMessage::with_blocks(
                            SystemNoticeKind::BackgroundJob,
                            None,
                            vec![other.clone()],
                        ),
                    };
                    ConversationAppend {
                        runtime_source: None,
                        role: ConversationAppendRole::SystemNotice,
                        content: CoreRenderable::SystemNotice {
                            kind: record.kind,
                            body: record.body,
                            blocks: record.blocks,
                        },
                        identity: None,
                    }
                })
                .collect(),
        )
    }

    /// Whether this is the continuation a job's end gives the agent that
    /// started the job ([`Self::starter_job_end_appends`]).
    pub(crate) fn is_starter_job_end(&self) -> bool {
        self.starter_job_end_appends().is_some()
    }
}

/// Explicit operation/lifecycle input admitted through runtime instead of
/// being smuggled through transcript projections or peer-only paths.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationInput {
    pub header: InputHeader,
    /// Stable operation identifier.
    pub operation_id: OperationId,
    /// Typed lifecycle event for the operation.
    pub event: OpEvent,
}

/// Build the core-owned peer conversation projection for a runtime peer input.
///
/// Peer-response terminal context projection is deliberately absent: the
/// typed `SystemNotice` conversation append is the terminal fact's only
/// Session representation.
pub(crate) fn peer_projection_from_peer_input(
    peer: &PeerInput,
) -> Option<PeerConversationProjection> {
    peer_projection_from_peer_input_with_id(peer, peer_canonical_id(peer)?.as_str())
}

fn peer_projection_from_peer_input_with_id(
    peer: &PeerInput,
    peer_id: &str,
) -> Option<PeerConversationProjection> {
    let peer_id = peer_id.to_string();

    match &peer.convention {
        Some(PeerConvention::Message) => Some(PeerConversationProjection::Message { peer_id }),
        Some(PeerConvention::Request { request_id, intent }) => {
            let peer_id = match meerkat_core::comms::PeerId::parse(peer_id.as_str()) {
                Ok(peer_id) => peer_id,
                Err(error) => {
                    tracing::warn!(
                        peer_id,
                        error = %error,
                        "dropping peer request projection with non-canonical peer_id"
                    );
                    return None;
                }
            };
            Some(PeerConversationProjection::Request {
                peer_id,
                display_name: peer_display_label(peer),
                request_id: request_id.clone(),
                intent: intent.clone(),
                payload: peer.payload.clone(),
            })
        }
        Some(PeerConvention::ResponseProgress { request_id, phase }) => {
            Some(PeerConversationProjection::ResponseProgress {
                peer_id,
                request_id: request_id.clone(),
                phase: *phase,
                payload: peer.payload.clone(),
            })
        }
        Some(PeerConvention::ResponseTerminal { .. }) => None,
        Some(PeerConvention::Lifecycle { kind }) => {
            let peer_id = match meerkat_core::comms::PeerId::parse(peer_id.as_str()) {
                Ok(peer_id) => peer_id,
                Err(error) => {
                    tracing::warn!(
                        peer_id,
                        error = %error,
                        "dropping peer lifecycle projection with non-canonical peer_id"
                    );
                    return None;
                }
            };
            Some(PeerConversationProjection::Lifecycle {
                peer_id,
                display_name: peer_display_label(peer),
                kind: *kind,
                payload: peer.payload.clone(),
            })
        }
        None => None,
    }
}

pub(crate) fn peer_response_terminal_fact(
    peer: &PeerInput,
) -> Result<Option<PeerResponseTerminalFact>, PeerResponseTerminalFactError> {
    let InputOrigin::Peer {
        peer_id,
        display_identity,
        runtime_id,
    } = &peer.header.source
    else {
        return Ok(None);
    };
    let Some(PeerConvention::ResponseTerminal { request_id, status }) = &peer.convention else {
        return Ok(None);
    };

    let transport_identity = runtime_id
        .as_ref()
        .map(ToString::to_string)
        .map(PeerResponseTerminalTransportIdentity::parse)
        .transpose()?;
    let source = PeerResponseTerminalSource::new(
        transport_identity,
        PeerResponseTerminalRouteIdentity::parse(peer_id.clone())?,
        PeerResponseTerminalDisplayIdentity::parse(
            display_identity
                .as_ref()
                .ok_or(PeerResponseTerminalFactError::MissingDisplayIdentity)?
                .clone(),
        )?,
    );
    Ok(Some(PeerResponseTerminalFact::new(
        source,
        PeerResponseTerminalCorrelationId::parse(request_id)?,
        *status,
        PeerResponseTerminalRenderPayload::new(peer.payload.clone()),
    )))
}

pub(crate) fn validate_peer_response_terminal_fact(
    input: &Input,
) -> Result<(), PeerResponseTerminalFactError> {
    let Input::Peer(peer) = input else {
        return Ok(());
    };
    peer_response_terminal_fact(peer).map(|_| ())
}

/// Lift an [`Input`] to its core peer projection when it is a peer input with a
/// peer-origin header.
#[cfg(test)]
pub(crate) fn peer_projection(input: &Input) -> Option<PeerConversationProjection> {
    let Input::Peer(peer) = input else {
        return None;
    };
    peer_projection_from_peer_input(peer)
}

fn peer_canonical_id(peer: &PeerInput) -> Option<String> {
    let InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
        return None;
    };
    Some(peer_id.clone())
}

fn peer_display_label(peer: &PeerInput) -> Option<String> {
    let InputOrigin::Peer {
        display_identity, ..
    } = &peer.header.source
    else {
        return None;
    };

    display_identity
        .as_ref()
        .map(|label| label.trim())
        .filter(|label| !label.is_empty())
        .map(ToOwned::to_owned)
}

/// Mint the typed peer-reply capability for a runtime input, when one exists.
///
/// Only peer *message* deliveries — the [`InputKind::PeerMessage`] grouping
/// (`PeerConvention::Message` or a bare peer input) — mint a reply capability.
/// Request/response conventions have their own correlated reply channel
/// (`send_response`) and mint none. A peer input whose origin `peer_id` is not
/// a canonical [`meerkat_core::comms::PeerId`] cannot mint a routable
/// capability: that is a producer bug, logged loudly and dropped rather than
/// smuggled into the tool seam. A delivery without a stamped correlation id
/// (the comms bridge stamps one on every classified peer ingress) carries no
/// reply selector and mints none.
pub(crate) fn peer_reply_capability(
    input: &Input,
) -> Option<meerkat_core::comms::PeerReplyCapability> {
    if input.kind() != InputKind::PeerMessage {
        return None;
    }
    let Input::Peer(peer) = input else {
        return None;
    };
    let InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
        return None;
    };
    let peer_id = match meerkat_core::comms::PeerId::parse(peer_id) {
        Ok(peer_id) => peer_id,
        Err(error) => {
            tracing::error!(
                peer_id,
                error = %error,
                "dropping peer reply capability with non-canonical peer_id"
            );
            return None;
        }
    };
    let correlation_id = peer.header.correlation_id.as_ref()?;
    Some(meerkat_core::comms::PeerReplyCapability {
        in_reply_to: meerkat_core::InteractionId(correlation_id.0),
        peer_id,
        display_name: peer_display_label(peer),
        kind: meerkat_core::comms::PeerReplyDeliveryKind::Message,
    })
}

/// Rendered prompt-text projection for a peer input.
pub(crate) fn peer_prompt_text(peer: &PeerInput) -> String {
    peer_projection_from_peer_input(peer)
        .map(|projection| {
            let prompt = projection.prompt_text();
            if prompt.is_empty() {
                peer.content.text_content()
            } else {
                prompt
            }
        })
        .unwrap_or_else(|| peer.content.text_content())
}

pub(crate) fn input_prompt_text(input: &Input) -> String {
    match input {
        Input::Prompt(p) => p.content.text_content(),
        Input::Peer(p) => peer_prompt_text(p),
        Input::FlowStep(f) => f.content.text_content(),
        Input::ExternalEvent(e) => external_event_projection_text(e),
        Input::Continuation(continuation) => format!("[Continuation] {}", continuation.reason),
        Input::Operation(operation) => {
            format!(
                "[Operation {}] {:?}",
                operation.operation_id, operation.event
            )
        }
    }
}

fn external_event_projection_text(event: &ExternalEventInput) -> String {
    let source_name = match &event.header.source {
        InputOrigin::External { source_name } if !source_name.trim().is_empty() => {
            source_name.as_str()
        }
        _ => event.event_type.as_str(),
    };
    let body = event
        .payload
        .get("body")
        .and_then(serde_json::Value::as_str)
        .map(str::trim);

    meerkat_core::interaction::format_external_event_projection(source_name, body)
}

/// The id a peer message's notice shows on its `Delivery ID` line, when it
/// shows one: the sender's envelope id, which the comms bridge stamps as the
/// input's correlation id. It is exactly the `in_reply_to` of the reply
/// capability the same input mints ([`peer_reply_capability`]).
///
/// Only a message (the message convention, or none) from a canonical peer
/// shows one. A request, a response and a lifecycle notice show none, and so
/// does a message whose sender is no canonical peer id.
///
/// The notice renderer and the reading of an acknowledgement's id both ask
/// here, so the id a member is shown and the id it can acknowledge cannot
/// come apart.
pub(crate) fn peer_message_delivery_id(
    peer: &PeerInput,
) -> Option<meerkat_core::interaction::InteractionId> {
    if !matches!(&peer.convention, Some(PeerConvention::Message) | None) {
        return None;
    }
    let InputOrigin::Peer { peer_id, .. } = &peer.header.source else {
        return None;
    };
    meerkat_core::comms::PeerId::parse(peer_id).ok()?;
    peer.header
        .correlation_id
        .as_ref()
        .map(|correlation| meerkat_core::InteractionId(correlation.0))
}

fn peer_notice_renderable(peer: &PeerInput) -> Option<CoreRenderable> {
    let (peer_id, display_name) = match &peer.header.source {
        InputOrigin::Peer {
            peer_id,
            display_identity,
            ..
        } => (peer_id.clone(), display_identity.clone()),
        _ => return None,
    };
    use meerkat_core::types::CommsNoticeKind;
    let (kind, request_id, intent, status) = match &peer.convention {
        Some(PeerConvention::Message) | None => (CommsNoticeKind::Message, None, None, None),
        Some(PeerConvention::Request { request_id, intent }) => (
            CommsNoticeKind::Request,
            Some(request_id.clone()),
            Some(intent.clone()),
            None,
        ),
        Some(PeerConvention::ResponseProgress { request_id, phase }) => (
            CommsNoticeKind::ResponseProgress,
            Some(request_id.clone()),
            None,
            Some(format!("{phase:?}")),
        ),
        Some(PeerConvention::ResponseTerminal { request_id, status }) => (
            CommsNoticeKind::ResponseTerminal,
            Some(request_id.clone()),
            None,
            Some(status.label().to_owned()),
        ),
        Some(PeerConvention::Lifecycle { kind }) => (
            CommsNoticeKind::Lifecycle,
            None,
            Some(kind.as_str().to_owned()),
            None,
        ),
    };
    let summary = match kind {
        CommsNoticeKind::Request => intent.as_ref().map_or_else(
            || "Peer request".to_string(),
            |intent| format!("Peer request: {intent}"),
        ),
        CommsNoticeKind::Lifecycle => intent.as_ref().map_or_else(
            || "Peer lifecycle".to_string(),
            |kind| format!("Peer lifecycle: {kind}"),
        ),
        CommsNoticeKind::ResponseProgress => "Peer response progress".to_string(),
        CommsNoticeKind::ResponseTerminal => "Peer response terminal".to_string(),
        CommsNoticeKind::Message | CommsNoticeKind::Other(_) => "Peer message".to_string(),
    };
    let content = match &peer.content {
        ContentInput::Text(body) if body.is_empty() => Vec::new(),
        ContentInput::Text(body) => {
            vec![meerkat_core::types::ContentBlock::Text { text: body.clone() }]
        }
        ContentInput::Blocks(blocks) => blocks.clone(),
    };
    // The peer routing identity is the canonical typed `PeerId`. Production
    // peer inputs always carry a hyphenated UUID here (the comms bridge stamps
    // `canonical_peer_id_string()`); parse once at this producer boundary. A
    // value that is not a valid `PeerId` cannot populate the typed identity, so
    // the notice renders without a peer identity (degraded projection) rather
    // than smuggling an unparseable string through the transcript.
    let notice_peer = meerkat_core::comms::PeerId::parse(&peer_id)
        .ok()
        .map(|id| SystemNoticePeer { id, display_name });
    // A peer message from a canonical peer names its delivery
    // ([`peer_message_delivery_id`]): the id the model reads is the one
    // `reply_to_peer` accepts and the one an acknowledgement names.
    let delivery_id = peer_message_delivery_id(peer);
    // The delivery the sender says this message answers (its signed
    // `in_reply_to`): shown on message notices only.
    let in_reply_to = if matches!(kind, CommsNoticeKind::Message) {
        peer.in_reply_to
    } else {
        None
    };
    Some(CoreRenderable::SystemNotice {
        kind: SystemNoticeKind::Comms,
        body: Some(summary.clone()),
        blocks: vec![SystemNoticeBlock::Comms {
            kind,
            direction: SystemNoticeDirection::Incoming,
            peer: notice_peer,
            // The envelope's sender-declared taint rides into the typed
            // transcript notice; `None` (no declaration) stays distinct from
            // an affirmative `Clean` declaration.
            sender_taint: peer.sender_taint,
            request_id,
            intent,
            status,
            summary: Some(summary),
            payload: peer.payload.clone(),
            content,
            delivery_id,
            in_reply_to,
        }],
    })
}

fn external_event_notice_renderable(event: &ExternalEventInput) -> CoreRenderable {
    let source = match &event.header.source {
        InputOrigin::External { source_name } if !source_name.trim().is_empty() => {
            source_name.clone()
        }
        _ => event.event_type.clone(),
    };
    let body = event
        .payload
        .get("body")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|body| !body.is_empty())
        .map(ToOwned::to_owned);
    let summary = body.as_ref().map_or_else(
        || format!("External event via {source}"),
        std::clone::Clone::clone,
    );
    CoreRenderable::SystemNotice {
        kind: SystemNoticeKind::ExternalEvent,
        body: Some(summary.clone()),
        blocks: vec![SystemNoticeBlock::ExternalEvent {
            source,
            event_type: event.event_type.clone(),
            summary: Some(summary),
            body,
            payload: Some(event.payload.clone()),
            content: event.blocks.clone().unwrap_or_default(),
        }],
    }
}

fn input_to_append(input: &Input) -> Option<ConversationAppend> {
    // Terminal peer responses always carry their typed comms notice as the
    // turn's conversation append — with or without multimodal blocks. The
    // former `blocks: None => no append` special case left the mandatory
    // `AppendContentAndRun` reaction turn with a fabricated empty prompt,
    // which providers reject (Anthropic: "user messages must have non-empty
    // content") and which violates the typed-run-input doctrine that no
    // empty-string prompt is ever synthesized.
    let (role, content) = match input {
        Input::Prompt(p)
            if !p.typed_turn_appends.is_empty()
                && match &p.content {
                    ContentInput::Text(text) => text.trim().is_empty(),
                    ContentInput::Blocks(blocks) => blocks.is_empty(),
                } =>
        {
            return None;
        }
        Input::Prompt(p) => match &p.content {
            ContentInput::Blocks(blocks) => (
                ConversationAppendRole::User,
                CoreRenderable::Blocks {
                    blocks: blocks.clone(),
                },
            ),
            ContentInput::Text(_) => (
                ConversationAppendRole::User,
                CoreRenderable::Text {
                    text: input_prompt_text(input),
                },
            ),
        },
        Input::Peer(p) => peer_notice_renderable(p)
            .map(|content| (ConversationAppendRole::SystemNotice, content))?,
        Input::FlowStep(f) => (
            ConversationAppendRole::SystemNotice,
            flow_step_run_renderable(f),
        ),
        Input::ExternalEvent(e) => (
            ConversationAppendRole::SystemNotice,
            external_event_notice_renderable(e),
        ),
        // A job-end continuation: its first job's record. The further
        // records are the projection's additional appends.
        Input::Continuation(continuation) => {
            return match continuation.starter_job_end_appends() {
                Some(records) => records.into_iter().next(),
                None => continuation.turn_append.clone(),
            };
        }
        Input::Operation(_) => return None,
    };

    Some(ConversationAppend {
        runtime_source: None,
        role,
        content,
        identity: None,
    })
}

fn flow_step_run_renderable(flow_step: &FlowStepInput) -> CoreRenderable {
    // Directed deliveries replay against a persisted RunStarted digest.
    // Keep that projection stable when recovering a pre-upgrade delivery.
    let (detail, content) = match &flow_step.content {
        ContentInput::Blocks(blocks) if flow_step.directed_interaction_id.is_none() => {
            (None, blocks.clone())
        }
        _ => (Some(flow_step.content.text_content()), Vec::new()),
    };
    CoreRenderable::SystemNotice {
        kind: SystemNoticeKind::Generic,
        body: Some(format!("Flow step {}", flow_step.step_id)),
        blocks: vec![SystemNoticeBlock::RuntimeNotice {
            category: "flow_step".to_string(),
            detail,
            payload: None,
            content,
        }],
    }
}

/// Canonical content published in `AgentEvent::RunStarted` for one runtime
/// input when it starts a turn by itself.
///
/// Runtime-authored typed appends are lowered by the session service into the
/// same provider/model projection before the agent emits `RunStarted`. Keep
/// host-side terminal attribution on this helper so peer notice rendering,
/// multimodal blocks, injected context, and any additional typed appends
/// cannot drift from the real turn-start projection.
pub fn runtime_input_run_started_content(input: &Input) -> Option<ContentInput> {
    let projection = runtime_input_projection(input);
    let appends = projection
        .injected_context_appends
        .into_iter()
        .chain(projection.append)
        .chain(projection.additional_appends)
        .collect::<Vec<_>>();
    (!appends.is_empty()).then(|| {
        meerkat_core::lifecycle::run_primitive::model_projection_content_input_from_conversation_appends(
            &appends,
        )
    })
}

/// Validate a runtime-tracked interaction input and return its exact
/// singleton `RunStarted` model projection.
///
/// The validation is part of the public cross-crate seam: the host journal may
/// recover either a directed flow step or an explicitly tracked peer input,
/// but it must never infer custody from an ordinary persisted input that only
/// happens to share the same idempotency key.
pub fn directed_input_run_started_content(input: &Input) -> Result<ContentInput, String> {
    if validated_directed_interaction_id(input)?.is_none() {
        return Err("persisted runtime input does not carry directed interaction custody".into());
    }
    runtime_input_run_started_content(input)
        .ok_or_else(|| "directed runtime input has no turn-start projection".to_string())
}

/// Stable compact identity for the canonical content carried by a
/// `RunStarted` event.
///
/// Durable directed-input attribution retains this digest after the original
/// replay payload is retired, so terminal recovery remains exact without
/// retaining O(payload) state.
pub fn run_started_content_digest(content: &ContentInput) -> Result<String, String> {
    let mut canonical = content.clone();
    if let ContentInput::Blocks(blocks) = &mut canonical {
        for block in blocks {
            if let meerkat_core::types::ContentBlock::Image {
                media_type,
                data: ImageData::Inline { data },
            } = block
            {
                let canonical_media_type = media_type.clone();
                let blob_id = meerkat_core::blob::content_blob_id(media_type, data);
                *block = meerkat_core::types::ContentBlock::Image {
                    media_type: canonical_media_type,
                    data: ImageData::Blob { blob_id },
                };
            }
        }
    }
    let encoded = serde_json::to_vec(&canonical)
        .map_err(|error| format!("failed to encode canonical RunStarted content: {error}"))?;
    let mut digest = Sha256::new();
    digest.update(b"meerkat:run-started-content:v1\0");
    digest.update(encoded);
    Ok(format!("{:x}", digest.finalize()))
}

pub fn directed_input_run_started_content_digest(input: &Input) -> Result<String, String> {
    directed_input_run_started_content(input)
        .and_then(|content| run_started_content_digest(&content))
}

/// Lower host-attached injected context entries into typed
/// `InjectedContext`-role transcript appends, preserving delivery order.
/// The typed slot the content arrived in mints the transcript role.
fn injected_context_appends(entries: &[ContentInput]) -> Vec<ConversationAppend> {
    entries
        .iter()
        .map(|entry| ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::InjectedContext,
            content: match entry {
                ContentInput::Blocks(blocks) => CoreRenderable::Blocks {
                    blocks: blocks.clone(),
                },
                ContentInput::Text(text) => CoreRenderable::Text { text: text.clone() },
            },
            identity: None,
        })
        .collect()
}

pub(crate) fn runtime_input_projection(
    input: &Input,
) -> crate::ingress_types::RuntimeInputProjection {
    crate::ingress_types::RuntimeInputProjection {
        injected_context_appends: match input {
            Input::Prompt(prompt) => injected_context_appends(&prompt.injected_context),
            Input::Peer(peer) => injected_context_appends(&peer.injected_context),
            _ => Vec::new(),
        },
        append: input_to_append(input),
        additional_appends: match input {
            Input::Prompt(prompt) => prompt.typed_turn_appends.clone(),
            // A job-end continuation of several ended jobs: one record per
            // further job, after the first job's record (`append`).
            Input::Continuation(continuation) => continuation
                .starter_job_end_appends()
                .map(|records| records.into_iter().skip(1).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        },
    }
}

pub(crate) fn runtime_input_projection_for_machine_batch(
    input: &Input,
) -> crate::ingress_types::RuntimeInputProjection {
    runtime_input_projection(input)
}

/// Typed shape of `input`'s runtime-authored transcript appends, reported to
/// `ResolveAdmissionPlan`. This reads typed structure only (the variant, each
/// append's typed role, identity slot and notice kind, which typed
/// turn-metadata fields are set, and whether the input is a directed
/// interaction), never text content.
///
/// A content input (a prompt, a peer message, request or lifecycle notice, an
/// external event or a flow step) is `InTurnEligible` when ALL of:
/// - it is not a directed interaction: a directed peer input or flow step owns
///   a terminal whose `RunStarted` attribution needs its own turn;
/// - the turn metadata it carries of its own
///   ([`crate::runtime_loop::input_own_turn_metadata`]) holds nothing a running
///   turn cannot honour
///   ([`meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata::joins_running_turn`]:
///   no System prompts, skill references, tool overlay, model routing, render
///   metadata and so on);
/// - its projection writes at least one transcript row, and every row can be
///   written into a running turn
///   ([`meerkat_core::lifecycle::conversation_append_joins_running_turn`]: a
///   `SystemNotice`, `User` or `InjectedContext` row without an append
///   identity, and never a synthetic refresh-projection notice that the next
///   boundary refresh would remove).
///
/// Any other content input is `FollowUpOnly`, so it takes the follow-up turn
/// that applies all of it. Peer responses, continuations and operations carry
/// no content row of their own and report `Untyped`.
pub(crate) fn admission_turn_append_shape(
    input: &Input,
) -> crate::meerkat_machine::dsl::AdmissionTurnAppendShape {
    use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
    let directed = match input {
        Input::Prompt(_) | Input::ExternalEvent(_) => false,
        Input::Peer(peer) => match peer.convention {
            Some(
                PeerConvention::ResponseProgress { .. } | PeerConvention::ResponseTerminal { .. },
            ) => return AdmissionTurnAppendShape::Untyped,
            Some(
                PeerConvention::Message
                | PeerConvention::Request { .. }
                | PeerConvention::Lifecycle { .. },
            )
            | None => peer.directed_interaction_id.is_some(),
        },
        Input::FlowStep(flow_step) => flow_step.directed_interaction_id.is_some(),
        Input::Continuation(_) | Input::Operation(_) => {
            return AdmissionTurnAppendShape::Untyped;
        }
    };
    if directed {
        return AdmissionTurnAppendShape::FollowUpOnly;
    }
    let metadata_joins = crate::runtime_loop::input_own_turn_metadata(input).joins_running_turn();
    let appends = projection_durable_boundary_appends(&runtime_input_projection(input));
    let appends_join = !appends.is_empty()
        && appends
            .iter()
            .all(meerkat_core::lifecycle::conversation_append_joins_running_turn);
    if metadata_joins && appends_join {
        AdmissionTurnAppendShape::InTurnEligible
    } else {
        AdmissionTurnAppendShape::FollowUpOnly
    }
}

/// The exact conversation appends a durable in-turn delivery writes for one
/// admitted input: the same list, in the same order, that its fallback
/// follow-up turn would write (`injected context ++ main append ++ typed
/// appends`), so both delivery paths produce the same transcript rows.
pub(crate) fn projection_durable_boundary_appends(
    projection: &crate::ingress_types::RuntimeInputProjection,
) -> Vec<ConversationAppend> {
    projection
        .injected_context_appends
        .iter()
        .cloned()
        .chain(projection.append.clone())
        .chain(projection.additional_appends.iter().cloned())
        .collect()
}

/// Project one exact machine-admitted live steer into request-only user
/// context. Input-store persistence remains the retry/idempotency owner; this
/// clone-cheap value is only the provider-request projection.
///
/// Terminal peer responses are deliberately excluded: their ordinary
/// `SystemNotice` conversation append is the single durable fact. An
/// idle-normalized steer is also excluded because the machine has converted
/// it to an ordinary queued turn.
pub(crate) fn projection_to_transient_turn_context(
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext> {
    if !semantics.live_interrupt_required
        || semantics.peer_response_terminal_apply_intent.is_some()
        || semantics.execution_handling_mode == Some(HandlingMode::Queue)
    {
        return None;
    }
    // Only the request-only class projects into a single model request. A
    // durable-class input writes its full typed projection (in-turn or in its
    // follow-up turn) and a follow-up-only input always takes the follow-up,
    // so neither may drop its typed appends into request-only text.
    if let Some(class) = semantics.live_boundary_delivery
        && class != crate::ingress_types::LiveBoundaryDeliveryClass::RequestOnly
    {
        return None;
    }

    let rendered = projection
        .append
        .as_ref()
        .map(|append| append.content.render_text())?;
    // Empty content cannot form a provider request item. Whitespace remains
    // exact and significant; do not repeat the retired trim-and-drop policy.
    meerkat_core::lifecycle::run_primitive::TurnRequestContext::new(rendered).ok()
}

pub(crate) fn input_to_transient_turn_context(
    input: &Input,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext> {
    projection_to_transient_turn_context(
        &runtime_input_projection_for_machine_batch(input),
        semantics,
    )
}

pub(crate) fn projection_has_transient_turn_context(
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> bool {
    projection_to_transient_turn_context(projection, semantics).is_some()
}

pub(crate) fn projection_conversation_appends(
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Vec<ConversationAppend> {
    if projection_has_transient_turn_context(projection, semantics) {
        return Vec::new();
    }
    projection
        .injected_context_appends
        .clone()
        .into_iter()
        .chain(projection.append.clone())
        .chain(projection.additional_appends.clone())
        .collect()
}

#[cfg(test)]
fn projection_transient_context_text(
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> Option<String> {
    projection_to_transient_turn_context(projection, semantics)
        .map(|context| context.as_str().to_owned())
}

#[cfg(test)]
fn live_steer_semantics() -> crate::ingress_types::RuntimeInputSemantics {
    crate::ingress_types::RuntimeInputSemantics {
        boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunCheckpoint,
        execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        execution_handling_mode: None,
        peer_response_terminal_apply_intent: None,
        live_interrupt_required: true,
        live_boundary_delivery: Some(crate::ingress_types::LiveBoundaryDeliveryClass::RequestOnly),
    }
}

#[cfg(test)]
fn terminal_semantics() -> crate::ingress_types::RuntimeInputSemantics {
    crate::ingress_types::RuntimeInputSemantics {
        boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
        execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
        execution_handling_mode: None,
        peer_response_terminal_apply_intent: Some(
            meerkat_core::lifecycle::run_primitive::PeerResponseTerminalApplyIntent::AppendContentAndRun,
        ),
        live_interrupt_required: true,
        live_boundary_delivery: Some(crate::ingress_types::LiveBoundaryDeliveryClass::RequestOnly),
    }
}

#[cfg(test)]
fn projection_durable_notice_count(
    projection: &crate::ingress_types::RuntimeInputProjection,
    semantics: crate::ingress_types::RuntimeInputSemantics,
) -> usize {
    projection_conversation_appends(projection, semantics)
        .iter()
        .filter(|append| append.role == ConversationAppendRole::SystemNotice)
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn make_header() -> InputHeader {
        InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Operator,
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        }
    }

    fn typed_runtime_notice_append(detail: &str) -> ConversationAppend {
        ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::SystemNotice {
                kind: meerkat_core::types::SystemNoticeKind::Generic,
                body: Some(detail.to_string()),
                blocks: vec![meerkat_core::types::SystemNoticeBlock::RuntimeNotice {
                    category: "test".to_string(),
                    detail: Some(detail.to_string()),
                    payload: None,
                    content: Vec::new(),
                }],
            },
            identity: None,
        }
    }

    #[test]
    fn prompt_input_serde() {
        let input = Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: make_header(),
            content: "hello".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "prompt");
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::Prompt(_)));
    }

    #[test]
    fn prompt_input_typed_turn_appends_project_without_user_text() {
        let append = typed_runtime_notice_append("peer delivery");
        let input = Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: make_header(),
            content: ContentInput::Text(String::new()),
            typed_turn_appends: vec![append.clone()],
            turn_metadata: None,
        });

        let projection = runtime_input_projection(&input);
        assert!(
            projection.append.is_none(),
            "empty runtime-authored prompt carrier must not synthesize a user append"
        );
        assert_eq!(projection.additional_appends, vec![append]);
    }

    /// Injected context on a prompt input projects into a distinct
    /// `InjectedContext`-role append slot, preserving delivery order — never
    /// the generic `additional_appends` carrier (which chains AFTER the user
    /// append).
    #[test]
    fn prompt_input_injected_context_projects_before_user_append() {
        let input = Input::Prompt(PromptInput {
            injected_context: vec![
                ContentInput::Text("ambient alpha".to_string()),
                ContentInput::Text("ambient beta".to_string()),
            ],
            header: make_header(),
            content: "the prompt".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });

        let projection = runtime_input_projection(&input);
        assert_eq!(projection.injected_context_appends.len(), 2);
        assert!(
            projection
                .injected_context_appends
                .iter()
                .all(|append| { append.role == ConversationAppendRole::InjectedContext })
        );
        assert_eq!(
            projection.injected_context_appends[0].content,
            CoreRenderable::Text {
                text: "ambient alpha".to_string()
            }
        );
        assert_eq!(
            projection.injected_context_appends[1].content,
            CoreRenderable::Text {
                text: "ambient beta".to_string()
            }
        );
        assert!(
            projection.additional_appends.is_empty(),
            "injected context must not ride the generic typed_turn_appends carrier"
        );
        assert!(projection.append.is_some(), "user append must survive");
    }

    /// Injected context riding a supervisor bridge delivery projects before
    /// the peer's own append (which lowers as a SystemNotice).
    #[test]
    fn peer_input_injected_context_projects_before_peer_append() {
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: "peer-1".into(),
            display_identity: Some("Peer One".into()),
            runtime_id: None,
        };
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: vec![ContentInput::Text("supervisor ambient".to_string())],
            sender_taint: None,
            header,
            convention: Some(PeerConvention::Message),
            content: "work content".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });

        let projection = runtime_input_projection(&input);
        assert_eq!(projection.injected_context_appends.len(), 1);
        assert_eq!(
            projection.injected_context_appends[0].role,
            ConversationAppendRole::InjectedContext
        );
        assert!(
            projection.append.is_some(),
            "peer work append must survive alongside injected context"
        );
    }

    /// Absent `injected_context` deserializes to empty (pre-field persisted
    /// inputs stay readable) and empty is omitted on serialization.
    #[test]
    fn prompt_input_injected_context_serde_default_and_omission() {
        let input = Input::Prompt(PromptInput {
            injected_context: vec![ContentInput::Text("ambient".to_string())],
            header: make_header(),
            content: "hello".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert!(json.get("injected_context").is_some());
        let parsed: Input = serde_json::from_value(json).unwrap();
        let Input::Prompt(prompt) = parsed else {
            panic!("expected prompt input");
        };
        assert_eq!(prompt.injected_context.len(), 1);

        let empty = Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: make_header(),
            content: "hello".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });
        let mut json = serde_json::to_value(&empty).unwrap();
        assert!(
            json.get("injected_context").is_none(),
            "empty injected context must be omitted on the wire"
        );
        // Pre-field persisted input (no key at all) deserializes to empty.
        json.as_object_mut().unwrap().remove("injected_context");
        let parsed: Input = serde_json::from_value(json).unwrap();
        let Input::Prompt(prompt) = parsed else {
            panic!("expected prompt input");
        };
        assert!(prompt.injected_context.is_empty());
    }

    #[test]
    fn prompt_input_typed_turn_appends_serde_roundtrip() {
        let append = typed_runtime_notice_append("typed appends persist");
        let input = Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: make_header(),
            content: ContentInput::Text(String::new()),
            typed_turn_appends: vec![append.clone()],
            turn_metadata: None,
        });

        let json = serde_json::to_value(&input).unwrap();
        let parsed: Input = serde_json::from_value(json).unwrap();
        let Input::Prompt(prompt) = parsed else {
            panic!("expected prompt input");
        };
        assert_eq!(prompt.content.text_content(), "");
        assert_eq!(prompt.typed_turn_appends, vec![append]);
    }

    #[test]
    fn peer_input_message_serde() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Message),
            content: "hi there".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "peer");
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::Peer(_)));
    }

    fn peer_input_with(
        peer_id: &str,
        convention: Option<PeerConvention>,
        correlation_id: Option<CorrelationId>,
    ) -> Input {
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: peer_id.into(),
            display_identity: Some("  display-agent  ".into()),
            runtime_id: None,
        };
        header.correlation_id = correlation_id;
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header,
            convention,
            content: "hi there".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        })
    }

    /// #1608 contract: every member-kickoff lifecycle notice, classified by
    /// the generated peer-ingress authority and projected through the comms
    /// bridge, appends a visible `lifecycle` comms notice: the kind as
    /// `intent`, the typed params as `payload`, no request id, and content
    /// that asks for no reply. The serialized block is the session-history
    /// shape the console renders (printed for fixture capture).
    #[test]
    fn kickoff_lifecycle_notice_appends_a_lifecycle_comms_notice() {
        use meerkat_core::comms::{PeerId, PeerLifecycleKind};
        use meerkat_core::interaction::{
            InboxInteraction, InteractionContent, InteractionId, PeerIngressEnvelopeFacts,
            PeerIngressEnvelopeKind, PeerIngressFact, PeerIngressIdentity, PeerInputCandidate,
        };
        let handle = crate::test_peer_comms_handle();
        let sender = PeerId::parse("6f6114cd-2cf7-590f-a172-0e36feacd12c").expect("peer id");
        let display = "incident-command-center/delivery/delivery-lead";
        let params = serde_json::json!({ "peer": "delivery-lead", "role": "delivery" });
        for kind in [
            PeerLifecycleKind::KickoffPending,
            PeerLifecycleKind::KickoffStarting,
            PeerLifecycleKind::KickoffStarted,
            PeerLifecycleKind::KickoffCallbackPending,
            PeerLifecycleKind::KickoffFailed,
            PeerLifecycleKind::KickoffCancelled,
        ] {
            let id = InteractionId(uuid::Uuid::new_v4());
            let admission = handle
                .classify_external_envelope(PeerIngressEnvelopeFacts {
                    item_id: id.to_string(),
                    from_peer: display.to_string(),
                    from_peer_id: sender,
                    kind: PeerIngressEnvelopeKind::Lifecycle {
                        kind,
                        params: params.clone(),
                    },
                })
                .expect("kickoff lifecycle classifies");
            let classification = admission.classification;
            let candidate = PeerInputCandidate::new(
                InboxInteraction {
                    objective_id: None,
                    sender_taint: None,
                    id,
                    from_route: Some(sender),
                    from: display.to_string(),
                    content: InteractionContent::Request {
                        intent: kind.as_str().to_string(),
                        params: params.clone(),
                        blocks: None,
                    },
                    rendered_text: admission.rendered_text,
                    handling_mode: HandlingMode::Queue,
                    render_metadata: None,
                },
                PeerIngressFact::peer(
                    id,
                    classification.class,
                    classification.kind,
                    Some(classification.auth),
                    PeerIngressIdentity::new(
                        sender,
                        display.to_string(),
                        meerkat_core::PeerIngressConvention::Lifecycle {
                            kind,
                            peer: "delivery-lead".to_string(),
                        },
                    ),
                ),
                admission.lifecycle_peer,
            );
            let input = crate::comms_bridge::classified_interaction_to_runtime_input(
                &candidate,
                &crate::identifiers::LogicalRuntimeId::new("fixture"),
            )
            .expect("kickoff notice projects to runtime input");
            assert_eq!(input.kind(), InputKind::PeerRequest);
            let append = input_to_append(&input).expect("kickoff notice appends");
            assert_eq!(append.role, ConversationAppendRole::SystemNotice);
            let CoreRenderable::SystemNotice { body, blocks, .. } = &append.content else {
                panic!("kickoff notice must append a system notice");
            };
            let summary = format!("Peer lifecycle: {kind}");
            assert_eq!(body.as_deref(), Some(summary.as_str()));
            let [block] = blocks.as_slice() else {
                panic!("one comms block");
            };
            let json = serde_json::to_value(block).expect("serialize block");
            assert_eq!(json["type"], "comms");
            assert_eq!(json["kind"], "lifecycle");
            assert_eq!(json["direction"], "incoming");
            assert_eq!(json["intent"], kind.as_str());
            assert_eq!(json["summary"], summary.as_str());
            assert_eq!(json["payload"], params);
            assert_eq!(json["peer"]["id"], sender.to_string());
            assert!(
                json.get("request_id")
                    .is_none_or(serde_json::Value::is_null)
            );
            let text = json["content"][0]["text"].as_str().unwrap_or_default();
            assert!(
                text.contains("not a request") && !text.contains("Request ID"),
                "{kind} content must ask for no reply: {text}"
            );
            println!(
                "FIXTURE {kind} {}",
                serde_json::json!({
                    "role": "system_notice",
                    "kind": "comms",
                    "body": body,
                    "blocks": [json],
                })
            );
        }
    }

    /// Only the `InputKind::PeerMessage` grouping mints a reply capability:
    /// request/response conventions and non-peer inputs mint none, and a
    /// message delivery without a stamped correlation id has no selector.
    #[test]
    fn non_message_conventions_mint_no_reply_capability() {
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963005";
        let correlation = CorrelationId::from_uuid(uuid::Uuid::from_u128(9));

        let message = peer_input_with(
            peer_id,
            Some(PeerConvention::Message),
            Some(correlation.clone()),
        );
        let capability = peer_reply_capability(&message)
            .expect("message convention with correlation must mint a capability");
        assert_eq!(
            capability.peer_id,
            meerkat_core::comms::PeerId::parse(peer_id).expect("canonical id")
        );
        assert_eq!(
            capability.in_reply_to,
            meerkat_core::InteractionId(uuid::Uuid::from_u128(9))
        );
        assert_eq!(
            capability.display_name.as_deref(),
            Some("display-agent"),
            "display identity must be trimmed"
        );
        assert_eq!(
            capability.kind,
            meerkat_core::comms::PeerReplyDeliveryKind::Message
        );

        let bare = peer_input_with(peer_id, None, Some(correlation.clone()));
        assert!(
            peer_reply_capability(&bare).is_some(),
            "bare peer input groups as PeerMessage and must mint"
        );

        let request = peer_input_with(
            peer_id,
            Some(PeerConvention::Request {
                request_id: "req-1".into(),
                intent: "review".into(),
            }),
            Some(correlation.clone()),
        );
        assert!(peer_reply_capability(&request).is_none());

        let progress = peer_input_with(
            peer_id,
            Some(PeerConvention::ResponseProgress {
                request_id: "req-1".into(),
                phase: ResponseProgressPhase::Accepted,
            }),
            Some(correlation.clone()),
        );
        assert!(peer_reply_capability(&progress).is_none());

        let terminal = peer_input_with(
            peer_id,
            Some(PeerConvention::ResponseTerminal {
                request_id: "req-1".into(),
                status: ResponseTerminalStatus::Completed,
            }),
            Some(correlation),
        );
        assert!(peer_reply_capability(&terminal).is_none());

        let no_correlation = peer_input_with(peer_id, Some(PeerConvention::Message), None);
        assert!(
            peer_reply_capability(&no_correlation).is_none(),
            "a delivery without a correlation id has no reply selector"
        );

        let prompt = Input::Prompt(PromptInput::new("hello", None));
        assert!(peer_reply_capability(&prompt).is_none());
    }

    #[test]
    fn non_canonical_peer_id_mints_no_reply_capability() {
        let input = peer_input_with(
            "peer-1",
            Some(PeerConvention::Message),
            Some(CorrelationId::from_uuid(uuid::Uuid::from_u128(9))),
        );
        assert!(
            peer_reply_capability(&input).is_none(),
            "a non-canonical peer id must fail the mint, never smuggle a raw string"
        );
    }

    #[test]
    fn peer_message_blocks_preserve_typed_comms_content_without_prefix_injection() {
        let peer_id = "018f6f79-7a82-7c4e-a552-a3b86f963005";
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: peer_id.into(),
            display_identity: Some("display-agent".into()),
            runtime_id: None,
        };
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header,
            convention: Some(PeerConvention::Message),
            content: ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "caption".into(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "abc".into(),
                },
            ]),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });

        let Input::Peer(peer) = &input else {
            panic!("expected peer input");
        };
        assert_eq!(
            peer_projection_from_peer_input(peer)
                .and_then(|projection| projection.block_prefix_text())
                .as_deref(),
            Some(format!("Peer message from {peer_id}").as_str())
        );

        let projection = runtime_input_projection(&input);
        let append = projection.append.expect("conversation append");
        let CoreRenderable::SystemNotice { blocks, .. } = append.content else {
            panic!("expected typed system notice");
        };
        let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
            blocks.first()
        else {
            panic!("expected comms block");
        };
        assert_eq!(
            peer.as_ref().and_then(|peer| peer.display_name.as_deref()),
            Some("display-agent")
        );
        assert_eq!(
            content.first(),
            Some(&meerkat_core::types::ContentBlock::Text {
                text: "caption".into()
            })
        );
    }

    /// Ask 5 gate (receiver end-to-end at the transcript notice): a peer
    /// input carrying the envelope's sender-declared taint produces a typed
    /// `SystemNoticeBlock::Comms` whose `sender_taint` preserves the
    /// declaration, and the model projection appends a marker for `Tainted`
    /// ONLY — `Clean` and `None` (no declaration) deliberately render
    /// identically while the typed field stays distinct.
    #[test]
    fn peer_message_sender_taint_reaches_typed_comms_notice_and_model_projection() {
        use meerkat_core::comms::SenderContentTaint;

        let notice_block = |declared: Option<SenderContentTaint>| {
            let mut header = make_header();
            header.source = InputOrigin::Peer {
                peer_id: "018f6f79-7a82-7c4e-a552-a3b86f963005".into(),
                display_identity: Some("display-agent".into()),
                runtime_id: None,
            };
            let input = Input::Peer(PeerInput {
                directed_interaction_id: None,
                objective_id: None,
                system_prompts: Vec::new(),
                injected_context: Vec::new(),
                sender_taint: declared,
                header,
                convention: Some(PeerConvention::Message),
                content: "hello from peer".into(),
                payload: None,
                handling_mode: None,
                in_reply_to: None,
            });
            let projection = runtime_input_projection(&input);
            let append = projection.append.expect("conversation append");
            let CoreRenderable::SystemNotice { blocks, .. } = append.content else {
                panic!("expected typed system notice");
            };
            blocks.first().cloned().expect("comms block")
        };

        let tainted_block = notice_block(Some(SenderContentTaint::Tainted));
        let clean_block = notice_block(Some(SenderContentTaint::Clean));
        let undeclared_block = notice_block(None);

        let taint_of = |block: &meerkat_core::types::SystemNoticeBlock| {
            let meerkat_core::types::SystemNoticeBlock::Comms { sender_taint, .. } = block else {
                panic!("expected comms block");
            };
            *sender_taint
        };
        assert_eq!(taint_of(&tainted_block), Some(SenderContentTaint::Tainted));
        assert_eq!(taint_of(&clean_block), Some(SenderContentTaint::Clean));
        assert_eq!(
            taint_of(&undeclared_block),
            None,
            "no declaration must stay None in the transcript, never coalesced into Clean"
        );

        let tainted_text = tainted_block.model_projection_text();
        let clean_text = clean_block.model_projection_text();
        let undeclared_text = undeclared_block.model_projection_text();
        assert!(
            tainted_text.contains("[sender declared this content tainted]"),
            "declared taint must be model-visible: {tainted_text}"
        );
        assert_eq!(
            clean_text, undeclared_text,
            "Clean and no-declaration deliberately render identically; the typed field is the carrier"
        );
        assert!(!clean_text.contains("tainted"));
    }

    #[test]
    fn peer_response_terminal_projects_one_durable_notice_without_sidecar_context() {
        let route_id = "018f6f79-7a82-7c4e-a552-a3b86f9630f2";
        let request_id = "018f6f79-7a82-7c4e-a552-a3b86f9630f1";
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: route_id.into(),
            display_identity: Some("display-agent".into()),
            runtime_id: None,
        };
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header,
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: request_id.into(),
                status: ResponseTerminalStatus::Completed,
            }),
            content: "response body".into(),
            payload: Some(serde_json::json!({"answer":"ok"})),
            handling_mode: None,
            in_reply_to: None,
        });

        let Input::Peer(peer) = &input else {
            panic!("expected peer input");
        };
        assert!(
            peer_projection_from_peer_input(peer).is_none(),
            "terminal peer response projection must not be built before machine batch selection"
        );

        let projection = runtime_input_projection_for_machine_batch(&input);
        assert_eq!(
            projection_durable_notice_count(&projection, terminal_semantics()),
            1
        );
        let CoreRenderable::SystemNotice { blocks, .. } =
            projection.append.expect("durable notice").content
        else {
            panic!("expected typed notice");
        };
        let Some(meerkat_core::types::SystemNoticeBlock::Comms { peer, .. }) = blocks.first()
        else {
            panic!("expected comms block");
        };
        assert_eq!(
            peer.as_ref().and_then(|peer| peer.display_name.as_deref()),
            Some("display-agent")
        );
        assert_eq!(
            peer.as_ref().map(|peer| peer.id),
            Some(meerkat_core::comms::PeerId::parse(route_id).expect("valid route id"))
        );
    }

    #[test]
    fn live_steer_projects_ordinary_append_as_request_only_user_context() {
        let projection = crate::ingress_types::RuntimeInputProjection {
            injected_context_appends: Vec::new(),
            append: Some(ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::User,
                content: CoreRenderable::Text {
                    text: "steer at the active turn".into(),
                },
                identity: None,
            }),
            additional_appends: Vec::new(),
        };

        assert_eq!(
            projection_transient_context_text(&projection, live_steer_semantics()).as_deref(),
            Some("steer at the active turn")
        );
        assert!(projection_conversation_appends(&projection, live_steer_semantics()).is_empty());
    }

    #[test]
    fn continuation_projection_uses_ordinary_turn_append_for_request_context() {
        let input = Input::Continuation(ContinuationInput {
            header: make_header(),
            reason: "workgraph_attention".into(),
            continuation_kind: ContinuationKind::WorkgraphAttention,
            handling_mode: HandlingMode::Steer,
            request_id: Some("binding-1".into()),
            turn_tool_overlay: Some(TurnToolOverlay {
                tool_choice_plan: Vec::new(),
                allowed_tools: Some(vec!["workgraph_add_evidence".into()]),
                blocked_tools: None,
                dispatch_context: Default::default(),
            }),
            turn_append: Some(ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::User,
                content: CoreRenderable::Text {
                    text: "WorkGraph attention projection".into(),
                },
                identity: None,
            }),
        });
        let projection = runtime_input_projection_for_machine_batch(&input);
        assert_eq!(
            projection_transient_context_text(&projection, live_steer_semantics()).as_deref(),
            Some("WorkGraph attention projection")
        );
        let metadata = crate::runtime_loop::for_input(
            &input,
            crate::ingress_types::RuntimeInputSemantics {
                boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                execution_kind: meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                execution_handling_mode: None,
                peer_response_terminal_apply_intent: None,
                live_interrupt_required: false,
                live_boundary_delivery: None,
            },
        );
        assert_eq!(
            metadata
                .turn_tool_overlay
                .and_then(|overlay| overlay.allowed_tools),
            Some(vec!["workgraph_add_evidence".into()])
        );
    }

    fn steer_peer_input(convention: PeerConvention, body: &str) -> Input {
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: "peer-a".into(),
            display_identity: Some("Peer A".into()),
            runtime_id: None,
        };
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header,
            convention: Some(convention),
            content: body.into(),
            payload: None,
            handling_mode: Some(HandlingMode::Steer),
            in_reply_to: None,
        })
    }

    #[test]
    fn live_peer_steer_is_durable_append_and_idle_normalization_is_durable() {
        let input = steer_peer_input(
            PeerConvention::Message,
            "please look at this while you work",
        );
        let projection = runtime_input_projection(&input);
        let live_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &input, false,
            )
            .expect("running steer admission");
        let idle_semantics =
            crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(&input, true)
                .expect("idle steer admission");

        // A running steer is a durable in-turn delivery: never request-only
        // context, always the one Comms notice row its follow-up would write.
        assert_eq!(
            live_semantics.live_boundary_delivery(),
            Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
        );
        assert!(projection_transient_context_text(&projection, live_semantics).is_none());
        let durable = projection_durable_boundary_appends(&projection);
        assert_eq!(
            durable,
            projection_conversation_appends(&projection, live_semantics),
            "the in-turn delivery writes exactly the rows its follow-up would write"
        );
        let [notice] = durable.as_slice() else {
            panic!("one Comms notice row: {durable:?}");
        };
        assert_eq!(notice.role, ConversationAppendRole::SystemNotice);
        let CoreRenderable::SystemNotice { blocks, .. } = &notice.content else {
            panic!("a system notice: {notice:?}");
        };
        assert!(matches!(
            blocks.as_slice(),
            [meerkat_core::types::SystemNoticeBlock::Comms {
                kind: meerkat_core::types::CommsNoticeKind::Message,
                direction: meerkat_core::types::SystemNoticeDirection::Incoming,
                content,
                ..
            }] if content.iter().any(|block| block.text_projection().contains("please look at this while you work"))
        ));
        let appends =
            meerkat_core::DurableTurnBoundaryAppends::try_new(input.id().clone(), durable, None)
                .expect("the peer notice can join a running turn");
        assert_eq!(appends.messages().len(), 1);
        assert_eq!(
            appends.peer_ingested_events().len(),
            1,
            "the in-turn write publishes exactly one peer_content_ingested"
        );

        // Idle normalization is unchanged: an ordinary queued turn that writes
        // the same row.
        assert!(projection_transient_context_text(&projection, idle_semantics).is_none());
        assert_eq!(
            projection_conversation_appends(&projection, idle_semantics).len(),
            1
        );
    }

    /// A peer message from a canonical peer names its delivery on the notice
    /// and on its ingestion event: the id its reply capability carries, so
    /// the id the model reads is the one `reply_to_peer` accepts. Other
    /// conventions and non-canonical senders name none.
    #[test]
    fn peer_message_notice_names_the_delivery_its_reply_capability_answers() {
        let sender = uuid::Uuid::from_u128(0xC1);
        let delivery = meerkat_core::InteractionId(uuid::Uuid::from_u128(0xD1));
        let peer_input = |convention: PeerConvention, peer_id: String| {
            let mut input = steer_peer_input(convention, "please look");
            if let Input::Peer(peer) = &mut input {
                peer.header.source = InputOrigin::Peer {
                    peer_id,
                    display_identity: Some("Peer A".into()),
                    runtime_id: None,
                };
                peer.header.correlation_id = Some(crate::CorrelationId::from_uuid(delivery.0));
            }
            input
        };
        let notice_delivery_id = |input: &Input| {
            let appends = projection_durable_boundary_appends(&runtime_input_projection(input));
            match appends.as_slice() {
                [append] => match &append.content {
                    CoreRenderable::SystemNotice { blocks, .. } => match blocks.as_slice() {
                        [meerkat_core::types::SystemNoticeBlock::Comms { delivery_id, .. }] => {
                            *delivery_id
                        }
                        other => panic!("one comms block: {other:?}"),
                    },
                    other => panic!("a system notice: {other:?}"),
                },
                other => panic!("one notice row: {other:?}"),
            }
        };

        let message = peer_input(PeerConvention::Message, sender.to_string());
        assert_eq!(notice_delivery_id(&message), Some(delivery));
        assert_eq!(
            peer_reply_capability(&message).map(|capability| capability.in_reply_to),
            Some(delivery),
            "the notice names exactly the delivery the capability answers"
        );
        let appends = meerkat_core::DurableTurnBoundaryAppends::try_new(
            message.id().clone(),
            projection_durable_boundary_appends(&runtime_input_projection(&message)),
            None,
        )
        .expect("the peer notice can join a running turn");
        assert!(matches!(
            appends.peer_ingested_events(),
            [meerkat_core::AgentEvent::PeerContentIngested { delivery_id: Some(id), .. }]
                if *id == delivery
        ));

        assert_eq!(
            notice_delivery_id(&peer_input(PeerConvention::Message, "peer-a".into())),
            None,
            "a sender that is not a canonical peer has no reply capability to name"
        );
        assert_eq!(
            notice_delivery_id(&peer_input(
                PeerConvention::Request {
                    request_id: "request-1".into(),
                    intent: "review".into(),
                },
                sender.to_string()
            )),
            None,
            "a request is answered with send_response, not reply_to_peer"
        );
    }

    /// A peer message that answers a delivery shows it: its notice block
    /// carries the sender's `in_reply_to`, and the model reads it as an
    /// `In reply to` line. A request shows none.
    #[test]
    fn peer_message_notice_shows_the_delivery_it_answers() {
        let answered = meerkat_core::InteractionId(uuid::Uuid::from_u128(0xA1));
        let notice_block = |convention: PeerConvention| {
            let mut input = steer_peer_input(convention, "on it");
            if let Input::Peer(peer) = &mut input {
                peer.header.source = InputOrigin::Peer {
                    peer_id: uuid::Uuid::from_u128(0xC1).to_string(),
                    display_identity: Some("Peer A".into()),
                    runtime_id: None,
                };
                peer.in_reply_to = Some(answered);
            }
            let appends = projection_durable_boundary_appends(&runtime_input_projection(&input));
            match appends.as_slice() {
                [append] => match &append.content {
                    CoreRenderable::SystemNotice { blocks, .. } => match blocks.as_slice() {
                        [block] => block.clone(),
                        other => panic!("one comms block: {other:?}"),
                    },
                    other => panic!("a system notice: {other:?}"),
                },
                other => panic!("one notice row: {other:?}"),
            }
        };

        let message = notice_block(PeerConvention::Message);
        assert!(matches!(
            &message,
            meerkat_core::types::SystemNoticeBlock::Comms {
                in_reply_to: Some(id),
                ..
            } if *id == answered
        ));
        let line = format!("In reply to: {answered}");
        assert!(
            message.model_projection_text().contains(&line),
            "{}",
            message.model_projection_text()
        );

        let request = notice_block(PeerConvention::Request {
            request_id: "request-1".into(),
            intent: "review".into(),
        });
        assert!(matches!(
            &request,
            meerkat_core::types::SystemNoticeBlock::Comms {
                in_reply_to: None,
                ..
            }
        ));
        assert!(!request.model_projection_text().contains("In reply to"));
    }

    #[test]
    fn directed_peer_steer_takes_the_follow_up_turn() {
        let mut input = steer_peer_input(PeerConvention::Message, "directed work");
        if let Input::Peer(peer) = &mut input {
            peer.directed_interaction_id = Some(meerkat_core::interaction::InteractionId(
                uuid::Uuid::new_v4(),
            ));
        }
        assert_eq!(
            admission_turn_append_shape(&input),
            crate::meerkat_machine::dsl::AdmissionTurnAppendShape::FollowUpOnly,
            "a directed input owns a terminal its own turn must start"
        );
    }

    fn durable_steer_semantics() -> crate::ingress_types::RuntimeInputSemantics {
        crate::ingress_types::RuntimeInputSemantics {
            live_boundary_delivery: Some(
                crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend,
            ),
            ..live_steer_semantics()
        }
    }

    fn typed_notice_steer_prompt(text: &str) -> Input {
        Input::Prompt(PromptInput {
            header: make_header(),
            content: ContentInput::Text(text.to_string()),
            typed_turn_appends: vec![typed_runtime_notice_append("job finished")],
            injected_context: vec![ContentInput::Text("ambient".to_string())],
            turn_metadata: None,
        })
    }

    #[test]
    fn durable_class_never_projects_request_only_context() {
        let input = typed_notice_steer_prompt("");
        let projection = runtime_input_projection(&input);
        assert!(
            projection_to_transient_turn_context(&projection, durable_steer_semantics()).is_none()
        );
        let follow_up_only = crate::ingress_types::RuntimeInputSemantics {
            live_boundary_delivery: Some(
                crate::ingress_types::LiveBoundaryDeliveryClass::FollowUpOnly,
            ),
            ..live_steer_semantics()
        };
        assert!(projection_to_transient_turn_context(&projection, follow_up_only).is_none());
    }

    #[test]
    fn durable_boundary_appends_equal_the_follow_up_transcript_appends() {
        for text in ["", "please also look at this"] {
            let input = typed_notice_steer_prompt(text);
            let projection = runtime_input_projection(&input);
            let durable = projection_durable_boundary_appends(&projection);
            assert_eq!(
                durable,
                projection_conversation_appends(&projection, durable_steer_semantics()),
                "the in-turn delivery writes exactly the rows its follow-up would write"
            );
            let roles = durable.iter().map(|append| append.role).collect::<Vec<_>>();
            let mut expected = vec![ConversationAppendRole::InjectedContext];
            if !text.is_empty() {
                expected.push(ConversationAppendRole::User);
            }
            expected.push(ConversationAppendRole::SystemNotice);
            assert_eq!(roles, expected, "no append is dropped for text {text:?}");
        }
    }

    #[test]
    fn text_plus_typed_steer_prompt_is_durable_and_keeps_every_append() {
        let mut header = make_header();
        header.source = InputOrigin::Operator;
        let input = Input::Prompt(PromptInput {
            header,
            content: ContentInput::Text("look at the result".to_string()),
            typed_turn_appends: vec![typed_runtime_notice_append("job finished")],
            injected_context: Vec::new(),
            turn_metadata: Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    handling_mode: Some(HandlingMode::Steer),
                    ..Default::default()
                },
            ),
        });
        let semantics = crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
            &input, false,
        )
        .expect("running steer admission");
        assert_eq!(
            semantics.live_boundary_delivery(),
            Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
        );
        let projection = runtime_input_projection(&input);
        assert!(projection_to_transient_turn_context(&projection, semantics).is_none());
        assert_eq!(
            projection_conversation_appends(&projection, semantics).len(),
            2
        );
    }

    /// A detached job's completion record joins a running owner's turn: the
    /// persisted notice is not a refresh projection and the completion's
    /// turn metadata is trivial, so admission plans a durable in-turn append.
    #[test]
    fn detached_job_completion_joins_a_running_turn() {
        use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
        let notice = meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "fork_off",
            "job-7",
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            r#"{"text":"done"}"#.to_string(),
        );
        let input = Input::Prompt(PromptInput::detached_job_completed(
            "fork_off:job-7",
            notice,
        ));
        assert_eq!(
            admission_turn_append_shape(&input),
            AdmissionTurnAppendShape::InTurnEligible
        );
        let semantics = crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
            &input, false,
        )
        .expect("running steer admission");
        assert_eq!(
            semantics.live_boundary_delivery(),
            Some(crate::ingress_types::LiveBoundaryDeliveryClass::DurableAppend)
        );
    }

    #[test]
    fn admission_turn_append_shape_reads_only_typed_roles() {
        use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
        assert_eq!(
            admission_turn_append_shape(&typed_notice_steer_prompt("")),
            AdmissionTurnAppendShape::InTurnEligible
        );
        let mut system = typed_notice_steer_prompt("");
        if let Input::Prompt(prompt) = &mut system {
            prompt.typed_turn_appends[0].role = ConversationAppendRole::System;
        }
        assert_eq!(
            admission_turn_append_shape(&system),
            AdmissionTurnAppendShape::FollowUpOnly
        );
        let plain = Input::Prompt(PromptInput::new("plain", None));
        assert_eq!(
            admission_turn_append_shape(&plain),
            AdmissionTurnAppendShape::InTurnEligible,
            "a text-only prompt writes one User row a running turn accepts"
        );
        let routed = Input::Prompt(PromptInput::new(
            "routed",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    model: Some(meerkat_core::lifecycle::run_primitive::ModelId::new(
                        "claude-sonnet-4-5",
                    )),
                    ..Default::default()
                },
            ),
        ));
        assert_eq!(
            admission_turn_append_shape(&routed),
            AdmissionTurnAppendShape::FollowUpOnly,
            "model routing applies only to a fresh turn"
        );
    }

    #[test]
    fn admission_turn_append_shape_covers_every_content_kind() {
        use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
        for convention in [
            PeerConvention::Message,
            PeerConvention::Request {
                request_id: "req-1".into(),
                intent: "checksum_token".into(),
            },
            PeerConvention::Lifecycle {
                kind: meerkat_core::comms::PeerLifecycleKind::PeerAdded,
            },
        ] {
            assert_eq!(
                admission_turn_append_shape(&steer_peer_input(convention.clone(), "body")),
                AdmissionTurnAppendShape::InTurnEligible,
                "{convention:?}"
            );
        }
        let mut prompted = steer_peer_input(PeerConvention::Message, "body");
        if let Input::Peer(peer) = &mut prompted {
            peer.system_prompts = vec!["be terse".into()];
        }
        assert_eq!(
            admission_turn_append_shape(&prompted),
            AdmissionTurnAppendShape::FollowUpOnly,
            "System prompts apply only to a fresh turn"
        );
        for convention in [
            PeerConvention::ResponseProgress {
                request_id: "req-1".into(),
                phase: ResponseProgressPhase::Accepted,
            },
            PeerConvention::ResponseTerminal {
                request_id: "req-1".into(),
                status: ResponseTerminalStatus::Completed,
            },
        ] {
            assert_eq!(
                admission_turn_append_shape(&steer_peer_input(convention.clone(), "body")),
                AdmissionTurnAppendShape::Untyped,
                "{convention:?}"
            );
        }
    }

    fn typed_notice_steer_prompt_with(
        kind: meerkat_core::types::SystemNoticeKind,
        blocks: Vec<meerkat_core::types::SystemNoticeBlock>,
    ) -> Input {
        let mut input = typed_notice_steer_prompt("");
        if let Input::Prompt(prompt) = &mut input {
            prompt.typed_turn_appends[0].content = CoreRenderable::SystemNotice {
                kind,
                body: Some("notice".to_string()),
                blocks,
            };
        }
        input
    }

    fn mcp_block(settled: bool) -> meerkat_core::types::SystemNoticeBlock {
        meerkat_core::types::SystemNoticeBlock::Mcp {
            server_id: Some("server".to_string()),
            operation: None,
            phase: None,
            lifecycle_bit: meerkat_core::event::ToolConfigLifecycleBit::Settled(settled),
            detail: None,
            confinement_refusal: None,
            pending_sources: Vec::new(),
        }
    }

    #[test]
    fn admission_turn_append_shape_routes_refresh_projection_notices_to_the_follow_up() {
        use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
        use meerkat_core::types::SystemNoticeKind;
        // The next boundary's synthetic-notice refresh replaces every notice
        // of these kinds, so an in-turn write would not survive the run.
        for input in [
            typed_notice_steer_prompt_with(SystemNoticeKind::BackgroundJob, Vec::new()),
            typed_notice_steer_prompt_with(SystemNoticeKind::AuthReauthRequired, Vec::new()),
            typed_notice_steer_prompt_with(SystemNoticeKind::McpPending, vec![mcp_block(false)]),
        ] {
            assert_eq!(
                admission_turn_append_shape(&input),
                AdmissionTurnAppendShape::FollowUpOnly,
                "{input:?}"
            );
            let semantics =
                crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                    &steer(input),
                    false,
                )
                .expect("running steer admission");
            assert_eq!(
                semantics.live_boundary_delivery(),
                Some(crate::ingress_types::LiveBoundaryDeliveryClass::FollowUpOnly)
            );
        }
        // A persisted pending-MCP notice is durable history, not a refresh
        // projection: the typed predicate, not the kind, decides.
        assert_eq!(
            admission_turn_append_shape(&typed_notice_steer_prompt_with(
                SystemNoticeKind::McpPending,
                vec![mcp_block(true)],
            )),
            AdmissionTurnAppendShape::InTurnEligible
        );
    }

    fn steer(mut input: Input) -> Input {
        if let Input::Prompt(prompt) = &mut input {
            prompt
                .turn_metadata
                .get_or_insert_with(Default::default)
                .handling_mode = Some(HandlingMode::Steer);
        }
        input
    }

    #[test]
    fn admission_turn_append_shape_routes_turn_start_metadata_to_the_follow_up() {
        use crate::meerkat_machine::dsl::AdmissionTurnAppendShape;
        use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata;
        let with_metadata = |metadata: RuntimeTurnMetadata| {
            let mut input = typed_notice_steer_prompt("");
            if let Input::Prompt(prompt) = &mut input {
                prompt.turn_metadata = Some(metadata);
            }
            input
        };
        // Routing facts and the transcript identity are honoured in-turn.
        assert_eq!(
            admission_turn_append_shape(&with_metadata(RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Steer),
                execution_kind: Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn),
                ..Default::default()
            })),
            AdmissionTurnAppendShape::InTurnEligible
        );
        // Turn-start directives only a fresh turn applies.
        for metadata in [
            RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Steer),
                system_prompts: vec!["be brief".to_string()],
                ..Default::default()
            },
            RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Steer),
                skill_references: Some(vec![meerkat_core::skills::SkillKey::builtin(
                    meerkat_core::skills::SkillName::parse("email-extractor").expect("skill name"),
                )]),
                ..Default::default()
            },
            RuntimeTurnMetadata {
                handling_mode: Some(HandlingMode::Steer),
                model: Some(meerkat_core::lifecycle::run_primitive::ModelId::new(
                    "claude-sonnet-4-5",
                )),
                ..Default::default()
            },
        ] {
            let input = with_metadata(metadata);
            assert_eq!(
                admission_turn_append_shape(&input),
                AdmissionTurnAppendShape::FollowUpOnly,
                "{input:?}"
            );
            let semantics =
                crate::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                    &input, false,
                )
                .expect("running steer admission");
            assert_eq!(
                semantics.live_boundary_delivery(),
                Some(crate::ingress_types::LiveBoundaryDeliveryClass::FollowUpOnly)
            );
        }
    }

    #[test]
    fn live_steer_refuses_empty_context_but_preserves_whitespace_exactly() {
        let whitespace_projection = crate::ingress_types::RuntimeInputProjection {
            injected_context_appends: Vec::new(),
            append: Some(ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::User,
                content: CoreRenderable::Text { text: "  ".into() },
                identity: None,
            }),
            additional_appends: Vec::new(),
        };
        assert_eq!(
            projection_transient_context_text(&whitespace_projection, live_steer_semantics())
                .as_deref(),
            Some("  ")
        );

        let append_projection = crate::ingress_types::RuntimeInputProjection {
            injected_context_appends: Vec::new(),
            append: Some(ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::SystemNotice,
                content: CoreRenderable::Text {
                    text: String::new(),
                },
                identity: None,
            }),
            additional_appends: Vec::new(),
        };
        assert!(
            projection_transient_context_text(&append_projection, live_steer_semantics()).is_none()
        );
    }

    #[test]
    fn peer_response_terminal_with_blocks_projects_single_durable_notice() {
        let route_id = "018f6f79-7a82-7c4e-a552-a3b86f9630f2";
        let request_id = "018f6f79-7a82-7c4e-a552-a3b86f9630f1";
        let mut header = make_header();
        header.source = InputOrigin::Peer {
            peer_id: route_id.into(),
            display_identity: Some("display-agent".into()),
            runtime_id: None,
        };
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header,
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: request_id.into(),
                status: ResponseTerminalStatus::Completed,
            }),
            content: ContentInput::Blocks(vec![meerkat_core::types::ContentBlock::Image {
                media_type: "image/jpeg".into(),
                data: "abc".into(),
            }]),
            payload: Some(serde_json::json!({"answer":"ok"})),
            handling_mode: None,
            in_reply_to: None,
        });

        let projection = runtime_input_projection_for_machine_batch(&input);
        let append = projection.append.expect("conversation append");
        let CoreRenderable::SystemNotice { blocks, .. } = append.content else {
            panic!("expected typed append");
        };
        let Some(meerkat_core::types::SystemNoticeBlock::Comms { content, peer, .. }) =
            blocks.first()
        else {
            panic!("expected comms block");
        };
        assert_eq!(
            peer.as_ref().and_then(|peer| peer.display_name.as_deref()),
            Some("display-agent")
        );
        assert!(matches!(
            content.first(),
            Some(meerkat_core::types::ContentBlock::Image { media_type, .. })
                if media_type == "image/jpeg"
        ));
    }

    #[test]
    fn peer_input_request_serde() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Request {
                request_id: "req-1".into(),
                intent: "mob.peer_added".into(),
            }),
            content: "Agent joined".into(),
            payload: Some(serde_json::json!({"name": "agent-1"})),
            handling_mode: None,
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        let parsed: Input = serde_json::from_value(json).unwrap();
        if let Input::Peer(p) = parsed {
            assert!(matches!(p.convention, Some(PeerConvention::Request { .. })));
        } else {
            panic!("Expected PeerInput");
        }
    }

    #[test]
    fn peer_input_response_terminal_serde() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::ResponseTerminal {
                request_id: "req-1".into(),
                status: ResponseTerminalStatus::Completed,
            }),
            content: "Done".into(),
            payload: Some(serde_json::json!({"ok": true})),
            handling_mode: None,
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::Peer(_)));
    }

    #[test]
    fn peer_input_response_progress_serde() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::ResponseProgress {
                request_id: "req-1".into(),
                phase: ResponseProgressPhase::InProgress,
            }),
            content: "Working...".into(),
            payload: Some(serde_json::json!({"progress": "working"})),
            handling_mode: None,
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::Peer(_)));
    }

    #[test]
    fn flow_step_input_serde() {
        let input = Input::FlowStep(FlowStepInput {
            header: make_header(),
            step_id: "step-1".into(),
            content: ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "analyze the data".into(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: "abc123".into(),
                    },
                },
            ]),
            directed_interaction_id: None,
            turn_metadata: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "flow_step");
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::FlowStep(_)));
    }

    #[test]
    fn flow_step_uses_the_canonical_runtime_run_started_projection() {
        let flow_step = FlowStepInput {
            header: make_header(),
            step_id: "step-1".into(),
            content: ContentInput::Text("go\n\"quoted\" \\ path".into()),
            directed_interaction_id: None,
            turn_metadata: None,
        };
        let input = Input::FlowStep(flow_step);
        let projected = runtime_input_projection(&input)
            .append
            .expect("flow step projects a run append")
            .content
            .render_text();

        assert_eq!(projected, "Flow step step-1\ngo\n\"quoted\" \\ path");
        assert_eq!(
            runtime_input_run_started_content(&input)
                .expect("flow step starts a model-visible run"),
            ContentInput::Text(projected),
        );
    }

    #[test]
    fn multimodal_flow_step_uses_the_canonical_runtime_run_started_projection() {
        let flow_step = FlowStepInput {
            header: make_header(),
            step_id: "vision-step".into(),
            content: ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "inspect this\nimage".into(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: "abc123".into(),
                    },
                },
            ]),
            directed_interaction_id: None,
            turn_metadata: None,
        };
        let ContentInput::Blocks(original) = flow_step.content.clone() else {
            unreachable!();
        };
        let input = Input::FlowStep(flow_step);
        let Some(ContentInput::Blocks(projected)) = runtime_input_run_started_content(&input)
        else {
            panic!("the flow step must retain its media");
        };
        assert_eq!(
            projected.first(),
            Some(&meerkat_core::types::ContentBlock::Text {
                text: "Flow step vision-step".into(),
            })
        );
        assert_eq!(&projected[1..], original.as_slice());
    }

    #[test]
    fn directed_flow_step_keeps_the_persisted_run_started_projection() {
        let input = crate::mob_adapter::create_tracked_flow_step_input(
            "vision-step",
            ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "inspect this".into(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "abc123".into(),
                },
            ]),
            "flow",
            None,
            "00000000-0000-4000-8000-000000000123",
        )
        .expect("canonical tracked input");
        assert_eq!(
            directed_input_run_started_content(&input).expect("directed projection"),
            ContentInput::Text("Flow step vision-step\ninspect this\n[image: image/png]".into())
        );
    }

    #[test]
    fn directed_peer_run_started_content_preserves_context_and_multimodal_projection() {
        let stable = uuid::Uuid::from_u128(0x00000000000040008000000000000123);
        let interaction_id = meerkat_core::interaction::InteractionId(stable);
        let input = Input::Peer(PeerInput {
            directed_interaction_id: Some(interaction_id),
            objective_id: Some(meerkat_core::interaction::ObjectiveId::new()),
            system_prompts: Vec::new(),
            injected_context: vec![ContentInput::Text("ambient context".to_string())],
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::from_uuid(stable),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: uuid::Uuid::from_u128(7).to_string(),
                    display_identity: Some("supervisor".to_string()),
                    runtime_id: Some(LogicalRuntimeId::new("rt:session:placed")),
                },
                durability: InputDurability::Durable,
                visibility: InputVisibility::default(),
                idempotency_key: Some(IdempotencyKey::new(stable.to_string())),
                supersession_key: None,
                correlation_id: Some(CorrelationId::from_uuid(stable)),
                requester: None,
            },
            convention: Some(PeerConvention::Message),
            content: ContentInput::Blocks(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "inspect this image".to_string(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: "abc123".to_string(),
                    },
                },
            ]),
            payload: None,
            handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
            in_reply_to: None,
        });

        let projection = runtime_input_projection(&input);
        let appends = projection
            .injected_context_appends
            .into_iter()
            .chain(projection.append)
            .chain(projection.additional_appends)
            .collect::<Vec<_>>();
        let expected = meerkat_core::lifecycle::run_primitive::model_projection_content_input_from_conversation_appends(
            &appends,
        );
        let actual = directed_input_run_started_content(&input)
            .expect("valid directed peer owns a turn-start projection");

        assert_eq!(actual, expected);
        assert!(actual.text_content().contains("ambient context"));
        assert!(actual.text_content().contains("inspect this image"));
        assert!(
            matches!(actual, ContentInput::Blocks(ref blocks) if blocks.iter().any(|block| matches!(block, meerkat_core::types::ContentBlock::Image { .. })))
        );
    }

    #[test]
    fn run_started_digest_is_invariant_to_inline_or_blob_image_representation() {
        let media_type = "image/png";
        let inline_data = "abc123";
        let inline = ContentInput::Blocks(vec![
            meerkat_core::types::ContentBlock::Text {
                text: "ambient context".to_string(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: media_type.to_string(),
                data: meerkat_core::types::ImageData::Inline {
                    data: inline_data.to_string(),
                },
            },
        ]);
        let blob_backed = ContentInput::Blocks(vec![
            meerkat_core::types::ContentBlock::Text {
                text: "ambient context".to_string(),
            },
            meerkat_core::types::ContentBlock::Image {
                media_type: media_type.to_string(),
                data: meerkat_core::types::ImageData::Blob {
                    blob_id: meerkat_core::blob::content_blob_id(media_type, inline_data),
                },
            },
        ]);

        assert_eq!(
            run_started_content_digest(&inline).expect("inline digest"),
            run_started_content_digest(&blob_backed).expect("blob-backed digest"),
        );
    }

    #[test]
    fn external_event_input_serde() {
        let input = Input::ExternalEvent(ExternalEventInput {
            objective_id: None,
            header: make_header(),
            event_type: "webhook.received".into(),
            payload: serde_json::json!({"url": "https://example.com"}),
            blocks: Some(vec![
                meerkat_core::types::ContentBlock::Text {
                    text: "look".into(),
                },
                meerkat_core::types::ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: meerkat_core::types::ImageData::Inline {
                        data: "abc123".into(),
                    },
                },
            ]),
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "external_event");
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::ExternalEvent(_)));
    }

    #[test]
    fn legacy_external_event_payload_blocks_are_rejected() {
        // The retired shape smuggled multimodal blocks inside the payload
        // JSON. It must fail closed with a typed error — never migrate.
        let event = ExternalEventInput {
            objective_id: None,
            header: make_header(),
            event_type: "webhook.received".into(),
            payload: serde_json::json!({
                "body": "see image",
                "blocks": [
                    { "type": "text", "text": "caption text" },
                    { "type": "image", "media_type": "image/png", "source": "inline", "data": "abc123" }
                ]
            }),
            blocks: None,
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        };

        let err = reject_legacy_payload_blocks(&event)
            .expect_err("payload-level blocks must fail closed");
        assert!(matches!(err, BlobStoreError::Internal(_)));
        // Payload is untouched: rejection never strips or rewrites it.
        assert!(event.payload.get("blocks").is_some());
        assert!(event.blocks.is_none());
    }

    #[test]
    fn external_event_payload_without_blocks_key_passes_rejection_gate() {
        let event = ExternalEventInput {
            objective_id: None,
            header: make_header(),
            event_type: "webhook.received".into(),
            payload: serde_json::json!({ "body": "plain payload" }),
            blocks: Some(vec![meerkat_core::types::ContentBlock::Text {
                text: "typed owner content".into(),
            }]),
            handling_mode: HandlingMode::Queue,
            render_metadata: None,
        };

        reject_legacy_payload_blocks(&event)
            .expect("payload without a legacy blocks key must pass");
    }

    #[test]
    fn continuation_input_serde() {
        let input = Input::Continuation(ContinuationInput::detached_background_op_completed());
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "continuation");
        let parsed: Input = serde_json::from_value(json).unwrap();
        match parsed {
            Input::Continuation(continuation) => {
                assert_eq!(continuation.handling_mode, HandlingMode::Steer);
                assert_eq!(continuation.reason, "detached_background_op_completed");
            }
            other => panic!("Expected Continuation, got {other:?}"),
        }
    }

    #[test]
    fn continuation_input_rejects_legacy_system_generated_tag() {
        // The pre-rename `system_generated` tag is a retired persisted shape:
        // it must fail closed instead of being folded into `continuation`.
        let input = Input::Continuation(ContinuationInput::detached_background_op_completed());
        let mut json = serde_json::to_value(&input).unwrap();
        json["input_type"] = serde_json::Value::String("system_generated".into());
        serde_json::from_value::<Input>(json)
            .expect_err("legacy system_generated input_type tag must be rejected");
    }

    /// The kind of a stored continuation as the previous release declares
    /// it: two values and no fallback, so any other string fails the parse.
    #[derive(Debug, Default, PartialEq, Eq, Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum ReleasedContinuationKind {
        #[default]
        Ordinary,
        WorkgraphAttention,
    }

    /// Every member of a stored continuation the previous release declares,
    /// with its kind (two values there). That release ignores a member it
    /// does not declare; this stand-in REFUSES one, so the row below fails
    /// if the stored form ever holds a member that release does not know.
    /// The header, the tool overlay and the append are taken as they come:
    /// their types are unchanged since that release.
    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ReleasedContinuation {
        input_type: String,
        header: serde_json::Value,
        reason: String,
        #[serde(default)]
        continuation_kind: ReleasedContinuationKind,
        #[serde(default)]
        handling_mode: HandlingMode,
        #[serde(default)]
        request_id: Option<String>,
        #[serde(default)]
        turn_tool_overlay: Option<serde_json::Value>,
        #[serde(default)]
        turn_append: Option<ConversationAppend>,
    }

    fn job_end_record(job_id: &str) -> meerkat_core::types::SystemNoticeMessage {
        meerkat_core::types::SystemNoticeMessage::persisted_background_job(
            "shell",
            job_id,
            meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            format!("exit code 0 of {job_id}"),
        )
    }

    fn record_append(record: meerkat_core::types::SystemNoticeMessage) -> ConversationAppend {
        ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::SystemNotice {
                kind: record.kind,
                body: record.body,
                blocks: record.blocks,
            },
            identity: None,
        }
    }

    /// The runtime stores every admitted input until its turn ends, so the
    /// stored form of a job-end continuation is read by whichever release
    /// opens the state next. It is an ordinary continuation in the previous
    /// release's own shape: that release's kind, its queue lane, the
    /// ephemeral class its recovery discards, the jobs' records in the one
    /// turn append, and no member that release does not declare, for one
    /// ended job and for several.
    #[test]
    fn a_stored_job_end_continuation_holds_only_what_the_previous_release_declares() {
        for further in [Vec::new(), vec![job_end_record("job-2")]] {
            let jobs = 1 + further.len();
            let input = Input::Continuation(ContinuationInput::starter_job_ended(
                job_end_record("job-1"),
                further,
            ));
            let stored = serde_json::to_vec(&input).unwrap();
            let released: ReleasedContinuation = serde_json::from_slice(&stored).expect(
                "the previous release's members are all the stored job-end continuation holds",
            );
            assert_eq!(released.input_type, "continuation");
            assert_eq!(
                released.continuation_kind,
                ReleasedContinuationKind::Ordinary
            );
            assert_eq!(released.reason, "starter_job_ended");
            assert_eq!(released.handling_mode, HandlingMode::Queue);
            assert_eq!(released.request_id, None);
            assert_eq!(released.turn_tool_overlay, None);
            // The class the previous release's recovery discards: it keeps a
            // durable and a derived input and replays their admission stamps.
            assert_eq!(released.header["durability"], "ephemeral");
            let Some(ConversationAppend {
                content: CoreRenderable::SystemNotice { blocks, .. },
                ..
            }) = released.turn_append
            else {
                panic!("the jobs' records are carried in the turn append");
            };
            assert_eq!(blocks.len(), jobs, "one persisted block per ended job");
        }
    }

    /// The job-end continuation has no kind of its own: it is told from the
    /// others by its typed turn append alone, in memory and read back from
    /// its stored form.
    #[test]
    fn a_job_end_continuation_is_told_by_its_typed_turn_append() {
        let job_end = ContinuationInput::starter_job_ended(job_end_record("job-1"), Vec::new());
        assert_eq!(job_end.continuation_kind, ContinuationKind::Ordinary);
        assert!(job_end.is_starter_job_end());
        let input = Input::Continuation(job_end.clone());
        assert!(input.is_starter_job_end());
        let stored = serde_json::to_value(&input).unwrap();
        assert_eq!(stored["continuation_kind"], "ordinary");
        let read = serde_json::from_value::<Input>(stored).unwrap();
        assert!(
            read.is_starter_job_end(),
            "read back from its stored form it is still the job-end continuation"
        );

        // The ordinary wake carries no append.
        let wake = ContinuationInput::detached_background_op_completed();
        assert!(!wake.is_starter_job_end());

        // Another kind with the same append is that kind.
        let mut attention = job_end.clone();
        attention.continuation_kind = ContinuationKind::WorkgraphAttention;
        assert!(!attention.is_starter_job_end());

        // An append that is not made of persisted job blocks is not a job's
        // durable record: a notice of another kind, a job block that is not
        // persisted, a job block beside a block of another type.
        let with_append = |content: CoreRenderable| {
            let mut continuation = job_end.clone();
            continuation.turn_append = Some(ConversationAppend {
                runtime_source: None,
                role: ConversationAppendRole::SystemNotice,
                content,
                identity: None,
            });
            continuation
        };
        let persisted_block = |persisted: bool| SystemNoticeBlock::BackgroundJob {
            job_id: "job-1".to_string(),
            display_name: Some("shell".to_string()),
            status: meerkat_core::event::BackgroundJobTerminalStatus::Completed,
            detail: Some("exit code 0".to_string()),
            persisted,
        };
        assert!(
            !with_append(CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::Generic,
                body: None,
                blocks: vec![persisted_block(true)],
            })
            .is_starter_job_end()
        );
        assert!(
            !with_append(CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::BackgroundJob,
                body: None,
                blocks: vec![persisted_block(false)],
            })
            .is_starter_job_end()
        );
        assert!(
            !with_append(CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::BackgroundJob,
                body: None,
                blocks: vec![
                    persisted_block(true),
                    SystemNoticeBlock::RuntimeNotice {
                        category: "other".to_string(),
                        detail: None,
                        payload: None,
                        content: Vec::new(),
                    },
                ],
            })
            .is_starter_job_end()
        );
        assert!(
            !with_append(CoreRenderable::SystemNotice {
                kind: SystemNoticeKind::BackgroundJob,
                body: None,
                blocks: Vec::new(),
            })
            .is_starter_job_end()
        );
    }

    /// A continuation of several ended jobs carries one persisted block per
    /// job in its one turn append, and the turn it is applied in gets one
    /// record per job: each equal to the record its producer built for that
    /// job, the first as the projection's own append and the rest after it,
    /// in order. One ended job's append is its record as it stands.
    #[test]
    fn a_job_end_continuation_gives_each_ended_job_its_own_record() {
        let one = Input::Continuation(ContinuationInput::starter_job_ended(
            job_end_record("job-1"),
            Vec::new(),
        ));
        let projection = runtime_input_projection_for_machine_batch(&one);
        assert_eq!(
            projection.append,
            Some(record_append(job_end_record("job-1")))
        );
        assert!(projection.additional_appends.is_empty());

        let three = Input::Continuation(ContinuationInput::starter_job_ended(
            job_end_record("job-1"),
            vec![job_end_record("job-2"), job_end_record("job-3")],
        ));
        let projection = runtime_input_projection_for_machine_batch(&three);
        assert_eq!(
            projection.append,
            Some(record_append(job_end_record("job-1")))
        );
        assert_eq!(
            projection.additional_appends,
            vec![
                record_append(job_end_record("job-2")),
                record_append(job_end_record("job-3")),
            ]
        );
    }

    #[test]
    fn operation_input_serde() {
        let input = Input::Operation(OperationInput {
            header: InputHeader {
                durability: InputDurability::Derived,
                ..make_header()
            },
            operation_id: OperationId::new(),
            event: OpEvent::Cancelled {
                id: OperationId::new(),
            },
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["input_type"], "operation");
        let parsed: Input = serde_json::from_value(json).unwrap();
        assert!(matches!(parsed, Input::Operation(_)));
    }

    #[test]
    fn operation_input_rejects_legacy_projected_tag() {
        // The pre-rename `projected` tag is a retired persisted shape: it
        // must fail closed instead of being folded into `operation`.
        let input = Input::Operation(OperationInput {
            header: InputHeader {
                durability: InputDurability::Derived,
                ..make_header()
            },
            operation_id: OperationId::new(),
            event: OpEvent::Cancelled {
                id: OperationId::new(),
            },
        });
        let mut json = serde_json::to_value(&input).unwrap();
        json["input_type"] = serde_json::Value::String("projected".into());
        serde_json::from_value::<Input>(json)
            .expect_err("legacy projected input_type tag must be rejected");
    }

    #[test]
    fn legacy_dual_carrier_input_shapes_are_rejected() {
        // The retired persisted shape stored the content fact twice: a textual
        // carrier (`text` / `body` / `instructions`) plus optional `blocks`.
        // The single typed `content` owner replaced both; old shapes must fail
        // closed instead of being coerced.
        let header = serde_json::to_value(make_header()).unwrap();

        let legacy_prompt = serde_json::json!({
            "input_type": "prompt",
            "header": header.clone(),
            "text": "hello",
            "blocks": null
        });
        serde_json::from_value::<Input>(legacy_prompt)
            .expect_err("legacy prompt text+blocks shape must be rejected");

        let legacy_peer = serde_json::json!({
            "input_type": "peer",
            "header": header.clone(),
            "convention": { "convention_type": "message" },
            "body": "hi there"
        });
        serde_json::from_value::<Input>(legacy_peer)
            .expect_err("legacy peer body+blocks shape must be rejected");

        let legacy_flow_step = serde_json::json!({
            "input_type": "flow_step",
            "header": header,
            "step_id": "step-1",
            "instructions": "analyze the data"
        });
        serde_json::from_value::<Input>(legacy_flow_step)
            .expect_err("legacy flow-step instructions+blocks shape must be rejected");
    }

    #[test]
    fn input_kind_id() {
        let prompt = Input::Prompt(PromptInput {
            injected_context: Vec::new(),
            header: make_header(),
            content: "hi".into(),
            typed_turn_appends: Vec::new(),
            turn_metadata: None,
        });
        assert_eq!(prompt.kind(), InputKind::Prompt);

        let peer_msg = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Message),
            content: "hi".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        assert_eq!(peer_msg.kind(), InputKind::PeerMessage);

        let peer_req = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Request {
                request_id: "r".into(),
                intent: "i".into(),
            }),
            content: "hi".into(),
            payload: Some(serde_json::json!({"subject": "x"})),
            handling_mode: None,
            in_reply_to: None,
        });
        assert_eq!(peer_req.kind(), InputKind::PeerRequest);

        let continuation = Input::Continuation(ContinuationInput {
            header: make_header(),
            reason: "continue".into(),
            continuation_kind: ContinuationKind::Ordinary,
            handling_mode: HandlingMode::Steer,
            request_id: None,
            turn_tool_overlay: None,
            turn_append: None,
        });
        assert_eq!(continuation.kind(), InputKind::Continuation);

        let operation = Input::Operation(OperationInput {
            header: make_header(),
            operation_id: OperationId::new(),
            event: OpEvent::Cancelled {
                id: OperationId::new(),
            },
        });
        assert_eq!(operation.kind(), InputKind::Operation);
    }

    #[test]
    fn input_source_variants() {
        let sources = vec![
            InputOrigin::Operator,
            InputOrigin::Peer {
                peer_id: "p1".into(),
                display_identity: None,
                runtime_id: None,
            },
            InputOrigin::Flow {
                flow_id: "f1".into(),
                step_index: 0,
            },
            InputOrigin::System,
            InputOrigin::External {
                source_name: "webhook".into(),
            },
        ];
        for source in sources {
            let json = serde_json::to_value(&source).unwrap();
            let parsed: InputOrigin = serde_json::from_value(json).unwrap();
            assert_eq!(source, parsed);
        }
    }

    #[test]
    fn input_durability_serde() {
        for d in [
            InputDurability::Durable,
            InputDurability::Ephemeral,
            InputDurability::Derived,
        ] {
            let json = serde_json::to_value(d).unwrap();
            let parsed: InputDurability = serde_json::from_value(json).unwrap();
            assert_eq!(d, parsed);
        }
    }

    #[test]
    fn peer_input_without_handling_mode_deserializes_as_none() {
        // Serialized PeerInput without the optional handling_mode field.
        let json = serde_json::json!({
            "input_type": "peer",
            "header": serde_json::to_value(make_header()).unwrap(),
            "convention": { "convention_type": "message" },
            "content": "hello"
        });
        let parsed: Input = serde_json::from_value(json).unwrap();
        match parsed {
            Input::Peer(p) => assert!(p.handling_mode.is_none()),
            other => panic!("Expected Peer, got {other:?}"),
        }
    }

    #[test]
    fn peer_input_with_queue_handling_mode_roundtrips() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Message),
            content: "hi".into(),
            payload: None,
            handling_mode: Some(HandlingMode::Queue),
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["handling_mode"], "queue");
        let parsed: Input = serde_json::from_value(json).unwrap();
        match parsed {
            Input::Peer(p) => assert_eq!(p.handling_mode, Some(HandlingMode::Queue)),
            other => panic!("Expected Peer, got {other:?}"),
        }
    }

    #[test]
    fn peer_response_terminal_input_owns_wire_status_mapping() {
        let peer_id = meerkat_core::comms::PeerId::from_uuid(
            uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000161").unwrap(),
        );
        let display_name = meerkat_core::comms::PeerName::new("analyst").unwrap();
        let request_id = meerkat_core::PeerCorrelationId::from_uuid(
            uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000162").unwrap(),
        );
        let input = peer_response_terminal_input(
            peer_id,
            Some(display_name),
            request_id,
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            serde_json::json!({"ok": true}),
        );

        match input {
            Input::Peer(PeerInput {
                header:
                    InputHeader {
                        source:
                            InputOrigin::Peer {
                                peer_id,
                                display_identity,
                                runtime_id,
                            },
                        durability: InputDurability::Durable,
                        idempotency_key,
                        correlation_id,
                        ..
                    },
                convention: Some(PeerConvention::ResponseTerminal { request_id, status }),
                payload: Some(payload),
                handling_mode: None,
                ..
            }) => {
                assert_eq!(peer_id, "00000000-0000-4000-8000-000000000161");
                assert_eq!(display_identity.as_deref(), Some("analyst"));
                assert_eq!(runtime_id, None);
                assert_eq!(request_id, "00000000-0000-4000-8000-000000000162");
                assert_eq!(
                    correlation_id,
                    Some(CorrelationId::from_uuid(
                        uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000162").unwrap()
                    ))
                );
                assert_eq!(
                    idempotency_key,
                    Some(IdempotencyKey::new(
                        "peer_response_terminal:00000000-0000-4000-8000-000000000161:\
                         00000000-0000-4000-8000-000000000162"
                    ))
                );
                assert_eq!(status, ResponseTerminalStatus::Completed);
                assert_eq!(payload["ok"], true);
            }
            other => panic!("expected terminal peer input, got {other:?}"),
        }
    }

    #[test]
    fn absent_peer_directed_interaction_defaults_none_and_none_is_omitted() {
        let input = peer_response_terminal_input(
            meerkat_core::comms::PeerId::from_uuid(uuid::Uuid::new_v4()),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            serde_json::json!({"ok": true}),
        );
        let encoded = serde_json::to_value(&input).expect("serialize ordinary peer input");
        assert!(
            encoded.get("directed_interaction_id").is_none(),
            "ordinary peer persistence must retain the pre-field wire shape"
        );

        let decoded: Input = serde_json::from_value(encoded).expect("deserialize absent field");
        let Input::Peer(peer) = decoded else {
            panic!("peer input round-trips as peer input");
        };
        assert_eq!(peer.directed_interaction_id, None);
    }

    /// A terminal response whose result is JSON null is admitted without a
    /// payload, and the admitted input reads back as it was written; a
    /// result that is not null is carried as the payload.
    #[test]
    fn a_terminal_response_with_a_null_result_carries_no_payload() {
        let terminal = |result: serde_json::Value| {
            peer_response_terminal_input(
                meerkat_core::comms::PeerId::from_uuid(uuid::Uuid::new_v4()),
                None,
                meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
                meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
                result,
            )
        };

        let input = terminal(serde_json::Value::Null);
        let Input::Peer(peer) = &input else {
            panic!("a terminal response is a peer input");
        };
        assert_eq!(peer.payload, None);
        let stored = serde_json::to_vec(&input).unwrap();
        let reread: Input = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            serde_json::to_vec(&reread).unwrap(),
            stored,
            "the admitted input reads back as it was written"
        );

        let Input::Peer(peer) = terminal(serde_json::json!({"ok": true})) else {
            panic!("a terminal response is a peer input");
        };
        assert_eq!(peer.payload, Some(serde_json::json!({"ok": true})));
    }

    #[test]
    fn peer_response_terminal_validation_is_structural_only() {
        let peer_id = meerkat_core::comms::PeerId::from_uuid(
            uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000161").unwrap(),
        );
        let display_name = meerkat_core::comms::PeerName::new("analyst").unwrap();
        let request_id = meerkat_core::PeerCorrelationId::from_uuid(
            uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000162").unwrap(),
        );
        let input = peer_response_terminal_input(
            peer_id,
            Some(display_name),
            request_id,
            meerkat_contracts::PeerResponseTerminalStatusWire::Cancelled,
            serde_json::json!({"ok": false}),
        );

        validate_peer_response_terminal_fact(&input)
            .expect("status support is generated admission authority, structural fact validation should pass");
    }

    #[test]
    fn peer_input_with_steer_handling_mode_roundtrips() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Message),
            content: "hi".into(),
            payload: None,
            handling_mode: Some(HandlingMode::Steer),
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert_eq!(json["handling_mode"], "steer");
        let parsed: Input = serde_json::from_value(json).unwrap();
        match parsed {
            Input::Peer(p) => assert_eq!(p.handling_mode, Some(HandlingMode::Steer)),
            other => panic!("Expected Peer, got {other:?}"),
        }
    }

    #[test]
    fn peer_input_handling_mode_not_serialized_when_none() {
        let input = Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: make_header(),
            convention: Some(PeerConvention::Message),
            content: "hi".into(),
            payload: None,
            handling_mode: None,
            in_reply_to: None,
        });
        let json = serde_json::to_value(&input).unwrap();
        assert!(json.get("handling_mode").is_none());
    }
}
