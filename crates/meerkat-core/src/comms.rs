//! Canonical communication API types for Meerkat.
//!
//! This module defines the public contract for comms command, response, and stream
//! controls. It intentionally stays transport-agnostic and keeps names stable for
//! the host and SDK surface migration work.

use crate::event::{AgentEvent, EventEnvelope};
use crate::interaction::{InteractionId, ResponseStatus};
use crate::types::{ContentBlock, HandlingMode};
use futures::Stream;
use serde::{Deserialize, Serialize};
use std::any::Any;
use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

// The attachment types are exported one by one with their first use from
// another crate: the two the delivery marks name, the lines a receiving
// host shows with the most attachments it shows them for, and the sender's
// check with its refusal, which the send tools ask. The text limit the
// check applies stays private: no other crate reads it.
mod attachment;
pub use attachment::{
    MAX_PEER_ATTACHMENTS, PeerAttachment, PeerAttachmentContent, PeerAttachmentsRefusal,
    PeerFileAccess, PeerFileMetadata, PeerFileRefusal, check_peer_attachments, check_peer_files,
    peer_attachment_notice_lines, resolve_peer_file,
};

/// Comms request intent used for all supervisor bridge commands.
///
/// This is auth-exempt at peer ingress so a supervisor can complete the
/// bootstrap handshake before the private trust edge exists. Keep the literal
/// under core ingress authority; transport crates should compare through typed
/// core policy rather than owning a local string exemption.
pub const SUPERVISOR_BRIDGE_INTENT: &str = "supervisor.bridge";

/// A peer wake ask: the params of a request a sender in another process
/// makes when its envelope found nothing listening at a mob member's
/// address.
///
/// A member of a mob listens at its own address only while it is built. The
/// member's mob gives the peers it wired to that member a wake contact: the
/// mob's own identity, which is served whether or not a member is built. The
/// ask goes to that contact and asks the mob to make the member behind
/// `recipient` ready for the envelope `envelope_id`; the sender then hands
/// that envelope to the member's own address. The mob decides from its own
/// state whether the ask's verified signer may wake that member, never from
/// the ask's text, and does not answer an ask it serves.
///
/// The ask is sent under [`SUPERVISOR_BRIDGE_INTENT`]: the mob's identity
/// is a control endpoint, and that intent is the one request such an
/// endpoint admits. It is not a supervisor bridge command (it has no
/// `command` member, and a bridge command has no `ask` member), so a mob
/// that does not know it refuses it as it refuses any request it cannot
/// read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum PeerWakeAsk {
    /// Make the member ready for one envelope.
    PeerWake {
        /// The peer the sender's envelope is addressed to.
        recipient: PeerId,
        /// The id of the envelope the sender hands over once the peer is
        /// ready.
        envelope_id: uuid::Uuid,
    },
}

/// Closed request-intent vocabulary for [`CommsCommandRequest::PeerRequest`].
///
/// This is the canonical, core-owned set of intents a public `peer_request`
/// command may carry. Unknown strings fail at the serde deserialization
/// boundary and cannot fall through to a local match or string default — the
/// closed set is enforced structurally, not by a runtime string comparison.
///
/// The domain envelope [`CommsCommand::PeerRequest`] intentionally keeps a wider
/// open intent space (it also carries mob topology intents such as
/// `mob.peer_added`); this enum is the narrow vocabulary admitted at the public
/// request surface. Surfaces that accept the public comms contract re-import
/// this type so they share the same fail-closed guarantee.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommsPeerRequestIntent {
    #[serde(rename = "supervisor.bridge")]
    SupervisorBridge,
    #[serde(rename = "checksum_token")]
    ChecksumToken,
}

impl CommsPeerRequestIntent {
    /// Stable wire literal for this intent.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::SupervisorBridge => SUPERVISOR_BRIDGE_INTENT,
            Self::ChecksumToken => "checksum_token",
        }
    }
}

impl std::fmt::Display for CommsPeerRequestIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Canonical runtime identity for a peer.
///
/// `PeerId` is the routing key: the router and trust store key by `PeerId`,
/// never by `PeerName`. Two peers may legitimately share a display `PeerName`
/// (per the Wave-B V5 dogma note), but their `PeerId`s never collide — the
/// underlying UUID is globally unique.
///
/// Constructed freshly (`PeerId::new`) for a peer minted locally, parsed
/// from a hyphenated UUID (`PeerId::parse`) when we've been given an identity
/// over the wire, or derived from a 32-byte Ed25519 public key when a transport
/// still authenticates by raw signing key.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PeerId(#[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid);

/// UUIDv5 namespace for deriving [`PeerId`] from an Ed25519 signing pubkey.
///
/// `PeerId` is the canonical runtime routing key: both the router and the
/// trust store index peers by `PeerId`, never by display name. The derivation
/// is a content hash of the 32-byte public key so a given key always resolves
/// to the same `PeerId` across runtimes.
const PEER_ID_ED25519_PUBKEY_NAMESPACE: Uuid =
    Uuid::from_u128(0x6d65_6572_6b61_7450_6565_7249_6430_0001);

impl PeerId {
    /// Mint a new `PeerId` with a fresh UUID v7 (time-ordered).
    pub fn new() -> Self {
        Self(crate::time_compat::new_uuid_v7())
    }

    /// Wrap an existing UUID.
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Parse a hyphenated UUID string into a `PeerId`.
    pub fn parse(s: &str) -> Result<Self, PeerIdError> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|source| PeerIdError::Invalid {
                input: s.to_string(),
                source,
            })
    }

    /// Derive the canonical routing id for a 32-byte Ed25519 public key.
    pub fn from_ed25519_pubkey(pubkey: &[u8; 32]) -> Self {
        Self(uuid_v5_from_bytes(
            &PEER_ID_ED25519_PUBKEY_NAMESPACE,
            pubkey,
        ))
    }

    /// Hyphenated UUID string form.
    pub fn as_str(&self) -> String {
        self.0.to_string()
    }

    /// Borrow the underlying UUID.
    pub const fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

fn uuid_v5_from_bytes(namespace: &Uuid, name: &[u8]) -> Uuid {
    let digest = sha1_digest_bytes(&[namespace.as_bytes(), name]);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn sha1_digest_bytes(parts: &[&[u8]]) -> [u8; 20] {
    let total_len = parts.iter().map(|part| part.len()).sum::<usize>();
    let mut message = Vec::with_capacity(((total_len + 9).div_ceil(64)) * 64);
    for part in parts {
        message.extend_from_slice(part);
    }
    let bit_len = (total_len as u64) * 8;
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    let mut h0 = 0x6745_2301u32;
    let mut h1 = 0xefcd_ab89u32;
    let mut h2 = 0x98ba_dcfeu32;
    let mut h3 = 0x1032_5476u32;
    let mut h4 = 0xc3d2_e1f0u32;

    for chunk in message.chunks_exact(64) {
        let mut schedule = [0u32; 80];
        for (word_index, word) in schedule.iter_mut().take(16).enumerate() {
            let offset = word_index * 4;
            *word = u32::from_be_bytes([
                chunk[offset],
                chunk[offset + 1],
                chunk[offset + 2],
                chunk[offset + 3],
            ]);
        }
        for word_index in 16..80 {
            schedule[word_index] = (schedule[word_index - 3]
                ^ schedule[word_index - 8]
                ^ schedule[word_index - 14]
                ^ schedule[word_index - 16])
                .rotate_left(1);
        }

        let mut work_a = h0;
        let mut work_b = h1;
        let mut work_c = h2;
        let mut work_d = h3;
        let mut work_e = h4;

        for (round_index, word) in schedule.iter().enumerate() {
            let (round_function, round_constant) = match round_index {
                0..=19 => ((work_b & work_c) | ((!work_b) & work_d), 0x5a82_7999),
                20..=39 => (work_b ^ work_c ^ work_d, 0x6ed9_eba1),
                40..=59 => (
                    (work_b & work_c) | (work_b & work_d) | (work_c & work_d),
                    0x8f1b_bcdc,
                ),
                _ => (work_b ^ work_c ^ work_d, 0xca62_c1d6),
            };
            let temp = work_a
                .rotate_left(5)
                .wrapping_add(round_function)
                .wrapping_add(work_e)
                .wrapping_add(round_constant)
                .wrapping_add(*word);
            work_e = work_d;
            work_d = work_c;
            work_c = work_b.rotate_left(30);
            work_b = work_a;
            work_a = temp;
        }

        h0 = h0.wrapping_add(work_a);
        h1 = h1.wrapping_add(work_b);
        h2 = h2.wrapping_add(work_c);
        h3 = h3.wrapping_add(work_d);
        h4 = h4.wrapping_add(work_e);
    }

    let mut digest = [0u8; 20];
    for (offset, value) in [h0, h1, h2, h3, h4].into_iter().enumerate() {
        digest[offset * 4..offset * 4 + 4].copy_from_slice(&value.to_be_bytes());
    }
    digest
}

impl Default for PeerId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for PeerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Error parsing a [`PeerId`] from a string.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum PeerIdError {
    #[error("invalid peer id {input:?}: {source}")]
    Invalid {
        input: String,
        #[source]
        source: uuid::Error,
    },
}

/// Typed transport atom for a peer address.
///
/// Replaces the old free-form `address: String` on `PeerDirectoryEntry` so
/// callers cannot accidentally invent new transports by string concatenation
/// at a call site.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerTransport {
    /// In-process routing within this runtime (no network hop).
    Inproc,
    /// Unix domain socket.
    Uds,
    /// TCP endpoint.
    Tcp,
}

impl PeerTransport {
    /// Stable short code used as the URI scheme half of a peer address.
    pub const fn as_scheme(&self) -> &'static str {
        match self {
            Self::Inproc => "inproc",
            Self::Uds => "uds",
            Self::Tcp => "tcp",
        }
    }
}

impl std::fmt::Display for PeerTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_scheme())
    }
}

/// Typed peer address: transport atom plus endpoint string.
///
/// The `endpoint` is transport-specific (path for `Uds`, `host:port` for
/// `Tcp`, agent name for `Inproc`) but is carried as a validated `String`
/// so the transport atom can be branched on without re-parsing.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PeerAddress {
    pub transport: PeerTransport,
    pub endpoint: String,
}

/// Error parsing a typed [`PeerAddress`] from its URI-shaped string form.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum PeerAddressParseError {
    #[error("peer address missing transport scheme: {input}")]
    MissingTransportScheme { input: String },
    #[error("unknown peer address transport {scheme:?} in address {input:?}")]
    UnknownTransport { input: String, scheme: String },
}

impl PeerAddress {
    pub fn new(transport: PeerTransport, endpoint: impl Into<String>) -> Self {
        Self {
            transport,
            endpoint: endpoint.into(),
        }
    }

    pub const fn transport(&self) -> PeerTransport {
        self.transport
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Strictly parse `scheme://endpoint` peer addresses.
    ///
    /// Only the currently supported transport schemes are accepted. Unknown
    /// schemes and schemeless input fail closed so callers cannot silently
    /// reinterpret address truth as TCP.
    pub fn parse(raw: impl AsRef<str>) -> Result<Self, PeerAddressParseError> {
        let raw = raw.as_ref();
        let (scheme, endpoint) =
            raw.split_once("://")
                .ok_or_else(|| PeerAddressParseError::MissingTransportScheme {
                    input: raw.to_string(),
                })?;
        let transport = match scheme {
            "inproc" => PeerTransport::Inproc,
            "uds" => PeerTransport::Uds,
            "tcp" => PeerTransport::Tcp,
            other => {
                return Err(PeerAddressParseError::UnknownTransport {
                    input: raw.to_string(),
                    scheme: other.to_string(),
                });
            }
        };
        Ok(Self::new(transport, endpoint))
    }
}

impl std::fmt::Display for PeerAddress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}://{}", self.transport.as_scheme(), self.endpoint)
    }
}

impl std::str::FromStr for PeerAddress {
    type Err = PeerAddressParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for PeerAddress {
    type Error = PeerAddressParseError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for PeerAddress {
    type Error = PeerAddressParseError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

/// Display-only slug for a peer.
///
/// `PeerName` is **not** a routing key after Wave-B V5: the router resolves
/// sends by [`PeerId`], and trust stores are keyed by [`PeerId`]. `PeerName`
/// is retained so human-facing surfaces (CLI, REST `comms.peers`, logs) can
/// render a recognisable handle next to the opaque id.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PeerName(String);

impl PeerName {
    /// Create a new peer name if it passes basic validation.
    pub fn new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err("peer name cannot be empty".to_string());
        }
        if name.chars().any(char::is_control) {
            return Err("peer name cannot contain control characters".to_string());
        }
        Ok(Self(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_string(&self) -> String {
        self.0.clone()
    }
}

impl AsRef<str> for PeerName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for PeerName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl From<PeerName> for String {
    fn from(peer_name: PeerName) -> Self {
        peer_name.0
    }
}

/// Canonical outbound peer route.
///
/// `peer_id` is the only routing key. `display_name` is optional presentation
/// metadata retained for diagnostics after a boundary resolves a name through
/// trust or discovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRoute {
    pub peer_id: PeerId,
    pub display_name: Option<PeerName>,
}

impl PeerRoute {
    pub fn new(peer_id: PeerId) -> Self {
        Self {
            peer_id,
            display_name: None,
        }
    }

    pub fn with_display_name(peer_id: PeerId, display_name: PeerName) -> Self {
        Self {
            peer_id,
            display_name: Some(display_name),
        }
    }

    pub fn label(&self) -> String {
        self.display_name
            .as_ref()
            .map(PeerName::as_string)
            .unwrap_or_else(|| self.peer_id.to_string())
    }
}

/// Exact recipient residency carried by an incarnation-fenced peer message.
/// Kept in core because the actual member runtime signs the peer envelope;
/// mob-specific bridge types project into this transport-neutral carrier.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerRecipientIncarnation {
    pub mob_id: String,
    pub agent_identity: String,
    pub host_id: String,
    pub binding_generation: u64,
    pub member_session_id: String,
    pub generation: u64,
    pub fence_token: u64,
}

/// Routing-subset descriptor for a trusted peer — the identity fields that
/// traverse the core seam.
///
/// Replaces the old stringly trusted-peer spec `{ name, peer_id, address }`
/// with typed atoms: `PeerId` (runtime routing key), `PeerName` (display
/// slug), `PeerAddress` (transport + endpoint), and a 32-byte signing
/// public key that lets the receiver verify envelope signatures. Richer
/// trust-store metadata (discovery labels) stays in
/// `meerkat-comms::trust::TrustedPeer` — this descriptor is the
/// minimal typed subset the core seam needs to route and admit a peer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPeerDescriptor {
    /// Canonical runtime identity — the routing key. Never collides.
    pub peer_id: PeerId,
    /// Display-only slug for humans. Two peers may legitimately share a
    /// name; their `peer_id` values still differ.
    pub name: PeerName,
    /// Typed transport atom + endpoint. Transport cannot be invented by
    /// string concatenation at a call site.
    pub address: PeerAddress,
    /// Ed25519 signing public key (32 bytes). The receiver needs this to
    /// verify envelope signatures; the router derives `PeerId` from it
    /// via UUIDv5 so `peer_id` and `pubkey` are consistent.
    pub pubkey: [u8; 32],
}

/// Generated authority context for mutating a comms trust projection.
///
/// The comms runtime stores the transport-level peer table, but it must not
/// decide trust semantics itself. Callers that need to add or remove trust
/// must carry the generated machine/composition handoff that authorized the
/// mutation.
#[derive(Debug, Clone)]
pub struct CommsTrustMutationAuthority {
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    source_epoch: u64,
    source_owner_token: Option<Arc<dyn Any + Send + Sync>>,
    trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
    operation: GeneratedCommsTrustAuthorityOperation,
    peer_id: String,
    trust_store_peer_id: Option<String>,
    peer_descriptor: Option<TrustedPeerDescriptor>,
    consumed: Arc<AtomicBool>,
}

#[derive(Clone)]
pub struct GeneratedPeerCommsOwnerToken {
    inner: Arc<dyn Any + Send + Sync>,
}

impl std::fmt::Debug for GeneratedPeerCommsOwnerToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeneratedPeerCommsOwnerToken").finish()
    }
}

impl GeneratedPeerCommsOwnerToken {
    #[cfg_attr(
        any(test, not(meerkat_internal_generated_authority_bridge)),
        allow(dead_code)
    )]
    pub(crate) fn from_generated_owner_token(inner: Arc<dyn Any + Send + Sync>) -> Self {
        Self { inner }
    }

    pub fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    fn matches_raw_owner(&self, other: &Arc<dyn Any + Send + Sync>) -> bool {
        Arc::ptr_eq(&self.inner, other)
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GeneratedCommsTrustAuthoritySourceKind {
    MeerkatMachinePeerProjection,
    MeerkatMachineSupervisorPublish,
    MeerkatMachineSupervisorRevoke,
    MobMachineMemberTrustWiring,
    MobMachineMemberTrustUnwiring,
    MobMachineExternalPeerTrustWiring,
    MobMachineExternalPeerTrustUnwiring,
    MobMachineExternalPeerTrustRepair,
    MobMachineExternalPeerReciprocalTrust,
    MobMachineExternalPeerReciprocalTrustRemoval,
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GeneratedCommsTrustAuthorityOperation {
    PublicAdd,
    PublicRemove,
    PrivateAdd,
    PrivateRemove,
}

impl CommsTrustMutationAuthority {
    #[cfg_attr(not(meerkat_internal_generated_authority_bridge), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    fn from_generated_parts(
        source_kind: GeneratedCommsTrustAuthoritySourceKind,
        source_epoch: u64,
        source_owner_token: Option<Arc<dyn Any + Send + Sync>>,
        trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
        operation: GeneratedCommsTrustAuthorityOperation,
        peer_id: impl Into<String>,
        trust_store_peer_id: Option<String>,
        peer_descriptor: Option<TrustedPeerDescriptor>,
    ) -> Result<Self, String> {
        let peer_id = peer_id.into();
        if matches!(
            operation,
            GeneratedCommsTrustAuthorityOperation::PublicAdd
                | GeneratedCommsTrustAuthorityOperation::PrivateAdd
        ) && peer_descriptor.is_none()
        {
            return Err(format!(
                "generated comms trust add for peer {peer_id:?} requires a trusted peer descriptor"
            ));
        }
        if let Some(peer) = peer_descriptor.as_ref()
            && peer.peer_id.to_string() != peer_id
        {
            return Err(format!(
                "generated comms trust descriptor peer_id {} does not match requested {:?}",
                peer.peer_id, peer_id,
            ));
        }
        if matches!(
            operation,
            GeneratedCommsTrustAuthorityOperation::PublicRemove
                | GeneratedCommsTrustAuthorityOperation::PrivateRemove
        ) && peer_descriptor.is_some()
        {
            return Err(format!(
                "generated comms trust remove for peer {peer_id:?} must not carry a trusted peer descriptor"
            ));
        }
        Ok(Self {
            source_kind,
            source_epoch,
            source_owner_token,
            trust_row_owner_kind,
            operation,
            peer_id,
            trust_store_peer_id,
            peer_descriptor,
            consumed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn validate_public_add(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
    ) -> Result<(), String> {
        self.validate_add_operation(
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            trust_store_peer_id,
            peer,
            "add a public trusted peer",
        )
    }

    pub fn validate_public_remove(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer_id: PeerId,
    ) -> Result<(), String> {
        self.validate_operation(
            GeneratedCommsTrustAuthorityOperation::PublicRemove,
            trust_store_peer_id,
            peer_id,
            "remove a public trusted peer",
        )
    }

    pub fn validate_private_add(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
    ) -> Result<(), String> {
        self.validate_add_operation(
            GeneratedCommsTrustAuthorityOperation::PrivateAdd,
            trust_store_peer_id,
            peer,
            "add a private trusted peer",
        )
    }

    pub fn validate_private_remove(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer_id: PeerId,
    ) -> Result<(), String> {
        self.validate_operation(
            GeneratedCommsTrustAuthorityOperation::PrivateRemove,
            trust_store_peer_id,
            peer_id,
            "remove a private trusted peer",
        )
    }

    pub fn preflight_public_add(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
    ) -> Result<(), String> {
        self.preflight_add_operation(
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            trust_store_peer_id,
            peer,
            "add a public trusted peer",
        )
    }

    pub fn preflight_public_remove(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer_id: PeerId,
    ) -> Result<(), String> {
        self.preflight_operation(
            GeneratedCommsTrustAuthorityOperation::PublicRemove,
            trust_store_peer_id,
            peer_id,
            "remove a public trusted peer",
        )
    }

    fn validate_operation(
        &self,
        operation: GeneratedCommsTrustAuthorityOperation,
        trust_store_peer_id: Option<PeerId>,
        peer_id: PeerId,
        action: &'static str,
    ) -> Result<(), String> {
        if self.operation != operation {
            return Err(format!(
                "trust authority from {:?} for {:?} cannot {action}",
                self.source_kind, self.operation,
            ));
        }
        self.validate_peer_match(peer_id)?;
        self.validate_trust_store_peer_match(trust_store_peer_id)?;
        self.consume_once()
    }

    fn preflight_operation(
        &self,
        operation: GeneratedCommsTrustAuthorityOperation,
        trust_store_peer_id: Option<PeerId>,
        peer_id: PeerId,
        action: &'static str,
    ) -> Result<(), String> {
        if self.operation != operation {
            return Err(format!(
                "trust authority from {:?} for {:?} cannot {action}",
                self.source_kind, self.operation,
            ));
        }
        self.validate_peer_match(peer_id)?;
        self.validate_trust_store_peer_match(trust_store_peer_id)
    }

    fn validate_add_operation(
        &self,
        operation: GeneratedCommsTrustAuthorityOperation,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
        action: &'static str,
    ) -> Result<(), String> {
        if self.operation != operation {
            return Err(format!(
                "trust authority from {:?} for {:?} cannot {action}",
                self.source_kind, self.operation,
            ));
        }
        self.validate_peer_match(peer.peer_id)?;
        self.validate_peer_descriptor_match(peer)?;
        self.validate_trust_store_peer_match(trust_store_peer_id)?;
        self.refuse_reciprocal_add_of_the_stores_own_key(trust_store_peer_id, peer)?;
        self.consume_once()
    }

    fn preflight_add_operation(
        &self,
        operation: GeneratedCommsTrustAuthorityOperation,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
        action: &'static str,
    ) -> Result<(), String> {
        if self.operation != operation {
            return Err(format!(
                "trust authority from {:?} for {:?} cannot {action}",
                self.source_kind, self.operation,
            ));
        }
        self.validate_peer_match(peer.peer_id)?;
        self.validate_peer_descriptor_match(peer)?;
        self.validate_trust_store_peer_match(trust_store_peer_id)?;
        self.refuse_reciprocal_add_of_the_stores_own_key(trust_store_peer_id, peer)
    }

    /// A trust store never holds its own key. The reciprocal add of an
    /// external peer wiring puts a member's descriptor into the store of the
    /// runtime that member was wired to. Two runtimes built on one key (two
    /// session runtimes of one realm under tcp or uds comms) have one peer
    /// id, so that descriptor would be filed under the store's own peer id:
    /// the add is refused.
    fn refuse_reciprocal_add_of_the_stores_own_key(
        &self,
        trust_store_peer_id: Option<PeerId>,
        peer: &TrustedPeerDescriptor,
    ) -> Result<(), String> {
        if self.source_kind
            == GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust
            && trust_store_peer_id == Some(peer.peer_id)
        {
            return Err(format!(
                "trust authority from {:?} for peer {:?} carries the trust store's own peer id: a trust store never holds its own key",
                self.source_kind,
                self.peer_id(),
            ));
        }
        Ok(())
    }

    fn consume_once(&self) -> Result<(), String> {
        self.consumed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| "generated comms trust authority was already consumed".to_string())
    }

    fn validate_peer_match(&self, peer_id: PeerId) -> Result<(), String> {
        let expected = self.peer_id();
        if expected == peer_id.to_string() {
            Ok(())
        } else {
            Err(format!(
                "trust authority peer_id {expected:?} does not match mutation peer_id {peer_id}"
            ))
        }
    }

    fn validate_trust_store_peer_match(
        &self,
        trust_store_peer_id: Option<PeerId>,
    ) -> Result<(), String> {
        let Some(expected) = self.trust_store_peer_id.as_deref() else {
            return Ok(());
        };
        let Some(actual) = trust_store_peer_id else {
            return Err(format!(
                "trust authority from {:?} requires trust-store peer_id {expected:?}, but the target runtime did not expose one",
                self.source_kind,
            ));
        };
        if expected == actual.to_string() {
            Ok(())
        } else {
            Err(format!(
                "trust authority from {:?} for peer {:?} targets trust-store peer_id {expected:?}, not {actual}",
                self.source_kind,
                self.peer_id(),
            ))
        }
    }

    fn validate_peer_descriptor_match(&self, peer: &TrustedPeerDescriptor) -> Result<(), String> {
        let Some(expected) = self.peer_descriptor.as_ref() else {
            return Err(format!(
                "trust authority from {:?} for {:?} did not carry a generated peer descriptor",
                self.source_kind, self.operation,
            ));
        };
        if expected == peer {
            Ok(())
        } else {
            Err(format!(
                "trust authority descriptor for peer {:?} does not match mutation descriptor",
                self.peer_id()
            ))
        }
    }

    fn peer_id(&self) -> &str {
        self.peer_id.as_str()
    }

    pub fn source_epoch(&self) -> u64 {
        self.source_epoch
    }

    pub fn validate_source_owner_token(
        &self,
        expected: Option<&GeneratedPeerCommsOwnerToken>,
    ) -> Result<(), String> {
        let Some(actual) = self.source_owner_token.as_ref() else {
            return Err(format!(
                "trust authority from {:?} did not carry a generated owner token",
                self.source_kind,
            ));
        };
        let Some(expected) = expected else {
            return Err(format!(
                "trust authority from {:?} requires the target runtime's generated owner token",
                self.source_kind,
            ));
        };
        if expected.matches_raw_owner(actual) {
            Ok(())
        } else {
            Err(format!(
                "trust authority from {:?} was minted by a different generated owner",
                self.source_kind,
            ))
        }
    }

    pub fn validate_target_source_owner_token(
        &self,
        expected_meerkat_machine_owner: Option<&GeneratedPeerCommsOwnerToken>,
        expected_mob_machine_owner: Option<&Arc<dyn Any + Send + Sync>>,
    ) -> Result<(), String> {
        if is_meerkat_machine_trust_source(self.source_kind) {
            self.validate_source_owner_token(expected_meerkat_machine_owner)
        } else if is_mob_machine_trust_source(self.source_kind) {
            self.validate_raw_source_owner_token(expected_mob_machine_owner)
        } else {
            Err(format!(
                "trust authority from {:?} has no target owner validator",
                self.source_kind,
            ))
        }
    }

    pub fn validate_raw_source_owner_token(
        &self,
        expected: Option<&Arc<dyn Any + Send + Sync>>,
    ) -> Result<(), String> {
        let Some(actual) = self.source_owner_token.as_ref() else {
            return Err(format!(
                "trust authority from {:?} did not carry a generated owner token",
                self.source_kind,
            ));
        };
        let Some(expected) = expected else {
            return Err(format!(
                "trust authority from {:?} requires the target runtime's generated owner token",
                self.source_kind,
            ));
        };
        if Arc::ptr_eq(actual, expected) {
            Ok(())
        } else {
            Err(format!(
                "trust authority from {:?} was minted by a different generated owner",
                self.source_kind,
            ))
        }
    }

    pub fn is_mob_machine_source(&self) -> bool {
        is_mob_machine_trust_source(self.source_kind)
    }

    pub fn trust_row_owner_kind(&self) -> GeneratedCommsTrustAuthoritySourceKind {
        self.trust_row_owner_kind
    }
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
#[allow(improper_ctypes_definitions, unsafe_code)]
unsafe extern "Rust" {
    #[link_name = concat!(
        "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_comms_trust_reconcile_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn runtime_comms_trust_reconcile_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_supervisor_trust_publish_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn runtime_supervisor_trust_publish_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_runtime_generated_authority_bridge_token_is_valid_v1_supervisor_trust_revoke_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn runtime_supervisor_trust_revoke_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_member_trust_wiring_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_member_trust_wiring_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_member_trust_unwiring_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_member_trust_unwiring_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_external_peer_trust_wiring_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_external_peer_trust_wiring_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_external_peer_trust_unwiring_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_external_peer_trust_unwiring_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_external_peer_trust_repair_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_external_peer_trust_repair_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_external_peer_reciprocal_trust_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_external_peer_reciprocal_trust_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;

    #[link_name = concat!(
        "__meerkat_mob_generated_authority_bridge_token_is_valid_v1_mob_external_peer_reciprocal_trust_removal_",
        env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
    )]
    fn mob_external_peer_reciprocal_trust_removal_generated_authority_bridge_token_is_valid(
        token: &(dyn std::any::Any + Send + Sync),
    ) -> bool;
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = concat!(
    "__meerkat_core_runtime_generated_comms_trust_authority_build_v1_",
    env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) extern "Rust" fn runtime_generated_comms_trust_authority_build(
    token: &'static (dyn std::any::Any + Send + Sync),
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    source_epoch: u64,
    source_owner_token: Option<Arc<dyn Any + Send + Sync>>,
    trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
    operation: GeneratedCommsTrustAuthorityOperation,
    peer_id: String,
    trust_store_peer_id: Option<String>,
    peer_descriptor: Option<TrustedPeerDescriptor>,
) -> Result<CommsTrustMutationAuthority, String> {
    validate_runtime_generated_authority_bridge_token(source_kind, token)?;
    validate_meerkat_machine_trust_source(source_kind, trust_row_owner_kind)?;
    CommsTrustMutationAuthority::from_generated_parts(
        source_kind,
        source_epoch,
        source_owner_token,
        trust_row_owner_kind,
        operation,
        peer_id,
        trust_store_peer_id,
        peer_descriptor,
    )
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
#[doc(hidden)]
#[allow(improper_ctypes_definitions, unsafe_code)]
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = concat!(
    "__meerkat_core_mob_generated_comms_trust_authority_build_v1_",
    env!("MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX")
))]
pub(crate) extern "Rust" fn mob_generated_comms_trust_authority_build(
    token: &'static (dyn std::any::Any + Send + Sync),
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    source_epoch: u64,
    source_owner_token: Option<Arc<dyn Any + Send + Sync>>,
    trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
    operation: GeneratedCommsTrustAuthorityOperation,
    peer_id: String,
    trust_store_peer_id: Option<String>,
    peer_descriptor: Option<TrustedPeerDescriptor>,
) -> Result<CommsTrustMutationAuthority, String> {
    validate_mob_generated_authority_bridge_token(source_kind, token)?;
    validate_mob_machine_trust_source(source_kind, trust_row_owner_kind)?;
    CommsTrustMutationAuthority::from_generated_parts(
        source_kind,
        source_epoch,
        source_owner_token,
        trust_row_owner_kind,
        operation,
        peer_id,
        trust_store_peer_id,
        peer_descriptor,
    )
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
fn validate_runtime_generated_authority_bridge_token(
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    token: &(dyn std::any::Any + Send + Sync),
) -> Result<(), String> {
    #[allow(unsafe_code)]
    let valid = unsafe {
        match source_kind {
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection => {
                runtime_comms_trust_reconcile_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish => {
                runtime_supervisor_trust_publish_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorRevoke => {
                runtime_supervisor_trust_revoke_generated_authority_bridge_token_is_valid(token)
            }
            _ => false,
        }
    };
    if valid {
        Ok(())
    } else {
        Err("generated comms trust authority requires the matching generated runtime protocol bridge token".into())
    }
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
fn validate_mob_generated_authority_bridge_token(
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    token: &(dyn std::any::Any + Send + Sync),
) -> Result<(), String> {
    #[allow(unsafe_code)]
    let valid = unsafe {
        match source_kind {
            GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring => {
                mob_member_trust_wiring_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustUnwiring => {
                mob_member_trust_unwiring_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring => {
                mob_external_peer_trust_wiring_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustUnwiring => {
                mob_external_peer_trust_unwiring_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustRepair => {
                mob_external_peer_trust_repair_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust => {
                mob_external_peer_reciprocal_trust_generated_authority_bridge_token_is_valid(token)
            }
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrustRemoval => {
                mob_external_peer_reciprocal_trust_removal_generated_authority_bridge_token_is_valid(
                    token,
                )
            }
            _ => false,
        }
    };
    if valid {
        Ok(())
    } else {
        Err("generated comms trust authority requires the matching generated MobMachine protocol bridge token".into())
    }
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
fn validate_meerkat_machine_trust_source(
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
) -> Result<(), String> {
    if is_meerkat_machine_trust_source(source_kind)
        && is_meerkat_machine_trust_source(trust_row_owner_kind)
    {
        Ok(())
    } else {
        Err(format!(
            "runtime generated comms trust authority cannot package source {source_kind:?} with row owner {trust_row_owner_kind:?}"
        ))
    }
}

#[cfg(all(meerkat_internal_generated_authority_bridge, not(test)))]
fn validate_mob_machine_trust_source(
    source_kind: GeneratedCommsTrustAuthoritySourceKind,
    trust_row_owner_kind: GeneratedCommsTrustAuthoritySourceKind,
) -> Result<(), String> {
    if is_mob_machine_trust_source(source_kind) && is_mob_machine_trust_source(trust_row_owner_kind)
    {
        Ok(())
    } else {
        Err(format!(
            "mob generated comms trust authority cannot package source {source_kind:?} with row owner {trust_row_owner_kind:?}"
        ))
    }
}

fn is_meerkat_machine_trust_source(kind: GeneratedCommsTrustAuthoritySourceKind) -> bool {
    matches!(
        kind,
        GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection
            | GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish
            | GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorRevoke
    )
}

fn is_mob_machine_trust_source(kind: GeneratedCommsTrustAuthoritySourceKind) -> bool {
    matches!(
        kind,
        GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustUnwiring
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustUnwiring
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustRepair
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust
            | GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrustRemoval
    )
}

/// Trust-store projection mutation requested by generated authority.
#[derive(Debug, Clone)]
pub enum CommsTrustMutation {
    AddTrustedPeer {
        peer: TrustedPeerDescriptor,
        authority: CommsTrustMutationAuthority,
    },
    RemoveTrustedPeer {
        peer_id: String,
        authority: CommsTrustMutationAuthority,
    },
    AddPrivateTrustedPeer {
        peer: TrustedPeerDescriptor,
        authority: CommsTrustMutationAuthority,
    },
    RemovePrivateTrustedPeer {
        peer_id: String,
        authority: CommsTrustMutationAuthority,
    },
}

/// Result from applying a generated trust-store projection mutation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommsTrustMutationResult {
    Added { created: bool },
    Removed { removed: bool },
}

impl TrustedPeerDescriptor {
    pub fn pubkey_is_zero(pubkey: &[u8; 32]) -> bool {
        *pubkey == [0u8; 32]
    }

    pub fn has_zero_pubkey(&self) -> bool {
        Self::pubkey_is_zero(&self.pubkey)
    }

    pub fn validate_pubkey_for_peer_id(peer_id: PeerId, pubkey: &[u8; 32]) -> Result<(), String> {
        if Self::pubkey_is_zero(pubkey) {
            return Err("TrustedPeerDescriptor.pubkey must be non-zero".to_string());
        }
        let derived = PeerId::from_ed25519_pubkey(pubkey);
        if derived != peer_id {
            return Err(format!(
                "peer_id {peer_id} does not match pubkey-derived id {derived}"
            ));
        }
        Ok(())
    }

    /// Build a descriptor with a **zero Ed25519 signing pubkey** from
    /// typed identity atoms.
    ///
    /// The zero-pubkey default is **test-only** — envelope signature
    /// verification trivially fails against it. In-process `inproc`
    /// tests use this shape because the router identity map is what
    /// authorizes the peer; production paths construct
    /// `TrustedPeerDescriptor` via the struct literal with an explicit
    /// pubkey (or use [`Self::with_pubkey`] to stamp one onto a
    /// test-built descriptor). The loud name keeps the hazard surface
    /// explicit — a production call site using this helper is always
    /// wrong and will read wrong at review.
    pub fn test_only_unsigned(
        name: impl Into<String>,
        peer_id: impl AsRef<str>,
        address: impl AsRef<str>,
    ) -> Result<Self, String> {
        let name = PeerName::new(name).map_err(|e| format!("invalid peer name: {e}"))?;
        let peer_id =
            PeerId::parse(peer_id.as_ref()).map_err(|e| format!("invalid peer_id: {e}"))?;
        let address = PeerAddress::parse(address.as_ref()).map_err(|e| e.to_string())?;
        Ok(Self {
            peer_id,
            name,
            address,
            pubkey: [0u8; 32],
        })
    }

    /// Typed sibling of [`Self::test_only_unsigned`]: build a descriptor
    /// from an already-typed [`PeerId`] instead of a stringly-typed peer-id
    /// argument.
    ///
    /// Post-#24 `PeerId` is a typed UUID; `PeerId::parse` only accepts
    /// hyphenated UUID strings. The stringly-typed
    /// [`Self::test_only_unsigned`] accepts anything `AsRef<str>` and
    /// round-trips through `PeerId::parse`, which is the right contract
    /// for call sites whose peer-id comes off the wire (comms-drain
    /// supervisor reconcile, ops lifecycle) — they receive a UUID string
    /// and the helper validates it.
    ///
    /// Test fixtures that mint a peer locally do NOT have a UUID string
    /// to start from. They have a debug-friendly alias (`"remote-agent-b"`,
    /// `"stale-peer"`) and want a random `PeerId`. The stringly form
    /// forced them to either (a) stamp the alias in as an invalid UUID
    /// (which rejects post-#24) or (b) reach outside the helper to mint
    /// a UUID separately. This typed sibling accepts the typed `PeerId`
    /// directly, skipping the parse round-trip.
    pub fn test_only_unsigned_typed(
        name: impl Into<String>,
        peer_id: PeerId,
        address: impl AsRef<str>,
    ) -> Result<Self, String> {
        let name = PeerName::new(name).map_err(|e| format!("invalid peer name: {e}"))?;
        let address = PeerAddress::parse(address.as_ref()).map_err(|e| e.to_string())?;
        Ok(Self {
            peer_id,
            name,
            address,
            pubkey: [0u8; 32],
        })
    }

    /// Attach a non-zero Ed25519 signing pubkey. Test and production
    /// paths that already have a derived `PeerId` + pubkey use the
    /// field-literal constructor directly; this helper is for
    /// retroactively stamping a pubkey onto a descriptor built via
    /// [`Self::test_only_unsigned`].
    pub fn with_pubkey(mut self, pubkey: [u8; 32]) -> Self {
        self.pubkey = pubkey;
        self
    }

    /// Build a descriptor with a caller-supplied Ed25519 signing pubkey
    /// from typed identity atoms.
    ///
    /// This is the dogma-clean alternative to
    /// [`Self::test_only_unsigned`] for live-comms paths where the
    /// caller has a real pubkey (e.g. from
    /// `CommsRuntime::public_key().as_bytes()`). The supervisor needs
    /// a non-zero-pubkey trust entry for signed-envelope replies to
    /// admit past `is_trusted(&envelope.from)` at ingress.
    ///
    /// Like [`Self::test_only_unsigned`], this accepts a stringly
    /// `peer_id` that must parse as a UUID (post-#24 `PeerId::parse`
    /// only accepts hyphenated UUID strings). The hashed consistency
    /// check in [`crate::comms`] enforces that the supplied `peer_id`
    /// matches `PubKey::from(pubkey).to_peer_id()` at descriptor →
    /// trust conversion.
    pub fn unsigned_with_pubkey(
        name: impl Into<String>,
        peer_id: impl AsRef<str>,
        pubkey: [u8; 32],
        address: impl AsRef<str>,
    ) -> Result<Self, String> {
        let mut descriptor = Self::test_only_unsigned(name, peer_id, address)?;
        Self::validate_pubkey_for_peer_id(descriptor.peer_id, &pubkey)?;
        descriptor.pubkey = pubkey;
        Ok(descriptor)
    }
}

/// One-way peer lifecycle notification kind.
///
/// These notifications are control-plane updates (topology changes and
/// member-kickoff status), not correlated peer work requests. They
/// intentionally do not create request/response lifecycles and must never
/// require an LLM-authored reply. Topology kinds are consumed silently by the
/// receiver; kickoff kinds are projected to the receiving agent as visible
/// lifecycle notices.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeerLifecycleKind {
    #[serde(rename = "mob.peer_added")]
    PeerAdded,
    #[serde(rename = "mob.peer_retired")]
    PeerRetired,
    #[serde(rename = "mob.peer_unwired")]
    PeerUnwired,
    /// Supervisor-directed dismissal: a typed terminal lifecycle signal that
    /// retires a live executor. The dismissal authority is the supervisor /
    /// runtime drain-lifecycle owner, never a peer-authored message body — a
    /// "DISMISS" string in a peer message is ordinary content, not a control
    /// signal.
    #[serde(rename = "mob.dismiss")]
    Dismiss,
    /// A member's kickoff is queued behind its start gate.
    ///
    /// The six kickoff kinds are visible member-status notices, not requests:
    /// the receiver records nothing to answer and owes no reply.
    #[serde(rename = "mob.kickoff_pending")]
    KickoffPending,
    /// A member's kickoff turn is being started.
    #[serde(rename = "mob.kickoff_starting")]
    KickoffStarting,
    /// A member's kickoff turn started.
    #[serde(rename = "mob.kickoff_started")]
    KickoffStarted,
    /// A member's kickoff is waiting on its callback.
    #[serde(rename = "mob.kickoff_callback_pending")]
    KickoffCallbackPending,
    /// A member's kickoff failed.
    #[serde(rename = "mob.kickoff_failed")]
    KickoffFailed,
    /// A member's kickoff was cancelled.
    #[serde(rename = "mob.kickoff_cancelled")]
    KickoffCancelled,
}

impl PeerLifecycleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PeerAdded => "mob.peer_added",
            Self::PeerRetired => "mob.peer_retired",
            Self::PeerUnwired => "mob.peer_unwired",
            Self::Dismiss => "mob.dismiss",
            Self::KickoffPending => "mob.kickoff_pending",
            Self::KickoffStarting => "mob.kickoff_starting",
            Self::KickoffStarted => "mob.kickoff_started",
            Self::KickoffCallbackPending => "mob.kickoff_callback_pending",
            Self::KickoffFailed => "mob.kickoff_failed",
            Self::KickoffCancelled => "mob.kickoff_cancelled",
        }
    }

    /// Whether this is one of the member-kickoff status notices.
    pub const fn is_kickoff(self) -> bool {
        matches!(
            self,
            Self::KickoffPending
                | Self::KickoffStarting
                | Self::KickoffStarted
                | Self::KickoffCallbackPending
                | Self::KickoffFailed
                | Self::KickoffCancelled
        )
    }
}

impl std::fmt::Display for PeerLifecycleKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Sender-declared content-taint classification for peer content.
///
/// This is the typed vocabulary for the optional taint declaration a sender
/// stamps onto content-bearing comms envelopes (`Message` / `Request` /
/// `Response`). `Clean` and `Tainted` are the two DECLARED states.
///
/// `None` at the carriers (`MessageKind::*.content_taint`,
/// `SystemNoticeBlock::Comms.sender_taint`, runtime `PeerInput.sender_taint`)
/// means "the sender made no declaration" — a REAL third state. Receivers
/// must never coalesce `None` into `Clean`: an absent declaration carries no
/// trust information, while `Clean` is an affirmative sender claim.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SenderContentTaint {
    /// The sender affirmatively declares this content clean.
    Clean,
    /// The sender declares this content tainted (e.g. it embeds unvetted
    /// third-party material such as web content or tool output).
    Tainted,
}

impl SenderContentTaint {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Tainted => "tainted",
        }
    }
}

impl std::fmt::Display for SenderContentTaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Per-send tri-state override for the outbound content-taint declaration.
///
/// Carried as `Option<SendTaintOverride>` on the comms send surfaces: an
/// ABSENT override (`None`) inherits the runtime-level declaration installed
/// via `set_outbound_content_taint`; `Undeclared` strips the declaration for
/// this send (the envelope carries no taint field); `Declare(taint)` stamps
/// exactly `taint`. Inherit, disable, and set are three different facts — a
/// two-state override would collapse them.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendTaintOverride {
    /// Declare exactly this taint state for this send.
    Declare(SenderContentTaint),
    /// Send no declaration, even when a runtime-level declaration is set.
    Undeclared,
}

/// Typed wire request for `comms/send`.
///
/// Variants are serde-tagged on `kind` and validated structurally at the
/// deserialization boundary. Required fields per kind are enforced by the
/// type system; invalid discriminators (`source`, `stream`, `handling_mode`,
/// `status`) become serde deserialization errors rather than runtime
/// string-match failures.
///
/// Cross-field invariants that depend on machine-owned semantics, such as
/// progress-vs-terminal peer response handling, are checked by the runtime
/// after generated authority emits the typed classification.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CommsCommandRequest {
    /// Inject input into the local session.
    Input {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<InputSource>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<InputStreamMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_self_session: Option<bool>,
    },
    /// Send a one-way peer message.
    PeerMessage {
        to: PeerId,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SendTaintOverride>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
    },
    /// Send a one-way peer lifecycle notification.
    PeerLifecycle {
        to: PeerId,
        lifecycle_kind: PeerLifecycleKind,
        #[serde(default)]
        params: serde_json::Value,
    },
    /// Send a request to a peer.
    PeerRequest {
        to: PeerId,
        /// Closed, structurally-validated request intent. Unknown strings fail
        /// at the serde boundary rather than projecting through a string match.
        intent: CommsPeerRequestIntent,
        #[serde(default)]
        params: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SendTaintOverride>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<InputStreamMode>,
    },
    /// Send a response to a prior peer request.
    PeerResponse {
        to: PeerId,
        in_reply_to: InteractionId,
        status: ResponseStatus,
        #[serde(default)]
        result: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<Vec<ContentBlock>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_taint: Option<SendTaintOverride>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        handling_mode: Option<HandlingMode>,
    },
}

/// Cross-field validation failure for [`CommsCommandRequest::into_command`].
///
/// Per-field discriminator validation is enforced by serde at deserialization
/// — only invariants that span multiple fields surface here.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommsCommandError {
    /// `handling_mode` is set on a `peer_response` whose machine-classified
    /// terminality is progress. Progress responses cannot carry a handling
    /// mode — the receiver's admission gate would drop them, so reject after
    /// generated terminality feedback is available.
    #[error("handling_mode is forbidden on progress peer responses")]
    HandlingModeForbiddenForProgressResponse,
}

impl CommsCommandRequest {
    /// Convert the typed wire request into a [`CommsCommand`] domain envelope.
    ///
    /// `session_id` is supplied separately because it is owned by the
    /// surface that received the request, not the wire payload.
    pub fn into_command(
        self,
        session_id: &crate::types::SessionId,
    ) -> Result<CommsCommand, CommsCommandError> {
        Ok(match self {
            CommsCommandRequest::Input {
                body,
                blocks,
                source,
                stream,
                handling_mode,
                allow_self_session,
            } => CommsCommand::Input {
                session_id: session_id.clone(),
                body,
                blocks,
                handling_mode: handling_mode.unwrap_or_default(),
                source: source.unwrap_or(InputSource::Rpc),
                stream: stream.unwrap_or(InputStreamMode::None),
                allow_self_session: allow_self_session.unwrap_or(false),
            },
            CommsCommandRequest::PeerMessage {
                to,
                body,
                blocks,
                content_taint,
                handling_mode,
            } => CommsCommand::PeerMessage {
                to: PeerRoute::new(to),
                body,
                blocks,
                content_taint,
                handling_mode: handling_mode.unwrap_or_default(),
                objective_id: None,
                // Host sends never answer a delivery: only `reply_to_peer`
                // labels a reply.
                in_reply_to: None,
            },
            CommsCommandRequest::PeerLifecycle {
                to,
                lifecycle_kind,
                params,
            } => CommsCommand::PeerLifecycle {
                to: PeerRoute::new(to),
                kind: lifecycle_kind,
                params,
            },
            CommsCommandRequest::PeerRequest {
                to,
                intent,
                params,
                blocks,
                content_taint,
                handling_mode,
                stream,
            } => CommsCommand::PeerRequest {
                to: PeerRoute::new(to),
                // The domain envelope carries a wider, open intent vocabulary
                // (it also routes mob topology intents such as `mob.peer_added`),
                // so the closed public-request intent projects to its stable
                // wire literal here. This is the request -> open-envelope seam,
                // not a typed -> string downgrade at the public wire boundary.
                intent: intent.as_str().to_string(),
                params,
                blocks,
                content_taint,
                handling_mode: handling_mode.unwrap_or_default(),
                stream: stream.unwrap_or(InputStreamMode::None),
                objective_id: None,
            },
            CommsCommandRequest::PeerResponse {
                to,
                in_reply_to,
                status,
                result,
                blocks,
                content_taint,
                handling_mode,
            } => CommsCommand::PeerResponse {
                to: PeerRoute::new(to),
                in_reply_to,
                status,
                result,
                blocks,
                content_taint,
                handling_mode,
                objective_id: None,
            },
        })
    }

    /// Stable wire discriminant for telemetry / logging.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Input { .. } => "input",
            Self::PeerMessage { .. } => "peer_message",
            Self::PeerLifecycle { .. } => "peer_lifecycle",
            Self::PeerRequest { .. } => "peer_request",
            Self::PeerResponse { .. } => "peer_response",
        }
    }
}
/// Source for an input event posted to an agent.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputSource {
    Tcp,
    Uds,
    Stdin,
    Webhook,
    Rpc,
}

impl From<crate::config::PlainEventSource> for InputSource {
    fn from(source: crate::config::PlainEventSource) -> Self {
        match source {
            crate::config::PlainEventSource::Tcp => Self::Tcp,
            crate::config::PlainEventSource::Uds => Self::Uds,
            crate::config::PlainEventSource::Stdin => Self::Stdin,
            crate::config::PlainEventSource::Webhook => Self::Webhook,
            crate::config::PlainEventSource::Rpc => Self::Rpc,
        }
    }
}

impl From<InputSource> for crate::config::PlainEventSource {
    fn from(source: InputSource) -> Self {
        match source {
            InputSource::Tcp => Self::Tcp,
            InputSource::Uds => Self::Uds,
            InputSource::Stdin => Self::Stdin,
            InputSource::Webhook => Self::Webhook,
            InputSource::Rpc => Self::Rpc,
        }
    }
}

/// Whether this input/peer command should reserve a local interaction stream.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputStreamMode {
    /// Do not reserve any stream.
    None,
    /// Reserve an interaction stream for the command.
    ReserveInteraction,
}

/// Transport-independent comms command envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommsCommand {
    /// Inject input into the local session.
    Input {
        session_id: crate::types::SessionId,
        body: String,
        blocks: Option<Vec<ContentBlock>>,
        handling_mode: HandlingMode,
        source: InputSource,
        stream: InputStreamMode,
        allow_self_session: bool,
    },
    /// Send a one-way peer message.
    PeerMessage {
        to: PeerRoute,
        body: String,
        blocks: Option<Vec<ContentBlock>>,
        /// Per-send taint override: `None` inherits the runtime declaration.
        content_taint: Option<SendTaintOverride>,
        handling_mode: HandlingMode,
        objective_id: Option<crate::interaction::ObjectiveId>,
        /// The delivery this message answers. `reply_to_peer` sets it to the
        /// selected delivery id; `send_message` never does. It travels signed
        /// in the envelope and only labels the reply for the receiver: it is
        /// never routing or authority.
        in_reply_to: Option<InteractionId>,
    },
    /// One-way peer message whose actual member sender is preserved while the
    /// receiver must match a mandatory exact residency before admission.
    IncarnationFencedPeerMessage {
        to: PeerRoute,
        body: String,
        blocks: Option<Vec<ContentBlock>>,
        content_taint: Option<SendTaintOverride>,
        handling_mode: HandlingMode,
        objective_id: Option<crate::interaction::ObjectiveId>,
        expected_recipient: PeerRecipientIncarnation,
    },
    /// Send a one-way peer lifecycle notification.
    PeerLifecycle {
        to: PeerRoute,
        kind: PeerLifecycleKind,
        params: serde_json::Value,
    },
    /// Send a request to a peer.
    PeerRequest {
        to: PeerRoute,
        intent: String,
        params: serde_json::Value,
        blocks: Option<Vec<ContentBlock>>,
        /// Per-send taint override: `None` inherits the runtime declaration.
        content_taint: Option<SendTaintOverride>,
        handling_mode: HandlingMode,
        stream: InputStreamMode,
        objective_id: Option<crate::interaction::ObjectiveId>,
    },
    /// Send a response to a prior peer request.
    PeerResponse {
        to: PeerRoute,
        in_reply_to: InteractionId,
        status: ResponseStatus,
        result: serde_json::Value,
        blocks: Option<Vec<ContentBlock>>,
        /// Per-send taint override: `None` inherits the runtime declaration.
        content_taint: Option<SendTaintOverride>,
        handling_mode: Option<HandlingMode>,
        objective_id: Option<crate::interaction::ObjectiveId>,
    },
}

impl CommsCommand {
    #[must_use]
    pub fn with_objective_id(
        mut self,
        objective_id: Option<crate::interaction::ObjectiveId>,
    ) -> Self {
        match &mut self {
            Self::PeerMessage {
                objective_id: slot, ..
            }
            | Self::IncarnationFencedPeerMessage {
                objective_id: slot, ..
            }
            | Self::PeerRequest {
                objective_id: slot, ..
            }
            | Self::PeerResponse {
                objective_id: slot, ..
            } => *slot = objective_id,
            Self::Input { .. } | Self::PeerLifecycle { .. } => {}
        }
        self
    }

    pub fn command_kind(&self) -> &'static str {
        match self {
            Self::Input { .. } => "input",
            Self::PeerMessage { .. } => "peer_message",
            Self::IncarnationFencedPeerMessage { .. } => "incarnation_fenced_peer_message",
            Self::PeerLifecycle { .. } => "peer_lifecycle",
            Self::PeerRequest { .. } => "peer_request",
            Self::PeerResponse { .. } => "peer_response",
        }
    }
}

/// Strongest successful peer-delivery fact proved by the selected transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerDeliveryOutcome {
    /// The receiver durably terminalized peer ingress for this exact
    /// envelope before acknowledging it.
    DurablyResolved {
        outcome: crate::interaction::PeerIngressTerminalOutcomeKind,
    },
    /// A byte-compatible transport acknowledgement was received and verified.
    ///
    /// The ACK proves that the receiver completed the delivery contract for
    /// this message kind, but the legacy signed wire shape cannot distinguish
    /// durable Accepted from Deduplicated, or durable runtime admission from
    /// volatile control handoff. Exact outcomes are available only on inproc
    /// delivery, where no rolling-upgrade wire claim is involved.
    Acked,
    /// The receiver's volatile control consumer accepted ownership of the
    /// envelope. This is explicitly weaker than durable runtime admission.
    VolatileHandedOff,
    /// The envelope was written to a transport that does not acknowledge this
    /// message kind; receiver admission is not known.
    Queued,
}

/// Receipt returned after accepting a comms command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendReceipt {
    InputAccepted {
        interaction_id: InteractionId,
        stream_reserved: bool,
    },
    PeerMessageSent {
        envelope_id: uuid::Uuid,
        delivery: PeerDeliveryOutcome,
    },
    PeerLifecycleSent {
        envelope_id: uuid::Uuid,
        delivery: PeerDeliveryOutcome,
    },
    PeerRequestSent {
        envelope_id: uuid::Uuid,
        interaction_id: InteractionId,
        stream_reserved: bool,
        delivery: PeerDeliveryOutcome,
    },
    PeerResponseSent {
        envelope_id: uuid::Uuid,
        in_reply_to: InteractionId,
        delivery: PeerDeliveryOutcome,
    },
}

/// Turn-scoped dispatch-context key carrying the typed peer-reply capability.
///
/// The runtime mints a [`PeerReplyDispatchContext`] under this key on the
/// per-turn tool overlay when the turn was triggered by one or more peer
/// message deliveries; the comms `reply_to_peer` tool reads it back at
/// dispatch time. The value under this key is always the serialized
/// [`PeerReplyDispatchContext`] — no other producer may write this key.
pub const COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY: &str = "comms.peer_reply";

/// Delivery kind a peer-reply capability was minted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PeerReplyDeliveryKind {
    /// A one-way peer message delivery (the `PeerMessage` input grouping).
    Message,
}

/// Typed capability to reply to one peer delivery that triggered this turn.
///
/// Minted by the runtime at batch admission — never by tool input — so the
/// `reply_to_peer` tool is pre-addressed: the model supplies no peer identity,
/// only content. Trust is still re-validated at dispatch time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerReplyCapability {
    /// Interaction id of the triggering delivery (the reply selector).
    pub in_reply_to: InteractionId,
    /// Canonical routing identity of the sending peer.
    pub peer_id: PeerId,
    /// Optional display label admitted at peer ingress. Presentation
    /// metadata only; routing uses `peer_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Delivery kind the capability was minted for.
    pub kind: PeerReplyDeliveryKind,
}

/// Turn-scoped peer-reply dispatch context: every peer message delivery in
/// the admitted batch that can be answered with `reply_to_peer`, in batch
/// delivery order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerReplyDispatchContext {
    /// Reply capabilities in batch delivery order.
    pub deliveries: Vec<PeerReplyCapability>,
}

impl PeerReplyDispatchContext {
    /// Add `delivery` unless this context already holds the same sender's
    /// delivery with the same interaction id. Returns whether it was added.
    ///
    /// Deliveries are keyed by (sender, interaction id), never by the id
    /// alone: the sender chooses the id, so two senders can carry the same
    /// one, and each keeps its own capability (`reply_to_peer` then answers
    /// `ambiguous_reply` instead of picking one).
    pub fn insert_delivery(&mut self, delivery: PeerReplyCapability) -> bool {
        let present = self.deliveries.iter().any(|existing| {
            existing.peer_id == delivery.peer_id && existing.in_reply_to == delivery.in_reply_to
        });
        if !present {
            self.deliveries.push(delivery);
        }
        !present
    }
}

/// Why a turn's peer-reply context cannot be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PeerReplyContextError {
    /// The turn-start value under [`COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY`]
    /// does not decode as a [`PeerReplyDispatchContext`]. It fails closed
    /// instead of being coerced or ignored.
    #[error("malformed peer reply context: {0}")]
    Malformed(String),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerDirectorySource {
    Trusted,
    Inproc,
    TrustedAndInproc,
    Unknown,
}

impl PeerDirectorySource {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Inproc => "inproc",
            Self::TrustedAndInproc => "trusted_and_inproc",
            Self::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for PeerDirectorySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerSendability {
    PeerMessage,
    PeerRequest,
    PeerResponse,
}

impl PeerSendability {
    pub const DIRECTORY_DEFAULTS: [Self; 3] =
        [Self::PeerMessage, Self::PeerRequest, Self::PeerResponse];

    pub fn directory_defaults() -> Vec<Self> {
        Self::DIRECTORY_DEFAULTS.to_vec()
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::PeerMessage => "peer_message",
            Self::PeerRequest => "peer_request",
            Self::PeerResponse => "peer_response",
        }
    }
}

impl std::fmt::Display for PeerSendability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed peer capability envelope for peer-directory output.
///
/// Extensions are intentionally opaque display/integration metadata. Core
/// routing, admission, and policy decisions must use typed fields such as
/// [`PeerDirectoryEntry::sendable_kinds`] instead of consulting this bag.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerCapabilitySet {
    #[serde(default = "PeerCapabilitySet::default_version")]
    pub version: u16,
    #[serde(default)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

impl PeerCapabilitySet {
    pub const CURRENT_VERSION: u16 = 1;

    const fn default_version() -> u16 {
        Self::CURRENT_VERSION
    }

    pub fn with_extension(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.extensions.insert(key.into(), value);
        self
    }
}

impl Default for PeerCapabilitySet {
    fn default() -> Self {
        Self {
            version: Self::CURRENT_VERSION,
            extensions: BTreeMap::new(),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDirectoryEntry {
    /// Canonical runtime identity — the routing key.
    pub peer_id: PeerId,
    /// Display-only slug. Multiple entries may share a name; none share a
    /// `peer_id`.
    pub name: PeerName,
    /// Typed transport atom + endpoint. Replaces the prior free-form
    /// `address: String` so the transport cannot be invented by string
    /// concatenation at a call site.
    pub address: PeerAddress,
    pub source: PeerDirectorySource,
    pub sendable_kinds: Vec<PeerSendability>,
    pub capabilities: PeerCapabilitySet,
    /// Supplementary discovery metadata (description, labels).
    pub meta: crate::PeerMeta,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDirectoryListing {
    pub peers: Vec<PeerDirectoryEntry>,
}

impl PeerDirectoryListing {
    pub fn new(peers: Vec<PeerDirectoryEntry>) -> Self {
        Self { peers }
    }
}

impl From<Vec<PeerDirectoryEntry>> for PeerDirectoryListing {
    fn from(peers: Vec<PeerDirectoryEntry>) -> Self {
        Self::new(peers)
    }
}

/// Scope for streaming event output.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StreamScope {
    Session(crate::types::SessionId),
    Interaction(InteractionId),
}

/// Typed stream over enveloped agent events.
pub type EventStream = Pin<Box<dyn Stream<Item = EventEnvelope<AgentEvent>> + Send>>;

/// Identity of one session event sequence space.
///
/// Envelope sequences (`EventEnvelope::seq`) are monotonic per session within
/// one sequence space: one session service instance for a local session (its
/// actor incarnations, including one revived after archive, share it), or one
/// event pump residency for a placed member. A restart or a cross-process
/// revive starts a new space whose sequences may restart, so a cursor carries
/// the epoch it was taken in and a mismatched epoch is rejected typed instead
/// of silently skipping the new space's first events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionEventEpoch(uuid::Uuid);

impl SessionEventEpoch {
    /// A fresh sequence space.
    pub fn new() -> Self {
        Self(crate::time_compat::new_uuid_v7())
    }

    /// The epoch's identifier.
    pub fn as_uuid(&self) -> uuid::Uuid {
        self.0
    }

    /// A deterministic event id for a synthetic marker that stands for the
    /// same gap of this space every time it is replayed, so a consumer that
    /// deduplicates by event id does not see a re-sent marker as new.
    pub fn marker_event_id(&self, position: u64, dropped: u64) -> uuid::Uuid {
        let (high, low) = self.0.as_u64_pair();
        uuid::Uuid::from_u64_pair(
            high ^ position.rotate_left(17),
            low ^ dropped.rotate_left(41) ^ 0x0005_eed0_fca7_u64,
        )
    }
}

impl Default for SessionEventEpoch {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for SessionEventEpoch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Parses the [`std::fmt::Display`] form, so an epoch can round-trip through
/// a textual cursor (for example an SSE event id).
impl std::str::FromStr for SessionEventEpoch {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::parse_str(text).map(Self)
    }
}

/// Where a session event subscription starts.
///
/// A replayed subscription is gap-free against live delivery: the retained
/// envelopes and the live receiver are captured atomically with respect to
/// publication, so no envelope is delivered twice or skipped between the two.
/// When the requested position predates what the service still retains, the
/// stream begins with a synthetic `AgentEvent::StreamTruncated` marker whose
/// reason is [`crate::event::StreamTruncationReason::StreamLagged`] before the
/// first retained envelope, never a silent gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SessionEventCursor {
    /// Only envelopes published after the subscription attaches.
    #[default]
    Live,
    /// Every envelope the current actor incarnation still retains, from its
    /// first envelope while that is retained, then live delivery.
    Earliest,
    /// Envelopes of sequence space `epoch` whose sequence is strictly greater
    /// than `seq`, then live delivery. The epoch is the one the subscription
    /// that delivered `seq` reported.
    After {
        /// Sequence space the position belongs to.
        epoch: SessionEventEpoch,
        /// Last sequence already observed.
        seq: u64,
    },
}

/// Why a session event subscription rejected its [`SessionEventCursor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SessionEventCursorRejection {
    /// The service does not retain session events for replay.
    ReplayUnsupported,
    /// The cursor names a sequence this space has not allocated yet.
    AheadOfTail {
        /// Newest sequence the space has allocated.
        tail: u64,
    },
    /// The cursor belongs to another sequence space (a restart, a
    /// cross-process revive, or a reset event pump window). Resubscribe from
    /// [`SessionEventCursor::Earliest`]; the space's sequences may restart.
    EpochMismatch {
        /// The current sequence space.
        current: SessionEventEpoch,
    },
}

impl std::fmt::Display for SessionEventCursorRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReplayUnsupported => write!(f, "the service does not retain events for replay"),
            Self::AheadOfTail { tail } => {
                write!(
                    f,
                    "the cursor is ahead of the space's newest sequence {tail}"
                )
            }
            Self::EpochMismatch { current } => {
                write!(
                    f,
                    "the cursor belongs to another sequence space than {current}"
                )
            }
        }
    }
}

/// Bounds of the replay window a session actor (or a placed member's event
/// pump) keeps for cursor replay. Both bounds apply: the oldest envelopes are
/// evicted once either is exceeded, and evictions are reported to replaying
/// subscribers as a typed `StreamTruncated(StreamLagged)` gap.
///
/// Memory cost: at most `max_bytes` of retained envelopes (measured as their
/// JSON encoding) per live actor, whether or not anyone subscribes. Tool
/// results and run inputs can be large (inline images), which is what the
/// byte bound is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionEventReplayLimits {
    /// Most envelopes retained.
    pub max_envelopes: usize,
    /// Most encoded bytes retained.
    pub max_bytes: usize,
}

impl SessionEventReplayLimits {
    /// Default envelope bound.
    pub const DEFAULT_MAX_ENVELOPES: usize = 1_024;
    /// Default byte bound (4 MiB).
    pub const DEFAULT_MAX_BYTES: usize = 4 * 1024 * 1024;
}

impl Default for SessionEventReplayLimits {
    fn default() -> Self {
        Self {
            max_envelopes: Self::DEFAULT_MAX_ENVELOPES,
            max_bytes: Self::DEFAULT_MAX_BYTES,
        }
    }
}

/// Encoded (JSON) size of an envelope, measured without allocating the
/// encoding. An envelope that cannot be encoded (which a well-formed event
/// never is) counts as its in-memory size, so it neither escapes the byte
/// bound nor flushes a window of retained events.
pub fn encoded_envelope_len<T: serde::Serialize>(
    envelope: &crate::event::EventEnvelope<T>,
) -> usize {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    match serde_json::to_writer(&mut counter, envelope) {
        Ok(()) => counter.0,
        Err(_) => std::mem::size_of_val(envelope),
    }
}

/// A session event subscription and the sequence space its envelopes belong
/// to (`None` when the service cannot name one, for example a live-only
/// service).
#[non_exhaustive]
pub struct SessionEventSubscription {
    /// Sequence space of the stream's envelope sequences.
    pub epoch: Option<SessionEventEpoch>,
    /// The session's events.
    pub stream: EventStream,
}

impl SessionEventSubscription {
    /// A subscription in sequence space `epoch`.
    pub fn new(epoch: Option<SessionEventEpoch>, stream: EventStream) -> Self {
        Self { epoch, stream }
    }
}

/// Errors for stream attachment and lookup.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum StreamError {
    #[error("session event cursor {cursor:?} rejected: {reason}")]
    CursorRejected {
        cursor: SessionEventCursor,
        reason: SessionEventCursorRejection,
    },
    #[error("interaction not reserved: {0}")]
    NotReserved(InteractionId),
    #[error("stream not found: {0}")]
    NotFound(String),
    #[error("already attached: {0}")]
    AlreadyAttached(InteractionId),
    #[error("interaction stream {interaction_id} abandoned: {reason}")]
    Abandoned {
        interaction_id: InteractionId,
        reason: crate::InteractionStreamAbandonReason,
    },
    #[error("stream closed")]
    Closed,
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("timeout: {0}")]
    Timeout(String),
    #[error("internal: {0}")]
    Internal(String),
}

/// Typed reason a peer rejected our envelope at its ingress admission gate.
///
/// This mirrors `meerkat_comms::DropReason` across the core boundary so
/// `SendError::AdmissionDropped` can carry the typed cause all the way to
/// REST/RPC/MCP error payloads. Callers distinguish transport-level failure
/// (`PeerOffline`) from policy-level rejection (`AdmissionDropped { reason }`)
/// without collapsing both into "peer unreachable".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AdmissionDropReason {
    /// `require_peer_auth` is on, the sender is not in the trusted set, and
    /// the envelope is not auth-exempt (e.g. supervisor-bridge bootstrap).
    UntrustedSender,
    /// Classification rejected the item before the admission gate ran.
    ClassificationRejected,
    /// The receiver's classified inbox is closed (receiver dropped).
    SessionClosed,
    /// The receiver's classified inbox is at capacity.
    InboxFull,
}

impl AdmissionDropReason {
    /// Stable wire code for this drop reason, suitable for REST/RPC/MCP
    /// error payloads. Callers-facing discriminant — must stay stable.
    pub fn as_code(&self) -> &'static str {
        match self {
            AdmissionDropReason::UntrustedSender => "untrusted_sender",
            AdmissionDropReason::ClassificationRejected => "classification_rejected",
            AdmissionDropReason::SessionClosed => "session_closed",
            AdmissionDropReason::InboxFull => "inbox_full",
        }
    }
}

/// Why a peer message to a seated member that is not materialized in its
/// process was not delivered: the member's mob refused, or could not finish,
/// the wake the message needed.
///
/// Every refusal means "not delivered": the envelope was never handed to the
/// recipient's inbox, so a retry cannot duplicate it. Only a peer that is not
/// a member at all is `peer not found`; a seated member is never reported
/// that way, whatever its residency.
///
/// Closed vocabulary: a new refusal is a breaking change for every SDK that
/// parses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PeerWakeRefusal {
    /// The member's restore failed, now or earlier: it is Broken. `reason` is
    /// the failure its restore recorded; `hold` is set when its durable
    /// session is intact but withheld (a held tail, quarantined evidence),
    /// and names what clears it.
    MemberBroken {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold: Option<crate::service::DurableResumeHold>,
    },
    /// The member is being retired.
    MemberRetiring,
    /// The member's mob is not running (stopped, completed or destroyed).
    /// A Live member of a stopped mob refuses the same way as a dormant one.
    MobNotRunning,
    /// The member's mob is shutting down and admits no new work.
    AdmissionClosed,
    /// The sender's own send budget (`ack_timeout_secs`) ended, or the
    /// mob's wake bound did, before the member was ready. The wake itself
    /// may still finish; nothing was handed off.
    WakeTimedOut,
    /// The member's mob actor is gone (it exited while the wake waited).
    MobUnavailable,
    /// The member was woken, but its inbox was gone again before the hand-off
    /// (twice within the sender's budget).
    MaterializationLost,
    /// The member belongs to a candidate composition, which never
    /// materializes members.
    NonAuthoritativeComposition,
    /// The member's host has preparation pending for it (a first-boot row, or
    /// its build preparation asked to be retried).
    HostPreparationPending,
    /// The member's durable resume gate was unavailable at the wake, or its
    /// session could not be built now for a cause that clears with no change
    /// to the member (for example a provider credential whose source or
    /// store cannot answer now or whose lookup is in flight).
    ResumeGateUnavailable,
    /// The member is placed on a member host, which owns its materialization.
    HostOwned,
    /// The member's mob is quiescing its lifecycle (completion or destroy).
    LifecycleOriginFenced,
    /// The sender is itself still being woken (the send came from inside its
    /// own build) and the recipient was not live: the send would have waited
    /// on another wake, so it is refused instead of risking a wait cycle.
    SenderWaking,
}

impl PeerWakeRefusal {
    /// Stable wire token of the refusal kind (the `kind` tag).
    pub fn as_code(&self) -> &'static str {
        match self {
            Self::MemberBroken { .. } => "member_broken",
            Self::MemberRetiring => "member_retiring",
            Self::MobNotRunning => "mob_not_running",
            Self::AdmissionClosed => "admission_closed",
            Self::WakeTimedOut => "wake_timed_out",
            Self::MobUnavailable => "mob_unavailable",
            Self::MaterializationLost => "materialization_lost",
            Self::NonAuthoritativeComposition => "non_authoritative_composition",
            Self::HostPreparationPending => "host_preparation_pending",
            Self::ResumeGateUnavailable => "resume_gate_unavailable",
            Self::HostOwned => "host_owned",
            Self::LifecycleOriginFenced => "lifecycle_origin_fenced",
            Self::SenderWaking => "sender_waking",
        }
    }

    /// Whether the same send can succeed later without an operator action.
    /// Every refusal is safe to retry (nothing was handed off); this says
    /// whether retrying is useful.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::MobNotRunning
            | Self::AdmissionClosed
            | Self::WakeTimedOut
            | Self::MobUnavailable
            | Self::MaterializationLost
            | Self::HostPreparationPending
            | Self::ResumeGateUnavailable
            | Self::SenderWaking => true,
            Self::MemberBroken { .. }
            | Self::MemberRetiring
            | Self::NonAuthoritativeComposition
            | Self::HostOwned
            | Self::LifecycleOriginFenced => false,
        }
    }
}

impl std::fmt::Display for PeerWakeRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MemberBroken {
                reason,
                hold: Some(hold),
            } => write!(f, "member_broken ({}): {reason}", hold.as_str()),
            Self::MemberBroken { reason, hold: None } => write!(f, "member_broken: {reason}"),
            other => f.write_str(other.as_code()),
        }
    }
}

#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum SendError {
    #[error(transparent)]
    PeerFile(#[from] PeerFileRefusal),
    #[error("peer not found: {0}")]
    PeerNotFound(String),
    #[error("peer offline")]
    PeerOffline,
    #[error("peer not sendable")]
    PeerNotSendable(String),
    #[error("input stream closed")]
    InputClosed,
    #[error("unsupported command: {0}")]
    Unsupported(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("internal: {0}")]
    Internal(String),
    /// The envelope could not reach the peer because the underlying transport
    /// (socket/IO) failed. Semantically distinct from `PeerOffline` (peer
    /// reachable but did not ack) and from `Internal` (host-side logic
    /// error): this is a connectivity failure surfaced as the
    /// `peer_unreachable` / `transport_error` wire class. Carries the
    /// transport cause for diagnostics (`details` payloads).
    #[error("transport error: {0}")]
    Transport(String),
    /// The envelope may have reached the receiver, but its terminal delivery
    /// receipt was not observed. The id is correlation evidence owned by the
    /// caller, which must reconcile against durable work truth before deciding
    /// whether a new delivery attempt is safe. No process-local retry authority
    /// is implied.
    ///
    /// RECONCILIATION ONLY WORKS IF THE DEDUP KEY IS COARSER THAN THE RETRY.
    /// This is the trap next to the tool, and it is not hypothetical: an adopter
    /// on this exact path was safe only because their key was
    /// `{schedule_id}:{YYYYMMDD}` for a once-daily cycle, so a retry after an
    /// ambiguous timeout collapsed onto the delivery that might still commit -
    /// and they disclosed that the key had been per-attempt-timestamped first
    /// and was changed only after it bit them. A per-attempt or timestamped key
    /// gives ZERO protection while looking exactly like idempotency, and it is
    /// the natural first draft.
    ///
    /// Surfaces must also not render this as a plain failure. A wrapper may add
    /// CONTEXT (which operation, which peer) but must never add an OUTCOME the
    /// inner error did not assert: a status code or a leading "failed to ..."
    /// tells a caller - including a model-mediated one reading prose - to try
    /// again, which is precisely the unsafe action here. Name the ambiguity and
    /// carry the envelope id.
    #[error("peer delivery outcome is ambiguous for envelope {envelope_id}: {detail}")]
    AmbiguousDelivery {
        envelope_id: uuid::Uuid,
        detail: String,
    },
    /// The receiver durably resolved this exact peer envelope as rejected.
    /// Delivery is terminal and unambiguous, but no input was admitted.
    #[error("peer durably rejected envelope {envelope_id}")]
    DurableAdmissionRejected { envelope_id: uuid::Uuid },
    /// Receiver admitted the envelope-transport but rejected it at ingress
    /// for a typed policy reason (untrusted sender, full inbox, etc.). This
    /// is semantically distinct from `PeerOffline` — transport worked,
    /// policy refused.
    #[error("peer dropped at admission: {reason:?}")]
    AdmissionDropped { reason: AdmissionDropReason },
    /// The peer is a seated member that is not materialized in its process,
    /// and the wake the message needed was refused or did not finish. Not
    /// delivered: nothing was handed to the recipient, so a retry cannot
    /// duplicate it. Distinct from [`Self::PeerNotFound`], which is only for
    /// a peer that is not a member.
    #[error("peer {peer} was not woken for envelope {envelope_id}: {refusal}")]
    PeerWakeRefused {
        peer: String,
        envelope_id: uuid::Uuid,
        refusal: PeerWakeRefusal,
    },
    /// A peer response, progress or terminal, was addressed to a peer that
    /// did not send the request it answers. A response goes only to the
    /// request's verified requester, so it is refused before any transport:
    /// nothing reached anyone, and the request stays answerable. Names only
    /// the caller's addressee, never the recorded requester.
    #[error(
        "peer {addressee} is not the requester of request {in_reply_to}; a response goes only to the peer that sent the request"
    )]
    ResponseAddresseeNotRequester {
        in_reply_to: crate::interaction::InteractionId,
        addressee: PeerId,
    },
    /// The message is larger than the transport to the peer carries in one
    /// frame. It is judged before any transport: nothing reached the peer,
    /// no delivery is pending, and the same message is refused again. A
    /// smaller message can be sent, or the same content in parts.
    #[error(
        "message too large: {actual_bytes} bytes on the wire, the transport to this peer carries at most {limit_bytes}; nothing was sent"
    )]
    MessageTooLarge {
        /// The most bytes one message takes on the transport to this peer.
        limit_bytes: u64,
        /// The bytes this message takes on that transport.
        actual_bytes: u64,
        /// The largest attachment the message carries inline, if it has one.
        largest_attachment: Option<InlineAttachmentSize>,
    },
}

/// The size of an attachment a message carries inline: what the sender named
/// its media type, and the bytes of its encoded form. It says nothing of what
/// the attachment holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InlineAttachmentSize {
    pub media_type: String,
    pub bytes: u64,
}

impl InlineAttachmentSize {
    /// The size `bytes` of an inline attachment the sender named `media_type`.
    pub fn new(media_type: impl Into<String>, bytes: u64) -> Self {
        Self {
            media_type: media_type.into(),
            bytes,
        }
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum SendAndStreamError {
    #[error("send failed: {0}")]
    Send(#[from] SendError),
    #[error("stream attach failed: receipt={receipt:?}, error={error}")]
    StreamAttach {
        receipt: SendReceipt,
        error: StreamError,
    },
}

/// Where a session service's agent builds keep the durable comms identity
/// (the key pair) of each session they build with session-scoped comms:
/// in-process comms, the default transport, give every session a key pair of
/// its own. On a network transport (Tcp or Uds) the key belongs to the
/// realm's comms configuration instead, and this root is not consulted.
///
/// A session service reports it so a host that records a session's comms
/// endpoint before the session's first build (a mob's dormant seat) reads
/// the key that build loads, wherever the service's agent factory keeps it.
///
/// The reported root covers in-process (session-scoped) comms keys only,
/// whatever transport the builds' comms configuration selects. A mob host
/// whose members run on Tcp or Uds must still declare network member comms
/// (`MobBuilder::with_network_member_comms` in `meerkat-mob`): without it, a
/// dormant seat records an in-process endpoint, the member's first wake
/// refuses it with the endpoint mismatch, and the member needs a rotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionCommsIdentityRoot {
    /// Each session's key pair lives in a directory of its own,
    /// `<root>/<session id>`.
    Durable(std::path::PathBuf),
    /// The builds keep no durable session-scoped comms identity: they build
    /// no comms of their own, or keep the identity in memory only (a browser
    /// runtime).
    NotKept,
    /// The builds keep one, but its root could not be resolved (for example
    /// no home directory is set): the reason. Their own comms construction
    /// fails the same way.
    Unresolved(String),
}

// The brief types are exported with their first use from another crate: the
// mark and its topic are part of the delivery marks; the cause and the
// delivery fact stay private until the feature that writes them.
#[allow(dead_code)]
mod brief;
pub use brief::{PeerBrief, PeerBriefTopic, PeerBriefTopicError};
mod marks;
pub use marks::PeerMessageMarks;
mod marks_delivery;
pub use marks_delivery::{MarkedSendReceipt, PeerMessageMarksDelivery};
mod message_member;
pub use message_member::PeerMessageMember;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn peer_id_pubkey_derivation_matches_uuid_v5() {
        let pubkey = [42u8; 32];
        assert_eq!(
            PeerId::from_ed25519_pubkey(&pubkey).as_uuid(),
            &Uuid::new_v5(&PEER_ID_ED25519_PUBKEY_NAMESPACE, &pubkey)
        );
    }

    #[test]
    fn peer_name_validation() {
        assert!(PeerName::new("alice").is_ok());
        assert!(PeerName::new("".to_string()).is_err());
        assert!(PeerName::new("bad\x00name").is_err());
    }

    #[test]
    fn incarnation_fenced_peer_message_accepts_objective_stamp() {
        let objective_id = crate::interaction::ObjectiveId::new();
        let command = CommsCommand::IncarnationFencedPeerMessage {
            to: PeerRoute::new(PeerId::new()),
            body: "fenced work".to_string(),
            blocks: None,
            content_taint: None,
            handling_mode: HandlingMode::Queue,
            objective_id: None,
            expected_recipient: PeerRecipientIncarnation {
                mob_id: "mob".to_string(),
                agent_identity: "worker".to_string(),
                host_id: "host".to_string(),
                binding_generation: 1,
                member_session_id: "session".to_string(),
                generation: 1,
                fence_token: 7,
            },
        }
        .with_objective_id(Some(objective_id));

        assert!(matches!(
            command,
            CommsCommand::IncarnationFencedPeerMessage {
                objective_id: Some(actual),
                ..
            } if actual == objective_id
        ));
    }

    #[test]
    fn peer_directory_entry_fields() -> Result<(), String> {
        let entry = PeerDirectoryEntry {
            peer_id: PeerId::new(),
            name: PeerName::new("agent")?,
            address: PeerAddress::new(PeerTransport::Inproc, "agent"),
            source: PeerDirectorySource::Inproc,
            sendable_kinds: vec![PeerSendability::PeerMessage],
            capabilities: PeerCapabilitySet::default(),
            meta: crate::PeerMeta::default(),
        };
        assert_eq!(entry.name.as_str(), "agent");
        assert_eq!(entry.address.transport(), PeerTransport::Inproc);
        assert_eq!(entry.address.endpoint(), "agent");
        assert_eq!(entry.source, PeerDirectorySource::Inproc);
        Ok(())
    }

    #[test]
    fn peer_directory_listing_serializes_typed_source_sendability_and_capabilities()
    -> Result<(), String> {
        let entry = PeerDirectoryEntry {
            peer_id: PeerId::new(),
            name: PeerName::new("agent")?,
            address: PeerAddress::new(PeerTransport::Inproc, "agent"),
            source: PeerDirectorySource::Inproc,
            sendable_kinds: vec![PeerSendability::PeerMessage, PeerSendability::PeerRequest],
            capabilities: PeerCapabilitySet::default()
                .with_extension("vendor.echo", serde_json::json!({ "enabled": true })),
            meta: crate::PeerMeta::default(),
        };

        let value = serde_json::to_value(PeerDirectoryListing::new(vec![entry]))
            .map_err(|err| err.to_string())?;
        let peer = &value["peers"][0];

        assert_eq!(peer["source"], "inproc");
        assert_eq!(
            peer["sendable_kinds"],
            serde_json::json!(["peer_message", "peer_request"])
        );
        assert_eq!(peer["capabilities"]["version"], 1);
        assert_eq!(
            peer["capabilities"]["extensions"]["vendor.echo"]["enabled"],
            true
        );
        Ok(())
    }

    #[test]
    fn generated_trust_authority_rejects_descriptor_peer_mismatch() {
        let pubkey = [1u8; 32];
        let descriptor_peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let requested_peer_id = PeerId::from_ed25519_pubkey(&[2u8; 32]);
        let descriptor = TrustedPeerDescriptor::unsigned_with_pubkey(
            "fake",
            descriptor_peer_id.to_string(),
            pubkey,
            "inproc://fake",
        )
        .expect("valid descriptor");
        let err = CommsTrustMutationAuthority::from_generated_parts(
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
            1,
            None,
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            requested_peer_id.to_string(),
            Some(requested_peer_id.to_string()),
            Some(descriptor),
        )
        .expect_err("descriptor for another peer must not mint authority");
        assert!(
            err.contains("does not match requested"),
            "unexpected rejection: {err}"
        );
    }

    /// A generated add authority of `source`, filed under `row_owner`, for
    /// `descriptor` into the trust store of `store_peer_id`.
    fn add_authority_for_store(
        source: GeneratedCommsTrustAuthoritySourceKind,
        row_owner: GeneratedCommsTrustAuthoritySourceKind,
        operation: GeneratedCommsTrustAuthorityOperation,
        store_peer_id: PeerId,
        descriptor: &TrustedPeerDescriptor,
    ) -> CommsTrustMutationAuthority {
        CommsTrustMutationAuthority::from_generated_parts(
            source,
            1,
            None,
            row_owner,
            operation,
            descriptor.peer_id.to_string(),
            Some(store_peer_id.to_string()),
            Some(descriptor.clone()),
        )
        .expect("generated add authority")
    }

    /// A descriptor on `pubkey` at another name and address than the store
    /// that shares the key.
    fn sibling_descriptor(name: &str, pubkey: [u8; 32]) -> TrustedPeerDescriptor {
        TrustedPeerDescriptor::unsigned_with_pubkey(
            name,
            PeerId::from_ed25519_pubkey(&pubkey).to_string(),
            pubkey,
            "tcp://127.0.0.1:7001",
        )
        .expect("valid descriptor")
    }

    /// A trust store never holds its own key: the reciprocal add of an
    /// external peer wiring is refused, with its own sentence, when the
    /// descriptor's peer id is the peer id of the store it is added to (two
    /// runtimes built on one key). The same add of another peer is admitted.
    #[test]
    fn reciprocal_trust_add_under_the_stores_own_peer_id_is_refused() {
        let own_key = [3u8; 32];
        let own_peer_id = PeerId::from_ed25519_pubkey(&own_key);
        let same_key = sibling_descriptor("same-key-sibling", own_key);

        let refused = add_authority_for_store(
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust,
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            own_peer_id,
            &same_key,
        )
        .validate_public_add(Some(own_peer_id), &same_key);
        assert!(
            refused.as_ref().is_err_and(|message| {
                message.contains("never holds its own key")
                    && message.contains(&own_peer_id.to_string())
                    && message.contains("MobMachineExternalPeerReciprocalTrust")
            }),
            "a reciprocal add under the store's own peer id must be refused with its own \
             sentence, got {refused:?}"
        );

        // Control: the reciprocal add of another peer is admitted.
        let other = sibling_descriptor("other-peer", [4u8; 32]);
        let admitted = add_authority_for_store(
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust,
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            own_peer_id,
            &other,
        )
        .validate_public_add(Some(own_peer_id), &other);
        assert_eq!(admitted, Ok(()), "a reciprocal add of another peer");
    }

    /// The preflight of an add is its validation without the consume: it
    /// refuses the reciprocal add under the store's own peer id with the
    /// same sentence, leaves the authority unconsumed, and admits the
    /// reciprocal add of another peer.
    #[test]
    fn reciprocal_trust_add_preflight_under_the_stores_own_peer_id_is_refused() {
        let own_key = [3u8; 32];
        let own_peer_id = PeerId::from_ed25519_pubkey(&own_key);
        let same_key = sibling_descriptor("same-key-sibling", own_key);

        let authority = add_authority_for_store(
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust,
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            own_peer_id,
            &same_key,
        );
        let preflight = authority.preflight_public_add(Some(own_peer_id), &same_key);
        assert!(
            preflight.as_ref().is_err_and(|message| {
                message.contains("never holds its own key")
                    && message.contains(&own_peer_id.to_string())
            }),
            "the preflight of a reciprocal add under the store's own peer id must be refused \
             with the same sentence, got {preflight:?}"
        );
        // The refusal consumed nothing: the validation answers with the same
        // sentence, not with "already consumed".
        let validated = authority.validate_public_add(Some(own_peer_id), &same_key);
        assert!(
            validated
                .as_ref()
                .is_err_and(|message| message.contains("never holds its own key")),
            "the validation after a refused preflight gives the same refusal, got {validated:?}"
        );

        // Control: the preflight of a reciprocal add of another peer passes.
        let other = sibling_descriptor("other-peer", [4u8; 32]);
        let admitted = add_authority_for_store(
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerReciprocalTrust,
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring,
            GeneratedCommsTrustAuthorityOperation::PublicAdd,
            own_peer_id,
            &other,
        )
        .preflight_public_add(Some(own_peer_id), &other);
        assert_eq!(
            admitted,
            Ok(()),
            "the preflight of a reciprocal add of another peer"
        );
    }

    #[test]
    fn peer_id_parse_round_trip() {
        let id = PeerId::new();
        let parsed = PeerId::parse(&id.as_str()).expect("parse");
        assert_eq!(id, parsed);
    }

    #[test]
    fn peer_id_parse_rejects_garbage() {
        let err = PeerId::parse("not-a-uuid").expect_err("parse must reject");
        match err {
            PeerIdError::Invalid { input, .. } => assert_eq!(input, "not-a-uuid"),
        }
    }

    #[test]
    fn peer_address_display() {
        let addr = PeerAddress::new(PeerTransport::Tcp, "127.0.0.1:4200");
        assert_eq!(addr.to_string(), "tcp://127.0.0.1:4200");
    }

    #[test]
    fn peer_address_parse_round_trips_supported_schemes() {
        let cases = [
            ("inproc://agent-a", PeerTransport::Inproc, "agent-a"),
            (
                "uds:///tmp/meerkat.sock",
                PeerTransport::Uds,
                "/tmp/meerkat.sock",
            ),
            ("tcp://127.0.0.1:4200", PeerTransport::Tcp, "127.0.0.1:4200"),
        ];

        for (raw, transport, endpoint) in cases {
            let parsed = PeerAddress::parse(raw).expect("supported address parses");
            assert_eq!(parsed.transport(), transport);
            assert_eq!(parsed.endpoint(), endpoint);
            assert_eq!(parsed.to_string(), raw);
        }
    }

    #[test]
    fn peer_address_parse_rejects_unknown_scheme() {
        let err = PeerAddress::parse("http://127.0.0.1:4200")
            .expect_err("unknown transport schemes must fail closed");
        assert!(
            err.to_string().contains("unknown peer address transport"),
            "unexpected error: {err}",
        );
    }

    #[test]
    fn peer_address_parse_rejects_schemeless_input() {
        let err = PeerAddress::parse("127.0.0.1:4200")
            .expect_err("strict parser requires an address scheme");
        assert!(
            err.to_string().contains("missing transport scheme"),
            "unexpected error: {err}",
        );
    }

    #[test]
    fn input_stream_mode_roundtrip() -> Result<(), serde_json::Error> {
        let mode = InputStreamMode::ReserveInteraction;
        let serialized = serde_json::to_value(mode)?;
        assert_eq!(serialized.as_str(), Some("reserve_interaction"));
        assert_eq!(serde_json::from_value::<InputStreamMode>(serialized)?, mode);
        Ok(())
    }

    #[test]
    fn deserialize_input_with_typed_source() -> Result<(), serde_json::Error> {
        let json = r#"{"kind":"input","body":"hello","source":"webhook","handling_mode":"steer"}"#;
        let req: CommsCommandRequest = serde_json::from_str(json)?;
        match req {
            CommsCommandRequest::Input {
                body,
                source,
                handling_mode,
                ..
            } => {
                assert_eq!(body, "hello");
                assert_eq!(source, Some(InputSource::Webhook));
                assert_eq!(handling_mode, Some(HandlingMode::Steer));
            }
            other => panic!("expected input command request, got {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn deserialize_input_invalid_source_rejects_at_serde_boundary() {
        let json = r#"{"kind":"input","body":"hello","source":"webhookd"}"#;
        let err = serde_json::from_str::<CommsCommandRequest>(json)
            .expect_err("invalid source must fail deserialization");
        let msg = err.to_string();
        // serde reports "unknown variant `webhookd`, expected one of ...".
        assert!(
            msg.contains("webhookd"),
            "error should name the rejected value, got: {msg}"
        );
    }

    #[test]
    fn deserialize_unknown_kind_rejects_at_serde_boundary() {
        let json = r#"{"kind":"foobar","body":"hello"}"#;
        let err = serde_json::from_str::<CommsCommandRequest>(json)
            .expect_err("unknown kind must fail deserialization");
        let msg = err.to_string();
        assert!(
            msg.contains("foobar") || msg.contains("variant"),
            "error should mention unknown variant, got: {msg}"
        );
    }
}
