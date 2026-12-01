//! The application's explicit policy, prepared before native assembly.
//! This retains one immutable registry through each native prepare/finish.
use std::sync::{Arc, OnceLock};

pub(crate) mod service_policy;
pub use service_policy::{
    ActiveMemberToolPolicyDecision, ApplicationToolPolicyRecoveryDecision,
    ApplicationToolPolicyRecoveryRequest, MemberPolicyLifetime, ServiceToolInvocation,
    ServiceToolPolicyApproval, ServiceToolPolicyNativeOutcome, ServiceToolPolicyObservation,
    ServiceToolPolicyProposal, ServiceToolPolicySelection, ServiceToolPolicyVersion,
};

use meerkat_core::{
    ApplicationToolPolicyBinding, CompiledApplicationToolPolicy, MobMemberBinding,
    PreparedToolCatalog, PreparedToolSurface, ToolConsequenceNarrowingPolicy,
    ToolConsequencePolicyRegistry, ToolIdentity, ToolSurfaceSelection,
};
use meerkat_mobkit::member_tool_policy::{
    CompiledPolicyProvider, providers_from_canonical_payloads,
};
use meerkat_toolkit::host_lifetime::control::HostLifetimeError;

/// Pure canonical validation. Preparation stays separate because candidate
/// validation must not start native policy evaluation workers.
pub(super) struct ValidatedInstalledToolPolicy {
    compiled: CompiledApplicationToolPolicy,
    providers: Vec<Arc<CompiledPolicyProvider>>,
}
impl ValidatedInstalledToolPolicy {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, HostLifetimeError> {
        let compiled = CompiledApplicationToolPolicy::parse_canonical_json(bytes)
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        let providers = providers_from_canonical_payloads([bytes.to_vec()])
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        Ok(Self {
            compiled,
            providers,
        })
    }

    pub(super) fn contains_member(&self, member: &MobMemberBinding) -> bool {
        self.compiled
            .members
            .iter()
            .any(|row| row.member_identity == member.member)
    }

    /// Both values came through canonical native parsing. Compare the whole
    /// typed artifact, including grants and source provenance, not only policy
    /// identifiers. Returning the supplied value preserves its exact registry.
    pub(super) fn adopt(
        self,
        prepared: PreparedInstalledToolPolicy,
    ) -> Result<PreparedInstalledToolPolicy, HostLifetimeError> {
        if &self.compiled != prepared.compiled.as_ref() {
            return Err(HostLifetimeError::InvalidSelection);
        }
        Ok(prepared)
    }

    pub(super) fn prepare(self) -> Result<PreparedInstalledToolPolicy, HostLifetimeError> {
        let registry = Arc::new(
            ToolConsequencePolicyRegistry::new(
                self.providers
                    .iter()
                    .cloned()
                    .map(|provider| provider as Arc<dyn ToolConsequenceNarrowingPolicy>)
                    .collect(),
                Default::default(),
                None,
            )
            .map_err(|_| HostLifetimeError::Unavailable)?,
        );
        Ok(PreparedInstalledToolPolicy {
            compiled: Arc::new(self.compiled),
            registry,
            providers: self.providers,
            service_owner: Arc::new(OnceLock::new()),
            service_owner_init: Arc::new(tokio::sync::Mutex::new(())),
        })
    }
}

/// Clones share the same registry and actual providers. A later surface never
/// selects a policy; only an explicit trusted same-slot successor can advance it.
#[derive(Clone)]
pub struct PreparedInstalledToolPolicy {
    compiled: Arc<CompiledApplicationToolPolicy>,
    registry: Arc<ToolConsequencePolicyRegistry>,
    providers: Vec<Arc<CompiledPolicyProvider>>,
    service_owner: Arc<OnceLock<Arc<service_policy::ServicePolicyOwner>>>,
    service_owner_init: Arc<tokio::sync::Mutex<()>>,
}
impl PreparedInstalledToolPolicy {
    /// Construct the actual native registry before assembly. This starts its
    /// existing evaluation workers, not an agent runtime.
    pub fn from_canonical(bytes: &[u8]) -> Result<Self, HostLifetimeError> {
        ValidatedInstalledToolPolicy::parse(bytes)?.prepare()
    }
    pub fn registry(&self) -> Arc<ToolConsequencePolicyRegistry> {
        self.registry.clone()
    }
    /// Selected compilation inputs retained by this handle. Native evaluation
    /// reads the shared provider snapshot, not this historical input accessor.
    pub fn compiled(&self) -> &CompiledApplicationToolPolicy {
        &self.compiled
    }

    /// Bind the one actual application service-decision owner before any
    /// native configuration is exposed. Clones retain the same provider/slot.
    pub(crate) async fn bind_service_owner(
        &self,
        store: Arc<dyn toolkit_store::ToolkitStore>,
        scope: toolkit_store::StoreScope,
        application: meerkat_core::PrincipalRef,
        participant: Option<Arc<dyn crate::private_originals::ApplicationServicePolicy>>,
        classes: Vec<meerkat_toolkit::host_lifetime::policy::CompiledMemberClass>,
    ) -> Result<Arc<service_policy::ServicePolicyOwner>, HostLifetimeError> {
        let _initialization = self.service_owner_init.lock().await;
        if let Some(owner) = self.service_owner.get() {
            if !owner.same_binding(&store, &scope, &application, &participant, &classes) {
                return Err(HostLifetimeError::InvalidSelection);
            }
            owner.recover().await?;
            return Ok(owner.clone());
        }
        if self.providers.len() != 1 {
            return Err(HostLifetimeError::InvalidSelection);
        }
        let bootstrap = self
            .compiled
            .canonical_json()
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        let owner = service_policy::ServicePolicyOwner::open(
            store,
            scope,
            application,
            self.providers[0].clone(),
            String::from_utf8(bootstrap).map_err(|_| HostLifetimeError::InvalidSelection)?,
            participant,
            classes,
        )
        .await?;
        self.service_owner
            .set(owner.clone())
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        Ok(owner)
    }

    /// Decorate the existing native customizer once before runtime assembly.
    /// Every actual construction or restart resolves only the same owner's
    /// current concrete admission and a trusted host implementation factory.
    pub fn member_class_customizer(
        &self,
        inner: Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer>,
        factory: Arc<dyn super::dynamic_members::MemberClassFactory>,
    ) -> Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer> {
        super::dynamic_members::customize_member_classes(self.clone(), inner, factory)
    }
    /// Validate the actual dispatcher produced by the trusted gateway callback
    /// customizer. Declaration-only instances are bound during construction.
    pub fn member_class_gateway_customizer(
        &self,
        inner: Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer>,
    ) -> Arc<dyn meerkat_mobkit::identity_first::AgentCustomizer> {
        super::dynamic_members::customize_gateway_member_classes(self.clone(), inner)
    }
    pub(crate) async fn bind_member_class_surface(
        &self,
        expected: &super::dynamic_members::MemberClassAdmission,
        identities: &[meerkat_core::ToolIdentity],
    ) -> Result<(), HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .bind_member_surface(expected, identities)
            .await
    }
    pub(crate) fn member_class_build_admission(
        &self,
        identity: &meerkat_mobkit::identity_first::AgentIdentity,
    ) -> Result<Option<super::dynamic_members::MemberClassAdmission>, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.member_build_admission(identity),
            None => Ok(None),
        }
    }

    pub(crate) fn member_class_callback_bundle(
        &self,
        admission: &super::dynamic_members::MemberClassAdmission,
    ) -> Result<String, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .callback_bundle(admission)
    }

    /// Concrete instance admission on the same current application policy owner.
    pub async fn admit_member_class(
        &self,
        request: super::dynamic_members::MemberClassAdmissionRequest,
    ) -> Result<super::dynamic_members::AdmittedMemberClass, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .admit_member(request)
            .await
    }
    /// Atomic canonical observation; authorization is separate from the record
    /// and does not make a retained predecessor usable for native work.
    pub async fn observe_member_class(
        &self,
        member: &MobMemberBinding,
    ) -> Result<super::dynamic_members::MemberClassObservation, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .observe_member(member)
            .await
    }
    pub async fn member_class_checkpoint(
        &self,
        member: &MobMemberBinding,
    ) -> Result<super::dynamic_members::MemberClassCheckpoint, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .member_checkpoint(member)
            .await
    }
    /// Re-admit only the exact retired decision/revision the application read.
    /// A new ID alone never revives an instance or preserves its old authority.
    pub async fn readmit_member_class(
        &self,
        expected: super::dynamic_members::MemberClassCheckpoint,
        request: super::dynamic_members::MemberClassAdmissionRequest,
    ) -> Result<super::dynamic_members::AdmittedMemberClass, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .readmit_member(expected, request)
            .await
    }
    /// Reserve an exact packaged class and concrete destination before its
    /// trusted gateway callback dispatcher exists. This grants no native entry.
    pub async fn reserve_member_class(
        &self,
        id: toolkit_package::Id,
        instance: meerkat_toolkit::host_lifetime::policy::CompiledMemberClassInstance,
    ) -> Result<super::dynamic_members::AdmittedMemberClass, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .admit_member_declaration(id, instance)
            .await
    }
    /// Explicit conditional successor for the declaration-only Add path.
    /// The supplied checkpoint never substitutes for current application approval.
    pub async fn readmit_member_class_declaration(
        &self,
        expected: super::dynamic_members::MemberClassCheckpoint,
        id: toolkit_package::Id,
        instance: meerkat_toolkit::host_lifetime::policy::CompiledMemberClassInstance,
    ) -> Result<super::dynamic_members::AdmittedMemberClass, HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .readmit_member_declaration(expected, id, instance)
            .await
    }
    /// Narrow an exact retained admission even after its approval expires.
    /// This never recreates approval or selects another member by name alone.
    pub async fn retire_member_class(
        &self,
        id: &toolkit_package::Id,
        member: &MobMemberBinding,
    ) -> Result<(), HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .retire_member_exact(id, member)
            .await
    }
    pub fn member_class_destination(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
    ) -> Result<Option<meerkat_mob::MemberDestinationSelection>, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.member_destination(identity),
            None => Ok(None),
        }
    }
    pub(crate) async fn select_member_class_destination(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
    ) -> Result<Option<meerkat_mob::MemberDestinationSelection>, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.select_member_destination(identity).await,
            None => Ok(None),
        }
    }
    pub(crate) async fn verify_member_class_registration(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
    ) -> Result<(), HostLifetimeError> {
        self.service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?
            .verify_member_registration(identity)
            .await
    }
    /// Correlation capacity only; every destination still needs exact native identity validation.
    pub fn member_class_registration_capacity(&self) -> Result<usize, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.member_capacity(),
            None => Ok(0),
        }
    }
    /// Read this exact handle through its existing canonical policy owner.
    /// This is current authorization evidence, not native activation or a grant.
    pub fn current_member_class(
        &self,
        admitted: &super::dynamic_members::AdmittedMemberClass,
    ) -> Result<super::dynamic_members::MemberClassAdmission, HostLifetimeError> {
        let owner = self
            .service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?;
        if !Arc::ptr_eq(owner, &admitted.owner) {
            return Err(HostLifetimeError::WrongOwner);
        }
        let current = owner
            .observed_admission(&admitted.instance().member.member)?
            .ok_or(HostLifetimeError::Denied)?;
        if current.id != *admitted.admission_id()
            || current.class != *admitted.class()
            || current.instance != *admitted.instance()
            || current.workflow.as_ref() != admitted.workflow()
        {
            return Err(HostLifetimeError::Denied);
        }
        Ok(current)
    }
    /// Select an existing Active shared admission through this process's
    /// current application-policy owner. The supplied record is an equality
    /// precondition, never permission. This issues no Add token, writes no
    /// policy and restores no native registration, source or controller custody.
    pub fn restore_workflow_member_class(
        &self,
        expected: &super::dynamic_members::MemberClassAdmission,
    ) -> Result<super::dynamic_members::AdmittedMemberClass, HostLifetimeError> {
        use super::dynamic_members::{AdmittedMemberClass, MemberClassAdmissionPhase};
        use meerkat_toolkit::host_lifetime::policy::CompiledMemberClassPurpose;
        let owner = self
            .service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?;
        let current = owner
            .observed_admission(&expected.instance.member.member)?
            .ok_or(HostLifetimeError::Denied)?;
        let MemberClassAdmissionPhase::Active {
            context,
            context_generation,
        } = &current.phase
        else {
            return Err(HostLifetimeError::Denied);
        };
        if &current != expected
            || current.class.purpose != CompiledMemberClassPurpose::SharedWorkflow
            || current.workflow.is_none()
            || current.route.is_none()
            || current.installed_surface.is_none()
            || current.native_surface.is_none()
            || current.destination.as_ref().is_none_or(|destination| {
                &destination.context != context
                    || destination.context_generation != *context_generation
            })
        {
            return Err(HostLifetimeError::Denied);
        }
        Ok(AdmittedMemberClass {
            owner: owner.clone(),
            admission: current,
            tools: None,
            add_token: None,
        })
    }
    /// Select the current shared admission by the native build's canonical
    /// identity. This is the same read-only restoration as an exact record
    /// selection; it never creates an Add token or a declaration.
    pub fn restore_workflow_member_class_for_identity(
        &self,
        identity: &meerkat_mobkit::identity_first::AgentIdentity,
    ) -> Result<Option<super::dynamic_members::AdmittedMemberClass>, HostLifetimeError> {
        let owner = self
            .service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?;
        owner
            .member_build_admission(identity)?
            .as_ref()
            .map(|current| self.restore_workflow_member_class(current))
            .transpose()
    }
    /// Advance only an exact shared admission's host-resource selection.
    /// The existing canonical slot owns the conditional write. This creates
    /// no native admission, policy decision, grant or resource-use permission.
    pub async fn retain_workflow_member_resource(
        &self,
        admitted: &super::dynamic_members::AdmittedMemberClass,
        expected: &super::dynamic_members::MemberClassAdmission,
        checkpoint: &super::dynamic_members::MemberClassCheckpoint,
        selected: meerkat_toolkit::host_lifetime::control::SelectedHostArtifact,
    ) -> Result<super::dynamic_members::MemberClassAdmission, HostLifetimeError> {
        let owner = self
            .service_owner
            .get()
            .ok_or(HostLifetimeError::Unavailable)?;
        if !Arc::ptr_eq(owner, &admitted.owner) {
            return Err(HostLifetimeError::WrongOwner);
        }
        if self.current_member_class(admitted)? != *expected {
            return Err(HostLifetimeError::Denied);
        }
        owner
            .retain_workflow_resource(expected, checkpoint, selected)
            .await
    }
    pub(crate) fn member_class_admission(
        &self,
        member: &MobMemberBinding,
    ) -> Result<Option<super::dynamic_members::MemberClassAdmission>, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.observed_admission(member),
            None => Ok(None),
        }
    }
    pub(crate) async fn prepare_member_class(
        &self,
        identity: &meerkat_mob::MemberRuntimeBuildIdentity,
        surface: &PreparedToolSurface,
    ) -> Result<bool, HostLifetimeError> {
        match self.service_owner.get() {
            Some(owner) => owner.prepare_member(identity, surface).await,
            None => Ok(false),
        }
    }

    /// A bound replacement may select only the exact current policy already
    /// approved and observed by this application's canonical decision owner.
    /// Unbound construction retains the native prior/candidate validation.
    /// Neither replacement artifacts nor the bootstrap accessor approve grants.
    pub(super) fn successor(
        mut self,
        prior: &[u8],
        candidate: &[u8],
    ) -> Result<Self, HostLifetimeError> {
        let next = CompiledApplicationToolPolicy::parse_canonical_json(candidate)
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        if self.providers.len() != 1
            || next.provider_id != self.compiled.provider_id
            || next.policy_id != self.compiled.policy_id
        {
            return Err(HostLifetimeError::InvalidSelection);
        }
        if let Some(owner) = self.service_owner.get() {
            // A replacement artifact is not an approval. The same canonical
            // owner must already have restored/accepted this exact candidate.
            // Keep compiled as the authenticated bootstrap input for adoption.
            if !owner.is_observed_current(candidate)? {
                return Err(HostLifetimeError::Denied);
            }
            return Ok(self);
        }
        // Unbound pure construction controls retain the original behavior.
        // Installed hosts bind the canonical owner before returning.
        // Validate the whole sequence before mutating the retained provider.
        let original = self
            .compiled
            .canonical_json()
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        providers_from_canonical_payloads([original.as_slice(), prior, candidate])
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        self.providers[0]
            .accept_canonical_json(prior)
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        self.providers[0]
            .accept_canonical_json(candidate)
            .map_err(|_| HostLifetimeError::InvalidSelection)?;
        self.compiled = Arc::new(next);
        Ok(self)
    }

    /// The trusted host separately authenticates the member and its installed
    /// associations. Native finish consumes this exact surface and uses this
    /// same registry. This selection is neither publication nor invocation.
    pub fn select(
        &self,
        member: &MobMemberBinding,
        surface: &PreparedToolSurface,
    ) -> Result<ToolSurfaceSelection, HostLifetimeError> {
        let contains = match self.service_owner.get() {
            Some(owner) => owner.contains_current_member(&member.member)?,
            None => self
                .compiled
                .members
                .iter()
                .any(|row| row.member_identity == member.member),
        };
        if !contains {
            return Err(HostLifetimeError::InvalidSelection);
        }
        self.registry
            .bind(
                member.clone(),
                self.compiled.provider_id.clone(),
                self.compiled.policy_id.clone(),
            )
            .map_err(|_| HostLifetimeError::Unavailable)?;
        Ok(ToolSurfaceSelection {
            binding: ApplicationToolPolicyBinding::Provider {
                provider_id: self.compiled.provider_id.clone(),
                policy_id: self.compiled.policy_id.clone(),
            },
            compiled_against: surface.clone(),
        })
    }
}

/// The source the runtime's catalog control dispatcher gives its two tools.
/// The dispatcher keeps the value private; a row holds this copy to the
/// identities the dispatcher really offers.
const CATALOG_CONTROL_SOURCE: &str = "control_plane";

/// Whether `identity` is one of the runtime's two deferred catalog controls:
/// the search or the load tool by name AND by the control dispatcher's own
/// provenance. The runtime composes the two for a member whenever its
/// catalog is exact, whatever its host recorded, so a host's record made on
/// a runtime that did not compose them cannot name them. A tool a host
/// registers under one of the two names is not a control and is judged as
/// any other tool. The grant request tool is not a control either.
pub(crate) fn is_runtime_catalog_control(identity: &ToolIdentity) -> bool {
    let name = identity.name.as_str();
    (name == meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME
        || name == meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME)
        && identity.provenance.as_ref().is_some_and(|provenance| {
            provenance.kind == meerkat_core::ToolSourceKind::Builtin
                && provenance.source_id.as_str() == CATALOG_CONTROL_SOURCE
                && provenance.artifact.is_none()
        })
}

/// Whether a host's `recorded` identities answer for `identity`: the record
/// holds it, or it is one of the runtime's catalog controls.
pub(crate) fn recorded_or_catalog_control(
    recorded: &[ToolIdentity],
    identity: &ToolIdentity,
) -> bool {
    is_runtime_catalog_control(identity) || recorded.contains(identity)
}

/// Whether two recorded native surfaces are the same once the runtime's
/// catalog controls are left out of both. Each is as its builder made it,
/// in name order.
pub(crate) fn same_apart_from_catalog_controls(
    left: &[ToolIdentity],
    right: &[ToolIdentity],
) -> bool {
    left.iter()
        .filter(|identity| !is_runtime_catalog_control(identity))
        .eq(right
            .iter()
            .filter(|identity| !is_runtime_catalog_control(identity)))
}

/// Full actual identities require installed associations, even if hidden by
/// static filters. An honestly Complete catalog contributes its exact entries;
/// VisibleOnly never becomes a guessed deferred inventory. The runtime's two
/// catalog controls are its own and need no association.
pub(super) fn validate_installed_surface(
    surface: &PreparedToolSurface,
    installed: &[ToolIdentity],
) -> Result<(), HostLifetimeError> {
    if surface
        .tools
        .iter()
        .any(|identity| !recorded_or_catalog_control(installed, identity))
        || surface
            .projected
            .iter()
            .any(|identity| !surface.tools.contains(identity))
        || matches!(&surface.catalog, PreparedToolCatalog::Complete(entries)
            if entries.iter().any(|entry| !recorded_or_catalog_control(installed, &entry.identity)))
    {
        return Err(HostLifetimeError::InvalidSelection);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::{
        CompiledMemberToolGrants, CompiledPolicySourceProvenance, PolicyDigest, PolicyId,
        PolicyProviderId, PolicyRevision, ToolDef,
    };
    fn member(name: &str) -> MobMemberBinding {
        MobMemberBinding {
            mob_id: "application".into(),
            member: name.into(),
            role: "worker".into(),
        }
    }
    fn policy() -> Vec<u8> {
        CompiledApplicationToolPolicy::new(
            PolicyProviderId::new("application").unwrap(),
            PolicyId::new("explicit").unwrap(),
            PolicyRevision(1),
            CompiledPolicySourceProvenance {
                source_id: "selected".into(),
                source_digest: PolicyDigest::from_canonical_bytes(b"selected application"),
            },
            vec![CompiledMemberToolGrants {
                member_identity: "worker".into(),
                grants: vec![],
            }],
        )
        .unwrap()
        .canonical_json()
        .unwrap()
    }
    fn identity(name: &str) -> ToolIdentity {
        ToolDef::new(name, "fixture", serde_json::json!({"type":"object"})).identity()
    }
    #[test]
    fn one_registry_and_exact_selection_are_retained() {
        let prepared = PreparedInstalledToolPolicy::from_canonical(&policy()).unwrap();
        let clone = prepared.clone();
        assert!(Arc::ptr_eq(&prepared.registry(), &clone.registry()));
        let surface = PreparedToolSurface {
            tools: vec![identity("research")],
            projected: vec![],
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        let selection = clone.select(&member("worker"), &surface).unwrap();
        assert_eq!(selection.compiled_against, surface);
        assert!(matches!(
            selection.binding,
            ApplicationToolPolicyBinding::Provider { .. }
        ));
        assert!(prepared.select(&member("foreign"), &surface).is_err());
        assert!(prepared.compiled().members[0].grants.is_empty());
    }
    #[test]
    fn adoption_retains_the_original_policy_registry() {
        let bytes = policy();
        let prepared = PreparedInstalledToolPolicy::from_canonical(&bytes).unwrap();
        let registry = prepared.registry();
        let adopted = ValidatedInstalledToolPolicy::parse(&bytes)
            .unwrap()
            .adopt(prepared)
            .unwrap();
        assert!(Arc::ptr_eq(&registry, &adopted.registry()));
        assert_eq!(adopted.compiled().canonical_json().unwrap(), bytes);
        let surface = PreparedToolSurface {
            tools: vec![identity("research")],
            projected: vec![],
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        assert_eq!(
            adopted
                .select(&member("worker"), &surface)
                .unwrap()
                .compiled_against,
            surface,
        );
    }
    #[test]
    fn adoption_refuses_changed_provenance_under_the_same_policy_ids() {
        let bytes = policy();
        let prepared = PreparedInstalledToolPolicy::from_canonical(&bytes).unwrap();
        let compiled = prepared.compiled();
        let changed = CompiledApplicationToolPolicy::new(
            compiled.provider_id.clone(),
            compiled.policy_id.clone(),
            compiled.revision,
            CompiledPolicySourceProvenance {
                source_id: compiled.source.source_id.clone(),
                source_digest: PolicyDigest::from_canonical_bytes(b"different application source"),
            },
            compiled.members.clone(),
        )
        .unwrap()
        .canonical_json()
        .unwrap();
        let selected = ValidatedInstalledToolPolicy::parse(&changed).unwrap();
        assert_eq!(
            selected.compiled.provider_id,
            prepared.compiled().provider_id
        );
        assert_eq!(selected.compiled.policy_id, prepared.compiled().policy_id);
        assert_eq!(selected.compiled.revision, prepared.compiled().revision);
        assert!(matches!(
            selected.adopt(prepared),
            Err(HostLifetimeError::InvalidSelection)
        ));
    }
    #[test]
    fn actual_upper_bound_is_checked_without_projected_equality() {
        let visible = identity("visible");
        let hidden = identity("hidden");
        let surface = PreparedToolSurface {
            tools: vec![visible.clone(), hidden.clone()],
            projected: vec![visible.clone()],
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        assert!(validate_installed_surface(&surface, &[visible.clone(), hidden]).is_ok());
        assert!(validate_installed_surface(&surface, &[visible]).is_err());
        let mut foreign = surface.clone();
        foreign.projected.push(identity("not-in-this-construction"));
        assert!(validate_installed_surface(&foreign, &surface.tools).is_err());
    }
    #[test]
    fn canonical_validation_does_not_repair_bytes_or_missing_members() {
        let bytes = policy();
        let validated = ValidatedInstalledToolPolicy::parse(&bytes).unwrap();
        assert!(validated.contains_member(&member("worker")));
        assert!(!validated.contains_member(&member("foreign")));
        let mut noncanonical = bytes;
        noncanonical.push(b' ');
        assert!(ValidatedInstalledToolPolicy::parse(&noncanonical).is_err());
    }
    #[test]
    fn complete_catalog_entries_keep_their_own_full_identity() {
        let lazy = identity("lazy");
        let surface = PreparedToolSurface {
            tools: vec![],
            projected: vec![],
            catalog: PreparedToolCatalog::Complete(vec![meerkat_core::PreparedCatalogEntry {
                identity: lazy.clone(),
                plane: meerkat_core::ToolPlaneClass::Session,
                callability: meerkat_core::ToolCallability::Callable,
                deferred_eligible: true,
            }]),
        };
        assert!(validate_installed_surface(&surface, std::slice::from_ref(&lazy)).is_ok());
        assert!(validate_installed_surface(&surface, &[]).is_err());
        let unknown = PreparedToolSurface {
            tools: vec![],
            projected: vec![],
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        assert!(validate_installed_surface(&unknown, &[lazy]).is_ok());
        assert!(!unknown.contains(&identity("lazy")));
    }
    /// The identities the runtime's own control dispatcher offers.
    fn runtime_catalog_controls() -> Vec<ToolIdentity> {
        use meerkat_core::AgentToolDispatcher;
        let controls = meerkat_tools::CatalogControlDispatcher::new(
            Arc::new(meerkat::McpRouter::new_with_stdio_profile(
                meerkat::McpStdioLaunchProfile::trusted_host(),
            )),
            Arc::new(meerkat_tools::CatalogControlVisibilityProvider::new()),
        );
        controls
            .tools()
            .iter()
            .map(|tool| tool.identity())
            .collect()
    }
    fn named(name: &str, kind: meerkat_core::ToolSourceKind, source: &str) -> ToolIdentity {
        ToolIdentity {
            name: name.into(),
            provenance: Some(meerkat_core::ToolProvenance::new(kind, source)),
        }
    }
    fn complete(identities: &[ToolIdentity]) -> PreparedToolSurface {
        PreparedToolSurface {
            tools: vec![],
            projected: vec![],
            catalog: PreparedToolCatalog::Complete(
                identities
                    .iter()
                    .map(|identity| meerkat_core::PreparedCatalogEntry {
                        identity: identity.clone(),
                        plane: meerkat_core::ToolPlaneClass::Session,
                        callability: meerkat_core::ToolCallability::Callable,
                        deferred_eligible: true,
                    })
                    .collect(),
            ),
        }
    }
    #[test]
    fn the_catalog_controls_are_the_two_the_runtimes_control_dispatcher_offers() {
        let controls = runtime_catalog_controls();
        let mut names: Vec<&str> = controls
            .iter()
            .map(|identity| identity.name.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME,
                meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME,
            ]
        );
        for control in &controls {
            assert!(is_runtime_catalog_control(control), "{control:?}");
        }
        // A record that names neither answers for both, in the tools and in
        // a complete catalog, and still answers for nothing else.
        let recorded = identity("research");
        let mut tools = controls.clone();
        tools.push(recorded.clone());
        let surface = PreparedToolSurface {
            tools: tools.clone(),
            projected: tools.clone(),
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        assert!(validate_installed_surface(&surface, std::slice::from_ref(&recorded)).is_ok());
        assert!(validate_installed_surface(&surface, &[]).is_err());
        assert!(
            validate_installed_surface(&complete(&tools), std::slice::from_ref(&recorded)).is_ok()
        );
        assert!(validate_installed_surface(&complete(&tools), &[]).is_err());
    }
    #[test]
    fn a_tool_under_a_control_name_from_another_source_is_still_judged() {
        use meerkat_core::ToolSourceKind;
        let search = meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME;
        let load = meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME;
        let impostors = [
            named(search, ToolSourceKind::Callback, "host"),
            named(load, ToolSourceKind::Callback, "host"),
            named(search, ToolSourceKind::Callback, CATALOG_CONTROL_SOURCE),
            named(load, ToolSourceKind::Mcp, CATALOG_CONTROL_SOURCE),
            named(search, ToolSourceKind::Builtin, "builtin"),
            ToolIdentity {
                name: load.into(),
                provenance: None,
            },
            // The grant request tool is the runtime's too, and is no control.
            named(
                meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL,
                ToolSourceKind::Builtin,
                CATALOG_CONTROL_SOURCE,
            ),
        ];
        for impostor in &impostors {
            assert!(!is_runtime_catalog_control(impostor), "{impostor:?}");
            assert!(!recorded_or_catalog_control(&[], impostor), "{impostor:?}");
            let surface = PreparedToolSurface {
                tools: vec![impostor.clone()],
                projected: vec![impostor.clone()],
                catalog: PreparedToolCatalog::VisibleOnly,
            };
            assert!(
                validate_installed_surface(&surface, &[]).is_err(),
                "{impostor:?}"
            );
            assert!(
                validate_installed_surface(&complete(std::slice::from_ref(impostor)), &[]).is_err(),
                "{impostor:?}"
            );
            // The record that does name it answers for it, as for any tool.
            assert!(recorded_or_catalog_control(
                std::slice::from_ref(impostor),
                impostor
            ));
            // And a recorded list that gained it is another list.
            assert!(!same_apart_from_catalog_controls(
                &[],
                std::slice::from_ref(impostor)
            ));
        }
    }
    #[test]
    fn recorded_surfaces_are_compared_apart_from_the_catalog_controls() {
        let by_name = |mut identities: Vec<ToolIdentity>| {
            identities.sort_by(|left, right| left.name.cmp(&right.name));
            identities
        };
        // Names on both sides of the two controls in name order.
        let recorded = by_name(vec![identity("research"), identity("write_report")]);
        let mut with_controls = recorded.clone();
        with_controls.extend(runtime_catalog_controls());
        let with_controls = by_name(with_controls);
        assert_ne!(recorded, with_controls);
        assert!(same_apart_from_catalog_controls(&recorded, &with_controls));
        assert!(same_apart_from_catalog_controls(&with_controls, &recorded));
        assert!(same_apart_from_catalog_controls(&recorded, &recorded));
        assert!(same_apart_from_catalog_controls(
            &with_controls,
            &with_controls
        ));
        // Any other difference is a difference.
        let mut gained = with_controls.clone();
        gained.push(identity("zeta"));
        assert!(!same_apart_from_catalog_controls(&recorded, &gained));
        assert!(!same_apart_from_catalog_controls(
            &recorded,
            &with_controls[1..]
        ));
        assert!(!same_apart_from_catalog_controls(&recorded, &[]));
        let mut another_source = recorded.clone();
        another_source[0].provenance = Some(meerkat_core::ToolProvenance::new(
            meerkat_core::ToolSourceKind::Callback,
            "host",
        ));
        assert!(!same_apart_from_catalog_controls(
            &recorded,
            &another_source
        ));
    }
    #[test]
    fn successor_keeps_actual_provider_and_registry_and_fences_prior_desired_revision() {
        fn at(revision: u64, source: &str) -> Vec<u8> {
            let old = CompiledApplicationToolPolicy::parse_canonical_json(&policy()).unwrap();
            CompiledApplicationToolPolicy::new(
                old.provider_id,
                old.policy_id,
                PolicyRevision(revision),
                CompiledPolicySourceProvenance {
                    source_id: source.into(),
                    source_digest: PolicyDigest::from_canonical_bytes(source.as_bytes()),
                },
                old.members,
            )
            .unwrap()
            .canonical_json()
            .unwrap()
        }
        let prepared = PreparedInstalledToolPolicy::from_canonical(&policy()).unwrap();
        let original = prepared.clone();
        let accepted = prepared
            .successor(&at(5, "prior"), &at(6, "candidate"))
            .unwrap();
        assert!(Arc::ptr_eq(&original.registry, &accepted.registry));
        assert!(Arc::ptr_eq(&original.providers[0], &accepted.providers[0]));
        assert_eq!(
            original.providers[0].accepted_revision(&accepted.compiled.policy_id),
            Some(6)
        );
        assert!(
            accepted
                .clone()
                .successor(&at(7, "actual-prior"), &at(6, "candidate"))
                .is_err()
        );
        assert_eq!(
            original.providers[0].accepted_revision(&accepted.compiled.policy_id),
            Some(6)
        );
        assert!(
            accepted
                .clone()
                .successor(&at(6, "other-source"), &at(7, "next"))
                .is_err()
        );
        assert_eq!(
            original.providers[0].accepted_revision(&accepted.compiled.policy_id),
            Some(6)
        );
        let actual = PreparedToolSurface {
            tools: vec![identity("changed")],
            projected: vec![],
            catalog: PreparedToolCatalog::VisibleOnly,
        };
        assert_eq!(
            accepted
                .select(&member("worker"), &actual)
                .unwrap()
                .compiled_against,
            actual
        );
    }
}
