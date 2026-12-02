use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meerkat::surface::{
    ScheduleAdmissionOutcome, SurfaceScheduleMobHost,
    async_completion_dispatch_with_admission_outcome,
    immediate_completed_dispatch_with_admission_outcome, immediate_delivery_failure,
    parse_mob_member_schedule_identity,
};
use meerkat::{
    DeliveryCompletion, DeliveryDispatch, DeliveryFailureReason, DeliveryTerminal,
    ExistingDelivery, ExistingDeliveryAnswer, ForkContextSpec, HelperOptionsSpec,
    IdentityTargetBinding, MobTargetBinding, Occurrence, ScheduleDeliveryIdentity,
    ScheduleDomainError, ScheduleSpawnTooling, ScheduledMobAction, ScheduledMobBackendKind,
    ScheduledMobRuntimeMode, ScheduledSessionAction, TargetProbeOutcome,
};
use meerkat_core::types::{ContentInput, HandlingMode, RenderMetadata};
use meerkat_mob::{
    AgentIdentity, FlowId, ForkContext, HelperOptions, MobBackendKind, MobError,
    MobExternalDeliveryBeginOutcome, MobExternalDeliveryCompleteOutcome,
    MobExternalDeliveryIdentity, MobExternalDeliveryIntent, MobExternalDeliveryRecord,
    MobExternalDeliveryRepairOutcome, MobExternalDeliveryRepairState,
    MobExternalDeliveryTargetKind, MobExternalDeliveryTerminal, MobFailureClass,
    MobFlowRunPublicResultClass, MobId, MobRunStatus, RunId, mob_machine_run_public_result_class,
    mob_machine_run_status_is_terminal,
};

use crate::MobMcpState;

#[cfg(target_arch = "wasm32")]
use crate::tokio::time::sleep;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::sleep;

impl MobMcpState {
    /// Whether member `writer` of mob `writer_mob` could message member
    /// `target` of mob `target_mob`, by MobMachine's wiring
    /// ([`meerkat_mob::MobHandle::member_can_message`]): the two are members
    /// of one mob and that mob holds the wiring edge between them. A
    /// member's comms trust, which its own `send_message` checks, is
    /// installed from that edge.
    ///
    /// A member of another mob answers `false`, whatever wires a member to
    /// a peer outside its mob: such an edge is one mob's fact about a peer
    /// it does not hold, and this judgement never widens on it. So do a
    /// name no member holds and a mob this state does not manage. The
    /// writer's mob is read as it stands: nothing is restored for the
    /// question. A member is not asked about itself here.
    ///
    /// # Errors
    /// The writer's own mob is not managed now, or could not be read.
    pub async fn member_can_message(
        &self,
        writer_mob: &MobId,
        writer: &AgentIdentity,
        target_mob: &MobId,
        target: &AgentIdentity,
    ) -> Result<bool, MobError> {
        if writer_mob != target_mob {
            return Ok(false);
        }
        self.managed_mob_as_it_stands(writer_mob)
            .await
            .ok_or_else(|| MobError::Internal(format!("mob {writer_mob} is not managed now")))?
            .member_can_message(writer, target)
    }

    /// The handle of the mob `mob_id` when this state manages it now and it
    /// is not destroyed. Unlike [`Self::handle_for`] it restores nothing,
    /// loads nothing and re-attempts no quarantined store: a name in an
    /// agent's schedule target must not move a mob. A mob that is known and
    /// not loaded, one whose idle unload is admitted, a held child and a
    /// quarantined mob are not managed now.
    async fn managed_mob_as_it_stands(&self, mob_id: &MobId) -> Option<meerkat_mob::MobHandle> {
        self.hosted
            .read()
            .await
            .managed(mob_id)
            .and_then(crate::hosted_set::HostedStore::handle)
            .filter(|handle| {
                handle.status_observation_snapshot() != meerkat_mob::MobState::Destroyed
            })
            .cloned()
    }

    /// Whether the member holding `writer_session`, a member of mob
    /// `writer_mob`, may write a schedule that has the host act in mob
    /// `target_mob` (spawn a helper there, run one of its flows): in its own
    /// mob, and in a mob whose durable creation record names that session's
    /// member as the creator of its own create (the rule the agent mob tools
    /// re-derive a creator's grant from).
    ///
    /// The creation record is read whatever the target mob's load state,
    /// and the target mob is neither loaded nor restored for the question:
    /// a mob that is not loaded has its record read from its store's file.
    /// A mob that is destroyed, held before activation or quarantined
    /// answers `false`, and so does a mob this state does not know.
    pub async fn member_may_schedule_in_mob(
        &self,
        writer_mob: &MobId,
        writer_session: &meerkat_core::types::SessionId,
        target_mob: &MobId,
    ) -> bool {
        if writer_mob == target_mob {
            return true;
        }
        self.hosted_mob_recorded_creator(target_mob, writer_session)
            .await
    }

    /// This host's judgement of a schedule create or update the turn of the
    /// session `writer_session` makes, for a schedule aimed at `target`
    /// ([`meerkat::ScheduleWriteJudge`]): accepted where the member holding
    /// that session could message the member the target names
    /// ([`Self::member_can_message`]), and for a schedule the member aims
    /// at itself.
    ///
    /// The member a target names is the member of a member target, the
    /// source of a fork helper, the member a `mob_member:` identity names,
    /// and the member holding a session target's session. A session target
    /// that names another session no member holds is out of reach. A target
    /// that has the host act in a mob (a helper to spawn, a flow) is
    /// accepted for a mob the writer may schedule in
    /// ([`Self::member_may_schedule_in_mob`]). A turn of a session no
    /// member holds is not a member's write: the answer is that the writer
    /// is no member, whatever the target. A member's target that names
    /// neither a member nor a mob (a host runnable, a session created on
    /// demand, any other identity) is not judged here.
    pub async fn judge_schedule_write(
        &self,
        writer_session: &meerkat_core::types::SessionId,
        target: &meerkat::TargetBinding,
    ) -> meerkat::ScheduleWriteVerdict {
        use meerkat::ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach, Unavailable};
        let writer = match self.session_member_matches(writer_session).await {
            Ok(matches) => match matches.as_slice() {
                [] => return NotAMember,
                [writer] => (writer.mob_id.clone(), writer.identity.clone()),
                _ => return Unavailable,
            },
            Err(_) => return Unavailable,
        };
        let named = match target {
            meerkat::TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => (
                    MobId::from(mob_id.as_str()),
                    AgentIdentity::from(member_id.as_str()),
                ),
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => (
                    MobId::from(mob_id.as_str()),
                    AgentIdentity::from(source_member_id.as_str()),
                ),
                MobTargetBinding::SpawnHelper { mob_id, .. }
                | MobTargetBinding::Flow { mob_id, .. } => {
                    let acts_in = MobId::from(mob_id.as_str());
                    return if self
                        .member_may_schedule_in_mob(&writer.0, writer_session, &acts_in)
                        .await
                    {
                        Accepted
                    } else {
                        OutOfReach
                    };
                }
            },
            meerkat::TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => (
                        MobId::from(named.mob_id.as_str()),
                        AgentIdentity::from(named.member.as_str()),
                    ),
                    None => return Accepted,
                }
            }
            meerkat::TargetBinding::Session(binding) => {
                let session_id = match binding.as_ref() {
                    meerkat::SessionTargetBinding::ExactSession { session_id, .. }
                    | meerkat::SessionTargetBinding::ResumableSession { session_id, .. } => {
                        session_id
                    }
                    meerkat::SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: Some(session_id),
                        ..
                    } => session_id,
                    meerkat::SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: None,
                        ..
                    } => return Accepted,
                };
                if session_id == writer_session {
                    return Accepted;
                }
                match self.session_member_matches(session_id).await {
                    Ok(matches) => match matches.as_slice() {
                        [] => return OutOfReach,
                        [holder] => (holder.mob_id.clone(), holder.identity.clone()),
                        _ => return Unavailable,
                    },
                    Err(_) => return Unavailable,
                }
            }
            meerkat::TargetBinding::HostRunnable(_) => return Accepted,
        };
        if named == writer {
            return Accepted;
        }
        match self
            .member_can_message(&writer.0, &writer.1, &named.0, &named.1)
            .await
        {
            Ok(true) => Accepted,
            Ok(false) => OutOfReach,
            Err(_) => Unavailable,
        }
    }
}

/// Where a delivery to one member's identity stands on this host before the
/// mob begins it, read from the hosted set's records and MobMachine's own
/// member facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MemberDeliveryStanding {
    /// Nothing read here says the delivery cannot be begun: the member is on
    /// the roster of a running mob and is neither ending nor broken.
    Begin,
    /// The member's life ended: MobMachine records its retirement with
    /// nothing in flight and no successor owed, the identity was removed (its
    /// name's tombstone), or this host destroyed its mob.
    IdentityEnded { detail: String },
    /// The member exists, or may exist, and takes no delivery now: its mob
    /// is stopped or cannot be read, the member is ending, broken, not yet
    /// seated, or between the retirement and the spawn of a respawn; or the
    /// mob holds the name for an entry this build cannot read.
    NotNow { detail: String },
    /// The identity is an archived identity entry: an operator's record that
    /// it has no member and takes nothing until it is unarchived. The
    /// identity is not gone.
    Archived { detail: String },
    /// The mob runs and holds nothing for the name: no roster entry, no
    /// identity entry of any kind (readable, unreadable or removed), no
    /// member lifecycle and no respawn. Nothing says a member of that name
    /// exists, existed or ended.
    NoRecord { detail: String },
    /// This host holds no mob of that id and has no record that it
    /// destroyed one. That is no fact about the member: this host cannot
    /// tell a mob no host holds from one another process holds.
    NotThisHosts,
}

impl MobMcpState {
    /// Where member `identity` of mob `mob_id` stands, for a delivery to it
    /// and for the probe that precedes one: one read for both. Only that mob
    /// is asked. A mob that is known and not loaded is loaded as a send to
    /// its member loads it; a mob that is not loaded and stopped is not
    /// loaded, and answers that the member takes no delivery now.
    ///
    /// Only a positive fact says the member's life ended: this host's own
    /// record that it destroyed the mob, the tombstone of a removed identity,
    /// or MobMachine's record that the member's retirement is complete with
    /// nothing in flight and no successor owed
    /// ([`meerkat_mob::MobHandle::member_life_ended`]), read after an actor
    /// command so that a lifecycle command in flight is answered first.
    ///
    /// For a name the roster does not hold, the mob's typed read of the name
    /// ([`meerkat_mob::MobHandle::identity_entry`]) is taken before its
    /// member lifecycle: an identity entry with no member (unseated) stands,
    /// whatever its member's retirement recorded, and an archived one
    /// ([`meerkat_mob::UnseatedEntryCause::Archived`]) is answered as
    /// archived; a name reserved for an entry this build cannot read stands,
    /// since this build cannot say how; a removed name is ended. A member
    /// whose respawn MobMachine holds is not ended either, and a name the mob
    /// holds nothing for is answered as that.
    ///
    /// # Errors
    /// A read that failed: this host's mobs are not restored, the mob
    /// cannot be looked up (other than a stopped mob that is not loaded,
    /// which is the fact that it is stopped), or the mob could not answer.
    pub(crate) async fn member_standing(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<MemberDeliveryStanding, MobError> {
        use MemberDeliveryStanding::{
            Archived, Begin, IdentityEnded, NoRecord, NotNow, NotThisHosts,
        };
        self.ensure_restored().await?;
        {
            let hosted = self.hosted.read().await;
            if !hosted.knows(mob_id) {
                return Ok(if hosted.destroyed_here(mob_id) {
                    IdentityEnded {
                        detail: format!("mob {mob_id} was destroyed"),
                    }
                } else {
                    NotThisHosts
                });
            }
        }
        let handle = match self.handle_for_work(mob_id).await {
            Ok(handle) => handle,
            // A mob that is not loaded and stopped is not loaded for the
            // question: it is answered what the loaded stopped mob answers
            // work, and that is the fact that it is stopped.
            Err(error @ MobError::InvalidTransition { .. }) => {
                return Ok(NotNow {
                    detail: format!("mob {mob_id} serves no work now: {error}"),
                });
            }
            Err(error) => return Err(error),
        };
        let state = handle.status_observation_snapshot();
        if state != meerkat_mob::MobState::Running {
            return Ok(NotNow {
                detail: format!("mob {mob_id} is {state:?}"),
            });
        }
        if handle.get_member(identity).await?.is_some() {
            // The roster holds the member: the send decides, unless the
            // member is ending or broken.
            return Ok(match handle.member_lifecycle_status(identity)? {
                status @ (meerkat_mob::MobMemberStatus::Retiring
                | meerkat_mob::MobMemberStatus::Broken) => NotNow {
                    detail: format!("member {identity} of mob {mob_id} is {status:?}"),
                },
                _ => Begin,
            });
        }
        // The roster holds no member of the name: the mob's typed read of
        // the name answers before its member lifecycle does.
        match handle.identity_entry(identity)? {
            // An archived identity entry: an operator's record that it takes
            // nothing until it is unarchived.
            meerkat_mob::IdentityEntryRead::Entry(entry)
                if entry.standing
                    == meerkat_mob::EntryStanding::Unseated(
                        meerkat_mob::UnseatedEntryCause::Archived,
                    ) =>
            {
                return Ok(Archived {
                    detail: format!("mob member not found: {identity}"),
                });
            }
            // An identity entry outlives a retirement of its member: while
            // the mob holds the entry the identity stands, with no member.
            meerkat_mob::IdentityEntryRead::Entry(entry) => {
                return Ok(NotNow {
                    detail: format!(
                        "identity entry {identity} of mob {mob_id} has no member: {:?}",
                        entry.standing
                    ),
                });
            }
            // The mob holds the name for an entry this build cannot read:
            // this build cannot say how it stands, so it stands.
            meerkat_mob::IdentityEntryRead::Unreadable { .. } => {
                return Ok(NotNow {
                    detail: format!(
                        "mob {mob_id} holds the name {identity} for an entry this build cannot read"
                    ),
                });
            }
            // A removed identity's tombstone: the name is never an entry or
            // a member again.
            meerkat_mob::IdentityEntryRead::Removed => {
                return Ok(IdentityEnded {
                    detail: format!("identity {identity} of mob {mob_id} was removed"),
                });
            }
            // No entry: a worker's name, or a name the mob never held. Its
            // member lifecycle answers below.
            meerkat_mob::IdentityEntryRead::NotAnEntry { .. } => {}
            // An answer this build does not know states no fact it can
            // class: the name stands.
            _ => {
                return Ok(NotNow {
                    detail: format!(
                        "mob {mob_id} answers for the name {identity} in a form this build does not know"
                    ),
                });
            }
        }
        if handle.member_life_ended(identity)? {
            return Ok(IdentityEnded {
                detail: format!("the retirement of member {identity} of mob {mob_id} is recorded"),
            });
        }
        Ok(match handle.member_lifecycle_status(identity)? {
            meerkat_mob::MobMemberStatus::Unknown => NoRecord {
                detail: format!("mob member not found: {identity}"),
            },
            status => NotNow {
                detail: format!(
                    "the roster of mob {mob_id} does not hold member {identity}, whose lifecycle reads {status:?} and whose life did not end"
                ),
            },
        })
    }

    /// [`Self::member_standing`] for a delivery, before anything is begun: a
    /// read that failed is no fact about the member, so the member takes no
    /// delivery now.
    pub(crate) async fn member_delivery_standing(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> MemberDeliveryStanding {
        match self.member_standing(mob_id, identity).await {
            Ok(standing) => standing,
            Err(error) => MemberDeliveryStanding::NotNow {
                detail: format!("member {identity} of mob {mob_id} could not be read: {error}"),
            },
        }
    }
}

/// The mob state a [`MobScheduleWriteJudge`] reads now.
pub enum JudgedMobState {
    /// The host's mobs.
    Mobs(Arc<MobMcpState>),
    /// The host holds no mobs: no session is a member's.
    NoMobs,
    /// The host stopped.
    Stopped,
}

/// A host's judge of its agents' schedule writes
/// ([`meerkat::ScheduleWriteJudge`]) over the mobs it holds
/// ([`MobMcpState::judge_schedule_write`]). A host attaches it to the
/// schedule service its schedule tools write through
/// (`ScheduleService::attach_write_judge`).
///
/// The service keeps the judge for as long as any clone of it lives, so the
/// judge holds no mob state: it reads the host's current one per call, and
/// a stopped host's writes are refused as temporarily unavailable.
pub struct MobScheduleWriteJudge {
    state: Box<dyn Fn() -> JudgedMobState + Send + Sync>,
}

impl MobScheduleWriteJudge {
    /// A judge over `state`, held weakly: once the host dropped it, a write
    /// is unavailable.
    pub fn new(state: &Arc<MobMcpState>) -> Self {
        let state = Arc::downgrade(state);
        Self::over(move || match state.upgrade() {
            Some(state) => JudgedMobState::Mobs(state),
            None => JudgedMobState::Stopped,
        })
    }

    /// A judge over the mob state `current` answers at each call, for a
    /// host whose mob state is installed or replaced while it runs.
    pub fn over(current: impl Fn() -> JudgedMobState + Send + Sync + 'static) -> Self {
        Self {
            state: Box::new(current),
        }
    }
}

#[async_trait]
impl meerkat::ScheduleWriteJudge for MobScheduleWriteJudge {
    async fn judge_schedule_write(
        &self,
        writer_session: &meerkat_core::types::SessionId,
        target: &meerkat::TargetBinding,
    ) -> meerkat::ScheduleWriteVerdict {
        match (self.state)() {
            JudgedMobState::Mobs(state) => state.judge_schedule_write(writer_session, target).await,
            JudgedMobState::NoMobs => meerkat::ScheduleWriteVerdict::NotAMember,
            JudgedMobState::Stopped => meerkat::ScheduleWriteVerdict::Unavailable,
        }
    }
}

#[async_trait]
pub(crate) trait ScheduleMobRuntime: Send + Sync {
    async fn begin_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryBeginOutcome, MobError>;

    async fn complete_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobError>;

    async fn complete_external_flow_realization(
        &self,
        _intent: &MobExternalDeliveryIntent,
        _run_id: RunId,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobError> {
        Err(MobError::Internal(
            "schedule runtime cannot recover a realizing Flow delivery".to_string(),
        ))
    }

    async fn schedule_external_delivery_repair(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryRepairOutcome, MobError>;

    /// Read the durable external-delivery record of `idempotency_key`
    /// without beginning a delivery.
    async fn load_external_delivery(
        &self,
        mob_id: &MobId,
        idempotency_key: &str,
    ) -> Result<Option<MobExternalDeliveryRecord>, MobError>;

    /// Explicit target-owned proof that re-entering one `ExistingBegun`
    /// delivery with the same stable identity cannot repeat its effect.
    fn supports_external_delivery_redrive(
        &self,
        target_kind: MobExternalDeliveryTargetKind,
    ) -> bool;

    async fn member_exists(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<bool, MobError>;

    /// Where a delivery to one member's identity stands before it is begun.
    /// The default states no fact: the delivery is begun and the send
    /// decides.
    async fn member_delivery_standing(
        &self,
        _mob_id: &MobId,
        _identity: &AgentIdentity,
    ) -> MemberDeliveryStanding {
        MemberDeliveryStanding::Begin
    }

    /// Where one member's identity stands for the probe that precedes a
    /// delivery, with a read that failed answered as its error. The default
    /// reads the roster alone, as the probe did before it read a standing: a
    /// member the roster holds may be begun, and for any other name the mob
    /// holds nothing.
    async fn member_standing(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<MemberDeliveryStanding, MobError> {
        Ok(if self.member_exists(mob_id, identity).await? {
            MemberDeliveryStanding::Begin
        } else {
            MemberDeliveryStanding::NoRecord {
                detail: format!("mob member not found: {identity}"),
            }
        })
    }

    async fn flow_exists(&self, mob_id: &MobId, flow_id: &FlowId) -> Result<bool, MobError>;

    async fn member_send(
        &self,
        mob_id: &MobId,
        identity: AgentIdentity,
        content: ContentInput,
        render_metadata: Option<RenderMetadata>,
        delivery_identity: MobExternalDeliveryIdentity,
    ) -> Result<(), MobError>;

    async fn run_flow(
        &self,
        mob_id: &MobId,
        flow_id: FlowId,
        params: serde_json::Value,
        delivery_identity: &MobExternalDeliveryIdentity,
    ) -> Result<RunId, MobError>;

    async fn flow_status(
        &self,
        mob_id: &MobId,
        run_id: RunId,
    ) -> Result<Option<MobRunStatus>, MobError>;

    async fn spawn_helper(
        &self,
        mob_id: &MobId,
        identity: AgentIdentity,
        prompt: String,
        options: HelperOptions,
    ) -> Result<(), MobError>;

    async fn fork_helper(
        &self,
        mob_id: &MobId,
        source_identity: &AgentIdentity,
        identity: AgentIdentity,
        prompt: String,
        fork_context: ForkContext,
        options: HelperOptions,
    ) -> Result<(), MobError>;

    /// Whether this runtime holds the mob `mob_id`, read from what it
    /// already knows: nothing is loaded and nothing is started. The default
    /// states no fact.
    async fn mob_holding(&self, _mob_id: &MobId) -> meerkat::surface::MobIdentityHolding {
        meerkat::surface::MobIdentityHolding::CannotSay
    }
}

#[async_trait]
impl ScheduleMobRuntime for MobMcpState {
    async fn begin_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryBeginOutcome, MobError> {
        self.mob_begin_external_delivery(intent).await
    }

    async fn complete_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobError> {
        self.mob_complete_external_delivery(intent, terminal).await
    }

    async fn complete_external_flow_realization(
        &self,
        intent: &MobExternalDeliveryIntent,
        run_id: RunId,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobError> {
        let handle = self.handle_for(&intent.mob_id).await?;
        handle
            .complete_external_flow_realization_for_run(intent, run_id)
            .await
    }

    async fn schedule_external_delivery_repair(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryRepairOutcome, MobError> {
        self.mob_schedule_external_delivery_repair(intent).await
    }

    async fn load_external_delivery(
        &self,
        mob_id: &MobId,
        idempotency_key: &str,
    ) -> Result<Option<MobExternalDeliveryRecord>, MobError> {
        self.handle_for(mob_id)
            .await?
            .load_external_delivery(idempotency_key)
            .await
    }

    fn supports_external_delivery_redrive(
        &self,
        target_kind: MobExternalDeliveryTargetKind,
    ) -> bool {
        match target_kind {
            // A stable input id only remains a dedupe proof across process
            // death when the member session ledger is itself durable.
            MobExternalDeliveryTargetKind::MemberSend => {
                self.session_service().supports_persistent_sessions()
            }
            // A flow's RunId is stable, but its pre-run target provisioner is
            // an embedder-owned effect with no delivery-identity/dedupe
            // contract. The RunId therefore cannot authorize replay of the
            // whole target boundary after an ambiguous Begin.
            MobExternalDeliveryTargetKind::Flow
            | MobExternalDeliveryTargetKind::SpawnHelper
            | MobExternalDeliveryTargetKind::ForkHelper => false,
            _ => false,
        }
    }

    async fn member_exists(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<bool, MobError> {
        Ok(self
            .handle_for(mob_id)
            .await?
            .get_member(identity)
            .await?
            .is_some())
    }

    async fn member_delivery_standing(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> MemberDeliveryStanding {
        MobMcpState::member_delivery_standing(self, mob_id, identity).await
    }

    async fn member_standing(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<MemberDeliveryStanding, MobError> {
        MobMcpState::member_standing(self, mob_id, identity).await
    }

    async fn flow_exists(&self, mob_id: &MobId, flow_id: &FlowId) -> Result<bool, MobError> {
        Ok(self
            .handle_for(mob_id)
            .await?
            .list_flows()
            .into_iter()
            .any(|candidate| candidate == *flow_id))
    }

    async fn member_send(
        &self,
        mob_id: &MobId,
        identity: AgentIdentity,
        content: ContentInput,
        render_metadata: Option<RenderMetadata>,
        delivery_identity: MobExternalDeliveryIdentity,
    ) -> Result<(), MobError> {
        self.mob_member_send_with_external_identity(
            mob_id,
            identity,
            content,
            HandlingMode::Queue,
            render_metadata,
            delivery_identity,
        )
        .await
        .map(|_| ())
    }

    async fn run_flow(
        &self,
        mob_id: &MobId,
        flow_id: FlowId,
        params: serde_json::Value,
        delivery_identity: &MobExternalDeliveryIdentity,
    ) -> Result<RunId, MobError> {
        self.mob_run_flow_with_external_identity(mob_id, flow_id, params, delivery_identity)
            .await
    }

    async fn flow_status(
        &self,
        mob_id: &MobId,
        run_id: RunId,
    ) -> Result<Option<MobRunStatus>, MobError> {
        Ok(self
            .mob_flow_status(mob_id, run_id)
            .await?
            .map(|run| run.status))
    }

    async fn spawn_helper(
        &self,
        mob_id: &MobId,
        identity: AgentIdentity,
        prompt: String,
        options: HelperOptions,
    ) -> Result<(), MobError> {
        // The handle's entry for a schedule's fire: the helper's seat record
        // says a schedule seated it.
        self.handle_for(mob_id)
            .await?
            .spawn_scheduled_helper(
                identity,
                prompt,
                options,
                "scheduled_spawn_helper_result",
                meerkat_mob::DEFAULT_BOUNDED_HELPER_RESULT_BYTES,
            )
            .await
            .map(|_| ())
            .map_err(|error| MobError::Internal(error.to_string()))
    }

    async fn fork_helper(
        &self,
        mob_id: &MobId,
        source_identity: &AgentIdentity,
        identity: AgentIdentity,
        prompt: String,
        fork_context: ForkContext,
        options: HelperOptions,
    ) -> Result<(), MobError> {
        self.handle_for(mob_id)
            .await?
            .fork_scheduled_helper(
                source_identity,
                identity,
                prompt,
                fork_context,
                options,
                "scheduled_fork_helper_result",
                meerkat_mob::DEFAULT_BOUNDED_HELPER_RESULT_BYTES,
            )
            .await
            .map(|_| ())
            .map_err(|error| MobError::Internal(error.to_string()))
    }

    async fn mob_holding(&self, mob_id: &MobId) -> meerkat::surface::MobIdentityHolding {
        MobMcpState::mob_holding(self, mob_id).await
    }
}

impl MobMcpState {
    /// Whether this host holds the mob `mob_id`, read from the hosted set's
    /// records as they stand. Nothing is loaded, restored or started: the
    /// census of the stores from before is not taken here, and a mob that
    /// is stored and not loaded stays so.
    ///
    /// A live record of the mob, loaded or not, running or stopped, says it
    /// is held; so does this host's own record that it destroyed the mob
    /// (a delivery is then asked, and answers for the mob). With neither,
    /// the mob is not held here only when the set says that no mob can
    /// still turn up that no record names; until then this host cannot
    /// say.
    pub(crate) async fn mob_holding(&self, mob_id: &MobId) -> meerkat::surface::MobIdentityHolding {
        use meerkat::surface::MobIdentityHolding::{CannotSay, HeldHere, NotHeldHere};
        // Read before the records: a mob that turns up between the two
        // reads is then answered as one this host cannot speak of yet.
        let all_mobs_known = self.hosted.all_mobs_known();
        let hosted = self.hosted.read().await;
        if hosted.knows(mob_id) || hosted.destroyed_here(mob_id) {
            HeldHere
        } else if all_mobs_known {
            NotHeldHere
        } else {
            CannotSay
        }
    }
}

/// Reusable schedule-to-mob delivery adapter for surfaces backed by `MobMcpState`.
///
/// Scheduled mob targets remain identity-first: member bindings are resolved as
/// `(mob_id, AgentIdentity)` by the mob runtime at probe/delivery time.
pub struct MobMcpScheduleHost {
    runtime: Arc<dyn ScheduleMobRuntime>,
}

impl MobMcpScheduleHost {
    pub fn new(state: Arc<MobMcpState>) -> Self {
        Self { runtime: state }
    }

    #[cfg(test)]
    pub(crate) fn from_runtime(runtime: Arc<dyn ScheduleMobRuntime>) -> Self {
        Self { runtime }
    }

    /// Whether `mob_id` holds a durable external-delivery record of
    /// `idempotency_key`, read without beginning a delivery: the proof an
    /// unproven late redelivery needs before it goes down the ordinary
    /// delivery path, which answers from that record. A record that cannot
    /// be read leaves the occurrence reclaimable.
    async fn late_redelivery_is_recorded(
        &self,
        mob_id: &MobId,
        idempotency_key: &str,
    ) -> Result<bool, ScheduleDomainError> {
        self.runtime
            .load_external_delivery(mob_id, idempotency_key)
            .await
            .map(|record| record.is_some())
            .map_err(|error| ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!(
                    "durable mob external-delivery record is unavailable for a late redelivery: {error}"
                ),
            })
    }
}

#[async_trait]
impl SurfaceScheduleMobHost for MobMcpScheduleHost {
    async fn probe_mob_target(
        &self,
        binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        let mob_id = MobId::from(mob_binding_mob_id(binding));

        match binding {
            MobTargetBinding::Member { member_id, .. } => {
                let identity = AgentIdentity::from(member_id.as_str());
                match self.runtime.member_exists(&mob_id, &identity).await {
                    Ok(true) => Ok(TargetProbeOutcome::Ready),
                    Ok(false) => Ok(TargetProbeOutcome::Missing {
                        detail: Some(format!("mob member not found: {member_id}")),
                    }),
                    Err(error) => mob_probe_error_outcome(error),
                }
            }
            MobTargetBinding::Flow { flow_id, .. } => {
                let flow_id = FlowId::from(flow_id.as_str());
                match self.runtime.flow_exists(&mob_id, &flow_id).await {
                    Ok(true) => Ok(TargetProbeOutcome::Ready),
                    Ok(false) => Ok(TargetProbeOutcome::Missing {
                        detail: Some(format!("mob flow not found: {flow_id}")),
                    }),
                    Err(error) => mob_probe_error_outcome(error),
                }
            }
            MobTargetBinding::SpawnHelper { member_id, .. } => {
                let identity = AgentIdentity::from(member_id.as_str());
                match self.runtime.member_exists(&mob_id, &identity).await {
                    Ok(true) => Ok(TargetProbeOutcome::Busy {
                        detail: Some(format!("mob member already exists: {member_id}")),
                    }),
                    Ok(false) => Ok(TargetProbeOutcome::Ready),
                    Err(error) => mob_probe_error_outcome(error),
                }
            }
            MobTargetBinding::ForkHelper {
                source_member_id,
                member_id,
                ..
            } => {
                let source = AgentIdentity::from(source_member_id.as_str());
                match self.runtime.member_exists(&mob_id, &source).await {
                    Ok(true) => {}
                    Ok(false) => {
                        return Ok(TargetProbeOutcome::Missing {
                            detail: Some(format!(
                                "mob source member not found: {source_member_id}"
                            )),
                        });
                    }
                    Err(error) => return mob_probe_error_outcome(error),
                }

                let target = AgentIdentity::from(member_id.as_str());
                match self.runtime.member_exists(&mob_id, &target).await {
                    Ok(true) => Ok(TargetProbeOutcome::Busy {
                        detail: Some(format!("mob member already exists: {member_id}")),
                    }),
                    Ok(false) => Ok(TargetProbeOutcome::Ready),
                    Err(error) => mob_probe_error_outcome(error),
                }
            }
        }
    }

    /// An unproven late redelivery answers from the durable external-delivery
    /// record of its stable identity: an existing record goes down the
    /// ordinary paths, which answer from it without a second effect; no
    /// record means the mob never admitted the delivery, and nothing is
    /// delivered or recorded. An admitted one replays as before.
    async fn deliver_existing_mob_target(
        &self,
        occurrence: &Occurrence,
        schedule_identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
        existing: ExistingDelivery,
    ) -> Result<ExistingDeliveryAnswer, ScheduleDomainError> {
        if existing != ExistingDelivery::Admitted
            && !self
                .late_redelivery_is_recorded(
                    &MobId::from(mob_binding_mob_id(binding)),
                    &schedule_identity.idempotency_key,
                )
                .await?
        {
            return Ok(ExistingDeliveryAnswer::NotAdmittedPastDeadline);
        }
        self.deliver_mob_target(occurrence, schedule_identity, binding)
            .await
            .map(ExistingDeliveryAnswer::Dispatch)
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        schedule_identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        let mob_id = MobId::from(mob_binding_mob_id(binding));
        validate_mob_delivery_binding(binding)?;
        let target_kind = match binding {
            MobTargetBinding::Member { .. } => MobExternalDeliveryTargetKind::MemberSend,
            MobTargetBinding::Flow { .. } => MobExternalDeliveryTargetKind::Flow,
            MobTargetBinding::SpawnHelper { .. } => MobExternalDeliveryTargetKind::SpawnHelper,
            MobTargetBinding::ForkHelper { .. } => MobExternalDeliveryTargetKind::ForkHelper,
        };
        let (delivery_identity, delivery_intent) = mob_delivery_intent(
            mob_id.clone(),
            schedule_identity,
            target_kind,
            binding
                .stable_key()
                .map_err(ScheduleDomainError::InvalidSchedule)?,
        )?;
        let (admission_outcome, repair_state) = match self
            .runtime
            .begin_external_delivery(&delivery_intent)
            .await
            .map_err(|error| ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!(
                    "durable mob external-delivery Begin is unavailable before target effect: {error}"
                ),
            })?
        {
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal) => {
                return Ok(dispatch_for_external_terminal(
                    occurrence,
                    schedule_identity,
                    terminal,
                    ScheduleAdmissionOutcome::Deduplicated,
                ));
            }
            MobExternalDeliveryBeginOutcome::ExistingBegun { repair }
                if !self
                    .runtime
                    .supports_external_delivery_redrive(target_kind) =>
            {
                return Ok(repair_refused_external_delivery_dispatch(
                    occurrence,
                    schedule_identity,
                    Arc::clone(&self.runtime),
                    delivery_intent,
                    target_kind,
                    repair,
                ));
            }
            MobExternalDeliveryBeginOutcome::ExistingRealizing { run_id, .. }
                if target_kind == MobExternalDeliveryTargetKind::Flow =>
            {
                self.runtime
                    .complete_external_flow_realization(&delivery_intent, run_id)
                    .await
                    .map_err(|error| ScheduleDomainError::DeliveryRepairDeferred {
                        detail: format!(
                            "realizing schedule Flow delivery is not yet recoverably complete: {error}"
                        ),
                    })?;
                return Ok(dispatch_for_external_terminal(
                    occurrence,
                    schedule_identity,
                    MobExternalDeliveryTerminal::Completed,
                    ScheduleAdmissionOutcome::Deduplicated,
                ));
            }
            MobExternalDeliveryBeginOutcome::ExistingRealizing { .. } => {
                return Err(ScheduleDomainError::DeliveryRepairDeferred {
                    detail: format!(
                        "non-Flow schedule target unexpectedly crossed the realization fence: {target_kind:?}"
                    ),
                });
            }
            MobExternalDeliveryBeginOutcome::Begun => {
                (ScheduleAdmissionOutcome::Accepted, None)
            }
            MobExternalDeliveryBeginOutcome::ExistingBegun { repair } => (
                ScheduleAdmissionOutcome::Deduplicated,
                Some(repair),
            ),
        };

        match binding {
            MobTargetBinding::Member {
                member_id,
                action:
                    ScheduledMobAction::Send {
                        content,
                        render_metadata,
                    },
                ..
            } => {
                let runtime = Arc::clone(&self.runtime);
                let effect_runtime = Arc::clone(&runtime);
                let repair_runtime = Arc::clone(&runtime);
                let effect_intent = delivery_intent.clone();
                let mob_id = mob_id.clone();
                let member_id = AgentIdentity::from(member_id.as_str());
                let content = content.clone();
                let render_metadata = render_metadata.clone();
                let delivery_identity = delivery_identity.clone();
                Ok(async_completion_dispatch_with_admission_outcome(
                    occurrence,
                    Some(schedule_identity.correlation_id.clone()),
                    admission_outcome,
                    durable_external_delivery_completion(
                        runtime,
                        delivery_intent,
                        repair_state,
                        Box::pin(async move {
                            wait_external_delivery_repair_deadline(repair_state).await?;
                            match effect_runtime
                                .member_send(
                                    &mob_id,
                                    member_id,
                                    content,
                                    render_metadata,
                                    delivery_identity,
                                )
                                .await
                            {
                                Ok(()) => Ok(DeliveryTerminal::completed(None)),
                                Err(error) => {
                                    defer_external_delivery_after_target_error(
                                        repair_runtime,
                                        &effect_intent,
                                        repair_state,
                                        error,
                                    )
                                    .await
                                }
                            }
                        }),
                    ),
                ))
            }
            MobTargetBinding::Flow {
                flow_id, params, ..
            } => {
                let params: serde_json::Value =
                    serde_json::from_str(params.get()).map_err(|error| {
                        ScheduleDomainError::InvalidSchedule(format!(
                            "invalid mob flow params: {error}"
                        ))
                    })?;
                let flow_id = FlowId::from(flow_id.as_str());
                let runtime = Arc::clone(&self.runtime);
                let effect_runtime = Arc::clone(&runtime);
                let repair_runtime = Arc::clone(&runtime);
                let effect_intent = delivery_intent.clone();
                let mob_id = mob_id.clone();
                let delivery_identity = delivery_identity.clone();
                Ok(async_completion_dispatch_with_admission_outcome(
                    occurrence,
                    Some(schedule_identity.correlation_id.clone()),
                    admission_outcome,
                    durable_external_delivery_completion(
                        runtime,
                        delivery_intent,
                        repair_state,
                        Box::pin(async move {
                            wait_external_delivery_repair_deadline(repair_state).await?;
                            let run_id = match effect_runtime
                                .run_flow(&mob_id, flow_id, params, &delivery_identity)
                                .await
                            {
                                Ok(run_id) => run_id,
                                Err(error) => {
                                    return defer_external_delivery_after_target_error(
                                        repair_runtime,
                                        &effect_intent,
                                        repair_state,
                                        error,
                                    )
                                    .await;
                                }
                            };
                            mob_flow_completion_future(effect_runtime, mob_id, run_id).await
                        }),
                    ),
                ))
            }
            MobTargetBinding::SpawnHelper {
                member_id,
                prompt,
                options,
                ..
            } => {
                let identity = AgentIdentity::from(member_id.as_str());
                let helper_options = helper_options_from_spec(options)?;
                let prompt = prompt.clone();
                let runtime = Arc::clone(&self.runtime);
                let effect_runtime = Arc::clone(&runtime);
                Ok(async_completion_dispatch_with_admission_outcome(
                    occurrence,
                    Some(schedule_identity.correlation_id.clone()),
                    admission_outcome,
                    durable_external_delivery_completion(
                        runtime,
                        delivery_intent,
                        repair_state,
                        Box::pin(async move {
                            match effect_runtime
                                .spawn_helper(&mob_id, identity, prompt, helper_options)
                                .await
                            {
                                Ok(()) => Ok(DeliveryTerminal::completed(None)),
                                Err(error) => Ok(mob_delivery_failed_terminal(error)),
                            }
                        }),
                    ),
                ))
            }
            MobTargetBinding::ForkHelper {
                source_member_id,
                member_id,
                prompt,
                fork_context,
                options,
                ..
            } => {
                let source_identity = AgentIdentity::from(source_member_id.as_str());
                let identity = AgentIdentity::from(member_id.as_str());
                let helper_options = helper_options_from_spec(options)?;
                let fork_context = fork_context_from_spec(fork_context);
                let prompt = prompt.clone();
                let runtime = Arc::clone(&self.runtime);
                let effect_runtime = Arc::clone(&runtime);
                Ok(async_completion_dispatch_with_admission_outcome(
                    occurrence,
                    Some(schedule_identity.correlation_id.clone()),
                    admission_outcome,
                    durable_external_delivery_completion(
                        runtime,
                        delivery_intent,
                        repair_state,
                        Box::pin(async move {
                            match effect_runtime
                                .fork_helper(
                                    &mob_id,
                                    &source_identity,
                                    identity,
                                    prompt,
                                    fork_context,
                                    helper_options,
                                )
                                .await
                            {
                                Ok(()) => Ok(DeliveryTerminal::completed(None)),
                                Err(error) => Ok(mob_delivery_failed_terminal(error)),
                            }
                        }),
                    ),
                ))
            }
        }
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        let Some(identity) = parse_mob_member_schedule_identity(binding.identity()) else {
            return Ok(None);
        };
        let mob_id = MobId::from(identity.mob_id.as_str());
        let member = AgentIdentity::from(identity.member.as_str());
        // The probe reads the standing the delivery reads. A member that can
        // take a prompt is ready. So is one that exists and takes none now
        // (its mob is stopped, it is retiring, unseated, between the
        // retirement and the spawn of a respawn, or held under a name this
        // build cannot read): its delivery is deferred
        // on that same standing with nothing begun, and the occurrence stays
        // claimable. The probe has no other answer that keeps it: a missing
        // target is ended by the missing-target policy, a busy one by the
        // overlap policy.
        match self.runtime.member_standing(&mob_id, &member).await {
            Ok(MemberDeliveryStanding::Begin | MemberDeliveryStanding::NotNow { .. }) => {
                Ok(Some(TargetProbeOutcome::Ready))
            }
            // Missing on a positive fact: the member's life ended, or the
            // identity is archived (an operator's record that it takes no
            // prompt until it is unarchived; the probe of an occurrence due
            // after its unarchive is answered ready, and its delivery is
            // deferred while the identity has no member seated). And missing
            // as before for a name the mob holds nothing for.
            Ok(
                MemberDeliveryStanding::IdentityEnded { detail }
                | MemberDeliveryStanding::Archived { detail }
                | MemberDeliveryStanding::NoRecord { detail },
            ) => Ok(Some(TargetProbeOutcome::Missing {
                detail: Some(detail),
            })),
            // A mob this host does not hold probes as before: the answer of
            // the failed lookup.
            Ok(MemberDeliveryStanding::NotThisHosts) => {
                mob_probe_error_outcome(MobError::MobNotFound(mob_id)).map(Some)
            }
            Err(error) => mob_probe_error_outcome(error).map(Some),
        }
    }

    /// Deliver a prompt to a member's identity as external work under the
    /// mob's durable external-delivery record of the delivery's key.
    ///
    /// A delivery the mob already holds a record of is answered from that
    /// record, as before. A new one is begun only for a member that can
    /// take it (`MemberDeliveryStanding`), read before anything is
    /// recorded: a member whose life ended fails for a missing target, and
    /// a member that takes no delivery now (its mob is stopped, it is
    /// ending, or a respawn holds its successor owed) is answered deferred,
    /// with nothing begun, so the same key can be delivered when it can.
    ///
    /// A member of a mob this host does not hold, and has no record of
    /// having destroyed, is answered as before: the begin of the mob's
    /// delivery record fails and the delivery is deferred, with nothing
    /// begun. That this host does not hold the mob is no fact about the
    /// member: it cannot tell a mob no host holds from one another process
    /// holds, so the delivery is neither ended nor handed to another host.
    async fn deliver_identity_target(
        &self,
        occurrence: &Occurrence,
        schedule_identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        let Some(identity) = parse_mob_member_schedule_identity(binding.identity()) else {
            return Ok(None);
        };
        let mob_id = MobId::from(identity.mob_id.as_str());
        let member = AgentIdentity::from(identity.member.as_str());
        let standing = self
            .runtime
            .member_delivery_standing(&mob_id, &member)
            .await;
        let ScheduledSessionAction::Prompt {
            prompt,
            system_prompt,
            render_metadata,
            skill_refs,
            additional_instructions,
        } = binding.action()
        else {
            return Ok(Some(immediate_delivery_failure(
                occurrence,
                "scheduled mob-member identity targets only support prompt actions".to_string(),
                DeliveryFailureReason::RuntimeRejected,
                Some(schedule_identity.correlation_id.clone()),
                None,
            )));
        };
        if system_prompt.is_some() || !skill_refs.is_empty() || !additional_instructions.is_empty()
        {
            return Ok(Some(immediate_delivery_failure(
                occurrence,
                "scheduled mob-member identity targets do not support session-only prompt overrides"
                    .to_string(),
                DeliveryFailureReason::RuntimeRejected,
                Some(schedule_identity.correlation_id.clone()),
                None,
            )));
        }
        // A delivery the mob holds a record of goes on and is answered from
        // that record. A record that cannot be read goes on too: the begin
        // answers for itself. Only a delivery with no record is held to the
        // member's standing, before anything is recorded. A mob this host
        // does not hold now has no record to answer from: its delivery is
        // held to the standing too, which ends it for a mob this host
        // destroyed and otherwise leaves it to the begin.
        let recorded = !matches!(
            self.runtime
                .load_external_delivery(&mob_id, &schedule_identity.idempotency_key)
                .await,
            Ok(None) | Err(MobError::MobNotFound(_))
        );
        if !recorded {
            match standing {
                // A mob this host does not hold goes on as a member that can
                // be begun does: the begin answers for itself, and for a mob
                // that is not here it answers deferred, as before.
                MemberDeliveryStanding::Begin | MemberDeliveryStanding::NotThisHosts => {}
                MemberDeliveryStanding::IdentityEnded { detail } => {
                    return Ok(Some(immediate_delivery_failure(
                        occurrence,
                        detail,
                        DeliveryFailureReason::TargetMissing,
                        Some(schedule_identity.correlation_id.clone()),
                        None,
                    )));
                }
                MemberDeliveryStanding::NotNow { detail } => {
                    return Err(ScheduleDomainError::DeliveryRepairDeferred { detail });
                }
                // An archived identity is not gone: a delivery that reaches
                // it is deferred with nothing begun, never ended as a
                // missing target.
                MemberDeliveryStanding::Archived { .. } => {
                    return Err(ScheduleDomainError::DeliveryRepairDeferred {
                        detail: format!(
                            "identity {member} of mob {mob_id} is archived and takes no prompt until it is unarchived"
                        ),
                    });
                }
                // Nothing says a member of that name ended: unknown stays
                // deferred, never ended as a missing target.
                MemberDeliveryStanding::NoRecord { detail } => {
                    return Err(ScheduleDomainError::DeliveryRepairDeferred {
                        detail: format!("{detail}, and nothing says its life ended"),
                    });
                }
            }
        }
        let (delivery_identity, delivery_intent) = mob_delivery_intent(
            mob_id.clone(),
            schedule_identity,
            MobExternalDeliveryTargetKind::MemberSend,
            binding
                .stable_key()
                .map_err(ScheduleDomainError::InvalidSchedule)?,
        )?;
        let (admission_outcome, repair_state) = match self
            .runtime
            .begin_external_delivery(&delivery_intent)
            .await
            .map_err(|error| ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!(
                    "durable mob external-delivery Begin is unavailable before target effect: {error}"
                ),
            })?
        {
            MobExternalDeliveryBeginOutcome::Begun => {
                (ScheduleAdmissionOutcome::Accepted, None)
            }
            MobExternalDeliveryBeginOutcome::ExistingBegun { repair }
                if self
                    .runtime
                    .supports_external_delivery_redrive(
                        MobExternalDeliveryTargetKind::MemberSend,
                    ) =>
            {
                (
                    ScheduleAdmissionOutcome::Deduplicated,
                    Some(repair),
                )
            }
            MobExternalDeliveryBeginOutcome::ExistingBegun { repair } => {
                return Ok(Some(repair_refused_external_delivery_dispatch(
                    occurrence,
                    schedule_identity,
                    Arc::clone(&self.runtime),
                    delivery_intent,
                    MobExternalDeliveryTargetKind::MemberSend,
                    repair,
                )));
            }
            MobExternalDeliveryBeginOutcome::ExistingRealizing { .. } => {
                return Err(ScheduleDomainError::DeliveryRepairDeferred {
                    detail: "member schedule target unexpectedly crossed the Flow realization fence"
                        .to_string(),
                });
            }
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal) => {
                return Ok(Some(dispatch_for_external_terminal(
                    occurrence,
                    schedule_identity,
                    terminal,
                    ScheduleAdmissionOutcome::Deduplicated,
                )));
            }
        };
        let runtime = Arc::clone(&self.runtime);
        let effect_runtime = Arc::clone(&runtime);
        let repair_runtime = Arc::clone(&runtime);
        let effect_intent = delivery_intent.clone();
        let prompt = prompt.clone();
        let render_metadata = render_metadata.clone();
        Ok(Some(async_completion_dispatch_with_admission_outcome(
            occurrence,
            Some(schedule_identity.correlation_id.clone()),
            admission_outcome,
            durable_external_delivery_completion(
                runtime,
                delivery_intent,
                repair_state,
                Box::pin(async move {
                    wait_external_delivery_repair_deadline(repair_state).await?;
                    match effect_runtime
                        .member_send(&mob_id, member, prompt, render_metadata, delivery_identity)
                        .await
                    {
                        Ok(()) => Ok(DeliveryTerminal::completed(None)),
                        Err(error) => {
                            defer_external_delivery_after_target_error(
                                repair_runtime,
                                &effect_intent,
                                repair_state,
                                error,
                            )
                            .await
                        }
                    }
                }),
            ),
        )))
    }

    /// The same for a mob member's stable identity: an unproven late
    /// redelivery answers from the durable external-delivery record that
    /// [`Self::deliver_identity_target`] begins under the same stable
    /// identity. A record goes down that ordinary path, which answers from
    /// it without a second effect; no record means the mob never admitted
    /// the delivery, and nothing is delivered or recorded. An admitted one,
    /// and an identity this host does not own, answer as the trait's
    /// default does.
    async fn deliver_existing_identity_target(
        &self,
        occurrence: &Occurrence,
        schedule_identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
        existing: ExistingDelivery,
    ) -> Result<Option<ExistingDeliveryAnswer>, ScheduleDomainError> {
        let Some(member_identity) = parse_mob_member_schedule_identity(binding.identity()) else {
            return Ok(None);
        };
        if existing != ExistingDelivery::Admitted
            && !self
                .late_redelivery_is_recorded(
                    &MobId::from(member_identity.mob_id.as_str()),
                    &schedule_identity.idempotency_key,
                )
                .await?
        {
            return Ok(Some(ExistingDeliveryAnswer::NotAdmittedPastDeadline));
        }
        Ok(self
            .deliver_identity_target(occurrence, schedule_identity, binding)
            .await?
            .map(ExistingDeliveryAnswer::Dispatch))
    }

    /// Whether this host holds the mob of the member `binding` names, from
    /// the hosted set's records as they stand: a live record of the mob,
    /// loaded or not, or this host's own record that it destroyed it, says
    /// it is held. Nothing is loaded and nothing is started. An identity
    /// that is no mob member's is not this host's to speak of.
    async fn identity_holding(
        &self,
        binding: &IdentityTargetBinding,
    ) -> meerkat::surface::MobIdentityHolding {
        let Some(identity) = parse_mob_member_schedule_identity(binding.identity()) else {
            return meerkat::surface::MobIdentityHolding::CannotSay;
        };
        self.runtime
            .mob_holding(&MobId::from(identity.mob_id.as_str()))
            .await
    }
}

fn mob_delivery_intent(
    mob_id: MobId,
    schedule_identity: &ScheduleDeliveryIdentity,
    target_kind: MobExternalDeliveryTargetKind,
    canonical_action: String,
) -> Result<(MobExternalDeliveryIdentity, MobExternalDeliveryIntent), ScheduleDomainError> {
    let identity = MobExternalDeliveryIdentity::new(
        schedule_identity.idempotency_key.clone(),
        schedule_identity.correlation_id.clone(),
    )
    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
    let intent = MobExternalDeliveryIntent::new(
        mob_id,
        identity.clone(),
        target_kind,
        canonical_action.as_bytes(),
    )
    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
    Ok((identity, intent))
}

fn dispatch_for_external_terminal(
    occurrence: &Occurrence,
    schedule_identity: &ScheduleDeliveryIdentity,
    terminal: MobExternalDeliveryTerminal,
    admission_outcome: ScheduleAdmissionOutcome,
) -> DeliveryDispatch {
    match terminal {
        MobExternalDeliveryTerminal::Completed => {
            immediate_completed_dispatch_with_admission_outcome(
                occurrence,
                Some(schedule_identity.correlation_id.clone()),
                admission_outcome,
            )
        }
        MobExternalDeliveryTerminal::Failed {
            failure_class,
            detail,
        } => external_delivery_failure_dispatch(
            occurrence,
            detail,
            delivery_failure_reason_for_class(failure_class),
            schedule_identity,
            admission_outcome,
        ),
    }
}

fn external_delivery_failure_dispatch(
    occurrence: &Occurrence,
    detail: String,
    failure_reason: DeliveryFailureReason,
    schedule_identity: &ScheduleDeliveryIdentity,
    admission_outcome: ScheduleAdmissionOutcome,
) -> DeliveryDispatch {
    let detail = meerkat_core::panic_payload::panic_safe_detail(&detail);
    async_completion_dispatch_with_admission_outcome(
        occurrence,
        Some(schedule_identity.correlation_id.clone()),
        admission_outcome,
        Box::pin(async move { Ok(DeliveryTerminal::delivery_failed(detail, failure_reason)) }),
    )
}

const EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS: u32 = 8;

fn external_delivery_terminal_commit_dispatch(
    occurrence: &Occurrence,
    schedule_identity: &ScheduleDeliveryIdentity,
    admission_outcome: ScheduleAdmissionOutcome,
    runtime: Arc<dyn ScheduleMobRuntime>,
    intent: MobExternalDeliveryIntent,
    repair: Option<MobExternalDeliveryRepairState>,
    terminal: MobExternalDeliveryTerminal,
) -> DeliveryDispatch {
    async_completion_dispatch_with_admission_outcome(
        occurrence,
        Some(schedule_identity.correlation_id.clone()),
        admission_outcome,
        Box::pin(async move {
            let durable =
                commit_external_delivery_terminal_with_repair(runtime, &intent, terminal, repair)
                    .await?;
            Ok(delivery_terminal_from_external_terminal(durable))
        }),
    )
}

fn repair_refused_external_delivery_dispatch(
    occurrence: &Occurrence,
    schedule_identity: &ScheduleDeliveryIdentity,
    runtime: Arc<dyn ScheduleMobRuntime>,
    intent: MobExternalDeliveryIntent,
    target_kind: MobExternalDeliveryTargetKind,
    repair: MobExternalDeliveryRepairState,
) -> DeliveryDispatch {
    let terminal = MobExternalDeliveryTerminal::failed_with_class(
        MobFailureClass::RuntimeRejected,
        format!(
            "repair_refused: durable external-delivery Begin for {target_kind:?} has no terminal, and this target contract does not authorize same-ID re-execution"
        ),
    );
    external_delivery_terminal_commit_dispatch(
        occurrence,
        schedule_identity,
        ScheduleAdmissionOutcome::Deduplicated,
        runtime,
        intent,
        Some(repair),
        terminal,
    )
}

async fn defer_external_delivery_after_target_error(
    runtime: Arc<dyn ScheduleMobRuntime>,
    intent: &MobExternalDeliveryIntent,
    prior_repair: Option<MobExternalDeliveryRepairState>,
    error: MobError,
) -> Result<DeliveryTerminal, ScheduleDomainError> {
    match runtime.schedule_external_delivery_repair(intent).await {
        Ok(MobExternalDeliveryRepairOutcome::ExistingTerminal(terminal)) => {
            Ok(delivery_terminal_from_external_terminal(terminal))
        }
        Ok(MobExternalDeliveryRepairOutcome::Scheduled(repair)) => {
            Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: format!(
                    "target admission remained ambiguous ({error}); durable repair advanced from attempt {} to {} with retry deadline {}",
                    prior_repair.map_or(0, |state| state.attempt),
                    repair.attempt,
                    repair.retry_not_before_ms,
                ),
            })
        }
        Err(repair_error) => Err(ScheduleDomainError::DeliveryRepairDeferred {
            detail: format!(
                "target admission remained ambiguous ({error}); durable repair scheduling failed ({repair_error})"
            ),
        }),
    }
}

async fn wait_external_delivery_repair_deadline(
    repair: Option<MobExternalDeliveryRepairState>,
) -> Result<(), ScheduleDomainError> {
    let Some(repair) = repair else {
        return Ok(());
    };
    let delay_ms = repair.retry_delay_ms(external_delivery_now_ms()?);
    if delay_ms > 0 {
        sleep(Duration::from_millis(delay_ms)).await;
    }
    Ok(())
}

fn durable_external_delivery_completion(
    runtime: Arc<dyn ScheduleMobRuntime>,
    intent: MobExternalDeliveryIntent,
    repair: Option<MobExternalDeliveryRepairState>,
    completion: DeliveryCompletion,
) -> DeliveryCompletion {
    Box::pin(async move {
        let terminal = completion.await?;
        let durable_terminal = external_terminal_from_delivery_terminal(&terminal);
        let durable = commit_external_delivery_terminal_with_repair(
            runtime,
            &intent,
            durable_terminal,
            repair,
        )
        .await?;
        Ok(delivery_terminal_from_external_terminal(durable))
    })
}

async fn commit_external_delivery_terminal_with_repair(
    runtime: Arc<dyn ScheduleMobRuntime>,
    intent: &MobExternalDeliveryIntent,
    terminal: MobExternalDeliveryTerminal,
    mut repair: Option<MobExternalDeliveryRepairState>,
) -> Result<MobExternalDeliveryTerminal, ScheduleDomainError> {
    for live_attempt in 1..=EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS {
        if let Some(state) = repair {
            let now_ms = external_delivery_now_ms()?;
            let delay_ms = state.retry_delay_ms(now_ms);
            if delay_ms > 0 {
                sleep(Duration::from_millis(delay_ms)).await;
            }
        }
        match runtime.complete_external_delivery(intent, &terminal).await {
            Ok(_) => return Ok(terminal),
            Err(commit_error) => {
                let scheduled = match runtime.schedule_external_delivery_repair(intent).await {
                    Ok(outcome) => outcome,
                    Err(repair_error) => {
                        return Err(ScheduleDomainError::DeliveryRepairDeferred {
                            detail: format!(
                                "terminal commit failed ({commit_error}); durable repair scheduling also failed ({repair_error})"
                            ),
                        });
                    }
                };
                match scheduled {
                    MobExternalDeliveryRepairOutcome::ExistingTerminal(existing) => {
                        return Ok(existing);
                    }
                    MobExternalDeliveryRepairOutcome::Scheduled(next) => {
                        tracing::warn!(
                            mob_id = %intent.mob_id,
                            idempotency_key = %intent.identity.idempotency_key,
                            live_attempt,
                            durable_repair_attempt = next.attempt,
                            retry_not_before_ms = next.retry_not_before_ms,
                            error = %commit_error,
                            "mob external-delivery terminal commit failed; durable repair deadline advanced"
                        );
                        repair = Some(next);
                    }
                }
                if live_attempt == EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS {
                    return Err(ScheduleDomainError::DeliveryRepairDeferred {
                        detail: format!(
                            "mob external-delivery terminal remained uncommitted after {live_attempt} bounded live attempts; durable repair attempt {} is reclaimable at/after {}",
                            repair.map_or(0, |state| state.attempt),
                            repair.map_or(0, |state| state.retry_not_before_ms),
                        ),
                    });
                }
            }
        }
    }
    unreachable!("non-empty bounded terminal repair loop")
}

fn external_delivery_now_ms() -> Result<u64, ScheduleDomainError> {
    std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .map_err(|error| {
            ScheduleDomainError::Internal(format!("external-delivery repair clock failed: {error}"))
        })
}

fn delivery_terminal_from_external_terminal(
    terminal: MobExternalDeliveryTerminal,
) -> DeliveryTerminal {
    match terminal {
        MobExternalDeliveryTerminal::Completed => DeliveryTerminal::completed(None),
        MobExternalDeliveryTerminal::Failed {
            failure_class,
            detail,
        } => DeliveryTerminal::delivery_failed(
            detail,
            delivery_failure_reason_for_class(failure_class),
        ),
    }
}

fn external_terminal_from_delivery_terminal(
    terminal: &DeliveryTerminal,
) -> MobExternalDeliveryTerminal {
    match terminal.delivery_failure_reason {
        None => MobExternalDeliveryTerminal::Completed,
        Some(reason) => MobExternalDeliveryTerminal::failed_with_class(
            mob_failure_class_for_delivery_reason(reason),
            terminal
                .detail
                .as_deref()
                .unwrap_or("mob delivery failed without detail"),
        ),
    }
}

fn mob_binding_mob_id(binding: &MobTargetBinding) -> &str {
    match binding {
        MobTargetBinding::Member { mob_id, .. }
        | MobTargetBinding::Flow { mob_id, .. }
        | MobTargetBinding::SpawnHelper { mob_id, .. }
        | MobTargetBinding::ForkHelper { mob_id, .. } => mob_id,
    }
}

fn validate_mob_delivery_binding(binding: &MobTargetBinding) -> Result<(), ScheduleDomainError> {
    match binding {
        MobTargetBinding::Member { .. } => Ok(()),
        MobTargetBinding::Flow { params, .. } => {
            serde_json::from_str::<serde_json::Value>(params.get())
                .map(|_| ())
                .map_err(|error| {
                    ScheduleDomainError::InvalidSchedule(format!(
                        "invalid mob flow params: {error}"
                    ))
                })
        }
        MobTargetBinding::SpawnHelper { options, .. } => {
            helper_options_from_spec(options).map(|_| ())
        }
        MobTargetBinding::ForkHelper {
            fork_context,
            options,
            ..
        } => {
            let _ = fork_context_from_spec(fork_context);
            helper_options_from_spec(options).map(|_| ())
        }
    }
}

fn helper_options_from_spec(
    spec: &HelperOptionsSpec,
) -> Result<HelperOptions, ScheduleDomainError> {
    // A schedule stored before create-time validation refused the combination
    // is refused here, before any delivery is admitted or helper spawned.
    spec.validate_bounded_runtime_mode()
        .map_err(ScheduleDomainError::InvalidSchedule)?;
    let mut options = HelperOptions::default();
    options.role_name = spec.role_name.clone().map(Into::into);
    if spec.resolved_spawn_snapshot.is_some() {
        return Err(ScheduleDomainError::InvalidSchedule(
            "scheduled mob helper resolved spawn snapshots are compatibility mirrors and cannot authorize inherited tool visibility without a live generated parent authority"
                .to_string(),
        ));
    }
    if let Some(tooling) = &spec.tooling {
        match tooling {
            ScheduleSpawnTooling::InheritParent { .. } | ScheduleSpawnTooling::Minimal
                if spec.resolved_spawn_snapshot.is_none() =>
            {
                return Err(ScheduleDomainError::InvalidSchedule(
                    "scheduled mob helper tooling requires a pre-resolved spawn snapshot"
                        .to_string(),
                ));
            }
            ScheduleSpawnTooling::Profile {
                name,
                allow_overlay,
                deny_overlay,
            } => {
                if options.role_name.is_none() {
                    options.role_name = Some(name.clone().into());
                }
                if spec.resolved_spawn_snapshot.is_none()
                    && (allow_overlay.is_some() || deny_overlay.is_some())
                {
                    return Err(ScheduleDomainError::InvalidSchedule(
                        "scheduled mob helper profile tooling overlays require a pre-resolved spawn snapshot"
                            .to_string(),
                    ));
                }
            }
            _ => {}
        }
    }
    options.runtime_mode = spec.runtime_mode.map(|mode| match mode {
        ScheduledMobRuntimeMode::AutonomousHost => meerkat_mob::MobRuntimeMode::AutonomousHost,
        ScheduledMobRuntimeMode::TurnDriven => meerkat_mob::MobRuntimeMode::TurnDriven,
    });
    options.backend = spec.backend.map(|backend| match backend {
        ScheduledMobBackendKind::Session => MobBackendKind::Session,
        ScheduledMobBackendKind::External => MobBackendKind::External,
    });
    options.tool_access_policy = spec.tool_access_policy.clone();
    Ok(options)
}

fn fork_context_from_spec(spec: &ForkContextSpec) -> ForkContext {
    match spec {
        ForkContextSpec::FullHistory => ForkContext::FullHistory,
        ForkContextSpec::LastMessages { count } => ForkContext::LastMessages { count: *count },
    }
}

fn mob_delivery_failed_terminal(error: MobError) -> DeliveryTerminal {
    let failure_reason = delivery_failure_reason_for(&error);
    DeliveryTerminal::delivery_failed(
        meerkat_core::panic_payload::panic_safe_detail(&error.to_string()),
        failure_reason,
    )
}

fn mob_probe_error_outcome(error: MobError) -> Result<TargetProbeOutcome, ScheduleDomainError> {
    if error.is_missing_target() {
        Ok(TargetProbeOutcome::Missing {
            detail: Some(error.to_string()),
        })
    } else {
        Err(ScheduleDomainError::ProbeFailed(error.to_string()))
    }
}

/// Map the mob-owned [`MobFailureClass`] onto the schedule-domain
/// [`DeliveryFailureReason`].
///
/// The classification of which `MobError` variant means what is owned by
/// `meerkat-mob` (`MobError::failure_class`); this consumer only translates
/// that mob-owned class into the schedule delivery vocabulary, since
/// `DeliveryFailureReason` is owned by a crate `meerkat-mob` does not depend on.
fn delivery_failure_reason_for(error: &MobError) -> DeliveryFailureReason {
    delivery_failure_reason_for_class(error.failure_class())
}

fn delivery_failure_reason_for_class(failure_class: MobFailureClass) -> DeliveryFailureReason {
    match failure_class {
        MobFailureClass::TargetMissing => DeliveryFailureReason::TargetMissing,
        // Archived-but-intact: the target exists but refuses work in its
        // current lifecycle — the schedule vocabulary's closest honest class
        // is busy, NOT missing (the transcript is on disk).
        MobFailureClass::TargetArchived => DeliveryFailureReason::TargetBusy,
        MobFailureClass::TargetBusy => DeliveryFailureReason::TargetBusy,
        MobFailureClass::Transport => DeliveryFailureReason::TransportError,
        MobFailureClass::RuntimeRejected => DeliveryFailureReason::RuntimeRejected,
        MobFailureClass::Internal => DeliveryFailureReason::InternalError,
        MobFailureClass::MobRejected => DeliveryFailureReason::MobRejected,
    }
}

fn mob_failure_class_for_delivery_reason(failure_reason: DeliveryFailureReason) -> MobFailureClass {
    match failure_reason {
        DeliveryFailureReason::TargetMaterializationFailed
        | DeliveryFailureReason::InternalError => MobFailureClass::Internal,
        DeliveryFailureReason::TargetMissing => MobFailureClass::TargetMissing,
        DeliveryFailureReason::TargetBusy => MobFailureClass::TargetBusy,
        DeliveryFailureReason::RuntimeRejected => MobFailureClass::RuntimeRejected,
        DeliveryFailureReason::MobRejected => MobFailureClass::MobRejected,
        DeliveryFailureReason::TransportError => MobFailureClass::Transport,
        // The host refused to run the schedule's work under its mandate.
        DeliveryFailureReason::ScheduleMandateUnavailable => MobFailureClass::RuntimeRejected,
    }
}

fn mob_flow_completion_future(
    runtime: Arc<dyn ScheduleMobRuntime>,
    mob_id: MobId,
    run_id: RunId,
) -> DeliveryCompletion {
    Box::pin(async move {
        loop {
            match runtime.flow_status(&mob_id, run_id.clone()).await {
                Ok(Some(status)) => {
                    let terminal = match mob_machine_run_status_is_terminal(&run_id, &status) {
                        Ok(terminal) => terminal,
                        Err(error) => return Ok(mob_delivery_failed_terminal(error)),
                    };
                    if terminal {
                        let result_class =
                            match mob_machine_run_public_result_class(&run_id, &status) {
                                Ok(result_class) => result_class,
                                Err(error) => return Ok(mob_delivery_failed_terminal(error)),
                            };
                        return Ok(match result_class {
                            MobFlowRunPublicResultClass::Success => {
                                DeliveryTerminal::completed(None)
                            }
                            MobFlowRunPublicResultClass::Error => {
                                DeliveryTerminal::delivery_failed(
                                    format!("mob flow terminated as {status:?}"),
                                    DeliveryFailureReason::MobRejected,
                                )
                            }
                        });
                    }
                    sleep(Duration::from_millis(100)).await;
                }
                Ok(None) => {
                    return Ok(DeliveryTerminal::delivery_failed(
                        format!("mob flow run disappeared: {run_id}"),
                        DeliveryFailureReason::TargetMissing,
                    ));
                }
                Err(error) => return Ok(mob_delivery_failed_terminal(error)),
            }
        }
    })
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    use meerkat::{
        CreateScheduleRequest, IntervalTriggerSpec, MemoryScheduleStore, MisfirePolicy,
        MissingTargetPolicy, OccurrenceOrdinal, OverlapPolicy, ResolvedSpawnSnapshot, Schedule,
        ScheduleDriver, ScheduleDriverConfig, ScheduleService, ScheduleStore, TargetBinding,
        TriggerSpec,
    };
    use meerkat_core::tool_scope::ToolFilter;
    use meerkat_mob::{InMemoryMobEventStore, MobEventStore, MobStoreError};

    #[derive(Debug)]
    struct RecordingMobRuntime {
        members: Mutex<BTreeSet<String>>,
        flows: Mutex<BTreeSet<String>>,
        external_deliveries: InMemoryMobEventStore,
        member_delivery_keys: Mutex<BTreeSet<String>>,
        sent_members: Mutex<Vec<(String, String, String, String)>>,
        flow_runs: Mutex<BTreeMap<String, RunId>>,
        run_flows: Mutex<Vec<(String, String, serde_json::Value)>>,
        spawn_helpers: Mutex<Vec<(String, String, HelperOptions)>>,
        fork_helpers: Mutex<Vec<(String, String, String)>>,
        member_exists_error: Mutex<Option<String>>,
        flow_run_missing: Mutex<bool>,
        flow_status: Mutex<MobRunStatus>,
        next_run_id: Mutex<Option<RunId>>,
        terminal_commit_always_fails: Mutex<bool>,
        terminal_commit_calls: Mutex<u32>,
        repair_schedule_calls: Mutex<u32>,
        zero_repair_delay: Mutex<bool>,
    }

    impl Default for RecordingMobRuntime {
        fn default() -> Self {
            Self {
                members: Mutex::new(BTreeSet::new()),
                flows: Mutex::new(BTreeSet::new()),
                external_deliveries: InMemoryMobEventStore::default(),
                member_delivery_keys: Mutex::new(BTreeSet::new()),
                sent_members: Mutex::new(Vec::new()),
                flow_runs: Mutex::new(BTreeMap::new()),
                run_flows: Mutex::new(Vec::new()),
                spawn_helpers: Mutex::new(Vec::new()),
                fork_helpers: Mutex::new(Vec::new()),
                member_exists_error: Mutex::new(None),
                flow_run_missing: Mutex::new(false),
                flow_status: Mutex::new(MobRunStatus::Completed),
                next_run_id: Mutex::new(None),
                terminal_commit_always_fails: Mutex::new(false),
                terminal_commit_calls: Mutex::new(0),
                repair_schedule_calls: Mutex::new(0),
                zero_repair_delay: Mutex::new(false),
            }
        }
    }

    impl RecordingMobRuntime {
        fn with_member(&self, member_id: &str) {
            self.members
                .lock()
                .expect("members lock")
                .insert(member_id.to_string());
        }

        fn with_flow(&self, flow_id: &str) {
            self.flows
                .lock()
                .expect("flows lock")
                .insert(flow_id.to_string());
        }
    }

    #[async_trait]
    impl ScheduleMobRuntime for RecordingMobRuntime {
        async fn begin_external_delivery(
            &self,
            intent: &MobExternalDeliveryIntent,
        ) -> Result<MobExternalDeliveryBeginOutcome, MobError> {
            self.external_deliveries
                .begin_external_delivery(intent)
                .await
                .map_err(Into::into)
        }

        async fn complete_external_delivery(
            &self,
            intent: &MobExternalDeliveryIntent,
            terminal: &MobExternalDeliveryTerminal,
        ) -> Result<MobExternalDeliveryCompleteOutcome, MobError> {
            *self
                .terminal_commit_calls
                .lock()
                .expect("terminal commit calls lock") += 1;
            if *self
                .terminal_commit_always_fails
                .lock()
                .expect("terminal commit failure lock")
            {
                return Err(MobStoreError::WriteFailed(
                    "injected terminal commit outage".to_string(),
                )
                .into());
            }
            self.external_deliveries
                .complete_external_delivery(intent, terminal)
                .await
                .map_err(Into::into)
        }

        async fn schedule_external_delivery_repair(
            &self,
            intent: &MobExternalDeliveryIntent,
        ) -> Result<MobExternalDeliveryRepairOutcome, MobError> {
            *self
                .repair_schedule_calls
                .lock()
                .expect("repair schedule calls lock") += 1;
            let outcome = self
                .external_deliveries
                .schedule_external_delivery_repair(intent)
                .await
                .map_err(MobError::from)?;
            if *self
                .zero_repair_delay
                .lock()
                .expect("zero repair delay lock")
                && let MobExternalDeliveryRepairOutcome::Scheduled(mut repair) = outcome.clone()
            {
                repair.retry_not_before_ms = 0;
                return Ok(MobExternalDeliveryRepairOutcome::Scheduled(repair));
            }
            Ok(outcome)
        }

        async fn load_external_delivery(
            &self,
            mob_id: &MobId,
            idempotency_key: &str,
        ) -> Result<Option<MobExternalDeliveryRecord>, MobError> {
            self.external_deliveries
                .load_external_delivery(mob_id, idempotency_key)
                .await
                .map_err(Into::into)
        }

        fn supports_external_delivery_redrive(
            &self,
            target_kind: MobExternalDeliveryTargetKind,
        ) -> bool {
            matches!(
                target_kind,
                MobExternalDeliveryTargetKind::MemberSend | MobExternalDeliveryTargetKind::Flow
            )
        }

        async fn member_exists(
            &self,
            _mob_id: &MobId,
            identity: &AgentIdentity,
        ) -> Result<bool, MobError> {
            if let Some(error) = self
                .member_exists_error
                .lock()
                .expect("member exists error lock")
                .clone()
            {
                return Err(MobError::Internal(error));
            }
            Ok(self
                .members
                .lock()
                .expect("members lock")
                .contains(identity.as_str()))
        }

        async fn flow_exists(&self, _mob_id: &MobId, flow_id: &FlowId) -> Result<bool, MobError> {
            Ok(self
                .flows
                .lock()
                .expect("flows lock")
                .contains(flow_id.as_str()))
        }

        async fn member_send(
            &self,
            mob_id: &MobId,
            identity: AgentIdentity,
            content: ContentInput,
            _render_metadata: Option<RenderMetadata>,
            delivery_identity: MobExternalDeliveryIdentity,
        ) -> Result<(), MobError> {
            let content = match content {
                ContentInput::Text(text) => text,
                other => format!("{other:?}"),
            };
            if !self
                .member_delivery_keys
                .lock()
                .expect("member delivery keys lock")
                .insert(delivery_identity.idempotency_key.clone())
            {
                return Ok(());
            }
            self.sent_members.lock().expect("sent lock").push((
                mob_id.to_string(),
                identity.to_string(),
                content,
                delivery_identity.idempotency_key,
            ));
            Ok(())
        }

        async fn run_flow(
            &self,
            mob_id: &MobId,
            flow_id: FlowId,
            params: serde_json::Value,
            delivery_identity: &MobExternalDeliveryIdentity,
        ) -> Result<RunId, MobError> {
            if let Some(run_id) = self
                .flow_runs
                .lock()
                .expect("flow runs lock")
                .get(&delivery_identity.idempotency_key)
                .cloned()
            {
                return Ok(run_id);
            }
            self.run_flows.lock().expect("run lock").push((
                mob_id.to_string(),
                flow_id.to_string(),
                params,
            ));
            let run_id = self
                .next_run_id
                .lock()
                .expect("run id lock")
                .clone()
                .unwrap_or_default();
            self.flow_runs
                .lock()
                .expect("flow runs lock")
                .insert(delivery_identity.idempotency_key.clone(), run_id.clone());
            Ok(run_id)
        }

        async fn flow_status(
            &self,
            _mob_id: &MobId,
            _run_id: RunId,
        ) -> Result<Option<MobRunStatus>, MobError> {
            if *self.flow_run_missing.lock().expect("flow run missing lock") {
                return Ok(None);
            }
            Ok(Some(
                self.flow_status.lock().expect("flow status lock").clone(),
            ))
        }

        async fn spawn_helper(
            &self,
            mob_id: &MobId,
            identity: AgentIdentity,
            _prompt: String,
            options: HelperOptions,
        ) -> Result<(), MobError> {
            self.spawn_helpers.lock().expect("spawn lock").push((
                mob_id.to_string(),
                identity.to_string(),
                options,
            ));
            Ok(())
        }

        async fn fork_helper(
            &self,
            mob_id: &MobId,
            source_identity: &AgentIdentity,
            identity: AgentIdentity,
            _prompt: String,
            _fork_context: ForkContext,
            _options: HelperOptions,
        ) -> Result<(), MobError> {
            self.fork_helpers.lock().expect("fork lock").push((
                mob_id.to_string(),
                source_identity.to_string(),
                identity.to_string(),
            ));
            Ok(())
        }
    }

    fn flow_params(value: &str) -> meerkat_schedule::FlowParams {
        meerkat_schedule::FlowParams::parse(value).expect("valid flow params json")
    }

    fn sample_occurrence_for_target(target: TargetBinding) -> Occurrence {
        let schedule = Schedule::new(CreateScheduleRequest {
            name: Some("mob-schedule-host-test".to_string()),
            description: None,
            trigger: TriggerSpec::Interval(IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target,
            misfire_policy: MisfirePolicy::Skip,
            overlap_policy: OverlapPolicy::SkipIfRunning,
            missing_target_policy: MissingTargetPolicy::Skip,
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("sample schedule creation should pass generated authority");
        let mut occurrence =
            Occurrence::planned_from_schedule(&schedule, OccurrenceOrdinal(0), chrono::Utc::now())
                .expect("sample occurrence planning should pass generated authority");
        occurrence.attempt_count = 1;
        occurrence
    }

    fn sample_occurrence(binding: MobTargetBinding) -> Occurrence {
        sample_occurrence_for_target(TargetBinding::Mob(Box::new(binding)))
    }

    fn sample_delivery_identity(occurrence: &Occurrence) -> ScheduleDeliveryIdentity {
        ScheduleDeliveryIdentity::for_occurrence(occurrence)
    }

    async fn begin_test_delivery(
        runtime: &RecordingMobRuntime,
        occurrence: &Occurrence,
        binding: &MobTargetBinding,
        target_kind: MobExternalDeliveryTargetKind,
    ) -> (MobExternalDeliveryIdentity, MobExternalDeliveryIntent) {
        let schedule_identity = sample_delivery_identity(occurrence);
        let (delivery_identity, intent) = mob_delivery_intent(
            MobId::from(mob_binding_mob_id(binding)),
            &schedule_identity,
            target_kind,
            binding.stable_key().expect("stable binding key"),
        )
        .expect("valid test delivery intent");
        assert_eq!(
            runtime
                .begin_external_delivery(&intent)
                .await
                .expect("begin test delivery"),
            MobExternalDeliveryBeginOutcome::Begun
        );
        (delivery_identity, intent)
    }

    #[tokio::test]
    async fn member_send_target_resolves_member_id_as_agent_identity() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("delivery dispatch");

        assert_eq!(
            dispatch.correlation_id.as_deref(),
            Some(delivery_identity.correlation_id.as_str())
        );
        assert_eq!(
            dispatch.completion.await.expect("member completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").as_slice(),
            &[(
                "ops".to_string(),
                "deploy-monitor".to_string(),
                "Check deploy state.".to_string(),
                delivery_identity.idempotency_key,
            )]
        );
    }

    #[tokio::test]
    async fn member_send_redrive_reuses_stable_runtime_input_after_effect_before_terminal() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };
        let occurrence = sample_occurrence(binding.clone());
        let schedule_identity = sample_delivery_identity(&occurrence);
        let (delivery_identity, _intent) = begin_test_delivery(
            runtime.as_ref(),
            &occurrence,
            &binding,
            MobExternalDeliveryTargetKind::MemberSend,
        )
        .await;

        runtime
            .member_send(
                &MobId::from("ops"),
                AgentIdentity::from("deploy-monitor"),
                ContentInput::Text("Check deploy state.".to_string()),
                None,
                delivery_identity,
            )
            .await
            .expect("simulate admitted member effect before crash");

        let dispatch = host
            .deliver_mob_target(&occurrence, &schedule_identity, &binding)
            .await
            .expect("redrive dispatch");
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        assert_eq!(
            dispatch.completion.await.expect("redrive completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").len(),
            1,
            "stable runtime input identity must suppress a duplicate member effect"
        );
    }

    fn deploy_monitor_send() -> MobTargetBinding {
        MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        }
    }

    /// An unproven late redelivery the mob holds no durable record of: the
    /// mob never admitted it, so the host answers not admitted, sends
    /// nothing and records nothing. A host that delivered it would send the
    /// member a late, fresh message.
    #[tokio::test]
    async fn unproven_late_redelivery_without_a_record_delivers_nothing() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = deploy_monitor_send();
        let occurrence = sample_occurrence(binding.clone());
        let identity = sample_delivery_identity(&occurrence);

        let answer = host
            .deliver_existing_mob_target(
                &occurrence,
                &identity,
                &binding,
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the record read answers");
        assert!(matches!(
            answer,
            ExistingDeliveryAnswer::NotAdmittedPastDeadline
        ));
        assert!(runtime.sent_members.lock().expect("sent lock").is_empty());
        assert!(
            runtime
                .load_external_delivery(&MobId::from("ops"), &identity.idempotency_key)
                .await
                .expect("load")
                .is_none(),
            "the probe begins no delivery record"
        );
    }

    /// The same redelivery with a durable record (the mob admitted the
    /// delivery before the executor died): it goes down the ordinary replay
    /// path and answers from the record, with no second member effect.
    #[tokio::test]
    async fn unproven_late_redelivery_with_a_record_replays_it() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = deploy_monitor_send();
        let occurrence = sample_occurrence(binding.clone());
        let identity = sample_delivery_identity(&occurrence);
        let (delivery_identity, _intent) = begin_test_delivery(
            runtime.as_ref(),
            &occurrence,
            &binding,
            MobExternalDeliveryTargetKind::MemberSend,
        )
        .await;
        runtime
            .member_send(
                &MobId::from("ops"),
                AgentIdentity::from("deploy-monitor"),
                ContentInput::Text("Check deploy state.".to_string()),
                None,
                delivery_identity,
            )
            .await
            .expect("the first attempt's member effect");

        let answer = host
            .deliver_existing_mob_target(
                &occurrence,
                &identity,
                &binding,
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the replay answers");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("a recorded delivery replays");
        };
        assert_eq!(
            dispatch.completion.await.expect("replay completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").len(),
            1,
            "the replay sends nothing a second time"
        );
    }

    fn deploy_monitor_identity_prompt() -> IdentityTargetBinding {
        IdentityTargetBinding::resumable(
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: "ops".to_string(),
                role: "worker".to_string(),
                member: "deploy-monitor".to_string(),
            }),
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("Check deploy state.".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        )
    }

    /// An unproven late redelivery to a mob member's identity the mob holds
    /// no durable record of: the mob never admitted it, so the host answers
    /// not admitted, sends nothing and records nothing. An identity that is
    /// not a mob member's stays the session host's.
    #[tokio::test]
    async fn unproven_late_identity_redelivery_without_a_record_delivers_nothing() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = deploy_monitor_identity_prompt();
        let occurrence =
            sample_occurrence_for_target(TargetBinding::Identity(Box::new(binding.clone())));
        let identity = sample_delivery_identity(&occurrence);

        let answer = host
            .deliver_existing_identity_target(
                &occurrence,
                &identity,
                &binding,
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the record read answers")
            .expect("the mob host owns a mob member's identity");
        assert!(matches!(
            answer,
            ExistingDeliveryAnswer::NotAdmittedPastDeadline
        ));
        assert!(runtime.sent_members.lock().expect("sent lock").is_empty());
        assert!(
            runtime
                .load_external_delivery(&MobId::from("ops"), &identity.idempotency_key)
                .await
                .expect("load")
                .is_none(),
            "the record read begins no delivery record"
        );

        let session_identity = IdentityTargetBinding::resumable(
            "domain:security",
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("Check deploy state.".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        assert!(
            host.deliver_existing_identity_target(
                &occurrence,
                &identity,
                &session_identity,
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("an identity the host does not own answers")
            .is_none(),
            "an identity that is not a mob member's is left to the session host"
        );
    }

    /// The same redelivery with a durable record (the mob admitted the
    /// identity delivery, Begin and member effect, before the executor
    /// died): it goes down the ordinary identity path and answers from the
    /// record, as a deduplicated admission (no second Begun record) with no
    /// second member effect. The trait default answered not admitted
    /// without reading the record, and the occurrence ended misfired while
    /// the member ran the prompt.
    #[tokio::test]
    async fn unproven_late_identity_redelivery_with_a_record_replays_it() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = deploy_monitor_identity_prompt();
        let occurrence =
            sample_occurrence_for_target(TargetBinding::Identity(Box::new(binding.clone())));
        let identity = sample_delivery_identity(&occurrence);
        let (delivery_identity, intent) = mob_delivery_intent(
            MobId::from("ops"),
            &identity,
            MobExternalDeliveryTargetKind::MemberSend,
            binding.stable_key().expect("stable binding key"),
        )
        .expect("valid test delivery intent");
        assert_eq!(
            runtime
                .begin_external_delivery(&intent)
                .await
                .expect("the first attempt's Begin"),
            MobExternalDeliveryBeginOutcome::Begun
        );
        runtime
            .member_send(
                &MobId::from("ops"),
                AgentIdentity::from("deploy-monitor"),
                ContentInput::Text("Check deploy state.".to_string()),
                None,
                delivery_identity,
            )
            .await
            .expect("the first attempt's member effect");

        let answer = host
            .deliver_existing_identity_target(
                &occurrence,
                &identity,
                &binding,
                ExistingDelivery::UnprovenLate,
            )
            .await
            .expect("the replay answers")
            .expect("the mob host owns a mob member's identity");
        let ExistingDeliveryAnswer::Dispatch(dispatch) = answer else {
            panic!("a recorded identity delivery replays from its record");
        };
        assert_eq!(
            dispatch.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated),
            "the replay's Begin answered from the first attempt's record"
        );
        assert_eq!(
            dispatch.completion.await.expect("replay completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").len(),
            1,
            "the replay sends nothing a second time"
        );
        assert_eq!(
            runtime
                .load_external_delivery(&MobId::from("ops"), &identity.idempotency_key)
                .await
                .expect("load")
                .expect("the first attempt's record")
                .intent,
            intent,
            "the record is the first attempt's"
        );
    }

    #[tokio::test]
    async fn bounded_live_terminal_repair_defers_to_durable_lease_reclaim() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        *runtime
            .terminal_commit_always_fails
            .lock()
            .expect("terminal commit failure lock") = true;
        *runtime
            .zero_repair_delay
            .lock()
            .expect("zero repair delay lock") = true;
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };
        let occurrence = sample_occurrence(binding.clone());
        let schedule_identity = sample_delivery_identity(&occurrence);
        let (_, intent) = mob_delivery_intent(
            MobId::from("ops"),
            &schedule_identity,
            MobExternalDeliveryTargetKind::MemberSend,
            binding.stable_key().expect("stable binding key"),
        )
        .expect("valid test delivery intent");

        let dispatch = host
            .deliver_mob_target(&occurrence, &schedule_identity, &binding)
            .await
            .expect("delivery dispatch");
        assert!(matches!(
            dispatch.completion.await,
            Err(ScheduleDomainError::DeliveryRepairDeferred { .. })
        ));
        assert_eq!(
            *runtime
                .terminal_commit_calls
                .lock()
                .expect("terminal commit calls lock"),
            EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS
        );
        assert_eq!(
            *runtime
                .repair_schedule_calls
                .lock()
                .expect("repair schedule calls lock"),
            EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS
        );
        assert!(matches!(
            runtime
                .begin_external_delivery(&intent)
                .await
                .expect("durable begun repair state"),
            MobExternalDeliveryBeginOutcome::ExistingBegun {
                repair: MobExternalDeliveryRepairState {
                    attempt: EXTERNAL_DELIVERY_LIVE_TERMINAL_REPAIR_ATTEMPTS,
                    ..
                }
            }
        ));
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").len(),
            1,
            "bounded terminal persistence retries must never repeat the target effect"
        );
    }

    #[tokio::test]
    async fn mob_member_identity_target_delivers_to_member_authority() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let identity =
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: "ops".to_string(),
                role: "old-profile".to_string(),
                member: "deploy-monitor".to_string(),
            });
        assert!(
            !identity.contains("old-profile"),
            "schedule identity must not include profile/role material"
        );
        let binding = IdentityTargetBinding::resumable(
            identity,
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("Check deploy state.".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        );
        let occurrence =
            sample_occurrence_for_target(TargetBinding::Identity(Box::new(binding.clone())));
        let delivery_identity = sample_delivery_identity(&occurrence);

        let probe = host
            .probe_identity_target(&binding)
            .await
            .expect("identity probe")
            .expect("mob identity should be handled by mob host");
        assert!(matches!(probe, TargetProbeOutcome::Ready));

        let dispatch = host
            .deliver_identity_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("identity delivery")
            .expect("mob identity should be delivered by mob host");

        assert_eq!(
            dispatch.correlation_id.as_deref(),
            Some(delivery_identity.correlation_id.as_str())
        );
        assert_eq!(
            dispatch
                .completion
                .await
                .expect("identity member completion")
                .phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.sent_members.lock().expect("sent lock").as_slice(),
            &[(
                "ops".to_string(),
                "deploy-monitor".to_string(),
                "Check deploy state.".to_string(),
                delivery_identity.idempotency_key,
            )]
        );
    }

    #[tokio::test]
    async fn flow_target_starts_mob_flow() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_flow("release-check");
        let run_id = RunId::new();
        *runtime.next_run_id.lock().expect("run id lock") = Some(run_id.clone());
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::Flow {
            mob_id: "ops".to_string(),
            flow_id: "release-check".to_string(),
            params: flow_params(r#"{"sha":"abc123"}"#),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("delivery dispatch");

        assert_eq!(
            dispatch.correlation_id.as_deref(),
            Some(delivery_identity.correlation_id.as_str())
        );
        assert_eq!(
            dispatch.completion.await.expect("flow completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.run_flows.lock().expect("run lock").as_slice(),
            &[(
                "ops".to_string(),
                "release-check".to_string(),
                serde_json::json!({"sha": "abc123"})
            )]
        );
    }

    #[tokio::test]
    async fn explicitly_deduplicated_flow_redrive_reuses_stable_run_after_dispatch_crash() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let run_id = RunId::new();
        *runtime.next_run_id.lock().expect("run id lock") = Some(run_id);
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::Flow {
            mob_id: "ops".to_string(),
            flow_id: "release-check".to_string(),
            params: flow_params(r#"{"sha":"abc123"}"#),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let first_dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("initial flow dispatch");
        drop(first_dispatch);

        let redrive = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("redriven flow dispatch");
        assert_eq!(
            redrive.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        assert_eq!(
            redrive.completion.await.expect("redrive completion").phase,
            meerkat::OccurrencePhase::Completed
        );
        assert_eq!(
            runtime.run_flows.lock().expect("run lock").len(),
            1,
            "flow redrive must reuse the durable RunId instead of creating a second run"
        );

        let terminal_replay = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("terminal replay");
        assert_eq!(
            terminal_replay.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        assert_eq!(runtime.run_flows.lock().expect("run lock").len(), 1);
    }

    /// Routes mob-target occurrences through the real schedule driver to the
    /// mob host, as the surface's shared adapter does for a mob binding.
    ///
    /// While `crashed_terminal` holds a terminal, the next delivery stands in
    /// for a delivering process that dies after the mob durably recorded the
    /// delivery's own terminal and before the schedule observed it: that
    /// terminal is committed on the delivery's durable record, and the
    /// driver's waiter gets none, so the occurrence stays reclaimable.
    struct MobHostScheduleDriverAdapter {
        host: MobMcpScheduleHost,
        runtime: Arc<RecordingMobRuntime>,
        crashed_terminal: Mutex<Option<MobExternalDeliveryTerminal>>,
        admissions: Mutex<Vec<(u32, Option<meerkat_schedule::RuntimeDeliveryOutcome>)>>,
    }

    impl MobHostScheduleDriverAdapter {
        fn new(
            runtime: Arc<RecordingMobRuntime>,
            crashed_terminal: MobExternalDeliveryTerminal,
        ) -> Self {
            Self {
                host: MobMcpScheduleHost::from_runtime(runtime.clone()),
                runtime,
                crashed_terminal: Mutex::new(Some(crashed_terminal)),
                admissions: Mutex::new(Vec::new()),
            }
        }
    }

    fn scheduled_mob_target(
        occurrence: &Occurrence,
    ) -> Result<&MobTargetBinding, ScheduleDomainError> {
        match &occurrence.target_snapshot {
            TargetBinding::Mob(binding) => Ok(binding.as_ref()),
            _ => Err(ScheduleDomainError::Internal(
                "the mob driver adapter received a non-mob target".to_string(),
            )),
        }
    }

    #[async_trait]
    impl meerkat::ScheduleTargetProbe for MobHostScheduleDriverAdapter {
        async fn probe_target(
            &self,
            occurrence: &Occurrence,
        ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
            self.host
                .probe_mob_target(scheduled_mob_target(occurrence)?)
                .await
        }
    }

    #[async_trait]
    impl meerkat::ScheduleTargetDelivery for MobHostScheduleDriverAdapter {
        async fn deliver_occurrence(
            &self,
            occurrence: &Occurrence,
            identity: &ScheduleDeliveryIdentity,
        ) -> Result<DeliveryDispatch, ScheduleDomainError> {
            let binding = scheduled_mob_target(occurrence)?;
            let mut dispatch = self
                .host
                .deliver_mob_target(occurrence, identity, binding)
                .await?;
            self.admissions.lock().expect("admissions lock").push((
                occurrence.attempt_count,
                dispatch.receipt.runtime_outcome.clone(),
            ));
            let crashed_terminal = self
                .crashed_terminal
                .lock()
                .expect("crashed terminal lock")
                .take();
            if let Some(terminal) = crashed_terminal {
                let (_, intent) = mob_delivery_intent(
                    MobId::from(mob_binding_mob_id(binding)),
                    identity,
                    MobExternalDeliveryTargetKind::MemberSend,
                    binding
                        .stable_key()
                        .map_err(ScheduleDomainError::InvalidSchedule)?,
                )?;
                self.runtime
                    .complete_external_delivery(&intent, &terminal)
                    .await
                    .map_err(|error| ScheduleDomainError::Internal(error.to_string()))?;
                let lost: DeliveryCompletion = Box::pin(async {
                    Err::<DeliveryTerminal, ScheduleDomainError>(
                        ScheduleDomainError::DeliveryRepairDeferred {
                            detail: "the delivering process died before it observed the mob delivery terminal"
                                .to_string(),
                        },
                    )
                });
                dispatch.completion = lost;
            }
            Ok(dispatch)
        }
    }

    async fn wait_for_terminal_mob_occurrence(
        service: &ScheduleService,
        schedule_id: &meerkat::ScheduleId,
    ) -> Occurrence {
        for _ in 0..300 {
            let occurrences = service
                .list_occurrences(schedule_id)
                .await
                .expect("list scheduled mob occurrences");
            if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                matches!(
                    occurrence.phase,
                    meerkat::OccurrencePhase::Completed
                        | meerkat::OccurrencePhase::DeliveryFailed
                        | meerkat::OccurrencePhase::Misfired
                        | meerkat::OccurrencePhase::Skipped
                        | meerkat::OccurrencePhase::Superseded
                )
            }) {
                return occurrence;
            }
            sleep(Duration::from_millis(10)).await;
        }
        panic!("the scheduled mob delivery never reached a terminal phase");
    }

    /// Drive one scheduled member send through the real schedule driver: the
    /// first attempt's process records `external_terminal` as the delivery's
    /// durable terminal and dies before the schedule observes it, the lease
    /// lapses well inside the skip policy's 30 s grace, and the next tick
    /// reclaims the occurrence and redelivers it under the same stable
    /// identity, where the mob host answers from that durable record.
    /// Returns the reclaimed occurrence once it is terminal, with the
    /// schedule store and the adapter's recorded admissions.
    async fn reclaimed_member_delivery_meeting_external_terminal(
        external_terminal: MobExternalDeliveryTerminal,
    ) -> (
        Occurrence,
        Arc<dyn ScheduleStore>,
        Arc<MobHostScheduleDriverAdapter>,
        Arc<RecordingMobRuntime>,
    ) {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let adapter = Arc::new(MobHostScheduleDriverAdapter::new(
            Arc::clone(&runtime),
            external_terminal,
        ));
        let store: Arc<dyn ScheduleStore> = Arc::new(MemoryScheduleStore::new());
        let service = ScheduleService::new(Arc::clone(&store));
        let schedule = service
            .create(CreateScheduleRequest {
                name: Some("mob-reclaim-external-terminal".to_string()),
                description: None,
                trigger: TriggerSpec::Once {
                    due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
                },
                target: TargetBinding::Mob(Box::new(MobTargetBinding::Member {
                    mob_id: "ops".to_string(),
                    member_id: "deploy-monitor".to_string(),
                    action: ScheduledMobAction::Send {
                        content: ContentInput::Text("Check deploy state.".to_string()),
                        render_metadata: None,
                    },
                })),
                misfire_policy: MisfirePolicy::Skip,
                overlap_policy: OverlapPolicy::SkipIfRunning,
                missing_target_policy: MissingTargetPolicy::MarkMisfired,
                labels: BTreeMap::new(),
                planning_horizon_days: Some(1),
                planning_horizon_occurrences: Some(1),
            })
            .await
            .expect("create the scheduled mob send");
        let driver = ScheduleDriver::new(
            service.clone(),
            Arc::clone(&store),
            adapter.clone(),
            adapter.clone(),
            "mob-delivery-owner",
            ScheduleDriverConfig {
                claim_limit: 8,
                lease_duration: chrono::Duration::milliseconds(50),
            },
        );

        driver.tick_once().await.expect("first delivery tick");
        let first = service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("list scheduled mob occurrences")
            .into_iter()
            .next()
            .expect("the first tick planned the occurrence");
        assert_eq!(first.attempt_count, 1);
        assert_eq!(
            first.phase,
            meerkat::OccurrencePhase::AwaitingCompletion,
            "the lost first attempt leaves the occurrence awaiting its outcome"
        );

        sleep(Duration::from_millis(120)).await;
        driver.tick_once().await.expect("reclaim tick");
        let reclaimed = wait_for_terminal_mob_occurrence(&service, &schedule.schedule_id).await;
        assert_eq!(reclaimed.occurrence_id, first.occurrence_id);
        assert_eq!(
            reclaimed.attempt_count, 2,
            "the terminal comes from the reclaimed attempt"
        );
        assert_eq!(
            adapter
                .admissions
                .lock()
                .expect("admissions lock")
                .as_slice(),
            &[
                (
                    1,
                    Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionAccepted)
                ),
                (
                    2,
                    Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
                ),
            ],
            "the reclaim must meet the durable delivery record as a deduplicated admission"
        );
        assert!(
            runtime.sent_members.lock().expect("sent lock").is_empty(),
            "the redelivery answers from the durable record and never repeats the send"
        );
        (reclaimed, store, adapter, runtime)
    }

    /// A reclaimed scheduled mob delivery whose durable record already holds
    /// a failed terminal ends the occurrence DeliveryFailed with the failure
    /// reason the mob's failure class maps to, never Completed. The
    /// deduplicated admission proves only that the delivery was admitted
    /// once; the occurrence waits for that delivery's own outcome. Before a
    /// deduplicated admission waited, this occurrence recorded Completed at
    /// the admission.
    #[tokio::test]
    async fn reclaimed_delivery_with_failed_external_terminal_records_delivery_failed() {
        let failure_class = MobFailureClass::TargetBusy;
        let (occurrence, store, _adapter, _runtime) =
            reclaimed_member_delivery_meeting_external_terminal(
                MobExternalDeliveryTerminal::failed_with_class(
                    failure_class,
                    "member refused the scheduled send while busy",
                ),
            )
            .await;

        assert_eq!(
            delivery_failure_reason_for_class(failure_class),
            DeliveryFailureReason::TargetBusy,
            "the mob failure class maps to the schedule's target-busy delivery failure"
        );
        assert_eq!(
            occurrence.phase,
            meerkat::OccurrencePhase::DeliveryFailed,
            "a deduplicated redelivery of a failed mob delivery must record that failure"
        );
        assert_eq!(
            occurrence.failure_class,
            Some(meerkat::OccurrenceFailureClass::TargetBusy),
            "the occurrence records the class of the reason the mob failure maps to"
        );
        assert!(
            occurrence
                .failure_detail
                .as_deref()
                .is_some_and(|detail| detail.contains("member refused the scheduled send")),
            "the occurrence keeps the delivery's own failure detail: {:?}",
            occurrence.failure_detail
        );
        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("list occurrence receipts");
        assert!(
            receipts.iter().any(|receipt| {
                receipt.attempt == 2
                    && receipt.stage == meerkat::DeliveryReceiptStage::DispatchAccepted
                    && receipt.runtime_outcome
                        == Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
            }),
            "the receipt history keeps the deduplicated admission: {receipts:?}"
        );
        assert!(
            !receipts
                .iter()
                .any(|receipt| receipt.stage == meerkat::DeliveryReceiptStage::Completed),
            "no Completed receipt may be recorded for a failed delivery: {receipts:?}"
        );
    }

    /// Control for the failed case: a reclaimed scheduled mob delivery whose
    /// durable record holds a completed terminal ends the occurrence
    /// Completed, as it did before a deduplicated admission waited for the
    /// delivery's outcome.
    #[tokio::test]
    async fn reclaimed_delivery_with_completed_external_terminal_records_completed() {
        let (occurrence, store, _adapter, _runtime) =
            reclaimed_member_delivery_meeting_external_terminal(
                MobExternalDeliveryTerminal::Completed,
            )
            .await;

        assert_eq!(occurrence.phase, meerkat::OccurrencePhase::Completed);
        assert_eq!(occurrence.failure_class, None);
        let receipts = store
            .list_receipts(&occurrence.occurrence_id)
            .await
            .expect("list occurrence receipts");
        assert!(
            receipts.iter().any(|receipt| {
                receipt.attempt == 2
                    && receipt.stage == meerkat::DeliveryReceiptStage::DispatchAccepted
                    && receipt.runtime_outcome
                        == Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
            }),
            "the receipt history keeps the deduplicated admission: {receipts:?}"
        );
        assert!(
            receipts.iter().any(|receipt| {
                receipt.attempt == 2 && receipt.stage == meerkat::DeliveryReceiptStage::Completed
            }),
            "the completed delivery records its Completed receipt: {receipts:?}"
        );
    }

    #[tokio::test]
    async fn spawn_helper_redrive_holds_ambiguous_begin_after_effect() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::SpawnHelper {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            prompt: "Check deploy state.".to_string(),
            options: HelperOptionsSpec::default(),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);
        let (_external_identity, intent) = begin_test_delivery(
            runtime.as_ref(),
            &occurrence,
            &binding,
            MobExternalDeliveryTargetKind::SpawnHelper,
        )
        .await;
        runtime
            .spawn_helper(
                &MobId::from("ops"),
                AgentIdentity::from("deploy-monitor"),
                "Check deploy state.".to_string(),
                HelperOptions::default(),
            )
            .await
            .expect("simulate helper effect before crash");

        let redrive = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("redriven helper dispatch");
        assert_eq!(
            redrive.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        let terminal = redrive.completion.await.expect("held completion");
        assert_eq!(terminal.phase, meerkat::OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::RuntimeRejected)
        );
        assert_eq!(
            runtime.spawn_helpers.lock().expect("spawn lock").len(),
            1,
            "an ambiguous helper Begin must fail closed instead of re-executing"
        );
        assert!(matches!(
            runtime
                .begin_external_delivery(&intent)
                .await
                .expect("load durable repair refusal"),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(
                MobExternalDeliveryTerminal::Failed { ref detail, .. }
            ) if detail.contains("repair_refused")
        ));
    }

    #[tokio::test]
    async fn fork_helper_redrive_holds_ambiguous_begin_after_effect() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let binding = MobTargetBinding::ForkHelper {
            mob_id: "ops".to_string(),
            source_member_id: "source".to_string(),
            member_id: "deploy-monitor".to_string(),
            prompt: "Check deploy state.".to_string(),
            fork_context: ForkContextSpec::FullHistory,
            options: HelperOptionsSpec::default(),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);
        let (_external_identity, intent) = begin_test_delivery(
            runtime.as_ref(),
            &occurrence,
            &binding,
            MobExternalDeliveryTargetKind::ForkHelper,
        )
        .await;
        runtime
            .fork_helper(
                &MobId::from("ops"),
                &AgentIdentity::from("source"),
                AgentIdentity::from("deploy-monitor"),
                "Check deploy state.".to_string(),
                ForkContext::FullHistory,
                HelperOptions::default(),
            )
            .await
            .expect("simulate fork effect before crash");

        let redrive = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("redriven fork dispatch");
        assert_eq!(
            redrive.receipt.runtime_outcome,
            Some(meerkat_schedule::RuntimeDeliveryOutcome::AdmissionDeduplicated)
        );
        let terminal = redrive.completion.await.expect("held completion");
        assert_eq!(terminal.phase, meerkat::OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::RuntimeRejected)
        );
        assert_eq!(
            runtime.fork_helpers.lock().expect("fork lock").len(),
            1,
            "an ambiguous fork Begin must fail closed instead of re-executing"
        );
        assert!(matches!(
            runtime
                .begin_external_delivery(&intent)
                .await
                .expect("load durable fork repair refusal"),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(
                MobExternalDeliveryTerminal::Failed { ref detail, .. }
            ) if detail.contains("repair_refused")
        ));
    }

    #[tokio::test]
    async fn missing_member_probe_reports_missing() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };

        let outcome = host
            .probe_mob_target(&binding)
            .await
            .expect("probe should succeed");

        let TargetProbeOutcome::Missing { detail } = outcome else {
            panic!("expected missing member probe, got {outcome:?}");
        };
        assert_eq!(
            detail.as_deref(),
            Some("mob member not found: deploy-monitor")
        );
    }

    #[tokio::test]
    async fn helper_target_reports_busy_when_identity_exists() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        runtime.with_member("deploy-monitor");
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::SpawnHelper {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            prompt: "Check deploy state.".to_string(),
            options: HelperOptionsSpec::default(),
        };

        let outcome = host
            .probe_mob_target(&binding)
            .await
            .expect("probe should succeed");

        let TargetProbeOutcome::Busy { detail } = outcome else {
            panic!("expected busy helper probe, got {outcome:?}");
        };
        assert_eq!(
            detail.as_deref(),
            Some("mob member already exists: deploy-monitor")
        );
    }

    /// A schedule stored before create-time validation refused the
    /// combination still never spawns an autonomous bounded helper: its
    /// delivery is refused before admission, so the runtime is never asked
    /// to spawn or fork one and no model request is made.
    #[tokio::test]
    async fn a_stored_autonomous_helper_target_is_refused_before_any_spawn() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let host = MobMcpScheduleHost::from_runtime(runtime.clone());
        let options = HelperOptionsSpec {
            runtime_mode: Some(meerkat_schedule::ScheduledMobRuntimeMode::AutonomousHost),
            ..HelperOptionsSpec::default()
        };
        let bindings = [
            MobTargetBinding::SpawnHelper {
                mob_id: "ops".to_string(),
                member_id: "deploy-monitor".to_string(),
                prompt: "Check deploy state.".to_string(),
                options: options.clone(),
            },
            MobTargetBinding::ForkHelper {
                mob_id: "ops".to_string(),
                source_member_id: "lead".to_string(),
                member_id: "deploy-fork".to_string(),
                prompt: "Check deploy state.".to_string(),
                fork_context: meerkat_schedule::ForkContextSpec::default(),
                options,
            },
        ];

        for binding in bindings {
            let occurrence = sample_occurrence(binding.clone());
            let delivery_identity = sample_delivery_identity(&occurrence);
            let refused = host
                .deliver_mob_target(&occurrence, &delivery_identity, &binding)
                .await;
            assert!(
                matches!(
                    &refused,
                    Err(ScheduleDomainError::InvalidSchedule(detail))
                        if detail.contains("autonomous_host")
                ),
                "a stored autonomous helper target must be refused before admission: {:?}",
                refused.as_ref().err()
            );
        }
        assert!(
            runtime.spawn_helpers.lock().expect("spawn lock").is_empty(),
            "the runtime must never be asked to spawn an autonomous helper"
        );
        assert!(
            runtime.fork_helpers.lock().expect("fork lock").is_empty(),
            "the runtime must never be asked to fork an autonomous helper"
        );
    }

    #[tokio::test]
    async fn probe_runtime_error_is_reported_as_probe_failure() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        *runtime
            .member_exists_error
            .lock()
            .expect("member exists error lock") = Some("storage unavailable".to_string());
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "deploy-monitor".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("Check deploy state.".to_string()),
                render_metadata: None,
            },
        };

        let error = host
            .probe_mob_target(&binding)
            .await
            .expect_err("probe error should not be downgraded to missing");

        assert!(
            matches!(error, ScheduleDomainError::ProbeFailed(detail) if detail == "internal error: storage unavailable")
        );
    }

    #[test]
    fn helper_options_reject_resolved_spawn_snapshot_without_live_authority() {
        let filter = ToolFilter::Allow(["send", "read_file"].into_iter().collect());
        let filter_witnesses: std::collections::BTreeMap<
            String,
            meerkat_core::ToolVisibilityWitness,
        > = [
            (
                "send".to_string(),
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: Some(meerkat_core::ToolProvenance {
                        kind: meerkat_core::ToolSourceKind::Callback,
                        source_id: "send".into(),
                        artifact: None,
                    }),
                },
            ),
            (
                "read_file".to_string(),
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: Some(meerkat_core::ToolProvenance {
                        kind: meerkat_core::ToolSourceKind::Callback,
                        source_id: "read_file".into(),
                        artifact: None,
                    }),
                },
            ),
        ]
        .into_iter()
        .collect();
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::Profile {
                name: "delegate".to_string(),
                allow_overlay: None,
                deny_overlay: None,
            }),
            resolved_spawn_snapshot: Some(ResolvedSpawnSnapshot {
                tool_filter: filter,
                tool_filter_witnesses: filter_witnesses,
            }),
            ..HelperOptionsSpec::default()
        };

        let error = helper_options_from_spec(&spec)
            .expect_err("resolved snapshots must not authorize scheduled inherited visibility");

        assert!(
            matches!(&error, ScheduleDomainError::InvalidSchedule(message)
                if message.contains("compatibility mirrors")
                    && message.contains("live generated parent authority")),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn helper_options_reject_malformed_resolved_snapshot_without_live_authority() {
        let spec = HelperOptionsSpec {
            resolved_spawn_snapshot: Some(ResolvedSpawnSnapshot {
                tool_filter: ToolFilter::Allow(["send", "read_file"].into_iter().collect()),
                tool_filter_witnesses: [(
                    "send".to_string(),
                    meerkat_core::ToolVisibilityWitness {
                        last_seen_provenance: Some(meerkat_core::ToolProvenance {
                            kind: meerkat_core::ToolSourceKind::Callback,
                            source_id: "send".into(),
                            artifact: None,
                        }),
                    },
                )]
                .into_iter()
                .collect(),
            }),
            ..HelperOptionsSpec::default()
        };

        let error = helper_options_from_spec(&spec)
            .expect_err("invalid snapshot witness set should fail closed");

        assert!(
            matches!(&error, ScheduleDomainError::InvalidSchedule(message)
                if message.contains("compatibility mirrors")
                    && message.contains("live generated parent authority")),
            "unexpected error: {error:?}"
        );
    }

    #[tokio::test]
    async fn flow_completion_reports_missing_when_run_disappears() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        *runtime
            .flow_run_missing
            .lock()
            .expect("flow run missing lock") = true;
        let run_id = RunId::new();
        *runtime.next_run_id.lock().expect("run id lock") = Some(run_id.clone());
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::Flow {
            mob_id: "ops".to_string(),
            flow_id: "release-check".to_string(),
            params: flow_params(r"{}"),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("delivery dispatch");
        let terminal = (dispatch.completion).await.expect("completion");

        assert_eq!(terminal.phase, meerkat::OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::TargetMissing)
        );
        assert_eq!(
            terminal.detail.as_deref(),
            Some(format!("mob flow run disappeared: {run_id}").as_str())
        );
    }

    #[tokio::test]
    async fn flow_completion_uses_generated_public_result_class_for_success() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        let run_id = RunId::new();
        *runtime.next_run_id.lock().expect("run id lock") = Some(run_id.clone());
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::Flow {
            mob_id: "ops".to_string(),
            flow_id: "release-check".to_string(),
            params: flow_params(r"{}"),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("delivery dispatch");
        let terminal = (dispatch.completion).await.expect("completion");

        assert_eq!(terminal.phase, meerkat::OccurrencePhase::Completed);
        assert_eq!(terminal.delivery_failure_reason, None);
        assert_eq!(terminal.detail, None);
    }

    #[tokio::test]
    async fn flow_completion_uses_generated_public_result_class_for_failure() {
        let runtime = Arc::new(RecordingMobRuntime::default());
        *runtime.flow_status.lock().expect("flow status lock") = MobRunStatus::Failed;
        let run_id = RunId::new();
        *runtime.next_run_id.lock().expect("run id lock") = Some(run_id.clone());
        let host = MobMcpScheduleHost::from_runtime(runtime);
        let binding = MobTargetBinding::Flow {
            mob_id: "ops".to_string(),
            flow_id: "release-check".to_string(),
            params: flow_params(r"{}"),
        };
        let occurrence = sample_occurrence(binding.clone());
        let delivery_identity = sample_delivery_identity(&occurrence);

        let dispatch = host
            .deliver_mob_target(&occurrence, &delivery_identity, &binding)
            .await
            .expect("delivery dispatch");
        let terminal = (dispatch.completion).await.expect("completion");

        assert_eq!(terminal.phase, meerkat::OccurrencePhase::DeliveryFailed);
        assert_eq!(
            terminal.delivery_failure_reason,
            Some(DeliveryFailureReason::MobRejected)
        );
        assert_eq!(
            terminal.detail.as_deref(),
            Some("mob flow terminated as Failed")
        );
    }

    #[test]
    fn delivery_failure_reason_maps_common_target_failures() {
        assert_eq!(
            delivery_failure_reason_for(&MobError::MemberNotFound(AgentIdentity::from("missing"))),
            DeliveryFailureReason::TargetMissing
        );
        assert_eq!(
            delivery_failure_reason_for(&MobError::MemberAlreadyExists(AgentIdentity::from(
                "busy"
            ))),
            DeliveryFailureReason::TargetBusy
        );
        assert_eq!(
            delivery_failure_reason_for(&MobError::Internal("boom".to_string())),
            DeliveryFailureReason::InternalError
        );
    }

    fn prompt_action() -> ScheduledSessionAction {
        ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text("A scheduled note.".to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        }
    }

    fn send_to(mob: &str, member: &str) -> TargetBinding {
        TargetBinding::Mob(Box::new(MobTargetBinding::Member {
            mob_id: mob.to_string(),
            member_id: member.to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("A scheduled note.".to_string()),
                render_metadata: None,
            },
        }))
    }

    fn fork_of(mob: &str, source: &str) -> TargetBinding {
        TargetBinding::Mob(Box::new(MobTargetBinding::ForkHelper {
            mob_id: mob.to_string(),
            source_member_id: source.to_string(),
            member_id: format!("{source}-fork"),
            prompt: "A scheduled note.".to_string(),
            fork_context: ForkContextSpec::default(),
            options: HelperOptionsSpec::default(),
        }))
    }

    fn identity_of(mob: &str, member: &str) -> TargetBinding {
        TargetBinding::Identity(Box::new(IdentityTargetBinding::resumable(
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: mob.to_string(),
                role: "worker".to_string(),
                member: member.to_string(),
            }),
            prompt_action(),
        )))
    }

    fn session_of(session_id: &meerkat_core::types::SessionId) -> TargetBinding {
        TargetBinding::session(meerkat::SessionTargetBinding::ExactSession {
            session_id: session_id.clone(),
            action: prompt_action(),
        })
    }

    async fn worker_mob(state: &MobMcpState, mob: &str, members: &[&str]) -> MobId {
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(serde_json::json!({
            "id": mob,
            "profiles": {
                "worker": {
                    "model": "gpt-5.4",
                    "external_addressable": true,
                    "tools": { "comms": true, "schedule": true }
                }
            }
        }))
        .expect("the mob definition decodes");
        let mob_id = state
            .mob_create_definition(definition)
            .await
            .expect("the mob is created");
        for member in members {
            state
                .mob_spawn(
                    &mob_id,
                    meerkat_mob::ProfileName::from("worker"),
                    AgentIdentity::from(*member),
                    Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                    None,
                    None,
                )
                .await
                .expect("the member is seated");
        }
        mob_id
    }

    async fn session_held_by(
        state: &MobMcpState,
        mob_id: &MobId,
        member: &str,
    ) -> meerkat_core::types::SessionId {
        state
            .mob_resolve_bridge_session_id(mob_id, &AgentIdentity::from(member))
            .await
            .expect("the member's session is read")
            .expect("the member has a session")
    }

    /// A member's schedule write is judged by the wiring of the mobs the
    /// host holds, for every form in which a target names a member: accepted
    /// for the member itself and for a member it is wired to, out of reach
    /// for a member it is not wired to, a member of another mob, a name no
    /// member holds, a mob the host does not hold and a session no member
    /// holds. A turn of a session no member holds is not a member's write:
    /// the judge answers that the writer is no member, whatever the target.
    #[tokio::test]
    async fn a_members_schedule_write_is_judged_by_the_wiring_of_the_hosts_mobs() {
        use meerkat::ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach, Unavailable};

        let state = MobMcpState::new_in_memory();
        // Mob ids of this test's own: a mob's supervisor registers
        // `<mob_id>/__mob_supervisor__` in the process-global in-process
        // comms registry, so two tests that create one id while both run
        // collide with `ParticipantNameOccupied`.
        let ops = worker_mob(&state, "write-ops", &["anna", "boris", "carl"]).await;
        let side = worker_mob(&state, "write-side", &["helper"]).await;
        state
            .mob_wire(
                &ops,
                AgentIdentity::from("anna"),
                meerkat_mob::PeerTarget::Local(AgentIdentity::from("boris")),
            )
            .await
            .expect("anna and boris are wired");
        let anna = session_held_by(&state, &ops, "anna").await;
        let boris = session_held_by(&state, &ops, "boris").await;
        let carl = session_held_by(&state, &ops, "carl").await;
        let helper = session_held_by(&state, &side, "helper").await;
        let nobodys = meerkat_core::types::SessionId::new();

        for (case, writer, target, expected) in [
            (
                "a wired member",
                &anna,
                send_to("write-ops", "boris"),
                Accepted,
            ),
            (
                "the wired member back",
                &boris,
                send_to("write-ops", "anna"),
                Accepted,
            ),
            ("itself", &anna, send_to("write-ops", "anna"), Accepted),
            (
                "an unwired member",
                &anna,
                send_to("write-ops", "carl"),
                OutOfReach,
            ),
            (
                "a name no member holds",
                &anna,
                send_to("write-ops", "nobody"),
                OutOfReach,
            ),
            (
                "a mob the host does not hold",
                &anna,
                send_to("elsewhere", "boris"),
                OutOfReach,
            ),
            (
                "a member of another mob",
                &anna,
                send_to("write-side", "helper"),
                OutOfReach,
            ),
            (
                "another mob's member, the other way",
                &helper,
                send_to("write-ops", "anna"),
                OutOfReach,
            ),
            (
                "a fork of a wired member",
                &anna,
                fork_of("write-ops", "boris"),
                Accepted,
            ),
            (
                "a fork of an unwired member",
                &anna,
                fork_of("write-ops", "carl"),
                OutOfReach,
            ),
            (
                "a wired member by identity",
                &anna,
                identity_of("write-ops", "boris"),
                Accepted,
            ),
            (
                "an unwired member by identity",
                &anna,
                identity_of("write-ops", "carl"),
                OutOfReach,
            ),
            ("its own session", &anna, session_of(&anna), Accepted),
            (
                "a wired member's session",
                &anna,
                session_of(&boris),
                Accepted,
            ),
            (
                "an unwired member's session",
                &anna,
                session_of(&carl),
                OutOfReach,
            ),
            (
                "a session no member holds",
                &anna,
                session_of(&nobodys),
                OutOfReach,
            ),
            (
                "a writer no member is",
                &nobodys,
                send_to("write-ops", "carl"),
                NotAMember,
            ),
            (
                "a writer no member is, for a member's session",
                &nobodys,
                session_of(&carl),
                NotAMember,
            ),
            (
                "a writer no member is, for its own session",
                &nobodys,
                session_of(&nobodys),
                NotAMember,
            ),
        ] {
            assert_eq!(
                state.judge_schedule_write(writer, &target).await,
                expected,
                "{case}"
            );
        }

        let judge = MobScheduleWriteJudge::new(&state);
        assert_eq!(
            meerkat::ScheduleWriteJudge::judge_schedule_write(
                &judge,
                &anna,
                &send_to("write-ops", "carl")
            )
            .await,
            OutOfReach,
            "the host's judge answers as its mob state does"
        );
        let no_mobs = MobScheduleWriteJudge::over(|| JudgedMobState::NoMobs);
        assert_eq!(
            meerkat::ScheduleWriteJudge::judge_schedule_write(
                &no_mobs,
                &anna,
                &send_to("write-ops", "carl")
            )
            .await,
            NotAMember,
            "a host without mobs holds no member"
        );
        drop(state);
        assert_eq!(
            meerkat::ScheduleWriteJudge::judge_schedule_write(
                &judge,
                &anna,
                &send_to("write-ops", "carl")
            )
            .await,
            Unavailable,
            "a stopped host's reach is never read as in reach"
        );
    }

    fn acting_in(mob: &str, form: &str) -> TargetBinding {
        let target = match form {
            "flow" => serde_json::json!({
                "target_kind": "mob",
                "type": "flow",
                "mob_id": mob,
                "flow_id": "daily",
                "params": {},
            }),
            _ => serde_json::json!({
                "target_kind": "mob",
                "type": "spawn_helper",
                "mob_id": mob,
                "member_id": "scheduled-helper",
                "prompt": "Look at the queue.",
            }),
        };
        serde_json::from_value(target).expect("the target decodes")
    }

    /// A schedule that has the host act in a mob (spawn a helper there, run
    /// one of its flows) is a member's to write for its own mob. A member
    /// of another mob that did not create that mob is out of reach, as for
    /// a mob the host does not hold. A turn of a session no member holds
    /// is not a member's write.
    #[tokio::test]
    async fn a_members_schedule_that_acts_in_a_mob_is_judged_by_whose_mob_it_is() {
        use meerkat::ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach};

        let state = MobMcpState::new_in_memory();
        // Mob ids of this test's own, as in the test above: the two run
        // as threads of one process and each creates its mobs.
        let ops = worker_mob(&state, "acts-ops", &["anna"]).await;
        let side = worker_mob(&state, "acts-side", &["helper"]).await;
        let anna = session_held_by(&state, &ops, "anna").await;
        let helper = session_held_by(&state, &side, "helper").await;
        let nobodys = meerkat_core::types::SessionId::new();

        for (case, writer, mob, expected) in [
            ("its own mob", &anna, "acts-ops", Accepted),
            (
                "another mob it did not create",
                &helper,
                "acts-ops",
                OutOfReach,
            ),
            ("another mob, the other way", &anna, "acts-side", OutOfReach),
            (
                "a mob the host does not hold",
                &anna,
                "elsewhere",
                OutOfReach,
            ),
            ("a writer no member is", &nobodys, "acts-ops", NotAMember),
        ] {
            for form in ["spawn_helper", "flow"] {
                assert_eq!(
                    state
                        .judge_schedule_write(writer, &acting_in(mob, form))
                        .await,
                    expected,
                    "{form} in {case}"
                );
            }
        }
    }
}
