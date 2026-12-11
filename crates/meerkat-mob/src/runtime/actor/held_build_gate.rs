//! The grant gate of a member build its host held for unpublished tools,
//! judged where the host releases the hold.
//!
//! A member build its host holds until it has published the member's tools
//! ([`crate::MemberBuildPrepared::HoldUntilReleased`], or a hold the host
//! placed for [`crate::HostRunStartHoldReason::ToolsNotPublished`]) comes
//! before those tools. Its own grant gate cannot judge a tool name then: a
//! name the host is about to publish and a name that nothing will ever
//! provide look the same to it. The build therefore leaves the tool names of
//! its own gate to the release of the hold
//! ([`HeldBuildGate`](crate::runtime::member_grant_gate::HeldBuildGate)): the
//! gate installs each where the build mounts the tool, so the tool is gated
//! from the moment it appears, and the build is not refused for it.
//!
//! The release is where the host says the tools are published, and nothing
//! has run yet: the member starts no run while it is held. So the release
//! judges the names first, from the member's live session
//! (`meerkat::judge_held_member_grant_gate`). A name nothing provides, or one
//! the build's tool policy refused, breaks the member with the gate's
//! refusal, the hold stays, and the release answers
//! [`MobError::MemberRestoreFailed`]: a gate that names a tool nothing
//! provides is refused before the member runs, as at a build. A later
//! release of that member is answered the same failure and judges nothing:
//! the member stays Broken and held until a lifecycle step builds it again.
//! A host that never releases keeps the member held: it starts no run, and
//! nothing is judged. A release that comes while the build that left the
//! names is still in flight (the mob holds the member Waking) is refused
//! with the hold kept: released then, that build would end under no hold
//! with its names judged by nobody. A member the mob holds Dormant has no
//! build in flight: a session an earlier wake left live is judged, and
//! with none the release goes on as before, and the member's next build,
//! under no hold, judges its own gate.
//!
//! Two limits. A missing name is judged from the tool catalog the member's
//! session service answers (`MobSessionService::tool_catalog_view`), which
//! both stock services answer. A host's own service that answers none has no
//! missing name refused, at the held build or here: a misspelt name then
//! gates nothing and is refused nowhere, and the release logs a warning that
//! the names were not checked. And a missing name that only the member's
//! declared tool vocabulary knows is refused as unknown here, where a build
//! refuses it as not mounted: a host may add to that vocabulary after the
//! mob has made the build's options, so the mob does not keep it.
//!
//! What the build left is kept by the member's provisioner in this process,
//! as the hold is, until the release judged it, a later build of the session
//! under no hold forgot it, or the session was retired. A restart builds the
//! member again and judges again.

use super::*;

/// The longest a release waits for the held member's live session to answer
/// the reads its gate is judged from. A held member starts no run, so its
/// session answers at once; a session that still does not answer is not
/// waited for longer, and the release is refused with the hold kept.
const HELD_BUILD_GATE_READ_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// What the member's live session answered about its tools.
struct HeldMemberTools {
    /// Its tool catalog, when its service reports one.
    catalog: Option<meerkat_core::ToolCatalogView>,
    /// A tool source of its external tool surface is still being added or
    /// reloaded: it may yet provide a tool.
    sources_in_motion: bool,
}

impl MobActor {
    /// Judge what `agent_identity`'s held build left to the release of its
    /// `ToolsNotPublished` hold, before the hold is released. `None` when
    /// the release may go on: nothing was left, or every name stands.
    /// `Some` is what the release answers instead, with the hold kept: the
    /// member recorded Broken for a refused gate
    /// ([`MobError::MemberRestoreFailed`]), that failure again for a member
    /// the mob already holds Broken, or, breaking nothing and judged again
    /// by the next release, the failure to read the member's tools and a
    /// build that is not live yet ([`Self::held_build_not_live`]).
    pub(super) async fn judge_held_build_gate_at_release(
        &mut self,
        agent_identity: &AgentIdentity,
        reason: crate::runtime::stop_report::HostRunStartHoldReason,
    ) -> Option<MobError> {
        if reason != crate::runtime::stop_report::HostRunStartHoldReason::ToolsNotPublished {
            return None;
        }
        let member_ref = self
            .roster
            .read()
            .await
            .get(agent_identity)
            .map(|entry| entry.member_ref.clone())?;
        let left = self.provisioner.held_build_gate(&member_ref)?;
        let session_id = member_ref.bridge_session_id()?.clone();
        // A member the mob already holds Broken stays so until a lifecycle
        // step builds it again: an earlier release refused its gate, or its
        // build failed. The release answers that failure again, keeps the
        // hold and judges nothing. A release that passed now would let a
        // member the mob holds Broken start its runs.
        if let Some(reason) = self
            .dsl_authority
            .state()
            .member_restore_failures
            .get(&mob_dsl::AgentIdentity::from_domain(agent_identity))
            .cloned()
        {
            return Some(MobError::MemberRestoreFailed {
                member_id: agent_identity.clone(),
                session_id: Some(session_id),
                reason,
                hold: None,
                cause_data: None,
            });
        }
        // What the mob holds of the member's residency says whether its build
        // can be read. Waking: a wake's build is in flight, and its session
        // answers nothing certain yet (the runtime may hold its registration
        // before the build has installed its gate). Released now, that build
        // would end under no hold with the names it left judged by nobody:
        // the release is refused and the hold stays. Dormant: no build of
        // the member is in flight. A session an earlier wake left live is
        // judged as a live member's is; with no live session nothing stands
        // to be judged, so the release goes on, it cancels the staged hold,
        // and the member's next build, under no hold, judges its own gate.
        // The actor alone moves a member's residency, in its command order,
        // so no build starts between this answer and the release.
        let dormant = match self
            .dsl_authority
            .state()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(agent_identity))
        {
            Some(mob_dsl::MemberMaterializationPhase::Waking) => {
                return Some(Self::held_build_not_live(agent_identity));
            }
            Some(mob_dsl::MemberMaterializationPhase::Dormant) => true,
            Some(mob_dsl::MemberMaterializationPhase::Live) | None => false,
        };
        // The gate the member's live build runs.
        let Some(running) = self
            .runtime_adapter
            .as_ref()?
            .tool_grant_gate(&session_id)
            .await
        else {
            return (!dormant).then(|| Self::held_build_not_live(agent_identity));
        };
        let tools = match self.read_held_member_tools(&session_id).await {
            Ok(Some(tools)) => tools,
            Ok(None) => return (!dormant).then(|| Self::held_build_not_live(agent_identity)),
            Err(detail) => {
                return Some(MobError::Internal(format!(
                    "the grant gate of '{agent_identity}' could not be judged at the release of \
                     its run starts, which stay held: {detail}"
                )));
            }
        };
        if tools.catalog.is_none() {
            // The limit the module states: this service answers no tool
            // catalog, so no name is refused for being provided nowhere.
            tracing::warn!(
                mob_id = %self.definition.id,
                agent_identity = %agent_identity,
                names = left.names.len(),
                "the session service of a held member answers no tool catalog: the tool names \
                 of its grant gate were not checked against its tools at the release of its run \
                 starts"
            );
        }
        let refusal = meerkat::judge_held_member_grant_gate(
            &left.names,
            left.sources_may_follow || tools.sources_in_motion,
            &running,
            tools.catalog.as_ref(),
        )
        .err()?;
        let reason = format!(
            "the grant gate of member '{agent_identity}' was refused where its host released \
             its run starts, which stay held: {}",
            meerkat_core::error::AgentError::ToolGrantGateRefused(Box::new(refusal))
        );
        if let Err(error) = self.apply_dsl_signal(
            mob_dsl::MobMachineSignal::RecoverMemberRestoreFailure {
                agent_identity: mob_dsl::AgentIdentity::from_domain(agent_identity),
                reason: reason.clone(),
            },
            "judge_held_build_gate_at_release",
        ) {
            tracing::error!(
                mob_id = %self.definition.id,
                agent_identity = %agent_identity,
                %error,
                "MobMachine rejected the restore failure of a member whose held build's grant \
                 gate was refused at its release"
            );
        }
        tracing::error!(
            mob_id = %self.definition.id,
            agent_identity = %agent_identity,
            reason = %reason,
            "a held member's grant gate was refused at the release of its run starts; marked \
             member broken"
        );
        self.record_member_restore_failure(
            agent_identity,
            crate::runtime::handle::RestoreFailureDiagnostic {
                bridge_session_id: Some(session_id.clone()),
                reason: reason.clone(),
                hold: None,
                cause_data: None,
                registration_refusal: None,
            },
        )
        .await;
        Some(MobError::MemberRestoreFailed {
            member_id: agent_identity.clone(),
            session_id: Some(session_id),
            reason,
            hold: None,
            cause_data: None,
        })
    }

    /// What the release of a `ToolsNotPublished` hold answers, with the hold
    /// kept, when a build left names to it and that build cannot be read: a
    /// wake's build in flight, or a live member whose session does not
    /// answer in this process. Nothing is broken; the host releases again
    /// once the member is live.
    fn held_build_not_live(agent_identity: &AgentIdentity) -> MobError {
        MobError::Internal(format!(
            "the grant gate of '{agent_identity}' could not be judged at the release of its run \
             starts, which stay held: the member's build is not live yet; release again once \
             the member is live"
        ))
    }

    /// Forget what `agent_identity`'s held build left to the release of its
    /// `ToolsNotPublished` hold: the release judged it and released the
    /// hold.
    pub(super) async fn forget_held_build_gate_after_release(
        &self,
        agent_identity: &AgentIdentity,
        reason: crate::runtime::stop_report::HostRunStartHoldReason,
    ) {
        if reason != crate::runtime::stop_report::HostRunStartHoldReason::ToolsNotPublished {
            return;
        }
        if let Some(member_ref) = self
            .roster
            .read()
            .await
            .get(agent_identity)
            .map(|entry| entry.member_ref.clone())
        {
            self.provisioner.forget_held_build_gate(&member_ref);
        }
    }

    /// Read the held member's tools from its live session `session_id`:
    /// `Ok(None)` when the session is not live in this process, `Err` with
    /// the reason when it did not answer.
    async fn read_held_member_tools(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<HeldMemberTools>, String> {
        let not_live = |error: &meerkat_core::service::SessionError| {
            matches!(error, meerkat_core::service::SessionError::NotFound { .. })
        };
        let read = async {
            let catalog = match self.session_service.tool_catalog_view(session_id).await {
                Ok(catalog) => catalog,
                Err(error) if not_live(&error) => return Ok(None),
                Err(error) => {
                    return Err(format!(
                        "its session's tool catalog could not be read: {error}"
                    ));
                }
            };
            let surface = match self
                .session_service
                .external_tool_surface_snapshot(session_id)
                .await
            {
                Ok(surface) => surface,
                Err(error) if not_live(&error) => return Ok(None),
                Err(error) => {
                    return Err(format!(
                        "its session's external tool surface could not be read: {error}"
                    ));
                }
            };
            let sources_in_motion = surface.is_some_and(|surface| {
                surface.entries.iter().any(|entry| {
                    entry.pending_op != meerkat_core::ExternalToolSurfacePendingOp::None
                        || matches!(
                            entry.staged_op,
                            meerkat_core::ExternalToolSurfaceStagedOp::Add
                                | meerkat_core::ExternalToolSurfaceStagedOp::Reload
                        )
                })
            });
            Ok(Some(HeldMemberTools {
                catalog,
                sources_in_motion,
            }))
        };
        match crate::tokio::time::timeout(HELD_BUILD_GATE_READ_BOUND, read).await {
            Ok(read) => read,
            Err(_) => Err(format!(
                "its session did not answer the read of its tools within \
                 {HELD_BUILD_GATE_READ_BOUND:?}"
            )),
        }
    }
}
