//! A host attests an exact source and independently authorizes permanent
//! publication to a responsibility's readers. The member remains the filer.

use super::*;
use crate::WorkInstructionSourceHandle;

/// Facts for resolving a member's nomination. The handle selects a record
/// in the host's own store. None of these fields constitutes permission.
#[non_exhaustive]
pub struct WorkMemberInstructionRequest<'a> {
    /// The member that will file the proposal, including its pinned seat.
    pub filer: &'a WorkOrderParty,
    /// The current responsibility, including realm, namespace, work and parties.
    pub responsibility: &'a WorkResponsibility,
    /// Topics the member is asking about.
    pub scope: &'a WorkDecisionScope,
    /// The version originally targeted, including on retry.
    pub expected_version: u64,
    /// Key of this attempted admission, scoped to the filer.
    pub input_key: &'a WorkAdmissionKey,
    /// Only a selector. Do not treat this as an identity or bearer credential.
    pub source_handle: &'a WorkInstructionSourceHandle,
}

/// Optional member proposal authority. No archive or session implicitly
/// implements this trait. Never resolve from agent text or a transcript.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkMemberInstructionPublisher: Send + Sync {
    /// Reopen an authenticated, current, immutable source bound to this
    /// request. Verify the speaker, channel, message revision, send time,
    /// session and applied instruction independently. Return the whole
    /// original, or None on any uncertainty. Do not return an interpretation.
    async fn resolve(
        &self,
        request: &WorkMemberInstructionRequest<'_>,
    ) -> Option<WorkInstructionOrigin>;

    /// Independently authorize publishing these exact words as ordinary
    /// durable proposal history, including to future readers. A private
    /// disclosure grant is insufficient. Return None on denial or doubt.
    /// The hold must pin this source and permission until commit. It runs
    /// inside the store and seat fences and must not call back into either.
    async fn publication_hold(
        &self,
        request: &WorkMemberInstructionRequest<'_>,
        origin: &WorkInstructionOrigin,
    ) -> Option<Arc<dyn WorkRegisterCommitHold>>;
}

impl WorkRegisterService {
    /// Enable host-attested member proposals for this service and its clones.
    /// The enclosing tool surface still controls register tool availability.
    #[must_use]
    pub fn with_member_instruction_publisher(
        mut self,
        publisher: Arc<dyn WorkMemberInstructionPublisher>,
    ) -> Self {
        self.member_publisher = Some(publisher);
        self
    }

    /// File an exact host-attested instruction for the responsibility's own
    /// work. This is a normal proposal by the bound member. It conveys no
    /// decision grant. Retries resolve and authorize the source again.
    pub async fn propose_member_instruction(
        &self,
        key: WorkAdmissionKey,
        responsibility: WorkResponsibilityId,
        expected_version: u64,
        scope: WorkDecisionScope,
        source_handle: WorkInstructionSourceHandle,
    ) -> Result<WorkRegisterOutcome, WorkRegisterError> {
        use WorkRegisterRefusal::AuthorityNotLive;
        let actor = self.actor()?;
        let publisher = self.member_publisher.as_ref().ok_or(AuthorityNotLive)?;
        if actor.source() != WorkActorSource::MobMember {
            return Err(AuthorityNotLive.into());
        }
        self.bound_seat_stands().await?;
        let (owner, _) = self.load(&responsibility).await?;
        let request = WorkMemberInstructionRequest {
            filer: actor.party(),
            responsibility: &owner,
            scope: &scope,
            expected_version,
            input_key: &key,
            source_handle: &source_handle,
        };
        let origin = publisher.resolve(&request).await.ok_or(AuthorityNotLive)?;
        if !origin.valid_metadata()
            || origin.instruction.body_bytes != origin.words.len() as u64
            || origin.instruction.content_sha256
                != meerkat_core::InstructionContentDigest::for_body(&origin.words)
        {
            return Err(AuthorityNotLive.into());
        }
        let publication = publisher
            .publication_hold(&request, &origin)
            .await
            .ok_or(AuthorityNotLive)?;
        let input = WorkRegisterInput::propose(
            responsibility,
            expected_version,
            scope,
            origin.words.clone(),
        );
        self.submit(
            WorkRegisterRequest::new(key, input),
            Some((&origin.session_id, &origin.instruction, Some(&origin))),
            Some(publication),
        )
        .await
    }
}
