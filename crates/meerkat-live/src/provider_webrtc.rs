//! Provider-brokered WebRTC answer construction for an admitted live channel.
//!
//! This module deliberately does not mint, store, resolve, or consume browser
//! signaling tokens. MeerkatMachine remains the one owner of that authority.
//! The RPC answer path can construct a provider offer only by consuming the
//! opaque one-use admission seal minted from the generated
//! `ResolveLiveWebrtcAnswerAdmission` effect. Physical transport custody lives
//! in the composing facade, not in this provider-neutral carrier crate.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use meerkat_core::live_execution::{LiveChannelId, LiveResultDisposition};
use meerkat_core::types::SessionId;

/// Machine-projected runtime generation for one exact live transport binding.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiveRuntimeBindingGeneration(u64);

impl LiveRuntimeBindingGeneration {
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for LiveRuntimeBindingGeneration {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LiveRuntimeBindingGeneration([REDACTED])")
    }
}

/// Machine-projected runtime fence for one exact live transport binding.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LiveRuntimeBindingFence(u64);

impl LiveRuntimeBindingFence {
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Debug for LiveRuntimeBindingFence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LiveRuntimeBindingFence([REDACTED])")
    }
}

/// Provider-neutral projection of one exact runtime incarnation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveWebrtcRuntimeBinding {
    pub generation: u64,
    pub fence: u64,
}

/// Opaque one-use proof that generated MeerkatMachine authority admitted the
/// exact channel/session answer token. The runtime bridge is the only
/// production minter; transports can consume it but cannot inspect or clone a
/// fresh authority.
#[derive(Clone)]
pub struct LiveWebrtcAnswerAdmissionSeal {
    channel_id: LiveChannelId,
    session_id: SessionId,
    consumed: Arc<AtomicBool>,
}

impl PartialEq for LiveWebrtcAnswerAdmissionSeal {
    fn eq(&self, other: &Self) -> bool {
        self.channel_id == other.channel_id
            && self.session_id == other.session_id
            && Arc::ptr_eq(&self.consumed, &other.consumed)
    }
}

impl Eq for LiveWebrtcAnswerAdmissionSeal {}

impl fmt::Debug for LiveWebrtcAnswerAdmissionSeal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveWebrtcAnswerAdmissionSeal")
            .field("channel_id", &"[REDACTED]")
            .field("session_id", &"[REDACTED]")
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl LiveWebrtcAnswerAdmissionSeal {
    /// Runtime-only bridge from a matching admitted generated effect.
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_admission(channel_id: LiveChannelId, session_id: SessionId) -> Self {
        Self {
            channel_id,
            session_id,
            consumed: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn consume_for(
        &self,
        channel_id: &LiveChannelId,
        session_id: &SessionId,
    ) -> Result<(), LiveWebrtcAdmissionSealError> {
        if self.channel_id != *channel_id || self.session_id != *session_id {
            return Err(LiveWebrtcAdmissionSealError::BindingMismatch);
        }
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| LiveWebrtcAdmissionSealError::AlreadyConsumed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LiveWebrtcAdmissionSealError {
    #[error("live WebRTC answer admission does not match the exact channel and session")]
    BindingMismatch,
    #[error("live WebRTC answer admission was already consumed")]
    AlreadyConsumed,
}

impl LiveWebrtcAdmissionSealError {
    #[must_use]
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::BindingMismatch => "binding_mismatch",
            Self::AlreadyConsumed => "already_consumed",
        }
    }
}

/// Exact authority tuple that fences provider-side physical transport custody.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ProviderWebrtcBinding {
    channel_id: LiveChannelId,
    session_id: SessionId,
    runtime_generation: LiveRuntimeBindingGeneration,
    runtime_fence: LiveRuntimeBindingFence,
}

/// Opaque one-use evidence that the admitted answer was published, its
/// provider sideband was connected, and the exact canonical seed cursor was
/// acknowledged when the seed was non-empty.
#[derive(Clone)]
pub struct ProviderWebrtcBoundReadyReceipt {
    binding: ProviderWebrtcBinding,
    canonical_seed_cursor: u64,
    consumed: Arc<AtomicBool>,
}

/// Provider-owned one-shot work that runs after answer publication and
/// acknowledges the exact canonical seed over the already-connected
/// sideband. The provider-neutral wrapper below owns the binding and is the
/// only component that can turn the returned cursor into bound-ready
/// evidence.
#[doc(hidden)]
#[async_trait]
pub trait ProviderWebrtcPendingBoundReadyResolver: Send {
    async fn resolve(self: Box<Self>) -> Result<u64, ProviderWebrtcBrokerError>;
}

/// Opaque pending bound-ready custody retained until the surface confirms
/// that the SDP answer was published. It is intentionally non-Clone: reject
/// or drop discards the resolver without reading provider readiness or
/// seeding canonical context.
#[doc(hidden)]
pub struct ProviderWebrtcPendingBoundReadySeal {
    binding: ProviderWebrtcBinding,
    resolver: Box<dyn ProviderWebrtcPendingBoundReadyResolver>,
}

impl fmt::Debug for ProviderWebrtcPendingBoundReadySeal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderWebrtcPendingBoundReadySeal")
            .field("binding", &self.binding)
            .field("resolver", &"[OPAQUE]")
            .finish()
    }
}

impl ProviderWebrtcPendingBoundReadySeal {
    /// Resolve provider readiness only after response delivery, then mint the
    /// exact one-use receipt consumed by the generated atomic answer-and-bind
    /// transition.
    #[doc(hidden)]
    pub async fn __resolve_after_answer_delivery(
        self,
    ) -> Result<ProviderWebrtcBoundReadyReceipt, ProviderWebrtcBrokerError> {
        let canonical_seed_cursor = self.resolver.resolve().await?;
        Ok(ProviderWebrtcBoundReadyReceipt::from_seed_ack(
            self.binding,
            canonical_seed_cursor,
        ))
    }
}

impl fmt::Debug for ProviderWebrtcBoundReadyReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderWebrtcBoundReadyReceipt")
            .field("binding", &self.binding)
            .field("canonical_seed_cursor", &self.canonical_seed_cursor)
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl ProviderWebrtcBoundReadyReceipt {
    fn from_seed_ack(binding: ProviderWebrtcBinding, canonical_seed_cursor: u64) -> Self {
        Self {
            binding,
            canonical_seed_cursor,
            consumed: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    pub fn __consume_for_generated_bind(
        &self,
        binding: &ProviderWebrtcBinding,
    ) -> Result<u64, LiveWebrtcAdmissionSealError> {
        if &self.binding != binding {
            return Err(LiveWebrtcAdmissionSealError::BindingMismatch);
        }
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| self.canonical_seed_cursor)
            .map_err(|_| LiveWebrtcAdmissionSealError::AlreadyConsumed)
    }
}

impl ProviderWebrtcBinding {
    #[must_use]
    pub fn new(
        channel_id: LiveChannelId,
        session_id: SessionId,
        runtime_generation: LiveRuntimeBindingGeneration,
        runtime_fence: LiveRuntimeBindingFence,
    ) -> Self {
        Self {
            channel_id,
            session_id,
            runtime_generation,
            runtime_fence,
        }
    }

    #[must_use]
    pub fn channel_id(&self) -> &LiveChannelId {
        &self.channel_id
    }

    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    #[must_use]
    pub const fn runtime_generation(&self) -> LiveRuntimeBindingGeneration {
        self.runtime_generation
    }

    #[must_use]
    pub const fn runtime_fence(&self) -> LiveRuntimeBindingFence {
        self.runtime_fence
    }
}

impl fmt::Debug for ProviderWebrtcBinding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderWebrtcBinding")
            .field("channel_id", &"[REDACTED]")
            .field("session_id", &"[REDACTED]")
            .field("runtime_generation", &"[REDACTED]")
            .field("runtime_fence", &"[REDACTED]")
            .finish()
    }
}

/// Provider-neutral input to the admitted provider signaling broker.
pub struct ProviderWebrtcOffer {
    binding: ProviderWebrtcBinding,
    offer_sdp: String,
}

impl ProviderWebrtcOffer {
    #[cfg(feature = "webrtc")]
    pub(crate) fn new(binding: ProviderWebrtcBinding, offer_sdp: String) -> Self {
        Self { binding, offer_sdp }
    }

    #[must_use]
    pub fn binding(&self) -> &ProviderWebrtcBinding {
        &self.binding
    }

    #[must_use]
    pub fn offer_sdp(&self) -> &str {
        &self.offer_sdp
    }

    /// Consume the admitted provider offer into an answer with pending seed
    /// custody. No bound-ready evidence exists until response delivery has
    /// been accepted and the provider resolver acknowledges the exact seed.
    #[must_use]
    pub fn into_pending_bound_ready_answer(
        self,
        answer_sdp: String,
        sideband: Arc<dyn ProviderWebrtcSidebandSession>,
        resolver: Box<dyn ProviderWebrtcPendingBoundReadyResolver>,
    ) -> ProviderWebrtcBrokerAnswer {
        ProviderWebrtcBrokerAnswer {
            answer_sdp,
            sideband,
            pending_bound_ready: ProviderWebrtcPendingBoundReadySeal {
                binding: self.binding,
                resolver,
            },
        }
    }
}

impl fmt::Debug for ProviderWebrtcOffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderWebrtcOffer")
            .field("binding", &self.binding)
            .field("offer_sdp", &"[REDACTED]")
            .finish()
    }
}

/// Safe failure classes exposed by a provider signaling broker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderWebrtcBrokerError {
    #[error("provider WebRTC signaling is unavailable")]
    Unavailable,
    #[error("provider rejected the WebRTC signaling request")]
    Rejected,
    #[error("provider WebRTC signaling protocol drifted")]
    ProtocolDrift,
}

/// Opaque provider delegation identity. It is round-tripped to the provider
/// adapter but is never a Meerkat authority or diagnostic value.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LiveSidebandDelegationRef {
    provider_adapter_key: String,
    provider_delegation_id: String,
}

impl LiveSidebandDelegationRef {
    /// Minted only by a provider adapter while lowering a private event.
    #[doc(hidden)]
    #[must_use]
    pub fn __from_provider_observation(
        provider_adapter_key: String,
        provider_delegation_id: String,
    ) -> Option<Self> {
        (!provider_adapter_key.trim().is_empty() && !provider_delegation_id.trim().is_empty())
            .then_some(Self {
                provider_adapter_key,
                provider_delegation_id,
            })
    }

    /// Borrow only for the provider adapter that must round-trip the opaque
    /// identity. Callers must not interpret or log this value.
    #[doc(hidden)]
    #[must_use]
    pub fn __provider_opaque_value(&self) -> &str {
        &self.provider_adapter_key
    }

    /// Stable sanitized adapter-local key for generated correlation joins.
    /// The opaque provider delegation identifier remains inaccessible.
    #[must_use]
    pub fn adapter_key(&self) -> &str {
        &self.provider_adapter_key
    }

    /// Exact comparison used only when generated release authority is sealed.
    ///
    /// Generated correlation carries this stable adapter-local key, not the
    /// private provider identifier. The adapter retains the provider value
    /// separately and resolves it only after the local key has been sealed.
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __matches_adapter_key(&self, expected: &str) -> bool {
        self.provider_adapter_key == expected
    }
}

impl fmt::Debug for LiveSidebandDelegationRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LiveSidebandDelegationRef([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LiveSidebandTranscriptItemRef {
    provider_adapter_key: String,
    provider_item_id: String,
}

impl LiveSidebandTranscriptItemRef {
    #[doc(hidden)]
    #[must_use]
    pub fn __from_provider_observation(
        provider_adapter_key: String,
        provider_item_id: String,
    ) -> Option<Self> {
        (!provider_adapter_key.trim().is_empty() && !provider_item_id.trim().is_empty()).then_some(
            Self {
                provider_adapter_key,
                provider_item_id,
            },
        )
    }

    #[must_use]
    pub fn adapter_key(&self) -> &str {
        &self.provider_adapter_key
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __provider_opaque_value(&self) -> &str {
        &self.provider_item_id
    }
}

impl fmt::Debug for LiveSidebandTranscriptItemRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LiveSidebandTranscriptItemRef([REDACTED])")
    }
}

/// Channel-incarnation-qualified equality key passed to generated live-turn
/// authority. The provider-local turn ref may restart at `turn:1` whenever a
/// replacement adapter is created, so it is never globally canonical by
/// itself. This codec is injective over `(LiveChannelId, local_ref)` and is
/// deliberately write-only: shared runtime code compares the opaque result
/// and never parses provider meaning back out of it.
#[derive(Clone, PartialEq, Eq, Hash)]
struct LiveProviderTurnCorrelationKey(String);

impl LiveProviderTurnCorrelationKey {
    fn from_channel_and_local_ref(
        channel_id: &LiveChannelId,
        provider_adapter_local_key: String,
    ) -> Option<Self> {
        let channel = channel_id.as_str();
        (!channel.trim().is_empty() && !provider_adapter_local_key.trim().is_empty()).then(|| {
            Self(format!(
                "live-turn-v1:{}:{channel}{provider_adapter_local_key}",
                channel.len()
            ))
        })
    }

    fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LiveSidebandTurnRef {
    provider_correlation_key: LiveProviderTurnCorrelationKey,
    provider_turn_id: String,
}

impl LiveSidebandTurnRef {
    #[doc(hidden)]
    #[must_use]
    pub fn __from_provider_observation(
        channel_id: &LiveChannelId,
        provider_adapter_local_key: String,
        provider_turn_id: String,
    ) -> Option<Self> {
        if provider_turn_id.trim().is_empty() {
            return None;
        }
        Some(Self {
            provider_correlation_key: LiveProviderTurnCorrelationKey::from_channel_and_local_ref(
                channel_id,
                provider_adapter_local_key,
            )?,
            provider_turn_id,
        })
    }

    /// Stable channel-incarnation-qualified key for generated correlation
    /// joins. Provider-local refs are never exposed as global identity.
    #[must_use]
    pub fn adapter_key(&self) -> &str {
        self.provider_correlation_key.as_str()
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __provider_opaque_value(&self) -> &str {
        &self.provider_turn_id
    }
}

impl fmt::Debug for LiveSidebandTurnRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LiveSidebandTurnRef([REDACTED])")
    }
}

/// Provider-observed conversational role for one exact turn lifecycle.
/// Unknown values remain typed and cannot be projected as user or assistant
/// transcript authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSidebandTurnRole {
    User,
    Assistant,
    Unknown,
}

/// Opaque identity of one machine-authorized append attempt.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct LiveSidebandAppendAttempt(String);

impl LiveSidebandAppendAttempt {
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_append_id(append_id: String) -> Option<Self> {
        (!append_id.trim().is_empty()).then_some(Self(append_id))
    }
}

impl fmt::Debug for LiveSidebandAppendAttempt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("LiveSidebandAppendAttempt([REDACTED])")
    }
}

/// Non-forgeable append authority. No public constructor exists. The generated
/// machine bridge will be the only production minter once append authority is
/// added to the machine schema.
#[derive(Clone)]
pub struct LiveSidebandAppendAuthority {
    binding: ProviderWebrtcBinding,
    attempt: LiveSidebandAppendAttempt,
    cursor: u64,
    consumed: Arc<AtomicBool>,
}

impl fmt::Debug for LiveSidebandAppendAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSidebandAppendAuthority")
            .field("binding", &self.binding)
            .field("attempt", &self.attempt)
            .field("cursor", &"[REDACTED]")
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl LiveSidebandAppendAuthority {
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_authority(
        binding: ProviderWebrtcBinding,
        append_id: String,
        cursor: u64,
    ) -> Option<Self> {
        Some(Self {
            binding,
            attempt: LiveSidebandAppendAttempt::__from_generated_append_id(append_id)?,
            cursor,
            consumed: Arc::new(AtomicBool::new(false)),
        })
    }

    fn consume_once(&self) -> Result<(), LiveSidebandCommandError> {
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| LiveSidebandCommandError::AuthorityAlreadyConsumed)
    }
}

/// Non-forgeable release authority for executor result context. It remains
/// distinct from ordinary context append so a caller cannot publish a result
/// before generated disposition authority releases it.
#[derive(Clone)]
pub struct LiveSidebandReleaseAuthority {
    binding: ProviderWebrtcBinding,
    attempt: LiveSidebandAppendAttempt,
    disposition: LiveResultDisposition,
    _content_digest: String,
    consumed: Arc<AtomicBool>,
}

impl fmt::Debug for LiveSidebandReleaseAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSidebandReleaseAuthority")
            .field("binding", &self.binding)
            .field("attempt", &self.attempt)
            .field("disposition", &self.disposition)
            .field("content_digest", &"[REDACTED]")
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl LiveSidebandReleaseAuthority {
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_result_authority(
        binding: ProviderWebrtcBinding,
        delivery_id: String,
        disposition: LiveResultDisposition,
        content_digest: String,
    ) -> Option<Self> {
        if content_digest.trim().is_empty() {
            return None;
        }
        Some(Self {
            binding,
            attempt: LiveSidebandAppendAttempt::__from_generated_append_id(format!(
                "result:{delivery_id}"
            ))?,
            disposition,
            _content_digest: content_digest,
            consumed: Arc::new(AtomicBool::new(false)),
        })
    }

    fn consume_once(&self) -> Result<(), LiveSidebandCommandError> {
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| LiveSidebandCommandError::AuthorityAlreadyConsumed)
    }

    #[cfg(test)]
    fn from_test_machine(
        binding: ProviderWebrtcBinding,
        attempt: u64,
        disposition: LiveResultDisposition,
    ) -> Self {
        Self {
            binding,
            attempt: LiveSidebandAppendAttempt(attempt.to_string()),
            disposition,
            _content_digest: "test-content-digest".to_string(),
            consumed: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Non-forgeable authority for one templated executor-state narration bound
/// to an exact delegation. It is distinct from result release: it carries no
/// result digest and can never publish executor output as a result.
#[derive(Clone)]
pub struct LiveSidebandNarrationAuthority {
    binding: ProviderWebrtcBinding,
    attempt: LiveSidebandAppendAttempt,
    consumed: Arc<AtomicBool>,
    /// The narration ends its delegation without a result (its work failed
    /// or could not start): the provider session stops naming the
    /// delegation as still running.
    ends_delegation: bool,
}

impl fmt::Debug for LiveSidebandNarrationAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSidebandNarrationAuthority")
            .field("binding", &self.binding)
            .field("attempt", &self.attempt)
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl LiveSidebandNarrationAuthority {
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_narration_authority(
        binding: ProviderWebrtcBinding,
        narration_id: String,
    ) -> Option<Self> {
        Some(Self {
            binding,
            attempt: LiveSidebandAppendAttempt::__from_generated_append_id(format!(
                "narration:{narration_id}"
            ))?,
            consumed: Arc::new(AtomicBool::new(false)),
            ends_delegation: false,
        })
    }

    /// Mark the narration as ending its delegation without a result. Set
    /// only by the generated narration authority, from its typed kind.
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __ending_the_delegation(mut self) -> Self {
        self.ends_delegation = true;
        self
    }

    fn consume_once(&self) -> Result<(), LiveSidebandCommandError> {
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| LiveSidebandCommandError::AuthorityAlreadyConsumed)
    }
}

/// Non-forgeable authority for one finished-pending notice: an exact
/// delegation's work has finished while its result has not been delivered
/// (the channel's one result slot is held by another result, or the delivery
/// waits for the channel's summary acknowledgement, for example).
/// It carries no text and is never spoken, and it is built only from the
/// generated narration authority of that kind, bound to the delegation that
/// authority was checked against.
#[derive(Clone)]
pub struct LiveSidebandFinishedNoticeAuthority {
    binding: ProviderWebrtcBinding,
    attempt: LiveSidebandAppendAttempt,
    delegation: LiveSidebandDelegationRef,
    consumed: Arc<AtomicBool>,
}

impl fmt::Debug for LiveSidebandFinishedNoticeAuthority {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSidebandFinishedNoticeAuthority")
            .field("binding", &self.binding)
            .field("attempt", &self.attempt)
            .field("delegation", &self.delegation)
            .field("consumed", &self.consumed.load(Ordering::Relaxed))
            .finish()
    }
}

impl LiveSidebandFinishedNoticeAuthority {
    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[doc(hidden)]
    #[must_use]
    pub fn __from_generated_finished_notice_authority(
        binding: ProviderWebrtcBinding,
        narration_id: String,
        delegation: LiveSidebandDelegationRef,
    ) -> Option<Self> {
        Some(Self {
            binding,
            attempt: LiveSidebandAppendAttempt::__from_generated_append_id(format!(
                "narration:{narration_id}"
            ))?,
            delegation,
            consumed: Arc::new(AtomicBool::new(false)),
        })
    }

    fn consume_once(&self) -> Result<(), LiveSidebandCommandError> {
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| LiveSidebandCommandError::AuthorityAlreadyConsumed)
    }
}

/// A templated narration sentence that introduces a delegation's result and
/// travels inside that result's release instead of as its own append
/// ([`LiveSidebandCommand::announced_by`]). Sent separately, "Finished ...
/// The result follows." sat committed at the provider for the round trip of
/// its own acknowledgement before the result was released, and the voice
/// answered in that gap with an invented value (Turbo S S101: "Two." for a
/// "0" result). Built only by consuming a generated narration authority, so
/// the sentence is still machine-authorized narration, never result text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSidebandAnnouncement {
    text: String,
}

impl LiveSidebandAnnouncement {
    /// Consume `authority` (one-shot, exactly as
    /// [`LiveSidebandCommand::narrate_delegation`] would) for an announcement
    /// carried by a result release.
    pub fn from_narration(
        authority: LiveSidebandNarrationAuthority,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        Ok(Self { text })
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

/// When a quiet (thinking-lane) context append may reach the provider
/// ([`LiveSidebandCommand::quiet_append_timing`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LiveQuietAppendTiming {
    /// As soon as the provider adapter can send it.
    Immediate,
    /// Never inside a voiced model response: an adapter that observes the
    /// model's output holds the append while the response is audible and
    /// sends it, in append order, once the response has ended; with the
    /// model silent it goes at once. Text typed in the chat during a call
    /// is such context: landing inside a response, the response can absorb
    /// it and later answers lack it.
    AfterVoicedResponse,
}

#[derive(PartialEq, Eq)]
enum LiveSidebandCommandKind {
    AppendThinking {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
        timing: LiveQuietAppendTiming,
    },
    AppendInstructions {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
        /// Byte offset in `text` where the framed knowledge starts; the
        /// provider adapter starts a new wire fragment there so the framing
        /// preface never shares a fragment with what it frames. Zero when
        /// the text has no preface.
        seam: usize,
    },
    AppendSession {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
    },
    ReleaseDelegation {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
        disposition: LiveResultDisposition,
        text: String,
        /// See [`LiveSidebandCommand::awaiting_peer_replies`].
        awaiting_peer_replies: Vec<String>,
        /// See [`LiveSidebandCommand::announced_by`].
        announcement: Option<String>,
    },
    NarrateDelegation {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
        text: String,
        ends_delegation: bool,
    },
    NoteDelegationFinished {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
    },
}

/// A command that has already consumed one machine-minted authority. Its kind
/// and payload are private, so public enum construction cannot bypass the
/// authority-consuming constructors.
#[derive(PartialEq, Eq)]
pub struct LiveSidebandCommand {
    kind: LiveSidebandCommandKind,
}

/// Read-only provider adapter decomposition. Constructing this carrier cannot
/// create a sendable [`LiveSidebandCommand`]; only consuming an already
/// authorized command can produce it for provider lowering.
#[doc(hidden)]
pub enum LiveSidebandProviderCommand {
    AppendThinkingContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
    },
    AppendInstructionsContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
        /// See [`LiveSidebandCommandKind::AppendInstructions::seam`].
        seam: usize,
    },
    AppendSessionContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        cursor: u64,
        text: String,
    },
    ReleaseDelegationContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
        disposition: LiveResultDisposition,
        text: String,
        /// Members the delegated work asked and whose answers have not
        /// arrived (see [`LiveSidebandCommand::awaiting_peer_replies`]).
        awaiting_peer_replies: Vec<String>,
        /// Narration that introduces the result, delivered in the result's
        /// own provider event, ahead of the result text (see
        /// [`LiveSidebandCommand::announced_by`]).
        announcement: Option<String>,
    },
    /// Templated executor-state narration for one exact delegation. It is
    /// lowered like a delegation-scoped commentary append and never carries
    /// a result disposition.
    NarrateDelegationContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
        text: String,
        /// The narration ends the delegation without a result.
        ends_delegation: bool,
    },
    /// One exact delegation's work finished while its result has not been
    /// released. The provider adapter tells its session so on a quiet lane,
    /// bound to the delegation; it carries no text and no result.
    NoteDelegationFinishedContext {
        binding: ProviderWebrtcBinding,
        attempt: LiveSidebandAppendAttempt,
        delegation: LiveSidebandDelegationRef,
    },
}

impl fmt::Debug for LiveSidebandCommand {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &self.kind {
            LiveSidebandCommandKind::AppendThinking { .. } => "append_thinking_context",
            LiveSidebandCommandKind::AppendInstructions { .. } => "append_instructions_context",
            LiveSidebandCommandKind::AppendSession { .. } => "append_session_context",
            LiveSidebandCommandKind::ReleaseDelegation { .. } => "release_delegation_context",
            LiveSidebandCommandKind::NarrateDelegation { .. } => "narrate_delegation_context",
            LiveSidebandCommandKind::NoteDelegationFinished { .. } => {
                "note_delegation_finished_context"
            }
        };
        formatter
            .debug_struct("LiveSidebandCommand")
            .field("kind", &kind)
            .field("payload", &"[REDACTED]")
            .finish()
    }
}

impl LiveSidebandCommand {
    /// Quiet factual context, never speakable commentary or trusted instructions.
    pub fn append_thinking_context(
        authority: LiveSidebandAppendAuthority,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        Self::quiet_context(authority, text, LiveQuietAppendTiming::Immediate)
    }

    /// Quiet text-chat context (rows the user typed and read in the chat
    /// during the call): the thinking lane like
    /// [`Self::append_thinking_context`], held while the model's response is
    /// audible ([`LiveQuietAppendTiming::AfterVoicedResponse`]).
    pub fn append_text_chat_context(
        authority: LiveSidebandAppendAuthority,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        Self::quiet_context(authority, text, LiveQuietAppendTiming::AfterVoicedResponse)
    }

    fn quiet_context(
        authority: LiveSidebandAppendAuthority,
        text: impl Into<String>,
        timing: LiveQuietAppendTiming,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        Ok(Self {
            kind: LiveSidebandCommandKind::AppendThinking {
                binding: authority.binding,
                attempt: authority.attempt,
                cursor: authority.cursor,
                text,
                timing,
            },
        })
    }

    /// Trusted knowledge for the provider's instructions lane (the historical
    /// bootstrap summary). Consumes the same generated append authority.
    pub fn append_instructions_context(
        authority: LiveSidebandAppendAuthority,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        Ok(Self {
            kind: LiveSidebandCommandKind::AppendInstructions {
                binding: authority.binding,
                attempt: authority.attempt,
                cursor: authority.cursor,
                text,
                seam: 0,
            },
        })
    }

    /// Trusted knowledge behind a framing preface. The wire text is
    /// `framing`, a newline, then `body`; the seam after the newline makes
    /// the provider adapter start `body` in its own fragment, so the framing
    /// is acknowledged alone and the knowledge arrives intact.
    pub fn append_framed_instructions_context(
        authority: LiveSidebandAppendAuthority,
        framing: &str,
        body: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let framing = require_sideband_text(framing.to_owned())?;
        let body = require_sideband_text(body)?;
        authority.consume_once()?;
        let text = format!("{framing}\n{body}");
        let seam = framing.len() + 1;
        Ok(Self {
            kind: LiveSidebandCommandKind::AppendInstructions {
                binding: authority.binding,
                attempt: authority.attempt,
                cursor: authority.cursor,
                text,
                seam,
            },
        })
    }

    pub fn append_session_context(
        authority: LiveSidebandAppendAuthority,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        Ok(Self {
            kind: LiveSidebandCommandKind::AppendSession {
                binding: authority.binding,
                attempt: authority.attempt,
                cursor: authority.cursor,
                text,
            },
        })
    }

    pub fn release_delegation_context(
        authority: LiveSidebandReleaseAuthority,
        delegation: LiveSidebandDelegationRef,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        let LiveSidebandReleaseAuthority {
            binding,
            attempt,
            disposition,
            _content_digest: _,
            consumed: _,
        } = authority;
        Ok(Self {
            kind: LiveSidebandCommandKind::ReleaseDelegation {
                binding,
                attempt,
                delegation,
                disposition,
                text,
                awaiting_peer_replies: Vec::new(),
                announcement: None,
            },
        })
    }

    /// Mark a result release with the members its delegated work asked and
    /// whose answers have not arrived: outbound peer requests the worker's
    /// session sent with no terminal response committed. The result then
    /// reports only that they were asked, so the provider is told their
    /// answers are still pending ahead of it. Display labels only, never
    /// authority; a non-release command is returned unchanged.
    #[must_use]
    pub fn awaiting_peer_replies(mut self, peers: Vec<String>) -> Self {
        if let LiveSidebandCommandKind::ReleaseDelegation {
            awaiting_peer_replies,
            ..
        } = &mut self.kind
        {
            *awaiting_peer_replies = peers;
        }
        self
    }

    /// Carry the narration that introduces this result inside the result's
    /// release, so the provider receives the announcement and the result in
    /// one event and never holds the announcement without its result. A
    /// non-release command is returned unchanged.
    #[must_use]
    pub fn announced_by(mut self, announcement: LiveSidebandAnnouncement) -> Self {
        if let LiveSidebandCommandKind::ReleaseDelegation {
            announcement: slot, ..
        } = &mut self.kind
        {
            *slot = Some(announcement.text);
        }
        self
    }

    /// Templated executor-state narration for one exact delegation. Consumes
    /// the generated narration authority; it cannot carry a result.
    pub fn narrate_delegation(
        authority: LiveSidebandNarrationAuthority,
        delegation: LiveSidebandDelegationRef,
        text: impl Into<String>,
    ) -> Result<Self, LiveSidebandCommandError> {
        let text = require_sideband_text(text)?;
        authority.consume_once()?;
        let LiveSidebandNarrationAuthority {
            binding,
            attempt,
            consumed: _,
            ends_delegation,
        } = authority;
        Ok(Self {
            kind: LiveSidebandCommandKind::NarrateDelegation {
                binding,
                attempt,
                delegation,
                text,
                ends_delegation,
            },
        })
    }

    /// Tell the provider session that the delegation the authority was
    /// checked against finished its work while its result has not been
    /// delivered. Consumes the generated finished-notice authority; the
    /// command carries no text, no result, and is not spoken.
    pub fn note_delegation_finished(
        authority: LiveSidebandFinishedNoticeAuthority,
    ) -> Result<Self, LiveSidebandCommandError> {
        authority.consume_once()?;
        let LiveSidebandFinishedNoticeAuthority {
            binding,
            attempt,
            delegation,
            consumed: _,
        } = authority;
        Ok(Self {
            kind: LiveSidebandCommandKind::NoteDelegationFinished {
                binding,
                attempt,
                delegation,
            },
        })
    }

    /// Commentary, delegation results, and delegation narration are spoken
    /// aloud by the provider; thinking and instructions appends are quiet.
    /// Whether this command releases a delegation's result (not a
    /// narration or a context append): its acknowledgement is the moment
    /// the provider holds the result.
    #[must_use]
    pub fn is_result_release(&self) -> bool {
        matches!(self.kind, LiveSidebandCommandKind::ReleaseDelegation { .. })
    }

    #[must_use]
    pub fn is_spoken(&self) -> bool {
        matches!(
            self.kind,
            LiveSidebandCommandKind::AppendSession { .. }
                | LiveSidebandCommandKind::ReleaseDelegation { .. }
                | LiveSidebandCommandKind::NarrateDelegation { .. }
        )
    }

    #[must_use]
    pub fn binding(&self) -> &ProviderWebrtcBinding {
        match &self.kind {
            LiveSidebandCommandKind::AppendThinking { binding, .. }
            | LiveSidebandCommandKind::AppendInstructions { binding, .. }
            | LiveSidebandCommandKind::AppendSession { binding, .. }
            | LiveSidebandCommandKind::ReleaseDelegation { binding, .. }
            | LiveSidebandCommandKind::NarrateDelegation { binding, .. }
            | LiveSidebandCommandKind::NoteDelegationFinished { binding, .. } => binding,
        }
    }

    #[must_use]
    pub fn attempt(&self) -> LiveSidebandAppendAttempt {
        match &self.kind {
            LiveSidebandCommandKind::AppendThinking { attempt, .. }
            | LiveSidebandCommandKind::AppendInstructions { attempt, .. }
            | LiveSidebandCommandKind::AppendSession { attempt, .. }
            | LiveSidebandCommandKind::ReleaseDelegation { attempt, .. }
            | LiveSidebandCommandKind::NarrateDelegation { attempt, .. }
            | LiveSidebandCommandKind::NoteDelegationFinished { attempt, .. } => attempt.clone(),
        }
    }

    /// When a quiet (thinking-lane) context append may reach the provider;
    /// `None` for every other command. Read it before
    /// [`Self::__into_provider_command`], which carries the lane and text.
    #[must_use]
    pub fn quiet_append_timing(&self) -> Option<LiveQuietAppendTiming> {
        match &self.kind {
            LiveSidebandCommandKind::AppendThinking { timing, .. } => Some(*timing),
            LiveSidebandCommandKind::AppendInstructions { .. }
            | LiveSidebandCommandKind::AppendSession { .. }
            | LiveSidebandCommandKind::ReleaseDelegation { .. }
            | LiveSidebandCommandKind::NarrateDelegation { .. }
            | LiveSidebandCommandKind::NoteDelegationFinished { .. } => None,
        }
    }

    /// Consume this authorized command into a provider-readable carrier. The
    /// returned enum is not accepted by the sideband send API and therefore
    /// cannot be used to forge a command in the opposite direction.
    #[doc(hidden)]
    #[must_use]
    pub fn __into_provider_command(self) -> LiveSidebandProviderCommand {
        match self.kind {
            LiveSidebandCommandKind::AppendThinking {
                binding,
                attempt,
                cursor,
                text,
                timing: _,
            } => LiveSidebandProviderCommand::AppendThinkingContext {
                binding,
                attempt,
                cursor,
                text,
            },
            LiveSidebandCommandKind::AppendInstructions {
                binding,
                attempt,
                cursor,
                text,
                seam,
            } => LiveSidebandProviderCommand::AppendInstructionsContext {
                binding,
                attempt,
                cursor,
                text,
                seam,
            },
            LiveSidebandCommandKind::AppendSession {
                binding,
                attempt,
                cursor,
                text,
            } => LiveSidebandProviderCommand::AppendSessionContext {
                binding,
                attempt,
                cursor,
                text,
            },
            LiveSidebandCommandKind::ReleaseDelegation {
                binding,
                attempt,
                delegation,
                disposition,
                text,
                awaiting_peer_replies,
                announcement,
            } => LiveSidebandProviderCommand::ReleaseDelegationContext {
                binding,
                attempt,
                delegation,
                disposition,
                text,
                awaiting_peer_replies,
                announcement,
            },
            LiveSidebandCommandKind::NarrateDelegation {
                binding,
                attempt,
                delegation,
                text,
                ends_delegation,
            } => LiveSidebandProviderCommand::NarrateDelegationContext {
                binding,
                attempt,
                delegation,
                text,
                ends_delegation,
            },
            LiveSidebandCommandKind::NoteDelegationFinished {
                binding,
                attempt,
                delegation,
            } => LiveSidebandProviderCommand::NoteDelegationFinishedContext {
                binding,
                attempt,
                delegation,
            },
        }
    }
}

fn require_sideband_text(text: impl Into<String>) -> Result<String, LiveSidebandCommandError> {
    let text = text.into();
    if text.trim().is_empty() {
        Err(LiveSidebandCommandError::EmptyText)
    } else {
        Ok(text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LiveSidebandCommandError {
    #[error("live sideband context text must not be empty")]
    EmptyText,
    #[error("live sideband command authority was already consumed")]
    AuthorityAlreadyConsumed,
}

/// Outcome of handing one authorized command to the opaque provider session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSidebandCommandDelivery {
    Accepted,
    AmbiguousTerminal,
}

/// Provider input latency telemetry: how far the provider's input processing
/// runs behind the audio it has received, measured on its own reflected input
/// clock. `latest_backlog_ms` was measured when that clock read
/// `measured_at_reflected_clock_ms`; `reflected_input_clock_ms` is the clock
/// now, so a reading whose anchor trails it is visibly stale.
///
/// This is a measurement, never authority: it never becomes a machine input,
/// takes no context ordinal, and nothing in the runtime decides on it. Live
/// degradation remains a machine status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveProviderInputLatency {
    pub latest_backlog_ms: Option<u64>,
    pub measured_at_reflected_clock_ms: Option<u64>,
    pub reflected_input_clock_ms: u64,
}

/// Sanitized provider-neutral observation kind emitted by the sideband actor.
#[derive(Clone, PartialEq, Eq)]
pub enum LiveSidebandObservationKind {
    SessionReady,
    /// The user's speech and audible assistant audio overlap (a barge-in,
    /// either side starting), read from the provider's reflected input and
    /// output audio (#1638). A client
    /// ducks assistant playback on it. Never a channel error.
    UserSpeechOverAssistant,
    /// Ends a [`Self::UserSpeechOverAssistant`]: a client restores playback.
    AssistantPlaybackRestorable,
    /// Provider input-transcript transport detail. This is not canonical user
    /// transcript authority; only an exact user-role turn terminal can emit
    /// the parent-session final.
    UserTranscriptFragment {
        item: LiveSidebandTranscriptItemRef,
        text: String,
    },
    TurnStarted {
        turn: LiveSidebandTurnRef,
        role: LiveSidebandTurnRole,
    },
    /// Noncanonical partial snapshot for one provider turn. Gate0 may inspect
    /// this control fact, but the live adapter must never project it as
    /// assistant authored output until its semantics are qualified.
    TurnSnapshotDelta {
        turn: LiveSidebandTurnRef,
        delta: String,
    },
    TurnFinished {
        turn: LiveSidebandTurnRef,
        role: LiveSidebandTurnRole,
        transcript: String,
    },
    /// The user turn about to finish continues the utterance of
    /// `delegation`, which the provider created while this user's turn was
    /// open (a pause mid-sentence); it is the next user turn with words to
    /// finish before any other client delegation, and from the delegated
    /// words to the end of this turn the positions of the user's transcript
    /// show no gap of more than 2.2 s (an audible pause of up to about
    /// 1.6 s, plus the time the words after it take to say: a position is
    /// where words end). Words positioned after a longer gap are an
    /// ordinary turn. Provider evidence only: steering it into
    /// the delegation's worker requires generated steer authority. Emitted
    /// immediately before the turn's `TurnFinished`.
    UserTurnContinuesDelegation {
        turn: LiveSidebandTurnRef,
        delegation: LiveSidebandDelegationRef,
        /// The continuing turn's transcript, exactly as its `TurnFinished`
        /// reports it.
        transcript: String,
    },
    /// Provider output-transcript transport detail. Canonical assistant text
    /// is emitted only from an exact assistant turn lifecycle, so fragments
    /// cannot become duplicate parent messages.
    AssistantTranscriptFragment {
        item: LiveSidebandTranscriptItemRef,
        text: String,
    },
    DelegationRequested {
        turn: LiveSidebandTurnRef,
        delegation: LiveSidebandDelegationRef,
        /// Provider-final user transcript joined to this exact client
        /// delegation. This remains provider evidence until the canonical
        /// session owner commits it and returns sealed final-input evidence.
        final_transcript: String,
        /// Executor input: every user transcript delta received since the
        /// previous `session.delegation.created` on this channel (or since
        /// open), regardless of assistant output in between. Canonical rows
        /// keep their own segmentation; this is the request the executor
        /// acts on.
        request_transcript: String,
        /// Assistant transcript received in that same window, passed to the
        /// executor as labelled context (what was already answered
        /// natively), never merged into the request. Empty when the
        /// assistant said nothing in the window.
        assistant_context: String,
        /// User rows the live transcript already committed that this
        /// delegation re-presents, in order: the provider finished those user
        /// turns (the model spoke first) before the delegation arrived. When
        /// non-empty, `final_transcript` is their joined text and the canonical
        /// commit verifies these rows instead of appending a new one.
        represented_user_rows: Vec<meerkat_core::RepresentedLiveUserRow>,
    },
    /// A client-context delegation whose provider payload cannot establish a
    /// normalized prose handoff. This is not a Responses function call and
    /// must never be converted into one by the provider-neutral layer.
    DelegationActionableInputUnsupported {
        delegation: LiveSidebandDelegationRef,
    },
    AppendAcknowledged {
        attempt: LiveSidebandAppendAttempt,
    },
    /// The provider failed this exact pending append while closing. Partial
    /// consumption remains unknown: this is neither an ACK nor retry permission.
    AppendRejected {
        attempt: LiveSidebandAppendAttempt,
    },
    AppendDeliveryAmbiguousTerminal {
        attempt: LiveSidebandAppendAttempt,
    },
    UnsupportedProviderEvent,
    /// Non-authoritative provider input latency telemetry. The sideband actor
    /// records it for `live/status` and routes it nowhere else.
    ProviderInputLatency(LiveProviderInputLatency),
}

impl fmt::Debug for LiveSidebandObservationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Self::SessionReady => "session_ready",
            Self::UserSpeechOverAssistant => "user_speech_over_assistant",
            Self::AssistantPlaybackRestorable => "assistant_playback_restorable",
            Self::UserTranscriptFragment { .. } => "user_transcript_fragment",
            Self::TurnStarted { .. } => "turn_started",
            Self::TurnSnapshotDelta { .. } => "turn_snapshot_delta",
            Self::TurnFinished { .. } => "turn_finished",
            Self::UserTurnContinuesDelegation { .. } => "user_turn_continues_delegation",
            Self::AssistantTranscriptFragment { .. } => "assistant_transcript_fragment",
            Self::DelegationRequested { .. } => "delegation_requested",
            Self::DelegationActionableInputUnsupported { .. } => {
                "delegation_actionable_input_unsupported"
            }
            Self::AppendAcknowledged { .. } => "append_acknowledged",
            Self::AppendRejected { .. } => "append_rejected",
            Self::AppendDeliveryAmbiguousTerminal { .. } => "append_delivery_ambiguous_terminal",
            Self::UnsupportedProviderEvent => "unsupported_provider_event",
            Self::ProviderInputLatency(_) => "provider_input_latency",
        };
        formatter
            .debug_struct("LiveSidebandObservationKind")
            .field("kind", &kind)
            .field("payload", &"[REDACTED]")
            .finish()
    }
}

/// One observation fenced to the exact transport binding that produced it.
/// Delayed callbacks from a replaced runtime generation or fence therefore
/// carry their stale identity and cannot be mistaken for current truth.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveSidebandObservation {
    binding: ProviderWebrtcBinding,
    kind: LiveSidebandObservationKind,
}

impl LiveSidebandObservation {
    #[must_use]
    pub fn new(binding: ProviderWebrtcBinding, kind: LiveSidebandObservationKind) -> Self {
        Self { binding, kind }
    }

    #[must_use]
    pub fn binding(&self) -> &ProviderWebrtcBinding {
        &self.binding
    }

    #[must_use]
    pub fn kind(&self) -> &LiveSidebandObservationKind {
        &self.kind
    }

    #[must_use]
    pub fn into_kind(self) -> LiveSidebandObservationKind {
        self.kind
    }
}

impl fmt::Debug for LiveSidebandObservation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LiveSidebandObservation")
            .field("binding", &self.binding)
            .field("kind", &self.kind)
            .finish()
    }
}

/// Provider-owned evidence attached to sideband EOF.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderWebrtcEofEvidence {
    /// The provider owner observed an explicit protocol closure receipt.
    ProviderConfirmed,
    /// Stream absence alone does not prove a provider-confirmed close.
    Unconfirmed,
}

/// Opaque provider sideband session. The answer strategy is its sole physical
/// owner; semantic callers interact only through authorized commands and
/// sanitized observations.
#[async_trait]
pub trait ProviderWebrtcSidebandSession: Send + Sync {
    async fn send_command(
        &self,
        command: LiveSidebandCommand,
    ) -> Result<LiveSidebandCommandDelivery, ProviderWebrtcBrokerError>;

    async fn next_observation(
        &self,
    ) -> Result<Option<LiveSidebandObservation>, ProviderWebrtcBrokerError>;

    /// Evidence for the most recently returned EOF, never for a close request
    /// or a transport error. Implementations without a receipt fail closed.
    fn eof_evidence(&self) -> ProviderWebrtcEofEvidence {
        ProviderWebrtcEofEvidence::Unconfirmed
    }

    /// Mechanical cleanup invoked by the answer strategy. This is not a
    /// semantic context release and therefore carries no release authority.
    async fn close(&self) -> Result<(), ProviderWebrtcBrokerError>;

    /// Whether an owner append on a quiet lane (thinking) is still awaiting
    /// the provider's acknowledgement. Measured against gpt-live-1, such an
    /// append is injected only at an input frame stall and the provider
    /// withholds `session.closed` until then, so a close issued in this
    /// state cannot settle while media flows.
    async fn quiet_append_pending(&self) -> bool {
        false
    }
}

/// Mechanical result of provider answer construction.
pub struct ProviderWebrtcBrokerAnswer {
    answer_sdp: String,
    sideband: Arc<dyn ProviderWebrtcSidebandSession>,
    pending_bound_ready: ProviderWebrtcPendingBoundReadySeal,
}

impl ProviderWebrtcBrokerAnswer {
    #[must_use]
    pub fn into_parts(
        self,
    ) -> (
        String,
        Arc<dyn ProviderWebrtcSidebandSession>,
        ProviderWebrtcPendingBoundReadySeal,
    ) {
        (self.answer_sdp, self.sideband, self.pending_bound_ready)
    }
}

impl fmt::Debug for ProviderWebrtcBrokerAnswer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderWebrtcBrokerAnswer")
            .field("answer_sdp", &"[REDACTED]")
            .field("sideband", &"[OPAQUE]")
            .finish()
    }
}

/// Admitted provider signaling implementation.
///
/// Admission of credentials, provider policy, and model capability happens
/// before this broker is installed. The broker receives transport material
/// only and must not make Meerkat semantic decisions.
#[async_trait]
pub trait ProviderWebrtcBroker: Send + Sync {
    async fn answer(
        &self,
        offer: ProviderWebrtcOffer,
    ) -> Result<ProviderWebrtcBrokerAnswer, ProviderWebrtcBrokerError>;
}

/// Mechanical provider answer or cleanup failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderWebrtcSignalingError {
    #[error("provider WebRTC broker failed")]
    Broker(ProviderWebrtcBrokerError),
    #[error("provider WebRTC broker returned an empty SDP answer")]
    EmptyAnswer,
    #[error("provider WebRTC sideband cleanup failed")]
    SidebandClose(ProviderWebrtcBrokerError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::Notify;

    struct ControlledPendingResolver {
        calls: Arc<AtomicUsize>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        result: Result<u64, ProviderWebrtcBrokerError>,
    }

    #[async_trait]
    impl ProviderWebrtcPendingBoundReadyResolver for ControlledPendingResolver {
        async fn resolve(self: Box<Self>) -> Result<u64, ProviderWebrtcBrokerError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.started.notify_one();
            self.release.notified().await;
            self.result
        }
    }

    fn pending_seal(
        binding: ProviderWebrtcBinding,
        calls: Arc<AtomicUsize>,
        started: Arc<Notify>,
        release: Arc<Notify>,
        result: Result<u64, ProviderWebrtcBrokerError>,
    ) -> ProviderWebrtcPendingBoundReadySeal {
        ProviderWebrtcPendingBoundReadySeal {
            binding,
            resolver: Box::new(ControlledPendingResolver {
                calls,
                started,
                release,
                result,
            }),
        }
    }

    fn binding() -> ProviderWebrtcBinding {
        ProviderWebrtcBinding::new(
            LiveChannelId::new("result-context-channel"),
            SessionId::new(),
            LiveRuntimeBindingGeneration::new(3),
            LiveRuntimeBindingFence::new(5),
        )
    }

    #[tokio::test]
    async fn pending_bound_ready_is_inert_until_explicit_delivery_resolution() {
        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let expected = binding();
        let pending = pending_seal(
            expected.clone(),
            Arc::clone(&calls),
            Arc::clone(&started),
            Arc::clone(&release),
            Ok(41),
        );

        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let mut resolution = tokio::spawn(pending.__resolve_after_answer_delivery());
        started.notified().await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut resolution)
                .await
                .is_err()
        );
        release.notify_one();
        let resolved = resolution.await.expect("resolution task");

        // The receipt is consumable only through the generated-authority
        // bridge; without that feature the test still requires resolution.
        #[cfg(not(feature = "__meerkat-generated-authority-bridge"))]
        assert!(resolved.is_ok(), "pending seed resolves");
        #[cfg(feature = "__meerkat-generated-authority-bridge")]
        assert_eq!(
            resolved
                .expect("pending seed resolves")
                .__consume_for_generated_bind(&expected)
                .expect("exact binding consumes receipt"),
            41
        );
    }

    #[tokio::test]
    async fn dropping_pending_bound_ready_never_runs_seed_work() {
        let calls = Arc::new(AtomicUsize::new(0));
        let pending = pending_seal(
            binding(),
            Arc::clone(&calls),
            Arc::new(Notify::new()),
            Arc::new(Notify::new()),
            Ok(9),
        );
        drop(pending);
        tokio::task::yield_now().await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn failed_pending_seed_mints_no_bound_ready_receipt() {
        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let pending = pending_seal(
            binding(),
            Arc::clone(&calls),
            Arc::clone(&started),
            Arc::clone(&release),
            Err(ProviderWebrtcBrokerError::ProtocolDrift),
        );
        let resolution = tokio::spawn(pending.__resolve_after_answer_delivery());
        started.notified().await;
        release.notify_one();
        assert!(matches!(
            resolution.await.expect("resolution task"),
            Err(ProviderWebrtcBrokerError::ProtocolDrift)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "__meerkat-generated-authority-bridge")]
    #[tokio::test]
    async fn bound_ready_receipt_rejects_wrong_binding_and_preserves_exact_consumption() {
        let expected = binding();
        let wrong = ProviderWebrtcBinding::new(
            LiveChannelId::new("wrong-channel"),
            expected.session_id().clone(),
            expected.runtime_generation(),
            expected.runtime_fence(),
        );
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let pending = pending_seal(
            expected.clone(),
            Arc::new(AtomicUsize::new(0)),
            Arc::clone(&started),
            Arc::clone(&release),
            Ok(73),
        );
        let resolution = tokio::spawn(pending.__resolve_after_answer_delivery());
        started.notified().await;
        release.notify_one();
        let receipt = resolution
            .await
            .expect("resolution task")
            .expect("seed acknowledgement");
        assert_eq!(
            receipt.__consume_for_generated_bind(&wrong),
            Err(LiveWebrtcAdmissionSealError::BindingMismatch)
        );
        assert_eq!(
            receipt
                .__consume_for_generated_bind(&expected)
                .expect("failed wrong-binding attempt does not consume exact receipt"),
            73
        );
    }

    #[test]
    fn provider_turn_correlation_key_is_namespaced_by_channel_incarnation() {
        let channel_a = LiveChannelId::new("channel-a");
        let channel_b = LiveChannelId::new("channel-b");
        let turn_a = LiveSidebandTurnRef::__from_provider_observation(
            &channel_a,
            "turn:1".to_string(),
            "private-provider-turn-a".to_string(),
        )
        .expect("channel A turn ref");
        let turn_b = LiveSidebandTurnRef::__from_provider_observation(
            &channel_b,
            "turn:1".to_string(),
            "private-provider-turn-b".to_string(),
        )
        .expect("channel B turn ref");

        assert_ne!(turn_a.adapter_key(), turn_b.adapter_key());
        assert!(!format!("{turn_a:?}").contains("private-provider-turn-a"));
        assert!(!format!("{turn_a:?}").contains(channel_a.as_str()));
    }

    #[test]
    fn thinking_context_is_quiet_typed_and_consumes_exact_append_authority_once() {
        let expected = binding();
        let authority = LiveSidebandAppendAuthority {
            binding: expected.clone(),
            attempt: LiveSidebandAppendAttempt("historical-prefix".to_string()),
            cursor: 29,
            consumed: Arc::new(AtomicBool::new(false)),
        };
        let duplicate = authority.clone();
        let command =
            LiveSidebandCommand::append_thinking_context(authority, "private historical fact")
                .expect("one quiet context delivery");
        assert_eq!(command.binding(), &expected);
        assert!(!format!("{command:?}").contains("private historical fact"));
        assert_eq!(
            command.quiet_append_timing(),
            Some(LiveQuietAppendTiming::Immediate)
        );
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::AppendThinkingContext { cursor: 29, text, .. }
                if text == "private historical fact"
        ));
        assert_eq!(
            LiveSidebandCommand::append_session_context(duplicate, "cannot switch the lane"),
            Err(LiveSidebandCommandError::AuthorityAlreadyConsumed),
        );
    }

    /// Text-chat context rides the same quiet lane and consumes the same
    /// authority once, timed to wait out a voiced response.
    #[test]
    fn text_chat_context_is_quiet_and_waits_out_a_voiced_response() {
        let authority = LiveSidebandAppendAuthority {
            binding: binding(),
            attempt: LiveSidebandAppendAttempt("text-chat-row".to_string()),
            cursor: 31,
            consumed: Arc::new(AtomicBool::new(false)),
        };
        let duplicate = authority.clone();
        let command = LiveSidebandCommand::append_text_chat_context(authority, "typed row")
            .expect("one quiet text-chat delivery");
        assert_eq!(
            command.quiet_append_timing(),
            Some(LiveQuietAppendTiming::AfterVoicedResponse)
        );
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::AppendThinkingContext { cursor: 31, text, .. }
                if text == "typed row"
        ));
        assert_eq!(
            LiveSidebandCommand::append_text_chat_context(duplicate, "again"),
            Err(LiveSidebandCommandError::AuthorityAlreadyConsumed),
        );
        let voiced = LiveSidebandCommand::append_session_context(
            LiveSidebandAppendAuthority {
                binding: binding(),
                attempt: LiveSidebandAppendAttempt("voiced-row".to_string()),
                cursor: 32,
                consumed: Arc::new(AtomicBool::new(false)),
            },
            "voiced row",
        )
        .expect("one voiced delivery");
        assert_eq!(voiced.quiet_append_timing(), None, "not a quiet append");
    }

    /// A release marked with the members its work asked and whose answers
    /// have not arrived carries exactly those labels to the provider
    /// adapter; any other command ignores the mark.
    #[test]
    fn result_release_carries_the_members_still_owing_a_reply() {
        let authority = LiveSidebandReleaseAuthority::from_test_machine(
            binding(),
            23,
            LiveResultDisposition::DeferredContext,
        );
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "delegation:2".to_string(),
            "provider-delegation-secret".to_string(),
        )
        .expect("opaque provider delegation");
        let command = LiveSidebandCommand::release_delegation_context(
            authority,
            delegation,
            "I asked analyst-pemberton what time it is.",
        )
        .expect("one result-context delivery")
        .awaiting_peer_replies(vec!["analyst-pemberton".to_string()]);
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::ReleaseDelegationContext {
                awaiting_peer_replies,
                ..
            } if awaiting_peer_replies == ["analyst-pemberton"]
        ));
    }

    /// A narration authority marked as ending its delegation (the runtime
    /// marks a Failed narration) carries that through the command to the
    /// provider session; an ordinary narration does not.
    #[test]
    fn a_narration_that_ends_its_delegation_says_so_to_the_provider_session() {
        for ends in [true, false] {
            let delegation = LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:4".to_string(),
                "provider-delegation-secret".to_string(),
            )
            .expect("opaque provider delegation");
            let authority = LiveSidebandNarrationAuthority {
                binding: binding(),
                attempt: LiveSidebandAppendAttempt("narration:operation-4:failed".to_string()),
                consumed: Arc::new(AtomicBool::new(false)),
                ends_delegation: ends,
            };
            let command = LiveSidebandCommand::narrate_delegation(
                authority,
                delegation,
                "Voice request \"x\" could not be completed.",
            )
            .expect("one narration");
            assert!(matches!(
                command.__into_provider_command(),
                LiveSidebandProviderCommand::NarrateDelegationContext { ends_delegation, .. }
                    if ends_delegation == ends
            ));
        }
    }

    /// A finished notice (#1820) is quiet, never a result release and never
    /// a thinking-lane append; it consumes its authority once across clones
    /// and lowers to the provider's finished notice for exactly its
    /// delegation and attempt.
    #[test]
    fn a_finished_notice_is_quiet_one_shot_and_bound_to_its_delegation() {
        let delegation = || {
            LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:4".to_string(),
                "provider-delegation-secret".to_string(),
            )
            .expect("opaque provider delegation")
        };
        let bound = binding();
        let authority = LiveSidebandFinishedNoticeAuthority {
            binding: bound.clone(),
            attempt: LiveSidebandAppendAttempt(
                "narration:operation-4:finished-pending".to_string(),
            ),
            delegation: delegation(),
            consumed: Arc::new(AtomicBool::new(false)),
        };
        let command = LiveSidebandCommand::note_delegation_finished(authority.clone())
            .expect("one finished notice");
        assert_eq!(
            LiveSidebandCommand::note_delegation_finished(authority).err(),
            Some(LiveSidebandCommandError::AuthorityAlreadyConsumed),
            "the authority is one-shot across clones"
        );
        assert!(!command.is_spoken());
        assert!(!command.is_result_release());
        assert!(command.quiet_append_timing().is_none());
        assert!(command.binding() == &bound);
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::NoteDelegationFinishedContext {
                attempt,
                delegation,
                ..
            } if attempt.0 == "narration:operation-4:finished-pending"
                && delegation.adapter_key() == "delegation:4"
        ));
    }

    /// An announcement built from a narration authority rides inside the
    /// result release it introduces (one provider command, so one provider
    /// event), consumes that authority exactly once, and is ignored by any
    /// command that is not a result release.
    #[test]
    fn result_release_carries_its_announcement_in_the_same_command() {
        let narration = |attempt: &str| LiveSidebandNarrationAuthority {
            binding: binding(),
            attempt: LiveSidebandAppendAttempt(attempt.to_string()),
            ends_delegation: false,
            consumed: Arc::new(AtomicBool::new(false)),
        };
        let delegation = || {
            LiveSidebandDelegationRef::__from_provider_observation(
                "delegation:4".to_string(),
                "provider-delegation-secret".to_string(),
            )
            .expect("opaque provider delegation")
        };
        let authority = narration("narration:completed");
        let announcement = LiveSidebandAnnouncement::from_narration(
            authority.clone(),
            "Finished voice request: \"count the files\". The result follows.",
        )
        .expect("announcement");
        assert_eq!(
            LiveSidebandAnnouncement::from_narration(authority, "again").err(),
            Some(LiveSidebandCommandError::AuthorityAlreadyConsumed),
            "the narration authority is one-shot"
        );
        let command = LiveSidebandCommand::release_delegation_context(
            LiveSidebandReleaseAuthority::from_test_machine(
                binding(),
                41,
                LiveResultDisposition::DeferredContext,
            ),
            delegation(),
            "0",
        )
        .expect("one result-context delivery")
        .announced_by(announcement.clone());
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::ReleaseDelegationContext {
                text,
                announcement: Some(announced),
                ..
            } if text == "0"
                && announced == "Finished voice request: \"count the files\". The result follows."
        ));
        let narration_command = LiveSidebandCommand::narrate_delegation(
            narration("narration:other"),
            delegation(),
            "x",
        )
        .expect("narration")
        .announced_by(announcement);
        assert!(matches!(
            narration_command.__into_provider_command(),
            LiveSidebandProviderCommand::NarrateDelegationContext { .. }
        ));
    }

    /// Only a result release is marked as one: its acknowledgement is the
    /// moment the provider holds the delegation's result.
    #[test]
    fn only_a_result_release_is_a_result_release() {
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "delegation:3".to_string(),
            "provider-delegation-secret".to_string(),
        )
        .expect("opaque provider delegation");
        let release = LiveSidebandCommand::release_delegation_context(
            LiveSidebandReleaseAuthority::from_test_machine(
                binding(),
                31,
                LiveResultDisposition::DeferredContext,
            ),
            delegation,
            "the result",
        )
        .expect("one result-context delivery");
        assert!(release.is_result_release());
        let context = LiveSidebandCommand::append_session_context(
            LiveSidebandAppendAuthority {
                binding: binding(),
                attempt: LiveSidebandAppendAttempt("a-context-row".to_string()),
                cursor: 33,
                consumed: Arc::new(AtomicBool::new(false)),
            },
            "a context row",
        )
        .expect("one context append");
        assert!(!context.is_result_release());
    }

    #[test]
    fn result_release_is_context_only_without_canonical_cursor_and_consumes_once() {
        let authority = LiveSidebandReleaseAuthority::from_test_machine(
            binding(),
            17,
            LiveResultDisposition::DeferredContext,
        );
        let duplicate = authority.clone();
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "delegation:1".to_string(),
            "provider-delegation-secret".to_string(),
        )
        .expect("opaque provider delegation");

        let command = LiveSidebandCommand::release_delegation_context(
            authority,
            delegation.clone(),
            "executor result for model context only",
        )
        .expect("one result-context delivery");
        assert!(matches!(
            command.__into_provider_command(),
            LiveSidebandProviderCommand::ReleaseDelegationContext {
                disposition: LiveResultDisposition::DeferredContext,
                text,
                awaiting_peer_replies,
                ..
            } if text == "executor result for model context only" && awaiting_peer_replies.is_empty()
        ));
        assert_eq!(
            LiveSidebandCommand::release_delegation_context(
                duplicate,
                delegation,
                "executor result for model context only",
            ),
            Err(LiveSidebandCommandError::AuthorityAlreadyConsumed)
        );
    }

    #[test]
    fn result_release_debug_redacts_content_digest_and_provider_payload() {
        let authority = LiveSidebandReleaseAuthority::from_test_machine(
            binding(),
            19,
            LiveResultDisposition::OpenTurn,
        );
        let authority_debug = format!("{authority:?}");
        assert!(!authority_debug.contains("test-content-digest"));
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            "delegation:2".to_string(),
            "provider-delegation-secret".to_string(),
        )
        .expect("opaque provider delegation");
        let command = LiveSidebandCommand::release_delegation_context(
            authority,
            delegation,
            "private executor result",
        )
        .expect("one result-context delivery");
        let command_debug = format!("{command:?}");
        assert!(!command_debug.contains("private executor result"));
        assert!(!command_debug.contains("provider-delegation-secret"));
    }
}
