//! Ingress classification for incoming peer/event traffic.
//!
//! Runs synchronously in the sending task using receiver-owned trust/auth state.

use crate::inproc::InprocRegistry;
use crate::peer_types::ContentShape as PeerContentShape;
use crate::trust::TrustStore;
use crate::types::{InboxItem, MessageKind};
use meerkat_core::{
    InteractionId, PeerCorrelationId, PeerIngressAdmission, PeerIngressAuthDecision,
    PeerIngressConvention, PeerIngressEnvelopeFacts, PeerIngressEnvelopeKind, PeerIngressFact,
    PeerIngressIdentity, PeerIngressKind, PeerIngressPlainEventFacts, PeerInputClass,
    PeerResponseSenderVerdict, TerminalityClass, handles::PeerCommsHandle,
};
use std::net::{SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use uuid::Uuid;

pub(crate) type PeerCommsHandleSlot = Arc<parking_lot::RwLock<Option<Arc<dyn PeerCommsHandle>>>>;

/// Receiver-owned context for synchronous ingress classification.
///
/// Cloned into `InboxSender` so classification runs in the sending task
/// using receiver-owned trust/auth state.
pub(crate) struct IngressClassificationContext {
    pub(crate) require_peer_auth: bool,
    pub(crate) trusted_peers: Arc<parking_lot::RwLock<TrustStore>>,
    pub(crate) peer_comms_handle: PeerCommsHandleSlot,
    pub(crate) inproc_namespace: Option<String>,
    /// Composition fact: only a full runtime endpoint may receive queue heads
    /// whose success requires AcceptWithCompletion. Control-only host
    /// endpoints reject those envelopes before enqueue.
    pub(crate) durable_runtime_consumer: bool,
}

/// Classified ingress descriptor for one inbox item.
///
/// Carries the typed classification produced at ingress so the classified
/// inbox queue can enqueue entries with full correlation context.
pub(crate) struct PreparedIngressItem {
    pub(crate) item: InboxItem,
    pub(crate) raw_item_id: InteractionId,
    pub(crate) kind: PeerIngressKind,
    pub(crate) class: PeerInputClass,
    /// Machine-owned actionable grouping verdict, mirrored from the
    /// MeerkatMachine PeerIngress classification effect. The inbox mirrors this
    /// bit instead of re-deriving the class->actionable grouping locally.
    pub(crate) actionable: bool,
    pub(crate) auth: PeerIngressAuthDecision,
    /// Immutable delivery contract fixed by machine classification facts.
    pub(crate) delivery_contract: meerkat_core::PeerIngressDeliveryContract,
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) trusted_sender: bool,
    pub(crate) from_peer: Option<String>,
    pub(crate) lifecycle_peer: Option<String>,
    pub(crate) response_terminality: Option<TerminalityClass>,
    pub(crate) ingress_fact: PeerIngressFact,
    pub(crate) text_projection: String,
    #[allow(dead_code)]
    pub(crate) content_shape: PeerContentShape,
    pub(crate) request_id: Option<InteractionId>,
    /// How the transport established the sender: set by the inbox path that
    /// admits the item, `Unverified` unless that path proves otherwise.
    pub(crate) sender_authentication: meerkat_core::PeerIngressSenderAuthentication,
    /// The governed work the item was sent under: set only by the
    /// in-process path, from what its sender carried; `None` otherwise.
    pub(crate) governed_send_origin: Option<meerkat_core::GovernedSendOrigin>,
    /// The delivery marks of a peer message: set by the inbox path that
    /// admits the item, from what rode beside the envelope in process or
    /// from the signed entries of the frame it arrived as; empty otherwise.
    pub(crate) message_marks: meerkat_core::comms::PeerMessageMarks,
}

fn content_shape_for_text_and_blocks(
    body: &str,
    blocks: Option<&[meerkat_core::types::ContentBlock]>,
) -> PeerContentShape {
    match blocks {
        Some(blocks) if !blocks.is_empty() => {
            if body.trim().is_empty() {
                PeerContentShape::Blocks
            } else {
                PeerContentShape::Mixed
            }
        }
        _ => PeerContentShape::Text,
    }
}

fn parse_admission_interaction_id(raw: Option<&str>) -> Option<InteractionId> {
    raw.and_then(|id| Uuid::parse_str(id).ok())
        .map(InteractionId)
}

/// Extract only the callback port from a declared TCP address.
///
/// The declared host is deliberately parsed only far enough to reject a
/// malformed authority; it is never used for routing. The callback host is
/// derived from the kernel-observed TCP source below.
pub(crate) fn declared_tcp_port(endpoint: &meerkat_core::comms::PeerAddress) -> Option<u16> {
    if endpoint.transport() != meerkat_core::comms::PeerTransport::Tcp {
        return None;
    }

    let authority = endpoint.endpoint();
    let port = if let Some(bracketed) = authority.strip_prefix('[') {
        let closing_bracket = bracketed.find(']')?;
        let declared_host = &bracketed[..closing_bracket];
        if declared_host.is_empty() {
            return None;
        }
        bracketed[closing_bracket + 1..].strip_prefix(':')?
    } else {
        let (declared_host, port) = authority.rsplit_once(':')?;
        // Unbracketed IPv6 authorities are ambiguous and therefore invalid.
        if declared_host.is_empty() || declared_host.contains(':') {
            return None;
        }
        port
    };

    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok()?;
    (port != 0).then_some(port)
}

fn source_confined_tcp_reply_endpoint(
    require_peer_auth: bool,
    envelope: &crate::types::Envelope,
    observed_tcp_source: Option<SocketAddr>,
) -> Option<meerkat_core::comms::PeerAddress> {
    // A callback route is usable only on an authenticated TCP ingress. Open
    // auth must not acquire a callback capability merely because an envelope
    // happens to contain endpoint-shaped data.
    if !require_peer_auth {
        return None;
    }
    let observed_tcp_source = observed_tcp_source?;
    if !envelope.verify() {
        return None;
    }
    let MessageKind::Request {
        reply_endpoint: Some(declared_endpoint),
        ..
    } = &envelope.kind
    else {
        return None;
    };
    let declared_port = declared_tcp_port(declared_endpoint)?;
    let source_confined = match observed_tcp_source {
        SocketAddr::V4(source) => SocketAddr::V4(SocketAddrV4::new(*source.ip(), declared_port)),
        SocketAddr::V6(source) => SocketAddr::V6(SocketAddrV6::new(
            *source.ip(),
            declared_port,
            source.flowinfo(),
            source.scope_id(),
        )),
    };
    Some(meerkat_core::comms::PeerAddress::new(
        meerkat_core::comms::PeerTransport::Tcp,
        source_confined.to_string(),
    ))
}

impl IngressClassificationContext {
    fn machine_classify_external_envelope(
        &self,
        facts: PeerIngressEnvelopeFacts,
    ) -> Option<PeerIngressAdmission> {
        let handle = self.peer_comms_handle.read().clone();
        let Some(handle) = handle else {
            tracing::warn!(
                "classified peer ingress has no machine authority; rejecting external envelope"
            );
            return None;
        };

        match handle.classify_external_envelope(facts) {
            Ok(admission) => Some(admission),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "classified ingress rejected external envelope before shell auth/routing classification"
                );
                None
            }
        }
    }

    /// Whether a response frame to the outbound request `in_reply_to` may be
    /// queued from `responder`, the machine-echoed canonical id of its
    /// verified signer. Only the peer the request was sent to may answer it;
    /// an id with no pending request keeps its existing path (the drain
    /// refuses it). Fails closed when the machine cannot judge.
    fn machine_admits_response_sender(
        &self,
        in_reply_to: Uuid,
        responder: meerkat_core::comms::PeerId,
    ) -> bool {
        let handle = self.peer_comms_handle.read().clone();
        let Some(handle) = handle else {
            tracing::warn!(
                "classified peer ingress has no machine authority; rejecting response envelope"
            );
            return false;
        };
        let corr_id = PeerCorrelationId::from_uuid(in_reply_to);
        match handle.resolve_peer_response_sender(corr_id, responder) {
            Ok(
                PeerResponseSenderVerdict::Addressee | PeerResponseSenderVerdict::UnknownRequest,
            ) => true,
            Ok(PeerResponseSenderVerdict::NotAddressee) => {
                tracing::warn!(
                    corr_id = %corr_id,
                    responder = %responder,
                    "peer response from a peer the request was not sent to; rejecting ingress"
                );
                false
            }
            Ok(verdict) => {
                tracing::warn!(
                    corr_id = %corr_id,
                    verdict = ?verdict,
                    "unrecognized peer response sender verdict; rejecting ingress"
                );
                false
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    corr_id = %corr_id,
                    "machine authority could not judge the peer response sender; rejecting ingress"
                );
                false
            }
        }
    }

    fn machine_classify_plain_event(
        &self,
        facts: PeerIngressPlainEventFacts,
    ) -> Option<PeerIngressAdmission> {
        let handle = self.peer_comms_handle.read().clone();
        let Some(handle) = handle else {
            tracing::warn!(
                "classified peer ingress has no machine authority; rejecting plain event"
            );
            return None;
        };

        match handle.classify_plain_event(facts) {
            Ok(admission) => Some(admission),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "classified ingress rejected plain event before shell routing classification"
                );
                None
            }
        }
    }

    fn inproc_display_name_for(&self, pubkey: &crate::identity::PubKey) -> Option<String> {
        let registry = InprocRegistry::global();
        self.inproc_namespace
            .as_deref()
            .and_then(|namespace| registry.get_name_by_pubkey_in_namespace(namespace, pubkey))
            .or_else(|| registry.get_name_by_pubkey(pubkey))
    }

    /// Prepare an inbox item for classified ingress.
    ///
    /// Runtime-backed inboxes hand parsed transport facts to the
    /// MeerkatMachine DSL handle and enqueue the returned machine admission
    /// facts. Without an installed machine handle, classified ingress fails
    /// closed instead of deriving machine facts locally.
    pub(crate) fn prepare(&self, item: InboxItem) -> Option<PreparedIngressItem> {
        self.prepare_with_observed_tcp_source(item, None)
    }

    /// Prepare ingress with connection-local transport evidence.
    ///
    /// `observed_tcp_source` is out-of-band metadata from `TcpListener::accept`;
    /// it is intentionally not added to serialized [`InboxItem`].
    pub(crate) fn prepare_with_observed_tcp_source(
        &self,
        item: InboxItem,
        observed_tcp_source: Option<SocketAddr>,
    ) -> Option<PreparedIngressItem> {
        match item {
            InboxItem::External { envelope } => {
                let from_peer_id = envelope.from.to_peer_id();
                let from_peer = self
                    .trusted_peers
                    .read()
                    .get(&from_peer_id)
                    .map(|entry| entry.name.as_string());
                let trusted_sender = from_peer.is_some();

                let registry_name = self.inproc_display_name_for(&envelope.from);

                let from_name = registry_name
                    .or(from_peer)
                    .unwrap_or_else(|| envelope.from.to_pubkey_string());

                let facts = PeerIngressEnvelopeFacts {
                    item_id: envelope.id.to_string(),
                    from_peer: from_name.clone(),
                    from_peer_id,
                    kind: match &envelope.kind {
                        MessageKind::Message { body, .. }
                        | MessageKind::IncarnationFencedMessage { body, .. } => {
                            PeerIngressEnvelopeKind::Message { body: body.clone() }
                        }
                        MessageKind::Request { intent, params, .. } => {
                            PeerIngressEnvelopeKind::Request {
                                intent: intent.clone(),
                                params: params.clone(),
                            }
                        }
                        MessageKind::Lifecycle { kind, params } => {
                            PeerIngressEnvelopeKind::Lifecycle {
                                kind: *kind,
                                params: params.clone(),
                            }
                        }
                        MessageKind::Response {
                            in_reply_to,
                            status,
                            result,
                            ..
                        } => PeerIngressEnvelopeKind::Response {
                            in_reply_to: in_reply_to.to_string(),
                            status: (*status).into(),
                            result: result.clone(),
                        },
                        MessageKind::Ack { in_reply_to, .. } => PeerIngressEnvelopeKind::Ack {
                            in_reply_to: in_reply_to.to_string(),
                        },
                    },
                };
                let admission = self.machine_classify_external_envelope(facts)?;
                // R084: the admitted sender identity is the machine-echoed
                // canonical peer id from the classification effect, not the
                // shell-local transport copy. Fail closed if it is missing.
                let Some(canonical_from_peer_id) = admission.from_peer_id else {
                    tracing::warn!(
                        "machine classified peer envelope without canonical sender peer id; rejecting ingress"
                    );
                    return None;
                };
                let request_id = parse_admission_interaction_id(admission.request_id.as_deref());
                // A response frame, progress or terminal, is accepted only
                // from the peer its request was sent to. A frame signed by any
                // other peer is dropped here, before it is queued: it never
                // reaches a consumer, so it is never applied and the request
                // stays open for its addressee. The request is the one the
                // machine echoed for this frame (R084, as for the sender), not
                // the shell's copy of the envelope field.
                if matches!(&envelope.kind, MessageKind::Response { .. }) {
                    let Some(in_reply_to) = request_id else {
                        tracing::warn!(
                            "machine classified peer response without request id; rejecting ingress"
                        );
                        return None;
                    };
                    if !self.machine_admits_response_sender(in_reply_to.0, canonical_from_peer_id) {
                        return None;
                    }
                }
                let classification = admission.classification;
                let lifecycle_peer = admission.lifecycle_peer.clone();
                let convention = match &envelope.kind {
                    MessageKind::Message { .. } | MessageKind::IncarnationFencedMessage { .. } => {
                        PeerIngressConvention::Message
                    }
                    MessageKind::Request { intent, .. } => {
                        if let Some(kind) = classification.lifecycle_kind {
                            let Some(peer) = lifecycle_peer.clone() else {
                                tracing::warn!(
                                    intent = intent.as_str(),
                                    "machine classified lifecycle request without lifecycle peer; rejecting ingress"
                                );
                                return None;
                            };
                            PeerIngressConvention::Lifecycle { kind, peer }
                        } else {
                            let Some(machine_request_id) = admission.request_id.clone() else {
                                tracing::warn!(
                                    intent = intent.as_str(),
                                    "machine classified peer request without request id; rejecting ingress"
                                );
                                return None;
                            };
                            PeerIngressConvention::Request {
                                request_id: machine_request_id,
                                intent: intent.clone(),
                            }
                        }
                    }
                    MessageKind::Lifecycle { kind, params: _ } => {
                        let Some(peer) = lifecycle_peer.clone() else {
                            tracing::warn!(
                                kind = ?kind,
                                "machine classified lifecycle event without lifecycle peer; rejecting ingress"
                            );
                            return None;
                        };
                        PeerIngressConvention::Lifecycle { kind: *kind, peer }
                    }
                    MessageKind::Response { status, .. } => PeerIngressConvention::Response {
                        in_reply_to: request_id?,
                        status: (*status).into(),
                    },
                    MessageKind::Ack { .. } => PeerIngressConvention::Ack {
                        in_reply_to: request_id?,
                    },
                };
                let declared_reply_endpoint = source_confined_tcp_reply_endpoint(
                    self.require_peer_auth,
                    &envelope,
                    observed_tcp_source,
                );
                let ingress_fact = PeerIngressFact::peer(
                    InteractionId(envelope.id),
                    classification.class,
                    classification.kind,
                    Some(classification.auth),
                    PeerIngressIdentity::new(canonical_from_peer_id, from_name.clone(), convention)
                        .with_signing_pubkey(envelope.from.0),
                )
                .with_declared_reply_endpoint(declared_reply_endpoint);

                let content_shape = match &envelope.kind {
                    MessageKind::Message { body, blocks, .. }
                    | MessageKind::IncarnationFencedMessage { body, blocks, .. } => {
                        content_shape_for_text_and_blocks(body, blocks.as_deref())
                    }
                    MessageKind::Request { blocks, .. } => {
                        content_shape_for_text_and_blocks("", blocks.as_deref())
                    }
                    MessageKind::Lifecycle { .. }
                    | MessageKind::Response { .. }
                    | MessageKind::Ack { .. } => PeerContentShape::Text,
                };

                let delivery_contract = match classification.class {
                    PeerInputClass::ActionableMessage | PeerInputClass::SilentRequest => {
                        meerkat_core::PeerIngressDeliveryContract::DurableRuntime
                    }
                    PeerInputClass::ActionableRequest if !classification.auth.is_exempt() => {
                        meerkat_core::PeerIngressDeliveryContract::DurableRuntime
                    }
                    PeerInputClass::ActionableRequest
                    | PeerInputClass::ResponseProgress
                    | PeerInputClass::ResponseTerminal
                    | PeerInputClass::PeerLifecycleAdded
                    | PeerInputClass::PeerLifecycleRetired
                    | PeerInputClass::PeerLifecycleUnwired
                    | PeerInputClass::PeerLifecycleKickoff
                    | PeerInputClass::Ack => {
                        meerkat_core::PeerIngressDeliveryContract::VolatileControl
                    }
                    PeerInputClass::PlainEvent => {
                        unreachable!("plain events use the dedicated classification branch")
                    }
                };
                if delivery_contract == meerkat_core::PeerIngressDeliveryContract::DurableRuntime
                    && !self.durable_runtime_consumer
                {
                    tracing::warn!(
                        class = ?classification.class,
                        "runtime-bound peer ingress rejected by a volatile-control-only endpoint"
                    );
                    return None;
                }
                Some(PreparedIngressItem {
                    raw_item_id: InteractionId(envelope.id),
                    kind: classification.kind,
                    class: classification.class,
                    actionable: classification.actionable,
                    auth: classification.auth,
                    delivery_contract,
                    trusted_sender,
                    from_peer: Some(from_name),
                    lifecycle_peer,
                    response_terminality: classification.response_terminality,
                    text_projection: admission.rendered_text,
                    ingress_fact,
                    content_shape,
                    request_id,
                    sender_authentication:
                        meerkat_core::PeerIngressSenderAuthentication::Unverified,
                    governed_send_origin: None,
                    message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    item: InboxItem::External { envelope },
                })
            }
            InboxItem::PlainEvent {
                body,
                source,
                handling_mode,
                interaction_id,
                blocks,
                render_metadata,
                objective_id,
                input_identity,
            } => {
                let interaction_id = interaction_id.unwrap_or_else(Uuid::new_v4);
                let facts = PeerIngressPlainEventFacts {
                    source_name: source.to_string(),
                    body: body.clone(),
                };
                let admission = self.machine_classify_plain_event(facts)?;
                let classification = admission.classification;
                let content_shape = content_shape_for_text_and_blocks(&body, blocks.as_deref());
                let ingress_fact = PeerIngressFact::plain_event(
                    meerkat_core::InteractionId(interaction_id),
                    source.to_string(),
                    classification.class,
                    classification.kind,
                    input_identity.clone(),
                );
                if !self.durable_runtime_consumer {
                    tracing::warn!(
                        "runtime-bound plain ingress rejected by a volatile-control-only endpoint"
                    );
                    return None;
                }
                Some(PreparedIngressItem {
                    raw_item_id: InteractionId(interaction_id),
                    kind: classification.kind,
                    class: classification.class,
                    actionable: classification.actionable,
                    auth: classification.auth,
                    delivery_contract: meerkat_core::PeerIngressDeliveryContract::DurableRuntime,
                    trusted_sender: true,
                    from_peer: None,
                    lifecycle_peer: None,
                    response_terminality: classification.response_terminality,
                    text_projection: admission.rendered_text,
                    ingress_fact,
                    content_shape,
                    request_id: None,
                    sender_authentication:
                        meerkat_core::PeerIngressSenderAuthentication::Unverified,
                    governed_send_origin: None,
                    message_marks: meerkat_core::comms::PeerMessageMarks::default(),
                    item: InboxItem::PlainEvent {
                        body,
                        source,
                        handling_mode,
                        interaction_id: Some(interaction_id),
                        blocks,
                        render_metadata,
                        objective_id,
                        input_identity,
                    },
                })
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Arc;

    #[cfg(feature = "workspace-tests")]
    pub(crate) fn runtime_peer_comms_handle_with_silent<I, S>(
        silent_intents: I,
    ) -> Arc<dyn meerkat_core::handles::PeerCommsHandle>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        meerkat_runtime::test_peer_comms_handle_with_silent(silent_intents)
    }

    #[cfg(feature = "workspace-tests")]
    pub(crate) fn runtime_peer_comms_handle() -> Arc<dyn meerkat_core::handles::PeerCommsHandle> {
        runtime_peer_comms_handle_with_silent(std::iter::empty::<String>())
    }

    #[cfg(feature = "workspace-tests")]
    pub(crate) fn classification_context(
        trusted_peers: TrustStore,
        require_peer_auth: bool,
    ) -> Arc<IngressClassificationContext> {
        classification_context_shared(
            Arc::new(parking_lot::RwLock::new(trusted_peers)),
            require_peer_auth,
        )
    }

    #[cfg(feature = "workspace-tests")]
    pub(crate) fn classification_context_shared(
        trusted_peers: Arc<parking_lot::RwLock<TrustStore>>,
        require_peer_auth: bool,
    ) -> Arc<IngressClassificationContext> {
        Arc::new(IngressClassificationContext {
            require_peer_auth,
            trusted_peers,
            peer_comms_handle: Arc::new(parking_lot::RwLock::new(
                Some(runtime_peer_comms_handle()),
            )),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::redundant_clone,
    clippy::unwrap_used
)]
mod tests {
    use super::*;
    use crate::identity::{Keypair, PubKey, Signature};
    use crate::trust::TrustEntry;
    use crate::types::Envelope;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    struct RecordingPeerCommsHandle {
        external_calls: AtomicUsize,
        plain_calls: AtomicUsize,
        inner: Arc<dyn meerkat_core::handles::PeerCommsHandle>,
    }

    #[cfg(feature = "workspace-tests")]
    impl RecordingPeerCommsHandle {
        fn accepting() -> Arc<Self> {
            Self::accepting_with_silent(std::iter::empty::<&str>())
        }

        fn accepting_with_silent<I, S>(silent_intents: I) -> Arc<Self>
        where
            I: IntoIterator<Item = S>,
            S: Into<String>,
        {
            Arc::new(Self {
                external_calls: AtomicUsize::new(0),
                plain_calls: AtomicUsize::new(0),
                inner: test_support::runtime_peer_comms_handle_with_silent(silent_intents),
            })
        }

        fn rejecting_external() -> Arc<Self> {
            Arc::new(Self {
                external_calls: AtomicUsize::new(0),
                plain_calls: AtomicUsize::new(0),
                inner: Arc::new(RejectingPeerCommsHandle::external()),
            })
        }

        fn rejecting_plain() -> Arc<Self> {
            Arc::new(Self {
                external_calls: AtomicUsize::new(0),
                plain_calls: AtomicUsize::new(0),
                inner: Arc::new(RejectingPeerCommsHandle::plain()),
            })
        }

        fn external_calls(&self) -> usize {
            self.external_calls.load(Ordering::SeqCst)
        }

        fn plain_calls(&self) -> usize {
            self.plain_calls.load(Ordering::SeqCst)
        }
    }

    impl meerkat_core::handles::PeerCommsHandle for RecordingPeerCommsHandle {
        fn classify_external_envelope(
            &self,
            facts: PeerIngressEnvelopeFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            self.external_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.classify_external_envelope(facts)
        }

        fn classify_plain_event(
            &self,
            facts: PeerIngressPlainEventFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            self.plain_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.classify_plain_event(facts)
        }

        fn resolve_peer_ingress_receive(
            &self,
            facts: meerkat_core::PeerIngressReceiveFacts,
        ) -> Result<
            meerkat_core::PeerIngressReceiveAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.inner.resolve_peer_ingress_receive(facts)
        }

        fn resolve_peer_ingress_dequeue(
            &self,
            facts: meerkat_core::PeerIngressDequeueFacts,
        ) -> Result<
            meerkat_core::PeerIngressDequeueAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.inner.resolve_peer_ingress_dequeue(facts)
        }

        fn resolve_peer_response_sender(
            &self,
            corr_id: meerkat_core::PeerCorrelationId,
            responder: meerkat_core::comms::PeerId,
        ) -> Result<
            meerkat_core::PeerResponseSenderVerdict,
            meerkat_core::handles::DslTransitionError,
        > {
            self.inner.resolve_peer_response_sender(corr_id, responder)
        }

        fn set_peer_ingress_context(
            &self,
            keep_alive: bool,
        ) -> Result<(), meerkat_core::handles::DslTransitionError> {
            self.inner.set_peer_ingress_context(keep_alive)
        }
    }

    enum RejectKind {
        External,
        Plain,
    }

    struct RejectingPeerCommsHandle {
        kind: RejectKind,
        delegate: Arc<dyn meerkat_core::handles::PeerCommsHandle>,
    }

    #[cfg(feature = "workspace-tests")]
    impl RejectingPeerCommsHandle {
        fn external() -> Self {
            Self {
                kind: RejectKind::External,
                delegate: test_support::runtime_peer_comms_handle(),
            }
        }

        fn plain() -> Self {
            Self {
                kind: RejectKind::Plain,
                delegate: test_support::runtime_peer_comms_handle(),
            }
        }
    }

    impl meerkat_core::handles::PeerCommsHandle for RejectingPeerCommsHandle {
        fn classify_external_envelope(
            &self,
            facts: PeerIngressEnvelopeFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            if matches!(self.kind, RejectKind::External) {
                return Err(meerkat_core::handles::DslTransitionError::guard_rejected(
                    "test_peer_comms::classify_external_envelope",
                    "machine rejected external ingress",
                ));
            }
            self.delegate.classify_external_envelope(facts)
        }

        fn classify_plain_event(
            &self,
            facts: PeerIngressPlainEventFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            if matches!(self.kind, RejectKind::Plain) {
                return Err(meerkat_core::handles::DslTransitionError::guard_rejected(
                    "test_peer_comms::classify_plain_event",
                    "machine rejected plain ingress",
                ));
            }
            self.delegate.classify_plain_event(facts)
        }

        fn resolve_peer_ingress_receive(
            &self,
            facts: meerkat_core::PeerIngressReceiveFacts,
        ) -> Result<
            meerkat_core::PeerIngressReceiveAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.delegate.resolve_peer_ingress_receive(facts)
        }

        fn resolve_peer_ingress_dequeue(
            &self,
            facts: meerkat_core::PeerIngressDequeueFacts,
        ) -> Result<
            meerkat_core::PeerIngressDequeueAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.delegate.resolve_peer_ingress_dequeue(facts)
        }

        fn resolve_peer_response_sender(
            &self,
            corr_id: meerkat_core::PeerCorrelationId,
            responder: meerkat_core::comms::PeerId,
        ) -> Result<
            meerkat_core::PeerResponseSenderVerdict,
            meerkat_core::handles::DslTransitionError,
        > {
            self.delegate
                .resolve_peer_response_sender(corr_id, responder)
        }

        fn set_peer_ingress_context(
            &self,
            keep_alive: bool,
        ) -> Result<(), meerkat_core::handles::DslTransitionError> {
            self.delegate.set_peer_ingress_context(keep_alive)
        }
    }

    fn make_keypair() -> Keypair {
        Keypair::generate()
    }

    #[cfg(feature = "workspace-tests")]
    fn make_context(
        require_peer_auth: bool,
        trusted_peers: TrustStore,
        silent_intents: Vec<&str>,
    ) -> IngressClassificationContext {
        let handle =
            RecordingPeerCommsHandle::accepting_with_silent(silent_intents.iter().copied());
        make_context_with_machine_and_namespace(
            require_peer_auth,
            trusted_peers,
            silent_intents,
            Some(handle as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
            None,
        )
    }

    #[cfg(feature = "workspace-tests")]
    fn make_context_with_namespace(
        require_peer_auth: bool,
        trusted_peers: TrustStore,
        silent_intents: Vec<&str>,
        inproc_namespace: Option<String>,
    ) -> IngressClassificationContext {
        let handle =
            RecordingPeerCommsHandle::accepting_with_silent(silent_intents.iter().copied());
        make_context_with_machine_and_namespace(
            require_peer_auth,
            trusted_peers,
            silent_intents,
            Some(handle as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
            inproc_namespace,
        )
    }

    fn make_context_without_machine(
        require_peer_auth: bool,
        trusted_peers: TrustStore,
    ) -> IngressClassificationContext {
        make_context_with_machine_and_namespace(
            require_peer_auth,
            trusted_peers,
            vec![],
            None,
            None,
        )
    }

    fn make_context_with_machine(
        require_peer_auth: bool,
        trusted_peers: TrustStore,
        silent_intents: Vec<&str>,
        peer_comms_handle: Option<Arc<dyn meerkat_core::handles::PeerCommsHandle>>,
    ) -> IngressClassificationContext {
        make_context_with_machine_and_namespace(
            require_peer_auth,
            trusted_peers,
            silent_intents,
            peer_comms_handle,
            None,
        )
    }

    fn make_context_with_machine_and_namespace(
        require_peer_auth: bool,
        trusted_peers: TrustStore,
        _silent_intents: Vec<&str>,
        peer_comms_handle: Option<Arc<dyn meerkat_core::handles::PeerCommsHandle>>,
        inproc_namespace: Option<String>,
    ) -> IngressClassificationContext {
        IngressClassificationContext {
            require_peer_auth,
            trusted_peers: Arc::new(parking_lot::RwLock::new(trusted_peers)),
            peer_comms_handle: Arc::new(parking_lot::RwLock::new(peer_comms_handle)),
            inproc_namespace,
            durable_runtime_consumer: true,
        }
    }

    fn make_trusted_peers(name: &str, pubkey: &PubKey) -> TrustStore {
        let mut store = TrustStore::new();
        store
            .insert(TrustEntry {
                peer_id: pubkey.to_peer_id(),
                name: meerkat_core::comms::PeerName::new(name).expect("valid peer name"),
                pubkey: *pubkey,
                address: meerkat_core::comms::PeerAddress::parse("tcp://127.0.0.1:4200")
                    .expect("valid peer address"),
                meta: crate::PeerMeta::default(),
            })
            .expect("trusted test peer should insert");
        store
    }

    fn make_envelope(from: &Keypair, kind: MessageKind) -> Envelope {
        Envelope {
            id: Uuid::new_v4(),
            from: from.public_key(),
            to: PubKey::new([2u8; 32]),
            kind,
            sig: Signature::new([0u8; 64]),
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn transport_classifier_uses_machine_admission_output_not_local_decision() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let machine = RecordingPeerCommsHandle::accepting_with_silent(["review"]);
        let ctx = make_context_with_machine(
            true,
            trusted,
            vec!["review"],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "review".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let request_id = envelope.id;

        let prepared = ctx
            .prepare(InboxItem::External { envelope })
            .expect("machine accepted request should prepare");

        assert_eq!(prepared.class, PeerInputClass::SilentRequest);
        assert_eq!(prepared.kind, PeerIngressKind::Request);
        assert_eq!(
            prepared.request_id,
            Some(meerkat_core::InteractionId(request_id))
        );
        assert!(prepared.text_projection.starts_with(&format!(
            "Peer request from peer_id {} (display_name: sender-agent) (id: {request_id})\nIntent: review",
            sender.public_key().to_peer_id()
        )));
        assert_eq!(machine.external_calls(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_message_as_actionable_message() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Message {
                objective_id: None,
                blocks: None,
                body: "hello".to_string(),
                content_taint: None,
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        let expected_peer_id = sender.public_key().to_peer_id().to_string();
        assert_eq!(result.class, PeerInputClass::ActionableMessage);
        assert_eq!(result.from_peer.as_deref(), Some("sender-agent"));
        assert_eq!(
            result.ingress_fact.canonical_peer_id_string().as_deref(),
            Some(expected_peer_id.as_str())
        );
        assert!(result.lifecycle_peer.is_none());
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_message_prefers_inproc_source_label_for_prompt_display() {
        let sender = make_keypair();
        let sender_pubkey = sender.public_key();
        let canonical_label = sender_pubkey.to_peer_id().to_string();
        let source_label = format!("sender-source-{}", Uuid::new_v4().simple());
        let namespace = format!("classify-{}", Uuid::new_v4().simple());
        let trusted = make_trusted_peers(&canonical_label, &sender_pubkey);
        let ctx = make_context_with_namespace(true, trusted, vec![], Some(namespace.clone()));
        let (_, inbox_sender) = crate::Inbox::new_transport_only();
        InprocRegistry::global().register_with_meta_in_namespace(
            &namespace,
            source_label.clone(),
            sender_pubkey,
            inbox_sender,
            crate::PeerMeta::default(),
        );

        let envelope = make_envelope(
            &sender,
            MessageKind::Message {
                objective_id: None,
                blocks: None,
                body: "hello".to_string(),
                content_taint: None,
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let item = InboxItem::External { envelope };
        let prepared = ctx.prepare(item).expect("should prepare");
        assert!(prepared.trusted_sender);
        assert_eq!(prepared.from_peer.as_deref(), Some(source_label.as_str()));
        assert_eq!(
            prepared.text_projection,
            meerkat_core::format_peer_message_projection(&source_label, "hello")
        );
        assert_eq!(
            prepared.ingress_fact.canonical_peer_id_string().as_deref(),
            Some(canonical_label.as_str())
        );

        assert!(InprocRegistry::global().unregister_in_namespace(&namespace, &sender_pubkey));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_request_as_actionable_request() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "review".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        let expected_peer_id = sender.public_key().to_peer_id().to_string();
        assert_eq!(result.class, PeerInputClass::ActionableRequest);
        assert_eq!(result.from_peer.as_deref(), Some("sender-agent"));
        assert_eq!(
            result.ingress_fact.canonical_peer_id_string().as_deref(),
            Some(expected_peer_id.as_str())
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn signed_tcp_request_reply_endpoint_is_confined_to_observed_source_ip() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let endpoint = meerkat_core::comms::PeerAddress::parse("tcp://203.0.113.99:4311")
            .expect("valid socket endpoint");
        let mut envelope = make_envelope(
            &sender,
            MessageKind::Request {
                intent: "probe".to_string(),
                params: serde_json::json!({"seq": 1}),
                blocks: None,
                reply_endpoint: Some(endpoint.clone()),
                content_taint: None,
                handling_mode: Some(meerkat_core::types::HandlingMode::Queue),
                objective_id: None,
            },
        );
        envelope.sign(&sender);
        assert!(envelope.verify(), "endpoint-bearing Request must verify");

        let mut tampered = envelope.clone();
        let MessageKind::Request { reply_endpoint, .. } = &mut tampered.kind else {
            panic!("expected Request");
        };
        *reply_endpoint = Some(
            meerkat_core::comms::PeerAddress::parse("tcp://127.0.0.1:4312")
                .expect("valid alternate endpoint"),
        );
        assert!(
            !tampered.verify(),
            "classifier metadata is authenticated by the envelope signature"
        );

        let prepared = ctx
            .prepare_with_observed_tcp_source(
                InboxItem::External { envelope },
                Some("192.0.2.44:51820".parse().expect("valid observed source")),
            )
            .expect("signed Request should classify");
        assert_eq!(
            prepared.ingress_fact.declared_reply_endpoint,
            Some(
                meerkat_core::comms::PeerAddress::parse("tcp://192.0.2.44:4311")
                    .expect("valid source-confined endpoint")
            ),
            "the sender-selected host is ignored while the declared port is preserved"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn reply_endpoint_is_not_propagated_without_authenticated_tcp_ingress() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let request = MessageKind::Request {
            intent: "probe".to_string(),
            params: serde_json::json!({}),
            blocks: None,
            reply_endpoint: Some(
                meerkat_core::comms::PeerAddress::parse("tcp://203.0.113.99:4311")
                    .expect("valid socket endpoint"),
            ),
            content_taint: None,
            handling_mode: None,
            objective_id: None,
        };

        let unsigned = make_envelope(&sender, request.clone());
        let strict = make_context(true, trusted.clone(), vec![]);
        let prepared = strict
            .prepare_with_observed_tcp_source(
                InboxItem::External { envelope: unsigned },
                Some("192.0.2.44:51820".parse().expect("valid observed source")),
            )
            .expect("classification itself remains independent of transport auth rejection");
        assert_eq!(prepared.ingress_fact.declared_reply_endpoint, None);

        let mut signed = make_envelope(&sender, request);
        signed.sign(&sender);
        let open_auth = make_context(false, trusted, vec![]);
        let prepared = open_auth
            .prepare_with_observed_tcp_source(
                InboxItem::External { envelope: signed },
                Some("192.0.2.44:51820".parse().expect("valid observed source")),
            )
            .expect("open-auth request should still classify");
        assert_eq!(
            prepared.ingress_fact.declared_reply_endpoint, None,
            "open-auth ingress never grants a callback route, even for a signed envelope"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn reply_endpoint_rejects_non_tcp_and_invalid_declared_ports() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let observed_source = Some(
            "192.0.2.44:51820"
                .parse::<SocketAddr>()
                .expect("valid observed source"),
        );

        for endpoint in [
            "uds:///tmp/reply.sock",
            "inproc://sender-agent",
            "tcp://203.0.113.99:0",
            "tcp://203.0.113.99:not-a-port",
            "tcp://2001:db8::1:4311",
        ] {
            let mut envelope = make_envelope(
                &sender,
                MessageKind::Request {
                    intent: "probe".to_string(),
                    params: serde_json::json!({}),
                    blocks: None,
                    reply_endpoint: Some(
                        meerkat_core::comms::PeerAddress::parse(endpoint)
                            .expect("scheme-level peer address parses"),
                    ),
                    content_taint: None,
                    handling_mode: None,
                    objective_id: None,
                },
            );
            envelope.sign(&sender);
            let prepared = ctx
                .prepare_with_observed_tcp_source(InboxItem::External { envelope }, observed_source)
                .expect("request should otherwise classify");
            assert_eq!(
                prepared.ingress_fact.declared_reply_endpoint, None,
                "invalid reply endpoint {endpoint} must be discarded"
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_completed_response_as_terminal_response() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Response {
                objective_id: None,
                in_reply_to: Uuid::new_v4(),
                status: crate::types::Status::Completed,
                result: serde_json::json!({}),
                blocks: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::ResponseTerminal);
        let expected_peer_id = sender.public_key().to_peer_id().to_string();
        assert_eq!(
            result.ingress_fact.canonical_peer_id_string().as_deref(),
            Some(expected_peer_id.as_str())
        );
        assert_eq!(
            result.response_terminality,
            Some(TerminalityClass::Terminal {
                disposition: meerkat_core::TerminalDisposition::Completed
            })
        );
    }

    /// The request id a test classification echoes for a response frame.
    #[derive(Clone, Copy)]
    enum RequestIdEcho {
        /// What the runtime machine echoes: the envelope's `in_reply_to`.
        Machine,
        /// Another id, so a test can tell the echoed id from the raw one.
        Other(Uuid),
        /// No request id.
        Missing,
    }

    /// Classifies like the runtime handle and answers every response-sender
    /// question with one fixed answer, recording what it was asked.
    struct FixedResponseSenderHandle {
        answer: Option<meerkat_core::PeerResponseSenderVerdict>,
        asked: parking_lot::Mutex<Vec<(PeerCorrelationId, meerkat_core::comms::PeerId)>>,
        delegate: Arc<dyn meerkat_core::handles::PeerCommsHandle>,
        echo: RequestIdEcho,
    }

    impl meerkat_core::handles::PeerCommsHandle for FixedResponseSenderHandle {
        fn classify_external_envelope(
            &self,
            facts: PeerIngressEnvelopeFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            let mut admission = self.delegate.classify_external_envelope(facts)?;
            match self.echo {
                RequestIdEcho::Machine => {}
                RequestIdEcho::Other(id) => admission.request_id = Some(id.to_string()),
                RequestIdEcho::Missing => admission.request_id = None,
            }
            Ok(admission)
        }

        fn classify_plain_event(
            &self,
            facts: PeerIngressPlainEventFacts,
        ) -> Result<PeerIngressAdmission, meerkat_core::handles::DslTransitionError> {
            self.delegate.classify_plain_event(facts)
        }

        fn resolve_peer_ingress_receive(
            &self,
            facts: meerkat_core::PeerIngressReceiveFacts,
        ) -> Result<
            meerkat_core::PeerIngressReceiveAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.delegate.resolve_peer_ingress_receive(facts)
        }

        fn resolve_peer_ingress_dequeue(
            &self,
            facts: meerkat_core::PeerIngressDequeueFacts,
        ) -> Result<
            meerkat_core::PeerIngressDequeueAuthority,
            meerkat_core::handles::DslTransitionError,
        > {
            self.delegate.resolve_peer_ingress_dequeue(facts)
        }

        fn resolve_peer_response_sender(
            &self,
            corr_id: PeerCorrelationId,
            responder: meerkat_core::comms::PeerId,
        ) -> Result<
            meerkat_core::PeerResponseSenderVerdict,
            meerkat_core::handles::DslTransitionError,
        > {
            self.asked.lock().push((corr_id, responder));
            self.answer.ok_or_else(|| {
                meerkat_core::handles::DslTransitionError::guard_rejected(
                    "test_peer_comms::resolve_peer_response_sender",
                    "machine could not judge the response sender",
                )
            })
        }

        fn set_peer_ingress_context(
            &self,
            keep_alive: bool,
        ) -> Result<(), meerkat_core::handles::DslTransitionError> {
            self.delegate.set_peer_ingress_context(keep_alive)
        }
    }

    /// A response frame (progress or terminal) is queued only when the
    /// machine judges its verified signer the request's addressee or does not
    /// hold the request; a frame signed by any other peer, or one the machine
    /// cannot judge, is rejected before it is queued. The machine is asked
    /// with the request id and the canonical id of the envelope's signer.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_response_is_queued_only_when_its_signer_is_admitted() {
        use meerkat_core::PeerResponseSenderVerdict;

        for status in [
            crate::types::Status::Accepted,
            crate::types::Status::Completed,
        ] {
            for (answer, queued) in [
                (Some(PeerResponseSenderVerdict::Addressee), true),
                (Some(PeerResponseSenderVerdict::UnknownRequest), true),
                (Some(PeerResponseSenderVerdict::NotAddressee), false),
                (None, false),
            ] {
                let sender = make_keypair();
                let handle = Arc::new(FixedResponseSenderHandle {
                    answer,
                    asked: parking_lot::Mutex::new(Vec::new()),
                    delegate: test_support::runtime_peer_comms_handle(),
                    echo: RequestIdEcho::Machine,
                });
                let ctx = make_context_with_machine_and_namespace(
                    true,
                    make_trusted_peers("responder", &sender.public_key()),
                    vec![],
                    Some(handle.clone()),
                    None,
                );
                let in_reply_to = Uuid::new_v4();
                let envelope = make_envelope(
                    &sender,
                    MessageKind::Response {
                        objective_id: None,
                        in_reply_to,
                        status,
                        result: serde_json::json!({}),
                        blocks: None,
                        content_taint: None,
                        handling_mode: None,
                    },
                );
                let prepared = ctx.prepare(InboxItem::External { envelope });
                assert_eq!(
                    prepared.is_some(),
                    queued,
                    "a {status:?} response judged {answer:?} must be queued: {queued}"
                );
                assert_eq!(
                    handle.asked.lock().clone(),
                    vec![(
                        PeerCorrelationId::from_uuid(in_reply_to),
                        sender.public_key().to_peer_id()
                    )],
                    "the machine judges the request id and the envelope's signer"
                );
            }
        }
    }

    /// The response sender is judged on the request id the machine echoed
    /// for the frame, as the sender identity is (R084), never on the shell's
    /// copy of the envelope field. A response the machine echoes no request
    /// id for is rejected before the question is asked.
    #[cfg(feature = "workspace-tests")]
    #[test]
    fn a_response_sender_is_judged_on_the_machine_echoed_request_id() {
        let sender = make_keypair();
        let raw = Uuid::new_v4();
        let echoed = Uuid::new_v4();
        for (echo, asked, queued_as) in [
            (
                RequestIdEcho::Other(echoed),
                vec![(
                    PeerCorrelationId::from_uuid(echoed),
                    sender.public_key().to_peer_id(),
                )],
                Some(InteractionId(echoed)),
            ),
            (RequestIdEcho::Missing, Vec::new(), None),
        ] {
            let handle = Arc::new(FixedResponseSenderHandle {
                answer: Some(meerkat_core::PeerResponseSenderVerdict::Addressee),
                asked: parking_lot::Mutex::new(Vec::new()),
                delegate: test_support::runtime_peer_comms_handle(),
                echo,
            });
            let ctx = make_context_with_machine_and_namespace(
                true,
                make_trusted_peers("responder", &sender.public_key()),
                vec![],
                Some(handle.clone()),
                None,
            );
            let envelope = make_envelope(
                &sender,
                MessageKind::Response {
                    objective_id: None,
                    in_reply_to: raw,
                    status: crate::types::Status::Completed,
                    result: serde_json::json!({}),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                },
            );
            let prepared = ctx.prepare(InboxItem::External { envelope });
            assert_eq!(
                prepared.as_ref().map(|prepared| prepared.request_id),
                queued_as.map(Some),
                "the response is queued under the echoed request id, or not at all"
            );
            assert_eq!(
                handle.asked.lock().clone(),
                asked,
                "the machine judges the echoed request id and the envelope's signer"
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_ack_as_ack() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::Ack);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_peer_added_lifecycle() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "mob.peer_added".to_string(),
                params: serde_json::json!({"peer": "new-agent"}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::PeerLifecycleAdded);
        assert_eq!(result.lifecycle_peer.as_deref(), Some("new-agent"));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_peer_retired_lifecycle() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "mob.peer_retired".to_string(),
                params: serde_json::json!({"peer": "old-agent"}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::PeerLifecycleRetired);
        assert_eq!(result.lifecycle_peer.as_deref(), Some("old-agent"));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_silent_request() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec!["my-silent-intent"]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "my-silent-intent".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::SilentRequest);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_builtin_intent_in_silent_list() {
        // Silent matching must work for built-in intent names (e.g. "review"),
        // not just Custom variants. Regression test for P2 fix.
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context(true, trusted, vec!["review"]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "review".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::SilentRequest);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_untrusted_supervisor_bridge_request_remains_admissible() {
        let sender = make_keypair();
        let trusted = TrustStore::new(); // sender NOT trusted yet
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params: serde_json::json!({
                    "command": "bind_member",
                    "supervisor": {
                        "name": "mob/__mob_supervisor__",
                        "peer_id": sender.public_key().to_peer_id(),
                        "address": "inproc://mob/__mob_supervisor__"
                    },
                    "epoch": 1,
                    "protocol_version": 1,
                    "expected_peer_id": "peer-id",
                    "expected_address": "inproc://peer"
                }),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let item = InboxItem::External { envelope };
        let result = ctx
            .prepare(item)
            .expect("bind_member should remain admissible");
        assert_eq!(result.class, PeerInputClass::ActionableRequest);
        assert_eq!(
            result.auth,
            meerkat_core::PeerIngressAuthDecision::Exempt(
                meerkat_core::PeerIngressAuthExemption::SupervisorBridge
            )
        );
        assert_eq!(
            result.from_peer,
            Some(sender.public_key().to_pubkey_string())
        );
        let expected_peer_id = sender.public_key().to_peer_id().to_string();
        assert_eq!(
            result.ingress_fact.canonical_peer_id_string().as_deref(),
            Some(expected_peer_id.as_str())
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn auth_exempt_supervisor_intent_cannot_bypass_machine_rejection() {
        let sender = make_keypair();
        let machine = RecordingPeerCommsHandle::rejecting_external();
        let ctx = make_context_with_machine(
            true,
            TrustStore::new(),
            vec![],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );

        let result = ctx.prepare(InboxItem::External { envelope });

        assert!(
            result.is_none(),
            "machine rejection must fail closed before auth exemptions apply"
        );
        assert_eq!(machine.external_calls(), 1);
    }

    #[test]
    fn classified_ingress_without_machine_handle_fails_closed() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context_without_machine(true, trusted);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "review".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );

        let result = ctx.prepare(InboxItem::External { envelope });

        assert!(
            result.is_none(),
            "classified ingress must not derive machine facts without an installed machine handle"
        );
    }

    #[test]
    fn missing_machine_rejects_auth_lifecycle_response_and_plain_cases() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let ctx = make_context_without_machine(true, trusted);
        let response_id = Uuid::new_v4();

        let external_cases = [
            MessageKind::Request {
                objective_id: None,
                intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
            MessageKind::Request {
                objective_id: None,
                intent: "mob.peer_added".to_string(),
                params: serde_json::json!({"peer": "new-agent"}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
            MessageKind::Response {
                objective_id: None,
                in_reply_to: response_id,
                status: crate::types::Status::Completed,
                result: serde_json::json!({"ok": true}),
                blocks: None,
                content_taint: None,
                handling_mode: None,
            },
        ];

        for kind in external_cases {
            let result = ctx.prepare(InboxItem::External {
                envelope: make_envelope(&sender, kind),
            });
            assert!(
                result.is_none(),
                "classified ingress must fail closed instead of deriving local ingress semantics"
            );
        }

        let plain_result = ctx.prepare(InboxItem::PlainEvent {
            objective_id: None,
            blocks: None,
            body: "event body".to_string(),
            source: meerkat_core::PlainEventSource::Tcp,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            interaction_id: None,
            render_metadata: None,
            input_identity: None,
        });
        assert!(
            plain_result.is_none(),
            "plain event projection must also require machine authority on runtime-backed ingress"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn machine_classification_controls_auth_lifecycle_and_terminality() {
        let sender = make_keypair();

        let auth_machine = RecordingPeerCommsHandle::accepting();
        let auth_ctx = make_context_with_machine(
            true,
            TrustStore::new(),
            vec![],
            Some(auth_machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let auth_result = auth_ctx.prepare(InboxItem::External {
            envelope: make_envelope(
                &sender,
                MessageKind::Request {
                    objective_id: None,
                    intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                    params: serde_json::json!({}),
                    blocks: None,
                    reply_endpoint: None,
                    content_taint: None,
                    handling_mode: None,
                },
            ),
        });
        let auth_result = auth_result.expect("machine auth exemption should classify");
        assert_eq!(
            auth_result.auth,
            meerkat_core::PeerIngressAuthDecision::Exempt(
                meerkat_core::PeerIngressAuthExemption::SupervisorBridge
            )
        );
        assert_eq!(auth_machine.external_calls(), 1);

        let lifecycle_machine = RecordingPeerCommsHandle::accepting();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let lifecycle_ctx = make_context_with_machine(
            true,
            trusted,
            vec![],
            Some(lifecycle_machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let lifecycle = lifecycle_ctx
            .prepare(InboxItem::External {
                envelope: make_envelope(
                    &sender,
                    MessageKind::Request {
                        objective_id: None,
                        intent: "mob.peer_added".to_string(),
                        params: serde_json::json!({"peer": "new-agent"}),
                        blocks: None,
                        reply_endpoint: None,
                        content_taint: None,
                        handling_mode: None,
                    },
                ),
            })
            .expect("machine-accepted request should classify");
        assert_eq!(lifecycle.class, PeerInputClass::PeerLifecycleAdded);
        assert_eq!(lifecycle.lifecycle_peer.as_deref(), Some("new-agent"));
        assert_eq!(lifecycle_machine.external_calls(), 1);

        let response_machine = RecordingPeerCommsHandle::accepting();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let response_ctx = make_context_with_machine(
            true,
            trusted,
            vec![],
            Some(response_machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let response = response_ctx
            .prepare(InboxItem::External {
                envelope: make_envelope(
                    &sender,
                    MessageKind::Response {
                        objective_id: None,
                        in_reply_to: Uuid::new_v4(),
                        status: crate::types::Status::Completed,
                        result: serde_json::json!({"ok": true}),
                        blocks: None,
                        content_taint: None,
                        handling_mode: None,
                    },
                ),
            })
            .expect("machine-accepted response should classify");
        assert_eq!(response.class, PeerInputClass::ResponseTerminal);
        assert_eq!(
            response.response_terminality,
            Some(TerminalityClass::Terminal {
                disposition: meerkat_core::TerminalDisposition::Completed
            })
        );
        assert_eq!(response_machine.external_calls(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn machine_handoff_precedes_silent_routing_and_lifecycle_extraction() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let machine = RecordingPeerCommsHandle::accepting_with_silent(["review"]);
        let ctx = make_context_with_machine(
            true,
            trusted,
            vec!["review"],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );

        let silent = ctx
            .prepare(InboxItem::External {
                envelope: make_envelope(
                    &sender,
                    MessageKind::Request {
                        objective_id: None,
                        intent: "review".to_string(),
                        params: serde_json::json!({}),
                        blocks: None,
                        reply_endpoint: None,
                        content_taint: None,
                        handling_mode: None,
                    },
                ),
            })
            .expect("machine-accepted silent request should classify");
        assert_eq!(silent.class, PeerInputClass::SilentRequest);

        let lifecycle = ctx
            .prepare(InboxItem::External {
                envelope: make_envelope(
                    &sender,
                    MessageKind::Request {
                        objective_id: None,
                        intent: "mob.peer_added".to_string(),
                        params: serde_json::json!({"peer": "new-agent"}),
                        blocks: None,
                        reply_endpoint: None,
                        content_taint: None,
                        handling_mode: None,
                    },
                ),
            })
            .expect("machine-accepted lifecycle request should classify");
        assert_eq!(lifecycle.class, PeerInputClass::PeerLifecycleAdded);
        assert_eq!(lifecycle.lifecycle_peer.as_deref(), Some("new-agent"));
        assert_eq!(machine.external_calls(), 2);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn rendered_request_projection_is_created_only_after_machine_accepts() {
        let sender = make_keypair();
        let trusted = make_trusted_peers("sender-agent", &sender.public_key());
        let machine = RecordingPeerCommsHandle::accepting();
        let ctx = make_context_with_machine(
            true,
            trusted,
            vec![],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "review".to_string(),
                params: serde_json::json!({"pr": 42}),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let request_id = envelope.id.to_string();

        let prepared = ctx
            .prepare(InboxItem::External { envelope })
            .expect("machine accepted request should prepare");

        assert_eq!(prepared.class, PeerInputClass::ActionableRequest);
        let prepared_request_id = prepared.request_id.map(|id| id.to_string());
        assert_eq!(prepared_request_id.as_deref(), Some(request_id.as_str()));
        assert!(prepared.text_projection.starts_with(&format!(
            "Peer request from peer_id {} (display_name: sender-agent) (id: {request_id})\nIntent: review",
            sender.public_key().to_peer_id()
        )));
        assert!(prepared.text_projection.contains("\"peer_id\""));
        assert!(!prepared.text_projection.contains("to=\""));
        assert_eq!(machine.external_calls(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_plain_event() {
        let ctx = make_context(false, TrustStore::new(), vec![]);
        let item = InboxItem::PlainEvent {
            objective_id: None,
            blocks: None,
            body: "event".to_string(),
            source: meerkat_core::PlainEventSource::Tcp,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            interaction_id: None,
            render_metadata: None,
            input_identity: None,
        };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::PlainEvent);
        assert!(result.from_peer.is_none());
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn plain_event_projection_requires_machine_classification() {
        let machine = RecordingPeerCommsHandle::accepting();
        let ctx = make_context_with_machine(
            false,
            TrustStore::new(),
            vec![],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );

        let prepared = ctx
            .prepare(InboxItem::PlainEvent {
                objective_id: None,
                blocks: None,
                body: "event body".to_string(),
                source: meerkat_core::PlainEventSource::Tcp,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                interaction_id: None,
                render_metadata: None,
                input_identity: None,
            })
            .expect("machine accepted plain event should prepare");

        assert_eq!(prepared.class, PeerInputClass::PlainEvent);
        assert_eq!(
            prepared.text_projection,
            "External event via tcp: event body"
        );
        assert_eq!(machine.plain_calls(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn plain_event_machine_rejection_fails_closed() {
        let machine = RecordingPeerCommsHandle::rejecting_plain();
        let ctx = make_context_with_machine(
            false,
            TrustStore::new(),
            vec![],
            Some(machine.clone() as Arc<dyn meerkat_core::handles::PeerCommsHandle>),
        );

        let prepared = ctx.prepare(InboxItem::PlainEvent {
            objective_id: None,
            blocks: None,
            body: "event body".to_string(),
            source: meerkat_core::PlainEventSource::Tcp,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            interaction_id: None,
            render_metadata: None,
            input_identity: None,
        });

        assert!(
            prepared.is_none(),
            "machine rejection must fail closed before plain-event routing"
        );
        assert_eq!(machine.plain_calls(), 1);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn no_lifecycle_leakage_plain_events_remain_the_only_non_peer_inbox_class() {
        let ctx = make_context(false, TrustStore::new(), vec![]);
        let item = InboxItem::PlainEvent {
            objective_id: None,
            body: "event".to_string(),
            source: meerkat_core::PlainEventSource::Tcp,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            interaction_id: None,
            blocks: None,
            render_metadata: None,
            input_identity: None,
        };
        let result = ctx.prepare(item).expect("should classify");
        assert_eq!(result.class, PeerInputClass::PlainEvent);
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_lifecycle_without_peer_subject_is_rejected_at_ingress() {
        // K15: a peer lifecycle notice without a valid typed peer subject is
        // a rejected input at classify ingress — it is never attributed to
        // the sender name. (Fails-old: the missing subject silently fell back
        // to the sender's display name.)
        let sender = make_keypair();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        for params in [
            serde_json::json!({}),
            serde_json::json!({ "peer": "" }),
            serde_json::json!({ "peer": 42 }),
        ] {
            let envelope = make_envelope(
                &sender,
                MessageKind::Request {
                    objective_id: None,
                    intent: "mob.peer_added".to_string(),
                    params,
                    blocks: None,
                    reply_endpoint: None,
                    content_taint: None,
                    handling_mode: None,
                },
            );
            let result = ctx.prepare(InboxItem::External { envelope });
            assert!(
                result.is_none(),
                "lifecycle request without a valid peer subject must fail closed at ingress"
            );
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn classify_lifecycle_prefers_typed_peer_spec_subject() {
        // K15: `peer_spec` (the canonical typed identity from the wire
        // contract) wins over the presentation `peer` field.
        let sender = make_keypair();
        let trusted = make_trusted_peers("orchestrator", &sender.public_key());
        let ctx = make_context(true, trusted, vec![]);
        let envelope = make_envelope(
            &sender,
            MessageKind::Request {
                objective_id: None,
                intent: "mob.peer_added".to_string(),
                params: serde_json::json!({
                    "peer": "new-agent",
                    "peer_spec": {
                        "name": "mob/new-agent",
                        "peer_id": "pid-new-agent",
                        "address": "inproc://mob/new-agent"
                    }
                }),
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
            },
        );
        let result = ctx
            .prepare(InboxItem::External { envelope })
            .expect("typed lifecycle params should classify");
        assert_eq!(result.class, PeerInputClass::PeerLifecycleAdded);
        assert_eq!(result.lifecycle_peer.as_deref(), Some("mob/new-agent"));
    }

    #[cfg(feature = "workspace-tests")]
    #[test]
    fn prepare_plain_event_assigns_interaction_id_and_projection() {
        let ctx = make_context(false, TrustStore::new(), vec![]);
        let prepared = ctx
            .prepare(InboxItem::PlainEvent {
                objective_id: None,
                body: "event body".to_string(),
                source: meerkat_core::PlainEventSource::Tcp,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                interaction_id: None,
                blocks: None,
                render_metadata: None,
                input_identity: None,
            })
            .expect("plain event should prepare");

        assert_eq!(prepared.class, PeerInputClass::PlainEvent);
        assert_eq!(prepared.kind, PeerIngressKind::PlainEvent);
        assert!(
            Uuid::parse_str(&prepared.raw_item_id.to_string()).is_ok(),
            "plain events should receive a stable generated ingress id"
        );
        assert_eq!(
            prepared.text_projection,
            "External event via tcp: event body".to_string()
        );

        match prepared.item {
            InboxItem::PlainEvent { interaction_id, .. } => {
                assert_eq!(
                    interaction_id.map(meerkat_core::InteractionId),
                    Some(prepared.raw_item_id)
                );
            }
            other => panic!("expected normalized plain event, got {other:?}"),
        }
    }
}
