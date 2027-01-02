//! The edges a mob definition declares, wired for seated members.
//!
//! A seat (`MobActor::commit_dormant_seats`) and a rotation's next
//! incarnation (`MobActor::commit_member_rotation`) wire their member to the
//! members the definition declares (`MobActor::declared_wiring_targets`:
//! under `auto_wire_orchestrator`, a member to the orchestrator's members, as
//! a spawn of it is, and an orchestrator member to every member that
//! auto-wires to it, which a spawn of it is not; and the members of every
//! profile a `role_wiring` rule pairs with its own). An identity that was
//! seated already, or that a spawn embodied, is wired by nothing here: it
//! holds the edges it holds. A member exempt from the definition's wiring
//! rules (MobMachine's `member_definition_wiring_exempt`, recorded by its
//! seat or rotation input in that input's own transition) is neither wired
//! when it is seated nor a target of another member's seat or rotation.
//!
//! A seat also realizes its member's owned edges (0.9.11, MobMachine's
//! `identity_edge_owners`) whose other end is seated, each one MobMachine
//! holds in force (`AdmitOwnedEdgeRealization`: both its ends are identity
//! entries): an edge an identity's change declared, which an archive or an
//! unlisting left unrealized, or whose other end was unseated when it was
//! declared. These are no definition wiring: they are realized for an exempt
//! member too, and whatever the definition declares.
//!
//! The edges are staged on the seat step's own prepared authority, after its
//! seats, so the members seated in one chunk see each other: their lifecycle
//! notice verdicts, their `WireMembers` inputs and, for an edge with a live
//! end, its `AuthorizeMemberTrustWiring`, with their `MembersWired` rows in
//! the step's one `append_batch` beside its seats' rows, before its one
//! base-checked commit. A seat is therefore never durable without its
//! declared edges, and a store failure fails the seats and their edges
//! together. The step stays linear in the chunk's edges: the new edges come
//! from one pass over MobMachine's active members. The caller discards the
//! entire prepared authority on any staging error. A refused wire or one
//! that answers with neither a new edge nor a repair fails the whole step
//! with a typed error. Each seat commits with all its declared edges, and
//! each new edge commits with its row.
//!
//! Every such edge joins a member that is not materialized (the seated
//! member, whose wake can only start after this step), so MobMachine
//! suppresses its lifecycle notices, and trust is installed only once the
//! step committed. A live end trusts the other member's durable endpoint. A
//! member that is not materialized gets its own trust from its wake's
//! topology step, from the machine's edges. A member seated with its endpoint
//! owed (`EndpointPending`, on network comms) is joined by the machine edge and
//! its row alone, with no trust on either end: its boot wake registers the
//! endpoint and its topology step realizes the trust of both ends, as for the
//! edges a restart replays. The trust of an edge with a placed or peer-only
//! member, or with a member this process cannot resolve, is realized by the
//! repair path of the edge MobMachine now holds (`MobActor::handle_wire`):
//! the live end's trust, the placed member's route installs, the peer-only
//! member's bridge. A realization that fails leaves the edge owed a repair,
//! which the owner retries.

use super::member_wake::MemberWiringEdge;
use super::*;

/// The context the machine inputs and the logs of the seat wiring name.
const SEAT_WIRING: &str = "seat_declared_wiring";

/// How one member joins the declared edges of a seat.
enum DeclaredEdgeEnd {
    /// Materialized in this process: it trusts its counterpart now.
    Live(Arc<dyn CoreCommsRuntime>),
    /// Not materialized, with its durable endpoint: a live counterpart
    /// trusts that endpoint.
    Dormant(TrustedPeerDescriptor),
    /// Not materialized, its endpoint owed (`EndpointPending`): the machine
    /// edge alone, whose trust its boot wake realizes.
    EndpointPending,
    /// Placed, peer-only, or not resolvable here: the edge's repair path
    /// realizes its trust once the step committed.
    Other,
}

/// The trust a live end of a declared edge installs toward its counterpart
/// that is not materialized.
struct LiveEndTrust {
    comms: Arc<dyn CoreCommsRuntime>,
    counterpart: AgentIdentity,
    counterpart_spec: TrustedPeerDescriptor,
}

/// How a staged declared edge is realized once its step committed.
enum DeclaredEdgeRealization {
    /// The machine edge and its row alone: no end installs trust now.
    MachineEdge,
    /// A live end trusts its counterpart's durable endpoint.
    LiveEnd(LiveEndTrust),
    /// The repair path of the edge MobMachine holds realizes its trust.
    Repair,
}

/// One declared edge of a seat's batch.
struct BatchedDeclaredEdge {
    edge: mob_dsl::WiringEdge,
    /// The seated member, as a spawn of it is the local end of its edges.
    local: AgentIdentity,
    peer: AgentIdentity,
    realization: DeclaredEdgeRealization,
}

/// A declared edge applied on the prepared authority, waiting for the
/// commit: its `WireMembers` transition, and its trust authorization when it
/// has a live end.
struct AppliedDeclaredEdge {
    batched: BatchedDeclaredEdge,
    wired: mob_dsl::MobMachineTransition,
    authorized: Option<mob_dsl::MobMachineTransition>,
}

/// A staged edge whose live end trusts its counterpart once the step
/// committed, with the trust authorization the step applied for it.
struct StagedLiveEnd {
    edge: mob_dsl::WiringEdge,
    local: AgentIdentity,
    peer: AgentIdentity,
    trust: LiveEndTrust,
    authorized: Option<mob_dsl::MobMachineTransition>,
}

/// The declared edges of the members one seat step seats, staged on that
/// step's prepared authority: what is realized once the step committed.
pub(super) struct StagedDeclaredEdges {
    /// Whether a staged transition moved MobMachine's lifecycle phase.
    pub(super) phase_changed: bool,
    /// The staged edges with a live end.
    trust: Vec<StagedLiveEnd>,
    /// The staged edges the repair path realizes: (seated member, peer,
    /// edge).
    repair: Vec<(AgentIdentity, AgentIdentity, mob_dsl::WiringEdge)>,
    /// The edges whose lifecycle notices MobMachine does not suppress (two
    /// live ends, which a seat never joins): the single-edge wire path wires
    /// them once the step committed.
    single: Vec<(AgentIdentity, AgentIdentity)>,
}

impl StagedDeclaredEdges {
    fn none() -> Self {
        Self {
            phase_changed: false,
            trust: Vec::new(),
            repair: Vec::new(),
            single: Vec::new(),
        }
    }
}

impl MobActor {
    /// Stage the edges the definition declares for the members a seat step
    /// seats (`seated`, in order, each with the endpoint its seat records,
    /// `None` when it is owed) on the step's prepared `authority`, after its
    /// seats (see the module docs). Their effects go to `effects` and their
    /// `MembersWired` rows to `journal`, which the step commits and appends
    /// with its seats. A declared edge MobMachine refuses, or a wire it
    /// answers with neither a new edge nor a repair, refuses the step typed:
    /// the caller then commits nothing of it.
    pub(super) async fn stage_seated_declared_edges(
        &self,
        authority: &mut mob_dsl::MobMachinePreparedAuthority,
        seated: &[(AgentIdentity, Option<TrustedPeerDescriptor>)],
        effects: &mut Vec<mob_dsl::MobMachineEffect>,
        journal: &mut Vec<NewMobEvent>,
    ) -> Result<StagedDeclaredEdges, MobError> {
        if seated.is_empty() {
            return Ok(StagedDeclaredEdges::none());
        }
        let declares_wiring = Self::definition_declares_wiring(&self.definition);
        if !declares_wiring && authority.state().identity_edge_owners.is_empty() {
            return Ok(StagedDeclaredEdges::none());
        }
        let members = seated
            .iter()
            .map(|(identity, _)| identity.clone())
            .collect::<Vec<_>>();
        let owned_candidates =
            crate::runtime::owned_edges::owned_edge_candidates(authority.state(), &members);
        if !declares_wiring && owned_candidates.is_empty() {
            return Ok(StagedDeclaredEdges::none());
        }
        if authority.state().lifecycle_phase != mob_dsl::MobPhase::Running {
            tracing::warn!(
                mob_id = %self.definition.id,
                "the declared edges of newly seated members are not wired: the mob is not running"
            );
            return Ok(StagedDeclaredEdges::none());
        }
        let mut pairs = if declares_wiring {
            self.seated_declared_pairs(authority.state(), &members)
        } else {
            Vec::new()
        };
        // The owned edges in force of the seated members whose other end is
        // seated too (MobMachine's verdict on each, on the step's prepared
        // authority): the seat realizes them, whatever the definition
        // declares and whether or not a member is exempt from its wiring
        // rules. An owned edge one of whose ends is no identity entry stays
        // unrealized: a worker under that end's name is no end of it.
        let owned = super::owned_edges::owned_pairs_in_force(authority, owned_candidates, effects)?;
        if !owned.is_empty() {
            let declared: BTreeSet<mob_dsl::WiringEdge> = pairs
                .iter()
                .map(|(local, peer)| {
                    mob_dsl::WiringEdge::new(
                        mob_dsl::AgentIdentity::from_domain(local),
                        mob_dsl::AgentIdentity::from_domain(peer),
                    )
                })
                .collect();
            for (local, peer) in owned {
                let edge = mob_dsl::WiringEdge::new(
                    mob_dsl::AgentIdentity::from_domain(&local),
                    mob_dsl::AgentIdentity::from_domain(&peer),
                );
                if !declared.contains(&edge) {
                    pairs.push((local, peer));
                }
            }
        }
        if pairs.is_empty() {
            return Ok(StagedDeclaredEdges::none());
        }
        // A member this step seats joins from the endpoint its seat records:
        // it is not committed yet, so neither the roster nor the committed
        // machine state holds it (a rotation's identity holds its retiring
        // incarnation there). Every other member's end is resolved once for
        // all its edges.
        let mut ends: BTreeMap<AgentIdentity, DeclaredEdgeEnd> = seated
            .iter()
            .map(|(identity, endpoint)| {
                let end = match endpoint {
                    Some(spec) => DeclaredEdgeEnd::Dormant(spec.clone()),
                    None => DeclaredEdgeEnd::EndpointPending,
                };
                (identity.clone(), end)
            })
            .collect();
        for (local, peer) in &pairs {
            for identity in [local, peer] {
                if !ends.contains_key(identity) {
                    let end = self.declared_edge_end(identity).await;
                    ends.insert(identity.clone(), end);
                }
            }
        }
        let mut batched = Vec::with_capacity(pairs.len());
        let mut single = Vec::new();
        for (local, peer) in pairs {
            match Self::declared_edge_realization(&local, &peer, &ends) {
                Some(realization) => batched.push(BatchedDeclaredEdge {
                    edge: mob_dsl::WiringEdge::new(
                        mob_dsl::AgentIdentity::from_domain(&local),
                        mob_dsl::AgentIdentity::from_domain(&peer),
                    ),
                    local,
                    peer,
                    realization,
                }),
                None => single.push((local, peer)),
            }
        }
        let mut staged = self.stage_batched_declared_edges(authority, batched, effects, journal)?;
        staged.single.extend(single);
        Ok(staged)
    }

    /// Realize the declared edges a seat step staged, once the step
    /// committed: each live end trusts its counterpart's durable endpoint,
    /// under the authority the step minted for the topology it committed
    /// (every authority is derived before any trust is installed), and each
    /// edge with a placed, peer-only or unresolved end takes the repair path
    /// of the edge MobMachine holds. A realization that fails leaves the edge
    /// owed a repair: the step is committed already.
    pub(super) async fn realize_staged_declared_edges(&mut self, staged: StagedDeclaredEdges) {
        let StagedDeclaredEdges {
            trust,
            repair,
            single,
            ..
        } = staged;
        let mut installs = Vec::new();
        for StagedLiveEnd {
            edge,
            local,
            peer,
            trust,
            authorized,
        } in trust
        {
            let authority = match &authorized {
                Some(authorized) => self.declared_edge_trust_authority(authorized, &edge, &trust),
                None => Err(MobError::WiringError(
                    "MobMachine authorized no trust for the edge".to_string(),
                )),
            };
            match authority {
                Ok(authority) => installs.push((edge, trust, authority)),
                Err(error) => {
                    tracing::warn!(
                        mob_id = %self.definition.id,
                        member = %local,
                        peer = %peer,
                        %error,
                        "the live end of a declared edge has no trust authority; its repair is owed"
                    );
                    self.resolve_member_edge_realization(&MemberWiringEdge::Member(edge), false);
                }
            }
        }
        for (edge, trust, authority) in installs {
            if let Err(error) = self
                .apply_trusted_peer_add_report(
                    trust.comms.as_ref(),
                    trust.counterpart_spec,
                    authority,
                )
                .await
            {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    counterpart = %trust.counterpart,
                    %error,
                    "the live end of a declared edge could not trust its counterpart; its repair is owed"
                );
                self.resolve_member_edge_realization(&MemberWiringEdge::Member(edge), false);
            }
        }
        // The edge is MobMachine's already: the wire is its repair path.
        for (local, peer, edge) in repair {
            if let Err(error) = Box::pin(self.handle_wire(
                local.clone(),
                super::super::handle::PeerTarget::Local(peer.clone()),
            ))
            .await
            {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    member = %local,
                    peer = %peer,
                    %error,
                    "a declared edge of a newly seated member could not be realized; its repair is owed"
                );
                self.resolve_member_edge_realization(&MemberWiringEdge::Member(edge), false);
            }
        }
        for (local, peer) in single {
            if let Err(error) = Box::pin(self.handle_wire(
                local.clone(),
                super::super::handle::PeerTarget::Local(peer.clone()),
            ))
            .await
            {
                let edge = mob_dsl::WiringEdge::new(
                    mob_dsl::AgentIdentity::from_domain(&local),
                    mob_dsl::AgentIdentity::from_domain(&peer),
                );
                let held = self.dsl_authority.state().wiring_edges.contains(&edge);
                tracing::warn!(
                    mob_id = %self.definition.id,
                    member = %local,
                    peer = %peer,
                    held,
                    %error,
                    "a declared edge of a newly seated member could not be wired"
                );
                if held {
                    self.resolve_member_edge_realization(&MemberWiringEdge::Member(edge), false);
                }
            }
        }
    }

    /// The new edges the definition declares for `seated`, each as (seated
    /// member, target) and each unordered pair once, from one pass over the
    /// members of `state` (the seat step's prepared state, which holds its
    /// seats): a seated member's targets are the declared rule's, both ways
    /// for an orchestrator member (`declared_wiring_targets` over the active
    /// members of each profile the rule reads). An edge `state` holds already
    /// is left out, as is a seated member that is not active (a Broken one,
    /// say). A member exempt from the definition's wiring rules
    /// (`member_definition_wiring_exempt`, which each exempt seat's own input
    /// records, before this read) has no targets and is no target.
    fn seated_declared_pairs(
        &self,
        state: &mob_dsl::MobMachineState,
        seated: &[AgentIdentity],
    ) -> Vec<(AgentIdentity, AgentIdentity)> {
        let wiring = &self.definition.wiring;
        let orchestrator_profile = self
            .definition
            .orchestrator
            .as_ref()
            .filter(|_| wiring.auto_wire_orchestrator)
            .map(|orchestrator| orchestrator.profile.as_str());
        let exempt = &state.member_definition_wiring_exempt;
        let is_active = |identity: &mob_dsl::AgentIdentity| {
            MobMemberLifecycleProjection::is_active_machine_lifecycle(
                &state.member_lifecycle_for_identity(identity),
            )
        };
        // Keep the chunk's order. Only profiles opposite a seated member
        // in a rule can be targets of that rule. A large worker cohort
        // wired to a lead needs only the lead's members in the index.
        let mut sources = Vec::with_capacity(seated.len());
        let mut source_profiles = BTreeSet::new();
        for member in seated {
            let dsl_member = mob_dsl::AgentIdentity::from_domain(member);
            if !is_active(&dsl_member) || exempt.contains(&dsl_member) {
                continue;
            }
            let Some(profile) = state.member_profile_names.get(&dsl_member) else {
                continue;
            };
            source_profiles.insert(profile.as_str());
            sources.push((member, dsl_member, profile));
        }
        if sources.is_empty() {
            return Vec::new();
        }
        // An orchestrator member auto-wires to every other profile.
        let seats_an_orchestrator =
            orchestrator_profile.is_some_and(|profile| source_profiles.contains(profile));
        let mut wired_profiles = BTreeSet::new();
        if let Some(orchestrator) = orchestrator_profile {
            wired_profiles.insert(orchestrator);
        }
        for rule in &wiring.role_wiring {
            if source_profiles.contains(rule.a.as_str()) {
                wired_profiles.insert(rule.b.as_str());
            }
            if source_profiles.contains(rule.b.as_str()) {
                wired_profiles.insert(rule.a.as_str());
            }
        }
        if wired_profiles.is_empty() {
            return Vec::new();
        }
        // The members the rules may wire to: active, and not exempt.
        let mut active: BTreeMap<&str, Vec<AgentIdentity>> = BTreeMap::new();
        for (identity, profile) in &state.member_profile_names {
            if (seats_an_orchestrator || wired_profiles.contains(profile.as_str()))
                && !exempt.contains(identity)
                && is_active(identity)
            {
                active
                    .entry(profile.as_str())
                    .or_default()
                    .push(AgentIdentity::from(identity.0.as_str()));
            }
        }
        let mut pairs = Vec::new();
        // Distinct sources and unique targets can repeat an edge only
        // in reverse, when a target profile also contributes a source.
        let can_reverse = sources.len() > 1
            && (seats_an_orchestrator || !source_profiles.is_disjoint(&wired_profiles));
        let mut paired = BTreeSet::new();
        let mut seen_sources = HashSet::with_capacity(sources.len());
        // Resolve one ordered list for consecutive members of a profile.
        // A same-profile rule can include the source, so skip it separately
        // for each member. Keep the input order, including across profiles.
        for group in sources.chunk_by(|a, b| a.2 == b.2) {
            let targets = Self::declared_wiring_targets(
                &self.definition,
                &ProfileName::from(group[0].2.as_str()),
                OrchestratorAutoWire::BothWays,
                |target_profile| {
                    active
                        .get(target_profile.as_str())
                        .cloned()
                        .unwrap_or_default()
                },
            );
            // For a fixed target, the normalized edge increases with the
            // source identity. An empty interval rules out every old edge
            // to that target in this ordered run of new members.
            // A range needs two keys, so use individual probes for one or two sources.
            let all_new = if can_reverse {
                false
            } else if state.wiring_edges.is_empty() {
                true
            } else if group.len() > 2 && group.is_sorted_by(|a, b| a.1 <= b.1) {
                let first = &group[0].1;
                let last = &group[group.len() - 1].1;
                targets.iter().all(|target| {
                    let target = mob_dsl::AgentIdentity::from_domain(target);
                    let lo = mob_dsl::WiringEdge::new(first.clone(), target.clone());
                    let hi = mob_dsl::WiringEdge::new(last.clone(), target);
                    state.wiring_edges.range(lo..=hi).next().is_none()
                })
            } else {
                false
            };
            for &(member, ref dsl_member, _) in group {
                if !seen_sources.insert(member) {
                    continue;
                }
                for target in targets.iter().filter(|target| *target != member) {
                    if !all_new {
                        let edge = mob_dsl::WiringEdge::new(
                            dsl_member.clone(),
                            mob_dsl::AgentIdentity::from_domain(target),
                        );
                        if state.wiring_edges.contains(&edge)
                            || (can_reverse && !paired.insert(edge))
                        {
                            continue;
                        }
                    }
                    pairs.push((member.clone(), target.clone()));
                }
            }
        }
        pairs
    }

    /// How `identity`, a member committed before the seat step, joins the
    /// step's declared edges. MobMachine's facts decide first: a placed
    /// member's edge takes its repair path, and a Dormant one joins from its
    /// durable endpoint, or with its endpoint owed. Any other member is
    /// resolved as every wire resolves it.
    async fn declared_edge_end(&self, identity: &AgentIdentity) -> DeclaredEdgeEnd {
        let (placed, dormant, unmaterialized, endpoint_recorded) = {
            let state = self.dsl_authority.state();
            (
                super::super::member_runtime_is_host_owned(state, identity),
                super::super::boot_plan::domain_member_is_dormant(state, identity),
                super::super::boot_plan::domain_member_is_unmaterialized(state, identity),
                state
                    .member_peer_endpoints
                    .contains_key(&mob_dsl::AgentIdentity::from_domain(identity)),
            )
        };
        if placed {
            return DeclaredEdgeEnd::Other;
        }
        let entry = {
            let roster = self.roster.read().await;
            let Some(entry) = roster.get(identity) else {
                return DeclaredEdgeEnd::Other;
            };
            if !matches!(entry.member_ref, MemberRef::Session { .. }) {
                return DeclaredEdgeEnd::Other;
            }
            if dormant && !endpoint_recorded {
                return DeclaredEdgeEnd::EndpointPending;
            }
            // A dormant peer can have every earlier seat in wired_to. Check
            // the borrowed entry and read only the machine descriptor instead
            // of copying that growing set into a temporary WiringEndpoint.
            if dormant
                && entry.agent_identity == *identity
                && super::super::boot_plan::domain_member_endpoint_source(
                    self.dsl_authority.state(),
                    identity,
                ) == super::super::boot_plan::MemberEndpointSource::Recorded
            {
                if !matches!(
                    self.wiring_endpoint_inputs(entry, SEAT_WIRING),
                    Ok((None, ..))
                ) {
                    return DeclaredEdgeEnd::Other;
                }
                drop(roster);
                return match self.machine_member_peer_spec_for(identity, SEAT_WIRING) {
                    Ok(Some(spec)) => DeclaredEdgeEnd::Dormant(spec),
                    Ok(None) | Err(_) => DeclaredEdgeEnd::Other,
                };
            }
            entry.clone()
        };
        match self.resolve_wiring_endpoint(&entry, SEAT_WIRING).await {
            Ok(WiringEndpoint::Local { comms, .. }) => DeclaredEdgeEnd::Live(comms),
            Ok(WiringEndpoint::LocalDormant { spec, .. }) => DeclaredEdgeEnd::Dormant(spec),
            Err(_) if unmaterialized && !endpoint_recorded => DeclaredEdgeEnd::EndpointPending,
            Ok(WiringEndpoint::PeerOnly { .. } | WiringEndpoint::Placed { .. }) | Err(_) => {
                DeclaredEdgeEnd::Other
            }
        }
    }

    /// The batched form of the declared edge `local` - `peer`, or `None`
    /// when it takes the single-edge path (two live ends).
    fn declared_edge_realization(
        local: &AgentIdentity,
        peer: &AgentIdentity,
        ends: &BTreeMap<AgentIdentity, DeclaredEdgeEnd>,
    ) -> Option<DeclaredEdgeRealization> {
        let realization = match (ends.get(local)?, ends.get(peer)?) {
            (DeclaredEdgeEnd::Live(_), DeclaredEdgeEnd::Live(_)) => return None,
            (DeclaredEdgeEnd::Other, _) | (_, DeclaredEdgeEnd::Other) => {
                DeclaredEdgeRealization::Repair
            }
            (DeclaredEdgeEnd::Live(comms), DeclaredEdgeEnd::Dormant(spec)) => {
                DeclaredEdgeRealization::LiveEnd(LiveEndTrust {
                    comms: Arc::clone(comms),
                    counterpart: peer.clone(),
                    counterpart_spec: spec.clone(),
                })
            }
            (DeclaredEdgeEnd::Dormant(spec), DeclaredEdgeEnd::Live(comms)) => {
                DeclaredEdgeRealization::LiveEnd(LiveEndTrust {
                    comms: Arc::clone(comms),
                    counterpart: local.clone(),
                    counterpart_spec: spec.clone(),
                })
            }
            // No live end, or an end whose endpoint is owed: the machine edge
            // alone.
            (
                DeclaredEdgeEnd::Dormant(_) | DeclaredEdgeEnd::EndpointPending,
                DeclaredEdgeEnd::Dormant(_) | DeclaredEdgeEnd::EndpointPending,
            )
            | (DeclaredEdgeEnd::Live(_), DeclaredEdgeEnd::EndpointPending)
            | (DeclaredEdgeEnd::EndpointPending, DeclaredEdgeEnd::Live(_)) => {
                DeclaredEdgeRealization::MachineEdge
            }
        };
        Some(realization)
    }

    /// Stage the batched declared edges on the seat step's prepared
    /// `authority` (see the module docs): their effects to `effects`, a
    /// `MembersWired` row per new edge to `journal`. Returns what is realized
    /// once the step committed: the live ends' trust, the edges the repair
    /// path realizes, and as its single-edge edges the ones whose lifecycle
    /// notices MobMachine does not suppress, which that path classifies and
    /// realizes.
    fn stage_batched_declared_edges(
        &self,
        authority: &mut mob_dsl::MobMachinePreparedAuthority,
        edges: Vec<BatchedDeclaredEdge>,
        effects: &mut Vec<mob_dsl::MobMachineEffect>,
        journal: &mut Vec<NewMobEvent>,
    ) -> Result<StagedDeclaredEdges, MobError> {
        let mut staged = StagedDeclaredEdges::none();
        if edges.is_empty() {
            return Ok(staged);
        }

        // The lifecycle notices each edge would exchange, MobMachine's pure
        // verdict: an edge that joins a member that is not materialized
        // exchanges none.
        let verdict_inputs = edges.iter().flat_map(|batched| {
            [
                mob_dsl::MobMachineInput::ClassifyPeerNotice {
                    recipient: batched.edge.a.clone(),
                    sender: batched.edge.b.clone(),
                    notice_class: mob_dsl::PeerInputClass::Lifecycle,
                },
                mob_dsl::MobMachineInput::ClassifyPeerNotice {
                    recipient: batched.edge.b.clone(),
                    sender: batched.edge.a.clone(),
                    notice_class: mob_dsl::PeerInputClass::Lifecycle,
                },
            ]
        });
        let verdicts = authority
            .apply_independent(verdict_inputs)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| MobError::MobMachineRejected {
                context: SEAT_WIRING,
                reason: format!(
                    "MobMachine classified no lifecycle notice of the declared edges: {error}"
                ),
            })?;
        let mut kept = Vec::with_capacity(edges.len());
        let mut verdicts = verdicts.into_iter();
        for batched in edges {
            // Inspect both verdicts in place, then move their effects in order.
            let suppressed = verdicts.len() >= 2
                && verdicts.as_slice()[..2].iter().all(|transition| {
                    transition.effects().iter().any(|effect| {
                        matches!(
                            effect,
                            mob_dsl::MobMachineEffect::PeerNoticeClassified {
                                disposition: mob_dsl::PeerNoticeDisposition::Suppressed,
                                ..
                            }
                        )
                    })
                });
            for transition in verdicts.by_ref().take(2) {
                staged.phase_changed |= transition.from_phase != transition.to_phase;
                effects.extend(transition.into_effects());
            }
            if suppressed {
                kept.push(batched);
            } else {
                staged.single.push((batched.local, batched.peer));
            }
        }

        // The edges, then the live ends' trust authorizations, which read the
        // topology the whole batch leaves.
        for AppliedDeclaredEdge {
            batched,
            wired,
            authorized,
        } in self.apply_declared_edges(authority, kept)?
        {
            // A wire MobMachine answers with neither a new edge nor a repair
            // refuses the step: its edge would be committed without its row.
            let added = Self::wire_members_disposition_from_effects(
                wired.effects(),
                &batched.edge,
                SEAT_WIRING,
            )?;
            staged.phase_changed |= wired.from_phase != wired.to_phase;
            effects.extend(wired.into_effects());
            if let Some(authorized) = &authorized {
                staged.phase_changed |= authorized.from_phase != authorized.to_phase;
                effects.extend(authorized.effects().iter().cloned());
            }
            // The pass leaves out the edges MobMachine holds: an edge it held
            // already has its row, and nothing of it is realized here.
            if !added {
                continue;
            }
            // Only live trust and repair need their own edge after staging.
            // Move the normalized identities into the journal for every row.
            match batched.realization {
                DeclaredEdgeRealization::MachineEdge => {}
                DeclaredEdgeRealization::LiveEnd(trust) => staged.trust.push(StagedLiveEnd {
                    edge: batched.edge.clone(),
                    local: batched.local,
                    peer: batched.peer,
                    trust,
                    authorized,
                }),
                DeclaredEdgeRealization::Repair => {
                    staged
                        .repair
                        .push((batched.local, batched.peer, batched.edge.clone()));
                }
            }
            // Journal before commit: MobMachine never holds an edge before its
            // MembersWired row is durable, which the step's one append makes
            // it with the seats' rows.
            journal.push(NewMobEvent {
                mob_id: self.definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MembersWired {
                    a: AgentIdentity::from(batched.edge.a.0),
                    b: AgentIdentity::from(batched.edge.b.0),
                },
            });
        }
        Ok(staged)
    }

    /// Apply every wire before authorizing any live end, so every trust
    /// permission names the final topology epoch. A wire refusal discards
    /// the entire prepared step at the caller. A trust refusal leaves that
    /// edge owed a repair after commit. Neither needs a separate rollback
    /// checkpoint of the seated state.
    fn apply_declared_edges(
        &self,
        authority: &mut mob_dsl::MobMachinePreparedAuthority,
        edges: Vec<BatchedDeclaredEdge>,
    ) -> Result<Vec<AppliedDeclaredEdge>, MobError> {
        let wires = authority.apply_independent(edges.iter().map(|batched| {
            mob_dsl::MobMachineInput::WireMembers {
                edge: batched.edge.clone(),
            }
        }));
        let mut wires = wires.into_iter();
        let mut applied = Vec::with_capacity(edges.len());
        for batched in edges {
            let wire = wires.next().ok_or_else(|| {
                MobError::Internal(format!(
                    "{SEAT_WIRING}: MobMachine applied no transition for the declared edge {} - {}",
                    batched.local, batched.peer
                ))
            })?;
            let wired = wire.map_err(|error| MobError::MobMachineRejected {
                context: SEAT_WIRING,
                reason: format!(
                    "MobMachine refused the declared edge {} - {}: {error}",
                    batched.local, batched.peer
                ),
            })?;
            applied.push(AppliedDeclaredEdge {
                batched,
                wired,
                authorized: None,
            });
        }
        let live_end = |entry: &AppliedDeclaredEdge| {
            matches!(
                entry.batched.realization,
                DeclaredEdgeRealization::LiveEnd(_)
            )
        };
        let inputs = applied.iter().filter(|entry| live_end(entry)).map(|entry| {
            let edge = &entry.batched.edge;
            mob_dsl::MobMachineInput::AuthorizeMemberTrustWiring {
                edge: edge.clone(),
                a_identity: edge.a.clone(),
                b_identity: edge.b.clone(),
            }
        });
        let authorizations = authority.apply_independent(inputs);
        for (entry, authorization) in applied
            .iter_mut()
            .filter(|entry| live_end(entry))
            .zip(authorizations)
        {
            entry.authorized = match authorization {
                Ok(transition) => Some(transition),
                Err(error) => {
                    tracing::warn!(
                        mob_id = %self.definition.id,
                        member = %entry.batched.local,
                        peer = %entry.batched.peer,
                        %error,
                        "MobMachine authorized no trust for a declared edge of a newly seated member"
                    );
                    None
                }
            };
        }
        Ok(applied)
    }

    /// The authority a live end installs its trust toward its counterpart
    /// with, from the trust authorization the seat step applied.
    fn declared_edge_trust_authority(
        &self,
        authorized: &mob_dsl::MobMachineTransition,
        edge: &mob_dsl::WiringEdge,
        trust: &LiveEndTrust,
    ) -> Result<CommsTrustMutationAuthority, MobError> {
        let handoff = self.member_trust_wiring_handoff_from_transition(
            authorized,
            edge,
            SEAT_WIRING,
            MemberTrustOperation::Wiring,
        )?;
        let key = Self::trusted_peer_removal_key(&trust.counterpart_spec);
        handoff.require_peer_id_for(&trust.counterpart, &key)?;
        handoff.add_authority_for(&trust.counterpart, &key, &self.dsl_authority)
    }
}

/// The row kinds of every append a seat chunk or a rotation made, per mob,
/// in order: the structural witness that a seat step journals its seats and
/// their declared edges in one append.
#[cfg(test)]
static SEAT_STEP_APPENDS_FOR_TEST: std::sync::Mutex<BTreeMap<MobId, Vec<Vec<&'static str>>>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Record the row kinds of one seat step's append for `mob_id`.
#[cfg(test)]
pub(super) fn record_seat_step_append_for_test(mob_id: &MobId, journal: &[NewMobEvent]) {
    let kinds = journal
        .iter()
        .map(|event| match &event.kind {
            MobEventKind::MemberSpawned(_) => "MemberSpawned",
            MobEventKind::MemberRetired { .. } => "MemberRetired",
            MobEventKind::MembersWired { .. } => "MembersWired",
            MobEventKind::MemberKickoffUpdated { .. } => "MemberKickoffUpdated",
            _ => "other",
        })
        .collect();
    if let Ok(mut appends) = SEAT_STEP_APPENDS_FOR_TEST.lock() {
        appends.entry(mob_id.clone()).or_default().push(kinds);
    }
}

/// Test read: the row kinds of every append the seat chunks and rotations of
/// `mob_id` made, in order.
#[cfg(test)]
pub(in crate::runtime) fn seat_step_appends_for_test(mob_id: &MobId) -> Vec<Vec<&'static str>> {
    SEAT_STEP_APPENDS_FOR_TEST
        .lock()
        .ok()
        .and_then(|appends| appends.get(mob_id).cloned())
        .unwrap_or_default()
}
