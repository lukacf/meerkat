//! The declared apply on the actor
//! ([`super::super::MobHandle::apply_declared_roster`]): one MobMachine step
//! decides a chunk of declared identities (`DeclareIdentityEntry`), and one
//! seals a complete roster (`SealDeclaredRoster`).
//!
//! The verdicts write no journal row: what they record (an unseated entry and
//! its cause, a role hold) is declared again by the next apply, and the seal's
//! mark is recorded on the start row of the retirement it causes. The handle
//! realizes each verdict with the mob's existing steps. See
//! `runtime::declared_apply` for the apply and its answers.

use super::identity_change::ChangeAdmission;
use super::*;
use crate::runtime::declared_apply::{
    DecidedDeclaration, DeclarationPreview, DeclarationStep, DeclarationVerdict,
    IdentityDeclaration, PreviewedDeclaration, PreviewedVerdict, SealAnswer,
};
use crate::runtime::identity_change::{
    DeclaredChangeAnswer, DeclaredChangeKind, DeclaredChangeWrite, IdentityChangeRefusal,
    IdentityGrantRequest, declared_entry_receipt_outcome, grant_covers_the_commit, refused,
    store_owned_update_commit, store_owned_update_row,
};

impl MobActor {
    /// One declaration step ([`Self::declare_identity_entries`]), and then
    /// the labels each roster declaration of the step names, set on the
    /// roster entry of every identity whose member the step leaves on its
    /// seat ([`Self::follow_declared_labels`]).
    pub(super) async fn declare_and_follow_identity_entries(
        &mut self,
        mut declarations: Vec<IdentityDeclaration>,
        change: Option<Box<DeclaredChangeWrite>>,
        release_authority: &CommandAuthority,
    ) -> Result<DeclarationStep, MobError> {
        // The labels the step's declarations name, taken out of the
        // declarations: the step's verdicts say which of their identities
        // keep their member's seat. A declaration under created custody
        // carries none: the apply dropped them where it collected its
        // entries, since a store-owned identity's labels are its row's.
        let declared_labels: Vec<(AgentIdentity, BTreeMap<String, String>)> = declarations
            .iter_mut()
            .filter_map(|declaration| {
                declaration
                    .declared_labels
                    .take()
                    .map(|labels| (declaration.agent_identity.clone(), labels))
            })
            .collect();
        let step = self
            .declare_identity_entries(declarations, change, release_authority)
            .await?;
        self.follow_declared_labels(&declared_labels, &step.verdicts)
            .await;
        Ok(step)
    }

    /// Set, on the roster entry of each identity of `declared` whose member
    /// holds its seat through the step, the labels its host's declaration
    /// names ([`crate::roster::Roster::follow_declared_labels`]): an entry
    /// the step answered `Kept`, `RuntimeModeRestamp`, `RoleMigrate`,
    /// `RoleRotate` or `RoleMigrationHeld`. Only the roster entry changes
    /// here: no row is written, no member step is taken, and nothing is
    /// built, woken or released, so a member that holds work is left as it
    /// is. The machine-state watchers are told when an entry changed, as
    /// they are after a store-owned relabel, since what lists a member's
    /// labels reads the roster.
    ///
    /// A restamp's successor is seated with its member's labels as the
    /// roster reads them, so its seat row carries the labels set here: a
    /// declaration that moves a member's runtime mode or role and names
    /// other labels is carried out in one apply. A label is no part of a
    /// step that waits or is held: a restamp or a rotation that waits (its
    /// member holds work) and a role move the step holds (no migration is
    /// declared for it) leave the entry reading the declared labels. A
    /// rotation that goes ahead builds its next incarnation from the
    /// declaration's spec, which carries them.
    ///
    /// Every other verdict is left alone. A seat and a fresh life build
    /// their member from the declaration's spec, which carries the labels
    /// the declaration names
    /// ([`crate::runtime::declared_apply::DeclaredEntry::declared_labels`]);
    /// a held or pending identity has no member; a member step in flight
    /// is the next apply's, and the member's next wake declares it again;
    /// a roster's listing of a store-owned name is noted and changes
    /// nothing, since that identity's labels are its row's; and a candidate
    /// composition's refusal declares nothing: a candidate follows no
    /// label. No machine state is read for this: each followed arm of the
    /// declaration step carries the machine's own custody guard
    /// (`entry_of_the_declared_custody`), so none of them answers a
    /// store-owned name's listing or a candidate.
    async fn follow_declared_labels(
        &mut self,
        declared: &[(AgentIdentity, BTreeMap<String, String>)],
        verdicts: &[DeclarationVerdict],
    ) {
        if declared.is_empty() {
            return;
        }
        // The identities to follow, read off the step's verdicts before the
        // roster is taken.
        let seated: std::collections::BTreeSet<&AgentIdentity> = verdicts
            .iter()
            .filter(|verdict| {
                matches!(
                    &verdict.verdict,
                    Ok(decided) if matches!(
                        decided.verdict,
                        mob_dsl::IdentityEntryVerdict::Kept
                            | mob_dsl::IdentityEntryVerdict::RuntimeModeRestamp
                            | mob_dsl::IdentityEntryVerdict::RoleMigrate
                            | mob_dsl::IdentityEntryVerdict::RoleRotate
                            | mob_dsl::IdentityEntryVerdict::RoleMigrationHeld
                    )
                )
            })
            .map(|verdict| &verdict.agent_identity)
            .collect();
        let followed: Vec<&(AgentIdentity, BTreeMap<String, String>)> = declared
            .iter()
            .filter(|(identity, _)| seated.contains(identity))
            .collect();
        if followed.is_empty() {
            return;
        }
        let mut relabelled = false;
        {
            let mut roster = self.roster.write().await;
            for (identity, labels) in followed {
                relabelled |= roster.follow_declared_labels(identity, labels);
            }
        }
        if relabelled {
            self.publish_machine_state_projection();
        }
    }

    /// Decide one chunk of declarations in one MobMachine step: each
    /// identity's verdict (`DeclareIdentityEntry`), all applied on one
    /// prepared authority and committed once. A declaration no arm takes,
    /// or whose role cannot be resolved, is answered for that identity
    /// alone. A mob that is not running answers an invalid transition.
    ///
    /// A step that carries a change ([`DeclaredChangeWrite`]) decides the
    /// change's admission first, on the same prepared authority (the
    /// store's receipt of its operation and its requester's grant, read and
    /// checked at this final sink), and writes the change with its verdicts
    /// in one store transaction before the machine commits: a roster-owned
    /// identity's receipt, recording each declared identity the step
    /// answered; or a store-owned update's row at the next revision (refused
    /// `stale_spec` when the row's spec moved since the change was decided)
    /// and its receipt. An agent requester's update commits only what its
    /// grant's admission covered: the new spec and the identity's current
    /// profile (its row's). MobMachine routes a store-owned update from this
    /// step's state: an archived identity, or one awaiting its host's
    /// preparation, is answered record only (its row is the whole change).
    /// A replayed store-owned update decides and writes nothing again; a
    /// replayed roster change decides its declarations and writes nothing. A
    /// store-owned update whose identity's member step is in flight (a
    /// spawn, wake, retirement, removal, archive or held construction) is
    /// refused retryable, with nothing written.
    pub(super) async fn declare_identity_entries(
        &mut self,
        declarations: Vec<IdentityDeclaration>,
        change: Option<Box<DeclaredChangeWrite>>,
        release_authority: &CommandAuthority,
    ) -> Result<DeclarationStep, MobError> {
        // A spec that names no runtime mode declares its role's: each role
        // is resolved once per chunk.
        let mut role_modes: BTreeMap<ProfileName, crate::MobRuntimeMode> = BTreeMap::new();
        let mut resolved = Vec::with_capacity(declarations.len());
        for declaration in declarations {
            let runtime_mode = self
                .declared_runtime_mode(&declaration, &mut role_modes)
                .await;
            resolved.push((declaration, runtime_mode));
        }

        let mut authority = self.dsl_authority.prepare_authority();
        // A store-owned update's row, read at this final sink: the migration
        // it declares is from the role its member holds now (the row's
        // profile for an identity no member holds), kept in the row until
        // the restamp commits; the label restamp it owes its seat, when a
        // member holds the identity with other labels on its last seat row,
        // kept in the row until a seat row carries the row's labels; a row
        // whose spec moved since the change was
        // decided makes the change stale, which MobMachine's admission
        // answers after a replay; and what the update asks of an agent's
        // grant is the new spec and the row's profile.
        let mut model_move = Ok(None);
        let mut model_changed = false;
        let mut build_changed = false;
        let (update_row, stale, grant_request) = match change.as_deref() {
            Some(DeclaredChangeWrite {
                kind:
                    DeclaredChangeKind::StoreOwnedUpdate {
                        spec,
                        expected_spec_digest,
                        tool_choice_gate,
                        ..
                    },
                ..
            }) => {
                let store = self
                    .identity_member
                    .as_ref()
                    .ok_or_else(|| refused(IdentityChangeRefusal::StorageUnsupported))?;
                let current = store
                    .observe_created_identity(&self.definition.id, &spec.identity)
                    .await?;
                let dsl_identity = mob_dsl::AgentIdentity::from_domain(&spec.identity);
                let state = authority.state();
                let seated_role = state
                    .identity_to_runtime
                    .contains_key(&dsl_identity)
                    .then(|| state.member_profile_names.get(&dsl_identity))
                    .flatten()
                    .map(|profile| ProfileName::from(profile.as_str()));
                let row_profile = match &current {
                    Some(crate::identity::CreatedIdentityObservation::Created(row)) => {
                        row.spec.as_ref().map(|spec| spec.profile.clone())
                    }
                    _ => None,
                };
                let roster_owned = state.identity_entry_origins.get(&dsl_identity)
                    == Some(&mob_dsl::IdentityEntryOrigin::Declared);
                let grant_request = row_profile
                    .as_ref()
                    .map(|current| IdentityGrantRequest::for_update(current, spec));
                let old_pending = match &current {
                    Some(crate::identity::CreatedIdentityObservation::Created(row)) => {
                        if let Some(before) = row
                            .spec
                            .as_ref()
                            .filter(|before| before.profile == spec.profile)
                        {
                            model_changed = before.model_override() != spec.model_override();
                            build_changed =
                                model_changed || before.tool_overrides != spec.tool_overrides;
                        }
                        model_move = super::super::identity_change::ModelMove::read(
                            state,
                            row,
                            &spec.profile,
                        );
                        row.pending_role_migration
                            .as_ref()
                            .filter(|pending| pending.model_reset.is_some())
                    }
                    _ => None,
                };
                // An archived member has no seat, and its spec already names
                // the destination. A descriptive edit must not lose its
                // sealed predecessor before the revival journals it.
                let from = seated_role
                    .or_else(|| old_pending.map(|pending| pending.from.clone()))
                    .or(row_profile);
                let pending = from
                    .clone()
                    .filter(|from| *from != spec.profile)
                    .map(|from| {
                        let mut pending = crate::identity::PendingRoleMigration::new(from);
                        pending.model_reset = old_pending.and_then(|old| old.model_reset.clone());
                        pending
                    });
                // Whether the seat trails this update: a member holds the
                // identity on this authority, and its last seat row carries
                // other labels than the update's. The roster entry is no
                // measure of it: an earlier update's step set it from the
                // row.
                let seat_trails = state.identity_to_runtime.contains_key(&dsl_identity)
                    && self
                        .roster
                        .read()
                        .await
                        .seat_row_labels(&spec.identity)
                        .is_some_and(|seat| *seat != spec.labels);
                // An identity whose row is gone is answered after the
                // admission: a retry of an update that committed replays.
                match store_owned_update_row(
                    spec,
                    expected_spec_digest,
                    pending,
                    seat_trails,
                    current,
                    roster_owned,
                    *tool_choice_gate,
                ) {
                    Ok((row, stale)) => (
                        Some(Ok((spec.identity.clone(), from, row))),
                        stale,
                        grant_request,
                    ),
                    Err(error) => (Some(Err(error)), None, None),
                }
            }
            _ => (None, None, None),
        };
        let admission = if let Some(change) = change.as_deref() {
            match self
                .decide_change_admission(
                    &mut authority,
                    &change.operation,
                    &change.facts,
                    change.grant.as_ref(),
                    change.decided,
                    stale,
                )
                .await?
            {
                // A committed update replays: nothing is decided or written
                // again.
                ChangeAdmission::Replayed(receipt) if change.is_store_owned_update() => {
                    return Ok(DeclarationStep {
                        verdicts: Vec::new(),
                        change: Some(DeclaredChangeAnswer::Replayed(receipt)),
                    });
                }
                admission => Some(admission),
            }
        } else {
            None
        };
        let mut update_row = update_row.transpose()?;
        if let Some(change) = change.as_deref()
            && change.is_store_owned_update()
        {
            grant_covers_the_commit(change.grant.as_ref(), grant_request.as_ref())?;
            // The spawn grant has no authority to edit an existing
            // member's model. Only a host or human can request this.
            if model_changed && change.grant.is_some() {
                return Err(refused(IdentityChangeRefusal::Unsupported {
                    feature: "an agent grant cannot change an existing member's model".into(),
                }));
            }
        }
        // The generated release verdict protects pinned and placed members.
        // Admission checks the same session a release would close, after
        // replay and grant verification and before writing the new row.
        let mut release_registration = None;
        #[cfg(feature = "runtime-adapter")]
        let mut release_owner = None;
        if build_changed
            && let Some((identity, _, write)) = &update_row
            && let Some(spec) = write.record.spec.as_ref()
        {
            let session =
                super::super::identity_change::retained_model_session(authority.state(), identity)?;
            if model_changed {
                super::super::identity_change::check_model_update(
                    &self.definition,
                    self.session_service.as_ref(),
                    spec,
                    session.as_ref(),
                )
                .await?;
            }
            if let Some(session) = session
                && super::super::identity_entry::machine_seats(authority.state(), identity)
            {
                if self.build_held_by_live_mcp(&session).await {
                    return Err(refused(IdentityChangeRefusal::Unsupported {
                        feature: "wait for the current release or retire live MCP attachments before editing a member's model or tools".into(),
                    }));
                }
                let has_dependents = self.build_has_dependents(&session).await?;
                let verdict = self.classify_member_release(identity, None, has_dependents)?;
                // A registration observed before its routed binding has
                // landed cannot be released yet. There may be no work
                // whose settlement would prompt another close attempt.
                if verdict == mob_dsl::MemberReleaseVerdict::NotYetReleasable {
                    return Err(MobError::LifecycleOperationPending {
                        intent: format!("runtime binding of member '{identity}'"),
                    });
                }
                // A recovery wake defers takeover while its predecessor
                // drains. The seat is dormant between attempts, but the
                // old registration still owns the row's release.
                #[cfg(feature = "runtime-adapter")]
                if verdict == mob_dsl::MemberReleaseVerdict::NothingMaterialized
                    && let Some(expected) = write.record.build_release_registration
                    && let Some(adapter) = &self.runtime_adapter
                    && adapter
                        .current_session_registration_witness(&session)
                        .await
                        .is_some_and(|registration| registration.incarnation_id() == expected)
                {
                    return Err(MobError::LifecycleOperationPending {
                        intent: format!(
                            "the previous registration of '{identity}' is draining a build edit"
                        ),
                    });
                }
                if verdict == mob_dsl::MemberReleaseVerdict::Release {
                    #[cfg(feature = "runtime-adapter")]
                    if let Some(adapter) = &self.runtime_adapter
                        && let Some(registration) =
                            adapter.current_session_registration_witness(&session).await
                    {
                        release_registration = Some(registration.incarnation_id());
                        release_owner = Some((Arc::clone(adapter), registration));
                    }
                    if release_registration.is_none() {
                        return Err(MobError::LifecycleOperationPending {
                            intent: format!("runtime registration of member '{identity}'"),
                        });
                    }
                }
                if matches!(
                    verdict,
                    mob_dsl::MemberReleaseVerdict::HostOwned
                        | mob_dsl::MemberReleaseVerdict::PinnedByPlacedPeer
                        | mob_dsl::MemberReleaseVerdict::OperationOwnerInUse
                ) || !self.session_service.supports_persistent_sessions()
                {
                    return Err(refused(IdentityChangeRefusal::Unsupported {
                        feature: "a build edit requires a releasable durable member with no dependent operations".into(),
                    }));
                }
            }
        }
        if let Some(movement) = model_move?
            && let Some((identity, _, write)) = update_row.as_mut()
            && let Some(spec) = write.record.spec.as_ref()
        {
            let reset = movement
                .check(
                    &self.definition,
                    &self.roster,
                    self.session_service.as_ref(),
                    identity,
                    &spec.profile,
                )
                .await?;
            let mut pending = write.record.pending_role_migration.clone();
            if let Some(migration) = &mut pending {
                if migration.model_reset != reset {
                    migration.model_reset = reset;
                    write.record = write
                        .record
                        .clone()
                        .with_pending_role_migration(pending)
                        .map_err(|err| {
                            MobError::Internal(format!("an update's model migration: {err}"))
                        })?;
                }
            } else if reset.is_some() {
                return Err(refused(IdentityChangeRefusal::Unsupported {
                    feature: "a selected model needs a declared role migration".into(),
                }));
            }
        }
        let mut effects = Vec::new();
        let mut verdicts = Vec::with_capacity(resolved.len());
        for (mut declaration, runtime_mode) in resolved {
            // A store-owned update declares the migration from the role its
            // member holds, read on this authority.
            if let Some((identity, from, _)) = &update_row
                && *identity == declaration.agent_identity
            {
                declaration.declared_migration_from = from.clone();
            }
            let agent_identity = declaration.agent_identity.clone();
            let runtime_mode = match runtime_mode {
                Ok(runtime_mode) => runtime_mode,
                Err(error) => {
                    verdicts.push(DeclarationVerdict {
                        agent_identity,
                        verdict: Err(error),
                    });
                    continue;
                }
            };
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(&agent_identity);
            // A rejected input leaves the prepared authority as it was.
            let transition = match mob_dsl::MobMachineMutator::apply(
                &mut authority,
                declaration.machine_input(runtime_mode),
            ) {
                Ok(transition) => transition,
                Err(error) => {
                    verdicts.push(DeclarationVerdict {
                        verdict: Err(MobError::MobMachineRejected {
                            context: "declared_apply",
                            reason: format!("'{agent_identity}': {error}"),
                        }),
                        agent_identity,
                    });
                    continue;
                }
            };
            let decided = transition.effects().iter().find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::IdentityEntryDeclared {
                    agent_identity,
                    verdict,
                    archived_session,
                    would_be,
                } if agent_identity == &dsl_identity => {
                    Some((*verdict, archived_session.clone(), *would_be))
                }
                _ => None,
            });
            let Some((verdict, archived_session, would_be)) = decided else {
                return Err(MobError::Internal(format!(
                    "MobMachine answered no declared apply verdict for '{agent_identity}'"
                )));
            };
            if verdict == mob_dsl::IdentityEntryVerdict::MobNotRunning {
                return Err(self.invalid_transition_to(MobState::Running));
            }
            let archived_session = archived_session
                .map(|session| SessionId::parse(&session.0))
                .transpose()
                .map_err(|error| {
                    MobError::Internal(format!(
                        "'{agent_identity}' holds an invalid archived session record: {error}"
                    ))
                })?;
            effects.extend(transition.into_effects());
            verdicts.push(DeclarationVerdict {
                agent_identity,
                verdict: Ok(DecidedDeclaration {
                    build_release: None,
                    verdict,
                    runtime_mode,
                    archived_session,
                    would_be,
                }),
            });
        }
        // A store-owned update's edges, decided on this authority after its
        // identity's verdict: the peers it removes end (its own edges only),
        // the peers it adds are declared, and its row holds the result. The
        // ended edges are unwired, and the declared ones wired, once the
        // step committed.
        let mut ended_edges = Vec::new();
        let mut edge_owner = None;
        let update_row = match (update_row, change.as_deref()) {
            (
                Some((identity, from, row)),
                Some(DeclaredChangeWrite {
                    kind:
                        DeclaredChangeKind::StoreOwnedUpdate {
                            peers_add,
                            peers_remove,
                            ..
                        },
                    ..
                }),
            ) if !peers_add.is_empty() || !peers_remove.is_empty() => {
                Self::end_owned_edges_by_owner(&mut authority, &identity, peers_remove)?;
                let declared = Self::declare_owned_edges(&mut authority, &identity, peers_add)?;
                let crate::store::CreatedIdentityRowWrite { record, expected } = row;
                let edges = record
                    .owned_edges
                    .iter()
                    .filter(|edge| !peers_remove.contains(&edge.peer))
                    .cloned()
                    .chain(declared)
                    .collect();
                let record = record.with_owned_edges(edges).map_err(|error| {
                    MobError::Internal(format!("a store-owned update's owned edges: {error}"))
                })?;
                ended_edges = peers_remove
                    .iter()
                    .map(|peer| (identity.clone(), peer.clone()))
                    .collect::<Vec<_>>();
                edge_owner = Some(identity.clone());
                Some((
                    identity,
                    from,
                    crate::store::CreatedIdentityRowWrite { record, expected },
                ))
            }
            (update_row, _) => update_row,
        };
        let prepared = PreparedDslInput {
            authority,
            effects,
            phase_changed: false,
        };
        let (Some(change), Some(admission)) = (change, admission) else {
            self.commit_prepared_dsl_input(prepared)?;
            return Ok(DeclarationStep {
                verdicts,
                change: None,
            });
        };
        // A store-owned update's identity whose member step is in flight is
        // left to the update's retry; a declaration no arm took refuses it.
        // Either way nothing is written.
        if change.is_store_owned_update()
            && let Some(position) = verdicts.iter().position(|verdict| {
                !matches!(
                    &verdict.verdict,
                    Ok(decided) if declared_entry_receipt_outcome(decided.verdict).is_some()
                )
            })
        {
            let verdict = verdicts.swap_remove(position);
            return Err(match verdict.verdict {
                Err(error) => error,
                Ok(_) => MobError::LifecycleOperationPending {
                    intent: format!(
                        "update '{}', whose member's spawn, wake, retirement, removal, archive \
                         or held construction is in flight",
                        verdict.agent_identity
                    ),
                },
            });
        }
        let at_ms = match admission {
            ChangeAdmission::Admitted { at_ms } => at_ms,
            ChangeAdmission::Replayed(receipt) => {
                self.commit_prepared_dsl_input(prepared)?;
                return Ok(DeclarationStep {
                    verdicts,
                    change: Some(DeclaredChangeAnswer::Replayed(receipt)),
                });
            }
        };
        // The change's receipt: each identity the step answered, with its
        // outcome (a store-owned update's with its spec digest and revision
        // after the change).
        let mut entries = Vec::new();
        let (kind, row) = match update_row {
            Some((identity, _, mut row)) => {
                // A retained executor can outlive this actor. Persist its
                // comparison key with the edit. An executor built after a
                // cold restart has its own key even on the same epoch.
                if build_changed {
                    row.record.build_release_registration = release_registration;
                    row.record.build_release_owed = release_registration.is_some();
                    row.record = row.record.resealed().map_err(|error| {
                        MobError::Internal(format!("a build edit's registration: {error}"))
                    })?;
                }
                let outcome = verdicts
                    .iter()
                    .find_map(|verdict| match &verdict.verdict {
                        Ok(decided) => declared_entry_receipt_outcome(decided.verdict),
                        Err(_) => None,
                    })
                    // Every update declares its identity, and the step
                    // refused one no arm took: an archived or pending
                    // identity's record-only verdict commits its row.
                    .unwrap_or(crate::identity::IdentityChangeEntryOutcome::Committed);
                let digest = row
                    .record
                    .spec_digest()
                    .map_err(|error| MobError::Internal(format!("an update's spec: {error}")))?
                    .ok_or_else(|| MobError::Internal("an update's row holds no spec".into()))?;
                entries.push(
                    crate::identity::IdentityChangeReceiptEntry::new(identity, outcome)
                        .with_spec(digest, Some(row.record.revision)),
                );
                (crate::identity::IdentityChangeKind::Update, Some(row))
            }
            None => {
                for verdict in &verdicts {
                    if let Ok(decided) = &verdict.verdict
                        && let Some(outcome) = declared_entry_receipt_outcome(decided.verdict)
                    {
                        entries.push(crate::identity::IdentityChangeReceiptEntry::new(
                            verdict.agent_identity.clone(),
                            outcome,
                        ));
                    }
                }
                (crate::identity::IdentityChangeKind::RosterApply, None)
            }
        };
        // A roster change none of whose identities the step answered records
        // nothing: its retry decides it again.
        if entries.is_empty() {
            self.commit_prepared_dsl_input(prepared)?;
            return Ok(DeclarationStep {
                verdicts,
                change: None,
            });
        }
        let store = self
            .identity_member
            .clone()
            .ok_or_else(|| refused(IdentityChangeRefusal::StorageUnsupported))?;
        let receipt = crate::identity::IdentityChangeReceipt::sealed(
            self.definition.id.clone(),
            change.operation.operation_id.clone(),
            change.operation.request_digest.clone(),
            kind,
            entries,
            at_ms,
        )
        .and_then(|receipt| {
            receipt.with_attribution(change.requester.clone(), change.consent.clone())
        })
        .map_err(|error| MobError::Internal(format!("an identity change's receipt: {error}")))?;
        let written = receipt.clone();
        let update = row.is_some();
        // A store-owned update's descriptive inputs, which its member's seat
        // carries to the first build of a session no build created yet, and
        // its labels, which its member's roster entry reads from this step
        // on.
        let seat_inputs = match &change.kind {
            DeclaredChangeKind::StoreOwnedUpdate { spec, .. } => Some((
                spec.identity.clone(),
                spec.context.clone(),
                spec.additional_instructions.clone(),
                spec.labels.clone(),
            )),
            DeclaredChangeKind::Roster => None,
        };
        // A direct submit or peer can reach the old registration without
        // a member wake. Serialize those admissions with the edit of the
        // exact registration selected by the release verdict above.
        #[cfg(feature = "runtime-adapter")]
        let ingress = match release_owner {
            Some((adapter, registration)) => Some(
                adapter
                    .try_hold_build_release_ingress(&registration)
                    .await
                    .ok_or_else(|| MobError::LifecycleOperationPending {
                        intent: format!("build update of session '{}'", registration.session_id()),
                    })?,
            ),
            None => None,
        };
        self.commit_prepared_dsl_input_after(prepared, move || async move {
            let commit = store
                .commit_identity_change(&crate::store::IdentityChangeWrite {
                    receipt: written,
                    rows: row.into_iter().collect(),
                    events: Vec::new(),
                })
                .await
                .map_err(MobError::from)?;
            if update {
                store_owned_update_commit(commit)?;
                #[cfg(feature = "runtime-adapter")]
                if let Some(ingress) = ingress {
                    ingress.commit();
                }
                Ok(())
            } else {
                crate::runtime::identity_change::committed_change_events(commit).map(|_| ())
            }
        })
        .await?;
        if let Some(owner) = edge_owner {
            Box::pin(self.unwire_ended_owned_edges(&ended_edges)).await;
            Box::pin(self.realize_owned_edges_of(std::slice::from_ref(&owner))).await;
        }
        if let Some((identity, context, instructions, labels)) = seat_inputs {
            // The roster follows the row in the step that committed it,
            // whatever the update's member step then answers and whether
            // or not its caller is still there: what decides on a member's
            // labels reads the roster. No seat row is written here: the
            // member's next seat writes it, and the row committed above
            // records the restamp as owed until then
            // ([`crate::roster::Roster::set_store_owned_seat_labels`]).
            let relabelled = self
                .roster
                .write()
                .await
                .set_store_owned_seat_labels(&identity, &labels);
            if relabelled {
                self.publish_machine_state_projection();
            }
            if super::super::boot_plan::domain_member_seat_session_unborn(
                self.dsl_authority.state(),
                &identity,
            ) {
                self.roster.write().await.set_store_owned_seat_inputs(
                    &identity,
                    context,
                    instructions,
                );
            }
            // A kept, live member keeps serving the run in progress. Hand
            // the release to the actor at commit, even if the editor has
            // gone away. Unseated, archived and dormant members take the
            // row directly when they next build.
            #[cfg(feature = "runtime-adapter")]
            if let Some(expected) = release_registration
                && let Some(decided) = verdicts
                    .iter_mut()
                    .find(|entry| entry.agent_identity == identity)
                    .and_then(|entry| entry.verdict.as_mut().ok())
                && decided.verdict == mob_dsl::IdentityEntryVerdict::Kept
            {
                decided.build_release = self
                    .start_build_release(&identity, release_authority, expected)
                    .await;
            }
        }
        Ok(DeclarationStep {
            verdicts,
            change: Some(DeclaredChangeAnswer::Committed(receipt)),
        })
    }

    /// The runtime mode `declaration` is decided with: its own, or its
    /// role's for a spec that names none. `role_modes` keeps each role the
    /// caller's step resolved, so a role is resolved once per step.
    async fn declared_runtime_mode(
        &self,
        declaration: &IdentityDeclaration,
        role_modes: &mut BTreeMap<ProfileName, crate::MobRuntimeMode>,
    ) -> Result<crate::MobRuntimeMode, MobError> {
        if let Some(runtime_mode) = declaration.runtime_mode {
            return Ok(runtime_mode);
        }
        if let Some(runtime_mode) = role_modes.get(&declaration.profile_name) {
            return Ok(*runtime_mode);
        }
        let profile = self
            .definition
            .resolve_profile(&declaration.profile_name, self.realm_profile_store.as_ref())
            .await?;
        role_modes.insert(declaration.profile_name.clone(), profile.runtime_mode);
        Ok(profile.runtime_mode)
    }

    /// Decide `declarations` as a declared apply of the same roster would,
    /// on a copy of the machine authority that is dropped with this step
    /// (`MobHandle::preview_declared_roster`): each identity's verdict is
    /// MobMachine's own (`DeclareIdentityEntry`), read from the copy's
    /// transitions. Nothing is committed: no machine state, no journal row,
    /// no open fact of an apply, no member step.
    ///
    /// A mob that reads Stopped is decided as after its resume: the copy
    /// takes the machine's own `Resume` first, so the verdicts are the ones
    /// the roster's apply gets once the mob runs. A resume the machine does
    /// not admit now (one in progress, a Stop that has not finished) answers
    /// an invalid transition, as a resume of the mob itself does, and so
    /// does a mob that is neither running nor stopped.
    ///
    /// A listed legacy member the roster's apply offers MobMachine's
    /// adoption first is offered it on the copy, every one before the first
    /// declaration as the apply does, so its declaration is decided on what
    /// the adoption leaves. A candidate composition adopts and declares
    /// nothing on the copy either: its refusal reports the verdict an
    /// authoritative composition gives the same declaration over the same
    /// state (`would_be`), which is the verdict answered.
    pub(super) async fn preview_declared_entries(
        &self,
        declarations: Vec<PreviewedDeclaration>,
    ) -> Result<DeclarationPreview, MobError> {
        let mut role_modes: BTreeMap<ProfileName, crate::MobRuntimeMode> = BTreeMap::new();
        let mut resolved = Vec::with_capacity(declarations.len());
        for previewed in declarations {
            let runtime_mode = self
                .declared_runtime_mode(&previewed.declaration, &mut role_modes)
                .await;
            resolved.push((previewed, runtime_mode));
        }

        let mut authority = self.dsl_authority.fork();
        let decided_as_resumed = match authority.state().lifecycle_phase {
            mob_dsl::MobPhase::Running => false,
            mob_dsl::MobPhase::Stopped => {
                match mob_dsl::MobMachineMutator::apply(
                    &mut authority,
                    mob_dsl::MobMachineInput::Resume,
                ) {
                    // The copy's resume names what a resume of the mob
                    // realizes (its journal row, the release of the run
                    // starts its Stop held, the reopening of its members'
                    // peer ingress): none of it is realized here.
                    Ok(transition) => self.drop_preview_effects(transition.effects()),
                    Err(error) => {
                        tracing::debug!(
                            mob_id = %self.definition.id,
                            %error,
                            "MobMachine does not admit the stopped mob's resume now: its \
                             declared roster is not previewed"
                        );
                        return Err(self.invalid_transition_to(MobState::Running));
                    }
                }
                true
            }
            mob_dsl::MobPhase::Completed | mob_dsl::MobPhase::Destroyed => {
                return Err(self.invalid_transition_to(MobState::Running));
            }
        };

        // The adoptions the apply offers first, on the copy. One that the
        // copy rejects, or that it answers for another incarnation than the
        // one observed, leaves its identity undecided.
        let mut undecided: BTreeMap<AgentIdentity, MobError> = BTreeMap::new();
        for (previewed, _) in &resolved {
            let declaration = &previewed.declaration;
            let Some(observed) = declaration.legacy else {
                continue;
            };
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(&declaration.agent_identity);
            let adoption = mob_dsl::MobMachineMutator::apply(
                &mut authority,
                mob_dsl::MobMachineInput::AdoptLegacyIdentityEntry {
                    agent_identity: dsl_identity.clone(),
                    generation: mob_dsl::Generation::from_domain(observed.generation),
                    durable_identity_marker: observed.marks.durable_identity,
                    own_identity_label: observed.marks.own_identity_label,
                    listed: true,
                    intent_row: previewed.legacy_intent_row,
                },
            )
            .map_err(|error| MobError::MobMachineRejected {
                context: "declared_roster_preview",
                reason: format!("the adoption of '{}': {error}", declaration.agent_identity),
            })
            .and_then(|transition| {
                self.drop_preview_effects(transition.effects());
                transition
                    .effects()
                    .iter()
                    .find_map(|effect| match effect {
                        mob_dsl::MobMachineEffect::LegacyIdentityEntryAdoptionResolved {
                            agent_identity,
                            verdict,
                        } if agent_identity == &dsl_identity => Some(*verdict),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "MobMachine answered no adoption verdict for member '{}'",
                            declaration.agent_identity
                        ))
                    })
            });
            match adoption {
                Ok(verdict)
                    if crate::runtime::identity_entry::legacy_adoption_answer(verdict)
                        .is_some() => {}
                Ok(_) => {
                    undecided.insert(
                        declaration.agent_identity.clone(),
                        MobError::LifecycleOperationPending {
                            intent: format!(
                                "preview the declaration of '{}', whose member's incarnation \
                                 moved while it was observed",
                                declaration.agent_identity
                            ),
                        },
                    );
                }
                Err(error) => {
                    undecided.insert(declaration.agent_identity.clone(), error);
                }
            }
        }

        let mut verdicts = Vec::with_capacity(resolved.len());
        for (previewed, runtime_mode) in resolved {
            let declaration = previewed.declaration;
            let agent_identity = declaration.agent_identity.clone();
            if let Some(error) = undecided.remove(&agent_identity) {
                verdicts.push(PreviewedVerdict {
                    agent_identity,
                    verdict: Err(error),
                });
                continue;
            }
            let runtime_mode = match runtime_mode {
                Ok(runtime_mode) => runtime_mode,
                Err(error) => {
                    verdicts.push(PreviewedVerdict {
                        agent_identity,
                        verdict: Err(error),
                    });
                    continue;
                }
            };
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(&agent_identity);
            let verdict = mob_dsl::MobMachineMutator::apply(
                &mut authority,
                declaration.machine_input(runtime_mode),
            )
            .map_err(|error| MobError::MobMachineRejected {
                context: "declared_roster_preview",
                reason: format!("'{agent_identity}': {error}"),
            })
            .and_then(|transition| {
                self.drop_preview_effects(transition.effects());
                transition
                    .effects()
                    .iter()
                    .find_map(|effect| match effect {
                        mob_dsl::MobMachineEffect::IdentityEntryDeclared {
                            agent_identity,
                            verdict,
                            would_be,
                            ..
                        } if agent_identity == &dsl_identity => Some((*verdict, *would_be)),
                        _ => None,
                    })
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "MobMachine answered no declared apply verdict for '{agent_identity}'"
                        ))
                    })
            })
            .and_then(|(verdict, would_be)| match (verdict, would_be) {
                // A candidate composition's refusal: the verdict it reports an
                // authoritative composition would give.
                (mob_dsl::IdentityEntryVerdict::RefusedNonAuthoritative, Some(would_be)) => {
                    Ok(would_be)
                }
                (mob_dsl::IdentityEntryVerdict::RefusedNonAuthoritative, None) => {
                    Err(MobError::Internal(format!(
                        "MobMachine refused '{agent_identity}' as a candidate's declaration \
                         without the verdict it would give"
                    )))
                }
                (verdict, _) => Ok(verdict),
            });
            verdicts.push(PreviewedVerdict {
                agent_identity,
                verdict,
            });
        }
        Ok(DeclarationPreview {
            verdicts,
            decided_as_resumed,
        })
    }

    /// The effects of one step a roster preview took on its copy of the
    /// machine authority: dropped with the copy, none is realized (no
    /// journal row, no store write, no session or member step, nothing
    /// sent). A test reads which effects the copy's steps produced.
    fn drop_preview_effects(&self, effects: &[mob_dsl::MobMachineEffect]) {
        tracing::trace!(
            mob_id = %self.definition.id,
            effects = effects.len(),
            "a roster preview's step drops its effects with its copy of the machine authority"
        );
        #[cfg(test)]
        crate::runtime::declared_apply::record_preview_dropped_effects_for_test(
            &self.definition.id,
            effects,
        );
    }

    /// Open a declared apply (`OpenDeclaredApply`): MobMachine's verdict,
    /// `Opened` or `Busy` (another apply of the mob is open). A mob that is
    /// not running answers an invalid transition.
    pub(super) fn open_declared_apply(
        &mut self,
    ) -> Result<mob_dsl::DeclaredApplyOpenVerdict, MobError> {
        let effects = self.apply_dsl_input_collect_effects(
            mob_dsl::MobMachineInput::OpenDeclaredApply,
            "open_declared_apply",
        )?;
        let verdict = effects
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::DeclaredApplyOpenResolved { verdict } => Some(*verdict),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal("MobMachine answered no declared apply opening".to_string())
            })?;
        if verdict == mob_dsl::DeclaredApplyOpenVerdict::MobNotRunning {
            return Err(self.invalid_transition_to(MobState::Running));
        }
        Ok(verdict)
    }

    /// Close the open declared apply (`CloseDeclaredApply`), in every
    /// lifecycle phase.
    pub(super) fn close_declared_apply(&mut self) -> Result<(), MobError> {
        self.apply_dsl_input(
            mob_dsl::MobMachineInput::CloseDeclaredApply,
            "close_declared_apply",
        )
    }

    /// Unlist one roster-owned identity (`UnlistIdentityEntry`) in one
    /// MobMachine step, decided on that identity alone: a seated Declared
    /// entry is marked (the handle retires its member with the cause
    /// Unlisted), an unseated one ends at once, one with a member step in
    /// flight is deferred, and any other name is left as it is. No other
    /// entry is read or changed. An unseated entry's end ends its identity
    /// (MobMachine names it, `IdentityEnded`): its scoped tool grants, and
    /// those of its archived session, end before the step commits, and a
    /// failure fails the step, which commits nothing. A mob that is not
    /// running answers an invalid transition.
    pub(super) async fn unlist_identity_entry(
        &mut self,
        identity: &AgentIdentity,
    ) -> Result<mob_dsl::UnlistEntryVerdict, MobError> {
        let prepared = self.prepare_dsl_input_transition(
            mob_dsl::MobMachineInput::UnlistIdentityEntry {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            },
            "unlist_identity_entry",
        )?;
        let verdict = prepared
            .transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::IdentityEntryUnlisted { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal("MobMachine answered no unlist verdict".to_string())
            })?;
        if verdict == mob_dsl::UnlistEntryVerdict::MobNotRunning {
            return Err(self.invalid_transition_to(MobState::Running));
        }
        self.end_tool_grants_of_ended_identities(
            prepared.transition.effects(),
            "its identity entry was unlisted",
        )
        .await?;
        self.commit_prepared_dsl_transition(prepared)?;
        Ok(verdict)
    }

    /// Take `identity`'s declared entry over for a host's adoption
    /// (`TakeOverIdentityEntry`) in one MobMachine step, decided on that
    /// identity alone: a seated Declared entry is marked adopting (the end of
    /// its member's retirement ends it), an unseated one ends at once, one
    /// with a member step in flight is deferred, and any other name is left
    /// as it is. A mob that is not running answers an invalid transition.
    pub(super) fn take_over_identity_entry(
        &mut self,
        identity: &AgentIdentity,
    ) -> Result<mob_dsl::HostAdoptionEntryVerdict, MobError> {
        let effects = self.apply_dsl_input_collect_effects(
            mob_dsl::MobMachineInput::TakeOverIdentityEntry {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            },
            "take_over_identity_entry",
        )?;
        let verdict = effects
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::IdentityEntryTakenOver { verdict, .. } => Some(*verdict),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal("MobMachine answered no takeover verdict".to_string())
            })?;
        if verdict == mob_dsl::HostAdoptionEntryVerdict::MobNotRunning {
            return Err(self.invalid_transition_to(MobState::Running));
        }
        Ok(verdict)
    }

    /// Seal a complete declared roster (`SealDeclaredRoster`) in one
    /// MobMachine step, and answer the Declared entries it marked (whose
    /// members the handle retires) and the ones the step ended at once. The
    /// seal ends no entry itself: on the step's own prepared authority, each
    /// unseated entry the roster does not list and no host's intent row
    /// names (`intent_named`, entries the seal leaves as they are) is
    /// unlisted first (`UnlistIdentityEntry`, which ends a Declared one,
    /// naming the end, defers it while a member step of it is in flight, and
    /// leaves any other entry as it is), and only then is the roster sealed;
    /// MobMachine refuses a seal while an unseated Declared entry it would
    /// end remains.
    /// The identities the step ends have their scoped tool grants, and those
    /// of their archived sessions, ended before the step commits. Ending
    /// grants for several identities in one step is not atomic: when one
    /// identity's end fails, the ends already made stay made (they fail
    /// closed), the step fails and nothing else commits, and a retry ends the
    /// rest. A mob that is not running answers an invalid transition.
    pub(super) async fn seal_declared_roster(
        &mut self,
        desired: BTreeSet<AgentIdentity>,
        intent_named: BTreeSet<AgentIdentity>,
    ) -> Result<SealAnswer, MobError> {
        let before = self.dsl_authority.state().identity_entry_origins.clone();
        let desired: BTreeSet<mob_dsl::AgentIdentity> = desired
            .iter()
            .map(mob_dsl::AgentIdentity::from_domain)
            .collect();
        let intent_named: BTreeSet<mob_dsl::AgentIdentity> = intent_named
            .iter()
            .map(mob_dsl::AgentIdentity::from_domain)
            .collect();
        let mut authority = self.dsl_authority.prepare_authority();
        // The unseated entries the roster leaves out, whatever their
        // custody, but for those a host's intent row names, which the seal
        // leaves as they are: MobMachine decides each one's unlist (a
        // store-owned entry's answers NotADeclaredEntry and changes nothing).
        let unlisted: Vec<mob_dsl::AgentIdentity> = {
            let state = authority.state();
            state
                .identity_entry_origins
                .keys()
                .filter(|dsl_identity| {
                    !desired.contains(*dsl_identity)
                        && !intent_named.contains(*dsl_identity)
                        && !state.identity_to_runtime.contains_key(*dsl_identity)
                })
                .cloned()
                .collect()
        };
        let rejected = |input: &mob_dsl::MobMachineInput, error: &dyn std::fmt::Display| {
            MobError::Internal(format!(
                "DSL authority prepare (seal_declared_roster) rejected {input:?}: {error}"
            ))
        };
        let mut effects = Vec::new();
        let mut phase_changed = false;
        for agent_identity in unlisted {
            let input = mob_dsl::MobMachineInput::UnlistIdentityEntry { agent_identity };
            let transition = mob_dsl::MobMachineMutator::apply(&mut authority, input.clone())
                .map_err(|error| rejected(&input, &error))?;
            phase_changed |= transition.from_phase != transition.to_phase;
            effects.extend(transition.into_effects());
        }
        let input = mob_dsl::MobMachineInput::SealDeclaredRoster {
            desired,
            intent_named,
        };
        let transition = mob_dsl::MobMachineMutator::apply(&mut authority, input.clone())
            .map_err(|error| rejected(&input, &error))?;
        if transition
            .effects()
            .iter()
            .any(|effect| matches!(effect, mob_dsl::MobMachineEffect::DeclaredRosterSealRefused))
        {
            return Err(MobError::Internal(
                "MobMachine refused the seal: an unseated Declared entry the roster does not \
                 list remained after its unlist"
                    .to_string(),
            ));
        }
        let verdict = transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::DeclaredRosterSealed { verdict } => Some(*verdict),
                _ => None,
            })
            .ok_or_else(|| MobError::Internal("MobMachine answered no seal verdict".to_string()))?;
        if verdict == mob_dsl::DeclaredRosterSealVerdict::MobNotRunning {
            return Err(self.invalid_transition_to(MobState::Running));
        }
        phase_changed |= transition.from_phase != transition.to_phase;
        effects.extend(transition.into_effects());
        let state = authority.state();
        let identity =
            |dsl_identity: &mob_dsl::AgentIdentity| AgentIdentity::from(dsl_identity.0.as_str());
        // The marked members whose retirement has not started: the handle
        // retires each, and its start row records the cause.
        let marked = state
            .identity_entry_retiring
            .iter()
            .filter(|dsl_identity| {
                state
                    .identity_to_runtime
                    .get(*dsl_identity)
                    .is_some_and(|runtime| {
                        state.member_state_markers.get(runtime)
                            != Some(&mob_dsl::MobMemberState::Retiring)
                    })
            })
            .map(identity)
            .collect();
        let removed = before
            .keys()
            .filter(|dsl_identity| !state.identity_entry_origins.contains_key(*dsl_identity))
            .map(identity)
            .collect();
        self.end_tool_grants_of_ended_identities(
            &effects,
            "a complete roster's seal unlisted its identity entry",
        )
        .await?;
        self.commit_prepared_dsl_input(PreparedDslInput {
            authority,
            effects,
            phase_changed,
        })?;
        Ok(SealAnswer {
            verdict,
            marked,
            removed,
        })
    }
}
