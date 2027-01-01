//! Temporary-council orchestration vocabulary (issue #159, phase 4).
//!
//! A *temporary council* is a bounded conversation between forked-participant
//! capabilities seated as ordinary members of a REAL, short-lived mob. This
//! module owns only the durable orchestration vocabulary:
//!
//!   * the validated council identity,
//!   * the per-participant custody the coordinator must hold to finish or
//!     clean up after a crash,
//!   * the bounded exchange receipts,
//!   * the immutable result (including its typed exit reason and merge
//!     outcome), and
//!   * the cleanup receipt/debt.
//!
//! It owns NO mob, member, or capability lifecycle. `MobMachine`, the member
//! machines, and `ForkedParticipantLifecycleMachine` remain canonical there,
//! and nothing here duplicates a member phase. The council record's OWN
//! lifecycle — request binding, discussion/merge advance, result sealing,
//! cleanup settlement — is owned by the canonical
//! `TemporaryCouncilLifecycleMachine` ([`crate::machines::temporary_council_lifecycle`]),
//! whose generated state the store persists. There is deliberately no
//! handwritten phase enum here.
//!
//! # Capability custody
//!
//! Each participant slot records the FULL immutable
//! [`ForkedParticipantRef`] it acquired, persisted immediately after creation
//! and BEFORE the attach. That reference is exactly what issue #159 designs
//! for a holder to carry, and holding it is what makes cleanup work for a
//! HOST-owned capability: the remote owner's record lives in the remote host's
//! store, so a coordinator that crashed between create and attach could never
//! resolve it from realm-local custody. Persisting it in the realm-scoped
//! council database is custody, not shadow lifecycle — the owner's machine
//! still decides every attach/release/revoke verdict.
//!
//! The reference redacts its bearer token in `Debug` and has no `Display`, so
//! it cannot reach a log line by accident. The council RESULT never carries it:
//! results carry non-secret provenance only.

use crate::forked_participant::{
    ForkedParticipantAttachmentId, ForkedParticipantCleanupId, ForkedParticipantOperationScope,
    ForkedParticipantOwnerRoute, ForkedParticipantProvenance, ForkedParticipantRef,
    ForkedParticipantRequestId, ForkedParticipantReusePolicy, ForkedParticipantRevocationId,
    MAX_FORKED_PARTICIPANT_TTL,
};
use crate::ids::ProfileName;
use crate::ids::{AgentIdentity, MobId};
use chrono::{DateTime, Utc};
use meerkat_core::SessionId;
use serde::{Deserialize, Deserializer, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Maximum canonical length of a caller-supplied council identity.
pub const MAX_TEMPORARY_COUNCIL_ID_LEN: usize = 128;

/// Maximum number of participants one council may seat.
pub const MAX_TEMPORARY_COUNCIL_PARTICIPANTS: usize = 8;

/// Maximum number of sequential discussion rounds.
pub const MAX_TEMPORARY_COUNCIL_ROUNDS: u32 = 16;

/// Maximum number of individual participant exchanges across all rounds.
pub const MAX_TEMPORARY_COUNCIL_EXCHANGES: u32 = 64;

/// Maximum receiver-bounded byte cap for a single exchange or merge result.
pub const MAX_TEMPORARY_COUNCIL_RESULT_BYTES: usize = 64 * 1024;

/// Minimum receiver-bounded byte cap. Mirrors the bounded-helper contract's
/// requirement that the explicit truncation marker always fits.
pub const MIN_TEMPORARY_COUNCIL_RESULT_BYTES: usize = 256;

/// Absolute ceiling on a council deadline.
///
/// A council may never outlive the capabilities it seats, so this is pinned to
/// the forked-participant TTL cap rather than chosen independently.
pub const MAX_TEMPORARY_COUNCIL_DURATION: Duration = MAX_FORKED_PARTICIPANT_TTL;

/// Whether a council's custody survives process restart.
///
/// This is an explicit caller declaration, never an inference. A council that
/// declares `Durable` is refused unless the state's council store actually
/// survives a restart, so crash recovery is never silently promised on top of
/// in-memory custody. `ProcessBound` is the opt-in for tests, embedders, and
/// ephemeral surfaces: it says out loud that a process death loses the record
/// and the source capability TTL is the only remaining backstop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilDurability {
    /// Custody must survive process restart; crash recovery is guaranteed.
    Durable,
    /// Custody is process-bound; a process death loses the record.
    ProcessBound,
}

/// What a [`crate::store::TemporaryCouncilStore`] backend actually provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilStoreDurability {
    /// Records survive process restart.
    Durable,
    /// Records live only for this process.
    ProcessBound,
}

impl TemporaryCouncilStoreDurability {
    /// Whether this backend satisfies a caller's declared requirement.
    #[must_use]
    pub const fn satisfies(self, required: TemporaryCouncilDurability) -> bool {
        matches!(
            (required, self),
            (TemporaryCouncilDurability::Durable, Self::Durable)
                | (TemporaryCouncilDurability::ProcessBound, _)
        )
    }
}

/// Explicit version of the canonical council request fingerprint shape.
pub const TEMPORARY_COUNCIL_FINGERPRINT_VERSION: u32 = 1;

/// Deterministic prefix of every council-owned temporary mob id.
///
/// The form is reserved: only a council's own create makes a mob under an
/// id that starts with it (see [`is_temporary_council_mob_id`]).
pub const TEMPORARY_COUNCIL_MOB_ID_PREFIX: &str = "council--";

/// Whether `mob_id` has the form reserved for the mob a temporary council
/// runs in: it starts with [`TEMPORARY_COUNCIL_MOB_ID_PREFIX`].
///
/// The form says nothing about which mob holds the id. A mob stored under
/// such an id before the form was reserved, or one a host built itself, is
/// an ordinary mob; whether a mob is a council's own is decided by the
/// council's record ([`TemporaryCouncilMobCustody`]), never by the id.
#[must_use]
pub fn is_temporary_council_mob_id(mob_id: &MobId) -> bool {
    mob_id.as_str().starts_with(TEMPORARY_COUNCIL_MOB_ID_PREFIX)
}

/// The refusal of an ordinary mob under an id of the form temporary
/// councils own ([`is_temporary_council_mob_id`]): the definition error
/// every invalid definition answers with, naming the reserved identifier at
/// `id`. Every create that refuses the form answers with this diagnostic.
#[must_use]
pub fn reserved_temporary_council_mob_id_refusal(mob_id: &MobId) -> crate::MobError {
    crate::MobError::DefinitionError(vec![crate::Diagnostic {
        code: crate::DiagnosticCode::ReservedSystemIdentifier,
        message: format!(
            "mob id '{mob_id}' has the form reserved for temporary councils \
             ('{TEMPORARY_COUNCIL_MOB_ID_PREFIX}...'); choose another id"
        ),
        location: Some("id".to_string()),
        severity: crate::DiagnosticSeverity::Error,
    }])
}

/// What a council's record holds about the temporary mob the council
/// creates.
///
/// Custody, like a participant's capability reference: the mob's lifecycle
/// stays with the mob itself, and this names which mob the council may act
/// on. A mob id is free again once its mob is destroyed, so the id alone
/// does not say whether the mob found under it is the council's; the
/// incarnation its create minted does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilMobCustody {
    /// No create was issued for this council. A mob found under the
    /// council's mob id is not the council's.
    NotCreated,
    /// The council's create was issued and its outcome is not durably
    /// known: the coordinator persisted the intent and then crashed, or the
    /// create failed. A mob the council created may exist.
    Creating,
    /// The council's create made the mob that runs at `incarnation`. Only
    /// that incarnation is the council's: seating uses it, and cleanup
    /// retires seats in it and destroys it, and no other mob that holds the
    /// same id.
    Created {
        /// The incarnation the council's create minted.
        incarnation: meerkat_core::service::MobIncarnationId,
    },
}

/// Rejection of a malformed council identity.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TemporaryCouncilIdentityError {
    /// The identity was empty or whitespace only.
    #[error("temporary council id must not be empty")]
    Empty,
    /// The identity exceeded [`MAX_TEMPORARY_COUNCIL_ID_LEN`].
    #[error("temporary council id must not exceed {MAX_TEMPORARY_COUNCIL_ID_LEN} bytes")]
    TooLong,
    /// The identity was not already in canonical (trimmed) form.
    #[error("temporary council id must be supplied in canonical trimmed form")]
    NonCanonical,
    /// The identity carried a character outside the canonical alphabet.
    #[error(
        "temporary council id may only contain ASCII alphanumerics, '-', or '_' (found {found:?})"
    )]
    IllegalCharacter {
        /// The first rejected character.
        found: char,
    },
}

/// Validated, canonical identity of one temporary council.
///
/// The alphabet is restricted so the identity can be embedded verbatim in a
/// deterministic [`MobId`], a capability request id, an attachment id, and a
/// delivery idempotency key without any escaping step that could collide.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct TemporaryCouncilId(String);

impl TemporaryCouncilId {
    /// Validate and wrap a caller-supplied council identity.
    ///
    /// The id is embedded verbatim in the temporary mob id and therefore in
    /// every participant's comms name, whose components allow only ASCII
    /// alphanumerics, '-' and '_'. Accepting anything else would admit a
    /// council that can never seat a member, so construction refuses it.
    pub fn new(raw: impl AsRef<str>) -> Result<Self, TemporaryCouncilIdentityError> {
        Self::validate(raw.as_ref(), |c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
        })
    }

    /// Decode a stored identity. Records written before the alphabet was
    /// tightened may contain '.' or ':'; they still load (they are sealed
    /// history whose councils could not seat), but no new council is
    /// admitted under such an id.
    fn decode_stored(raw: &str) -> Result<Self, TemporaryCouncilIdentityError> {
        Self::validate(raw, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')
        })
    }

    fn validate(
        raw: &str,
        allowed: impl Fn(char) -> bool,
    ) -> Result<Self, TemporaryCouncilIdentityError> {
        if raw.is_empty() {
            return Err(TemporaryCouncilIdentityError::Empty);
        }
        if raw.trim() != raw {
            return Err(TemporaryCouncilIdentityError::NonCanonical);
        }
        if raw.len() > MAX_TEMPORARY_COUNCIL_ID_LEN {
            return Err(TemporaryCouncilIdentityError::TooLong);
        }
        if let Some(found) = raw.chars().find(|c| !allowed(*c)) {
            return Err(TemporaryCouncilIdentityError::IllegalCharacter { found });
        }
        Ok(Self(raw.to_owned()))
    }

    /// Borrow the validated identity.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Deterministic temporary [`MobId`] this council owns.
    ///
    /// The same council id always names the same temporary mob, so a retry
    /// after a crash finds (rather than duplicates) the real mob it created.
    #[must_use]
    pub fn temporary_mob_id(&self) -> MobId {
        MobId::from(format!("{TEMPORARY_COUNCIL_MOB_ID_PREFIX}{}", self.0))
    }

    /// The council whose temporary mob id `mob_id` would be: the inverse of
    /// [`Self::temporary_mob_id`]. `None` when `mob_id` does not have the
    /// reserved form or what follows the prefix is no council id a record
    /// can be stored under. It names a council identity only; whether such
    /// a council exists, and whether the mob under `mob_id` is its own, is
    /// its record's to say.
    #[must_use]
    pub fn of_temporary_mob_id(mob_id: &MobId) -> Option<Self> {
        let council = mob_id
            .as_str()
            .strip_prefix(TEMPORARY_COUNCIL_MOB_ID_PREFIX)?;
        Self::decode_stored(council).ok()
    }

    /// Deterministic capability request id for one participant slot.
    pub fn capability_request_id(
        &self,
        order: u32,
    ) -> Result<ForkedParticipantRequestId, crate::forked_participant::ForkedParticipantIdentityError>
    {
        ForkedParticipantRequestId::new(format!("council:{}:p{order}", self.0))
    }

    /// Deterministic attachment id for one participant slot.
    pub fn attachment_id(
        &self,
        order: u32,
    ) -> Result<
        ForkedParticipantAttachmentId,
        crate::forked_participant::ForkedParticipantIdentityError,
    > {
        ForkedParticipantAttachmentId::new(format!("council:{}:p{order}", self.0))
    }

    /// Deterministic delivery idempotency key for one exchange slot.
    #[must_use]
    pub fn delivery_idempotency_key(&self, round: u32, order: u32, purpose: &str) -> String {
        format!("council:{}:{purpose}:r{round}:p{order}", self.0)
    }
}

impl std::fmt::Display for TemporaryCouncilId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TemporaryCouncilId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::decode_stored(&raw).map_err(serde::de::Error::custom)
    }
}

/// How far capability acquisition got for one participant slot.
///
/// The distinction that matters is `Pending`: the coordinator persisted the
/// INTENT to call the source owner and then either crashed or failed its
/// post-create commit. A capability may or may not exist. Cleanup must treat
/// that as an explicit ambiguity. The deterministic request identity alone
/// proves neither ownership of a capability nor its absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilAcquisition {
    /// No create call has been issued for this slot.
    NotAttempted,
    /// The create call was issued; its outcome is not durably known.
    Pending,
    /// The exact capability reference is durably held.
    Acquired,
    /// A capability WAS returned but its custody commit did not succeed.
    ///
    /// The in-memory reference was re-committed on a best-effort second write;
    /// if that also failed the record stays `Pending`. Either way the slot is
    /// never reported as "nothing was created".
    Ambiguous,
    /// The create call came back with the typed fork instruction refusal:
    /// the source host's policy refused the participant's fork before the
    /// owner committed anything.
    ///
    /// Recorded in the same write that seals the council's typed exit, so
    /// nothing exists for the slot and cleanup neither revokes nor records
    /// debt for it. Every other create failure stays `Pending`.
    Refused,
}

impl TemporaryCouncilAcquisition {
    /// Whether a capability may exist for this slot.
    ///
    /// `Pending` answers TRUE: the honest reading of an unknown create outcome
    /// is "may exist", so cleanup reconciles instead of assuming absence.
    /// `Refused` answers false: the owner refused the create, typed, before
    /// committing anything.
    #[must_use]
    pub const fn may_exist(self) -> bool {
        !matches!(self, Self::NotAttempted | Self::Refused)
    }

    /// Whether the exact reference is durably held.
    #[must_use]
    pub const fn is_resolved(self) -> bool {
        matches!(self, Self::Acquired | Self::Ambiguous)
    }
}

/// Durable custody for one council participant slot.
///
/// Every field is either caller intent that must survive a crash, or a
/// reference to authority owned elsewhere. Nothing here is a copy of a
/// capability bearer token or of live member state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilParticipantCustody {
    /// Deterministic slot order. Also the turn order within a round.
    pub order: u32,
    /// Deterministic role label carried into provenance.
    pub role: String,
    /// Mob that owns the source member being forked.
    pub source_mob_id: MobId,
    /// Source member identity in `source_mob_id`.
    pub source_identity: AgentIdentity,
    /// Identity this participant is seated under in the temporary mob.
    pub target_identity: AgentIdentity,
    /// Profile name resolved from the caller-supplied definition template.
    pub target_profile: ProfileName,
    /// Granted operation scope.
    pub scope: ForkedParticipantOperationScope,
    /// Deterministic capability request id.
    ///
    /// Stable request identity used for source-owner replay and correlation.
    /// The council also persists the immutable capability it holds below,
    /// because a remote owner's store is not locally readable during recovery.
    pub capability_request_id: ForkedParticipantRequestId,
    /// Non-secret correlation hint of the acquired capability, once created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_correlation_hint: Option<String>,
    /// The FULL immutable capability reference, persisted immediately after
    /// creation and BEFORE the attach.
    ///
    /// This is the holder-side custody issue #159 designs for. Cleanup and
    /// crash recovery present this exact reference to
    /// `MobHandle::revoke_forked_participant`, which routes by the
    /// reference's OWN owner route — so a HOST-owned capability is revocable
    /// at its owning host even when this realm's stores never held its record
    /// and even after the source member or mob is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_ref: Option<ForkedParticipantRef>,
    /// Deterministic attachment id used for the attached spawn.
    pub attachment_id: ForkedParticipantAttachmentId,
    /// How far capability acquisition got for this slot.
    pub acquisition: TemporaryCouncilAcquisition,
    /// Whether the attached spawn was durably observed to succeed.
    pub seated: bool,
    /// Fork session the seated member resumed, once seated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seated_session_id: Option<SessionId>,
    /// Persisted before retiring a host seat so recovery can replay the same
    /// actor barrier after losing its reply. The scope alone proves no release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_retirement_scope: Option<crate::MemberDeliveryScope>,
    /// Exact host attachment confirmed by a scoped retirement barrier. Older
    /// receipts could count a missing member as released, so those summaries
    /// cannot substitute for this acknowledgement on a later cleanup pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_release: Option<ForkedParticipantAttachmentId>,
}

impl TemporaryCouncilParticipantCustody {
    /// Return the original capability only when its immutable bindings
    /// match this slot. A reservation under the same request name alone
    /// cannot establish whether this coordinator acquired it.
    pub fn held_capability(&self) -> Result<ForkedParticipantRef, &'static str> {
        let capability = self
            .capability_ref
            .as_ref()
            .ok_or("acquisition is ambiguous: the exact capability reference was not recorded")?;
        if capability.revocation_id()
            != &ForkedParticipantRevocationId::for_request(&self.capability_request_id)
            || capability.cleanup_id()
                != &ForkedParticipantCleanupId::for_request(&self.capability_request_id)
            || capability.source_identity() != &self.source_identity
            || capability.scope() != self.scope
            || capability.reuse() != ForkedParticipantReusePolicy::OneShot
        {
            return Err("the held capability does not match the council slot");
        }
        Ok(capability.clone())
    }

    /// Whether this slot may hold a capability that was never attached.
    ///
    /// A create or attach may have committed before the coordinator lost
    /// its reply. Cleanup must reconcile the exact capability and keep a
    /// pending revocation owed until the attachment owner confirms release.
    #[must_use]
    pub const fn acquired_but_unattached(&self) -> bool {
        self.acquisition.may_exist() && !self.seated
    }
}

/// Non-secret provenance of the exact capability one participant was seated
/// under.
///
/// This is what makes a council result provenance-carrying per issue #159: it
/// names the source transcript the branch was forked from, its prefix digest,
/// the owning route, the fork session identity, and the granted scope, expiry
/// and reuse policy. It deliberately carries NO capability bearer token — the
/// bearer stays in capability custody and in the council record, never in a
/// returned result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilCapabilityProvenance {
    /// Typed route to the runtime that owns the capability.
    pub owner_route: ForkedParticipantOwnerRoute,
    /// Fork session the seated branch resumed.
    pub fork_session_id: SessionId,
    /// Exact source transcript provenance: source session, selected prefix
    /// length, and the prefix digest the owner computed.
    pub source_provenance: ForkedParticipantProvenance,
    /// Operations the holder was granted.
    pub scope: ForkedParticipantOperationScope,
    /// Reuse policy the capability was minted under.
    pub reuse: ForkedParticipantReusePolicy,
    /// Absolute expiry of the capability.
    pub expires_at: DateTime<Utc>,
    /// Non-secret correlation hint of the capability.
    pub correlation_hint: String,
}

impl TemporaryCouncilCapabilityProvenance {
    /// Project the non-secret provenance of an acquired capability.
    ///
    /// The bearer token is deliberately not read here: a result must be safe to
    /// hand to the council's caller.
    #[must_use]
    pub fn from_reference(capability: &ForkedParticipantRef) -> Self {
        Self {
            owner_route: capability.owner_route().clone(),
            fork_session_id: capability.fork_session_id().clone(),
            source_provenance: capability.provenance().clone(),
            scope: capability.scope(),
            reuse: capability.reuse(),
            expires_at: capability.expires_at(),
            correlation_hint: capability.capability_id().correlation_hint(),
        }
    }
}

/// Non-secret provenance of one participant, carried in the immutable result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilParticipantProvenance {
    /// Deterministic slot order.
    pub order: u32,
    /// Deterministic role label.
    pub role: String,
    /// Mob that owned the source member.
    pub source_mob_id: MobId,
    /// Source member identity.
    pub source_identity: AgentIdentity,
    /// Identity the participant was seated under.
    pub target_identity: AgentIdentity,
    /// Granted operation scope.
    pub scope: ForkedParticipantOperationScope,
    /// Deterministic capability request id (non-secret idempotency
    /// correlation, not custody).
    pub capability_request_id: ForkedParticipantRequestId,
    /// Exact non-secret capability provenance, once a capability was acquired.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability: Option<TemporaryCouncilCapabilityProvenance>,
    /// Attachment id the temporary mob held.
    pub attachment_id: ForkedParticipantAttachmentId,
    /// Whether the participant was actually seated.
    pub seated: bool,
}

/// Terminal classification of one bounded exchange.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilExchangeOutcome {
    /// The delivery identity is durably recorded but no terminal was observed.
    ///
    /// A record left in this state is what a coordinator crash looks like.
    Pending,
    /// The exchange committed an exact receiver-bounded turn.
    Completed {
        /// Receiver-bounded compact text.
        text: String,
        /// Whether the receiver bound truncated the member's output.
        truncated: bool,
        /// Session the committed turn belongs to.
        session_id: SessionId,
        /// When the terminal was observed.
        completed_at: DateTime<Utc>,
    },
    /// The exchange failed, timed out, or was cancelled.
    Failed {
        /// Typed detail, already bounded by the caller.
        detail: String,
        /// When the failure was observed.
        failed_at: DateTime<Utc>,
    },
}

/// Durable receipt of one participant turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilExchangeReceipt {
    /// Zero-based round index.
    pub round: u32,
    /// Monotonic exchange sequence across the whole council.
    pub sequence: u32,
    /// Participant slot order.
    pub participant_order: u32,
    /// Identity the turn was delivered to.
    pub target_identity: AgentIdentity,
    /// Deterministic delivery idempotency key persisted BEFORE the send.
    pub delivery_idempotency_key: String,
    /// Deterministic delivery correlation id persisted BEFORE the send.
    pub delivery_correlation_id: String,
    /// When the send was recorded.
    pub started_at: DateTime<Utc>,
    /// Terminal classification.
    pub outcome: TemporaryCouncilExchangeOutcome,
}

impl TemporaryCouncilExchangeReceipt {
    /// Committed bounded text, when the exchange completed.
    #[must_use]
    pub fn completed_text(&self) -> Option<&str> {
        match &self.outcome {
            TemporaryCouncilExchangeOutcome::Completed { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }

    /// Whether the receiver bound truncated this exchange.
    #[must_use]
    pub const fn truncated(&self) -> bool {
        matches!(
            self.outcome,
            TemporaryCouncilExchangeOutcome::Completed {
                truncated: true,
                ..
            }
        )
    }
}

/// A participant's UNVERIFIED, typed claim about an artifact it says it
/// produced.
///
/// This is deliberately NOT [`meerkat_core::artifact::ArtifactHandle`]. That
/// type names a Meerkat-durable artifact by canonical `ArtifactId` and implies
/// the artifact exists in an `ArtifactStore`; this type is a bounded reference
/// a council participant emitted and the council parsed. The council performs
/// no store lookup, no fetch, and no existence check, so calling it a durable
/// artifact handle would assert something no one verified.
///
/// It is a reference, never an inlined body: the artifact merge policy exists
/// precisely so a council does not copy content back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilArtifactClaim {
    /// Participant-reported location. Not resolved or validated by the council.
    pub uri: String,
    /// Optional media type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
    /// Optional content digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Optional byte length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_len: Option<u64>,
}

/// What the explicit merge-back policy actually produced.
///
/// No variant carries a whole transcript, and no variant mutates the caller's
/// session: merge-back is a returned value, never an implicit parent write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilMergeOutcome {
    /// Observation only: provenance and confirmation, no content.
    NoMerge {
        /// Participants confirmed seated at merge time.
        confirmed_participants: Vec<AgentIdentity>,
    },
    /// One bounded natural-language summary from the named finalizer.
    BoundedTextSummary {
        /// Participant that produced the summary.
        finalizer: AgentIdentity,
        /// Receiver-bounded summary text.
        text: String,
        /// Whether the receiver bound truncated the summary.
        truncated: bool,
    },
    /// One strict-JSON structured result, validated against the caller's
    /// declared contract.
    StructuredResult {
        /// Participant that produced the value.
        finalizer: AgentIdentity,
        /// Contract the value was validated against.
        contract: TemporaryCouncilStructuredContractIdentity,
        /// Strictly parsed and schema-valid JSON value.
        value: serde_json::Value,
        /// Whether the receiver bound truncated the raw output before parsing.
        truncated: bool,
    },
    /// Explicitly selected COUNCIL EXCHANGES, by their exchange sequence.
    ///
    /// The selection domain is deliberately the council's own bounded
    /// exchange receipts, NOT the seated fork session's transcript. A fork
    /// session begins with the inherited source prefix (system instructions,
    /// prior user turns, prior assistant turns), so indexing it would let a
    /// low index exfiltrate source-context content the council never
    /// produced. No inherited prefix message is selectable by construction:
    /// this variant can only ever name text a council participant emitted in
    /// response to a council prompt.
    SelectedTranscript {
        /// Participant whose council exchanges were selected.
        participant: AgentIdentity,
        /// The exact exchange sequences that were requested and found.
        exchange_sequences: Vec<u32>,
        /// One bounded excerpt per returned sequence, in the same order.
        excerpts: Vec<TemporaryCouncilSelectedExchange>,
        /// Whether the total byte cap truncated the selection.
        truncated: bool,
    },
    /// A typed, participant-reported artifact reference.
    ///
    /// The claim is parsed and bounded, never resolved: see
    /// [`TemporaryCouncilArtifactClaim`].
    DurableArtifactReference {
        /// Participant that produced the claim.
        participant: AgentIdentity,
        /// Parsed typed claim. UNVERIFIED by the council.
        claim: TemporaryCouncilArtifactClaim,
    },
    /// The council terminated before merge was attempted.
    NotAttempted {
        /// Why the merge never ran.
        reason: String,
    },
    /// The merge ran and failed in a typed, non-fatal way.
    Failed {
        /// Which policy failed.
        policy: TemporaryCouncilMergePolicyKind,
        /// Typed detail.
        detail: String,
    },
}

/// One selected council exchange, with its own provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilSelectedExchange {
    /// Council-wide exchange sequence.
    pub sequence: u32,
    /// Round the exchange belongs to.
    pub round: u32,
    /// Participant slot that produced it.
    pub participant_order: u32,
    /// Identity that produced it.
    pub target_identity: AgentIdentity,
    /// Bounded excerpt of the exchange's own receiver-bounded text.
    pub text: String,
    /// Whether this excerpt was cut by the selection's total byte cap.
    pub truncated: bool,
}

/// Stable discriminant of the caller's merge-back policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilMergePolicyKind {
    /// Bounded text summary.
    BoundedTextSummary,
    /// Strict-JSON structured result.
    StructuredResult,
    /// Selected transcript indices.
    SelectedTranscript,
    /// Durable artifact reference.
    DurableArtifactReference,
    /// No merge.
    NoMerge,
}

/// Non-secret identity of the structured-result contract a value satisfied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilStructuredContractIdentity {
    /// Caller-stable contract identity.
    pub schema_id: String,
    /// Caller-declared contract version.
    pub schema_version: u32,
    /// Digest of the exact JSON Schema the value was validated against.
    pub schema_digest: String,
}

/// Why the council stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilExitReason {
    /// The configured round schedule ran to completion within bounds.
    Completed,
    /// The exchange budget cut the round schedule short.
    MaxExchangesReached,
    /// The absolute deadline elapsed.
    DeadlineExceeded,
    /// One participant could not be seated.
    ParticipantSeatingFailed {
        /// Slot that failed.
        participant_order: u32,
        /// Typed detail.
        detail: String,
    },
    /// The requested topology could not be fully wired.
    WiringIncomplete {
        /// Typed detail, including the observed wiring report.
        detail: String,
    },
    /// One exchange failed terminally.
    ExchangeFailed {
        /// Round the failure occurred in.
        round: u32,
        /// Identity the turn was delivered to.
        target_identity: AgentIdentity,
        /// Typed detail.
        detail: String,
    },
    /// The coordinator process died before committing a result.
    ///
    /// Recovery commits this reason rather than silently re-executing: a
    /// re-run would duplicate model work and result delivery.
    CoordinatorInterrupted,
    /// One participant's source mob id names a different mob from the one
    /// the convener was admitted to: that mob was destroyed and another
    /// created under its id before the participant was seated. Nothing of
    /// the new mob is forked.
    ParticipantSourceReplaced {
        /// Slot that was refused.
        participant_order: u32,
        /// The source mob id, which now names the other mob.
        source_mob_id: MobId,
    },
    /// One participant's fork was refused before any child was committed:
    /// the child would inherit activated host instructions that the source
    /// mob host's fork instruction policy does not carry into it. Local and
    /// placed sources report the same refusal.
    ParticipantForkInstructionRefused {
        /// Slot that was refused.
        participant_order: u32,
        /// The typed refusal.
        refusal: meerkat_core::ForkInstructionRefusal,
    },
}

impl TemporaryCouncilExitReason {
    /// Whether the council reached a complete, non-partial conclusion.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        matches!(self, Self::Completed)
    }

    /// Whether the council failed rather than ending within its bounds.
    ///
    /// Bound-limited ends (`MaxExchangesReached`, `DeadlineExceeded`) still
    /// carry a usable partial result and are not failures.
    #[must_use]
    pub const fn is_failure(&self) -> bool {
        matches!(
            self,
            Self::ParticipantSeatingFailed { .. }
                | Self::WiringIncomplete { .. }
                | Self::ExchangeFailed { .. }
                | Self::CoordinatorInterrupted
                | Self::ParticipantSourceReplaced { .. }
                | Self::ParticipantForkInstructionRefused { .. }
        )
    }
}

/// Immutable result of one temporary council.
///
/// Persisted BEFORE cleanup runs, so it stays valid even when cleanup later
/// fails. Cleanup status is reported separately in
/// [`TemporaryCouncilCleanupReceipt`] and never folded into this value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilResult {
    /// Council identity.
    pub council_id: TemporaryCouncilId,
    /// Canonical fingerprint of the request that produced this result.
    pub request_fingerprint: String,
    /// The real temporary mob the council ran in.
    pub temporary_mob_id: MobId,
    /// Why the council stopped.
    pub exit_reason: TemporaryCouncilExitReason,
    /// Number of rounds that completed at least one exchange.
    pub rounds_completed: u32,
    /// Every bounded exchange receipt, in order.
    pub exchanges: Vec<TemporaryCouncilExchangeReceipt>,
    /// Explicit merge-back outcome.
    pub merge: TemporaryCouncilMergeOutcome,
    /// Non-secret provenance for each participant slot.
    pub participants: Vec<TemporaryCouncilParticipantProvenance>,
    /// Number of exchanges whose text was truncated by the receiver bound.
    pub truncated_exchange_count: u32,
    /// Whether the merge output was truncated by its own byte cap.
    pub merge_truncated: bool,
    /// The durability the caller declared and the store honoured.
    pub durability: TemporaryCouncilDurability,
    /// When the result was sealed.
    pub concluded_at: DateTime<Utc>,
}

/// Who convened a council through the agent-facing `council` tool.
///
/// The tool writes it once, with the council's first durable record, from
/// the session its surface is bound to: never from a tool argument, a
/// request or any other caller-supplied value. A council a host runs
/// directly records none.
///
/// Part of the record's immutable request binding, and outside the request
/// fingerprint: the council machine never reads it, and a replay or a joined
/// call under the same council id leaves it as first written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TemporaryCouncilConvener {
    /// The convener's session.
    pub session_id: SessionId,
}

impl TemporaryCouncilConvener {
    /// The convener that runs on `session_id`.
    #[must_use]
    pub fn new(session_id: SessionId) -> Self {
        Self { session_id }
    }
}

/// The detached tool job waiting on a council's outcome.
///
/// A convener that runs a council detached gets a job id back and expects
/// the council's outcome in its transcript when the council ends. The live
/// process delivers it from a process-local task; this binding is the
/// durable half, so a restarted host can still deliver the sealed outcome
/// (or the typed interrupted one) to the convener, once, under the same
/// idempotency key the live delivery uses.
///
/// Sidecar, not lifecycle truth: the council machine never reads it and it is
/// not part of the request fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilJobBinding {
    /// The convener's background job id.
    pub job_id: String,
    /// The convener's session, which receives the outcome.
    pub owner_session_id: SessionId,
    /// When a restart re-link confirmed the outcome was delivered to the
    /// convener. Absent while delivery is still owed, or when the live
    /// process delivered it and no restart has looked since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<DateTime<Utc>>,
    /// Identity of the convener's staged run, retained at dispatch when its
    /// native owner recorded one. The outcome resumes exactly this work;
    /// identity only, never a permission. `None` on a host without a native
    /// work authorization host and in records written before this field
    /// existed; such a record cannot resume work on a governed runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
    /// The council's outcome as delivered to the convener, recorded once
    /// when it is known and never changed. Records written before this field
    /// existed have none: a governed runtime cannot confirm their outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TemporaryCouncilJobTerminal>,
}

/// A detached council's committed outcome, exactly as it is delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemporaryCouncilJobTerminal {
    pub status: meerkat_core::event::BackgroundJobTerminalStatus,
    /// The outcome as delivered.
    pub outcome: serde_json::Value,
    /// [`crate::detached_outcome_digest`] of `outcome`, computed once.
    pub result_digest: String,
}

impl TemporaryCouncilJobBinding {
    /// Bind a council to the convener's background job.
    #[must_use]
    pub fn new(job_id: impl Into<String>, owner_session_id: SessionId) -> Self {
        Self {
            job_id: job_id.into(),
            owner_session_id,
            settled_at: None,
            retained_work: None,
            terminal: None,
        }
    }

    /// Retain the convener's staged-run identity with the binding.
    #[must_use]
    pub fn with_retained_work(
        mut self,
        retained_work: Option<meerkat_core::retained_work::RetainedWorkIdentity>,
    ) -> Self {
        self.retained_work = retained_work;
        self
    }
}

/// One unpaid cleanup obligation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilCleanupDebt {
    /// What could not be cleaned (mob id, participant slot, capability id).
    pub subject: String,
    /// Typed detail of the failure.
    pub detail: String,
}

/// Durable receipt of one cleanup attempt.
///
/// Retained (and overwritten by later attempts) until `settled` is true, so a
/// retry can converge instead of losing the obligation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryCouncilCleanupReceipt {
    /// When this attempt ran.
    pub attempted_at: DateTime<Utc>,
    /// Number of cleanup attempts including this one.
    pub attempts: u32,
    /// Whether the temporary mob is gone.
    pub temporary_mob_destroyed: bool,
    /// Seated slots whose exact attachment release was confirmed, including
    /// receipts recovered after the original retirement answer was lost.
    pub released_participants: Vec<u32>,
    /// Participant slots whose acquired-but-unattached capability was
    /// explicitly revoked.
    pub revoked_participants: Vec<u32>,
    /// Outstanding obligations. Empty means the attempt fully converged.
    pub debts: Vec<TemporaryCouncilCleanupDebt>,
    /// Whether the bounded cleanup budget expired with work still outstanding.
    ///
    /// The council result is already sealed and immutable at this point, so
    /// the caller is handed that result plus this pending receipt rather than
    /// being held past its deadline by a stuck teardown. The obligation stays
    /// durable and a later sweep retries it.
    pub budget_exhausted: bool,
}

/// How a cleanup attempt ended, as a single typed verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TemporaryCouncilCleanupStatus {
    /// Every obligation was discharged.
    Settled,
    /// Cleanup ran to completion and retained typed debt.
    Debt,
    /// The bounded cleanup budget expired with work still outstanding.
    Pending,
}

impl TemporaryCouncilCleanupReceipt {
    /// Read the published attempt summary. Only a lifecycle transition
    /// against the original custody can establish slot coverage. Never
    /// use this view to authorize settlement.
    #[must_use]
    pub fn settled(&self) -> bool {
        self.temporary_mob_destroyed && self.debts.is_empty() && !self.budget_exhausted
    }

    /// Typed verdict for this attempt.
    #[must_use]
    pub fn status(&self) -> TemporaryCouncilCleanupStatus {
        if self.settled() {
            TemporaryCouncilCleanupStatus::Settled
        } else if self.budget_exhausted {
            TemporaryCouncilCleanupStatus::Pending
        } else {
            TemporaryCouncilCleanupStatus::Debt
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn council_id_rejects_non_canonical_and_illegal_text() {
        assert_eq!(
            TemporaryCouncilId::new(""),
            Err(TemporaryCouncilIdentityError::Empty)
        );
        assert_eq!(
            TemporaryCouncilId::new(" pad "),
            Err(TemporaryCouncilIdentityError::NonCanonical)
        );
        assert_eq!(
            TemporaryCouncilId::new("a".repeat(MAX_TEMPORARY_COUNCIL_ID_LEN + 1)),
            Err(TemporaryCouncilIdentityError::TooLong)
        );
        assert_eq!(
            TemporaryCouncilId::new("has space"),
            Err(TemporaryCouncilIdentityError::IllegalCharacter { found: ' ' })
        );
        assert_eq!(
            TemporaryCouncilId::new("has/slash"),
            Err(TemporaryCouncilIdentityError::IllegalCharacter { found: '/' })
        );
        assert_eq!(
            TemporaryCouncilId::new("agent:0f1e"),
            Err(TemporaryCouncilIdentityError::IllegalCharacter { found: ':' }),
            "a council id must yield a comms-safe temporary mob id"
        );
        assert_eq!(
            TemporaryCouncilId::new("council.v2"),
            Err(TemporaryCouncilIdentityError::IllegalCharacter { found: '.' })
        );
        let legacy: TemporaryCouncilId =
            serde_json::from_str("\"agent:0f1e\"").expect("stored legacy ids still decode");
        assert_eq!(legacy.as_str(), "agent:0f1e");
        let ok = TemporaryCouncilId::new("council-A-1_2-x").expect("canonical id");
        assert_eq!(ok.as_str(), "council-A-1_2-x");
    }

    #[test]
    fn the_council_mob_id_form_is_the_prefix_and_round_trips_to_its_council() {
        let id = TemporaryCouncilId::new("demo").expect("id");
        let mob_id = id.temporary_mob_id();
        assert!(is_temporary_council_mob_id(&mob_id));
        assert_eq!(TemporaryCouncilId::of_temporary_mob_id(&mob_id), Some(id));
        // One hyphen is an ordinary id, and so is the prefix elsewhere.
        for ordinary in ["council-demo", "my-council--demo", "council", "demo"] {
            let ordinary = MobId::from(ordinary);
            assert!(!is_temporary_council_mob_id(&ordinary), "{ordinary}");
            assert_eq!(TemporaryCouncilId::of_temporary_mob_id(&ordinary), None);
        }
        // The form without a council id a record can be stored under.
        for no_council in ["council--", "council--has space"] {
            let no_council = MobId::from(no_council);
            assert!(is_temporary_council_mob_id(&no_council), "{no_council}");
            assert_eq!(TemporaryCouncilId::of_temporary_mob_id(&no_council), None);
        }
    }

    #[test]
    fn mob_custody_encodes_its_state_and_the_created_incarnation() {
        let incarnation = meerkat_core::service::MobIncarnationId::mint();
        for (custody, encoded) in [
            (
                TemporaryCouncilMobCustody::NotCreated,
                serde_json::json!({"state": "not_created"}),
            ),
            (
                TemporaryCouncilMobCustody::Creating,
                serde_json::json!({"state": "creating"}),
            ),
            (
                TemporaryCouncilMobCustody::Created { incarnation },
                serde_json::json!({"state": "created", "incarnation": incarnation.to_string()}),
            ),
        ] {
            assert_eq!(serde_json::to_value(custody).expect("encode"), encoded);
            assert_eq!(
                serde_json::from_value::<TemporaryCouncilMobCustody>(encoded).expect("decode"),
                custody
            );
        }
    }

    #[test]
    fn derived_identities_are_deterministic_and_slot_scoped() {
        let id = TemporaryCouncilId::new("demo").expect("id");
        assert_eq!(id.temporary_mob_id().as_str(), "council--demo");
        assert_eq!(
            id.capability_request_id(2).expect("request id").as_str(),
            "council:demo:p2"
        );
        assert_eq!(
            id.attachment_id(2).expect("attachment id").as_str(),
            "council:demo:p2"
        );
        assert_ne!(
            id.capability_request_id(1).expect("request id"),
            id.capability_request_id(2).expect("request id")
        );
        assert_eq!(
            id.delivery_idempotency_key(0, 1, "round"),
            "council:demo:round:r0:p1"
        );
        assert_ne!(
            id.delivery_idempotency_key(0, 1, "round"),
            id.delivery_idempotency_key(0, 1, "merge")
        );
    }

    #[test]
    fn council_id_round_trips_through_validating_deserialization() {
        let id = TemporaryCouncilId::new("round-trip").expect("id");
        let encoded = serde_json::to_string(&id).expect("encode");
        assert_eq!(encoded, "\"round-trip\"");
        let decoded: TemporaryCouncilId = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, id);
        assert!(
            serde_json::from_str::<TemporaryCouncilId>("\" bad \"").is_err(),
            "deserialization must validate, not trim"
        );
    }

    #[test]
    fn cleanup_receipt_settles_only_without_debt() {
        let mut receipt = TemporaryCouncilCleanupReceipt {
            attempted_at: Utc::now(),
            attempts: 1,
            temporary_mob_destroyed: true,
            released_participants: vec![0],
            revoked_participants: Vec::new(),
            debts: Vec::new(),
            budget_exhausted: false,
        };
        assert!(receipt.settled());
        assert_eq!(receipt.status(), TemporaryCouncilCleanupStatus::Settled);
        receipt.debts.push(TemporaryCouncilCleanupDebt {
            subject: "participant:0".to_string(),
            detail: "release failed".to_string(),
        });
        assert!(!receipt.settled());
        assert_eq!(receipt.status(), TemporaryCouncilCleanupStatus::Debt);
        receipt.debts.clear();
        receipt.temporary_mob_destroyed = false;
        assert!(!receipt.settled());
        receipt.temporary_mob_destroyed = true;
        receipt.budget_exhausted = true;
        assert!(
            !receipt.settled(),
            "an exhausted budget is not a settlement"
        );
        assert_eq!(receipt.status(), TemporaryCouncilCleanupStatus::Pending);
    }

    #[test]
    fn a_refused_create_leaves_nothing_for_cleanup_to_reconcile() {
        assert!(!TemporaryCouncilAcquisition::Refused.may_exist());
        assert!(!TemporaryCouncilAcquisition::Refused.is_resolved());
        assert!(!TemporaryCouncilAcquisition::NotAttempted.may_exist());
        // Control: an unknown create outcome is still reconciled.
        assert!(TemporaryCouncilAcquisition::Pending.may_exist());
        assert!(TemporaryCouncilAcquisition::Ambiguous.may_exist());

        let id = TemporaryCouncilId::new("refused").expect("id");
        let mut custody = TemporaryCouncilParticipantCustody {
            order: 0,
            role: "analyst".to_string(),
            source_mob_id: MobId::from("source"),
            source_identity: AgentIdentity::from("researcher"),
            target_identity: AgentIdentity::from("analyst"),
            target_profile: ProfileName::from("participant"),
            scope: ForkedParticipantOperationScope::InvokeAndObserve,
            capability_request_id: id.capability_request_id(0).expect("request id"),
            capability_correlation_hint: None,
            capability_ref: None,
            attachment_id: id.attachment_id(0).expect("attachment id"),
            acquisition: TemporaryCouncilAcquisition::Refused,
            seated: false,
            seated_session_id: None,
            host_retirement_scope: None,
            host_release: None,
        };
        assert!(!custody.acquired_but_unattached());
        custody.acquisition = TemporaryCouncilAcquisition::Pending;
        assert!(custody.acquired_but_unattached());

        let encoded = serde_json::to_string(&TemporaryCouncilAcquisition::Refused).expect("encode");
        assert_eq!(encoded, "\"refused\"");
        let decoded: TemporaryCouncilAcquisition = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, TemporaryCouncilAcquisition::Refused);
    }
}
