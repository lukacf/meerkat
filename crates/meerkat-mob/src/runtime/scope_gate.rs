//! Chokepoint (a) vocabulary: the routed command wrapper, the closed-world
//! `MobCommand → ControlScope` classification, and typed deny replies
//! (multi-host mobs phase 5, DEC-P5E-2/3/5; ADJ-P5-12/15).
//!
//! NOTE (lane relocation, FLAG-W-E): DEC-P5E-2 placed these beside
//! `MobCommand` in `state.rs`; the phase-5 wave plan assigns `state.rs` to
//! the policy lane (grant command payloads only), so the enforcement half
//! lives in this sibling module instead. Same `runtime` module, same
//! visibility surface.

use crate::MobError;
use crate::control_policy::{CommandAuthority, ScopeDenial};
use crate::machines::mob_machine::ControlScope;

use super::state::MobCommand;

/// Every command on the actor channel carries the authority lane it was
/// admitted under. Deferral (`deferred_commands` in `MobActor::run`)
/// preserves it for free.
///
/// There is deliberately NO `From<MobCommand>` and no default lane: an
/// unrouted send is a compile error, never a silently-Internal (deny) or
/// silently-Owner (admit) command.
pub(super) struct RoutedMobCommand {
    pub(super) authority: CommandAuthority,
    pub(super) cmd: MobCommand,
}

impl RoutedMobCommand {
    /// Actor/machine-internal self-send (provisioner completions, revival
    /// triggers, flow commits, signal projection). Internal authority
    /// carries no principal semantics: an internal send of an
    /// operator-class command is a wiring fault and is denied loudly at the
    /// gate (ADJ-P5-15).
    pub(super) fn internal(cmd: MobCommand) -> Self {
        Self {
            authority: CommandAuthority::internal(),
            cmd,
        }
    }
}

/// Gate verdict for one routed command (DEC-P5E-4). On `Denied` the typed
/// denial has already been sent down the command's own reply channel.
pub(super) enum ScopeAdmission {
    Admitted(MobCommand),
    Denied,
}

/// How the agent lane's own rules answer a command
/// ([`MobCommand::agent_lane_admission`]).
pub(super) enum AgentLaneAdmission<'a> {
    /// The command addresses no member the rules name: admitted.
    Unaddressed,
    /// A member command addressed to these members: refused when one of
    /// them is an identity entry (MobMachine's agent-lane member admission).
    Members(Vec<&'a crate::ids::AgentIdentity>),
    /// A host verb the agent lane never runs: refused.
    HostOnly,
}

/// One wall-clock read per enforcement DECISION (DEC-P5P-6): UNIX epoch ms,
/// read at the seam and passed to `ResolvedControlPolicy::resolve` as data.
/// Saturates to u64::MAX on a pre-epoch clock: a broken clock must FAIL
/// CLOSED (every finite expiry reads as expired), never revive expired
/// grants. The machine itself never sees a clock (grant transitions in
/// `meerkat_machine_schema::catalog::dsl::mob_machine`).
pub(crate) fn control_now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(u64::MAX)
}

impl MobCommand {
    /// Closed-world operator classification (DEC-P5E-3, ratified ADJ-P5-12).
    ///
    /// `Some(scope)` = operator-class: a `Principal` sender must hold
    /// `scope` (owner implicit). `None` = internal/machine lane: no
    /// principal semantics. Exhaustive — NO wildcard arm — so every future
    /// variant forces a classification decision at compile time (E-F6
    /// posture).
    pub(super) fn required_control_scope(&self) -> Option<ControlScope> {
        match self {
            // ── SendCommand: drive members / work / flows ──
            Self::Spawn { .. }
            | Self::SubmitWork { .. }
            | Self::SendPeerMessage { .. }
            | Self::PreviewRunFlowAdmission { .. }
            | Self::RunFlow { .. }
            | Self::ConcludeObjective { .. }
            | Self::BindObjectiveOwner { .. }
            // Minting a forked-participant capability hands a holder a
            // delegable grant to drive a branch of the source's conversation:
            // that is the same authority class as sending work into a member.
            | Self::CreateForkedParticipant { .. }
            | Self::AttachForkedParticipant { .. }
            // Seating a branch as an ordinary member is a spawn AND a lease
            // acquisition; both halves already require SendCommand.
            | Self::SpawnAttachedForkedParticipant { .. }
            // Releasing a host's run-start hold lets the member start runs.
            | Self::ReleaseMemberRunStarts { .. }
            // Retrying a build preparation the host asked to retry lets the
            // member's next wake be built.
            | Self::ResolveMemberBuildPreparation { .. }
            // A compaction request changes how the member's next model
            // request is made: the authority class of driving the member.
            | Self::RequestMemberCompaction { .. }
            // A dormant seat creates members (and spawns the fresh ones that
            // owe a kickoff): the authority class of a spawn.
            | Self::PlanDormantSeats { .. }
            | Self::CommitDormantSeats { .. } => Some(ControlScope::SendCommand),

            #[cfg(feature = "openai-live")]
            Self::StartLiveBridgeOperation { .. }
            | Self::ValidateLiveBridgeMemberEligibility { .. }
            | Self::ValidateLiveDurableSourceAvailability { .. } => Some(ControlScope::Live),
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyAuthority { .. }
            | Self::ResumeTopologyCompleted { .. }
            | Self::ResumeTopologyEffectHeld { .. } => None,

            // ── Cancel ──
            Self::CancelAllWork { .. }
            | Self::CancelFlow { .. }
            | Self::ForceCancel { .. }
            | Self::HardCancelMember { .. }
            | Self::StopMemberRun { .. }
            // Settling a member's retained run ends that run's work.
            | Self::SettleMemberRetainedRun { .. }
            // Revoking a capability terminalizes outstanding delegated work
            // authority without retiring any member.
            | Self::RevokeForkedParticipant { .. }
            | Self::ReleaseForkedParticipant { .. } => Some(ControlScope::Cancel),

            // ── ReadHistory: member transcript reads (phase 6 — the
            //    ADJ-P5-13 marker's real verb) ──
            Self::MemberHistory { .. } => Some(ControlScope::ReadHistory),

            // ── Live: the duplex media-plane bearer family (phase 6b,
            //    DL8/DEC-P6B-C2). A WS bootstrap does not decompose into
            //    SendCommand/SubscribeEvents halves — issuing it IS the
            //    authorization event, so the ENTIRE verb family gates on
            //    Live, status point read included. ──
            Self::MemberLiveOpen { .. }
            | Self::MemberLiveClose { .. }
            | Self::MemberLiveStatus { .. }
            | Self::MemberLiveControl { .. } => Some(ControlScope::Live),

            // Settlement reads a receipt in actor order with the writes
            // below. It needs the same List scope as the snapshot read.
            Self::IdentityChange(command)
                if matches!(
                    command.as_ref(),
                    super::identity_change::IdentityChangeCommand::ObserveReceipt { .. }
                ) =>
            {
                Some(ControlScope::List)
            }

            // ── Retire: member retirement + the mob-lifecycle five
            //    (ADJ-P5-12: the frozen catalog has no mob-lifecycle scope;
            //    lifecycle mutations classify as the destructive class).
            //    Respawn = destroy+recreate ⇒ its most privileged half. ──
            Self::Retire { .. }
            // The retire of an identity the roster lists no incarnation of:
            // the same verb, answered by MobMachine's RetireAbsent.
            | Self::RetireAbsent { .. }
            | Self::RetireAll { .. }
            | Self::Respawn { .. }
            // Reload replaces the member's runtime registration in place; it
            // quiesces the live shell like retirement without touching
            // continuity, so it carries the same destructive-class scope.
            | Self::ReloadMemberRegistration { .. }
            // Release discards the member's live materialization in place
            // (it stays seated), the same destructive class as a reload.
            | Self::ReleaseMember { .. }
            // Keeping the mob past its owner's archive is part of the
            // host's release of a member whose seating member was retired.
            | Self::ClearOwnerArchiveCleanup { .. }
            | Self::Stop { .. }
            // Closing admission is a mob-lifecycle mutation like Stop.
            | Self::CloseIfIdle { .. }
            | Self::CloseAdmission { .. }
            | Self::ResumeLifecycle { .. }
            | Self::Complete { .. }
            | Self::Destroy { .. }
            | Self::Reset { .. }
            // A rotation retires the member's current life to seat its next.
            | Self::PlanMemberRotation { .. }
            | Self::StartMemberRotation { .. }
            | Self::AdoptMemberIdentityDeclaration { .. }
            | Self::ApplyMemberToolDeclaration { .. }
            | Self::ResolveIdentityConvergenceBlock { .. }
            // Adopting a legacy member as an identity entry changes the
            // member's standing: no worker reconcile or agent-lane command
            // acts on it afterwards.
            | Self::AdoptLegacyIdentityEntry { .. }
            // A store-owned identity change creates, changes or ends
            // identities, the declared apply's class.
            | Self::IdentityChange(_)
            // The declared apply decides identity entries' standing and its
            // seal retires the members of unlisted ones.
            | Self::DeclareIdentityEntries { .. }
            | Self::SealDeclaredRoster { .. }
            | Self::OpenDeclaredApply { .. } => Some(ControlScope::Retire),

            // ── WireTopology: trust/topology configuration ──
            Self::Wire { .. }
            | Self::WireMembersBatch { .. }
            | Self::Unwire { .. }
            | Self::DriveRouteInstalls { .. }
            | Self::DeclareMemberOutboundTaint { .. }
            | Self::RecordExternalPeerWakeContact { .. } => Some(ControlScope::WireTopology),

            // ── AdminHost: host-plane administration (A9: bind/revoke
            //    hosts; supervisor authority is host-plane) and the host's
            //    operator instructions for the mob's members. ──
            Self::BindHost { .. }
            | Self::IssueHostBindingDescriptor { .. }
            | Self::RevokeHost { .. }
            | Self::RotateSupervisor { .. }
            // The owner of the mob's placed members' operations is bound for
            // the hosts the mob binds: the same host-plane administration.
            | Self::EnsureOwnerBridgeSession { .. }
            | Self::SetOperatorInstruction { .. }
            | Self::RevokeOperatorInstruction { .. } => Some(ControlScope::AdminHost),
            // A scoped tool grant to a member identity is the host's
            // administration of what the member may run.
            #[cfg(feature = "runtime-adapter")]
            Self::GrantMemberTool { .. } => Some(ControlScope::AdminHost),

            // ── SubscribeEvents: the mob event journal surface ──
            Self::PollEvents { .. } | Self::ReplayAllEvents { .. } => {
                Some(ControlScope::SubscribeEvents)
            }

            // ── List: pure reads with typed reply channels (the projection
            //    trio joined in phase 6 per the ADJ-P5-18 hard prerequisite:
            //    their reply channels now carry `Result<_, MobError>`, so an
            //    (a)-deny is a typed error, never a dropped channel) ──
            Self::FlowStatus { .. }
            | Self::ProjectMemberStatus { .. }
            | Self::ProjectMemberList { .. }
            | Self::GetIdentityIntent { .. }
            | Self::GetIdentityConvergenceStatus { .. }
            | Self::MemberMachineProjection { .. }
            | Self::QueryPhase { .. }
            // The preview of a declared roster decides on a copy of the
            // machine authority and commits nothing: a read of what the
            // roster's apply would decide.
            | Self::PreviewDeclaredEntries { .. }
            | Self::ObserveIdle { .. } => Some(ControlScope::List),
            #[cfg(feature = "runtime-adapter")]
            Self::DrainRunsSnapshot { .. } => Some(ControlScope::List),

            // Composite/projection surfaces choose their outer scope as data
            // and enter the same serialized actor admission before any raw
            // machine projection or roster/session lookup.
            Self::AdmitControlScope { required, .. } => Some(*required),

            // ── AdminGrants: the grant verb family gates itself (§17.2:815) ──
            Self::GrantScopes { .. } | Self::RevokeScopes { .. } | Self::Grants { .. } => {
                Some(ControlScope::AdminGrants)
            }

            // ── Internal / machine-authority plumbing (enumerated so the
            //    closed world stays reviewable) ──
            Self::SpawnProvisioned { .. }
            | Self::SpawnPreparationSettled { .. }
            // Detached-admission completions and the actor-authority revival
            // re-entry are actor self-sends; the delivery they belong to was
            // admitted on SubmitWork.
            | Self::MemberTurnAdmissionSettled { .. }
            | Self::SpawnActivationStageSettled { .. }
            | Self::SpawnCleanupSettled { .. }
            | Self::PendingSpawnAnchorSettled { .. }
            | Self::PolicySpawnSettled { .. }
            | Self::ReviveMemberLiveMaterialization { .. }
            // A member wake is an actor self-send (host dispatch), a send of
            // the mob's own wake route (a peer send that met a dormant
            // member), or its own timer; the delivery it serves was admitted
            // where it entered.
            | Self::WakeMember { .. }
            | Self::MemberWakeTimedOut { .. }
            | Self::RetryOwedMemberWake { .. }
            | Self::RetryMemberBuildPreparation { .. }
            // An owed edge repair is the actor's own timer.
            | Self::RepairOwedEdge { .. }
            // The release of a held member is the actor's own self-send.
            | Self::ReleaseHeldMember { .. }
            // The settled close of a release is the actor's own completion:
            // the release it finishes was admitted where it entered.
            | Self::MemberReleaseSettled { .. }
            // The mark of a member whose dispatch met its ended operation
            // owner is sent by that dispatch's own admission task: the
            // dispatch was admitted where it entered.
            | Self::MarkMemberRefusedByEndedOwner { .. }
            | Self::StartupMemberRecovered { .. }
            | Self::ResumeLifecycleReadinessResolved { .. }
            | Self::ResumeLifecyclePreparationResolved { .. }
            | Self::AutonomousMemberStopsResolved { .. }
            | Self::AutonomousStopInterruptSettled
            | Self::ShutdownTeardownResolved { .. }
            | Self::ResumeLifecycleMemberObserved { .. }
            | Self::ResumeLifecycleMemberReady { .. }
            | Self::ResumeLifecycleMemberSettled { .. }
            | Self::ResumeLifecycleMemberReadinessResolved { .. }
            | Self::ResumeLifecycleMemberCleanupHeld { .. }
            | Self::ResumeLifecycleMemberUnproven { .. }
            | Self::ResumeLifecycleBootMemberSettled { .. }
            | Self::ResumeLifecycleBootMembersPrepared { .. }
            | Self::ResumeLifecycleRollbackStep { .. }
            | Self::ResumeLifecycleRollbackFinalized { .. }
            | Self::ResumePostCommitMemberCompleted { .. }
            // The attached-spawn completion is a pure forward of an ordinary
            // spawn outcome back onto the actor task; its principal-class
            // admission already happened on SpawnAttachedForkedParticipant.
            | Self::CompleteAttachedForkedParticipantSpawn { .. }
            | Self::CompleteHostForkedParticipantSpawn { .. }
            | Self::RevivePlacedMember { .. }
            | Self::HostStatusPollCompleted { .. }
            | Self::HostRuntimeIncarnationObserved { .. }
            | Self::HostOrphanReleaseCompleted { .. }
            | Self::PlacedBehaviorCompleted { .. }
            | Self::ProjectMemberStatusObserved { .. }
            | Self::CommitFlowRunCommand { .. }
            | Self::CommitFlowTerminalization { .. }
            | Self::CommitFlowFrameStorePlan { .. }
            | Self::ProjectMachineInput { .. }
            | Self::ApplyMachineInputEffects { .. }
            // A fork seat's dispatch admission: the handle's fork paths drive
            // both after their own admission (`admit_fork_member`).
            | Self::ObserveForkSourceDispatchLineage { .. }
            | Self::ResolveSeatDispatchAdmission { .. }
            | Self::ValidateCommandAuthority { .. }
            | Self::PruneStaleMemberOperatorRequests { .. }
            | Self::ReserveRemoteTurnObligation { .. }
            | Self::CommitRemoteTurnReceipt { .. }
            | Self::CloseRemoteTurnAfterTrackedCancel { .. }
            | Self::EnsureRemoteTurnRecord { .. }
            | Self::FinalizeRemoteTurnPrivacyCleanup { .. }
            | Self::ConvergeRecoveredFlowRun { .. }
            | Self::ResolveRemoteTurnOutcome { .. }
            | Self::AcknowledgeRemoteTurnOutcome { .. }
            | Self::RequestPlacedCompletionCancellation { .. }
            | Self::ResolvePlacedCompletionOutcome { .. }
            | Self::ClosePlacedCompletionOutcome { .. }
            | Self::AcknowledgePlacedCompletionOutcome { .. }
            | Self::ResolvePlacedKickoffOutcome { .. }
            | Self::ResolvePlacedKickoffCancelled { .. }
            | Self::AcknowledgePlacedKickoffOutcome { .. }
            | Self::RejectPlacedKickoffBeforeAdmission { .. }
            | Self::PreviewMachineInput { .. }
            | Self::QueryMachineState { .. }
            | Self::ApplyExternalPeerReciprocalTrust { .. }
            | Self::ProjectMachineSignal { .. }
            | Self::RecordMissingMemberBridgeSession { .. }
            | Self::FlowFinished { .. }
            | Self::FlowCanceledCleanup { .. }
            | Self::StartupKickoffSnapshot { .. }
            // A17 pump-liveness poke from the flow lane / recovery — an
            // internal mechanism, never an operator verb.
            | Self::EnsureMemberEventPump { .. }
            // Realization of a machine-authorized external subscription
            // (authorization happened at the machine input).
            | Self::EnsureMemberEventTap { .. }
            // Provenance recording is informational, never enforcement.
            | Self::RecordOperatorActionProvenance { .. }
            // The operator-instruction delivery owner's preparation and
            // feedback: the write it realizes was admitted at its verb.
            | Self::PrepareMemberInstructionDelivery { .. }
            | Self::SettleMemberInstructionDeliveries { .. }
            // A durable fork's read of its child's operator instruction
            // birth: the fork that asks was admitted at its own verb.
            | Self::PrepareForkMemberInstructionBirth { .. }
            // Builder/test config seam; no principal caller today —
            // reclassify the moment a surface exposes it.
            | Self::SetSpawnPolicy { .. }
            // The close of a declared apply's open fact: the hygiene of the
            // lease the actor made in the step that opened it, which alone
            // sends it. No grant refuses it, so a caller whose grant ends
            // mid-apply never leaves the mob's applies refused.
            | Self::CloseDeclaredApply { .. }
            | Self::Shutdown { .. } => None,

            #[cfg(feature = "runtime-adapter")]
            Self::KickoffOutcomeResolved { .. } => None,

            #[cfg(any(test, feature = "test-support"))]
            Self::CrashStopPreservingDurableWorkForTest { .. }
            | Self::RebindMemberSessionForTest { .. }
            | Self::SpawnHeldLiveMutationForTest { .. } => None,

            #[cfg(test)]
            Self::AuthorizeMemberTrustCleanupForTest { .. }
            | Self::StagePendingSpawnForRetireTest { .. }
            | Self::FlowTrackerCounts { .. }
            | Self::OrchestratorSnapshot { .. }
            | Self::LifecycleSnapshot { .. }
            | Self::LifecycleNotificationBurst { .. }
            | Self::ParkActorForObservationTest { .. }
            | Self::OwedMemberWakeRetryArmedForTest { .. }
            | Self::EmitKickoffNoticeForTest { .. }
            | Self::ResolveRetirementEndpointForTest { .. }
            | Self::InjectUnreadableNameAtLadderOpenForTest { .. }
            | Self::QueueRoutedEffectForTest { .. }
            | Self::WakeMemberFromEffectForTest { .. }
            | Self::SpawnLiveMutationAwaitingActorForTest { .. }
            | Self::HonourCompletionForTest { .. }
            | Self::SpawnLiveMutationSendingCompletionForTest { .. }
            | Self::SpawnActivationCustodyProbe { .. }
            | Self::SpawnPreparationProbe { .. }
            | Self::BeginStopQuiesceForTest { .. }
            | Self::FailNextResumeReadinessForTest { .. }
            | Self::BindPeerOnlyMembersForTest { .. }
            | Self::MemberStatusLaneProbe { .. }
            | Self::DslT2Snapshot { .. } => None,
        }
    }

    /// Consume a denied command, sending the typed denial down the
    /// variant's own reply channel (DEC-P5E-5). Exhaustive — no wildcard —
    /// so a new variant cannot silently gain a lossy deny path. Non-MobError
    /// reply channels embed via their existing `Mob(#[from] MobError)`
    /// variants. A fenced member-operator handle can deny even a
    /// `None`-classified internal command before the scope classification
    /// early return, so Result-bearing internal arms preserve that typed
    /// failure and only truly reply-less variants log-drop.
    /// Whether the Closing admission state (D67) refuses this command: it
    /// would create a member, start or resume member work, revive the mob, or
    /// widen its topology. Teardown (Stop, Shutdown, Destroy, Complete,
    /// retirement), cancellation, reads, grants and every actor completion
    /// stay admitted, so a closed mob can still be observed and torn down.
    /// Classified over the exhaustive [`Self::required_control_scope`], so a
    /// new command is classified with its scope.
    pub(super) fn refused_while_admission_closed(&self) -> bool {
        match self.required_control_scope() {
            Some(ControlScope::SendCommand) => !matches!(
                self,
                // Settles an existing objective; starts nothing.
                Self::ConcludeObjective { .. } | Self::AdmitControlScope { .. }
            ),
            Some(ControlScope::Live) => match self {
                // Committing buffered input starts a turn; interrupt,
                // truncate and refresh act on an already-open session.
                Self::MemberLiveControl { verb, .. } => {
                    matches!(
                        verb,
                        super::bridge_protocol::BridgeLiveControlVerb::CommitInput
                    )
                }
                Self::MemberLiveClose { .. }
                | Self::MemberLiveStatus { .. }
                | Self::AdmitControlScope { .. } => false,
                _ => true,
            },
            Some(ControlScope::WireTopology) => {
                matches!(self, Self::Wire { .. } | Self::WireMembersBatch { .. })
            }
            // A closed mob binds no host and places no member, so it takes
            // no owner for placed operations either.
            Some(ControlScope::AdminHost) => matches!(
                self,
                Self::BindHost { .. } | Self::EnsureOwnerBridgeSession { .. }
            ),
            Some(ControlScope::Retire) => matches!(
                self,
                Self::Respawn { .. }
                    | Self::ResumeLifecycle { .. }
                    | Self::Reset { .. }
                    | Self::ReloadMemberRegistration { .. }
                    | Self::PlanMemberRotation { .. }
                    | Self::StartMemberRotation { .. }
            ),
            Some(
                ControlScope::List
                | ControlScope::ReadHistory
                | ControlScope::SubscribeEvents
                | ControlScope::Cancel
                | ControlScope::AdminGrants,
            )
            | None => false,
        }
    }

    /// How the agent lane's own rules answer this command, on the agent lane
    /// and on the console lane acting for an agent. A member command names
    /// the members it addresses: MobMachine's agent-lane member admission
    /// (`ResolveAgentLaneMemberAdmission`) answers for each, and an identity
    /// entry among them refuses the command with
    /// [`MobError::IdentityMember`]. The agent lane does not retire, respawn,
    /// rotate, release, reload, cancel or wire an entry's member, nor release
    /// its host's run-start hold; the legacy identity entry adoption is a
    /// host verb it never runs. Spawns and seats address no member: their own
    /// admission refuses an entry's name to a request without entry custody,
    /// and an agent-lane request never carries it. Reads, work deliveries,
    /// wakes, live sessions, objectives and the mob's own lifecycle address
    /// no member either. Exhaustive (no wildcard), as
    /// [`Self::required_control_scope`] is, so a new command is classified
    /// here too. The release of a member from an operation owner that ended
    /// is a host verb as well: the agent lane never runs it, whoever the
    /// member is.
    pub(super) fn agent_lane_admission(&self) -> AgentLaneAdmission<'_> {
        use super::handle::PeerTarget;
        use super::state::ScopeAdmissionSubject;
        match self {
            // The release of a member from an operation owner that ended is
            // its host's word: the agent lane never runs it, for any member.
            Self::ReleaseMember {
                kind: super::state::MemberReleaseKind::FromOperationOwner
                    | super::state::MemberReleaseKind::BuildUpdate(_),
                ..
            } => AgentLaneAdmission::HostOnly,
            Self::Retire { agent_identity, .. }
            | Self::RetireAbsent { agent_identity, .. }
            | Self::Respawn { agent_identity, .. }
            | Self::ReleaseMember {
                agent_identity,
                kind: super::state::MemberReleaseKind::Resting,
                ..
            }
            | Self::ReloadMemberRegistration { agent_identity, .. }
            | Self::ReleaseMemberRunStarts { agent_identity, .. }
            | Self::ForceCancel { agent_identity, .. }
            | Self::HardCancelMember { agent_identity, .. }
            | Self::StopMemberRun { agent_identity, .. }
            | Self::SettleMemberRetainedRun { agent_identity, .. }
            | Self::RequestMemberCompaction { agent_identity, .. } => {
                AgentLaneAdmission::Members(vec![agent_identity])
            }
            Self::CancelAllWork { runtime_id, .. } => {
                AgentLaneAdmission::Members(vec![&runtime_id.identity])
            }
            Self::PlanMemberRotation { spec, .. } => AgentLaneAdmission::Members(vec![&spec.identity]),
            Self::StartMemberRotation { candidate, .. } => {
                AgentLaneAdmission::Members(vec![&candidate.agent_identity])
            }
            Self::Wire { local, target, .. } | Self::Unwire { local, target, .. } => {
                AgentLaneAdmission::Members(match target {
                    PeerTarget::Local(peer) => vec![local, peer],
                    PeerTarget::ExternalName(_)
                    | PeerTarget::ExternalBinding(_)
                    | PeerTarget::External(_) => vec![local],
                })
            }
            Self::WireMembersBatch { edges, .. } => AgentLaneAdmission::Members(
                edges
                    .iter()
                    .flat_map(|(local, peer)| [local, peer])
                    .collect(),
            ),
            Self::AdmitControlScope { subject, .. } => match subject {
                // External work addresses no member the lane rules name,
                // as SubmitWork does: MobMachine's admission answers it.
                ScopeAdmissionSubject::Mob | ScopeAdmissionSubject::ExternalWork(_) => {
                    AgentLaneAdmission::Unaddressed
                }
                ScopeAdmissionSubject::Member(member)
                | ScopeAdmissionSubject::MemberHost(member) => {
                    AgentLaneAdmission::Members(vec![member])
                }
                ScopeAdmissionSubject::LegacyAdoption(_) | ScopeAdmissionSubject::DeclaredApply => {
                    AgentLaneAdmission::HostOnly
                }
            },
            Self::AdoptLegacyIdentityEntry { .. }
            | Self::IdentityChange(_)
            | Self::DeclareIdentityEntries { .. }
            | Self::SealDeclaredRoster { .. }
            | Self::OpenDeclaredApply { .. }
            // The preview of a host's roster is the host's read, as the
            // apply is the host's verb.
            | Self::PreviewDeclaredEntries { .. }
            // Operator instructions are the host's; no agent writes them.
            | Self::SetOperatorInstruction { .. }
            | Self::RevokeOperatorInstruction { .. }
            // The build preparation the host asked to retry is the host's.
            | Self::ResolveMemberBuildPreparation { .. }
            // Only the host keeps a mob past its owner's archive.
            | Self::ClearOwnerArchiveCleanup { .. }
            // Only the host says which session owns the mob's placed
            // members' operations.
            | Self::EnsureOwnerBridgeSession { .. } => AgentLaneAdmission::HostOnly,
            // No agent grants a member tools.
            #[cfg(feature = "runtime-adapter")]
            Self::GrantMemberTool { .. } => AgentLaneAdmission::HostOnly,

            // Spawns, seats, work, flows, objectives and forked participants.
            Self::Spawn { .. }
            | Self::SubmitWork { .. }
            | Self::SendPeerMessage { .. }
            | Self::PreviewRunFlowAdmission { .. }
            | Self::RunFlow { .. }
            | Self::ConcludeObjective { .. }
            | Self::BindObjectiveOwner { .. }
            | Self::CreateForkedParticipant { .. }
            | Self::AttachForkedParticipant { .. }
            | Self::SpawnAttachedForkedParticipant { .. }
            | Self::PlanDormantSeats { .. }
            | Self::CommitDormantSeats { .. }
            | Self::CancelFlow { .. }
            | Self::RevokeForkedParticipant { .. }
            | Self::ReleaseForkedParticipant { .. }
            // Reads and live sessions.
            | Self::MemberHistory { .. }
            | Self::MemberLiveOpen { .. }
            | Self::MemberLiveClose { .. }
            | Self::MemberLiveStatus { .. }
            | Self::MemberLiveControl { .. }
            // The mob's own lifecycle, which the principal's grants gate.
            | Self::RetireAll { .. }
            | Self::Stop { .. }
            | Self::CloseIfIdle { .. }
            | Self::CloseAdmission { .. }
            | Self::ResumeLifecycle { .. }
            | Self::Complete { .. }
            | Self::Destroy { .. }
            | Self::Reset { .. }
            // Identity intents (host adoption), which their own requests gate.
            | Self::AdoptMemberIdentityDeclaration { .. }
            | Self::ApplyMemberToolDeclaration { .. }
            | Self::ResolveIdentityConvergenceBlock { .. }
            | Self::DriveRouteInstalls { .. }
            | Self::DeclareMemberOutboundTaint { .. }
            | Self::BindHost { .. }
            | Self::IssueHostBindingDescriptor { .. }
            | Self::RevokeHost { .. }
            | Self::RotateSupervisor { .. }
            | Self::PollEvents { .. }
            | Self::ReplayAllEvents { .. }
            | Self::FlowStatus { .. }
            | Self::ProjectMemberStatus { .. }
            | Self::ProjectMemberList { .. }
            | Self::GetIdentityIntent { .. }
            | Self::GetIdentityConvergenceStatus { .. }
            | Self::MemberMachineProjection { .. }
            | Self::QueryPhase { .. }
            | Self::ObserveIdle { .. }
            | Self::GrantScopes { .. }
            | Self::RevokeScopes { .. }
            | Self::Grants { .. }
            // Internal and machine-authority plumbing.
            | Self::CloseDeclaredApply { .. }
            | Self::PrepareMemberInstructionDelivery { .. }
            | Self::SettleMemberInstructionDeliveries { .. }
            | Self::PrepareForkMemberInstructionBirth { .. }
            | Self::SpawnProvisioned { .. }
            | Self::SpawnPreparationSettled { .. }
            | Self::MemberTurnAdmissionSettled { .. }
            | Self::SpawnActivationStageSettled { .. }
            | Self::SpawnCleanupSettled { .. }
            | Self::PendingSpawnAnchorSettled { .. }
            | Self::PolicySpawnSettled { .. }
            | Self::ReviveMemberLiveMaterialization { .. }
            | Self::WakeMember { .. }
            | Self::MemberWakeTimedOut { .. }
            | Self::RetryOwedMemberWake { .. }
            | Self::RetryMemberBuildPreparation { .. }
            | Self::RepairOwedEdge { .. }
            | Self::ReleaseHeldMember { .. }
            | Self::MemberReleaseSettled { .. }
            | Self::MarkMemberRefusedByEndedOwner { .. }
            | Self::StartupMemberRecovered { .. }
            | Self::ResumeLifecycleReadinessResolved { .. }
            | Self::ResumeLifecyclePreparationResolved { .. }
            | Self::AutonomousMemberStopsResolved { .. }
            | Self::AutonomousStopInterruptSettled
            | Self::ShutdownTeardownResolved { .. }
            | Self::ResumeLifecycleMemberObserved { .. }
            | Self::ResumeLifecycleMemberReady { .. }
            | Self::ResumeLifecycleMemberSettled { .. }
            | Self::ResumeLifecycleMemberReadinessResolved { .. }
            | Self::ResumeLifecycleMemberCleanupHeld { .. }
            | Self::ResumeLifecycleMemberUnproven { .. }
            | Self::ResumeLifecycleBootMemberSettled { .. }
            | Self::ResumeLifecycleBootMembersPrepared { .. }
            | Self::ResumeLifecycleRollbackStep { .. }
            | Self::ResumeLifecycleRollbackFinalized { .. }
            | Self::ResumePostCommitMemberCompleted { .. }
            | Self::CompleteAttachedForkedParticipantSpawn { .. }
            | Self::CompleteHostForkedParticipantSpawn { .. }
            | Self::RevivePlacedMember { .. }
            | Self::HostStatusPollCompleted { .. }
            | Self::HostRuntimeIncarnationObserved { .. }
            | Self::HostOrphanReleaseCompleted { .. }
            | Self::PlacedBehaviorCompleted { .. }
            | Self::ProjectMemberStatusObserved { .. }
            | Self::CommitFlowRunCommand { .. }
            | Self::CommitFlowTerminalization { .. }
            | Self::CommitFlowFrameStorePlan { .. }
            | Self::ProjectMachineInput { .. }
            | Self::ApplyMachineInputEffects { .. }
            // A fork seat's dispatch admission: the handle's fork paths drive
            // both after their own admission (`admit_fork_member`).
            | Self::ObserveForkSourceDispatchLineage { .. }
            | Self::ResolveSeatDispatchAdmission { .. }
            | Self::ValidateCommandAuthority { .. }
            | Self::PruneStaleMemberOperatorRequests { .. }
            | Self::ReserveRemoteTurnObligation { .. }
            | Self::CommitRemoteTurnReceipt { .. }
            | Self::CloseRemoteTurnAfterTrackedCancel { .. }
            | Self::EnsureRemoteTurnRecord { .. }
            | Self::FinalizeRemoteTurnPrivacyCleanup { .. }
            | Self::ConvergeRecoveredFlowRun { .. }
            | Self::ResolveRemoteTurnOutcome { .. }
            | Self::AcknowledgeRemoteTurnOutcome { .. }
            | Self::RequestPlacedCompletionCancellation { .. }
            | Self::ResolvePlacedCompletionOutcome { .. }
            | Self::ClosePlacedCompletionOutcome { .. }
            | Self::AcknowledgePlacedCompletionOutcome { .. }
            | Self::ResolvePlacedKickoffOutcome { .. }
            | Self::ResolvePlacedKickoffCancelled { .. }
            | Self::AcknowledgePlacedKickoffOutcome { .. }
            | Self::RejectPlacedKickoffBeforeAdmission { .. }
            | Self::PreviewMachineInput { .. }
            | Self::QueryMachineState { .. }
            | Self::ApplyExternalPeerReciprocalTrust { .. }
            | Self::RecordExternalPeerWakeContact { .. }
            | Self::ProjectMachineSignal { .. }
            | Self::RecordMissingMemberBridgeSession { .. }
            | Self::FlowFinished { .. }
            | Self::FlowCanceledCleanup { .. }
            | Self::StartupKickoffSnapshot { .. }
            | Self::EnsureMemberEventPump { .. }
            | Self::EnsureMemberEventTap { .. }
            | Self::RecordOperatorActionProvenance { .. }
            | Self::SetSpawnPolicy { .. }
            | Self::Shutdown { .. } => AgentLaneAdmission::Unaddressed,

            #[cfg(feature = "openai-live")]
            Self::StartLiveBridgeOperation { .. }
            | Self::ValidateLiveBridgeMemberEligibility { .. }
            | Self::ValidateLiveDurableSourceAvailability { .. } => AgentLaneAdmission::Unaddressed,

            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyAuthority { .. }
            | Self::ResumeTopologyCompleted { .. }
            | Self::ResumeTopologyEffectHeld { .. }
            | Self::DrainRunsSnapshot { .. }
            | Self::KickoffOutcomeResolved { .. } => AgentLaneAdmission::Unaddressed,

            #[cfg(any(test, feature = "test-support"))]
            Self::CrashStopPreservingDurableWorkForTest { .. }
            | Self::RebindMemberSessionForTest { .. }
            | Self::SpawnHeldLiveMutationForTest { .. } => AgentLaneAdmission::Unaddressed,

            #[cfg(test)]
            Self::AuthorizeMemberTrustCleanupForTest { .. }
            | Self::StagePendingSpawnForRetireTest { .. }
            | Self::FlowTrackerCounts { .. }
            | Self::OrchestratorSnapshot { .. }
            | Self::LifecycleSnapshot { .. }
            | Self::LifecycleNotificationBurst { .. }
            | Self::ParkActorForObservationTest { .. }
            | Self::OwedMemberWakeRetryArmedForTest { .. }
            | Self::EmitKickoffNoticeForTest { .. }
            | Self::ResolveRetirementEndpointForTest { .. }
            | Self::InjectUnreadableNameAtLadderOpenForTest { .. }
            | Self::QueueRoutedEffectForTest { .. }
            | Self::WakeMemberFromEffectForTest { .. }
            | Self::SpawnLiveMutationAwaitingActorForTest { .. }
            | Self::HonourCompletionForTest { .. }
            | Self::SpawnLiveMutationSendingCompletionForTest { .. }
            | Self::SpawnActivationCustodyProbe { .. }
            | Self::SpawnPreparationProbe { .. }
            | Self::BeginStopQuiesceForTest { .. }
            | Self::FailNextResumeReadinessForTest { .. }
            | Self::BindPeerOnlyMembersForTest { .. }
            | Self::MemberStatusLaneProbe { .. }
            | Self::DslT2Snapshot { .. } => AgentLaneAdmission::Unaddressed,
        }
    }

    pub(super) fn reject_scope_denied(self, denial: ScopeDenial) {
        self.reject_with_error(MobError::ScopeDenied(denial));
    }

    /// Send any typed actor-admission failure through the command's native
    /// reply channel. The member-operator execution fence uses this after a
    /// stale residency is detected before handler/effect admission.
    pub(super) fn reject_with_error(self, error: MobError) {
        match self {
            Self::Spawn { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Retire { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RetireAbsent { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Respawn { reply_tx, .. } => {
                let _ = reply_tx.send(Err(super::handle::MobRespawnError::from(error)));
            }
            Self::RetireAll { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SubmitWork { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ReviveMemberLiveMaterialization { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::WakeMember { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    super::actor::member_wake::MemberWakeFailure::from_actor_refusal(&error),
                ));
            }
            Self::ReleaseMember { reply_tx, .. } | Self::MemberReleaseSettled { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberWakeTimedOut { .. }
            | Self::RetryOwedMemberWake { .. }
            | Self::RetryMemberBuildPreparation { .. }
            | Self::RepairOwedEdge { .. }
            | Self::ReleaseHeldMember { .. }
            // Its reply is dropped: the admission task that waits for it
            // answers its caller the refusal it holds.
            | Self::MarkMemberRefusedByEndedOwner { .. } => {}
            Self::ReloadMemberRegistration { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(feature = "openai-live")]
            Self::StartLiveBridgeOperation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    super::live_bridge_operation::LiveBridgeOperationStartError::Rejected,
                ));
            }
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveBridgeMemberEligibility { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    super::live_bridge_operation::LiveBridgeOperationStartError::Rejected,
                ));
            }
            #[cfg(feature = "openai-live")]
            Self::ValidateLiveDurableSourceAvailability { reply_tx, .. } => {
                let _ = reply_tx.send(Err(
                    super::live_bridge_operation::LiveBridgeOperationStartError::Rejected,
                ));
            }
            Self::SendPeerMessage { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ConcludeObjective { reply_tx, .. }
            | Self::BindObjectiveOwner { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::DeclareMemberOutboundTaint { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CancelAllWork { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RunFlow { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PreviewRunFlowAdmission { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CancelFlow { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::FlowStatus { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ProjectMemberStatus { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ReleaseMemberRunStarts { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ResolveMemberBuildPreparation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ClearOwnerArchiveCleanup { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::EnsureOwnerBridgeSession { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PlanDormantSeats { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PlanMemberRotation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::StartMemberRotation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CommitDormantSeats { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::AdoptLegacyIdentityEntry { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::IdentityChange(command) => (*command).reply_error(error),
            Self::DeclareIdentityEntries { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SealDeclaredRoster { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PreviewDeclaredEntries { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::OpenDeclaredApply { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CloseDeclaredApply { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            // Settling closes the waiter set; the actor's in-flight map prunes
            // closed entries when it next registers an observation.
            Self::ProjectMemberStatusObserved { waiters, .. } => {
                waiters.settle(Err(error));
            }
            Self::GetIdentityIntent { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::GetIdentityConvergenceStatus { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::AdoptMemberIdentityDeclaration { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ApplyMemberToolDeclaration { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ResolveIdentityConvergenceBlock { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::AdmitControlScope { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Stop { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CloseIfIdle { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CloseAdmission { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ResumeLifecycle { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Complete { reply_tx } | Self::Reset { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Destroy { reply_tx } => {
                let _ = reply_tx.send(Err(super::handle::MobDestroyError::from(error)));
            }
            Self::RotateSupervisor { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::BindHost { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::IssueHostBindingDescriptor { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RevokeHost { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PollEvents { reply_tx, .. } | Self::ReplayAllEvents { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ForceCancel { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::HardCancelMember { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::StopMemberRun { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SettleMemberRetainedRun { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RequestMemberCompaction { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberHistory { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CreateForkedParticipant { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RevokeForkedParticipant { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::AttachForkedParticipant { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ReleaseForkedParticipant { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SpawnAttachedForkedParticipant { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CompleteHostForkedParticipantSpawn { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CompleteAttachedForkedParticipantSpawn { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberLiveOpen { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberLiveClose { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberLiveStatus { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberLiveControl { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            // ADJ-P5-18: the projection trio now denies typed through its
            // Result reply channels — the closed-channel→WATCH laundering in
            // `MobHandle::status()` is dead.
            Self::ProjectMemberList { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::MemberMachineProjection { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ObserveIdle { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::QueryPhase { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(feature = "runtime-adapter")]
            Self::DrainRunsSnapshot { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Wire { reply_tx, .. } | Self::Unwire { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::WireMembersBatch { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::DriveRouteInstalls { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::GrantScopes { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::RevokeScopes { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::Grants { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SetOperatorInstruction { reply_tx, .. }
            | Self::RevokeOperatorInstruction { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error.into()));
            }
            #[cfg(feature = "runtime-adapter")]
            Self::GrantMemberTool { reply_tx, .. } => {
                let _ = reply_tx.send(Err(super::member_grant_gate::MemberToolGrantError::Mob(
                    error,
                )));
            }
            Self::PrepareMemberInstructionDelivery { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::SettleMemberInstructionDeliveries { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PrepareForkMemberInstructionBirth { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            // Fenced remote-upcall handles also route their machine admission
            // and other actor-serialized queries through this gate. Preserve
            // the typed stale-authority error on every Result-bearing internal
            // channel instead of laundering it into channel closure.
            Self::CommitFlowRunCommand { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CommitFlowTerminalization { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CommitFlowFrameStorePlan { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ProjectMachineInput { reply_tx, .. }
            | Self::PreviewMachineInput { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ApplyMachineInputEffects { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ObserveForkSourceDispatchLineage { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ResolveSeatDispatchAdmission { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ValidateCommandAuthority { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::PruneStaleMemberOperatorRequests { reply_tx } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::ReserveRemoteTurnObligation { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::CommitRemoteTurnReceipt { reply_tx, .. }
            | Self::CloseRemoteTurnAfterTrackedCancel { reply_tx, .. }
            | Self::EnsureRemoteTurnRecord { reply_tx, .. }
            | Self::FinalizeRemoteTurnPrivacyCleanup { reply_tx, .. }
            | Self::ConvergeRecoveredFlowRun { reply_tx, .. }
            | Self::ResolveRemoteTurnOutcome { reply_tx, .. }
            | Self::AcknowledgeRemoteTurnOutcome { reply_tx, .. }
            | Self::RequestPlacedCompletionCancellation { reply_tx, .. }
            | Self::ResolvePlacedCompletionOutcome { reply_tx, .. }
            | Self::ClosePlacedCompletionOutcome { reply_tx, .. }
            | Self::AcknowledgePlacedCompletionOutcome { reply_tx, .. }
            | Self::ResolvePlacedKickoffOutcome { reply_tx, .. }
            | Self::ResolvePlacedKickoffCancelled { reply_tx, .. }
            | Self::AcknowledgePlacedKickoffOutcome { reply_tx, .. }
            | Self::RejectPlacedKickoffBeforeAdmission { reply_tx, .. }
            | Self::ApplyExternalPeerReciprocalTrust { reply_tx, .. }
            | Self::RecordExternalPeerWakeContact { reply_tx, .. }
            | Self::EnsureMemberEventPump { reply_tx, .. }
            | Self::HostRuntimeIncarnationObserved { reply_tx, .. }
            | Self::RecordOperatorActionProvenance { reply_tx, .. }
            | Self::SetSpawnPolicy { reply_tx, .. }
            | Self::Shutdown { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            Self::EnsureMemberEventTap { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::AuthorizeMemberTrustCleanupForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::StagePendingSpawnForRetireTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::LifecycleNotificationBurst { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::ParkActorForObservationTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::OwedMemberWakeRetryArmedForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::EmitKickoffNoticeForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::ResolveRetirementEndpointForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::InjectUnreadableNameAtLadderOpenForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::QueueRoutedEffectForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::WakeMemberFromEffectForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::SpawnLiveMutationAwaitingActorForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::SpawnHeldLiveMutationForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::SpawnLiveMutationSendingCompletionForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            #[cfg(test)]
            Self::HonourCompletionForTest { .. } => {
                tracing::error!("scope denial reached a test-only completion; dropped");
            }
            #[cfg(any(test, feature = "test-support"))]
            Self::CrashStopPreservingDurableWorkForTest { reply_tx }
            | Self::RebindMemberSessionForTest { reply_tx, .. } => {
                let _ = reply_tx.send(Err(error));
            }
            // Internal-class / non-Result-channel arms have no typed error
            // carrier; log-drop honestly if a fenced handle reaches one.
            #[cfg(feature = "runtime-adapter")]
            Self::ResumeTopologyAuthority { .. }
            | Self::ResumeTopologyCompleted { .. }
            | Self::ResumeTopologyEffectHeld { .. } => {
                tracing::warn!(%error, "internal resume topology command refused by scope gate");
            }
            Self::SpawnProvisioned { .. }
            | Self::SpawnPreparationSettled { .. }
            | Self::MemberTurnAdmissionSettled { .. }
            | Self::SpawnActivationStageSettled { .. }
            | Self::SpawnCleanupSettled { .. }
            | Self::PendingSpawnAnchorSettled { .. }
            | Self::PolicySpawnSettled { .. }
            | Self::StartupMemberRecovered { .. }
            | Self::ResumeLifecycleReadinessResolved { .. }
            | Self::ResumeLifecyclePreparationResolved { .. }
            | Self::AutonomousMemberStopsResolved { .. }
            | Self::AutonomousStopInterruptSettled
            | Self::ShutdownTeardownResolved { .. }
            | Self::ResumeLifecycleMemberObserved { .. }
            | Self::ResumeLifecycleMemberReady { .. }
            | Self::ResumeLifecycleMemberSettled { .. }
            | Self::ResumeLifecycleMemberReadinessResolved { .. }
            | Self::ResumeLifecycleMemberCleanupHeld { .. }
            | Self::ResumeLifecycleMemberUnproven { .. }
            | Self::ResumeLifecycleBootMemberSettled { .. }
            | Self::ResumeLifecycleBootMembersPrepared { .. }
            | Self::ResumeLifecycleRollbackStep { .. }
            | Self::ResumeLifecycleRollbackFinalized { .. }
            | Self::ResumePostCommitMemberCompleted { .. }
            | Self::RevivePlacedMember { .. }
            | Self::HostStatusPollCompleted { .. }
            | Self::HostOrphanReleaseCompleted { .. }
            | Self::PlacedBehaviorCompleted { .. }
            | Self::QueryMachineState { .. }
            | Self::ProjectMachineSignal { .. }
            | Self::RecordMissingMemberBridgeSession { .. }
            | Self::FlowFinished { .. }
            | Self::FlowCanceledCleanup { .. }
            | Self::StartupKickoffSnapshot { .. } => {
                tracing::error!(
                    command_kind = self.kind(),
                    required = ?error,
                    "scope denial reached a command without a typed reply \
                     channel; reply dropped (wiring fault)"
                );
            }
            #[cfg(feature = "runtime-adapter")]
            Self::KickoffOutcomeResolved { .. } => {
                tracing::error!("scope denial reached internal KickoffOutcomeResolved; dropped");
            }
            #[cfg(test)]
            Self::FlowTrackerCounts { .. }
            | Self::OrchestratorSnapshot { .. }
            | Self::LifecycleSnapshot { .. }
            | Self::SpawnActivationCustodyProbe { .. }
            | Self::SpawnPreparationProbe { .. }
            | Self::BeginStopQuiesceForTest { .. }
            | Self::FailNextResumeReadinessForTest { .. }
            | Self::BindPeerOnlyMembersForTest { .. }
            | Self::MemberStatusLaneProbe { .. }
            | Self::DslT2Snapshot { .. } => {
                tracing::error!("scope denial reached a test-only command; dropped");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use tokio::sync::oneshot;

    // ADJ-P5-12 ratified-row pins (cheap-to-construct variants).
    #[test]
    fn ratified_classifications_hold() {
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::Respawn {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                initial_message: None,
                successor_spec: None,
                same_session: None,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Retire),
            "Respawn classifies as its most privileged half"
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::Stop {
                leave_runs_running: false,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Retire),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::RotateSupervisor { reply_tx: tx }.required_control_scope(),
            Some(ControlScope::AdminHost),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::DriveRouteInstalls { reply_tx: tx }.required_control_scope(),
            Some(ControlScope::WireTopology),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::ReplayAllEvents { reply_tx: tx }.required_control_scope(),
            Some(ControlScope::SubscribeEvents),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::PreviewRunFlowAdmission { reply_tx: tx }.required_control_scope(),
            Some(ControlScope::SendCommand),
            "flow preflight is part of the mutating RunFlow verb, not an independent read",
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::AdmitControlScope {
                required: ControlScope::Cancel,
                subject: crate::runtime::state::ScopeAdmissionSubject::Mob,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Cancel),
            "composite admission carries the operation's exact scope through the actor gate",
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::Grants {
                caller: crate::control_policy::MobControlPrincipal::Owner,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::AdminGrants),
        );
        // Operator instructions are the host's: AdminHost, and the agent
        // lane never runs them.
        let (tx, _rx) = oneshot::channel();
        let revoke = MobCommand::RevokeOperatorInstruction {
            slot: meerkat_core::InstructionSlot {
                namespace: meerkat_core::InstructionNamespace::new("app.example").unwrap(),
                key: meerkat_core::InstructionKey::new("tone").unwrap(),
            },
            revision: meerkat_core::InstructionRevision::new(1).unwrap(),
            reply_tx: tx,
        };
        assert_eq!(
            revoke.required_control_scope(),
            Some(ControlScope::AdminHost)
        );
        assert!(matches!(
            revoke.agent_lane_admission(),
            super::AgentLaneAdmission::HostOnly
        ));
        // ADJ-P5-18 prerequisite landed: the projection trio is List-scoped
        // with typed Result reply channels.
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::QueryPhase { reply_tx: tx }.required_control_scope(),
            Some(ControlScope::List),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::HardCancelMember {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                reason: "test".to_string(),
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Cancel),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::MemberHistory {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                from_index: None,
                limit: None,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::ReadHistory),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::ConcludeObjective {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                objective_id: meerkat_core::interaction::ObjectiveId::new(),
                outcome: "completed".to_string(),
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::SendCommand),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::BindObjectiveOwner {
                owner_identity: crate::ids::AgentIdentity::from("lead"),
                objective_id: meerkat_core::interaction::ObjectiveId::new(),
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::SendCommand),
        );
    }

    #[tokio::test]
    async fn objective_mutation_denials_are_typed() {
        let denial = || ScopeDenial {
            required: ControlScope::SendCommand,
            presented: BTreeSet::from([ControlScope::List]),
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::ConcludeObjective {
            agent_identity: crate::ids::AgentIdentity::from("m"),
            objective_id: meerkat_core::interaction::ObjectiveId::new(),
            outcome: "completed".to_string(),
            reply_tx,
        }
        .reject_scope_denied(denial());
        assert!(
            matches!(
                reply_rx.await,
                Ok(Err(MobError::ScopeDenied(ScopeDenial {
                    required: ControlScope::SendCommand,
                    ..
                })))
            ),
            "ConcludeObjective denial must use its typed reply channel"
        );

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::BindObjectiveOwner {
            owner_identity: crate::ids::AgentIdentity::from("lead"),
            objective_id: meerkat_core::interaction::ObjectiveId::new(),
            reply_tx,
        }
        .reject_scope_denied(denial());
        assert!(
            matches!(
                reply_rx.await,
                Ok(Err(MobError::ScopeDenied(ScopeDenial {
                    required: ControlScope::SendCommand,
                    ..
                })))
            ),
            "BindObjectiveOwner denial must use its typed reply channel"
        );
    }

    // T-C12 (phase 6b, DEC-P6B-C2): the ENTIRE live verb family classifies
    // `Live` — bootstrap issuance is the scope-gated act (DL8), the status
    // point read included.
    #[test]
    fn live_family_classifies_live() {
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::MemberLiveOpen {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                turning_mode: None,
                transport: None,
                execution_identity: None,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Live),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::MemberLiveClose {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                channel_id: "chan-1".to_string(),
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Live),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::MemberLiveStatus {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                channel_id: None,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Live),
        );
        let (tx, _rx) = oneshot::channel();
        assert_eq!(
            MobCommand::MemberLiveControl {
                agent_identity: crate::ids::AgentIdentity::from("m"),
                channel_id: "chan-1".to_string(),
                verb: super::super::bridge_protocol::BridgeLiveControlVerb::CommitInput,
                reply_tx: tx,
            }
            .required_control_scope(),
            Some(ControlScope::Live),
        );
    }

    // T-C12: each live variant's denial travels TYPED down its own reply
    // channel (DEC-P5E-5 — never a dropped channel).
    #[tokio::test]
    async fn live_family_denials_are_typed_per_channel() {
        let denial = || ScopeDenial {
            required: ControlScope::Live,
            presented: BTreeSet::from([ControlScope::SendCommand]),
        };
        let expect_denied = |result: Result<Result<_, MobError>, _>| match result {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::Live);
                assert_eq!(
                    denial.presented,
                    BTreeSet::from([ControlScope::SendCommand])
                );
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        };

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::MemberLiveOpen {
            agent_identity: crate::ids::AgentIdentity::from("m"),
            turning_mode: None,
            transport: None,
            execution_identity: None,
            reply_tx,
        }
        .reject_scope_denied(denial());
        expect_denied(reply_rx.await.map(|reply| reply.map(|_| ())));

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::MemberLiveClose {
            agent_identity: crate::ids::AgentIdentity::from("m"),
            channel_id: "chan-1".to_string(),
            reply_tx,
        }
        .reject_scope_denied(denial());
        expect_denied(reply_rx.await.map(|reply| reply.map(|_| ())));

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::MemberLiveStatus {
            agent_identity: crate::ids::AgentIdentity::from("m"),
            channel_id: None,
            reply_tx,
        }
        .reject_scope_denied(denial());
        expect_denied(reply_rx.await.map(|reply| reply.map(|_| ())));

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::MemberLiveControl {
            agent_identity: crate::ids::AgentIdentity::from("m"),
            channel_id: "chan-1".to_string(),
            verb: super::super::bridge_protocol::BridgeLiveControlVerb::Interrupt,
            reply_tx,
        }
        .reject_scope_denied(denial());
        expect_denied(reply_rx.await.map(|reply| reply.map(|_| ())));
    }

    // ADJ-P5-18: a denied projection read is a typed error on its own reply
    // channel — never a dropped channel laundered into lifecycle data.
    #[tokio::test]
    async fn query_phase_denial_is_typed() {
        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::QueryPhase { reply_tx }.reject_scope_denied(ScopeDenial {
            required: ControlScope::List,
            presented: BTreeSet::new(),
        });
        match reply_rx.await {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::List);
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        }
    }

    // The deny reply is TYPED end-to-end (T-M14's gate-unit half).
    #[tokio::test]
    async fn reject_scope_denied_sends_typed_error() {
        let (reply_tx, reply_rx) = oneshot::channel();
        let identity = crate::ids::AgentIdentity::from("m");
        let generation = crate::ids::Generation::INITIAL;
        let (admission_tx, _admission_rx) = tokio::sync::watch::channel(false);
        let cmd = MobCommand::Retire {
            agent_identity: identity.clone(),
            redrive: super::super::state::RetirementRedrive::Plain,
            target: super::super::state::RetireTarget::Exact(
                super::super::state::RetireMemberIncarnation {
                    agent_identity: identity.clone(),
                    agent_runtime_id: crate::ids::AgentRuntimeId::new(identity, generation),
                    generation,
                    fence_token: crate::ids::FenceToken::new(1),
                    member_ref: crate::event::MemberRef::from_bridge_session_id(
                        meerkat_core::SessionId::new(),
                    ),
                },
            ),
            deadline: meerkat_core::time_compat::Instant::now(),
            admission_tx,
            reply_tx,
        };
        cmd.reject_scope_denied(ScopeDenial {
            required: ControlScope::Retire,
            presented: BTreeSet::from([ControlScope::List]),
        });
        match reply_rx.await {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::Retire);
                assert_eq!(denial.presented, BTreeSet::from([ControlScope::List]));
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        }
    }

    // Non-MobError reply channels embed via their Mob(#[from]) variants.
    #[tokio::test]
    async fn destroy_denial_embeds_in_mob_destroy_error() {
        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::Destroy { reply_tx }.reject_scope_denied(ScopeDenial {
            required: ControlScope::Retire,
            presented: BTreeSet::new(),
        });
        match reply_rx.await {
            Ok(Err(super::super::handle::MobDestroyError::Mob(MobError::ScopeDenied(denial)))) => {
                assert_eq!(denial.required, ControlScope::Retire);
                assert!(denial.presented.is_empty());
            }
            other => panic!("expected embedded ScopeDenied, got {other:?}"),
        }
    }

    // The handle's retire of an identity its roster lists no incarnation of
    // is the retire verb: Retire-scoped, addressed to the member on the agent
    // lane, still answered while admission is closed (it revives nothing),
    // and denied typed on its own reply channel.
    #[tokio::test]
    async fn retire_absent_classifies_as_a_member_retire() {
        let identity = crate::ids::AgentIdentity::from("m");
        let (tx, _rx) = oneshot::channel();
        let command = MobCommand::RetireAbsent {
            agent_identity: identity.clone(),
            reply_tx: tx,
        };
        assert_eq!(command.required_control_scope(), Some(ControlScope::Retire));
        assert!(
            !command.refused_while_admission_closed(),
            "a closed mob still answers the retire of an absent identity"
        );
        assert!(
            matches!(
                command.agent_lane_admission(),
                AgentLaneAdmission::Members(members) if members == vec![&identity]
            ),
            "the agent lane meets the retire as a command addressed to the member"
        );

        let (reply_tx, reply_rx) = oneshot::channel();
        MobCommand::RetireAbsent {
            agent_identity: identity,
            reply_tx,
        }
        .reject_scope_denied(ScopeDenial {
            required: ControlScope::Retire,
            presented: BTreeSet::new(),
        });
        match reply_rx.await {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::Retire);
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        }
    }

    // The release of a member from an operation owner that ended needs the
    // scope every release needs and is still answered while admission is
    // closed (it revives nothing). For an agent it is a host verb: only the
    // release that puts a member to rest is addressed to the member on the
    // agent lane. It is denied typed on its own reply channel.
    #[tokio::test]
    async fn an_owner_release_classifies_as_a_host_verb_of_the_retire_class() {
        use super::super::state::MemberReleaseKind;
        let identity = crate::ids::AgentIdentity::from("m");
        let release = |kind: MemberReleaseKind| {
            let (reply_tx, reply_rx) = oneshot::channel();
            (
                MobCommand::ReleaseMember {
                    agent_identity: identity.clone(),
                    scope: None,
                    kind,
                    reply_tx,
                },
                reply_rx,
            )
        };
        for kind in [
            MemberReleaseKind::Resting,
            MemberReleaseKind::FromOperationOwner,
        ] {
            let (command, _reply_rx) = release(kind.clone());
            assert_eq!(
                command.required_control_scope(),
                Some(ControlScope::Retire),
                "{kind:?}: a release needs the retire scope"
            );
            assert!(
                !command.refused_while_admission_closed(),
                "{kind:?}: a closed mob still answers a release"
            );
        }
        let (resting, _reply_rx) = release(MemberReleaseKind::Resting);
        assert!(
            matches!(
                resting.agent_lane_admission(),
                AgentLaneAdmission::Members(members) if members == vec![&identity]
            ),
            "the agent lane meets a resting release as a command addressed to the member"
        );
        let (owner, reply_rx) = release(MemberReleaseKind::FromOperationOwner);
        assert!(
            matches!(owner.agent_lane_admission(), AgentLaneAdmission::HostOnly),
            "the agent lane never runs a release from an operation owner"
        );
        owner.reject_scope_denied(ScopeDenial {
            required: ControlScope::Retire,
            presented: BTreeSet::new(),
        });
        match reply_rx.await {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::Retire);
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        }
    }

    // The owner of a mob's placed members' operations is bound by the host
    // that binds the mob's member hosts: the binding needs the host
    // administration scope, a closed mob takes none (it places no member),
    // and the agent lane never runs it, whoever the agent is. It is denied
    // typed on its own reply channel.
    #[tokio::test]
    async fn the_owner_of_placed_operations_classifies_as_a_host_verb_of_host_administration() {
        let (reply_tx, reply_rx) = oneshot::channel();
        let command = MobCommand::EnsureOwnerBridgeSession {
            offered: meerkat_core::types::SessionId::new(),
            reply_tx,
        };
        assert_eq!(
            command.required_control_scope(),
            Some(ControlScope::AdminHost),
            "the owner binding needs the scope a host bind needs"
        );
        assert!(
            command.refused_while_admission_closed(),
            "a closed mob takes no owner for placed operations"
        );
        assert!(
            matches!(command.agent_lane_admission(), AgentLaneAdmission::HostOnly),
            "the agent lane never binds the owner of placed operations"
        );
        command.reject_scope_denied(ScopeDenial {
            required: ControlScope::AdminHost,
            presented: BTreeSet::new(),
        });
        match reply_rx.await {
            Ok(Err(MobError::ScopeDenied(denial))) => {
                assert_eq!(denial.required, ControlScope::AdminHost);
            }
            other => panic!("expected typed ScopeDenied reply, got {other:?}"),
        }
    }
}
