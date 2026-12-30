//! File operations on the existing generated grant authority.
//!
//! The files host supplies the authenticated principal (including the
//! identity owner's incarnation for an agent), the committed owner and the
//! exact revision. A reference alone conveys no rights. A positive answer
//! is one part of admission. The host must also hold current audience,
//! source, retention and work authority at the operation boundary.
//!
//! This journal is private to file operations and never attached to a
//! controller. Every grant has a finite lifetime. There is no ACL in the
//! file database and no restored decision or cache of permissions.

use std::path::PathBuf;
use std::sync::Arc;

use meerkat_authorization::clock::{HostAuthorizationClock, LocalAuthorizationClock};
use meerkat_authorization::grants::{
    FileGrantOwnerStore, GrantDurabilityError, GrantLogFence, GrantOwnerStore, GrantRefusal,
    LocalGrantAuthority, LocalGrantConfiguration, RetainedGrant,
};
use meerkat_authorization::publication::LocalAuthorizationPublication;
use meerkat_authorization_contracts::constraints::{
    ActionRef, AudienceRef, DelegationDepth, DomainRestriction, ExactRestriction,
    ExecutionRestrictions, LifetimeBound, LifetimeRestriction, OperationRestrictionValues,
    ProcessorRef, ResourceDomain, SetBound,
};
use meerkat_authorization_contracts::evidence::EvidenceId;
use meerkat_authorization_contracts::grant::GrantLineageRef;
use meerkat_authorization_contracts::grant_mutation::{
    ControllerCustodyRefusal, ControllerGrantMutationCustody,
};
use meerkat_core::AdmissionGuard;
use meerkat_core::artifact::{FileRevision, FileRight};
use meerkat_core::auth::PrincipalRef;
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const RIGHTS: [FileRight; 4] = [
    FileRight::Read,
    FileRight::Derive,
    FileRight::Reshare,
    FileRight::Deliver,
];
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AccessError {
    #[error("file access denied")]
    Denied,
    #[error("file authority unavailable")]
    Unavailable,
    #[error("invalid file grant")]
    Invalid,
    #[error("file grant operation already used with different terms")]
    Conflict,
}

impl From<GrantRefusal> for AccessError {
    fn from(error: GrantRefusal) -> Self {
        match error {
            GrantRefusal::Denied | GrantRefusal::ControllerInUse => Self::Denied,
            GrantRefusal::Duplicate => Self::Conflict,
            GrantRefusal::AdmissionFence | GrantRefusal::Unavailable => Self::Unavailable,
        }
    }
}

/// A projection of an issued share. Its id is only for revocation.
/// A scoped grant requires fresh order and holder evidence at every use.
/// Its expiry is only an upper bound, even when the grant is listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Grant {
    pub grant_id: String,
    pub grantee: PrincipalRef,
    pub rights: Vec<FileRight>,
    pub expires_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scoped_order_id: Option<String>,
}

/// A current WorkGraph observation. The host supplies this value under the
/// accepted holder's current lease, freshly at issuance and each use. Never
/// deserialize a caller's claims or retain this observation over a turn.
#[derive(Debug, Clone, Copy)]
pub struct FileWork<'a> {
    pub order_id: &'a str,
    pub initiator: &'a PrincipalRef,
    pub holder: &'a PrincipalRef,
    pub inputs: &'a [FileRevision],
    pub rights: &'a [FileRight],
    /// The accepted order expressly asks for a new, scoped permission.
    /// False authorizes only continuing use of independent direct grants.
    pub grant_temporary: bool,
    pub expires_at_ms: u64,
    /// Current holder lease, independent of the frozen grant terms. The
    /// host checks actual custody and supplies a deadline when applicable.
    pub holder_lease_expires_at_ms: Option<u64>,
}

pub(crate) struct FileGrants {
    grants: LocalGrantAuthority,
    root: PrincipalRef,
    clock: Arc<dyn LocalAuthorizationClock>,
}

fn qualified(principal: &PrincipalRef) -> Result<(), AccessError> {
    principal
        .validate_qualified()
        .map_err(|_| AccessError::Invalid)
}

// Opaque, domain-separated coordinates. Never infer rights by splitting an id.
fn coordinate(value: impl Serialize) -> Result<String, AccessError> {
    let bytes = serde_json::to_vec(&value).map_err(|_| AccessError::Invalid)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn domain(owner: &PrincipalRef, file: &FileRevision) -> Result<ResourceDomain, AccessError> {
    qualified(owner)?;
    Ok(ResourceDomain {
        authority: owner.clone(),
        namespace: coordinate(("meerkat.files.revision.v1", file))?,
    })
}

fn action(right: FileRight) -> ActionRef {
    ActionRef {
        feature: "meerkat.files".into(),
        action: match right {
            FileRight::Read => "read",
            FileRight::Derive => "derive",
            FileRight::Reshare => "reshare",
            FileRight::Deliver => "deliver",
        }
        .into(),
    }
}

struct Target {
    processor: ProcessorRef,
    audience: AudienceRef,
}

impl Target {
    fn direct(actor: &PrincipalRef) -> Self {
        Self {
            processor: ProcessorRef::Principal {
                principal: actor.clone(),
            },
            audience: AudienceRef::Principal {
                principal: actor.clone(),
            },
        }
    }

    // Owner-only inventory displays the issued ceiling, even if the
    // order is no longer held. Never use this to authorize an operation.
    fn inventory(
        grantee: &PrincipalRef,
        bounds: &ExecutionRestrictions,
    ) -> Result<Self, AccessError> {
        match (bounds.processors.bound(), bounds.audiences.bound()) {
            (SetBound::Unrestricted, SetBound::Unrestricted) => Ok(Self::direct(grantee)),
            (SetBound::Exact(routes), SetBound::Exact(destinations))
                if routes.len() == 1 && destinations.len() == 1 =>
            {
                let Some(processor @ ProcessorRef::Route { .. }) = routes.first() else {
                    return Err(AccessError::Unavailable);
                };
                let Some(audience @ AudienceRef::Destination { .. }) = destinations.first() else {
                    return Err(AccessError::Unavailable);
                };
                Ok(Self {
                    processor: processor.clone(),
                    audience: audience.clone(),
                })
            }
            _ => Err(AccessError::Unavailable),
        }
    }

    fn scoped_order_id(&self) -> Option<String> {
        match &self.processor {
            ProcessorRef::Principal { .. } => None,
            ProcessorRef::Route { route_id, .. } => Some(route_id.clone()),
        }
    }

    fn admitted(
        &self,
        bounds: &ExecutionRestrictions,
        domain: &ResourceDomain,
        now_ms: u64,
    ) -> Vec<FileRight> {
        RIGHTS
            .into_iter()
            .filter(|right| {
                bounds
                    .check_bounds(OperationRestrictionValues {
                        action: &action(*right),
                        resource_domain: domain,
                        processor: &self.processor,
                        audience: &self.audience,
                        now_ms,
                    })
                    .is_ok()
            })
            .collect()
    }
}

enum WorkAccess {
    Held,
    NeedsGrant,
}

fn work_id(work: &FileWork<'_>, file: &FileRevision) -> Result<String, AccessError> {
    coordinate(("meerkat.files.work.v1", work.order_id, file))
}

impl FileGrants {
    /// Open a dedicated file-operation journal. A corrupt, locked or
    /// mismatched journal always refuses rather than seeding a fresh owner.
    pub fn open(path: impl Into<PathBuf>, root: PrincipalRef) -> Result<Self, AccessError> {
        Self::open_with_clock(path.into(), root, Arc::new(HostAuthorizationClock))
    }

    fn open_with_clock(
        path: PathBuf,
        root: PrincipalRef,
        clock: Arc<dyn LocalAuthorizationClock>,
    ) -> Result<Self, AccessError> {
        qualified(&root)?;
        let config = LocalGrantConfiguration {
            root: root.clone(),
            namespace: EvidenceId::new("meerkat.files.v1").map_err(|_| AccessError::Invalid)?,
            generation: 1,
        };
        let publication = LocalAuthorizationPublication::new();
        let store: Arc<dyn GrantOwnerStore> = Arc::new(FileGrantOwnerStore::new(
            path,
            GrantLogFence::NotAdmissionRead,
        ));
        let grants =
            match LocalGrantAuthority::restore(store.clone(), publication.clone(), clock.clone()) {
                Ok(grants) if grants.matches_configuration(&config)? => grants,
                Err(GrantDurabilityError::Missing) => LocalGrantAuthority::new_durable(
                    &AdmissionGuard::none(),
                    config,
                    store,
                    publication,
                    clock.clone(),
                )
                .map_err(|_| AccessError::Unavailable)?,
                _ => return Err(AccessError::Unavailable),
            };
        Ok(Self {
            grants,
            root,
            clock,
        })
    }

    fn now(&self) -> Result<u64, AccessError> {
        self.clock
            .now()
            .map(|t| t.unix_ms)
            .map_err(|_| AccessError::Unavailable)
    }

    /// Direct operations only. Work-restricted grants cannot authorize an
    /// ordinary action even while their order is open.
    pub fn rights(
        &self,
        actor: &PrincipalRef,
        owner: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<Vec<FileRight>, AccessError> {
        qualified(actor)?;
        let scope = domain(owner, file)?;
        if actor == owner {
            return Ok(RIGHTS.to_vec());
        }
        let grants = self.live(&scope, Some((actor, &Target::direct(actor))))?;
        Ok(RIGHTS
            .into_iter()
            .filter(|right| grants.iter().any(|grant| grant.rights.contains(right)))
            .collect())
    }

    /// Direct read access remains effective until the last independent
    /// read grant expires. The owner needs no grant. File retention and
    /// any source restrictions are separate upper bounds on availability.
    pub fn read_expiry(
        &self,
        actor: &PrincipalRef,
        owner: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<Option<u64>, AccessError> {
        qualified(actor)?;
        let scope = domain(owner, file)?;
        if actor == owner {
            return Ok(None);
        }
        self.live(&scope, Some((actor, &Target::direct(actor))))?
            .into_iter()
            .filter(|grant| grant.rights.contains(&FileRight::Read))
            .map(|grant| grant.expires_at_ms)
            .max()
            .map(Some)
            .ok_or(AccessError::Denied)
    }

    /// Only the original owner can inspect all shares. The recipient of
    /// a temporary grant cannot discover other recipients or work.
    pub fn grants(
        &self,
        actor: &PrincipalRef,
        owner: &PrincipalRef,
        file: &FileRevision,
    ) -> Result<Vec<Grant>, AccessError> {
        if actor != owner {
            return Err(AccessError::Denied);
        }
        self.live(&domain(owner, file)?, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn share(
        &self,
        actor: &PrincipalRef,
        owner: &PrincipalRef,
        file: &FileRevision,
        grantee: PrincipalRef,
        rights: Vec<FileRight>,
        expires_at_ms: u64,
        operation_id: Uuid,
    ) -> Result<Grant, AccessError> {
        let id = coordinate(("meerkat.files.share.v1", actor, operation_id))?;
        self.issue(
            actor,
            &domain(owner, file)?,
            Grant {
                grant_id: id,
                grantee,
                rights,
                expires_at_ms,
                scoped_order_id: None,
            },
            None,
        )
    }

    /// Check a proposed offer/acceptance without creating any permission.
    /// The issuer must have the requested rights even if the selected
    /// holder already has sufficient independent access.
    pub fn check_for_work(
        &self,
        owner: &PrincipalRef,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<(), AccessError> {
        self.work_access(owner, file, work).map(|_| ())
    }

    fn work_access(
        &self,
        owner: &PrincipalRef,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<WorkAccess, AccessError> {
        let target = self.work_target(file, work)?;
        let requested = |held: &[FileRight]| work.rights.iter().all(|r| held.contains(r));
        let initiator = self.rights(work.initiator, owner, file)?;
        if !requested(&initiator) {
            return Err(AccessError::Denied);
        }
        // Once issued, only this exact order grant can witness access.
        // A subsequent independent grant cannot mask a revoked lineage.
        let id = work_id(work, file)?;
        let evidence = EvidenceId::new(&id).map_err(|_| AccessError::Invalid)?;
        let scope = domain(owner, file)?;
        if self.grants.issued_reference(&evidence)?.is_some() {
            if !work.grant_temporary {
                return Err(AccessError::Denied);
            }
            return self
                .live(&scope, Some((work.holder, &target)))?
                .iter()
                .find(|grant| grant.grant_id == id && requested(&grant.rights))
                .map(|_| WorkAccess::Held)
                .ok_or(AccessError::Denied);
        }
        if !work.grant_temporary {
            return requested(&self.rights(work.holder, owner, file)?)
                .then_some(WorkAccess::Held)
                .ok_or(AccessError::Denied);
        }
        if work.holder == owner || work.holder == work.initiator {
            return Err(AccessError::Denied);
        }
        if work.initiator != owner {
            self.parent(work.initiator, &scope, work.rights, work.expires_at_ms)?;
        }
        Ok(WorkAccess::NeedsGrant)
    }

    /// Under current, committed acceptance, reconcile a unique scoped grant
    /// only if explicitly requested. An existing-access order never issues.
    pub fn ensure_for_work(
        &self,
        owner: &PrincipalRef,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<(), AccessError> {
        if matches!(self.work_access(owner, file, work)?, WorkAccess::NeedsGrant) {
            self.share_for_work(owner, file, work)?;
        }
        Ok(())
    }

    /// Bind to the exact order, input and holder. The authenticated host
    /// rechecks the order under native custody before invoking this method.
    pub fn share_for_work(
        &self,
        owner: &PrincipalRef,
        file: &FileRevision,
        work: &FileWork<'_>,
    ) -> Result<Grant, AccessError> {
        if !work.grant_temporary {
            return Err(AccessError::Denied);
        }
        let target = self.work_target(file, work)?;
        let grant = Grant {
            grant_id: work_id(work, file)?,
            grantee: work.holder.clone(),
            rights: work.rights.to_vec(),
            expires_at_ms: work.expires_at_ms,
            scoped_order_id: target.scoped_order_id(),
        };
        self.issue(work.initiator, &domain(owner, file)?, grant, Some(&target))
    }

    pub fn authorize_for_work(
        &self,
        owner: &PrincipalRef,
        file: &FileRevision,
        right: FileRight,
        work: &FileWork<'_>,
    ) -> Result<(), AccessError> {
        if work.rights.contains(&right)
            && matches!(self.work_access(owner, file, work)?, WorkAccess::Held)
        {
            Ok(())
        } else {
            Err(AccessError::Denied)
        }
    }

    fn work_target(&self, file: &FileRevision, work: &FileWork<'_>) -> Result<Target, AccessError> {
        qualified(work.initiator)?;
        qualified(work.holder)?;
        let now = self.now()?;
        if !work.inputs.contains(file)
            || work.order_id.trim().is_empty()
            || work.expires_at_ms <= now
            || work
                .holder_lease_expires_at_ms
                .is_some_and(|deadline| deadline <= now)
            || work.expires_at_ms > MAX_SAFE_INTEGER
            || !matches!(
                work.rights,
                [FileRight::Read] | [FileRight::Read, FileRight::Derive]
            )
        {
            return Err(AccessError::Denied);
        }
        Ok(Target {
            processor: ProcessorRef::Route {
                authority: self.root.clone(),
                route_id: work.order_id.to_owned(),
            },
            // The issuer is the return audience. Bind its destination
            // to the entire frozen order, including the full input set.
            audience: AudienceRef::Destination {
                authority: work.initiator.clone(),
                destination_id: coordinate((
                    "meerkat.files.order.v1",
                    work.order_id,
                    work.holder,
                    work.inputs,
                    work.rights,
                    work.grant_temporary,
                    work.expires_at_ms,
                ))?,
            },
        })
    }

    pub fn revoke(
        &self,
        actor: &PrincipalRef,
        owner: &PrincipalRef,
        file: &FileRevision,
        grant_id: &str,
    ) -> Result<(), AccessError> {
        qualified(actor)?;
        let scope = domain(owner, file)?;
        let id = EvidenceId::new(grant_id).map_err(|_| AccessError::Denied)?;
        let reference = self
            .grants
            .issued_reference(&id)?
            .ok_or(AccessError::Denied)?;
        let record = self.grants.retained_grant(&reference)?;
        if !belongs_to(&record, &scope) || (actor != owner && actor != &record.issuer) {
            return Err(AccessError::Denied);
        }
        // The owner's file operations are rooted by the authenticated host.
        // Onward sharers may withdraw only children they issued themselves.
        let issuer = if actor == owner { &self.root } else { actor };
        self.grants.revoke(
            &AdmissionGuard::none(),
            issuer,
            &reference,
            &mut FileCustody(self),
        )?;
        Ok(())
    }

    // All delegated rights and the entire requested lifetime must fit
    // under ONE live parent. Never combine unrelated read and reshare
    // grants to obtain broader child rights.
    fn parent(
        &self,
        actor: &PrincipalRef,
        scope: &ResourceDomain,
        rights: &[FileRight],
        expires_at_ms: u64,
    ) -> Result<GrantLineageRef, AccessError> {
        let parents = self.live(scope, Some((actor, &Target::direct(actor))))?;
        let parent = parents
            .iter()
            .find(|p| {
                p.expires_at_ms >= expires_at_ms
                    && p.rights.contains(&FileRight::Reshare)
                    && rights.iter().all(|right| p.rights.contains(right))
            })
            .ok_or(AccessError::Denied)?;
        let parent_id = EvidenceId::new(&parent.grant_id).map_err(|_| AccessError::Unavailable)?;
        self.grants
            .issued_reference(&parent_id)?
            .ok_or(AccessError::Unavailable)
    }

    fn issue(
        &self,
        actor: &PrincipalRef,
        scope: &ResourceDomain,
        mut grant: Grant,
        target: Option<&Target>,
    ) -> Result<Grant, AccessError> {
        qualified(actor)?;
        qualified(&grant.grantee)?;
        grant.rights.sort_unstable();
        grant.rights.dedup();
        if grant.rights.is_empty()
            || grant.grantee == *actor
            || grant.grantee == scope.authority
            || grant.expires_at_ms > MAX_SAFE_INTEGER
            || grant.expires_at_ms <= self.now()?
        {
            return Err(AccessError::Invalid);
        }
        let restrictions = ExecutionRestrictions {
            actions: ExactRestriction::exact(grant.rights.iter().copied().map(action)),
            resource_domains: DomainRestriction::exact([scope.clone()]),
            processors: target.map_or_else(ExactRestriction::unrestricted, |t| {
                ExactRestriction::exact([t.processor.clone()])
            }),
            audiences: target.map_or_else(ExactRestriction::unrestricted, |t| {
                ExactRestriction::exact([t.audience.clone()])
            }),
            lifetime: LifetimeRestriction::window(0, grant.expires_at_ms),
            delegation_depth: if grant.rights.contains(&FileRight::Reshare) {
                DelegationDepth::unrestricted()
            } else {
                DelegationDepth::remaining(0)
            },
        };
        let id = EvidenceId::new(&grant.grant_id).map_err(|_| AccessError::Invalid)?;
        let root_issue = actor == &scope.authority;
        let issuer = if root_issue { &self.root } else { actor };
        let reference = if let Some(existing) = self.grants.issued_reference(&id)? {
            existing
        } else {
            let result = if root_issue {
                self.grants.issue_root(
                    &AdmissionGuard::none(),
                    issuer,
                    id.clone(),
                    grant.grantee.clone(),
                    Some(scope.authority.clone()),
                    restrictions.clone(),
                )
            } else {
                let parent_ref = self.parent(actor, scope, &grant.rights, grant.expires_at_ms)?;
                self.grants.issue_child(
                    &AdmissionGuard::none(),
                    actor,
                    &parent_ref,
                    id.clone(),
                    grant.grantee.clone(),
                    restrictions.clone(),
                )
            };
            match result {
                Ok(reference) => reference,
                Err(GrantRefusal::Duplicate) => self
                    .grants
                    .issued_reference(&id)?
                    .ok_or(AccessError::Unavailable)?,
                Err(error) => return Err(error.into()),
            }
        };
        // A replay is pinned to the original parent. Even a new grant
        // giving the same rights cannot revive the revoked operation.
        let retained = self.grants.retained_grant(&reference)?;
        if retained.issuer != *issuer
            || retained.grantee != grant.grantee
            || retained.restrictions != restrictions
            || !belongs_to(&retained, scope)
        {
            return Err(AccessError::Conflict);
        }
        let chain = self.grants.retained_lineage(&reference)?;
        self.grants
            .resolve_lineage(&chain, &grant.grantee, Some(&scope.authority))?
            .check_current()
            .map_err(|_| AccessError::Unavailable)?;
        Ok(grant)
    }

    fn live(
        &self,
        scope: &ResourceDomain,
        requested: Option<(&PrincipalRef, &Target)>,
    ) -> Result<Vec<Grant>, AccessError> {
        // Compute a fresh projection from the retained generated owner. No
        // concurrent grant change can splice two generations of observations.
        self.grants
            .try_with_owner_changes_excluded(|| {
                let mut result = Vec::new();
                for reference in self.grants.unrevoked_grants(|_| true)? {
                    let retained = self.grants.retained_grant(&reference)?;
                    if requested.is_some_and(|(actor, _)| actor != &retained.grantee)
                        || !belongs_to(&retained, scope)
                    {
                        continue;
                    }
                    let chain = self.grants.retained_lineage(&reference)?;
                    let binding = match self.grants.resolve_lineage(
                        &chain,
                        &retained.grantee,
                        Some(&scope.authority),
                    ) {
                        Ok(binding) => binding,
                        Err(GrantRefusal::Denied) => continue,
                        Err(error) => return Err(error.into()),
                    };
                    let inventory;
                    let target = match requested {
                        Some((_, target)) => target,
                        None => {
                            inventory =
                                Target::inventory(&retained.grantee, binding.restrictions())?;
                            &inventory
                        }
                    };
                    let rights = target.admitted(binding.restrictions(), scope, self.now()?);
                    if !rights.is_empty() {
                        result.push(Grant {
                            grant_id: reference.grant_id.as_str().to_owned(),
                            grantee: retained.grantee,
                            rights,
                            expires_at_ms: binding.expires_at_ms(),
                            scoped_order_id: target.scoped_order_id(),
                        });
                    }
                }
                Ok(result)
            })
            .map_err(|_| AccessError::Unavailable)?
    }
}

fn belongs_to(record: &RetainedGrant, scope: &ResourceDomain) -> bool {
    record.represented_subject.as_ref() == Some(&scope.authority)
        && record.restrictions.resource_domains == DomainRestriction::exact([scope.clone()])
}

// This private journal is never installed in native controller admission.
// Additionally every file grant has a finite lifetime, including parents:
// resolve_controller_lineage rejects such grants unconditionally. Check
// that immutable property on the actual retained reference at mutation.
struct FileCustody<'a>(&'a FileGrants);

impl ControllerGrantMutationCustody for FileCustody<'_> {
    fn with_unreferenced_controller_grant<T, E>(
        &mut self,
        reference: &GrantLineageRef,
        mutate: impl FnOnce() -> Result<T, E>,
    ) -> Result<Result<T, E>, ControllerCustodyRefusal> {
        let record = self
            .0
            .grants
            .retained_grant(reference)
            .map_err(|_| ControllerCustodyRefusal::Unavailable)?;
        if reference.root_authority != self.0.root
            || !matches!(
                record.restrictions.lifetime.bound(),
                LifetimeBound::Window { .. }
            )
        {
            return Err(ControllerCustodyRefusal::Unavailable);
        }
        Ok(mutate())
    }
}

#[cfg(test)]
mod tests;
