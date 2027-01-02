//! Owned edges (0.9.11): the edges an identity change declares, each owned
//! by the identity whose change declared it.
//!
//! An identity's create or update lists its peers
//! ([`super::CreatedIdentityRequest::peers`],
//! [`super::StoreOwnedIdentityUpdate::peers_add`]), each with the peer rule
//! that admitted it, and the change's step declares each edge on MobMachine
//! (`DeclareOwnedIdentityEdge`) and writes it into the owner's row
//! ([`crate::CreatedIdentityRecord::owned_edges`]) in the change's store
//! transaction. MobMachine keeps the one edge custody map of the mob
//! (`identity_edge_owners`): an owner is a store-owned identity, and the
//! edge's other end an identity of either custody. A second declaration of
//! an owned edge gives no custody.
//!
//! The map is the edge's desired record; its realization is the mob's
//! ordinary wiring. The edge is in force while both its ends are identity
//! entries, and MobMachine decides it (`AdmitOwnedEdgeRealization`, read
//! before each realization's wire): an edge in force is wired once both its
//! ends are seated, by the change's own step when they are seated already,
//! and otherwise by the seat of the end that was not (a create's seat, an
//! unarchive, the re-listing of a roster-owned identity, a start). An
//! archive of an end leaves the edge declared and unrealized, and the end's
//! seat realizes it again. An unlisting of an end leaves it declared and out
//! of force: the end's name is free, and a worker that takes it is no end of
//! the edge, neither wired by it nor refused a plain unwire of its own
//! wiring; the end's re-listing brings the edge back in force. No durable
//! record of the unlisting is needed, since the owner's row holds the edge.
//! An edge enables nothing: a member reaches its peers only with the tools
//! its profile grants.
//!
//! An owned edge ends only by its owner's change
//! ([`super::StoreOwnedIdentityUpdate::peers_remove`]), by the host's policy
//! reload that denies it ([`super::MobHandle::end_denied_identity_edge`]), by
//! the removal of either end, which ends it in the removal's own step and
//! store transaction with the tombstone, and by the mob's reset or destroy.
//! A plain unwire of an owned edge in force is refused
//! ([`crate::MobError::OwnedIdentityEdge`]): no other identity's change, the
//! requester's included, ends it. The start recovers each edge from its
//! owner's row (`RecoverOwnedIdentityEdge`), an import restores the edges of
//! the rows it restores the same way (`RestoreOwnedIdentityEdge`), and both
//! realize the edges in force that are left unrealized.

use std::collections::BTreeSet;

use crate::MobError;
use crate::ids::AgentIdentity;
use crate::machines::mob_machine as mob_dsl;

use super::identity_change::IdentityChangeCommand;
use super::mob_member_lifecycle_projection::MobMemberLifecycleProjection;

/// The owned edges of `members` a realization may wire in `state`: each
/// joins a member of `members` to another member, both seated and active,
/// and MobMachine has not wired it. Each unordered pair once, as (member of
/// `members`, other end), in edge order. These are the wire's own facts:
/// whether the edge is in force, and so realized at all, is MobMachine's
/// verdict on each (`AdmitOwnedEdgeRealization`).
pub(super) fn owned_edge_candidates(
    state: &mob_dsl::MobMachineState,
    members: &[AgentIdentity],
) -> Vec<(AgentIdentity, AgentIdentity)> {
    if members.is_empty() || state.identity_edge_owners.is_empty() {
        return Vec::new();
    }
    let members: std::collections::HashSet<&str> =
        members.iter().map(AgentIdentity::as_str).collect();
    let mut pairs = Vec::new();
    for edge in state.identity_edge_owners.keys() {
        let (local, peer) = if members.contains(edge.a.0.as_str()) {
            (&edge.a, &edge.b)
        } else if members.contains(edge.b.0.as_str()) {
            (&edge.b, &edge.a)
        } else {
            continue;
        };
        if !pending_edge(state, edge) {
            continue;
        }
        pairs.push((
            AgentIdentity::from(local.0.as_str()),
            AgentIdentity::from(peer.0.as_str()),
        ));
    }
    pairs
}

fn pending_edge(state: &mob_dsl::MobMachineState, edge: &mob_dsl::WiringEdge) -> bool {
    let seated_and_active = |identity: &mob_dsl::AgentIdentity| {
        state.identity_to_runtime.contains_key(identity)
            && MobMemberLifecycleProjection::is_active_machine_lifecycle(
                &state.member_lifecycle_for_identity(identity),
            )
    };
    !state.wiring_edges.contains(edge) && seated_and_active(&edge.a) && seated_and_active(&edge.b)
}

/// The watch only decides whether to wake the actor. Avoid copying the
/// owners and building every pair while holding the watch read lock.
fn has_pending_owned_edge(state: &mob_dsl::MobMachineState) -> bool {
    let mut owners = None;
    state.identity_edge_owners.iter().any(|(edge, owner)| {
        if !pending_edge(state, edge) {
            return false;
        }
        // MobMachine normally guarantees the owner is an endpoint. Keep
        // the full owner-set semantics even outside that invariant.
        if owner == &edge.a || owner == &edge.b {
            return true;
        }
        let owners = owners
            .get_or_insert_with(|| state.identity_edge_owners.values().collect::<BTreeSet<_>>());
        owners.contains(&edge.a) || owners.contains(&edge.b)
    })
}

/// The owners of every owned edge in `state`.
pub(super) fn edge_owners(state: &mob_dsl::MobMachineState) -> Vec<AgentIdentity> {
    state
        .identity_edge_owners
        .values()
        .map(|owner| AgentIdentity::from(owner.0.as_str()))
        .collect()
}

/// What the end of an owned edge by the host's policy reload answers
/// ([`super::MobHandle::end_denied_identity_edge`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnedEdgeEndOutcome {
    /// The edge ended: its owner's row no longer holds it, and its
    /// realization is unwired.
    Ended,
    /// Another identity owns the edge than the one named: nothing changed.
    NotOwner,
    /// No identity owns the edge: nothing changed.
    Absent,
}

impl super::MobHandle {
    /// End the owned edge `owner` holds to `peer` because the host's policy
    /// reload denies it under the peer rules now in force (0.9.11). The host
    /// names the edge's owner, as its read of the owner's row shows it; the
    /// edge ends whatever the custody of its other end, and an adopted edge
    /// ends as any other. MobMachine decides the end, the owner's row is
    /// written without the edge before the machine commits, and the edge's
    /// realization is unwired: the members of a wired edge get the unwire's
    /// notices, and the host notifies whom its policy names.
    ///
    /// An edge another identity owns answers
    /// [`OwnedEdgeEndOutcome::NotOwner`] and one no identity owns
    /// [`OwnedEdgeEndOutcome::Absent`], both with nothing changed. Refused
    /// typed ([`MobError::IdentityChangeRefused`]): the mob's identity
    /// changes held (retryable), a candidate composition, a mob that is not
    /// running and a custom storage composition.
    pub async fn end_denied_identity_edge(
        &self,
        owner: AgentIdentity,
        peer: AgentIdentity,
    ) -> Result<OwnedEdgeEndOutcome, MobError> {
        self.send_actor_command(|reply_tx| {
            super::MobCommand::IdentityChange(Box::new(IdentityChangeCommand::EndDeniedEdge {
                owner,
                peer,
                reply_tx,
            }))
        })
        .await?
    }

    /// Realize every owned edge in force whose ends are both seated and
    /// which the mob has not wired yet: a start's and a resume's pass after
    /// their seats, off the caller's path (a start returns without waiting
    /// for the actor's turn). Read first from the machine state the actor
    /// published: a mob with no owned edge whose ends are seated and
    /// unwired sends nothing, and the actor's pass asks MobMachine which of
    /// them are in force. Never fails its caller: an edge it cannot realize
    /// stays owed its repair, and the failure is logged.
    pub(super) async fn realize_owned_identity_edges(&self) {
        let pending = {
            let state = self.machine_state_watch_rx.borrow();
            has_pending_owned_edge(&state)
        };
        if !pending {
            return;
        }
        let handle = self.non_owning();
        // From this spawn to the command's arrival in the actor's queue
        // nothing of the actor holds the realization: it holds a work guard
        // to its end.
        let work_guard = self.work_guards.take("owned_edges_realization");
        crate::tokio::spawn(work_guard.settled_after(async move {
            let realized = handle
                .send_actor_command(|reply_tx| {
                    super::MobCommand::IdentityChange(Box::new(
                        IdentityChangeCommand::RealizeOwnedEdges { reply_tx },
                    ))
                })
                .await;
            if let Err(error) = realized {
                tracing::warn!(
                    mob_id = %handle.mob_id(),
                    error = %error,
                    "the owned edges a start left unrealized were not realized"
                );
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seated() -> mob_dsl::MobMachineState {
        let mut state = mob_dsl::MobMachineAuthority::new().state().clone();
        for name in ["a", "b", "c"] {
            let runtime = mob_dsl::AgentRuntimeId(format!("{name}:0"));
            state
                .identity_to_runtime
                .insert(mob_dsl::AgentIdentity::from(name), runtime.clone());
            state.live_runtime_ids.insert(runtime);
        }
        for (left, right) in [("b", "c"), ("a", "b")] {
            let edge = mob_dsl::WiringEdge::new(left.into(), right.into());
            state.identity_edge_owners.insert(edge, right.into());
        }
        state
    }

    #[test]
    fn owned_edge_candidates_preserve_local_precedence_and_edge_order() {
        let state = seated();
        assert_eq!(
            owned_edge_candidates(&state, &["b".into(), "a".into(), "b".into()]),
            vec![("a".into(), "b".into()), ("b".into(), "c".into())]
        );
        assert_eq!(
            owned_edge_candidates(&state, &["b".into()]),
            vec![("b".into(), "a".into()), ("b".into(), "c".into())]
        );
        assert!(owned_edge_candidates(&state, &[]).is_empty());
    }

    #[test]
    fn owned_edge_watch_skips_wired_and_unavailable_members() {
        let mut state = seated();
        let check = |s: &mob_dsl::MobMachineState, expected| {
            assert_eq!(has_pending_owned_edge(s), expected);
            assert_eq!(
                !owned_edge_candidates(s, &edge_owners(s)).is_empty(),
                expected
            );
        };
        check(&state, true);
        state
            .wiring_edges
            .insert(mob_dsl::WiringEdge::new("a".into(), "b".into()));
        check(&state, true);
        state
            .member_restore_failures
            .insert("c".into(), "failed".into());
        check(&state, false);
        state.member_restore_failures.clear();
        state
            .pending_session_ingress_detach_runtime_ids
            .insert(mob_dsl::AgentRuntimeId("b:0".into()));
        check(&state, false);
        state.pending_session_ingress_detach_runtime_ids.clear();
        state
            .identity_edge_owners
            .insert(mob_dsl::WiringEdge::new("b".into(), "c".into()), "a".into());
        check(&state, true);
        state
            .identity_edge_owners
            .insert(mob_dsl::WiringEdge::new("a".into(), "b".into()), "a".into());
        check(&state, false);
    }
}
