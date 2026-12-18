//! Compose a reviewed portable team with a fresh Meta runtime builder.
//! Assembly uses the destination's registry without starting a member.

use super::{
    PortableTeam,
    http::{HttpAdmission, HttpPolicy, HttpRead, MemberHttp},
};
use crate::{
    embedded::{Id, McpRead, PlanError, ReadResolver, UnconfiguredRead},
    fixed_http_read::{FixedHttpRead, PublicReadArguments},
    hosted_read::HostedSuggestions,
    meta::{ReadPlanHook, ReadPlanHookError},
};
use async_trait::async_trait;
use meerkat_core::{
    tool_grant::{REQUEST_TOOL_GRANT_TOOL, ToolGrantTarget},
    types::ToolName,
};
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
    http: Vec<HttpRead>,
    allow_unconfigured: bool,
    discovery: BTreeSet<Id>,
    resolver: Arc<dyn ReadResolver + Send + Sync>,
}

impl HostReads {
    pub fn new(resolver: Arc<dyn ReadResolver + Send + Sync>) -> Self {
        Self {
            resolver,
            http: vec![],
            allow_unconfigured: false,
            discovery: BTreeSet::new(),
        }
    }

    /// Let members ask about declared optional reads even when the host
    /// cannot yet supply them. A missing read creates no tool or grant
    /// target. Inspect [PreparedMetaTeam::unconfigured_reads] for setup.
    pub fn allow_unconfigured_optional(mut self) -> Self {
        self.allow_unconfigured = true;
        self
    }

    /// Offer this member the public hosted read recipe inventory through
    /// the two ordinary discovery tools. The member must have a declared
    /// optional read. Discovery cannot install software or request a grant.
    pub fn with_hosted_discovery(mut self, member: Id) -> Self {
        self.discovery.insert(member);
        self
    }

    /// Select a dedicated, already scoped HTTP operation for one optional
    /// read. Supply the same Core resolver the operator uses for this realm.
    /// Give every route a distinct server name. For multiple routes on one
    /// member, clone the same resolver Arc. Keep these mappings fixed for
    /// the lifetime of the member's decisions.
    pub fn with_http_read(
        mut self,
        project: Id,
        member: Id,
        read: Arc<FixedHttpRead>,
        auth: Arc<dyn meerkat_mcp::McpAuthResolver>,
    ) -> Self {
        self.http.push(HttpRead {
            admission: HttpAdmission::OperatorGrant,
            project,
            member,
            read,
            auth,
        });
        self
    }

    /// Bind one required read that the destination operator explicitly
    /// authorizes at startup. Only use an already scoped, reviewed account
    /// and route. Use [Self::with_http_read] for requests needing a grant.
    pub fn with_startup_http_read(
        mut self,
        project: Id,
        member: Id,
        read: Arc<FixedHttpRead>,
        auth: Arc<dyn meerkat_mcp::McpAuthResolver>,
    ) -> Self {
        self.http.push(HttpRead {
            admission: HttpAdmission::Startup,
            project,
            member,
            read,
            auth,
        });
        self
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("this team declares service reads and requires a destination resolver")]
    MissingReads,
    #[error("each optional read requires a distinct destination tool name on its member profile")]
    UnresolvedGate,
    #[error("expected one distinct destination MCP server for an exact member scope and admission")]
    InvalidHttpRead,
    #[error("hosted discovery needs a member with an optional read")]
    InvalidDiscoveryMember,
    #[error(transparent)]
    Hosted(#[from] crate::hosted_read::HostedReadError),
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
    /// Native server grant, narrowed to the published name. Local reads
    /// have no server and use a single-tool grant.
    pub mcp_server: Option<Id>,
    /// Public selectors for display and review. The grant target omits them.
    pub public_arguments: PublicReadArguments,
}

/// A scoped request for help preparing a missing read. This text is a
/// hint only. It carries no provider, account, tool name or authority.
pub fn find_line(row: &UnconfiguredRead) -> String {
    format!(
        "Please find {} on {} for {} ({}).",
        row.operation, row.resource, row.purpose, row.identity
    )
}

impl ReviewedRead {
    /// An optional last line in a member's reply. A host may highlight the
    /// matching row for the replying member. This discloses only the declared
    /// scope and carries no request, destination details or permission.
    pub fn review_line(&self) -> String {
        format!(
            "Please review {} on {} for {} ({}).",
            self.operation, self.resource, self.purpose, self.identity
        )
    }

    pub fn target(&self) -> ToolGrantTarget {
        match &self.mcp_server {
            Some(server) => McpRead::target_for(server, self.name.as_str()),
            None => ToolGrantTarget::Tool {
                name: self.name.clone(),
            },
        }
    }
}

/// A Meta builder and the operator view derived from the same reviewed team.
pub struct PreparedMetaTeam {
    /// The proposed profile gates for native definition review. The
    /// runtime's event log remains authoritative on resume.
    pub definition: meerkat_mob::MobDefinition,
    pub builder: UnifiedRuntimeBuilder,
    pub entrypoint: AgentIdentity,
    /// Optional proposals for an operator. No session receives a write tool.
    pub publication_requests: Vec<super::publication::PublicationRequest>,
    pub optional_reads: Vec<ReviewedRead>,
    pub unconfigured_reads: Vec<UnconfiguredRead>,
    /// Read-only choices for the operator, scoped to unconfigured reads.
    pub hosted_suggestions: HostedSuggestions,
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
    /// builder. This composition owns its definition, roster, topology,
    /// session hook and, for HTTP reads, MCP call context provider.
    /// Replacing them can remove required checks. For a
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
    pub fn prepare_meta(self, reads: Option<HostReads>) -> Result<PreparedMetaTeam, HostError> {
        self.prepare_on(UnifiedRuntime::builder(), reads)
    }

    // Local startup claims the generation on this same builder before
    // opening persistent accounts. Never accept an arbitrary host builder.
    pub(super) fn prepare_on(
        mut self,
        mut builder: UnifiedRuntimeBuilder,
        reads: Option<HostReads>,
    ) -> Result<PreparedMetaTeam, HostError> {
        for request in &self.publications {
            let publisher = self
                .roster
                .iter_mut()
                .find(|row| row.identity.as_str() == request.member.as_str())
                .ok_or(HostError::UnresolvedGate)?;
            publisher.additional_instructions.push(format!(
                "You cannot publish directly. To propose a local HTML build for {} ({}), reply to the operator with the complete standalone HTML, starting with <!doctype html> and ending with </html>. No code fences or commentary. On a new final line write exactly the following. This requests review only.\n{}",
                request.resource, request.purpose, request.review_line()
            ));
        }
        let mut optional_reads = Vec::new();
        let mut unconfigured_reads = Vec::new();
        let mut hosted_suggestions = HostedSuggestions::default();
        let has_reads = self.plan.members().next().is_some();
        if has_reads
            || reads
                .as_ref()
                .is_some_and(|r| !r.http.is_empty() || !r.discovery.is_empty())
        {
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
            // Give each member its own logical requests, including the
            // ones that still need setup. Never describe private adapters.
            let mut guided = BTreeSet::new();
            for row in self
                .plan
                .requirements()
                .map_err(ReadPlanHookError::from)?
                .filter(|r| r.operator_reviewed)
            {
                let (_, instructions) = members
                    .get_mut(row.member.as_str())
                    .ok_or(HostError::UnresolvedGate)?;
                if guided.insert(row.member.clone()) {
                    instructions.push(
                        "These optional reads require operator review. Use a read only when its tool is available. \
                         If you need an unavailable read, ask the operator in your reply and explain why. \
                         For a configured read, end with its exact review line. For a read needing setup, \
                         include the operation, resource and purpose. A reply cannot file a request or grant access."
                            .into(),
                    );
                }
            }
            let mut http = BTreeMap::new();
            let mut startup_reads = Vec::new();
            for route in reads.http {
                let request = route.read.request();
                let selected = match route.admission {
                    HttpAdmission::OperatorGrant => {
                        self.plan
                            .take_mcp_read(&route.project, &route.member, &request)
                            .map_err(|_| HostError::InvalidHttpRead)?;
                        &mut optional_reads
                    }
                    HttpAdmission::Startup => {
                        self.plan
                            .take_startup_mcp_read(&route.project, &route.member, &request)
                            .map_err(|_| HostError::InvalidHttpRead)?;
                        &mut startup_reads
                    }
                };
                if !route.read.public_arguments().is_empty() {
                    let (_, instructions) = members
                        .get_mut(route.member.as_str())
                        .ok_or(HostError::UnresolvedGate)?;
                    instructions.push(format!(
                        "For {} on {} for {}, when its tool is available, use exactly these public arguments {}.",
                        request.access.operation, request.access.resource, request.purpose,
                        serde_json::json!(route.read.public_arguments())
                    ));
                }
                selected.push(ReviewedRead {
                    identity: route.member.clone(),
                    operation: request.access.operation,
                    resource: request.access.resource,
                    purpose: request.purpose,
                    name: request.tool.into(),
                    mcp_server: Some(request.server),
                    public_arguments: route.read.public_arguments().clone(),
                });
                http.entry(route.member.to_string())
                    .or_insert_with(|| MemberHttp::new(route.auth.clone()))
                    .add(route)?;
            }
            (self.plan, unconfigured_reads) = if reads.allow_unconfigured {
                self.plan.with_available_names(reads.resolver.as_ref())
            } else {
                self.plan
                    .with_reviewed_names(reads.resolver.as_ref())
                    .map(|plan| (plan, vec![]))
            }
            .map_err(|error| match error {
                PlanError::Unresolved => HostError::UnresolvedGate,
                other => ReadPlanHookError::from(other).into(),
            })?;
            for row in &unconfigured_reads {
                let (_, instructions) = members
                    .get_mut(row.identity.as_str())
                    .ok_or(HostError::UnresolvedGate)?;
                instructions.push(format!(
                    "Optional read of {} on {} for {}. This needs destination setup. If needed, explain why. To help the operator discover a connector for a public service, finish with the following two plain lines. Replace <service> with only the public product name and kind of read (up to 256 bytes). This searches for a connector, not for the requested content. Omit the user's search terms, selectors, project names, account details and private data. If the service is private or unknown, omit the Public search line. Do not add formatting or text after the final line.\nPublic search <service> MCP connector\n{}",
                    row.operation, row.resource, row.purpose, find_line(row)
                ));
            }
            let mut discovery = BTreeMap::new();
            if !reads.discovery.is_empty() {
                hosted_suggestions = HostedSuggestions::new(
                    self.definition.id.as_str(),
                    &unconfigured_reads,
                    &reads.discovery,
                )?;
                for member in reads.discovery {
                    if !guided.contains(&member) {
                        return Err(HostError::InvalidDiscoveryMember);
                    }
                    let (_, instructions) = members
                        .get_mut(member.as_str())
                        .ok_or(HostError::InvalidDiscoveryMember)?;
                    let tools = hosted_suggestions
                        .for_member(&member)
                        .ok_or(HostError::InvalidDiscoveryMember)?;
                    if hosted_suggestions.has_options(&member) {
                        instructions.push(
                            "For reads that need setup, you can look up public candidates with list_integration_recipes and read_integration_recipe. If a service fits, copy the matching read- reference from review_options into your reply with the exact scope and reason. The operator must verify support and configure the read.".into(),
                        );
                    }
                    discovery.insert(member.to_string(), tools);
                }
            }
            optional_reads.extend(self.plan.reviewed_tools().map(|(row, name)| ReviewedRead {
                identity: row.member.clone(),
                operation: row.access.operation.clone(),
                resource: row.access.resource.clone(),
                purpose: row.purpose.clone(),
                name: name.clone(),
                mcp_server: None,
                public_arguments: PublicReadArguments::default(),
            }));
            optional_reads.sort_by(|a, b| {
                (&a.identity, &a.operation, &a.resource).cmp(&(
                    &b.identity,
                    &b.operation,
                    &b.resource,
                ))
            });
            let mut names = BTreeSet::new();
            for row in optional_reads.iter().chain(&startup_reads) {
                if !names.insert((&row.identity, &row.name)) {
                    return Err(HostError::UnresolvedGate);
                }
                let (id, instructions) = members
                    .get_mut(row.identity.as_str())
                    .ok_or(HostError::UnresolvedGate)?;
                let profile = self
                    .definition
                    .profiles
                    .get_mut(*id)
                    .and_then(|binding| binding.as_inline_mut())
                    .ok_or(HostError::UnresolvedGate)?;
                let server_gate = if let Some(server) = &row.mcp_server {
                    let route = http
                        .get(row.identity.as_str())
                        .and_then(|member| member.reads.get(server.as_str()))
                        .ok_or(HostError::InvalidHttpRead)?;
                    profile.tools.mcp_servers.push(route.read.server().clone());
                    profile.tools.discovery.inline.push(row.name.to_string());
                    if route.admission == HttpAdmission::Startup {
                        instructions.push(format!(
                            "For {} on {} for {}, use {}. If the service is unavailable, report the missing prerequisite.",
                            row.operation, row.resource, row.purpose, row.name
                        ));
                        continue;
                    }
                    Some(route.read.gate())
                } else {
                    None
                };
                if profile.tools.grant_gated.is_empty() {
                    profile.tools.deny.push(REQUEST_TOOL_GRANT_TOOL.into());
                }
                if let Some(gate) = server_gate {
                    profile.tools.grant_gated.extend(&gate);
                } else if !profile.tools.grant_gated.tools.insert(row.name.clone()) {
                    return Err(HostError::UnresolvedGate);
                }
                instructions.push(format!(
                    "Configured optional read. Review line\n{}",
                    row.review_line()
                ));
            }
            if !http.is_empty() {
                builder =
                    builder.mcp_call_context_provider(Arc::new(HttpPolicy::from_members(&http)?));
            }
            let hook = ReadPlanHook::with_destinations(
                self.definition.id.clone(),
                &self.roster,
                self.plan,
                reads.resolver,
                http,
                discovery,
            )?;
            builder = builder.session_hook(Arc::new(hook));
        }
        let builder = builder
            .definition(self.definition.clone())
            .roster_provider(Arc::new(MutableRosterProvider::new(self.roster)))
            .topology_provider(Arc::new(Peers(self.edges)));
        Ok(PreparedMetaTeam {
            definition: self.definition,
            builder,
            entrypoint: self.entrypoint,
            publication_requests: self.publications,
            optional_reads,
            unconfigured_reads,
            hosted_suggestions,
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
