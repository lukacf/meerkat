//! Before and after one native store-owned identity update.

use async_trait::async_trait;
use meerkat_core::{
    InstructionActiveRef, InstructionContentDigest, InstructionEffect, InstructionRevision,
};
use meerkat_mob::{
    AgentRuntimeId, CreatedIdentityObservation, CreatedIdentityPresence,
    IdentityChangeEntryOutcome, IdentityChangeKind, IdentityChangeOutcome, IdentityChangeRequester,
    IdentityChangeRequesterInput, MobHandle, OperatorInstructionStatusQuery,
    OperatorInstructionTarget, StoreOwnedIdentityUpdate,
};

use super::{
    InstructionEdit, InstructionMessageRef, InstructionOriginLink, InstructionOriginal, MobRuntime,
    Sha256Digest, binding, core_member_name, identity_name_of_member, instruction_slot,
    record_body,
};

/// The writing host's private archive, bound to the authenticated writer.
/// Keep the source, target and policy current under a host guard. The host
/// retains the original independently of the mob and must deny a missing,
/// superseded, withdrawn or unauthorized source on both calls.
#[async_trait]
pub trait InstructionOriginWriter: Sync {
    /// Reopen the exact original and independently authorize its use in
    /// this edit, including the standing instruction's audience and forks.
    fn original_for_edit(&self, edit: &InstructionEdit) -> Option<&InstructionOriginal>;

    /// Atomically reserve this operation once in durable host storage,
    /// rechecking authorization at the write. Refuse reuse or ambiguity.
    async fn reserve(&self, edit: &InstructionEdit) -> bool;

    /// Recheck authorization and atomically attach this completed link
    /// to the identical reservation. Retain the original reservation
    /// independently. Refuse missing or already used edits.
    /// Keep the audience for private reads independent from delivery.
    async fn complete(&self, link: &InstructionOriginLink) -> bool;
}

/// The stock gateway records the authority digest only on a fresh native
/// commit, while it still has the answer. A later read can then complete
/// the edit after the member runs. A receipt found by operation id alone
/// could be a replay or a concurrent writer's win.
#[async_trait]
pub(crate) trait GatewayInstructionWriter: InstructionOriginWriter + Send {
    async fn refused(&self);
    async fn committed(&self, receipt: &meerkat_mob::IdentityChangeReceipt) -> bool;
}

/// A successful reservation before submission. An interrupted capture or a
/// replay supplies no new link. The normal write and its consent belong to
/// the host. This value cannot authorize or perform them.
pub struct PendingInstructionEdit(InstructionEdit);

/// Reserve a link before the host submits this exact native update through
/// its usual authorization path. Only an instruction-only update of a local
/// seated agent, with one whole authorized source as its one section, qualifies.
/// A refusal to capture changes nothing about the native write's authority.
pub async fn begin_instruction_edit(
    runtime: &MobRuntime,
    update: &StoreOwnedIdentityUpdate,
    source: &InstructionMessageRef,
    archive: &dyn InstructionOriginWriter,
) -> Option<PendingInstructionEdit> {
    let mob = runtime.handle();
    let member = &update.spec.identity;
    let name = identity_name_of_member(member);
    let slot = instruction_slot(&name)?;
    let [section] = update.spec.additional_instructions.as_slice() else {
        return None;
    };
    let requester = match &update.requester {
        IdentityChangeRequesterInput::Host { surface, .. } => IdentityChangeRequester::Host {
            surface: surface.clone(),
        },
        IdentityChangeRequesterInput::Human { principal } => IdentityChangeRequester::Human {
            principal: principal.clone(),
        },
        _ => return None,
    };
    if !runtime.speaks_for_composition()
        || &core_member_name(&name)? != member
        || !super::durable_source_store(runtime.session_service()?.as_ref())
        || update.spec.is_hosted()
        || !source.valid()
        || !source.matches(section)
        || !update.peers_add.is_empty()
        || !update.peers_remove.is_empty()
        || mob
            .identity_operation(&update.operation.operation_id)
            .await
            .ok()?
            .is_some()
    {
        return None;
    }
    let before = binding(&mob, member)?;
    let (life, seat) = &before;
    let CreatedIdentityObservation::Created(row) = mob.identity_record(member).await.ok()?? else {
        return None;
    };
    let mut prior = row.spec?;
    let previous_spec_digest = Sha256Digest::parse(&prior.spec_digest().ok()?)?;
    let body = record_body(&update.spec.additional_instructions);
    let previous = record_body(&prior.additional_instructions);
    prior
        .additional_instructions
        .clone_from(&update.spec.additional_instructions);
    if &row.mob_id != mob.mob_id()
        || &row.agent_identity != member
        || row.presence != CreatedIdentityPresence::Present
        || previous_spec_digest.as_str() != update.expected_spec_digest
        || prior != update.spec
        || prior.profile != seat.profile
        || previous == body
    {
        return None;
    }
    let page = Box::pin(
        mob.operator_instruction_status(OperatorInstructionStatusQuery {
            namespace: Some(slot.namespace.clone()),
            key: Some(slot.key.clone()),
            agent_identity: None,
            profile: None,
            offset: usize::MAX,
            limit: Some(1),
        }),
    )
    .await
    .ok()?;
    let next = match page.desired.as_slice() {
        [] => 1,
        [old]
            if old.slot == slot
                && matches!(&old.target, OperatorInstructionTarget::Member { agent_identity, include_forks: true } if agent_identity == member)
                && old.effect == InstructionEffect::Active
                && old.content_sha256.as_ref()
                    == Some(&InstructionContentDigest::for_body(&previous))
                && old.body_bytes == Some(previous.len() as u64) =>
        {
            old.revision.get().checked_add(1)?
        }
        _ => return None,
    };
    let edit = InstructionEdit {
        operation_id: update.operation.operation_id.clone(),
        request_digest: update.operation.request_digest.clone(),
        requester,
        previous_spec_revision: row.revision,
        previous_spec_digest,
        source: source.clone(),
        mob_id: mob.mob_id().clone(),
        incarnation: mob.incarnation(),
        member: AgentRuntimeId::new(member.clone(), seat.generation),
        life: life.token(),
        session_id: seat.session_id.clone()?,
        spec_revision: row.revision.checked_add(1)?,
        spec_digest: Sha256Digest::parse(&update.spec.spec_digest().ok()?)?,
        target_generation: page.generation.checked_add(1)?,
        applied: InstructionActiveRef {
            namespace: slot.namespace,
            key: slot.key,
            revision: InstructionRevision::new(next).ok()?,
            content_sha256: InstructionContentDigest::for_body(&body),
            body_bytes: body.len() as u64,
        },
    };
    if !runtime.speaks_for_composition()
        || binding(&mob, member)? != before
        || !edit.authorized(archive, section)
        || !archive.reserve(&edit).await
    {
        return None;
    }
    // The archive write may have waited. A concurrent commit that won
    // before this reservation finished cannot be attributed to it.
    if mob
        .identity_operation(&edit.operation_id)
        .await
        .ok()?
        .is_some()
        || !runtime.speaks_for_composition()
        || binding(&mob, member)? != before
    {
        return None;
    }
    Some(PendingInstructionEdit(edit))
}

impl InstructionEdit {
    fn authorized(&self, archive: &dyn InstructionOriginWriter, section: &str) -> bool {
        archive
            .original_for_edit(self)
            .is_some_and(|original| original.source == self.source && original.words == section)
    }
}

impl PendingInstructionEdit {
    /// After application, finish the link against the original successful
    /// write outcome. A pending slot may be checked again with that outcome.
    /// Only the host that reserved this exact operation can complete it once.
    pub async fn complete(
        &self,
        runtime: &MobRuntime,
        outcome: &IdentityChangeOutcome,
        archive: &dyn InstructionOriginWriter,
    ) -> Option<InstructionOriginLink> {
        let IdentityChangeOutcome::Committed { receipt } = outcome else {
            return None;
        };
        receipt.validate().ok()?;
        Self::complete_archived(
            runtime,
            self.0.clone(),
            Sha256Digest::parse(&receipt.authority_digest)?,
            archive,
        )
        .await
    }

    /// The gateway reopens its own reservation and the digest it retained
    /// on the fresh commit. Neither value comes from the reader. Verification
    /// still loads and checks the native receipt and the applied slot.
    pub(crate) async fn complete_archived(
        runtime: &MobRuntime,
        edit: InstructionEdit,
        receipt_digest: Sha256Digest,
        archive: &dyn InstructionOriginWriter,
    ) -> Option<InstructionOriginLink> {
        let link = InstructionOriginLink {
            edit,
            receipt_digest,
        };
        let section = link.verify(runtime).await?;
        if !link.edit.authorized(archive, &section) || !archive.complete(&link).await {
            return None;
        }
        Some(link)
    }
}

impl InstructionOriginLink {
    pub(super) async fn check_receipt(&self, mob: &MobHandle) -> Option<()> {
        let edit = &self.edit;
        let receipt = mob.identity_operation(&edit.operation_id).await.ok()??;
        receipt.validate().ok()?;
        let [entry] = receipt.identities.as_slice() else {
            return None;
        };
        (receipt.mob_id == edit.mob_id
            && receipt.operation_id == edit.operation_id
            && receipt.request_digest == edit.request_digest
            && matches!(
                edit.requester,
                IdentityChangeRequester::Host { .. } | IdentityChangeRequester::Human { .. }
            )
            && receipt.requester == edit.requester
            && receipt.authority_digest == self.receipt_digest.as_str()
            && receipt.change == IdentityChangeKind::Update
            && entry.identity == edit.member.identity
            && entry.outcome == IdentityChangeEntryOutcome::Committed
            && entry.revision == Some(edit.spec_revision)
            && entry.spec_digest.as_deref() == Some(edit.spec_digest.as_str())
            && edit.previous_spec_revision.checked_add(1)? == edit.spec_revision
            && edit.previous_spec_digest != edit.spec_digest)
            .then_some(())
    }
}
