//! Private Console originals for one host. The caller admits a named,
//! instruction-only change under the normal Console access policy. This
//! module can retain its provenance, but never grants the change or wakes
//! a member. An archive lookup is independent of the instruction text.

mod store;

use std::{path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use meerkat_core::{
    InstructionContentDigest, PrincipalRef, approval::decision::DecisionPrincipalKey,
    service::MobIncarnationId,
};
use meerkat_mob::{AgentIdentity, IdentityChangeReceipt, IdentityChangeRequester, MobId};

use crate::{
    MobRuntime,
    auth::session_fence::ConsoleSessionFences,
    identity_creation::{Sha256Digest, core_member_name},
    identity_first::runtime::instruction_origin::{
        GatewayInstructionWriter, InstructionDisclosure, InstructionEdit, InstructionMessageRef,
        InstructionOriginArchive, InstructionOriginLink, InstructionOriginWriter,
        InstructionOriginal, PendingInstructionEdit, verified_instruction_origin,
    },
    runtime::AuthenticatedConsoleHuman,
};
use store::Store;

#[derive(Clone)]
pub(crate) struct Archive {
    store: Arc<Store>,
    ttl_ms: i64,
}

// The source is a *new* message authored on this Console surface. No party
// may name an old post, supply its timestamp or grant agent access to a copy.
const CHANNEL: &str = "meta.console/instruction_original/save";

fn interactive(human: &AuthenticatedConsoleHuman) -> Option<PrincipalRef> {
    if !human.may_decide() || human.mcp_token_id().is_some() {
        return None;
    }
    human.current().ok()?;
    human.principal().ok()
}

struct Author {
    human: AuthenticatedConsoleHuman,
    fences: ConsoleSessionFences,
    principal: PrincipalRef,
    mob: MobId,
    incarnation: MobIncarnationId,
    member: AgentIdentity,
}

impl Author {
    fn new(
        runtime: &MobRuntime,
        human: &AuthenticatedConsoleHuman,
        name: &str,
        fences: &ConsoleSessionFences,
    ) -> Option<Self> {
        fences.observe_current_human(human).ok()?;
        Some(Self {
            human: human.clone(),
            fences: fences.clone(),
            principal: interactive(human)?,
            mob: runtime.mob_id().clone(),
            incarnation: runtime.handle().incarnation(),
            member: core_member_name(name)?,
        })
    }

    fn permits(&self, edit: &InstructionEdit, expires_ms: i64) -> bool {
        let now = Utc::now().timestamp_millis();
        edit.mob_id == self.mob
            && edit.incarnation == self.incarnation
            && edit.member.identity == self.member
            && edit.source.channel == CHANNEL
            && edit.source.message_revision == "1"
            && edit.source.speaker == self.principal
            && edit.source.authored_at.timestamp_millis() <= now
            && now < expires_ms
            && self.is_requester(&edit.requester)
            && self.fences.observe_current_human(&self.human).is_ok()
    }

    fn is_requester(&self, requester: &IdentityChangeRequester) -> bool {
        matches!(requester, IdentityChangeRequester::Human { principal }
            if DecisionPrincipalKey::of(&self.principal).is_ok_and(|key| key.as_str() == principal))
    }
}

impl Archive {
    pub(crate) async fn open(dir: PathBuf, ttl_seconds: u64) -> Option<Self> {
        if !dir.is_absolute() || ttl_seconds == 0 {
            return None;
        }
        let ttl_ms = i64::try_from(ttl_seconds.checked_mul(1000)?).ok()?;
        Utc::now().timestamp_millis().checked_add(ttl_ms)?;
        let store = Arc::new(Store::open(dir, ttl_seconds).await?);
        // Access stops at the deadline itself. Cleanup also runs on open
        // after downtime, and does not keep a closed gateway alive.
        let weak = Arc::downgrade(&store);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_mins(1)).await;
                let Some(store) = weak.upgrade() else { break };
                if !store.purge().await {
                    tracing::warn!("could not remove expired Console instruction originals");
                }
            }
        });
        Some(Self { store, ttl_ms })
    }

    pub(crate) fn select(
        &self,
        runtime: &MobRuntime,
        human: &AuthenticatedConsoleHuman,
        name: &str,
        words: &str,
        fences: &ConsoleSessionFences,
    ) -> Option<(InstructionMessageRef, Arc<dyn GatewayInstructionWriter>)> {
        if words.is_empty() || words.len() > store::MAX_BODY_BYTES {
            return None;
        }
        let author = Author::new(runtime, human, name, fences)?;
        let source = InstructionMessageRef {
            speaker: author.principal.clone(),
            channel: CHANNEL.into(),
            message_id: uuid::Uuid::new_v4().to_string(),
            message_revision: "1".into(),
            authored_at: Utc::now(),
            content_sha256: InstructionContentDigest::for_body(words),
            body_bytes: words.len() as u64,
        };
        let expires_ms = source
            .authored_at
            .timestamp_millis()
            .checked_add(self.ttl_ms)?;
        let writer = Writer {
            author,
            store: self.store.clone(),
            original: InstructionOriginal {
                source: source.clone(),
                words: words.to_owned(),
            },
            expires_ms,
        };
        Some((source, Arc::new(writer)))
    }

    /// The server just minted this ID for a single request. Only a
    /// reservation with a fresh commit receipt can be returned as retained.
    /// This says nothing about delivery or application.
    pub(crate) async fn retained(
        &self,
        human: &AuthenticatedConsoleHuman,
        message_id: &str,
        fences: &ConsoleSessionFences,
    ) -> bool {
        let Some(author) = interactive(human) else {
            return false;
        };
        let Some((edit, _, _, expires_ms)) = self.store.pending(message_id, &author).await else {
            return false;
        };
        edit.source.message_id == message_id
            && edit.source.speaker == author
            && Utc::now().timestamp_millis() < expires_ms
            && fences.observe_current_human(human).is_ok()
    }

    /// A just-saved instruction can still be pending. Only the native
    /// fresh commit recorded by the original request may supply this digest.
    /// Never promote a reservation based on a later replay or matching text.
    async fn finish_pending(&self, runtime: &MobRuntime, author: Author, id: &str) -> Option<()> {
        let (edit, words, digest, expires_ms) = self.store.pending(id, &author.principal).await?;
        if edit.source.message_id != id || !author.permits(&edit, expires_ms) {
            return None;
        }
        let writer = Writer {
            author,
            store: self.store.clone(),
            original: InstructionOriginal {
                source: edit.source.clone(),
                words,
            },
            expires_ms,
        };
        PendingInstructionEdit::complete_archived(
            runtime,
            edit,
            Sha256Digest::parse(&digest)?,
            &writer,
        )
        .await?;
        Some(())
    }

    pub(crate) async fn read(
        &self,
        runtime: &MobRuntime,
        human: &AuthenticatedConsoleHuman,
        name: &str,
        message_id: &str,
        fences: &ConsoleSessionFences,
    ) -> Option<InstructionOriginal> {
        let author = Author::new(runtime, human, name, fences)?;
        let reader = &author.principal;
        let (reservation, link, words, expires_ms) = match self.store.load(message_id, reader).await
        {
            Some(completed) => completed,
            None => {
                // Another reader may complete the exact link between
                // either lookup and our write. Only trust the reload.
                let _ = self
                    .finish_pending(
                        runtime,
                        Author::new(runtime, human, name, fences)?,
                        message_id,
                    )
                    .await;
                self.store.load(message_id, reader).await?
            }
        };
        if reservation.source.message_id != message_id || !author.permits(&reservation, expires_ms)
        {
            return None;
        }
        let snapshot = Snapshot {
            original: InstructionOriginal {
                source: reservation.source.clone(),
                words,
            },
            reservation,
            link,
        };
        verified_instruction_origin(runtime, reader, &snapshot.link, &snapshot).await?;
        // The runtime verification awaited native storage. A concurrent
        // withdrawal must be observed before returning the private bytes.
        let (edit, link, words, until) = self.store.load(message_id, reader).await?;
        (edit == snapshot.reservation
            && link == snapshot.link
            && words == snapshot.original.words
            && until == expires_ms
            && author.permits(&edit, until))
        .then_some(snapshot.original)
    }

    pub(crate) async fn withdraw(
        &self,
        runtime: &MobRuntime,
        human: &AuthenticatedConsoleHuman,
        name: &str,
        message_id: &str,
    ) -> bool {
        let (Some(author), Some(member)) = (interactive(human), core_member_name(name)) else {
            return false;
        };
        self.store
            .withdraw(message_id, &author, runtime.mob_id(), &member)
            .await
            && interactive(human).as_ref() == Some(&author)
    }
}

struct Writer {
    author: Author,
    store: Arc<Store>,
    original: InstructionOriginal,
    expires_ms: i64,
}

#[async_trait]
impl InstructionOriginWriter for Writer {
    fn original_for_edit(&self, edit: &InstructionEdit) -> Option<&InstructionOriginal> {
        (edit.source == self.original.source && self.author.permits(edit, self.expires_ms))
            .then_some(&self.original)
    }

    async fn reserve(&self, edit: &InstructionEdit) -> bool {
        self.original_for_edit(edit).is_some()
            && self
                .store
                .reserve(edit, &self.original.words, self.expires_ms)
                .await
            && self.original_for_edit(edit).is_some()
    }

    async fn complete(&self, link: &InstructionOriginLink) -> bool {
        self.original_for_edit(&link.edit).is_some() && self.store.complete(link).await
    }
}

#[async_trait]
impl GatewayInstructionWriter for Writer {
    async fn refused(&self) {
        if !self.store.discard_uncommitted(&self.original.source).await {
            tracing::warn!("Could not clean up a refused instruction reservation");
        }
    }

    async fn committed(&self, receipt: &IdentityChangeReceipt) -> bool {
        receipt.validate().is_ok()
            && receipt.mob_id == self.author.mob
            && self.author.is_requester(&receipt.requester)
            && self
                .author
                .fences
                .observe_current_human(&self.author.human)
                .is_ok()
            && self
                .store
                .committed(
                    &self.original.source.message_id,
                    &self.author.principal,
                    &receipt.operation_id,
                    &receipt.authority_digest,
                )
                .await
    }
}

// A snapshot for exactly one invocation of the native verifier. It is
// private to this module and never answers the caller on its own.
struct Snapshot {
    reservation: InstructionEdit,
    link: InstructionOriginLink,
    original: InstructionOriginal,
}

impl InstructionOriginArchive for Snapshot {
    fn disclose(
        &self,
        reader: &PrincipalRef,
        link: &InstructionOriginLink,
    ) -> Option<InstructionDisclosure<'_>> {
        let speaker = &self.reservation.source.speaker;
        (reader == speaker && link == &self.link).then_some(InstructionDisclosure {
            reader: speaker,
            reservation: &self.reservation,
            link: &self.link,
            original: &self.original,
        })
    }
}
