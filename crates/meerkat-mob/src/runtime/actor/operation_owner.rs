//! The record of a member's operation owner on the mob's actor: the mark
//! that the owner ended, its removal when that end was not applied, and the
//! host's release of the member from its owner.
//!
//! One function writes it (`MobActor::record_member_operation_owner`): it
//! asks MobMachine with the word's input, and when the machine changes the
//! member's fact it stores the record and then commits the machine's step.
//! Nothing else writes the record, and nothing else names its stored form.
//!
//! A lift of the hold (the release, and the removal of a mark whose end was
//! not applied) is aimed at one incarnation of the member on its session:
//! the runtime id, the fence token and the session MobMachine held for the
//! member when the lift was admitted or when the mark was sent. MobMachine
//! takes a lift aimed at another incarnation and changes nothing.

use super::*;

/// The incarnation of a member a lift of the hold is aimed at, as
/// MobMachine held it at one actor step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) struct MemberIncarnationPin {
    pub(in crate::runtime) agent_runtime_id: mob_dsl::AgentRuntimeId,
    pub(in crate::runtime) fence_token: mob_dsl::FenceToken,
    /// The session the member sat on; `None` for a member bound to none.
    pub(in crate::runtime) session_id: Option<mob_dsl::SessionId>,
}

impl MemberIncarnationPin {
    /// The incarnation a scoped release names.
    pub(in crate::runtime) fn of_scope(scope: &crate::runtime::MemberDeliveryScope) -> Self {
        Self {
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(scope.runtime_id()),
            fence_token: mob_dsl::FenceToken::from_domain(scope.fence_token()),
            session_id: Some(mob_dsl::SessionId::from_domain(scope.session_id())),
        }
    }
}

/// A member a mark was newly recorded for, with the incarnation it was
/// recorded at: what the removal of that mark is aimed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) struct MarkedMember {
    pub(in crate::runtime) identity: AgentIdentity,
    pub(in crate::runtime) pin: MemberIncarnationPin,
}

/// What one step records of a member's operation owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) enum MemberOperationOwnerWord {
    /// The registration of the session the member reports its dispatched
    /// work to is ending, or has ended.
    OwnerEnded,
    /// The end an earlier `OwnerEnded` was recorded for was not applied:
    /// the verb that would have ended the owner answered an error. Aimed at
    /// the incarnation the mark was recorded at.
    OwnerEndNotApplied(MemberIncarnationPin),
    /// The host released the member from its operation owner.
    Released {
        /// The release named the member's incarnation
        /// (`MobHandle::release_member_from_operation_owner_at_scope`).
        conditioned: bool,
        /// The release closed the member's live registration.
        closed_live_registration: bool,
        /// The member reports its dispatched work to an owner
        /// (`MobActor::member_reports_to_an_operation_owner`).
        reports_to_owner: bool,
        /// The incarnation the release is aimed at, on its session.
        agent_runtime_id: mob_dsl::AgentRuntimeId,
        fence_token: mob_dsl::FenceToken,
        session_id: mob_dsl::SessionId,
    },
}

impl MobActor {
    /// Whether MobMachine holds the member under `identity` marked as one
    /// whose operation owner ended and not released from it by its host:
    /// the machine's own condition for refusing a wake of the member.
    pub(in crate::runtime) fn member_held_since_its_operation_owner_ended(
        &self,
        identity: &AgentIdentity,
    ) -> bool {
        let state = self.dsl_authority.state();
        let agent_identity = mob_dsl::AgentIdentity::from_domain(identity);
        state.member_operation_owner_ended.contains(&agent_identity)
            && !state.member_released_from_owner.contains(&agent_identity)
    }

    /// The incarnation MobMachine holds for the member seated under
    /// `identity` at this step: `None` for a name no member is seated
    /// under.
    pub(in crate::runtime) fn member_incarnation_pin(
        &self,
        identity: &AgentIdentity,
    ) -> Option<MemberIncarnationPin> {
        let state = self.dsl_authority.state();
        let agent_identity = mob_dsl::AgentIdentity::from_domain(identity);
        Some(MemberIncarnationPin {
            agent_runtime_id: state.identity_to_runtime.get(&agent_identity)?.clone(),
            fence_token: *state.identity_runtime_fence_tokens.get(&agent_identity)?,
            session_id: state.member_session_bindings.get(&agent_identity).cloned(),
        })
    }

    /// Record `word` for the member seated under `identity`.
    ///
    /// MobMachine is asked first, in a prepared step: the word's input, in
    /// whatever phase the verb that causes it was admitted. An input the
    /// machine does not take there is the machine's own refusal and is
    /// answered as the error it is; it is never read as nothing to record.
    /// When the machine takes the input and the member's fact does not
    /// change (a member already marked, a member its host released, a
    /// release with nothing to record, a lift aimed at another incarnation
    /// than the one seated), nothing is stored and `Ok(false)` is answered.
    /// When it changes, the record is stored and then the machine's step is
    /// committed: `Ok(true)`.
    ///
    /// A store that refuses the record answers its error with nothing
    /// committed, so the machine never holds a fact the journal does not.
    /// A record that is stored while the machine's commit fails stops the
    /// actor for a cold recovery, as every other durable step whose commit
    /// fails does.
    pub(in crate::runtime) async fn record_member_operation_owner(
        &mut self,
        identity: &AgentIdentity,
        word: MemberOperationOwnerWord,
    ) -> Result<bool, MobError> {
        let agent_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let (input, context) = match &word {
            MemberOperationOwnerWord::OwnerEnded => (
                mob_dsl::MobMachineInput::MarkMemberOperationOwnerEnded {
                    agent_identity: agent_identity.clone(),
                },
                "mark_member_operation_owner_ended",
            ),
            MemberOperationOwnerWord::OwnerEndNotApplied(pin) => (
                mob_dsl::MobMachineInput::UnmarkMemberOperationOwnerEnded {
                    agent_identity: agent_identity.clone(),
                    agent_runtime_id: pin.agent_runtime_id.clone(),
                    fence_token: pin.fence_token,
                    session_id: pin.session_id.clone(),
                },
                "unmark_member_operation_owner_ended",
            ),
            MemberOperationOwnerWord::Released {
                conditioned,
                closed_live_registration,
                reports_to_owner,
                agent_runtime_id,
                fence_token,
                session_id,
            } => (
                mob_dsl::MobMachineInput::ReleaseMemberOperationOwner {
                    agent_identity: agent_identity.clone(),
                    conditioned: *conditioned,
                    closed_live_registration: *closed_live_registration,
                    reports_to_owner: *reports_to_owner,
                    agent_runtime_id: agent_runtime_id.clone(),
                    fence_token: *fence_token,
                    session_id: session_id.clone(),
                },
                "release_member_operation_owner",
            ),
        };
        let prepared = self.prepare_dsl_input_transition(input, context)?;
        let changed = prepared
            .transition
            .effects()
            .iter()
            .any(|effect| match (&word, effect) {
                (
                    MemberOperationOwnerWord::OwnerEnded,
                    mob_dsl::MobMachineEffect::MemberOperationOwnerEndedMarked {
                        agent_identity: marked,
                    },
                ) => marked == &agent_identity,
                (
                    MemberOperationOwnerWord::OwnerEndNotApplied(_),
                    mob_dsl::MobMachineEffect::MemberOperationOwnerEndedUnmarked {
                        agent_identity: unmarked,
                    },
                ) => unmarked == &agent_identity,
                (
                    MemberOperationOwnerWord::Released { .. },
                    mob_dsl::MobMachineEffect::MemberReleasedFromOperationOwner {
                        agent_identity: released,
                    },
                ) => released == &agent_identity,
                _ => false,
            });
        if !changed {
            return Ok(false);
        }
        // The record names the session the member sat on when its fact changed: the session of the
        // incarnation the word is aimed at, or, for the mark, the one MobMachine holds for the member now.
        let (record, session) = match &word {
            MemberOperationOwnerWord::OwnerEnded => (
                crate::event::MemberOperationOwnerRecord::OwnerEnded,
                self.member_incarnation_pin(identity)
                    .and_then(|pin| pin.session_id),
            ),
            MemberOperationOwnerWord::OwnerEndNotApplied(pin) => (
                crate::event::MemberOperationOwnerRecord::OwnerEndNotApplied,
                pin.session_id.clone(),
            ),
            MemberOperationOwnerWord::Released { session_id, .. } => (
                crate::event::MemberOperationOwnerRecord::Released,
                Some(session_id.clone()),
            ),
        };
        let session_id = session
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "the operation owner fact of '{identity}' changed for a member bound to no session; \
                     nothing is recorded and nothing is committed"
                ))
            })
            .and_then(|session| {
                SessionId::parse(&session.0).map_err(|error| {
                    MobError::Internal(format!(
                        "the session MobMachine holds for '{identity}' is invalid: {error}"
                    ))
                })
            })?;
        self.store_member_operation_owner_record(identity, record, session_id)
            .await?;
        if let Err(error) = self.commit_prepared_dsl_transition(prepared) {
            return Err(self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(format!(
                    "the record of the operation owner of '{identity}' is durable but the \
                     machine commit failed; actor is fail-stopping for cold recovery: {error}"
                ))));
        }
        Ok(true)
    }

    /// The one write of the member operation owner record: appended to the
    /// mob's journal as a journal record of its own kind. Nothing else
    /// builds the record's stored form.
    async fn store_member_operation_owner_record(
        &self,
        identity: &AgentIdentity,
        record: crate::event::MemberOperationOwnerRecord,
        session_id: SessionId,
    ) -> Result<(), MobError> {
        self.events
            .append_record(crate::event::NewMobJournalRecord {
                mob_id: self.definition.id.clone(),
                timestamp: None,
                kind: crate::event::MobJournalRecordKind::MemberOperationOwnerRecorded(
                    crate::event::MemberOperationOwnerJournalRecord::new(
                        identity.clone(),
                        record,
                        session_id,
                    ),
                ),
            })
            .await
            .map(|_| ())
            .map_err(MobError::from)
    }

    /// A build edit cannot close an operation owner while any member
    /// reports to it, or while teardown would end work in its own registry.
    /// The quiescent close repeats the registry check under its admission
    /// fence so this observation cannot authorize a racing close.
    pub(super) async fn build_has_dependents(&self, session: &SessionId) -> Result<bool, MobError> {
        if !self
            .members_reporting_to_owner_session(session)
            .await
            .is_empty()
        {
            return Ok(true);
        }
        #[cfg(feature = "runtime-adapter")]
        if let Some(adapter) = self.runtime_adapter.as_ref()
            && let Some(registration) = adapter.current_session_registration_witness(session).await
        {
            let registry = adapter
                .ops_lifecycle_registry_if_current_registration(&registration)
                .await
                .ok_or_else(|| MobError::LifecycleOperationPending {
                    intent: format!("registration of '{session}' changed during an edit"),
                })?;
            return registry.holds_member_operations(session).map_err(|error| {
                MobError::Internal(format!(
                    "cannot read active operations of '{session}': {error}"
                ))
            });
        }
        Ok(false)
    }

    /// The members of this mob whose dispatched work reports to
    /// `owner_session`, a session other than their own: the union of the
    /// members whose live operation binding names that session (the
    /// members it seated that have not been built under their own session
    /// since, whether MobMachine holds them live or not) and the members
    /// whose seating record names it as their operation owner
    /// ([`members_an_owner_end_marks`] selects them over MobMachine's state,
    /// which says who is placed). A member MobMachine holds as placed on a
    /// member host is never among them, and neither is a member that sits
    /// on no session. Sorted by identity.
    pub(in crate::runtime) async fn members_reporting_to_owner_session(
        &self,
        owner_session: &SessionId,
    ) -> Vec<AgentIdentity> {
        #[cfg(feature = "runtime-adapter")]
        let bound = self
            .session_ops_adapter
            .sessions_reporting_to(owner_session);
        #[cfg(not(feature = "runtime-adapter"))]
        let bound: Vec<SessionId> = Vec::new();
        let roster = self.roster.read().await;
        let seat_records: Vec<Option<crate::MemberSeat>> = roster
            .list_all()
            .map(|entry| roster.member_seat(&entry.agent_identity))
            .collect();
        members_an_owner_end_marks(
            self.dsl_authority.state(),
            roster
                .list_all()
                .zip(&seat_records)
                .map(|(entry, seat_record)| MemberOwnerFacts {
                    identity: &entry.agent_identity,
                    session: entry.member_ref.bridge_session_id(),
                    seat_owner_session: seat_record
                        .as_ref()
                        .and_then(crate::MemberSeat::operation_owner_session),
                }),
            &bound,
            owner_session,
        )
    }

    /// Mark every member whose dispatched work reports to `owner_session`
    /// as a member whose operation owner ended, before that owner's
    /// registration is ended: the members the marks were newly recorded
    /// for, each with the incarnation MobMachine held for it at that step,
    /// in the order they were recorded. A record that cannot be stored ends
    /// the step: the marks already recorded for it are taken back and the
    /// store's error is answered, so the owner is not ended on a mark that
    /// is not durable.
    pub(in crate::runtime) async fn mark_members_reporting_to(
        &mut self,
        owner_session: &SessionId,
    ) -> Result<Vec<MarkedMember>, MobError> {
        let members = self.members_reporting_to_owner_session(owner_session).await;
        let mut marked = Vec::new();
        for identity in members {
            // Read before the mark is sent, in the same actor step: the
            // removal of this mark is aimed at exactly this incarnation.
            let Some(pin) = self.member_incarnation_pin(&identity) else {
                continue;
            };
            match self
                .record_member_operation_owner(&identity, MemberOperationOwnerWord::OwnerEnded)
                .await
            {
                Ok(true) => marked.push(MarkedMember { identity, pin }),
                Ok(false) => {}
                Err(error) => {
                    self.take_back_operation_owner_marks(&marked).await;
                    return Err(error);
                }
            }
        }
        Ok(marked)
    }

    /// The registration of `owner_session` has ended (its operations
    /// registry is retired): mark every member whose dispatched work
    /// reports to it as a member whose operation owner ended. Nothing is
    /// taken back here: the owner has ended, so a mark that cannot be
    /// stored leaves the others standing, and the first such error is
    /// answered after every member was tried.
    pub(in crate::runtime) async fn mark_members_of_ended_owner(
        &mut self,
        owner_session: &SessionId,
    ) -> Result<(), MobError> {
        let members = self.members_reporting_to_owner_session(owner_session).await;
        let mut first_error = None;
        for identity in members {
            if let Err(error) = self
                .record_member_operation_owner(&identity, MemberOperationOwnerWord::OwnerEnded)
                .await
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// A dispatch of the member seated under `identity` was refused because
    /// the registry its dispatched work reports to is retired. When the
    /// member's operation binding still holds that retired registry, the
    /// member is marked as one whose operation owner ended: an end that no
    /// verb of this mob made (the runtime's own close of the owner's
    /// registration, or the end of an owner that is no member of this mob)
    /// is recorded here, where a dispatch met it. A member already marked,
    /// one its host released, one placed on a member host and one that was
    /// bound again since are left as they are. A mark that cannot be
    /// recorded is logged: the dispatch stays refused by the retired
    /// registry, and the next refused dispatch asks again. The same step is
    /// taken, with no dispatch, for each reporter of a registration whose
    /// release the runtime published
    /// ([`Self::mark_reporters_of_released_registration`]).
    ///
    /// Nobody is marked here once the mob's admission is closed. A shutdown
    /// unregisters every member, and the runtime publishes each release
    /// while the actor still takes commands: those ends are the mob's own
    /// exit, which holds nobody, and the next load serves the member as
    /// before. After an idle close, a stand-down or the last owner's
    /// release the mob stays loaded and serves teardown verbs, retirement,
    /// cancellation and completions, and takes no new dispatch. An owner's
    /// registration that ends there without a verb's own mark is recorded
    /// nowhere, and the next load does not hold the reporter. A retire of
    /// the owner there still marks: its own mark does not pass through
    /// here.
    ///
    /// Limits. A reporter whose operation owner is no member of this mob is
    /// marked at its first refused dispatch while the mob's admission is
    /// open. One that is revived or loaded again before a dispatch meets
    /// the refusal (after its own unload in the same process, or in a new
    /// process) is not marked: it is bound under its own session and
    /// served. One marked at a refused dispatch stays held after a restart,
    /// until its host releases it by name. In a mob whose admission is
    /// closed and which stays loaded, an end of an owner's registration
    /// that no verb of the mob marked is not recorded; the reporter is
    /// served at the next load. A reporter set aside for the rebuild of
    /// its owner's exact registration has no active binding to the retired
    /// registry. It waits for a serving replacement without recording a hold.
    pub(in crate::runtime) async fn mark_member_refused_by_ended_owner(
        &mut self,
        identity: &AgentIdentity,
    ) {
        #[cfg(feature = "runtime-adapter")]
        {
            // The mob's admission is closed: it is on its way out (a
            // shutdown, a destroy, a fail-stop), or it stays loaded and
            // serves teardown verbs, retirement, cancellation and
            // completions (an idle close, a stand-down, the last owner's
            // release). Either way no hold is recorded from here.
            if self.admission_closed.is_some() {
                return;
            }
            if crate::runtime::member_runtime_is_host_owned(self.dsl_authority.state(), identity) {
                return;
            }
            let Some(session) = self
                .member_incarnation_pin(identity)
                .and_then(|pin| pin.session_id)
                .and_then(|session| SessionId::parse(&session.0).ok())
            else {
                return;
            };
            if !self
                .session_ops_adapter
                .session_reports_to_a_retired_owner(&session)
            {
                return;
            }
            if let Err(error) = self
                .record_member_operation_owner(identity, MemberOperationOwnerWord::OwnerEnded)
                .await
            {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    error = %error,
                    "a dispatch was refused because the member's operation owner ended and the mark could not be recorded; the next refused dispatch asks again"
                );
            }
        }
        #[cfg(not(feature = "runtime-adapter"))]
        let _ = identity;
    }

    /// The runtime published the release of the registration of
    /// `agent_runtime_id`, and MobMachine took it (as a release of the
    /// member's materialization or as a stale one). When that runtime is a
    /// member's of this mob, every member whose live operation binding names
    /// that member's session as its owner is asked for
    /// ([`Self::mark_member_refused_by_ended_owner`]): one whose binding
    /// holds a retired registry is marked as a member whose operation owner
    /// ended. So an end of the owner's registration that no verb of this mob
    /// made, and one whose verb gave up waiting for it, is marked when the
    /// mob learns of it, with no dispatch and no release in flight. Like the
    /// verbs' own mark it names the reporters that are live in the host
    /// process at that moment; a reporter that is dormant then reads its
    /// owner again at its next wake.
    pub(in crate::runtime) async fn mark_reporters_of_released_registration(
        &mut self,
        agent_runtime_id: &mob_dsl::AgentRuntimeId,
    ) {
        #[cfg(feature = "runtime-adapter")]
        {
            let reporters: Vec<AgentIdentity> = {
                let state = self.dsl_authority.state();
                let session_of = |identity: &AgentIdentity| {
                    state
                        .member_session_bindings
                        .get(&mob_dsl::AgentIdentity::from_domain(identity))
                        .and_then(|session| SessionId::parse(&session.0).ok())
                };
                let roster = self.roster.read().await;
                let Some(owner_session) = roster
                    .list_all()
                    .find(|entry| {
                        state
                            .identity_to_runtime
                            .get(&mob_dsl::AgentIdentity::from_domain(&entry.agent_identity))
                            == Some(agent_runtime_id)
                    })
                    .and_then(|entry| session_of(&entry.agent_identity))
                else {
                    return;
                };
                let bound = self
                    .session_ops_adapter
                    .sessions_reporting_to(&owner_session);
                if bound.is_empty() {
                    return;
                }
                roster
                    .list_all()
                    .filter(|entry| {
                        session_of(&entry.agent_identity)
                            .is_some_and(|session| bound.contains(&session))
                    })
                    .map(|entry| entry.agent_identity.clone())
                    .collect()
            };
            for identity in reporters {
                self.mark_member_refused_by_ended_owner(&identity).await;
            }
        }
        #[cfg(not(feature = "runtime-adapter"))]
        let _ = agent_runtime_id;
    }

    /// The end the marks of `members` were recorded for was not applied:
    /// record that for each of them, aimed at the incarnation its mark was
    /// recorded at. A member that was rotated since keeps its mark (the
    /// removal is taken and changes nothing), and so does one whose record
    /// cannot be stored, which is logged: only its host's release lifts it.
    ///
    /// It tells no hint of a changed delivery source: the mark and its
    /// take-back are one actor step, so no delivery is kept for the member
    /// in between. A change that lets the actor take another command between
    /// them must add the tell.
    pub(in crate::runtime) async fn take_back_operation_owner_marks(
        &mut self,
        members: &[MarkedMember],
    ) {
        for member in members {
            if let Err(error) = self
                .record_member_operation_owner(
                    &member.identity,
                    MemberOperationOwnerWord::OwnerEndNotApplied(member.pin.clone()),
                )
                .await
            {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %member.identity,
                    error = %error,
                    "the end of a member's operation owner was not applied and that could not be recorded; the member stays refused until its host releases it"
                );
            }
        }
    }

    /// Whether the member seated under `identity` reports its dispatched
    /// work to an operation owner other than itself: its live operation
    /// binding is another session's, or its seating record holds an
    /// operation owner session, or (a record written before that session
    /// was stored) its seating record says a member's or a session's own
    /// call seated it.
    pub(in crate::runtime) async fn member_reports_to_an_operation_owner(
        &self,
        identity: &AgentIdentity,
    ) -> bool {
        let roster = self.roster.read().await;
        let Some(entry) = roster.get(identity) else {
            return false;
        };
        #[cfg(feature = "runtime-adapter")]
        if let Some(session) = entry.member_ref.bridge_session_id()
            && self
                .session_ops_adapter
                .capture_session_binding_witness(session)
                .is_some_and(|witness| witness.is_parent_owned(session))
        {
            return true;
        }
        roster.member_seat(identity).is_some_and(|seat_record| {
            seat_record.operation_owner_session().is_some()
                || matches!(
                    seat_record.kind(),
                    crate::MemberSeatKind::Member | crate::MemberSeatKind::Session
                )
        })
    }
}

/// What MobMachine said of a member's operation owner when a session was
/// provided for the member (the recovery of its session binding).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum SessionProvisionOperationOwner {
    /// The session is the member's operation owner.
    Authorized,
    /// The member is marked as one whose operation owner ended: the session
    /// is bound for it and no operation owner is authorized.
    Ended,
}

/// MobMachine's answer in `effects` for `identity` on `session`; `None`
/// when the effects hold neither answer for that pair.
pub(in crate::runtime) fn session_provision_operation_owner<'a>(
    effects: impl IntoIterator<Item = &'a mob_dsl::MobMachineEffect>,
    identity: &mob_dsl::AgentIdentity,
    session: &mob_dsl::SessionId,
) -> Option<SessionProvisionOperationOwner> {
    effects.into_iter().find_map(|effect| match effect {
        mob_dsl::MobMachineEffect::SessionProvisionOperationOwnerAuthorized {
            agent_identity,
            session_id,
        } if agent_identity == identity && session_id == session => {
            Some(SessionProvisionOperationOwner::Authorized)
        }
        mob_dsl::MobMachineEffect::SessionProvisionOperationOwnerEnded {
            agent_identity,
            session_id,
        } if agent_identity == identity && session_id == session => {
            Some(SessionProvisionOperationOwner::Ended)
        }
        _ => None,
    })
}

/// What the selection of who an owner's end marks reads of one member, apart
/// from MobMachine's state: the session its roster entry shows and the
/// operation owner its seating record names.
pub(in crate::runtime) struct MemberOwnerFacts<'a> {
    pub(in crate::runtime) identity: &'a AgentIdentity,
    pub(in crate::runtime) session: Option<&'a SessionId>,
    pub(in crate::runtime) seat_owner_session: Option<&'a SessionId>,
}

/// The members an end of the registration of `owner_session` marks, sorted
/// by identity. Whether a member is placed on a member host is read here,
/// from MobMachine's state, for the member's name: no caller passes it and
/// no member reference is asked. `bound` holds the sessions whose live
/// operation binding names the owner's session.
pub(in crate::runtime) fn members_an_owner_end_marks<'a>(
    state: &mob_dsl::MobMachineState,
    members: impl IntoIterator<Item = MemberOwnerFacts<'a>>,
    bound: &[SessionId],
    owner_session: &SessionId,
) -> Vec<AgentIdentity> {
    let mut marked: Vec<AgentIdentity> = members
        .into_iter()
        .filter(|member| {
            owner_end_marks_member(
                crate::runtime::member_runtime_is_host_owned(state, member.identity),
                member.session,
                member
                    .session
                    .is_some_and(|session| bound.contains(session)),
                member.seat_owner_session,
                owner_session,
            )
        })
        .map(|member| member.identity.clone())
        .collect();
    marked.sort_by_key(ToString::to_string);
    marked.dedup();
    marked
}

/// Whether the end of the registration of `owner_session` marks a member:
/// the one rule of who is marked.
///
/// `placed` is MobMachine's own placement fact for the member's name, never
/// something read off a member reference. A member placed on a member host
/// is not held by an end of its operation owner at all: nothing is marked
/// on it, also where it follows a member that was seated under that owner
/// and so holds a seating record that names it. Every other member is
/// marked when it sits on a session other than the owner's and its
/// dispatched work reports to the owner: its live operation binding names
/// the owner's session (`reports_by_binding`), or its seating record does
/// (`seat_owner_session`).
pub(in crate::runtime) fn owner_end_marks_member(
    placed: bool,
    member_session: Option<&SessionId>,
    reports_by_binding: bool,
    seat_owner_session: Option<&SessionId>,
    owner_session: &SessionId,
) -> bool {
    if placed {
        return false;
    }
    member_session.is_some_and(|session| {
        session != owner_session
            && (reports_by_binding || seat_owner_session == Some(owner_session))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Where the placement fact comes from. MobMachine's state is built by
    // its own replay inputs: one member placed on a member host, one local
    // member. Both show a session and both hold a seating record that names
    // the owner whose registration ends. The selection marks the local
    // member and not the placed one: it reads the placement from MobMachine
    // for the member's name, and nothing a member reference shows.
    #[test]
    fn the_selection_reads_a_members_placement_from_the_machine_and_marks_only_the_local_one() {
        use mob_dsl::{
            AgentRuntimeId, FenceToken, Generation, HostId, MemberPeerEndpoint,
            MobMachineAuthority, MobMachineSignal, PeerAddress, PeerId, PeerName, PeerSigningKey,
            PlacedSpawnId, SpawnPolicyRuntimeMode,
        };
        let owner = SessionId::new();
        let placed = AgentIdentity::from("placed");
        let local = AgentIdentity::from("local");
        let placed_session = SessionId::new();
        let local_session = SessionId::new();
        let host_id = HostId("member-host".to_string());
        let mut authority = MobMachineAuthority::new();
        authority
            .apply_signal(MobMachineSignal::RecoverOwnerBridgeSession {
                bridge_session_id: mob_dsl::SessionId::from_domain(&owner),
                destroy_on_owner_archive: false,
                implicit_delegation_mob: false,
            })
            .expect("recover the mob's owner session");
        authority
            .apply_signal(MobMachineSignal::RecoverHostBinding {
                host_id: host_id.clone(),
                pubkey: PeerSigningKey([8; 32]),
                endpoint: PeerAddress("tcp://member-host.test:4100".to_string()),
                epoch: 1,
                binding_generation: 1,
                protocol_min: 4,
                protocol_max: 4,
                engine_version: "member-host-engine".to_string(),
                durable_sessions: true,
                autonomous_members: true,
                hard_cancel_member: true,
                tracked_input_cancel: true,
                memory_store: true,
                mcp: true,
                resolvable_providers: std::collections::BTreeSet::from(["anthropic".to_string()]),
                approval_forwarding: false,
                member_work_orders: false,
                live_endpoint: None,
            })
            .expect("recover the member host");
        authority
            .apply_signal(MobMachineSignal::RecoverCommittedPlacedSpawn {
                spawn_id: PlacedSpawnId("placed-spawn".to_string()),
                agent_identity: mob_dsl::AgentIdentity::from_domain(&placed),
                agent_runtime_id: AgentRuntimeId("placed:0".to_string()),
                generation: Generation(0),
                fence_token: FenceToken(51),
                host_id,
                host_binding_generation: 1,
                member_session_id: mob_dsl::SessionId::from_domain(&placed_session),
                member_peer_endpoint: MemberPeerEndpoint::new(
                    PeerName("mob/worker/placed".to_string()),
                    PeerId("placed-peer".to_string()),
                    PeerAddress("tcp://placed-member.test:4200".to_string()),
                    PeerSigningKey([3; 32]),
                ),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::AutonomousHost,
                external_addressable: true,
                provision_operation_id: "placed-operation".to_string(),
                operation_owner_session_id: mob_dsl::SessionId::from_domain(&owner),
                member_work_orders: false,
            })
            .expect("recover the placed member");
        authority
            .apply_signal(MobMachineSignal::RecoverRosterMember {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&local),
                agent_runtime_id: AgentRuntimeId("local:0".to_string()),
                fence_token: FenceToken(7),
                generation: Generation(0),
                profile_name: "worker".to_string(),
                runtime_mode: SpawnPolicyRuntimeMode::TurnDriven,
                external_addressable: true,
            })
            .expect("recover the local member");
        let state = authority.state();
        let machine_says_placed = (
            crate::runtime::member_runtime_is_host_owned(state, &placed),
            crate::runtime::member_runtime_is_host_owned(state, &local),
        );
        let marked = members_an_owner_end_marks(
            state,
            [
                MemberOwnerFacts {
                    identity: &placed,
                    session: Some(&placed_session),
                    seat_owner_session: Some(&owner),
                },
                MemberOwnerFacts {
                    identity: &local,
                    session: Some(&local_session),
                    seat_owner_session: Some(&owner),
                },
            ],
            &[],
            &owner,
        );
        println!(
            "WHO THE SELECTION MARKS | MobMachine holds as placed: the placed member={}, the \
             local member={} | both show a session and a record naming the ended owner | \
             marked: {marked:?}",
            machine_says_placed.0, machine_says_placed.1
        );
        assert_eq!(
            machine_says_placed,
            (true, false),
            "MobMachine's own inputs placed the one and not the other"
        );
        assert_eq!(
            marked,
            vec![local],
            "the local member is marked; nothing is marked on the placed one"
        );
    }

    // A placed member is not held by an end of its operation owner. The
    // worst case is a placed member that follows a member seated under the
    // owner: it holds a seating record that names the owner's session, and
    // a listing of it can show a session. The owner's end marks nothing on
    // it. The same facts for a member that is not placed mark it, and a
    // member on no session, or on the owner's own session, is not marked.
    #[test]
    fn an_owners_end_marks_nothing_on_a_placed_member_whose_record_names_that_owner() {
        let owner = SessionId::new();
        let member = SessionId::new();
        let marks = |placed: bool, session: Option<&SessionId>, by_binding: bool| {
            owner_end_marks_member(placed, session, by_binding, Some(&owner), &owner)
        };
        let placed_follower = marks(true, Some(&member), false);
        let placed_bound_follower = marks(true, Some(&member), true);
        let local_follower = marks(false, Some(&member), false);
        let local_on_no_session = marks(false, None, false);
        let the_owner_itself = marks(false, Some(&owner), true);
        println!(
            "WHO AN OWNER'S END MARKS | a placed member whose record names the owner: \
             {placed_follower} | the same with a binding that names it: {placed_bound_follower} \
             | a local member whose record names the owner: {local_follower} | a local member \
             on no session: {local_on_no_session} | the owner itself: {the_owner_itself}"
        );
        assert!(
            !placed_follower && !placed_bound_follower,
            "an owner's end marks nothing on a placed member"
        );
        assert!(
            local_follower,
            "a local member whose record names the owner is marked"
        );
        assert!(
            !local_on_no_session && !the_owner_itself,
            "a member on no session and the owner itself are not marked"
        );
    }
}
