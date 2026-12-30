//! Mount a portable read plan on a stock Meta host with
//! `UnifiedRuntime::builder().session_hook(Arc::new(hook))`.
//!
//! Use the same trusted roster snapshot for the hook and Meta. Reconstruct
//! the hook when deploying a different roster or declaration. The host still
//! owns account access and live revision checks. Core enforces scoped tool
//! grants for optional reads on both fresh and resumed sessions.

use crate::embedded::{PlanError, ReadPlan, ReadResolver};
use crate::portable::http::MemberHttp;
use crate::{RECIPE_TOOLS, RecipeTools};
use async_trait::async_trait;
use meerkat_core::{
    DynamicToolComposite, RealmId, mob_realm_id,
    service::{CreateSessionRequest, SessionError},
};
use meerkat_mob::{MobId, ProfileName};
use meerkat_mobkit::{
    SessionHook,
    identity_first::{AgentIdentity, DurableAgentSpec},
    member_comms_id::roster_member_id_for_identity,
};
use std::{collections::BTreeMap, sync::Arc};

/// A declaration must select an unambiguous subset of the host's roster.
#[derive(Debug, thiserror::Error)]
pub enum ReadPlanHookError {
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error("invalid mob realm for the read plan")]
    InvalidMob,
    #[error("duplicate identity in the read plan's host roster")]
    DuplicateIdentity,
    #[error("the read plan names a member outside the host roster")]
    UnknownMember,
}

/// Resolves fresh, session-local adapters on every build of a declared
/// member, including a resume. Other members keep their existing tools.
/// A custom host must put each optional tool name in the member profile's
/// native gate. The hook cannot declare a profile through session options.
pub struct ReadPlanHook {
    mob_id: MobId,
    realm: RealmId,
    members: BTreeMap<String, (AgentIdentity, ProfileName)>,
    plan: ReadPlan,
    http: BTreeMap<String, MemberHttp>,
    discovery: BTreeMap<String, Arc<RecipeTools>>,
    #[cfg(feature = "colony-host")]
    live: BTreeMap<String, crate::embedded::LiveCatalog>,
    resolver: Arc<dyn ReadResolver + Send + Sync>,
}

impl ReadPlanHook {
    /// Bind read declarations to the destination's trusted roster. The
    /// resolver supplies adapters only when a selected member is built.
    pub fn new(
        mob_id: MobId,
        roster: &[DurableAgentSpec],
        plan: ReadPlan,
        resolver: Arc<dyn ReadResolver + Send + Sync>,
    ) -> Result<Self, ReadPlanHookError> {
        Self::with_destinations(
            mob_id,
            roster,
            plan,
            resolver,
            BTreeMap::new(),
            BTreeMap::new(),
            #[cfg(feature = "colony-host")]
            BTreeMap::new(),
        )
    }

    pub(crate) fn with_destinations(
        mob_id: MobId,
        roster: &[DurableAgentSpec],
        plan: ReadPlan,
        resolver: Arc<dyn ReadResolver + Send + Sync>,
        http: BTreeMap<String, MemberHttp>,
        discovery: BTreeMap<String, Arc<RecipeTools>>,
        #[cfg(feature = "colony-host")] live: BTreeMap<String, crate::embedded::LiveCatalog>,
    ) -> Result<Self, ReadPlanHookError> {
        plan.validate_reads()?;
        let realm = mob_realm_id(mob_id.as_str()).map_err(|_| ReadPlanHookError::InvalidMob)?;
        let by_identity: BTreeMap<_, _> = roster
            .iter()
            .map(|spec| (spec.identity.as_str(), spec))
            .collect();
        if by_identity.len() != roster.len() {
            return Err(ReadPlanHookError::DuplicateIdentity);
        }
        let mut members = BTreeMap::new();
        let identities = plan
            .members()
            .chain(http.keys().map(String::as_str))
            .chain(discovery.keys().map(String::as_str));
        #[cfg(feature = "colony-host")]
        let identities = identities.chain(live.keys().map(String::as_str));
        for identity in identities.collect::<std::collections::BTreeSet<_>>() {
            let spec = by_identity
                .get(identity)
                .ok_or(ReadPlanHookError::UnknownMember)?;
            let key = roster_member_id_for_identity(identity).to_string();
            let value = (spec.identity.clone(), spec.profile.clone());
            if members.insert(key, value).is_some() {
                return Err(ReadPlanHookError::DuplicateIdentity);
            }
        }
        Ok(Self {
            mob_id,
            realm,
            members,
            plan,
            http,
            discovery,
            #[cfg(feature = "colony-host")]
            live,
            resolver,
        })
    }
}

#[async_trait]
impl SessionHook for ReadPlanHook {
    async fn before_create(&self, request: &mut CreateSessionRequest) -> Result<(), SessionError> {
        let Some(build) = request.build.as_mut() else {
            return Ok(());
        };
        let Some(binding) = &build.mob_member_binding else {
            return Ok(());
        };
        if binding.mob_id != self.mob_id.as_str() {
            return Ok(());
        }
        let Some((identity, profile)) = self.members.get(&binding.member) else {
            return Ok(());
        };
        if binding.role != profile.as_str() || build.realm_id.as_ref() != Some(&self.realm) {
            return Err(SessionError::Unsupported(
                "read plan member profile or realm changed".into(),
            ));
        }
        // Meta preassigns the session ID even when minting a new member.
        let carrier = build
            .resume_session
            .as_ref()
            .ok_or_else(|| SessionError::Unsupported("missing read plan member session".into()))?;
        if let Some(saved) = carrier
            .try_session_metadata()
            .map_err(|_| SessionError::Unsupported("invalid read plan member session".into()))?
            && (saved
                .mob_member_binding
                .as_ref()
                .is_some_and(|old| old != binding)
                || saved
                    .realm_id
                    .as_ref()
                    .is_some_and(|old| old != &self.realm))
        {
            return Err(SessionError::Unsupported(
                "read plan session belongs to a different member or realm".into(),
            ));
        }
        let session = carrier.id().clone();
        // The factory validates declared denials before it mounts the
        // grant request tool. Name that stock tool in the host vocabulary
        // so a portable profile can hide it through Core's own policy.
        if let Some(restriction) = build.declared_tool_restriction.as_mut()
            && restriction
                .deny
                .contains(meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL)
        {
            restriction
                .vocabulary
                .entry(meerkat_core::ToolVocabularySource::HostTools)
                .or_default()
                .insert(meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL);
        }
        let discovery = self.discovery.get(identity.as_str());
        if let Some(tools) = discovery {
            let reserved = |name: &str| RECIPE_TOOLS.contains(&name);
            if build
                .mcp_servers
                .iter()
                .flat_map(|s| s.tool_names.values())
                .any(|n| reserved(n))
                || [build.host_tools.as_ref(), build.external_tools.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|dispatcher| {
                        dispatcher
                            .tool_catalog()
                            .iter()
                            .any(|entry| reserved(entry.tool.name.as_str()))
                    })
            {
                return Err(SessionError::Unsupported(
                    "hosted discovery tool name already in use".into(),
                ));
            }
            build.host_tools = Some(match build.host_tools.take() {
                Some(existing) => {
                    Arc::new(DynamicToolComposite::new(vec![existing, tools.clone()]))
                }
                None => tools.clone(),
            });
        }
        let http = self.http.get(identity.as_str());
        if let Some(source) = http {
            source.install(identity.as_str(), build)?;
        }
        let mut installed = http.is_some() || discovery.is_some();
        if let Some(dispatcher) = self
            .plan
            .for_member(session.clone(), identity.as_str(), self.resolver.as_ref())
            .map_err(|err| SessionError::Unsupported(err.to_string()))?
        {
            dispatcher
                .install(build)
                .map_err(|err| SessionError::Unsupported(err.to_string()))?;
            installed = true;
        }
        // Install last so the ordinary catalog collision checks also see
        // the destination's fixed reads, including required local adapters.
        #[cfg(feature = "colony-host")]
        if let Some(catalog) = self.live.get(identity.as_str()) {
            catalog
                .install(session, build)
                .map_err(|err| SessionError::Unsupported(err.to_string()))?;
            installed = true;
        }
        if !installed {
            return Err(SessionError::Unsupported(
                "missing member read requirements".into(),
            ));
        }
        Ok(())
    }
}
