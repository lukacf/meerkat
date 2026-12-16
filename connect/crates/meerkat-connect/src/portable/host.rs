//! Compose a reviewed portable team with a fresh Meta runtime builder.
//! No Guide, gateway, setup helper or catalog lookup runs during assembly.

use super::PortableTeam;
use crate::{
    embedded::{EmbeddedConnect, ReadResolver},
    meta::{ReadPlanHook, ReadPlanHookError},
};
use async_trait::async_trait;
use meerkat_core::SessionId;
use meerkat_mobkit::{
    UnifiedRuntime, UnifiedRuntimeBuilder,
    identity_first::{
        AgentIdentity, ManagedPeerEdge, MutableRosterProvider, TopologyContext, TopologyError,
        TopologyProvider,
    },
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Weak},
};

type Observer = dyn Fn(&AgentIdentity, &SessionId, Weak<EmbeddedConnect>) + Send + Sync;

/// Destination-owned adapters and per-session review observer. Read-only
/// portable teams use session-local proposals, including after a restart.
pub struct HostReads {
    resolver: Arc<dyn ReadResolver + Send + Sync>,
    observe: Box<Observer>,
}

impl HostReads {
    /// See [`ReadPlanHook::new`] for the lifetime of the observer's weak
    /// handle. For a team with only required reads, pass `|_, _, _| {}`.
    pub fn new(
        resolver: Arc<dyn ReadResolver + Send + Sync>,
        observe: impl Fn(&AgentIdentity, &SessionId, Weak<EmbeddedConnect>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            resolver,
            observe: Box::new(observe),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("this team declares service reads and requires a destination resolver")]
    MissingReads,
    #[error(transparent)]
    Hook(#[from] ReadPlanHookError),
}

// Meta stores each peer pair once, in canonical order. Restrict every
// reconciliation to the declared links whose endpoints are both present.
struct Peers(Vec<ManagedPeerEdge>);

impl Peers {
    fn for_targets(&self, targets: &[AgentIdentity]) -> Vec<ManagedPeerEdge> {
        let present: BTreeSet<_> = targets.iter().collect();
        self.0
            .iter()
            .filter(|edge| present.contains(edge.a()) && present.contains(edge.b()))
            .cloned()
            .collect()
    }
}

#[async_trait]
impl TopologyProvider for Peers {
    async fn compute_edges(
        &self,
        target_identities: &[AgentIdentity],
        _: &TopologyContext,
    ) -> Result<Vec<ManagedPeerEdge>, TopologyError> {
        Ok(self.for_targets(target_identities))
    }
}

impl PortableTeam {
    /// Consume the unchanged result of [`PortableTeam::parse`] or
    /// [`super::selection::TeamSelector::recover`] and return a fresh builder
    /// and the initial message recipient. Peer links are bidirectional.
    ///
    /// Pass `None` for a team without reads. Any declared read requires
    /// [`HostReads`]. Resolution occurs at member build, so check the full
    /// plan against destination policy and available adapters before startup.
    ///
    /// Configure persistence, continuity, models and modules on the returned
    /// builder. Its definition, roster, topology and session hook belong to
    /// this composition. Replacing them can remove required checks. For a
    /// custom session hook chain, compose [`ReadPlanHook`] directly instead.
    pub fn into_meta_builder(
        self,
        reads: Option<HostReads>,
    ) -> Result<(UnifiedRuntimeBuilder, AgentIdentity), HostError> {
        let has_reads = self.plan.members().next().is_some();
        let mut builder = UnifiedRuntime::builder();
        if has_reads {
            let reads = reads.ok_or(HostError::MissingReads)?;
            let hook = ReadPlanHook::new(
                self.definition.id.clone(),
                &self.roster,
                self.plan,
                reads.resolver,
                reads.observe,
            )?;
            builder = builder.session_hook(Arc::new(hook));
        }
        let builder = builder
            .definition(self.definition)
            .roster_provider(Arc::new(MutableRosterProvider::new(self.roster)))
            .topology_provider(Arc::new(Peers(self.edges)));
        Ok((builder, self.entrypoint))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_missing_resolver_cannot_silently_drop_a_read_plan() {
        let bytes = include_bytes!("../../tests/fixtures/portable/team.json");
        let team = PortableTeam::parse("launch-brief", bytes).unwrap();
        assert!(matches!(
            team.into_meta_builder(None),
            Err(HostError::MissingReads)
        ));

        let mut doc: Value = serde_json::from_slice(bytes).unwrap();
        doc["requirements"]["needs"] = json!([]);
        doc["requirements"]["may_request"] = json!([]);
        let team = PortableTeam::parse("launch-brief", &serde_json::to_vec(&doc).unwrap()).unwrap();
        let (_, entry) = team.into_meta_builder(None).unwrap();
        assert_eq!(entry.as_str(), "researcher:main");
    }

    #[test]
    fn reconciliation_never_adds_an_undeclared_or_partially_seated_pair() {
        let a = AgentIdentity::parse("a:main").unwrap();
        let b = AgentIdentity::parse("b:main").unwrap();
        let c = AgentIdentity::parse("c:main").unwrap();
        let ab = ManagedPeerEdge::new(b.clone(), a.clone()).unwrap();
        let bc = ManagedPeerEdge::new(b.clone(), c.clone()).unwrap();
        let peers = Peers(vec![ab.clone(), bc.clone()]);
        assert!(peers.for_targets(&[a.clone(), c.clone()]).is_empty());
        assert_eq!(
            peers.for_targets(&[c.clone(), b.clone()]),
            std::slice::from_ref(&bc)
        );
        assert_eq!(peers.for_targets(&[a, b, c]), [ab, bc]);
    }
}
