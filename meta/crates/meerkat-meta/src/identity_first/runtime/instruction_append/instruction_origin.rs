//! Private verification of a host's original for a standing instruction.
//!
//! The writing host records a link at the edit and completes it when the
//! instruction takes effect. It keeps the original and disclosure policy in
//! its own archive. Only one whole message saved as the sole instruction
//! section is supported. Neither an existing transcript nor a match against
//! the rendered prompt establishes a link.
//!
//! Call [`begin_instruction_edit`] before submission and
//! [`PendingInstructionEdit::complete`] after the committed change takes
//! effect. Read privately with [`verified_instruction_origin`]. No endpoint,
//! agent tool or register reader acquires access through this module.

mod capture;

pub(crate) use capture::GatewayInstructionWriter;
pub use capture::{InstructionOriginWriter, PendingInstructionEdit, begin_instruction_edit};
use chrono::{DateTime, Utc};
use meerkat_core::{
    InstructionActiveRef, InstructionContentDigest, InstructionEffect, InstructionTargetOwner,
    PrincipalKind, PrincipalRef, Session, SessionId, service::MobIncarnationId,
};
use meerkat_mob::{
    AgentRuntimeId, CreatedIdentityObservation, CreatedIdentityPresence, IdentityChangeRequester,
    MemberInstructionDeliveryState, MemberInstructionEffectiveRead, MemberInstructionSlotState,
    MobHandle, MobId, OperatorInstructionStatusQuery, OperatorInstructionTarget, SeatedMember,
};
use serde::{Deserialize, Serialize};

use super::{console::binding, instruction_slot, record_body};
use crate::MobRuntime;
use crate::identity_creation::{Sha256Digest, core_member_name, identity_name_of_member};

/// Facts retained at authenticated ingress for one immutable message revision.
/// The channel is qualified by its source host. The time is the author's
/// send time for this revision, independent of when the host observed it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionMessageRef {
    pub speaker: PrincipalRef,
    pub channel: String,
    pub message_id: String,
    pub message_revision: String,
    pub authored_at: DateTime<Utc>,
    pub content_sha256: InstructionContentDigest,
    pub body_bytes: u64,
}

impl InstructionMessageRef {
    pub(crate) fn valid(&self) -> bool {
        self.speaker.kind == PrincipalKind::Human
            && self.speaker.validate_qualified().is_ok()
            && [&self.channel, &self.message_id, &self.message_revision]
                .into_iter()
                .all(|field| {
                    !field.is_empty()
                        && field.trim() == field
                        && !field.chars().any(char::is_control)
                })
    }

    pub(crate) fn matches(&self, words: &str) -> bool {
        !words.is_empty()
            && self.body_bytes == words.len() as u64
            && self.content_sha256 == InstructionContentDigest::for_body(words)
    }
}

/// The original as reopened from the private archive for this read.
pub struct InstructionOriginal {
    pub source: InstructionMessageRef,
    /// The complete message, including whitespace and line breaks.
    pub words: String,
}

/// The host's private precommit record. The predicted spec, target and slot
/// revisions must all be reached by this one edit. A matching message found
/// later in a transcript cannot establish an edit.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct InstructionEdit {
    pub operation_id: String,
    pub request_digest: String,
    pub requester: IdentityChangeRequester,
    /// The previous row verified against the expected digest before submission.
    pub previous_spec_revision: u64,
    pub previous_spec_digest: Sha256Digest,
    pub source: InstructionMessageRef,
    pub mob_id: MobId,
    pub incarnation: MobIncarnationId,
    pub member: AgentRuntimeId,
    /// The token from [`meerkat_mob::IdentityLife::token`].
    pub life: String,
    pub session_id: SessionId,
    pub spec_revision: u64,
    pub spec_digest: Sha256Digest,
    pub target_generation: u64,
    /// The rendered slot, including Meta's preamble.
    pub applied: InstructionActiveRef,
}

/// An edit completed against the durable change receipt and applied slot.
/// Keep this in the writing host's private archive. Only deserialize records
/// from that trusted store. These fields are evidence, never credentials.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct InstructionOriginLink {
    pub edit: InstructionEdit,
    pub receipt_digest: Sha256Digest,
}

/// An archive's explicit disclosure for exactly one reader and saved edit.
/// Borrow these records from the host's own authorization and archive data.
pub struct InstructionDisclosure<'a> {
    pub reader: &'a PrincipalRef,
    /// Independently retained before the host submitted the update. The
    /// native receipt seals the resulting spec, so the earlier digest
    /// must still be checked against this record.
    pub reservation: &'a InstructionEdit,
    pub link: &'a InstructionOriginLink,
    pub original: &'a InstructionOriginal,
}

/// A private read guard of the writing host. The host authenticates the
/// reader, speaker and source domain and keeps the edit, session and access
/// facts current throughout the read. Prepare any blocking archive reads
/// outside the runtime worker. The final check runs after all runtime awaits.
pub trait InstructionOriginArchive: Sync {
    /// Retrieve the completed link and original reservation independently
    /// from the host archive. Never derive either from the request.
    /// Recheck permission to disclose this exact original and saved edit
    /// to this reader now. Return `None` on loss, withdrawal, expiry or
    /// uncertainty. Access to an agent or register alone does not suffice.
    fn disclose(
        &self,
        reader: &PrincipalRef,
        link: &InstructionOriginLink,
    ) -> Option<InstructionDisclosure<'_>>;
}

/// Verify a host-retained link using the local mob and its committed session.
/// Pass only the host's authenticated reader and stored link. Caller-supplied
/// fields, model output and message labels cannot establish these facts.
///
/// Returns the original privately for this read, or `None` for any refusal
/// or mismatch. A successful read confers no permission to publish the
/// words, act on them or record a ruling.
pub async fn verified_instruction_origin<'a>(
    runtime: &MobRuntime,
    reader: &PrincipalRef,
    link: &InstructionOriginLink,
    archive: &'a dyn InstructionOriginArchive,
) -> Option<&'a InstructionOriginal> {
    if reader.kind != PrincipalKind::Human || reader.validate_qualified().is_err() {
        return None;
    }
    let section = link.verify(runtime).await?;
    let disclosure = archive.disclose(reader, link)?;
    (disclosure.reader == reader
        && disclosure.reservation == &link.edit
        && disclosure.link == link
        && disclosure.original.source == link.edit.source
        && disclosure.original.words == section)
        .then_some(disclosure.original)
}

// A persistent session service may itself be backed by temporary stores.
pub(crate) fn durable_source_store(service: &dyn meerkat_mob::MobSessionService) -> bool {
    service.supports_persistent_sessions() && service.keeps_durable_member_sessions()
}

impl InstructionOriginLink {
    pub(crate) async fn verify(&self, runtime: &MobRuntime) -> Option<String> {
        let link = &self.edit;
        let mob = runtime.handle();
        let member = &link.member.identity;
        let name = identity_name_of_member(member);
        if !runtime.speaks_for_composition()
            || !durable_source_store(runtime.session_service()?.as_ref())
            || !link.source.valid()
            || mob.mob_id() != &link.mob_id
            || mob.incarnation() != link.incarnation
            || &core_member_name(&name)? != member
            || instruction_slot(&name)? != link.applied.slot()
        {
            return None;
        }
        let before = binding(&mob, member)?;
        let (life, seat) = &before;
        if life.token() != link.life
            || seat.generation != link.member.generation
            || seat.session_id.as_ref() != Some(&link.session_id)
        {
            return None;
        }
        self.check_receipt(&mob).await?;
        let session = runtime
            .session_service()?
            .load_persisted_session(&link.session_id)
            .await
            .ok()??;
        link.check_delivery(&mob).await?;
        let CreatedIdentityObservation::Created(row) = mob.identity_record(member).await.ok()??
        else {
            return None;
        };
        let spec = row.spec?;
        let [section] = spec.additional_instructions.as_slice() else {
            return None;
        };
        if row.mob_id != link.mob_id
            || &row.agent_identity != member
            || row.presence != CreatedIdentityPresence::Present
            || row.revision != link.spec_revision
            || &spec.identity != member
            || spec.is_hosted()
            || spec.profile != seat.profile
            || spec.spec_digest().ok()? != link.spec_digest.as_str()
            || !link.source.matches(section)
            || !runtime.speaks_for_composition()
            || binding(&mob, member)? != before
        {
            return None;
        }
        link.check_session(&session, seat, &spec.additional_instructions)?;
        spec.additional_instructions.into_iter().next()
    }
}

impl InstructionEdit {
    fn check_session(
        &self,
        session: &Session,
        seat: &SeatedMember,
        sections: &[String],
    ) -> Option<()> {
        let owner = session.try_session_metadata().ok()??.mob_member_binding?;
        let target = session.instruction_target_state().ok()??;
        let slot = self.applied.slot();
        let recorded = target.slot(&slot)?;
        let effective = session.effective_operator_instruction_set().ok()?;
        let applied = effective.slot(&slot)?;
        let body = applied.body()?;
        if session.id() != &self.session_id
            || owner.mob_id != self.mob_id.as_str()
            || owner.member != self.member.identity.as_str()
            || owner.role != seat.profile.as_str()
            || target.owner()
                != &(InstructionTargetOwner::Mob {
                    mob_id: owner.mob_id,
                    agent_identity: owner.member,
                })
            || target.target_generation() != self.target_generation
            || effective.last_target_generation() != self.target_generation
            || recorded.effect != InstructionEffect::Active
            || recorded.pending_body.is_some()
            || recorded.revision != self.applied.revision
            || recorded.content_sha256.as_ref() != Some(&self.applied.content_sha256)
            || recorded.body_bytes != self.applied.body_bytes
            || applied.revision() != self.applied.revision
            || applied.content_sha256()? != &self.applied.content_sha256
            || body.len() as u64 != self.applied.body_bytes
            || body != record_body(sections)
        {
            return None;
        }
        Some(())
    }

    async fn check_delivery(&self, mob: &MobHandle) -> Option<()> {
        let page = Box::pin(
            mob.operator_instruction_status(OperatorInstructionStatusQuery {
                namespace: Some(self.applied.namespace.clone()),
                key: Some(self.applied.key.clone()),
                agent_identity: Some(self.member.identity.clone()),
                profile: None,
                offset: 0,
                limit: Some(1),
            }),
        )
        .await
        .ok()?;
        let ([desired], [member]) = (page.desired.as_slice(), page.members.as_slice()) else {
            return None;
        };
        let [slot] = member.slots.as_slice() else {
            return None;
        };
        (page.mob_id == self.mob_id
            && page.next_offset.is_none()
            && page.generation == self.target_generation
            && desired.slot == self.applied.slot()
            && desired.revision == self.applied.revision
            && desired.effect == InstructionEffect::Active
            && desired.content_sha256.as_ref() == Some(&self.applied.content_sha256)
            && desired.body_bytes == Some(self.applied.body_bytes)
            && matches!(&desired.target, OperatorInstructionTarget::Member { agent_identity, include_forks: true } if agent_identity == &self.member.identity)
            && member.agent_identity == self.member.identity
            && member.delivery.state == MemberInstructionDeliveryState::Current
            && member.delivery.recorded_generation == Some(self.target_generation)
            && member.effective_read == MemberInstructionEffectiveRead::Ok
            && slot.slot == desired.slot
            && slot.state == MemberInstructionSlotState::Effective)
            .then_some(())
    }
}
