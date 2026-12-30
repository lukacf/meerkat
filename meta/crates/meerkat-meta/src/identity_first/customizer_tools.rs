//! Customizer tools that follow an identity across meerkat-side rebuilds.
//!
//! The tools a host returns from `AgentCustomizer::customize_build` used to
//! reach a member only as the per-spawn `external_tools` overlay of the one
//! spawn that ran the customizer. meerkat-mob keeps that overlay in memory
//! and never persists it, so a restart restore, an adopted occupant
//! (`MemberAlreadyExists`) or a respawn rebuilt the member without them: the
//! host's handlers stayed registered, but the live agent no longer
//! advertised the tools.
//!
//! Instead, every identity member carries ONE stable, dynamic dispatcher
//! ([`IdentityCustomizerTools`]) for its whole life. Each successful
//! `customize_build` publishes its result into that dispatcher, swapping the
//! tool list and the dispatcher that serves it (for gateway hosts, the
//! handler scope) together. meerkat composes per-spawn overlays through a
//! dynamic composite that re-reads `tools()` on every turn, so:
//!
//! - an occupant that is adopted instead of respawned already holds the
//!   identity's dispatcher, and publishing re-attaches the current tools
//!   live, without a respawn;
//! - [`CustomizerToolsSpawnCustomizer`], installed on the mob whenever an
//!   agent customizer exists, attaches the same dispatcher to every
//!   meerkat-side build of a registered identity member (a restore at start
//!   or at a wake, an explicit resume, a respawn). It is synchronous and
//!   makes no host call: it attaches the stable dispatcher rather than
//!   re-running the host. The host is asked once per build, before it, by
//!   Meta's member build preparer
//!   ([`super::build_preparer::IdentityBuildPreparer`]), which publishes into
//!   the same dispatcher.
//!
//! Members that are not roster identities (helpers, forks, flow-provisioned
//! or raw-spawned members under their own ids) are never registered and get
//! no customizer tools: `customize_build` is a contract over roster
//! identities (it takes a `DurableAgentSpec`). A raw spawn that targets a
//! roster identity's member id does get that identity's current tools.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use meerkat_core::types::{ToolCallView, ToolDef};
use meerkat_core::{
    AgentToolDispatcher, EphemeralToolBindingFingerprint, ResolvedToolExecutionPlan,
    ToolCatalogCapabilities, ToolCatalogEntry, ToolDispatchContext, ToolDispatchOutcome, ToolError,
    ToolExecutionOwnerWitness, ToolExecutionResolutionContext, ToolExecutionResolutionError,
    ToolUnavailableReason,
};
use meerkat_mob::{
    AgentIdentity as MobAgentIdentity, MobError, SpawnCustomizationContext, SpawnMemberCustomizer,
    SpawnMemberSpec,
};

use super::bridge::SessionBridge;
use super::types::AgentIdentity;

/// The session's mob operator authority, as the agent factory binds it.
type SessionMobAuthority =
    Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>;

/// One `customize_build` result: the dispatcher serving the published tools
/// (`None` when the build declared none) and the publication generation.
/// `mob_authority` is the last session mob operator authority bound on this
/// dispatcher (outer `None` until one is bound); each later publication is
/// bound with it before it serves.
#[derive(Clone)]
struct Published {
    generation: u64,
    dispatcher: Option<Arc<dyn AgentToolDispatcher>>,
    mob_authority: Option<SessionMobAuthority>,
}

/// The stable, dynamic customizer-tool dispatcher of one identity member.
///
/// Every read takes one snapshot of the current publication, so the tools a
/// turn sees and the dispatcher that serves a call come from the same
/// `customize_build` result. A call to a tool the current publication does
/// not advertise is refused typed (`ToolError::NotFound`), never routed to a
/// dispatcher (or handler scope) from an earlier publication.
///
/// Execution plans follow the same rule. A plan is resolved by the dispatcher
/// that serves the tool (so its own owner fencing and its argument-sensitive
/// mode and deadlines are kept), then witnessed against this publication; a
/// later publication, even with identical tool metadata, refuses that plan
/// (`ExecutionOwnerChanged`) and the caller resolves again.
pub struct IdentityCustomizerTools {
    member_id: MobAgentIdentity,
    current: RwLock<Published>,
    /// Distinguishes this dispatcher's plan witnesses from every other
    /// execution authority in the process.
    execution_authority_id: u64,
}

/// Process-wide source of execution authority ids for identity dispatchers.
static NEXT_EXECUTION_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

impl IdentityCustomizerTools {
    fn new(member_id: MobAgentIdentity) -> Self {
        Self {
            member_id,
            current: RwLock::new(Published {
                generation: 0,
                dispatcher: None,
                mob_authority: None,
            }),
            execution_authority_id: NEXT_EXECUTION_AUTHORITY_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// The roster member id this dispatcher belongs to.
    pub fn member_id(&self) -> &MobAgentIdentity {
        &self.member_id
    }

    fn snapshot(&self) -> Published {
        self.current
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Publish one `customize_build` result. `None` clears the tools (the
    /// build declared none). Returns the new publication generation.
    pub fn publish(&self, dispatcher: Option<Arc<dyn AgentToolDispatcher>>) -> u64 {
        let mut current = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        current.generation = current.generation.saturating_add(1);
        if let (Some(dispatcher), Some(authority)) = (dispatcher.as_ref(), &current.mob_authority) {
            dispatcher.bind_session_mob_tool_authority(authority.clone());
        }
        current.dispatcher = dispatcher;
        current.generation
    }

    /// How many times a result has been published (0: none yet).
    pub fn generation(&self) -> u64 {
        self.snapshot().generation
    }

    fn owner_for(published: &Published, tool_name: &str) -> Option<Arc<dyn AgentToolDispatcher>> {
        let dispatcher = published.dispatcher.as_ref()?;
        dispatcher
            .tools()
            .iter()
            .any(|tool| tool.name.as_ref() == tool_name)
            .then(|| Arc::clone(dispatcher))
    }

    /// The binding epoch of `tool_name` in `published`: the publication
    /// generation over the serving dispatcher's own epoch.
    fn binding_epoch_in(published: &Published, tool_name: &str) -> u64 {
        let inner = Self::owner_for(published, tool_name)
            .map_or(0, |owner| owner.execution_binding_epoch(tool_name));
        (published.generation << 32) | (inner & 0xFFFF_FFFF)
    }

    /// The binding fingerprint of `tool_name` in `published`: the serving
    /// dispatcher's catalog entry under this publication's epoch, with the
    /// serving dispatcher's own fingerprint as its dependency.
    fn binding_fingerprint_in(
        published: &Published,
        tool_name: &str,
    ) -> Result<EphemeralToolBindingFingerprint, ToolExecutionResolutionError> {
        let not_found = || ToolExecutionResolutionError::NotFound {
            tool_name: tool_name.to_string(),
        };
        let owner = Self::owner_for(published, tool_name).ok_or_else(not_found)?;
        let catalog = owner.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(not_found)?;
        let child = owner.execution_binding_fingerprint(tool_name)?;
        Ok(
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, Self::binding_epoch_in(published, tool_name))
                .with_dependency(&child),
        )
    }

    fn execution_authority_key(&self) -> String {
        format!("identity-customizer-tools:{}", self.execution_authority_id)
    }

    fn not_advertised(&self, name: &str) -> ToolError {
        tracing::debug!(
            member_id = %self.member_id,
            tool = name,
            "customizer tool call refused: the current customize_build publication does not \
             advertise it"
        );
        ToolError::NotFound {
            name: name.to_string(),
        }
    }
}

#[async_trait::async_trait]
impl AgentToolDispatcher for IdentityCustomizerTools {
    /// The current publication is bound with the session's mob operator
    /// authority, and so is every later one: a host's tools may hold
    /// operator tools that admit against it.
    fn bind_session_mob_tool_authority(&self, authority: SessionMobAuthority) {
        let mut current = self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(dispatcher) = current.dispatcher.as_ref() {
            dispatcher.bind_session_mob_tool_authority(authority.clone());
        }
        current.mob_authority = Some(authority);
    }

    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        let published = self.snapshot();
        let owner = Self::owner_for(&published, source_tool)
            .ok_or_else(|| self.not_advertised(source_tool))?;
        let changed =
            || ToolError::unavailable(source_tool, ToolUnavailableReason::ExecutionOwnerChanged);
        let before =
            Self::binding_fingerprint_in(&published, source_tool).map_err(|_| changed())?;
        let mut result = owner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        let current = self.snapshot();
        if current.generation != published.generation
            || Self::binding_fingerprint_in(&current, source_tool).as_ref() != Ok(&before)
        {
            return Err(changed());
        }
        if let meerkat_core::tool_application::ToolApplicationResolution::Call {
            name,
            binding,
            ..
        } = &mut result
        {
            let witness = ToolExecutionOwnerWitness::new(
                self.execution_authority_key(),
                published.generation.to_string(),
                Self::binding_fingerprint_in(&published, name).map_err(ToolError::from)?,
            )
            .map_err(|_| changed())?;
            *binding = binding
                .clone()
                .with_owner_witness(witness)
                .map_err(ToolError::from)?;
        }
        Ok(result)
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        match self.snapshot().dispatcher {
            Some(dispatcher) => dispatcher.tools(),
            None => Arc::from([]),
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        match self.snapshot().dispatcher {
            Some(dispatcher) => dispatcher.tool_catalog_capabilities(),
            // An empty publication is its own exact (empty) registry.
            None => ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            },
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        match self.snapshot().dispatcher {
            Some(dispatcher) => dispatcher.tool_catalog(),
            None => Arc::from([]),
        }
    }

    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        match Self::owner_for(&self.snapshot(), tool_name) {
            Some(owner) => owner.tool_mutation_class(tool_name),
            None => meerkat_core::ToolMutationClass::Unknown,
        }
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        match Self::owner_for(&self.snapshot(), tool_name) {
            Some(owner) => owner.live_bridge_effect_kind(tool_name),
            None => meerkat_core::LiveBridgeEffectKind::ExternalIo,
        }
    }

    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        Self::owner_for(&self.snapshot(), tool_name)
            .map(|owner| owner.review_entry_support(tool_name))
            .unwrap_or_default()
    }

    /// A mutable authority: every publication advances the epoch, including
    /// an identical-metadata replacement (a new handler scope behind the same
    /// tool names), so a binding fingerprinted before it is never mistaken
    /// for the current one.
    fn execution_binding_epoch(&self, tool_name: &str) -> u64 {
        Self::binding_epoch_in(&self.snapshot(), tool_name)
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<EphemeralToolBindingFingerprint, ToolExecutionResolutionError> {
        Self::binding_fingerprint_in(&self.snapshot(), tool_name)
    }

    /// Resolve through the dispatcher that serves the tool, then witness the
    /// publication it was resolved against. The serving dispatcher's plan is
    /// kept whole: its own owner witnesses, its mode and its deadlines.
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &ToolExecutionResolutionContext,
    ) -> Result<ResolvedToolExecutionPlan, ToolExecutionResolutionError> {
        let published = self.snapshot();
        let Some(owner) = Self::owner_for(&published, call.name) else {
            let _ = self.not_advertised(call.name);
            return Err(ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            });
        };
        let before = Self::binding_fingerprint_in(&published, call.name)?;
        let plan = owner.resolve_execution_plan(call, dispatch_context, resolution_context)?;
        // A publication (or an owner rebinding) during resolution: the plan
        // may belong to neither binding.
        let current = self.snapshot();
        if current.generation != published.generation
            || Self::binding_fingerprint_in(&current, call.name).as_ref() != Ok(&before)
        {
            return Err(ToolExecutionResolutionError::Unavailable {
                tool_name: call.name.to_string(),
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
            });
        }
        let witness = ToolExecutionOwnerWitness::new(
            self.execution_authority_key(),
            published.generation.to_string(),
            before,
        )?;
        plan.with_owner_witness(witness)
    }

    /// Validate against the dispatcher that serves the tool now.
    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &ToolExecutionResolutionContext,
        plan: &ResolvedToolExecutionPlan,
    ) -> Result<(), ToolExecutionResolutionError> {
        match Self::owner_for(&self.snapshot(), call.name) {
            Some(owner) => owner.validate_resolved_execution_plan(call, resolution_context, plan),
            None => Err(ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            }),
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        match self.snapshot().dispatcher {
            Some(dispatcher) => dispatcher.pending_catalog_sources(),
            None => Arc::from([]),
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        match Self::owner_for(&self.snapshot(), call.name) {
            Some(owner) => owner.dispatch(call).await,
            None => Err(self.not_advertised(call.name)),
        }
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        match Self::owner_for(&self.snapshot(), call.name) {
            Some(owner) => owner.dispatch_with_context(call, context).await,
            None => Err(self.not_advertised(call.name)),
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let published = self.snapshot();
        let Some(owner) = Self::owner_for(&published, call.name) else {
            return Err(self.not_advertised(call.name));
        };
        // Only a plan resolved against THIS publication: an earlier one, even
        // with identical tool metadata, may name another handler scope.
        let owner_changed =
            || ToolError::unavailable(call.name, ToolUnavailableReason::ExecutionOwnerChanged);
        let witness = plan
            .owner_witness(&self.execution_authority_key())
            .ok_or_else(owner_changed)?;
        let current =
            Self::binding_fingerprint_in(&published, call.name).map_err(|_| owner_changed())?;
        if witness.owner_key() != published.generation.to_string()
            || witness.binding_fingerprint() != &current
        {
            return Err(owner_changed());
        }
        owner
            .dispatch_resolved_with_context(call, context, plan)
            .await
    }
}

/// The customizer-tool dispatchers of every registered identity member,
/// keyed by roster member id (the deterministic `mob_member_id(identity)`).
#[derive(Default)]
pub struct CustomizerToolRegistry {
    entries: RwLock<BTreeMap<MobAgentIdentity, Arc<IdentityCustomizerTools>>>,
}

impl CustomizerToolRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn member_id(identity: &AgentIdentity) -> MobAgentIdentity {
        crate::member_comms_id::mob_member_id(identity.as_str())
    }

    /// Register `identity` (idempotent) and return its stable dispatcher.
    pub fn ensure(&self, identity: &AgentIdentity) -> Arc<IdentityCustomizerTools> {
        let member_id = Self::member_id(identity);
        if let Some(existing) = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&member_id)
        {
            return Arc::clone(existing);
        }
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            entries
                .entry(member_id.clone())
                .or_insert_with(|| Arc::new(IdentityCustomizerTools::new(member_id))),
        )
    }

    /// Register a roster member id directly (idempotent).
    pub fn ensure_member(&self, member_id: &MobAgentIdentity) -> Arc<IdentityCustomizerTools> {
        if let Some(existing) = self.for_member(member_id) {
            return existing;
        }
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            entries
                .entry(member_id.clone())
                .or_insert_with(|| Arc::new(IdentityCustomizerTools::new(member_id.clone()))),
        )
    }

    /// The registered dispatcher for a roster member id, if any.
    pub fn for_member(&self, member_id: &MobAgentIdentity) -> Option<Arc<IdentityCustomizerTools>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(member_id)
            .cloned()
    }

    /// Publish one `customize_build` result for `identity` (registering it
    /// if needed) and return the identity's stable dispatcher, which is what
    /// every spawn of that identity attaches.
    pub fn publish(
        &self,
        identity: &AgentIdentity,
        dispatcher: Option<Arc<dyn AgentToolDispatcher>>,
    ) -> Arc<IdentityCustomizerTools> {
        let entry = self.ensure(identity);
        entry.publish(dispatcher);
        entry
    }
}

fn same_dispatcher(a: &Arc<dyn AgentToolDispatcher>, b: &Arc<IdentityCustomizerTools>) -> bool {
    std::ptr::eq(Arc::as_ptr(a).cast::<()>(), Arc::as_ptr(b).cast::<()>())
}

/// Attaches an identity member's customizer-tool dispatcher to every
/// meerkat-side build of it: its first build, restart restore and explicit
/// resume (`SpawnSource::Resume`), respawn, delivery-time repair, and raw
/// spawns that target the identity's member id. A member is an identity's
/// when the identity is registered, when its labels carry the
/// runtime-authoritative `agent_identity` label, or when Core holds its
/// member id as an identity entry (`Self::watch_identity_entries`). Every
/// other member is left untouched.
pub struct CustomizerToolsSpawnCustomizer {
    /// The registry it attaches from. Unset while the composition that
    /// installed it has not learned whether it composes an agent customizer:
    /// it then attaches nothing.
    registry: std::sync::OnceLock<Arc<CustomizerToolRegistry>>,
    /// The session bridge whose published read of Core's identity entries
    /// tells that a member id is an identity's
    /// ([`SessionBridge::holds_identity_entry`]). Weak: the bridge holds the
    /// mob this customizer is installed on. Unset until the identity runtime
    /// is bound: a build Core starts before that attaches by registration or
    /// label only.
    entries: std::sync::OnceLock<std::sync::Weak<dyn SessionBridge>>,
}

impl CustomizerToolsSpawnCustomizer {
    pub fn new(registry: Arc<CustomizerToolRegistry>) -> Self {
        Self {
            registry: std::sync::OnceLock::from(registry),
            entries: std::sync::OnceLock::new(),
        }
    }

    /// A customizer that attaches nothing until [`Self::arm`] gives it its
    /// registry: what a composition installs on its mob before it knows
    /// whether it composes an agent customizer.
    pub(crate) fn deferred() -> Self {
        Self {
            registry: std::sync::OnceLock::new(),
            entries: std::sync::OnceLock::new(),
        }
    }

    /// Attach from `registry` from now on. A customizer that has its
    /// registry already keeps it.
    pub(crate) fn arm(&self, registry: Arc<CustomizerToolRegistry>) {
        let _ = self.registry.set(registry);
    }

    /// From now on a member whose id Core holds as an identity entry gets
    /// its identity's dispatcher at each build, registered or not: the first
    /// build of an identity created at run time (its kickoff, a wake before
    /// any roster pass or door named it) then carries the host customizer's
    /// tools, which Meta's build preparer publishes into the dispatcher
    /// before Core provisions the member. `bridge` reads Core's published
    /// machine state: no store read, no actor command, no wake. A customizer
    /// that watches a bridge already keeps it.
    pub(crate) fn watch_identity_entries(&self, bridge: &Arc<dyn SessionBridge>) {
        let _ = self.entries.set(Arc::downgrade(bridge));
    }
}

impl crate::member_comms_id::IdentityEntries for CustomizerToolsSpawnCustomizer {
    /// Whether Core holds `member` as an identity entry, as the watched
    /// bridge reads it; `false` while no bridge is watched.
    fn holds_identity_entry(&self, member: &MobAgentIdentity) -> bool {
        self.entries
            .get()
            .and_then(std::sync::Weak::upgrade)
            .is_some_and(|bridge| bridge.holds_identity_entry(member))
    }
}

impl SpawnMemberCustomizer for CustomizerToolsSpawnCustomizer {
    fn customize_spawn(
        &self,
        _ctx: &SpawnCustomizationContext,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        self.apply(spec);
        Ok(())
    }
}

impl CustomizerToolsSpawnCustomizer {
    /// The customizer body, factored off the trait so tests can drive it:
    /// `SpawnCustomizationContext` is `#[non_exhaustive]` and only
    /// meerkat-mob constructs it. The attachment does not depend on the spawn
    /// source: every build of a registered identity member gets it.
    fn apply(&self, spec: &mut SpawnMemberSpec) {
        let Some(registry) = self.registry.get() else {
            return;
        };
        // A member the mob places on another host is built there, from that
        // host's own configuration. The identity's dispatcher lives in this
        // process, so it cannot be attached to such a build, and Core refuses
        // a placed build that carries one
        // (`NonPortablePerSpawnExternalTools`). A placed member is meant to
        // have the customizer's tools as a local one does; until a tool of
        // this process can reach it, it carries none of them.
        if spec.placement.is_some() {
            return;
        }
        // A member Meta built for an identity carries the
        // runtime-authoritative `agent_identity` label (raw member creation
        // may not supply it), and the roster entry keeps it. That marks a
        // restored identity member even when meerkat restores the mob before
        // Meta has seen the roster, so it is registered here, at its first
        // build, and receives the identity's tools when they are published.
        // A member id Core holds as an identity entry is an identity's too,
        // whoever seated it: its dispatcher is attached at its first build,
        // before the runtime registered it.
        let entry = match registry.for_member(&spec.identity) {
            Some(entry) => entry,
            None if crate::member_comms_id::resolve_member_identity(
                self,
                &spec.identity,
                spec.labels.as_ref().unwrap_or(&BTreeMap::new()),
            )
            .is_some() =>
            {
                registry.ensure_member(&spec.identity)
            }
            None => return,
        };
        spec.external_tools = Some(match spec.external_tools.take() {
            None => entry,
            // Meta's own identity spawn already attached it.
            Some(existing) if same_dispatcher(&existing, &entry) => existing,
            // A raw spawn of the identity's member id that brought its own
            // overlay: the customizer tools win name collisions, the rest
            // stays reachable.
            Some(existing) => {
                crate::tool_compose::ComposedExternalTools::over(entry, Some(existing))
            }
        });
    }
}

/// Runs several spawn customizers in order: this crate's one composer.
/// meerkat-mob has a single `SpawnMemberCustomizer` slot; composing keeps a
/// later installer from silently replacing an earlier one. Every hook reaches
/// every customizer, so a customizer's own `customize_resume` still runs when
/// a member is rebuilt on its durable session, and its own
/// `check_placed_profile` when a member is placed on another host.
pub struct ComposedSpawnMemberCustomizer {
    chain: meerkat_mob::SpawnMemberCustomizerChain,
}

impl ComposedSpawnMemberCustomizer {
    /// `existing` (if any) runs first, then `added`.
    pub fn over(
        existing: Option<Arc<dyn SpawnMemberCustomizer>>,
        added: Arc<dyn SpawnMemberCustomizer>,
    ) -> Arc<dyn SpawnMemberCustomizer> {
        match existing {
            None => added,
            Some(existing) => Arc::new(Self {
                chain: meerkat_mob::SpawnMemberCustomizerChain::new()
                    .then(existing)
                    .then(added),
            }),
        }
    }
}

impl SpawnMemberCustomizer for ComposedSpawnMemberCustomizer {
    fn customize_spawn(
        &self,
        ctx: &SpawnCustomizationContext,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        self.chain.customize_spawn(ctx, spec)
    }

    fn customize_resume(
        &self,
        ctx: &SpawnCustomizationContext,
        durable: &meerkat_mob::ResumedMemberView,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        self.chain.customize_resume(ctx, durable, spec)
    }

    fn check_placed_profile(
        &self,
        ctx: &SpawnCustomizationContext,
        profile: &meerkat_mob::Profile,
    ) -> Result<(), MobError> {
        self.chain.check_placed_profile(ctx, profile)
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[path = "customizer_tools_tests.rs"]
mod tests;
