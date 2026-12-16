//! Mount a portable read plan on a stock Meta host with
//! `UnifiedRuntime::builder().session_hook(Arc::new(hook))`.
//!
//! Use the same trusted roster snapshot for the hook and Meta. Reconstruct
//! the hook when deploying a different roster or declaration. The host still
//! owns account access, operator decisions and live revision checks.

use crate::embedded::{EmbeddedConnect, PlanError, ReadPlan, ReadResolver, ToolkitStore};
use async_trait::async_trait;
use meerkat_core::{
    DynamicToolComposite, RealmId, SessionId, mob_realm_id,
    service::{CreateSessionRequest, SessionError},
};
use meerkat_mob::{MobId, ProfileName};
use meerkat_mobkit::{
    SessionHook,
    identity_first::{AgentIdentity, DurableAgentSpec},
    member_comms_id::roster_member_id_for_identity,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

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

type Observer = dyn Fn(&AgentIdentity, &SessionId, Weak<EmbeddedConnect>) + Send + Sync;

/// Resolves fresh, session-local adapters on every build of a declared
/// member, including a resume. Other members keep their existing tools.
pub struct ReadPlanHook {
    mob_id: MobId,
    realm: RealmId,
    members: BTreeMap<String, (AgentIdentity, ProfileName)>,
    plan: ReadPlan,
    resolver: Arc<dyn ReadResolver + Send + Sync>,
    observe: Box<Observer>,
    reviews: Option<(Arc<dyn ToolkitStore>, uuid::Uuid)>,
}

impl ReadPlanHook {
    /// `observe` runs synchronously after resolution and before the build
    /// finishes. Keep the weak handle for the host's review service. Upgrade
    /// it only while inspecting pending reviews or settling a decision for
    /// that exact build. A rebuild can reuse a session ID, so retain the
    /// originating handle with each proposal. A failed build or a closed
    /// session can leave the handle expired. For required reads alone the
    /// host may pass `|_, _, _| {}`.
    pub fn new(
        mob_id: MobId,
        roster: &[DurableAgentSpec],
        plan: ReadPlan,
        resolver: Arc<dyn ReadResolver + Send + Sync>,
        observe: impl Fn(&AgentIdentity, &SessionId, Weak<EmbeddedConnect>) + Send + Sync + 'static,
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
        for identity in plan.members() {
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
            resolver,
            observe: Box::new(observe),
            reviews: None,
        })
    }

    /// Restore proposals in the same realm on each member build, including
    /// resume. The host must supply a stable, fenced deployment generation.
    /// See [`EmbeddedConnect::with_review_store`] for rotation requirements.
    /// Use [`EmbeddedConnect::settle_persisted_review`] with the observer.
    #[must_use]
    pub fn with_review_store(
        mut self,
        store: Arc<dyn ToolkitStore>,
        generation: uuid::Uuid,
    ) -> Self {
        self.reviews = Some((store, generation));
        self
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
        let session = carrier.id();
        let dispatcher = self
            .plan
            .for_member(session.clone(), identity.as_str(), self.resolver.as_ref())
            .map_err(|err| SessionError::Unsupported(err.to_string()))?
            .ok_or_else(|| SessionError::Unsupported("missing member read requirements".into()))?;
        let dispatcher = if let Some((store, generation)) = &self.reviews {
            dispatcher
                .with_review_store(store.clone(), self.realm.as_str(), *generation)
                .await
                .map_err(|err| SessionError::Unsupported(err.to_string()))?
        } else {
            dispatcher
        };
        let connect = Arc::new(dispatcher);
        (self.observe)(identity, session, Arc::downgrade(&connect));
        build.host_tools = Some(match build.host_tools.take() {
            Some(existing) => Arc::new(DynamicToolComposite::new(vec![existing, connect])),
            None => connect,
        });
        Ok(())
    }
}
