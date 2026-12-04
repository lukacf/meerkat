//! Schedule-target projection for the remote member host.
//!
//! The host actor remains the sole residency authority. This adapter only
//! resolves stable mob-member schedule identities through the actor's watch
//! projection; it never searches durable sessions or performs recovery.

use async_trait::async_trait;
use tokio::sync::watch;

use meerkat::surface::{
    NoopScheduleMobHost, SurfaceScheduleMobHost, parse_mob_member_schedule_identity,
};
use meerkat::{
    DeliveryDispatch, ExistingDelivery, ExistingDeliveryAnswer, IdentityTargetBinding,
    MobTargetBinding, Occurrence, ScheduleDeliveryIdentity, ScheduleDomainError,
    ScheduleWriteJudge, ScheduleWriteVerdict, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome,
};
use meerkat_core::types::SessionId;

use super::host_observation::{HostObservationProjection, SessionObservationFacts};

enum ProjectedMobMember {
    Unrelated,
    Missing { mob_id: String, member: String },
    Ready(SessionId),
}

/// Schedule-mob adapter backed only by the host actor's residency projection.
///
/// Ordinary mob targets remain unsupported on a member host. Stable
/// `mob_member:` identities are recognized here so the shared schedule adapter
/// can deliver to the exact actor-published session through its ordinary
/// session-delivery path.
pub struct HostObservationScheduleMobHost {
    projection_rx: watch::Receiver<HostObservationProjection>,
    unsupported_mob_host: NoopScheduleMobHost,
}

impl HostObservationScheduleMobHost {
    pub fn new(
        projection_rx: watch::Receiver<HostObservationProjection>,
        unsupported_mob_detail: impl Into<String>,
    ) -> Self {
        Self {
            projection_rx,
            unsupported_mob_host: NoopScheduleMobHost::new(unsupported_mob_detail),
        }
    }

    fn project_identity(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<ProjectedMobMember, String> {
        let Some(identity) = parse_mob_member_schedule_identity(binding.identity()) else {
            return Ok(ProjectedMobMember::Unrelated);
        };

        let projection = self.projection_rx.borrow();
        let mut resolved = None;
        for (session_key, facts) in &projection.sessions {
            let facts_match =
                facts.mob_id == identity.mob_id && facts.agent_identity == identity.member;
            let incarnation_matches = facts.incarnation.mob_id == identity.mob_id
                && facts.incarnation.agent_identity == identity.member;
            if !facts_match && !incarnation_matches {
                continue;
            }

            validate_projection_row(session_key, facts).map_err(|detail| {
                format!(
                    "host observation projection for mob member '{}/{}' is corrupt: {detail}",
                    identity.mob_id, identity.member
                )
            })?;
            let session_id = SessionId::parse(session_key).map_err(|error| {
                format!(
                    "host observation projection for mob member '{}/{}' has invalid session id '{}': {error}",
                    identity.mob_id, identity.member, session_key
                )
            })?;
            if session_id.to_string() != session_key.as_str() {
                return Err(format!(
                    "host observation projection for mob member '{}/{}' has non-canonical session id '{}'",
                    identity.mob_id, identity.member, session_key
                ));
            }
            if let Some(previous) = resolved {
                return Err(format!(
                    "host observation projection contains duplicate resident sessions for mob member '{}/{}': '{}' and '{}'",
                    identity.mob_id, identity.member, previous, session_id
                ));
            }
            resolved = Some(session_id);
        }

        Ok(match resolved {
            Some(session_id) => ProjectedMobMember::Ready(session_id),
            None => ProjectedMobMember::Missing {
                mob_id: identity.mob_id,
                member: identity.member,
            },
        })
    }
}

fn validate_projection_row(
    session_key: &str,
    facts: &SessionObservationFacts,
) -> Result<(), String> {
    let incarnation = &facts.incarnation;
    if session_key != incarnation.member_session_id {
        return Err(format!(
            "session map key '{}' does not match incarnation session '{}'",
            session_key, incarnation.member_session_id
        ));
    }
    if facts.mob_id != incarnation.mob_id
        || facts.agent_identity != incarnation.agent_identity
        || facts.generation != incarnation.generation
        || facts.fence_token != incarnation.fence_token
    {
        return Err("row facts do not match the exact published incarnation".to_string());
    }
    Ok(())
}

#[async_trait]
impl SurfaceScheduleMobHost for HostObservationScheduleMobHost {
    async fn probe_mob_target(
        &self,
        binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        self.unsupported_mob_host.probe_mob_target(binding).await
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        self.unsupported_mob_host
            .deliver_mob_target(occurrence, identity, binding)
            .await
    }

    async fn probe_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        match self
            .project_identity(binding)
            .map_err(ScheduleDomainError::ProbeFailed)?
        {
            ProjectedMobMember::Unrelated => Ok(None),
            ProjectedMobMember::Ready(_) => Ok(Some(TargetProbeOutcome::Ready)),
            ProjectedMobMember::Missing { mob_id, member } => {
                Ok(Some(TargetProbeOutcome::Missing {
                    detail: Some(format!(
                        "mob member '{member}' in mob '{mob_id}' is not resident on this host"
                    )),
                }))
            }
        }
    }

    async fn resolve_identity_target(
        &self,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        match self
            .project_identity(binding)
            .map_err(ScheduleDomainError::Internal)?
        {
            ProjectedMobMember::Unrelated => Ok(None),
            ProjectedMobMember::Ready(session_id) => Ok(Some(session_id)),
            ProjectedMobMember::Missing { mob_id, member } => {
                Err(ScheduleDomainError::Internal(format!(
                    "mob member '{member}' in mob '{mob_id}' is no longer resident on this host"
                )))
            }
        }
    }

    async fn deliver_identity_target(
        &self,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<DeliveryDispatch>, ScheduleDomainError> {
        // Resolution above binds the exact session. The shared adapter then
        // uses the ordinary session host so there is only one delivery seam.
        Ok(None)
    }

    /// The member host resolves a resident identity to its actor-published
    /// session; it does not admit a separate mob wake. The wrapped host's
    /// `None` leaves that resolution to this adapter before the session host.
    async fn deliver_identity_wake(
        &self,
        schedule_id: &meerkat::ScheduleId,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<meerkat::surface::IdentityWakeDelivery>, ScheduleDomainError> {
        self.unsupported_mob_host
            .deliver_identity_wake(schedule_id, identity, binding)
            .await
    }

    /// A redelivery takes the ordinary delivery's route: the resolution
    /// above binds the exact session, and the session host's existing-only
    /// admission answers from that session's earlier input. The trait
    /// default answers an unproven late redelivery to a resident member not
    /// admitted, without that read.
    async fn deliver_existing_identity_target(
        &self,
        _occurrence: &Occurrence,
        _identity: &ScheduleDeliveryIdentity,
        _binding: &IdentityTargetBinding,
        _existing: ExistingDelivery,
    ) -> Result<Option<ExistingDeliveryAnswer>, ScheduleDomainError> {
        Ok(None)
    }
}

/// The member host's judge of the schedule writes its sessions' turns make
/// ([`ScheduleWriteJudge`]), over the host actor's residency projection.
///
/// A member host holds no wiring fact: a mob's wiring lives with its
/// controlling host. So the only member a schedule written here may name is
/// the member its writer is resident as: by that member's stable
/// `mob_member:` identity, by a member target, or by the writer's own
/// session. A schedule that names any other member (resident here or not,
/// of the writer's mob or of another, or a name no member holds) is out of
/// reach, with one answer for all of them. So is a schedule for another
/// session when a resident member writes it or a resident member holds that
/// session. A target that has a host act in a mob (a helper to spawn, a
/// flow) is accepted for a resident member's own mob only; this host runs
/// none of them. A host runnable, a session created on demand and an
/// identity that names no mob member are no member's matter and are not
/// judged here.
///
/// The schedule tools are composed before the host actor exists, so the
/// judge starts unbound: until [`Self::bind_residents`] hands it the
/// actor's projection, a session's write is unavailable, never taken.
#[derive(Default)]
pub struct HostResidentScheduleWriteJudge {
    residents: std::sync::OnceLock<watch::Receiver<HostObservationProjection>>,
}

impl HostResidentScheduleWriteJudge {
    /// A judge that does not know the residents yet.
    #[must_use]
    pub fn unbound() -> Self {
        Self::default()
    }

    /// The host actor's residency projection. The first binding stands.
    pub fn bind_residents(&self, residents: watch::Receiver<HostObservationProjection>) {
        let _ = self.residents.set(residents);
    }

    fn judge(&self, writer_session: &SessionId, target: &TargetBinding) -> ScheduleWriteVerdict {
        use ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach, Unavailable};
        let Some(residents) = self.residents.get() else {
            return Unavailable;
        };
        let projection = residents.borrow();
        let writer_key = writer_session.to_string();
        // The member the writer's session is resident as, if it is one.
        let writer = match projection.sessions.get(&writer_key) {
            Some(facts) if validate_projection_row(&writer_key, facts).is_err() => {
                return Unavailable;
            }
            Some(facts) => Some((facts.mob_id.as_str(), facts.agent_identity.as_str())),
            None => None,
        };
        let only_itself = |mob_id: &str, member: &str| {
            if writer == Some((mob_id, member)) {
                Accepted
            } else {
                OutOfReach
            }
        };
        let verdict = match target {
            TargetBinding::Identity(binding) => {
                match parse_mob_member_schedule_identity(binding.identity()) {
                    Some(named) => only_itself(&named.mob_id, &named.member),
                    None => Accepted,
                }
            }
            TargetBinding::Mob(binding) => match binding.as_ref() {
                MobTargetBinding::Member {
                    mob_id, member_id, ..
                } => only_itself(mob_id.as_str(), member_id.as_str()),
                MobTargetBinding::ForkHelper {
                    mob_id,
                    source_member_id,
                    ..
                } => only_itself(mob_id.as_str(), source_member_id.as_str()),
                MobTargetBinding::SpawnHelper { mob_id, .. }
                | MobTargetBinding::Flow { mob_id, .. } => match writer {
                    Some((own_mob, _)) if own_mob != mob_id.as_str() => OutOfReach,
                    _ => Accepted,
                },
            },
            TargetBinding::Session(binding) => {
                let session_id = match binding.as_ref() {
                    SessionTargetBinding::ExactSession { session_id, .. }
                    | SessionTargetBinding::ResumableSession { session_id, .. } => session_id,
                    SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: Some(session_id),
                        ..
                    } => session_id,
                    SessionTargetBinding::MaterializeOnDemandSession {
                        bound_session_id: None,
                        ..
                    } => {
                        return if writer.is_some() {
                            Accepted
                        } else {
                            NotAMember
                        };
                    }
                };
                if session_id == writer_session {
                    Accepted
                } else if writer.is_some()
                    || projection.sessions.contains_key(&session_id.to_string())
                {
                    OutOfReach
                } else {
                    Accepted
                }
            }
            TargetBinding::HostRunnable(_) => Accepted,
        };
        // A session that is no resident member is no member here: what this
        // host would have taken from it is answered as no member's write.
        if writer.is_none() && verdict == Accepted {
            NotAMember
        } else {
            verdict
        }
    }
}

#[async_trait]
impl ScheduleWriteJudge for HostResidentScheduleWriteJudge {
    async fn judge_schedule_write(
        &self,
        writer_session: &SessionId,
        target: &TargetBinding,
    ) -> ScheduleWriteVerdict {
        self.judge(writer_session, target)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use meerkat::surface::{SurfaceScheduleMobHost as _, mob_member_schedule_identity};
    use meerkat::{
        IdentityTargetBinding, MobTargetBinding, ScheduledMobAction, ScheduledSessionAction,
        TargetProbeOutcome,
    };
    use meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation;
    use meerkat_core::{ContentInput, MobMemberBinding, SessionId};
    use tokio::sync::watch;

    use super::{HostObservationProjection, HostObservationScheduleMobHost};
    use crate::runtime::host_observation::SessionObservationFacts;

    const UNSUPPORTED_DETAIL: &str = "ordinary mob targets are controller-host only";

    fn mob_target(target: serde_json::Value) -> meerkat::TargetBinding {
        serde_json::from_value(target).expect("the target decodes")
    }

    /// The member host's judge takes a member target for the member its
    /// writer is resident as only, and a target that has a host act in a mob
    /// for a resident member's own mob only. A session that is no resident
    /// member names no member. Before the residents are bound, and for a
    /// writer whose row does not match its incarnation, the answer is
    /// unavailable.
    #[tokio::test]
    async fn the_resident_judge_takes_a_mob_target_for_the_writer_itself_only() {
        use meerkat::ScheduleWriteJudge as _;
        use meerkat::ScheduleWriteVerdict::{Accepted, NotAMember, OutOfReach, Unavailable};

        let (anna, boris, visitor) = (SessionId::new(), SessionId::new(), SessionId::new());
        let session = |session_id: &SessionId| {
            mob_target(serde_json::json!({
                "target_kind": "session",
                "type": "resumable_session",
                "session_id": session_id.to_string(),
                "action": { "type": "prompt", "prompt": "Run the report." },
            }))
        };
        let member = |mob: &str, member: &str| {
            mob_target(serde_json::json!({
                "target_kind": "mob",
                "type": "member",
                "mob_id": mob,
                "member_id": member,
                "action": { "type": "send", "content": "A scheduled note." },
            }))
        };
        let flow = |mob: &str| {
            mob_target(serde_json::json!({
                "target_kind": "mob",
                "type": "flow",
                "mob_id": mob,
                "flow_id": "daily",
                "params": {},
            }))
        };
        let helper = |mob: &str| {
            mob_target(serde_json::json!({
                "target_kind": "mob",
                "type": "spawn_helper",
                "mob_id": mob,
                "member_id": "scheduled-helper",
                "prompt": "Look at the queue.",
            }))
        };

        let judge = super::HostResidentScheduleWriteJudge::unbound();
        assert_eq!(
            judge
                .judge_schedule_write(&anna, &member("desk", "anna"))
                .await,
            Unavailable,
            "who is resident is not known yet"
        );
        let (_projection_tx, projection_rx) = watch::channel(HostObservationProjection {
            sessions: BTreeMap::from([
                (anna.to_string(), observation_row(&anna, "desk", "anna")),
                (boris.to_string(), observation_row(&boris, "desk", "boris")),
            ]),
        });
        judge.bind_residents(projection_rx);
        for (target, verdict, case) in [
            (member("desk", "anna"), Accepted, "itself"),
            (member("desk", "boris"), OutOfReach, "another resident"),
            (
                member("yard", "anna"),
                OutOfReach,
                "its name in another mob",
            ),
            (
                member("desk", "nobody"),
                OutOfReach,
                "a name no member holds",
            ),
            (flow("desk"), Accepted, "a flow of its own mob"),
            (flow("yard"), OutOfReach, "a flow of another mob"),
            (helper("desk"), Accepted, "a helper in its own mob"),
            (helper("yard"), OutOfReach, "a helper in another mob"),
        ] {
            assert_eq!(
                judge.judge_schedule_write(&anna, &target).await,
                verdict,
                "a resident member's schedule for {case}"
            );
        }
        assert_eq!(
            judge
                .judge_schedule_write(&visitor, &member("desk", "anna"))
                .await,
            OutOfReach,
            "a session that is no resident member names no member"
        );
        assert_eq!(
            judge.judge_schedule_write(&visitor, &session(&anna)).await,
            OutOfReach,
            "nor a resident member's session"
        );
        for (target, case) in [
            (session(&visitor), "its own session"),
            (session(&SessionId::new()), "a session no resident holds"),
            (flow("desk"), "a flow"),
        ] {
            assert_eq!(
                judge.judge_schedule_write(&visitor, &target).await,
                NotAMember,
                "a session that is no resident member is no member here: {case}"
            );
        }

        let mut unmatched = observation_row(&anna, "desk", "anna");
        unmatched.generation += 1;
        let judge = super::HostResidentScheduleWriteJudge::unbound();
        let (_projection_tx, projection_rx) = watch::channel(HostObservationProjection {
            sessions: BTreeMap::from([(anna.to_string(), unmatched)]),
        });
        judge.bind_residents(projection_rx);
        assert_eq!(
            judge
                .judge_schedule_write(&anna, &member("desk", "anna"))
                .await,
            Unavailable,
            "a writer whose row does not match its incarnation is not read as resident"
        );
    }

    fn identity_binding(mob_id: &str, member: &str) -> IdentityTargetBinding {
        let identity = mob_member_schedule_identity(&MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: "worker".to_string(),
            member: member.to_string(),
        });
        IdentityTargetBinding::resumable(
            identity,
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("scheduled work".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        )
    }

    fn observation_row(
        session_id: &SessionId,
        mob_id: &str,
        member: &str,
    ) -> SessionObservationFacts {
        SessionObservationFacts {
            incarnation: BridgeMemberIncarnation {
                mob_id: mob_id.to_string(),
                agent_identity: member.to_string(),
                host_id: "host-1".to_string(),
                binding_generation: 7,
                member_session_id: session_id.to_string(),
                generation: 3,
                fence_token: 11,
            },
            mob_id: mob_id.to_string(),
            agent_identity: member.to_string(),
            generation: 3,
            fence_token: 11,
            generation_start_seq: 1,
            pending_turns: Vec::new(),
            turn_outcomes: Vec::new(),
        }
    }

    fn host(projection: HostObservationProjection) -> HostObservationScheduleMobHost {
        let (_projection_tx, projection_rx) = watch::channel(projection);
        HostObservationScheduleMobHost::new(projection_rx, UNSUPPORTED_DETAIL)
    }

    #[tokio::test]
    async fn resolves_exact_actor_published_session() {
        let session_id = SessionId::new();
        let adapter = host(HostObservationProjection {
            sessions: BTreeMap::from([(
                session_id.to_string(),
                observation_row(&session_id, "mob-1", "worker-1"),
            )]),
        });
        let binding = identity_binding("mob-1", "worker-1");

        assert!(matches!(
            adapter.probe_identity_target(&binding).await,
            Ok(Some(TargetProbeOutcome::Ready))
        ));
        assert_eq!(
            adapter
                .resolve_identity_target(&binding)
                .await
                .expect("projection resolution"),
            Some(session_id)
        );
    }

    #[tokio::test]
    async fn recognized_missing_member_is_typed_missing_and_never_delegated() {
        let adapter = host(HostObservationProjection::default());
        let binding = identity_binding("mob-1", "missing-worker");

        assert!(matches!(
            adapter.probe_identity_target(&binding).await,
            Ok(Some(TargetProbeOutcome::Missing { .. }))
        ));
        assert!(adapter.resolve_identity_target(&binding).await.is_err());
    }

    #[tokio::test]
    async fn unrelated_identity_is_left_to_the_shared_session_adapter() {
        let adapter = host(HostObservationProjection::default());
        let binding = IdentityTargetBinding::resumable(
            "external:user-1",
            ScheduledSessionAction::Event {
                event_type: "tick".to_string(),
                payload: serde_json::json!({}),
                render_metadata: None,
            },
        );

        assert!(matches!(
            adapter.probe_identity_target(&binding).await,
            Ok(None)
        ));
        assert_eq!(
            adapter
                .resolve_identity_target(&binding)
                .await
                .expect("unrelated identity delegation"),
            None
        );
    }

    #[tokio::test]
    async fn ordinary_mob_targets_preserve_noop_rejection() {
        let adapter = host(HostObservationProjection::default());
        let binding = MobTargetBinding::Member {
            mob_id: "mob-1".to_string(),
            member_id: "worker-1".to_string(),
            action: ScheduledMobAction::Send {
                content: ContentInput::Text("work".to_string()),
                render_metadata: None,
            },
        };

        let probe = adapter
            .probe_mob_target(&binding)
            .await
            .expect("noop mob probe");
        let TargetProbeOutcome::Missing { detail } = probe else {
            panic!("expected delegated no-op rejection, got {probe:?}");
        };
        assert_eq!(detail.as_deref(), Some(UNSUPPORTED_DETAIL));
    }

    #[tokio::test]
    async fn duplicate_or_inconsistent_matching_rows_fail_closed() {
        let first = SessionId::new();
        let second = SessionId::new();
        let duplicate = host(HostObservationProjection {
            sessions: BTreeMap::from([
                (
                    first.to_string(),
                    observation_row(&first, "mob-1", "worker-1"),
                ),
                (
                    second.to_string(),
                    observation_row(&second, "mob-1", "worker-1"),
                ),
            ]),
        });
        let binding = identity_binding("mob-1", "worker-1");
        assert!(duplicate.resolve_identity_target(&binding).await.is_err());

        let mut corrupt_row = observation_row(&first, "mob-1", "worker-1");
        corrupt_row.incarnation.member_session_id = second.to_string();
        let corrupt = host(HostObservationProjection {
            sessions: BTreeMap::from([(first.to_string(), corrupt_row)]),
        });
        assert!(corrupt.probe_identity_target(&binding).await.is_err());
    }

    /// A redelivery to a resident member takes the ordinary delivery's
    /// route, the session host's existing-only admission on the exact
    /// session, for an admitted and for an unproven late one alike. The
    /// trait default answered the unproven late one not admitted without
    /// reading the session's earlier input.
    #[tokio::test]
    async fn a_redelivery_to_a_resident_member_is_the_session_hosts() {
        let session_id = SessionId::new();
        let adapter = host(HostObservationProjection {
            sessions: BTreeMap::from([(
                session_id.to_string(),
                observation_row(&session_id, "mob-1", "worker-1"),
            )]),
        });
        let binding = identity_binding("mob-1", "worker-1");
        let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
            name: Some("member-host-redelivery".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
                start_at_utc: chrono::Utc::now(),
                every_seconds: 60,
                end_at_utc: None,
            }),
            target: meerkat::TargetBinding::Identity(Box::new(binding.clone())),
            misfire_policy: meerkat::MisfirePolicy::Skip,
            overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat::MissingTargetPolicy::Skip,
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .expect("an identity target schedule");
        let occurrence = meerkat::Occurrence::planned_from_schedule(
            &schedule,
            meerkat::OccurrenceOrdinal(0),
            chrono::Utc::now(),
        )
        .expect("the occurrence plans");
        let delivery_identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);

        for existing in [
            meerkat::ExistingDelivery::Admitted,
            meerkat::ExistingDelivery::UnprovenLate,
        ] {
            assert!(
                adapter
                    .deliver_existing_identity_target(
                        &occurrence,
                        &delivery_identity,
                        &binding,
                        existing,
                    )
                    .await
                    .expect("the member host answers")
                    .is_none(),
                "a {existing:?} redelivery to a resident member is the session host's"
            );
        }
    }
}
