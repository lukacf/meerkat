//! Compose a reviewed portable team with a fresh Meta runtime builder.
//! Assembly uses the destination's registry without starting a member.

use super::PortableTeam;
use crate::{
    embedded::{Id, PlanError, ReadResolver},
    meta::{ReadPlanHook, ReadPlanHookError},
};
use async_trait::async_trait;
use meerkat_core::{tool_grant::REQUEST_TOOL_GRANT_TOOL, types::ToolName};
use meerkat_mobkit::{
    UnifiedRuntime, UnifiedRuntimeBuilder,
    identity_first::{
        AgentIdentity, ManagedPeerEdge, MutableRosterProvider, TopologyContext, TopologyError,
        TopologyProvider,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Destination-owned adapters. Core gates each optional read with a scoped
/// tool grant, including when Meta rebuilds the member after a restart.
pub struct HostReads {
    resolver: Arc<dyn ReadResolver + Send + Sync>,
}

impl HostReads {
    pub fn new(resolver: Arc<dyn ReadResolver + Send + Sync>) -> Self {
        Self { resolver }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("this team declares service reads and requires a destination resolver")]
    MissingReads,
    #[error("each optional read requires a distinct destination tool name on its member profile")]
    UnresolvedGate,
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

/// An optional scope and the exact destination tool Core gates for it.
/// This is operator review information. It carries no grant or provider data.
pub struct ReviewedRead {
    pub identity: Id,
    pub operation: Id,
    pub resource: Id,
    pub purpose: Id,
    pub name: ToolName,
}

/// A Meta builder and the operator view derived from the same read plan.
pub struct PreparedMetaTeam {
    pub builder: UnifiedRuntimeBuilder,
    pub entrypoint: AgentIdentity,
    pub optional_reads: Vec<ReviewedRead>,
}

impl PortableTeam {
    /// Consume the unchanged result of [`PortableTeam::parse`] or
    /// [`super::selection::TeamSelector::recover`] and return a fresh builder
    /// and the initial message recipient. Peer links are bidirectional.
    ///
    /// Pass `None` for a team without reads. Any declared read requires
    /// [`HostReads`]. Optional names come from the destination registry here.
    /// Adapter resolution waits for the real member session, so check the
    /// full plan against destination policy before startup.
    ///
    /// Configure persistence, continuity, models and modules on the returned
    /// builder. Its definition, roster, topology and session hook belong to
    /// this composition. Replacing them can remove required checks. For a
    /// custom session hook chain, compose [`ReadPlanHook`] directly instead.
    pub fn into_meta_builder(
        self,
        reads: Option<HostReads>,
    ) -> Result<(UnifiedRuntimeBuilder, AgentIdentity), HostError> {
        let team = self.prepare_meta(reads)?;
        Ok((team.builder, team.entrypoint))
    }

    /// Assemble as in [Self::into_meta_builder] and retain the mapping for
    /// operator review. Each session checks the exact same names at registration.
    pub fn prepare_meta(mut self, reads: Option<HostReads>) -> Result<PreparedMetaTeam, HostError> {
        let mut optional_reads = Vec::new();
        let has_reads = self.plan.members().next().is_some();
        let mut builder = UnifiedRuntime::builder();
        if has_reads {
            let reads = reads.ok_or(HostError::MissingReads)?;
            // Meta issues identity grants against the profile. Project the
            // destination's names there once, before Core builds its gate.
            // Portable v1 has one distinct inline profile per member.
            let mut members: BTreeMap<_, _> = self
                .roster
                .iter_mut()
                .map(|s| {
                    (
                        s.identity.as_str(),
                        (&s.profile, &mut s.additional_instructions),
                    )
                })
                .collect();
            self.plan = self
                .plan
                .with_reviewed_names(reads.resolver.as_ref())
                .map_err(|error| match error {
                    PlanError::Unresolved => HostError::UnresolvedGate,
                    other => ReadPlanHookError::from(other).into(),
                })?;
            for (row, name) in self.plan.reviewed_tools() {
                let (id, instructions) = members
                    .get_mut(row.member.as_str())
                    .ok_or(HostError::UnresolvedGate)?;
                let profile = self
                    .definition
                    .profiles
                    .get_mut(*id)
                    .and_then(|binding| binding.as_inline_mut())
                    .ok_or(HostError::UnresolvedGate)?;
                // A grant request writes a decision. The portable read-only
                // profile can only ask its operator in an ordinary reply.
                // Show logical scopes from this member's reviewed declaration,
                // never the destination's private adapter inventory.
                if profile.tools.grant_gated.tools.is_empty() {
                    profile.tools.deny.push(REQUEST_TOOL_GRANT_TOOL.into());
                    instructions.push(
                        "These optional reads require operator review. Use a read only when its tool is available. \
                         If you need a missing read, ask the operator in your reply. Include the operation, \
                         resource and purpose. No request is filed automatically. A reply cannot grant access."
                            .into(),
                    );
                }
                instructions.push(format!(
                    "Optional read of {} on {} for {}.",
                    row.access.operation, row.access.resource, row.purpose
                ));
                if !profile.tools.grant_gated.tools.insert(name.clone()) {
                    return Err(HostError::UnresolvedGate);
                }
                optional_reads.push(ReviewedRead {
                    identity: row.member.clone(),
                    operation: row.access.operation.clone(),
                    resource: row.access.resource.clone(),
                    purpose: row.purpose.clone(),
                    name: name.clone(),
                });
            }
            let hook = ReadPlanHook::new(
                self.definition.id.clone(),
                &self.roster,
                self.plan,
                reads.resolver,
            )?;
            builder = builder.session_hook(Arc::new(hook));
        }
        let builder = builder
            .definition(self.definition)
            .roster_provider(Arc::new(MutableRosterProvider::new(self.roster)))
            .topology_provider(Arc::new(Peers(self.edges)));
        Ok(PreparedMetaTeam {
            builder,
            entrypoint: self.entrypoint,
            optional_reads,
        })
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

        // Without a name for the optional read, the destination cannot
        // declare an identity grant target. Refuse before starting Meta.
        let unbound = HostReads::new(Arc::new(crate::embedded::SnapshotCatalog::default()));
        assert!(matches!(
            PortableTeam::parse("launch-brief", bytes)
                .unwrap()
                .into_meta_builder(Some(unbound)),
            Err(HostError::UnresolvedGate)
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
