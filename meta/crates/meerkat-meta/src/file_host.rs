//! Bind the launch mob's file service once, after its creation or restore.
//!
//! The launch layout owns the directory. An adopted handle, an addressed
//! child mob, a host-store cache and an ephemeral launch have no authority
//! to open it. WorkGraph and tool installations borrow the binding weakly
//! so that a retained graph or tool cannot keep a retired launch alive.
//!
//! Lock order is graph store, mob seats, files. A file callback under the
//! graph's hold must never call back into WorkGraph or the roster.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use meerkat::{
    WorkActor, WorkGraphService, WorkMemberSeat, WorkMemberSeatFact, WorkOrder, WorkOrderError,
    WorkOrderFileAuthority, WorkOrderHoldAnswer, WorkOrderHostFacts, WorkOrderId, WorkOrderParty,
    WorkOrderRefusal, WorkOrderState,
};
use meerkat_core::{
    PrincipalKind, PrincipalRef, SessionId, TrustDomainId,
    artifact::{FileRevision, FileRight},
    connection::RealmId,
    service::MobIncarnationId,
};
use meerkat_files::{FileError, FileLimits, FileService, access::FileWork};
use meerkat_mob::{
    AgentIdentity, MobHandle, MobMachineStateChanges, lower_agent_identity_owner_key,
};

use crate::{
    MetaStorageLayout,
    mob_handle_runtime::{MobBootstrapSpec, MobRuntime},
};

#[derive(Debug)]
pub(crate) enum FileHostError {
    Unavailable,
    Denied,
    File(FileError),
}

impl From<FileError> for FileHostError {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

/// Coordinates fixed by the mob's creation record. No session, member
/// alias, profile spelling or caller-selected path is part of the key.
struct Binding {
    directory: PathBuf,
    workspace_policy: PathBuf,
    realm: RealmId,
    incarnation: MobIncarnationId,
    root: PrincipalRef,
    opened: Mutex<Option<Arc<FileService>>>,
}

impl Binding {
    fn new(
        layout: &MetaStorageLayout,
        mob_id: &str,
        incarnation: MobIncarnationId,
    ) -> Option<Self> {
        if layout.is_declared_ephemeral() {
            return None;
        }
        let realm = meerkat_core::mob_realm_id(mob_id).ok()?;
        let domain = TrustDomainId::new(format!("meerkat-files:{incarnation}")).ok()?;
        let root =
            PrincipalRef::in_domain(PrincipalKind::RuntimeHost, realm.as_str(), domain).ok()?;
        Some(Self {
            workspace_policy: layout.state_dir().join("file-workspaces.json"),
            directory: layout
                .state_dir()
                .join("files")
                .join(incarnation.to_string()),
            realm,
            incarnation,
            root,
            opened: Mutex::default(),
        })
    }

    fn service(&self) -> Result<Arc<FileService>, FileHostError> {
        let mut opened = self.opened.lock().map_err(|_| FileHostError::Unavailable)?;
        if let Some(service) = opened.as_ref() {
            return Ok(service.clone());
        }
        let service = FileService::open(
            &self.directory,
            self.realm.clone(),
            self.root.clone(),
            FileLimits::default(),
        )?
        .with_access_observer(|event| {
            // Only the owner's hashed coordinates and public disposition.
            // Never log a request, filename, member identity or byte payload.
            tracing::info!(
                target: "meerkat::files::audit",
                subject = ?event.subject,
                revision = ?event.revision,
                operation = event.operation,
                decision = event.decision,
                at_ms = ?event.at_ms,
                "file access"
            );
        });
        let service = Arc::new(service);
        *opened = Some(service.clone());
        Ok(service)
    }

    /// The same exact seat is used for canonical work parties, tool
    /// sessions and share targets. A session rebind preserves this key.
    fn principal(&self, party: &WorkOrderParty) -> Result<PrincipalRef, FileHostError> {
        let member = party
            .owner_key()
            .and_then(meerkat::WorkOwnerKey::as_mob_agent)
            .ok_or(FileHostError::Denied)?;
        let seat = party.seat().ok_or(FileHostError::Denied)?;
        if seat.mob_incarnation != self.incarnation
            || meerkat_core::mob_realm_id(member.mob_id).ok().as_ref() != Some(&self.realm)
        {
            return Err(FileHostError::Denied);
        }
        let domain = TrustDomainId::new(format!(
            "meerkat-files:{}:seat:{}",
            self.incarnation, seat.member_generation
        ))
        .map_err(|_| FileHostError::Denied)?;
        PrincipalRef::in_domain(PrincipalKind::SharedAgent, member.agent_identity, domain)
            .map_err(|_| FileHostError::Denied)
    }

    /// Translate only an order supplied by WorkGraph under native custody.
    /// The returned references cannot escape that custody.
    fn with_parties<T>(
        &self,
        order: &WorkOrder,
        holder_lease_expires_at_ms: Option<u64>,
        run: impl FnOnce(&FileWork<'_>) -> Result<T, FileHostError>,
    ) -> Result<T, FileHostError> {
        let terms = order.terms.files.as_ref().ok_or(FileHostError::Denied)?;
        let initiator = self.principal(&order.offerer)?;
        let holder = self.principal(&order.acceptor)?;
        if terms.return_to != initiator || order.realm_id != self.realm.as_str() {
            return Err(FileHostError::Denied);
        }
        run(&FileWork {
            order_id: order.id.as_str(),
            initiator: &initiator,
            holder: &holder,
            inputs: &terms.inputs,
            rights: &terms.rights,
            grant_temporary: terms.grant_temporary,
            holder_lease_expires_at_ms,
            expires_at_ms: terms.expires_at_ms,
        })
    }
}

impl MobBootstrapSpec {
    /// Only an authoritative persistent launch can keep a grant across a
    /// restart. Use this decision for both tool registration and binding.
    pub(crate) fn file_host_layout(&self) -> Option<&MetaStorageLayout> {
        let layout = self.meta_storage_layout.as_ref()?;
        (self.composition_authority.speaks_for_composition()
            && self.mob_storage_provenance.is_persistent()
            && !layout.is_declared_ephemeral())
        .then_some(layout)
    }
}

pub(crate) struct FileHost {
    binding: Binding,
    actor: MobMachineStateChanges,
    // The launch owns its adapters. Backreferences from the machine,
    // graph and member dispatcher to this launch are weak.
    pub(crate) peer_files: OnceLock<Arc<dyn meerkat_core::comms::PeerFileAccess>>,
    pub(crate) file_tools: OnceLock<Arc<crate::file_tools::Backend>>,
}

impl FileHost {
    pub(crate) fn bind(
        layout: Option<&MetaStorageLayout>,
        handle: &MobHandle,
        graph: Option<&WorkGraphService>,
    ) -> Option<Arc<Self>> {
        let host = Arc::new(Self {
            binding: Binding::new(layout?, handle.mob_id().as_str(), handle.incarnation())?,
            actor: handle.machine_state_changes(),
            peer_files: OnceLock::new(),
            file_tools: OnceLock::new(),
        });
        if let Some(graph) = graph
            && (graph.default_realm_id() != host.binding.realm.as_str()
                || graph
                    .install_order_file_authority(Arc::new(OrderFiles(Arc::downgrade(&host))))
                    .is_err())
        {
            tracing::warn!(
                "file service unavailable: WorkGraph has no unique file host for this launch"
            );
            return None;
        }
        Some(host)
    }

    /// Host configuration only. A request cannot supply a directory.
    pub(crate) fn workspace_policy(&self) -> &Path {
        &self.binding.workspace_policy
    }

    pub(crate) fn service(&self) -> Result<Arc<FileService>, FileHostError> {
        if self.actor.is_closed() {
            return Err(FileHostError::Unavailable);
        }
        self.binding.service()
    }

    async fn member_actor(
        &self,
        handle: &MobHandle,
        member: &AgentIdentity,
    ) -> Result<WorkActor, FileHostError> {
        if self.actor.is_closed() || handle.incarnation() != self.binding.incarnation {
            return Err(FileHostError::Unavailable);
        }
        let key = lower_agent_identity_owner_key(handle.mob_id(), member)
            .map_err(|_| FileHostError::Denied)?;
        let seat = match handle.work_order_host_facts().member_seat(&key).await {
            WorkMemberSeatFact::Seated(seat) => seat,
            WorkMemberSeatFact::NoSeat => return Err(FileHostError::Denied),
            _ => return Err(FileHostError::Unavailable),
        };
        WorkActor::mob_member(key, seat).map_err(|_| FileHostError::Denied)
    }

    pub(crate) async fn member_principal(
        &self,
        handle: &MobHandle,
        member: &AgentIdentity,
    ) -> Result<PrincipalRef, FileHostError> {
        self.member_actor_principal(handle, member)
            .await
            .map(|(principal, _)| principal)
    }

    pub(crate) async fn member_actor_principal(
        &self,
        handle: &MobHandle,
        member: &AgentIdentity,
    ) -> Result<(PrincipalRef, WorkActor), FileHostError> {
        let actor = self.member_actor(handle, member).await?;
        Ok((self.binding.principal(actor.party())?, actor))
    }

    pub(crate) async fn for_session(
        &self,
        handle: &MobHandle,
        session: &SessionId,
    ) -> Result<(PrincipalRef, WorkActor), FileHostError> {
        let (member, generation) = handle
            .member_of_session(session)
            .await
            .ok_or(FileHostError::Denied)?;
        let (principal, actor) = self.member_actor_principal(handle, &member).await?;
        // The roster can retain a structural session anchor even where
        // MobMachine has no active binding. Require the binding itself.
        if actor.party().seat() != Some(WorkMemberSeat::new(handle.incarnation(), generation.get()))
            || handle.resolve_bridge_session_id(&member).await.as_ref() != Some(session)
        {
            return Err(FileHostError::Denied);
        }
        Ok((principal, actor))
    }

    /// Only an already committed acceptance may activate scoped grants.
    /// The graph proves the bound actor, seat, lease and order standing
    /// across one bounded operation. Leave this hold between chunks and
    /// before any workspace copy or whole-file hash. No caller supplies
    /// a FileWork.
    pub(crate) async fn with_file_work<T: Send + 'static>(
        self: &Arc<Self>,
        graph: &WorkGraphService,
        id: &WorkOrderId,
        operation: impl FnOnce(&FileService, &FileWork<'_>) -> Result<T, FileError> + Send + 'static,
    ) -> Result<T, FileHostError> {
        let host = Arc::clone(self);
        graph
            .with_current_file_order_lease(id, move |order, lease| {
                let service = host.service()?;
                host.binding.with_parties(order, lease, |work| {
                    // The service activates only the grant needed by a
                    // validated command. An invalid tool call issues none.
                    operation(&service, work).map_err(FileHostError::File)
                })
            })
            .await
            .map_err(|error| match error {
                WorkOrderError::Refused(
                    WorkOrderRefusal::AuthorityNotKnown
                    | WorkOrderRefusal::AuthorityNotInstalled
                    | WorkOrderRefusal::AuthorityFenceUnsupported,
                ) => FileHostError::Unavailable,
                WorkOrderError::Refused(_) => FileHostError::Denied,
                _ => FileHostError::Unavailable,
            })?
    }
}

impl MobRuntime {
    pub(crate) fn files_configured(&self) -> bool {
        self.file_host().is_some_and(|host| !host.actor.is_closed())
    }

    pub(crate) fn file_service(&self) -> Result<Arc<FileService>, FileHostError> {
        self.file_host()
            .ok_or(FileHostError::Unavailable)?
            .service()
    }

    pub(crate) async fn file_member_principal(
        &self,
        member: &AgentIdentity,
    ) -> Result<PrincipalRef, FileHostError> {
        self.file_host()
            .ok_or(FileHostError::Unavailable)?
            .member_principal(&self.handle(), member)
            .await
    }

    /// The submitted spelling is only a lookup key. Compare the entire
    /// principal with the current seat before handing it to the grant owner.
    pub(crate) async fn file_member_for_principal(
        &self,
        principal: &PrincipalRef,
    ) -> Result<AgentIdentity, FileHostError> {
        let member = AgentIdentity::from(principal.id.as_str());
        if self.file_member_principal(&member).await? != *principal {
            return Err(FileHostError::Denied);
        }
        Ok(member)
    }
}

struct OrderFiles(Weak<FileHost>);

impl WorkOrderFileAuthority for OrderFiles {
    fn commit_while_authorized(
        &self,
        order: &WorkOrder,
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        let Some(host) = self.0.upgrade() else {
            return WorkOrderHoldAnswer::CouldNotHold;
        };
        let Ok(service) = host.service() else {
            return WorkOrderHoldAnswer::CouldNotHold;
        };
        let outcome = service.with_consistent_access(|| {
            host.binding.with_parties(order, None, |work| {
                for input in work.inputs {
                    service.check_for_work(input, work)?;
                }
                if let Some(result) = order.closure.as_ref().and_then(|c| c.file_result.as_ref()) {
                    let operation = uuid::Uuid::parse_str(&result.operation_id)
                        .map_err(|_| FileHostError::Denied)?;
                    service.verify_result(
                        work.initiator,
                        &result.file,
                        work.inputs,
                        operation,
                        work.order_id,
                    )?;
                }
                commit();
                Ok(())
            })
        });
        match outcome {
            Ok(()) => WorkOrderHoldAnswer::Held,
            Err(FileHostError::Unavailable | FileHostError::File(FileError::Unavailable)) => {
                WorkOrderHoldAnswer::CouldNotHold
            }
            Err(_) => WorkOrderHoldAnswer::NotCurrent,
        }
    }

    fn may_disclose(&self, reader: &WorkActor, order: &WorkOrder, file: &FileRevision) -> bool {
        let Some(host) = self.0.upgrade() else {
            return false;
        };
        let Ok(service) = host.service() else {
            return false;
        };
        let Ok(principal) = host.binding.principal(reader.party()) else {
            return false;
        };
        if order.offerer == *reader.party() {
            return service.authorize(&principal, file, FileRight::Read).is_ok();
        }
        if order.state != WorkOrderState::Accepted || order.acceptor != *reader.party() {
            return false;
        }
        // WorkGraph checks that this reader still holds the accepted item.
        // Reading an order is observational and never issues a new grant.
        host.binding
            .with_parties(order, None, |work| {
                service.check_for_work(file, work)?;
                Ok(())
            })
            .is_ok()
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests;
