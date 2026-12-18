//! Resolve the transport's canonical peer id through the launch mob's live
//! endpoints. An attachment neither asks for a grant nor reads file content.

use std::sync::{Arc, Weak};

use meerkat_core::artifact::FileRevision;
use meerkat_core::comms::{PeerFileAccess, PeerFileMetadata, PeerFileRefusal, PeerId};
use meerkat_mob::{AgentIdentity, MobHandle, MobMemberEndpointStatus};

use crate::file_host::FileHost;
use crate::mob_handle_runtime::{MobRuntime, observed_runtime_adapter};

struct LocalFiles {
    host: Weak<FileHost>,
    handle: MobHandle,
}

pub(crate) fn install(runtime: &MobRuntime) {
    let Some(host) = runtime.file_host() else {
        return;
    };
    if let Some(machine) = runtime
        .session_service()
        .and_then(|service| observed_runtime_adapter(service.as_ref()))
    {
        // The observer still references the session service. Keep the
        // adapter on the launch host and only a weak link on its machine.
        let access = host.peer_files.get_or_init(|| {
            Arc::new(LocalFiles {
                host: Arc::downgrade(host),
                handle: runtime.handle().observer(),
            })
        });
        machine.set_peer_file_access(Arc::downgrade(access));
    }
}

/// A routing key must name one current local member. Never infer identity
/// from the endpoint's display name, a profile or a string fragment.
pub(crate) async fn local_member(
    handle: &MobHandle,
    peer: &PeerId,
) -> Result<AgentIdentity, PeerFileRefusal> {
    let mut matches = handle
        .list_all_members()
        .await
        .into_iter()
        .filter(|entry| entry.peer_id() == Some(*peer));
    let member = matches
        .next()
        .ok_or(PeerFileRefusal::Unsupported)?
        .agent_identity;
    if matches.next().is_some() {
        return Err(PeerFileRefusal::Unsupported);
    }
    match handle.member_endpoint_status(&member).await {
        Ok(Some(MobMemberEndpointStatus::Local(endpoint))) if endpoint.peer_id == *peer => {
            Ok(member)
        }
        _ => Err(PeerFileRefusal::Unsupported),
    }
}

#[async_trait::async_trait]
impl PeerFileAccess for LocalFiles {
    async fn stat(
        &self,
        peer: &PeerId,
        file: &FileRevision,
    ) -> Result<PeerFileMetadata, PeerFileRefusal> {
        let host = self.host.upgrade().ok_or(PeerFileRefusal::Unsupported)?;
        let member = local_member(&self.handle, peer).await?;
        let actor = host
            .member_principal(&self.handle, &member)
            .await
            .map_err(|_| PeerFileRefusal::NotReadable)?;
        let file = file.clone();
        tokio::task::spawn_blocking(move || {
            let service = host.service().map_err(|_| PeerFileRefusal::Unsupported)?;
            let version = service
                .metadata(&actor, &file)
                .map_err(|_| PeerFileRefusal::NotReadable)?;
            Ok(PeerFileMetadata {
                filename: version.filename,
                media_type: version.media_type,
                size_bytes: version.size_bytes,
                rights: version.rights,
            })
        })
        .await
        .map_err(|_| PeerFileRefusal::Unsupported)?
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
pub(crate) mod tests {
    use super::*;
    pub(crate) async fn assert_local_peer_access(
        runtime: &MobRuntime,
        revision: &FileRevision,
    ) -> Result<(), &'static str> {
        use meerkat_core::artifact::FileRight;
        use meerkat_core::comms::resolve_peer_file;

        let handle = runtime.handle();
        let lookup = runtime
            .file_host()
            .ok_or("missing file host")?
            .peer_files
            .get()
            .ok_or("missing live launch peer adapter")?;
        let mut peers = Vec::new();
        for name in ["personal", "finance"] {
            let member = AgentIdentity::from(name);
            let peer = handle
                .get_member(&member)
                .await
                .map_err(|_| "member lookup failed")?
                .ok_or("missing live member")?
                .peer_id()
                .ok_or("missing local peer key")?;
            assert_eq!(local_member(&handle, &peer).await, Ok(member));
            peers.push(peer);
        }
        let view = resolve_peer_file(lookup.as_ref(), &peers[0], &peers[1], revision)
            .await
            .map_err(|refusal| refusal.code())?;
        assert_eq!(view.filename, "sample.bin");
        assert_eq!(view.rights, [FileRight::Read]);
        assert_eq!(
            resolve_peer_file(lookup.as_ref(), &peers[0], &PeerId::new(), revision).await,
            Err(PeerFileRefusal::Unsupported)
        );
        Ok(())
    }
}
