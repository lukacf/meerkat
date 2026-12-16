#[cfg(feature = "runtime-adapter")]
use super::*;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::comms::TrustedPeerDescriptor;
#[cfg(feature = "runtime-adapter")]
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationLifecycleAction, OperationLifecycleSnapshot,
    OperationPeerHandle, OperationProgressUpdate, OperationSource, OperationSpec, OperationStatus,
    OpsLifecycleError, OpsLifecycleRegistry, OpsOwnerAdmission,
};
#[cfg(feature = "runtime-adapter")]
use meerkat_core::types::SessionId;
#[cfg(feature = "runtime-adapter")]
use std::collections::HashMap;
#[cfg(feature = "runtime-adapter")]
use std::sync::Mutex;

#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
struct MemberOpsBinding {
    /// Exact adapter-local binding incarnation. A same-session retry may
    /// reuse an identical binding but can never overwrite a different one.
    binding_id: uuid::Uuid,
    /// One exact in-process provisioning transaction may prepare this
    /// binding at a time. The claim is cleared only by exact commit/abort.
    provision_claim: Option<uuid::Uuid>,
    /// Session binding has not yet produced a published spawn receipt. An
    /// early claim failure may remove this exact incarnation.
    unpublished_attempt: bool,
    owner_bridge_session_id: SessionId,
    registry: Arc<dyn OpsLifecycleRegistry>,
    display_name: Option<String>,
    operation_source: OperationSource,
    /// Placed members pre-register one durable operation id before bridge
    /// dispatch, before the member endpoint (and therefore the ordinary
    /// operation source) exists.  Once ACK material arrives, the binding is
    /// pinned to that exact id instead of rediscovering by endpoint source.
    exact_operation_id: Option<OperationId>,
}

#[cfg(feature = "runtime-adapter")]
impl MemberOpsBinding {
    /// Whether this binding is still what `copied` was copied from: the
    /// same incarnation on the same registry, in the same state.
    ///
    /// No call holds the bindings' lock while it changes a registry: a
    /// change of a registry can wait as long as a store write, and every
    /// reader of the bindings would wait behind it. A call that changes a
    /// registry for a binding validates the binding and copies it, lets the
    /// bindings go, changes the registry, and asks this under the lock
    /// again before it changes the bindings.
    fn is_as_copied(&self, copied: &Self) -> bool {
        self.binding_id == copied.binding_id
            && Arc::ptr_eq(&self.registry, &copied.registry)
            && self.provision_claim == copied.provision_claim
            && self.unpublished_attempt == copied.unpublished_attempt
            && self.owner_bridge_session_id == copied.owner_bridge_session_id
            && self.display_name == copied.display_name
            && self.operation_source == copied.operation_source
            && self.exact_operation_id == copied.exact_operation_id
    }

    /// Whether this is the adapter-generic binding of the session
    /// `child_session_id`: no placed display name, no pinned exact
    /// operation, and the session's own child source.
    fn is_generic_session_child(&self, child_session_id: &SessionId) -> bool {
        self.display_name.is_none()
            && self.exact_operation_id.is_none()
            && self.operation_source == OperationSource::session_child(child_session_id.clone())
    }
}

#[cfg(feature = "runtime-adapter")]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MemberOpsKey {
    Session(SessionId),
    BackendPeer { peer_id: String, address: String },
}

#[cfg(feature = "runtime-adapter")]
impl MemberOpsKey {
    fn from_member_ref(member_ref: &MemberRef) -> Option<Self> {
        match member_ref {
            MemberRef::Session { session_id } => Some(Self::Session(session_id.clone())),
            // Peer-shaped refs key by PEER identity regardless of a projected
            // session binding: registry bindings are installed with the
            // provision-time ref (`session_id: None` for external AND
            // host-materialized members), while delivery-time refs carry the
            // machine session binding projected in — for a placed member
            // that is the REMOTE session id, which must not alias a local
            // session key.
            MemberRef::BackendPeer {
                peer_id, address, ..
            } => Some(Self::BackendPeer {
                peer_id: peer_id.clone(),
                address: address.clone(),
            }),
        }
    }

    fn fallback_display_name(&self) -> String {
        match self {
            Self::Session(session_id) => format!("mob_member/{session_id}"),
            Self::BackendPeer { peer_id, address } => {
                format!("mob_member/backend_peer/{peer_id}@{address}")
            }
        }
    }

    fn child_session_id(&self) -> Option<SessionId> {
        match self {
            Self::Session(session_id) => Some(session_id.clone()),
            Self::BackendPeer { .. } => None,
        }
    }
}

/// A binding is either active, or set aside while its exact owner registration
/// is replaced. Both maps share the lock used by exact provision receipts.
#[cfg(feature = "runtime-adapter")]
#[derive(Default)]
struct MemberBindings {
    active: HashMap<MemberOpsKey, MemberOpsBinding>,
    awaiting_owner: HashMap<SessionId, AwaitingOwnerRegistration>,
    /// The sessions an explicit-resume repoint is moving a binding to: each
    /// from the hold that found it without a binding until the repoint has
    /// bound it or given up ([`RepointSuccessorHold`]). Such a session has
    /// no binding yet, and every reader of the bindings sees none. A call
    /// that would bind it is refused ([`Self::refuse_a_repoints_successor`]),
    /// so that the operation the repoint registers for it meanwhile is
    /// never left behind a binding another caller made elsewhere.
    ///
    /// The value is the registration of its owner that a held session was
    /// kept from, where it waited for one: the publication of an owner's
    /// registration binds no held session ([`Self::restore_reporters`]),
    /// and nothing publishes that registration again, so a repoint that
    /// gives up makes up for it
    /// ([`Self::give_up_a_repoints_successor`]).
    repoint_successors: HashMap<SessionId, Option<Arc<dyn OpsLifecycleRegistry>>>,
}

#[cfg(feature = "runtime-adapter")]
struct AwaitingOwnerRegistration {
    owner: SessionId,
    predecessor: std::sync::Weak<dyn OpsLifecycleRegistry>,
}

#[cfg(feature = "runtime-adapter")]
impl MemberBindings {
    fn install(&mut self, key: MemberOpsKey, binding: MemberOpsBinding) {
        if let MemberOpsKey::Session(child) = &key {
            self.awaiting_owner.remove(child);
        }
        self.active.insert(key, binding);
    }

    /// Refuse to bind `child` while an explicit-resume repoint holds its key.
    /// Every call that binds a session asks this first; the restore of an
    /// owner's reporters leaves such a session waiting instead.
    fn refuse_a_repoints_successor(&self, child: &SessionId) -> Result<(), MobError> {
        if self.repoint_successors.contains_key(child) {
            return Err(MobError::Internal(format!(
                "session '{child}' is the successor of an explicit-resume repoint in flight, which binds it when it completes"
            )));
        }
        Ok(())
    }

    /// The binding of a reporter whose owner's registration is published.
    /// Its old operation ended at unregister. The next dispatch finds or
    /// registers the child's operation in the published registry.
    fn published_reporter(
        child: &SessionId,
        owner: &SessionId,
        registry: &Arc<dyn OpsLifecycleRegistry>,
    ) -> MemberOpsBinding {
        let mut binding = MobOpsAdapter::new_generic_session_binding(
            child.clone(),
            owner.clone(),
            Arc::clone(registry),
        );
        binding.unpublished_attempt = false;
        binding
    }

    fn restore_reporters(&mut self, owner: &SessionId, registry: &Arc<dyn OpsLifecycleRegistry>) {
        let successor = Arc::downgrade(registry);
        let Self {
            active,
            awaiting_owner,
            repoint_successors,
        } = self;
        awaiting_owner.retain(|child, waiting| {
            if &waiting.owner != owner || waiting.predecessor.ptr_eq(&successor) {
                return true;
            }
            if let Some(kept_from) = repoint_successors.get_mut(child) {
                // A repoint holds this session's key: it goes on waiting.
                // The repoint binds it, or makes up for this publication
                // when it gives up.
                *kept_from = Some(Arc::clone(registry));
                return true;
            }
            active.insert(
                MemberOpsKey::Session(child.clone()),
                Self::published_reporter(child, owner, registry),
            );
            false
        });
    }

    /// A repoint lets `child`'s key go without having bound it. A session
    /// that waited for its owner's registration, and was kept from that
    /// registration's publication while the key was held, is bound now as
    /// the publication would have bound it: nothing publishes the
    /// registration again, and the session would go on waiting for one
    /// that is there.
    fn give_up_a_repoints_successor(&mut self, child: &SessionId) {
        let Some(Some(registry)) = self.repoint_successors.remove(child) else {
            return;
        };
        let Some(waiting) = self.awaiting_owner.remove(child) else {
            return;
        };
        self.active.insert(
            MemberOpsKey::Session(child.clone()),
            Self::published_reporter(child, &waiting.owner, &registry),
        );
    }
}

#[cfg(feature = "runtime-adapter")]
pub(crate) struct MobOpsAdapter {
    member_bindings: Arc<Mutex<MemberBindings>>,
}

#[cfg(feature = "runtime-adapter")]
impl MobOpsAdapter {
    /// For the idle scan: the session whose registry owns each bound
    /// member's operation, with that operation's source, for every binding
    /// this adapter holds (one whose spawn receipt is not published yet
    /// included: a binding restored for a resume is one, and its member is
    /// seated).
    ///
    /// Taken by a TRY of the bindings' lock, never by a wait: a holder of
    /// that lock can read an operations registry under it, and the scan
    /// does not wait for another caller's read. (No holder changes a
    /// registry under it: see [`MemberOpsBinding::is_as_copied`].) `None`
    /// when the lock is held: the caller cannot match its members now. A
    /// poisoned lock is read through (the bindings are plain data), as the
    /// registry's own diagnostic read does.
    pub(crate) fn try_member_operation_owners(&self) -> Option<Vec<(SessionId, OperationSource)>> {
        let bindings = match self.member_bindings.try_lock() {
            Ok(bindings) => bindings,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        Some(
            bindings
                .active
                .values()
                .map(|binding| {
                    (
                        binding.owner_bridge_session_id.clone(),
                        binding.operation_source.clone(),
                    )
                })
                .collect(),
        )
    }

    /// Test-only: hold the bindings' lock while `held` runs, as a holder
    /// that calls the operations registry under it does.
    #[cfg(test)]
    pub(crate) fn hold_bindings_for_test(&self, held: impl FnOnce()) {
        let _bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held();
    }
}

/// Outcome of re-establishing a committed session member's generated
/// operation binding after an explicit same-handle resume commit.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExplicitResumeSessionBindingRestore {
    /// No binding survived; the generated self-owned binding was installed.
    EstablishedGenerated,
    /// The identical generated self-owned binding is already installed.
    GeneratedAlreadyCurrent,
    /// The member was spawned under a coordinator's owner context; its
    /// published coordinator-owned binding is kept unchanged.
    RetainedOwnerContext { owner_bridge_session_id: SessionId },
}

/// What [`MobOpsAdapter::restore_peer_binding_for_explicit_resume`] did to a
/// peer-only member's operation binding after an explicit same-handle
/// resume commit.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExplicitResumePeerBindingRestore {
    /// The member had no binding, or the identical generated one: the
    /// generated binding is installed and the member's operation under it
    /// is marked provisioned (registered first where the registry held
    /// none).
    Generated,
    /// The member's live binding is another one (the one its spawn
    /// reserved): it is kept unchanged, under the owner named, and its
    /// operation is not touched.
    Retained { owner_bridge_session_id: SessionId },
}

/// Exact adapter-local witness for one session operation-registry binding.
/// Used only when explicit resume has already proved that the corresponding
/// runtime attachment cannot be reused and must not clear a later binding.
///
/// The witness also carries the binding's owner session and registry, so a
/// rebuild or revival that replaces the member's runtime incarnation can
/// rebind under the exact owner context it observed.
#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
pub(crate) struct SessionOpsBindingWitness {
    binding_id: uuid::Uuid,
    registry: Arc<dyn OpsLifecycleRegistry>,
    owner_bridge_session_id: SessionId,
    /// The witnessed binding has the adapter-generic session-child shape (no
    /// placed display name and no pinned exact operation).
    generic_session_child: bool,
}

#[cfg(feature = "runtime-adapter")]
impl SessionOpsBindingWitness {
    /// The coordinator session that owns `child_session_id`'s mob-child
    /// operation when the witnessed binding was installed from a spawn-time
    /// owner context. Every generated binding path binds a session member
    /// under its own session, so a generic session binding owned by another
    /// session is parent-owned, and its registry is the coordinator's rather
    /// than the member's own runtime registry.
    fn parent_owner(&self, child_session_id: &SessionId) -> Option<&SessionId> {
        (self.generic_session_child && &self.owner_bridge_session_id != child_session_id)
            .then_some(&self.owner_bridge_session_id)
    }

    /// Whether the witnessed binding was installed from a spawn-time owner
    /// context: a coordinator session other than `child_session_id` owns its
    /// mob-child operation (see [`Self::parent_owner`]).
    pub(crate) fn is_parent_owned(&self, child_session_id: &SessionId) -> bool {
        self.parent_owner(child_session_id).is_some()
    }
}

#[cfg(feature = "runtime-adapter")]
impl std::fmt::Debug for SessionOpsBindingWitness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionOpsBindingWitness")
            .field("binding_id", &self.binding_id)
            .field("owner_bridge_session_id", &self.owner_bridge_session_id)
            .field("generic_session_child", &self.generic_session_child)
            .finish_non_exhaustive()
    }
}

/// What explicit-resume attachment retirement or resumed-provision rollback
/// did with the member's session binding.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ExplicitResumeSessionBindingRelease {
    /// No binding existed.
    Absent,
    /// The binding pointed at the member's own runtime registry, which goes
    /// away with the retired attachment, so it was removed.
    Cleared,
    /// The binding is parent-owned: its registry is the coordinator's and
    /// outlives the member's attachment. It is kept so the rebuild or revival
    /// rebinds under the same owner context instead of re-owning the member.
    RetainedParentOwner { owner_bridge_session_id: SessionId },
}

/// What a failed resumed SPAWN's rollback did with the member's session
/// binding. The spawn rollback removes the member from the roster, so no
/// binding outlives it.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SpawnRollbackSessionBindingRelease {
    /// No binding existed (a provisioning abort had already removed it).
    Absent,
    /// A self-owned binding was removed.
    Cleared,
    /// A parent-owned binding was removed after the coordinator's mob-child
    /// operation this attempt used was settled through the coordinator's
    /// registry.
    ClearedParentOwner {
        owner_bridge_session_id: SessionId,
        settlement: ParentOperationSettlement,
    },
}

/// How a coordinator's mob-child operation was settled once its member
/// session stopped being that coordinator's child.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ParentOperationSettlement {
    /// The attempt carried no operation, so there was nothing to settle.
    NoOperation,
    /// The operation was driven terminal through the registry's typed
    /// transitions.
    Terminalized(OperationId),
    /// The operation was already terminal (or already evicted as terminal).
    AlreadyTerminal(OperationId),
    /// The coordinator's registry is no longer its owner's live lifecycle
    /// authority; its successor (or owner teardown) owns terminalization.
    OwnerRegistryClosed(OpsOwnerAdmission),
}

/// What an explicit-resume repoint did with the operation binding of the
/// superseded session after the member moved to a successor session.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SessionRepointOpsBinding {
    /// No binding was retained for the superseded session.
    NoRetainedBinding,
    /// The retained binding is not a parent-owned session binding and was
    /// left untouched.
    NotParentOwned,
    /// The coordinator's owner context is live: its operation for the
    /// superseded session was retired, the superseded binding dropped, and
    /// the successor bound under the same owner and registry with a new
    /// Running mob-child operation that the successor's rebuild continues.
    TransferredParentOwner {
        owner_bridge_session_id: SessionId,
        retired_operation_id: OperationId,
        successor_operation_id: OperationId,
    },
    /// The owner context is live but the successor already has its own
    /// binding, which is never overwritten: the coordinator's operation for
    /// the superseded session was retired and the superseded binding dropped.
    SuccessorAlreadyBound {
        owner_bridge_session_id: SessionId,
        retired_operation_id: OperationId,
    },
    /// The owner context has ended: the superseded binding was dropped (an
    /// operation left mid-retirement was terminalized first), and the
    /// successor is left to its generated self-owned bind.
    ParentOwnerEnded {
        owner_bridge_session_id: SessionId,
        terminalized_operation_id: Option<OperationId>,
    },
}

/// How a member revival (a missing-live or warm revival, an explicit-resume
/// rebuild, or a wake's cold restore of a session whose binding a coordinator
/// still holds) bound the revived member session's operation registry.
#[cfg(feature = "runtime-adapter")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RevivedSessionOpsBinding {
    /// The member was self-owned or unbound: the new registration's generated
    /// self-owned binding was installed.
    Generated,
    /// The member is parent-owned and the coordinator's registry still holds
    /// its one live mob-child operation: the exact binding is kept, so the
    /// revival replays that operation under the same owner and registry.
    RetainedParentOwner {
        owner_bridge_session_id: SessionId,
        operation_id: OperationId,
    },
    /// The member was parent-owned but that owner context has ended: the
    /// coordinator's registry holds no live operation for it (the operation
    /// is terminal, or the owner's registration was retired). An operation
    /// left mid-retirement was terminalized through the registry first. The
    /// generated self-owned binding was installed.
    ParentOwnerEnded {
        owner_bridge_session_id: SessionId,
        terminalized_operation_id: Option<OperationId>,
    },
}

/// Classification of a preserved parent owner context for one member
/// session.
#[cfg(feature = "runtime-adapter")]
enum ParentOwnerContextState {
    Live(OperationId),
    Ended {
        terminalized_operation_id: Option<OperationId>,
    },
}

/// What a repoint found in the bindings before it registered anything for
/// the successor.
#[cfg(feature = "runtime-adapter")]
enum RepointSuccessorKey {
    /// The superseded binding was as copied and the successor unbound: this
    /// repoint holds the successor's key ([`RepointSuccessorHold`]).
    Held,
    /// The successor has a binding. It keeps it, and nothing is registered
    /// for it.
    Bound,
    /// The superseded binding was replaced, changed or removed meanwhile.
    SupersededChanged,
}

/// A repoint's hold on its successor's key
/// ([`MemberBindings::repoint_successors`]): from the hold that found the
/// successor without a binding until the repoint has bound it or given up.
/// A repoint that binds its successor lets the key go in the hold that
/// binds it and says so ([`Self::bound`]). Dropping the hold on any other
/// way out of the repoint lets the key go
/// ([`MemberBindings::give_up_a_repoints_successor`]).
#[cfg(feature = "runtime-adapter")]
struct RepointSuccessorHold<'a> {
    member_bindings: &'a Mutex<MemberBindings>,
    successor: &'a SessionId,
    /// Whether the key is still this repoint's to let go. Once the repoint
    /// has bound its successor the key is gone, and one that is held for
    /// the same session afterwards is another repoint's.
    held: bool,
}

#[cfg(feature = "runtime-adapter")]
impl RepointSuccessorHold<'_> {
    /// The repoint bound its successor and let the key go, both under the
    /// bindings' lock.
    fn bound(&mut self) {
        self.held = false;
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for RepointSuccessorHold<'_> {
    fn drop(&mut self) {
        if !self.held {
            return;
        }
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .give_up_a_repoints_successor(self.successor);
    }
}

#[cfg(feature = "runtime-adapter")]
impl PartialEq for SessionOpsBindingWitness {
    fn eq(&self, other: &Self) -> bool {
        self.binding_id == other.binding_id && Arc::ptr_eq(&self.registry, &other.registry)
    }
}

#[cfg(feature = "runtime-adapter")]
impl Eq for SessionOpsBindingWitness {}

/// Exact authority for migrating one session binding away from a discarded
/// ReloadRequired runtime registry. The registry Arc is part of the witness:
/// a same-session replacement binding can never inherit this capability.
#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
pub(crate) struct ReloadRequiredSessionOpsBindingWitness {
    binding_id: uuid::Uuid,
    owner_bridge_session_id: SessionId,
    registry: Arc<dyn OpsLifecycleRegistry>,
    operation_id: OperationId,
    /// The exact source the witnessed binding registered its operations
    /// under (the child-session source, independent of the owner bridge
    /// session). Retention must present this same identity or the durable
    /// preservation check refuses the reload.
    operation_source: OperationSource,
    /// The witnessed binding has the adapter-generic session-child shape (no
    /// placed display name and no pinned exact operation).
    generic_session_child: bool,
}

#[cfg(feature = "runtime-adapter")]
impl ReloadRequiredSessionOpsBindingWitness {
    pub(crate) fn operation_id(&self) -> &OperationId {
        &self.operation_id
    }

    pub(crate) fn retention_request(&self) -> meerkat_core::OperationRetentionRequest {
        meerkat_core::OperationRetentionRequest::new(
            self.operation_id.clone(),
            OperationKind::MobMemberChild,
            self.operation_source.clone(),
        )
    }

    /// The session, other than `child_session_id`, in whose registry the
    /// witnessed operation stands. A session member seated under another
    /// session's owner context reports to that session: its mob-child
    /// operation is registered in the owner's registry, which is the
    /// witnessed one, and never in the member's own runtime registry (see
    /// [`SessionOpsBindingWitness::is_parent_owned`]). `None` for a member
    /// bound under its own session, whose witnessed registry is its
    /// runtime's.
    fn parent_owner(&self, child_session_id: &SessionId) -> Option<&SessionId> {
        (self.generic_session_child && &self.owner_bridge_session_id != child_session_id)
            .then_some(&self.owner_bridge_session_id)
    }

    /// Whether the witnessed operation stands in another session's registry
    /// (see [`Self::parent_owner`]).
    ///
    /// A reload, a discard or a retirement of the member's own runtime
    /// registration then has nothing of this binding to preserve in that
    /// runtime. The operation is not in the registry that is reloaded, so a
    /// preservation request for it can only be refused by a registry that
    /// never held it; and the binding has no registry to follow, because the
    /// owner's registry is not the one that was discarded.
    pub(crate) fn is_parent_owned(&self, child_session_id: &SessionId) -> bool {
        self.parent_owner(child_session_id).is_some()
    }
}

/// Typed observation of one adapter-local session binding ahead of a
/// durability-reload discard or cold-successor retirement.
///
/// Absence is typed instead of collapsed into "no witness". An intentionally
/// retired recovered binding stays observable as a terminal-operation receipt
/// until `clear_recovered_session_binding_retired_receipt_exact` removes it
/// together with its unregistered successor, so a current registration
/// observed as `NeverBound` means this process never owned the binding (cold
/// replay, peer-only, or pre-adapter members), never that a recovered
/// operation was silently dropped mid-retirement.
#[cfg(feature = "runtime-adapter")]
pub(crate) enum ReloadRequiredSessionBindingCapture {
    /// One exact binding incarnation with its pinned recovered operation.
    Witnessed(ReloadRequiredSessionOpsBindingWitness),
    /// No binding entry exists in this process.
    NeverBound,
    /// The binding exists but owns no operation record yet, so there is no
    /// operation identity to pin across a reload discard.
    OperationFree,
    /// The binding exists, and the operation it holds not ended was left at
    /// a reload: the reload of the member's registration replaced the
    /// registration whose registry the binding names, and the registry of
    /// the registration in its place does not hold the operation. The
    /// registry the binding names says so
    /// ([`OpsLifecycleRegistry::operation_left_at_owner_reload`]). Nothing
    /// continues the operation, so there is nothing to pin across a discard
    /// and nothing to rebind; the member's retirement clears the binding.
    OperationLeftAtReload,
}

/// Prepared exact registry handoff for one stable session binding
/// incarnation. Until committed, drop restores the registry observed before
/// the handoff if no later binding or claim has replaced it.
#[cfg(feature = "runtime-adapter")]
pub(crate) struct PreparedSessionRegistryRebind {
    member_bindings: Arc<Mutex<MemberBindings>>,
    member_key: MemberOpsKey,
    binding_id: uuid::Uuid,
    prior_registry: Arc<dyn OpsLifecycleRegistry>,
    installed_registry: Arc<dyn OpsLifecycleRegistry>,
    armed: bool,
}

/// Exact, cancellation-safe claim over one session member operation while it
/// is still Provisioning (or an exact Running replay). Drop aborts only the
/// operation/binding incarnation carrying this claim.
#[cfg(feature = "runtime-adapter")]
pub(crate) struct PreparedMemberProvisionOperation {
    member_bindings: Arc<Mutex<MemberBindings>>,
    member_key: MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    registry: Arc<dyn OpsLifecycleRegistry>,
    operation_id: Option<OperationId>,
    display_name: String,
    owns_provisioning: bool,
    remove_binding_on_abort: bool,
    armed: bool,
}

/// Exact rollback authority retained after Provisioning -> Running until the
/// attachment transaction has produced its receipt. If publication fails or
/// is cancelled, Drop terminalizes the operation this claim started.
#[cfg(feature = "runtime-adapter")]
pub(crate) struct CommittedMemberProvisionOperation {
    member_bindings: Arc<Mutex<MemberBindings>>,
    member_key: MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    registry: Arc<dyn OpsLifecycleRegistry>,
    operation_id: OperationId,
    owns_provisioning: bool,
    armed: bool,
}

#[cfg(feature = "runtime-adapter")]
fn exact_claim_still_bound(
    member_bindings: &Arc<Mutex<MemberBindings>>,
    member_key: &MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
) -> bool {
    member_bindings
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .active
        .get(member_key)
        .is_some_and(|binding| {
            binding.binding_id == binding_id && binding.provision_claim == Some(claim_id)
        })
}

#[cfg(feature = "runtime-adapter")]
fn clear_exact_provision_claim(
    member_bindings: &Arc<Mutex<MemberBindings>>,
    member_key: &MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    remove_binding: bool,
) -> bool {
    let mut bindings = member_bindings
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let exact = bindings.active.get(member_key).is_some_and(|binding| {
        binding.binding_id == binding_id && binding.provision_claim == Some(claim_id)
    });
    if !exact {
        return false;
    }
    if remove_binding {
        bindings.active.remove(member_key);
    } else if let Some(binding) = bindings.active.get_mut(member_key) {
        binding.provision_claim = None;
    }
    true
}

#[cfg(feature = "runtime-adapter")]
fn publish_exact_provision_claim(
    member_bindings: &Arc<Mutex<MemberBindings>>,
    member_key: &MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
) -> bool {
    let mut bindings = member_bindings
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(binding) = bindings.active.get_mut(member_key)
        && binding.binding_id == binding_id
        && binding.provision_claim == Some(claim_id)
    {
        binding.provision_claim = None;
        binding.unpublished_attempt = false;
        true
    } else {
        false
    }
}

/// One replacement of a stale session binding, as test rows read it: the
/// address of the retired registry the replaced binding named, then the
/// address of the registry bound instead.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) type SessionBindingReplacementForTest = (usize, usize);

/// Test record: each stale binding
/// [`MobOpsAdapter::bind_session_registry_installing`] replaced in this
/// process, by session.
#[cfg(all(test, feature = "runtime-adapter"))]
static UNREGISTERED_SESSION_BINDING_REPLACEMENTS_FOR_TEST: Mutex<
    Vec<(SessionId, SessionBindingReplacementForTest)>,
> = Mutex::new(Vec::new());

#[cfg(all(test, feature = "runtime-adapter"))]
fn record_unregistered_session_binding_replacement_for_test(
    child_session_id: &SessionId,
    replaced: &Arc<dyn OpsLifecycleRegistry>,
    bound: &Arc<dyn OpsLifecycleRegistry>,
) {
    UNREGISTERED_SESSION_BINDING_REPLACEMENTS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((
            child_session_id.clone(),
            (
                ops_registry_address_for_test(replaced),
                ops_registry_address_for_test(bound),
            ),
        ));
}

/// Test read: the latest replacement of `child_session_id`'s stale binding
/// in this process, if one happened.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) fn unregistered_session_binding_replacement_for_test(
    child_session_id: &SessionId,
) -> Option<SessionBindingReplacementForTest> {
    UNREGISTERED_SESSION_BINDING_REPLACEMENTS_FOR_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .rev()
        .find(|(session, _)| session == child_session_id)
        .map(|(_, replacement)| *replacement)
}

/// Test identity of an operation registry: the address of its allocation,
/// comparable across `Arc<dyn OpsLifecycleRegistry>` and the runtime's
/// concrete registry handle.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) fn ops_registry_address_for_test<T: ?Sized>(registry: &Arc<T>) -> usize {
    Arc::as_ptr(registry).cast::<()>().addr()
}

#[cfg(feature = "runtime-adapter")]
impl MobOpsAdapter {
    pub(crate) fn new() -> Self {
        Self {
            member_bindings: Arc::new(Mutex::new(MemberBindings::default())),
        }
    }

    #[cfg(test)]
    pub(crate) fn has_session_binding_for_test(&self, child_session_id: &SessionId) -> bool {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .contains_key(&MemberOpsKey::Session(child_session_id.clone()))
    }

    #[cfg(test)]
    pub(crate) fn binding_registry_for_test(
        &self,
        child_session_id: &SessionId,
    ) -> Option<Arc<dyn OpsLifecycleRegistry>> {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(&MemberOpsKey::Session(child_session_id.clone()))
            .map(|binding| Arc::clone(&binding.registry))
    }

    #[cfg(test)]
    pub(crate) fn reload_operation_id_for_test(
        &self,
        child_session_id: &SessionId,
    ) -> Option<OperationId> {
        match self.capture_reload_required_session_binding_witness(child_session_id) {
            Ok(ReloadRequiredSessionBindingCapture::Witnessed(witness)) => {
                Some(witness.operation_id)
            }
            _ => None,
        }
    }

    /// The sessions whose mob-child operation is owned by
    /// `owner_session_id`, a session other than their own: session members
    /// seated under that session's owner context whose binding has not been
    /// replaced by one under their own session since. Includes reporters
    /// waiting for that owner's registration to be rebuilt. Sorted.
    pub(crate) fn sessions_reporting_to(&self, owner_session_id: &SessionId) -> Vec<SessionId> {
        let bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut sessions: Vec<SessionId> = bindings
            .active
            .iter()
            .filter_map(|(key, binding)| {
                let MemberOpsKey::Session(child_session_id) = key else {
                    return None;
                };
                (child_session_id != owner_session_id
                    && &binding.owner_bridge_session_id == owner_session_id
                    && binding.display_name.is_none()
                    && binding.exact_operation_id.is_none()
                    && binding.operation_source
                        == OperationSource::session_child(child_session_id.clone()))
                .then(|| child_session_id.clone())
            })
            .collect();
        sessions.extend(
            bindings
                .awaiting_owner
                .iter()
                .filter(|(_, waiting)| &waiting.owner == owner_session_id)
                .map(|(child, _)| child.clone()),
        );
        sessions.sort();
        sessions
    }

    /// Whether this child's active binding reports to a different session
    /// whose registry is retired. A child set aside for an owner rebuild
    /// has no active binding: it is pending, not held for an owner end.
    /// Check the bound registry itself so an owner outside this mob counts.
    pub(crate) fn session_reports_to_a_retired_owner(&self, child_session_id: &SessionId) -> bool {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(&MemberOpsKey::Session(child_session_id.clone()))
            .is_some_and(|binding| {
                &binding.owner_bridge_session_id != child_session_id
                    && binding.display_name.is_none()
                    && binding.exact_operation_id.is_none()
                    && binding.operation_source
                        == OperationSource::session_child(child_session_id.clone())
                    && matches!(
                        binding.registry.owner_admission(),
                        Ok(OpsOwnerAdmission::Retired)
                    )
            })
    }

    /// Stop routing published reporters to the exact registration being
    /// replaced. Never move a binding on another registry of the same session,
    /// a provision still in flight, a placed operation, or the owner's own row.
    pub(crate) fn set_aside_reporters_for_rebuild(
        &self,
        owner: &SessionId,
        predecessor: &Arc<dyn OpsLifecycleRegistry>,
    ) {
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let MemberBindings {
            active,
            awaiting_owner,
            repoint_successors,
        } = &mut *bindings;
        // A held session has no active binding to set aside. One that was
        // kept from the publication of this registration is not owed it
        // any more: it waits for the registration that replaces this one.
        for kept_from in repoint_successors.values_mut() {
            if kept_from
                .as_ref()
                .is_some_and(|published| Arc::ptr_eq(published, predecessor))
            {
                *kept_from = None;
            }
        }
        active.retain(|key, binding| {
            let MemberOpsKey::Session(child) = key else {
                return true;
            };
            if child == owner
                || &binding.owner_bridge_session_id != owner
                || binding.unpublished_attempt
                || !Arc::ptr_eq(&binding.registry, predecessor)
                || !Self::is_unclaimed_generic_session_binding(binding, child)
            {
                return true;
            }
            awaiting_owner.insert(
                child.clone(),
                AwaitingOwnerRegistration {
                    owner: owner.clone(),
                    predecessor: Arc::downgrade(predecessor),
                },
            );
            false
        });
    }

    /// The attachment and its operation have committed. Reporters wait for
    /// this member's local registry, whether the member's own work reports
    /// there or to a different session. A provisional bind is not publication.
    pub(crate) fn owner_registration_published(
        &self,
        owner: &SessionId,
        registry: &Arc<dyn OpsLifecycleRegistry>,
    ) {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .restore_reporters(owner, registry);
    }

    /// Bind `child_session_id`'s operation owner to `registry`. An identical
    /// unclaimed generic binding is an exact retry. A binding whose
    /// registration the runtime unregistered is stale and is replaced (see
    /// [`Self::is_unregistered_session_binding`]), and so is the member's
    /// own binding whose operation was left at a reload
    /// ([`Self::is_session_binding_left_at_reload`]): nothing continues
    /// what it named, and nothing rebinds or retires it. Any other binding
    /// is refused as a different incarnation.
    pub(crate) fn bind_session_registry(
        &self,
        child_session_id: SessionId,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        self.bind_session_registry_installing(child_session_id, owner_bridge_session_id, registry)
            .map(|_| ())
    }

    /// [`Self::bind_session_registry`], answering the binding it installed:
    /// `Some` with its witness when this call inserted a binding (into an
    /// empty slot, or in place of a stale one), `None` for an exact retry of
    /// the binding the session already held. Decided in the same critical
    /// section as the insert, so the witness names exactly the binding this
    /// call installed.
    pub(crate) fn bind_session_registry_installing(
        &self,
        child_session_id: SessionId,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<Option<SessionOpsBindingWitness>, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bindings.refuse_a_repoints_successor(&child_session_id)?;
        if let Some(existing) = bindings.active.get(&member_key) {
            let exact_retry = existing.owner_bridge_session_id == owner_bridge_session_id
                && Arc::ptr_eq(&existing.registry, &registry)
                && Self::is_unclaimed_generic_session_binding(existing, &child_session_id);
            if exact_retry {
                return Ok(None);
            }
            if Self::is_unregistered_session_binding(existing, &child_session_id) {
                tracing::info!(
                    session_id = %child_session_id,
                    "replacing the operation binding of a session whose runtime registration was unregistered"
                );
                #[cfg(test)]
                record_unregistered_session_binding_replacement_for_test(
                    &child_session_id,
                    &existing.registry,
                    &registry,
                );
            } else if Self::is_session_binding_left_at_reload(&member_key, existing)? {
                tracing::info!(
                    session_id = %child_session_id,
                    "replacing the operation binding of a session whose operation was left at a reload"
                );
            } else {
                return Err(Self::different_session_binding_incarnation(
                    &child_session_id,
                ));
            }
        }
        let binding = Self::new_generic_session_binding(
            child_session_id,
            owner_bridge_session_id.clone(),
            Arc::clone(&registry),
        );
        let installed = SessionOpsBindingWitness {
            binding_id: binding.binding_id,
            registry,
            owner_bridge_session_id,
            generic_session_child: true,
        };
        bindings.install(member_key, binding);
        Ok(Some(installed))
    }

    /// Re-establish the generated operation binding MobMachine authorized
    /// for a committed session member after an explicit same-handle resume
    /// commit.
    ///
    /// Invariant: every generated binding path (the provisioner's generated
    /// owner arm, the builder's seeded bind, actor startup restore, and this
    /// post-commit restore) binds a session member under its own session,
    /// `owner_bridge_session_id == child_session_id`. A session binding whose
    /// owner is a different session was therefore installed from a
    /// spawn-time `CanonicalOpsOwnerContext`: a coordinator spawned this
    /// member and owns its mob-child operation in the coordinator's
    /// registry. MobMachine never models that owner
    /// (`SessionProvisionOperationOwnerAuthorized` is a `NoOwnerRealization`
    /// seam), and a same-handle stop+resume leaves both the binding and the
    /// coordinator's operation untouched, so a published owner-context
    /// binding is retained as-is instead of being re-owned by the member.
    ///
    /// Everything else stays strict and fails closed with the same rejection
    /// as [`Self::bind_session_registry`]: a self-owned binding on another
    /// registry incarnation, an owner-context binding that is unpublished or
    /// still claimed (its provisioning transaction is in flight), and any
    /// placed or exact-operation binding. An absent binding is established
    /// exactly as `bind_session_registry` would, and an identical generated
    /// binding is an exact retry.
    pub(crate) fn restore_session_binding_for_explicit_resume(
        &self,
        child_session_id: SessionId,
        generated_owner_session_id: SessionId,
        generated_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<ExplicitResumeSessionBindingRestore, MobError> {
        if generated_owner_session_id != child_session_id {
            return Err(MobError::Internal(format!(
                "explicit-resume operation binding restore for session '{child_session_id}' was authorized for owner '{generated_owner_session_id}'; the generated owner is not the member session"
            )));
        }
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bindings.refuse_a_repoints_successor(&child_session_id)?;
        let restored = match bindings.active.get(&member_key) {
            None => {
                if let Some(waiting) = bindings.awaiting_owner.get(&child_session_id) {
                    ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
                        owner_bridge_session_id: waiting.owner.clone(),
                    }
                } else {
                    bindings.install(
                        member_key,
                        Self::new_generic_session_binding(
                            child_session_id.clone(),
                            generated_owner_session_id,
                            Arc::clone(&generated_registry),
                        ),
                    );
                    ExplicitResumeSessionBindingRestore::EstablishedGenerated
                }
            }
            Some(existing)
                if Self::is_unclaimed_generic_session_binding(existing, &child_session_id) =>
            {
                if existing.owner_bridge_session_id == generated_owner_session_id
                    && Arc::ptr_eq(&existing.registry, &generated_registry)
                {
                    ExplicitResumeSessionBindingRestore::GeneratedAlreadyCurrent
                } else if existing.owner_bridge_session_id != generated_owner_session_id
                    && !existing.unpublished_attempt
                {
                    ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
                        owner_bridge_session_id: existing.owner_bridge_session_id.clone(),
                    }
                } else {
                    return Err(Self::different_session_binding_incarnation(
                        &child_session_id,
                    ));
                }
            }
            Some(_) => {
                return Err(Self::different_session_binding_incarnation(
                    &child_session_id,
                ));
            }
        };
        // Unlike a provision's initial bind this restore runs after the
        // explicit resume commit. Its registry can already serve reporters.
        bindings.restore_reporters(&child_session_id, &generated_registry);
        Ok(restored)
    }

    /// Whether `existing` is stale because the runtime unregistered the
    /// registration it names: an unclaimed generic session binding whose
    /// registry's owner admission is `Retired`. That admission is the
    /// registry's shell fence, not a generated machine field: it has one
    /// writer, the runtime's unregister (`retire_owner_for_unregister`),
    /// which closes it after the generated authority ended every operation
    /// still live in the registry and before the unregister removes the
    /// registration, and nothing reopens it. The revival arm already decides
    /// a parent owner context on the same fence
    /// (`classify_parent_owner_context`). Such a registry never
    /// serves again and no flow rebinds or retires a binding to it: the
    /// explicit-resume and reload flows act only on a current registration.
    /// The registration a replacing bind names exists only once that
    /// unregister has finished: the runtime's binding preparation joins an
    /// unregister in flight before it registers the session again.
    ///
    /// A `Sealed` registry is not stale here. A durability-reload discard
    /// seals the registry of a registration that stays, and the reload
    /// moves this exact binding to its cold successor by exact compare. A
    /// binding whose operation the reload left behind is stale for a reason
    /// of its own, which the ordinary bind asks beside this
    /// ([`Self::is_session_binding_left_at_reload`]). The
    /// runtime also seals the registry of a registration it removes without
    /// an unregister (a predecessor settlement's own, an archive's
    /// recovered one); this check does not ask which of them sealed it. An
    /// `Open` registry, a claimed or placed binding, and an admission the
    /// registry cannot answer are not stale either.
    fn is_unregistered_session_binding(
        existing: &MemberOpsBinding,
        child_session_id: &SessionId,
    ) -> bool {
        Self::is_unclaimed_generic_session_binding(existing, child_session_id)
            && matches!(
                existing.registry.owner_admission(),
                Ok(OpsOwnerAdmission::Retired)
            )
    }

    /// Adapter-generic session binding shape shared by generated and
    /// owner-context binds: no placed display name, the member's own
    /// child-session operation source, no pinned exact operation, and no
    /// in-flight provision claim.
    fn is_unclaimed_generic_session_binding(
        existing: &MemberOpsBinding,
        child_session_id: &SessionId,
    ) -> bool {
        existing.display_name.is_none()
            && existing.operation_source == OperationSource::session_child(child_session_id.clone())
            && existing.exact_operation_id.is_none()
            && existing.provision_claim.is_none()
    }

    fn new_generic_session_binding(
        child_session_id: SessionId,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> MemberOpsBinding {
        MemberOpsBinding {
            binding_id: uuid::Uuid::new_v4(),
            provision_claim: None,
            unpublished_attempt: true,
            owner_bridge_session_id,
            registry,
            display_name: None,
            operation_source: OperationSource::session_child(child_session_id),
            exact_operation_id: None,
        }
    }

    fn different_session_binding_incarnation(child_session_id: &SessionId) -> MobError {
        MobError::Internal(format!(
            "session '{child_session_id}' already has a different operation-registry binding incarnation"
        ))
    }

    pub(crate) fn capture_session_binding_witness(
        &self,
        child_session_id: &SessionId,
    ) -> Option<SessionOpsBindingWitness> {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(&MemberOpsKey::Session(child_session_id.clone()))
            .map(|binding| SessionOpsBindingWitness {
                binding_id: binding.binding_id,
                registry: Arc::clone(&binding.registry),
                owner_bridge_session_id: binding.owner_bridge_session_id.clone(),
                generic_session_child: binding.is_generic_session_child(child_session_id),
            })
    }

    /// Whether `binding` is the member's own unclaimed generic session
    /// binding: the adapter-generic shape under the session's own owner
    /// context, with no provision claim in flight. Its registry is the
    /// registry of the session's own runtime registration, the one a reload
    /// of the session replaces. A binding under another session's owner
    /// context names that session's registry.
    fn is_own_unclaimed_generic_session_binding(
        member_key: &MemberOpsKey,
        binding: &MemberOpsBinding,
    ) -> bool {
        member_key
            .child_session_id()
            .is_some_and(|child_session_id| {
                Self::is_unclaimed_generic_session_binding(binding, &child_session_id)
                    && binding.owner_bridge_session_id == child_session_id
            })
    }

    /// Whether `operation_id`, an operation `binding` holds, was left at a
    /// reload of the member's own registration.
    ///
    /// The registry the binding names answers
    /// ([`OpsLifecycleRegistry::operation_left_at_owner_reload`]). The
    /// runtime records there each operation that had not ended when a
    /// reload replaced the registration and that the registration in its
    /// place does not hold, before that registration can be read. The mob
    /// writes nothing of this and keeps no copy: there is one record, the
    /// registry's.
    ///
    /// Asked only for the member's own unclaimed generic session binding
    /// ([`Self::is_own_unclaimed_generic_session_binding`]). A binding
    /// under another session's owner context names that session's registry,
    /// whose reload is not the member's; a placed or pinned binding and one
    /// with a provision claim in flight keep their own paths. For each of
    /// those the answer is `false`, and the caller goes on as it did.
    fn operation_left_at_reload(
        member_key: &MemberOpsKey,
        binding: &MemberOpsBinding,
        operation_id: &OperationId,
    ) -> Result<bool, MobError> {
        if !Self::is_own_unclaimed_generic_session_binding(member_key, binding) {
            return Ok(false);
        }
        binding
            .registry
            .operation_left_at_owner_reload(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))
    }

    /// Whether `existing` is the member's own unclaimed generic session
    /// binding whose one operation that has not ended was left at a reload
    /// ([`Self::operation_left_at_reload`]). Nothing continues what such a
    /// binding names: its registry is the replaced registration's, and
    /// nothing rebinds or retires the operation. It is stale as an
    /// unregistered binding is.
    ///
    /// The ordinary bind asks this under the bindings' lock, as it asks an
    /// unregistered binding's owner admission. Both are reads of a registry,
    /// and a registry lets its state go while a store writes.
    fn is_session_binding_left_at_reload(
        member_key: &MemberOpsKey,
        existing: &MemberOpsBinding,
    ) -> Result<bool, MobError> {
        if !Self::is_own_unclaimed_generic_session_binding(member_key, existing) {
            return Ok(false);
        }
        let snapshots = Self::matching_operations_for_binding(member_key, existing)?;
        match Self::active_operation_ids(&snapshots).as_slice() {
            [operation_id] => Self::operation_left_at_reload(member_key, existing, operation_id),
            _ => Ok(false),
        }
    }

    /// The binding of `child_session_id` and the operation its registry
    /// holds for it, for a recovery that will rebind or retire exactly what
    /// it saw here.
    ///
    /// The binding is copied out and the bindings are let go before its
    /// registry is read: the mob actor reads the bindings
    /// ([`Self::sessions_reporting_to`]), and a read of a registry is not a
    /// thing the actor waits for. A binding replaced after the copy is found
    /// by the users of the witness, which compare the binding's incarnation
    /// under the bindings' lock before they act and fail closed.
    ///
    /// The member's own binding whose operation was left at a reload
    /// ([`Self::operation_left_at_reload`]) answers its typed case and no
    /// witness: there is nothing of it to rebind or to retire.
    pub(crate) fn capture_reload_required_session_binding_witness(
        &self,
        child_session_id: &SessionId,
    ) -> Result<ReloadRequiredSessionBindingCapture, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let Some(binding) = self.binding_for_key(&member_key) else {
            return Ok(ReloadRequiredSessionBindingCapture::NeverBound);
        };
        let snapshots = Self::matching_operations_for_binding(&member_key, &binding)?;
        let active_ids = Self::active_operation_ids(&snapshots);
        let operation_id = match active_ids.as_slice() {
            [operation_id] => operation_id.clone(),
            [] => match Self::newest_operation_snapshot(&snapshots) {
                Some(newest) if Self::snapshot_is_terminal(newest) => newest.id.clone(),
                Some(newest) => {
                    return Err(MobError::Internal(format!(
                        "operation-registry binding for session '{child_session_id}' holds non-terminal operation '{}' outside active classification",
                        newest.id
                    )));
                }
                None => return Ok(ReloadRequiredSessionBindingCapture::OperationFree),
            },
            _ => {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' has multiple active operations; refusing to pin a recovery witness"
                )));
            }
        };
        if Self::operation_left_at_reload(&member_key, &binding, &operation_id)? {
            return Ok(ReloadRequiredSessionBindingCapture::OperationLeftAtReload);
        }
        let generic_session_child = binding.is_generic_session_child(child_session_id);
        Ok(ReloadRequiredSessionBindingCapture::Witnessed(
            ReloadRequiredSessionOpsBindingWitness {
                binding_id: binding.binding_id,
                owner_bridge_session_id: binding.owner_bridge_session_id,
                registry: binding.registry,
                operation_id,
                operation_source: binding.operation_source,
                generic_session_child,
            },
        ))
    }

    /// Compare-and-rebind the exact session binding observed before a
    /// reload-required runtime discard. The binding incarnation and all of
    /// its operation identity remain unchanged; only its machine-owned
    /// registry follows the exact cold successor. An absent, replaced, or
    /// claimed binding fails closed.
    pub(crate) fn prepare_session_registry_rebind_after_reload_discard(
        &self,
        child_session_id: &SessionId,
        expected: &ReloadRequiredSessionOpsBindingWitness,
        successor_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<PreparedSessionRegistryRebind, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        // A successor's listing may wait. Keep the bindings available to the
        // mob actor, then compare the entire binding again before installing.
        let copied = self.binding_for_key(&member_key).ok_or_else(|| {
            MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' disappeared during durability-reload recovery"
            ))
        })?;
        let changed = || {
            MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' changed during durability-reload recovery"
            ))
        };
        if copied.binding_id != expected.binding_id
            || copied.owner_bridge_session_id != expected.owner_bridge_session_id
            || !Arc::ptr_eq(&copied.registry, &expected.registry)
            || !copied.is_generic_session_child(child_session_id)
        {
            return Err(changed());
        }
        if copied.provision_claim.is_some() {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' still has an exact provision claim during durability-reload recovery"
            )));
        }
        let successor_operations = successor_registry
            .list_operations()
            .map_err(|error| MobError::Internal(error.to_string()))?;
        let exact_operation_present = successor_operations.iter().any(|snapshot| {
            snapshot.id == expected.operation_id
                && snapshot.owner_session_id == copied.owner_bridge_session_id
                && Self::snapshot_matches_binding(&copied, snapshot)
        });
        let competing_active = successor_operations.iter().any(|snapshot| {
            snapshot.id != expected.operation_id
                && Self::snapshot_matches_binding(&copied, snapshot)
                && !Self::snapshot_is_terminal(snapshot)
        });
        if !exact_operation_present || competing_active {
            return Err(MobError::Internal(format!(
                "operation-registry successor for session '{child_session_id}' does not preserve the exact recovered operation identity"
            )));
        }
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = bindings
            .active
            .get_mut(&member_key)
            .filter(|binding| binding.is_as_copied(&copied))
            .ok_or_else(changed)?;
        let prior_registry = Arc::clone(&current.registry);
        current.registry = Arc::clone(&successor_registry);
        Ok(PreparedSessionRegistryRebind {
            member_bindings: Arc::clone(&self.member_bindings),
            member_key,
            binding_id: expected.binding_id,
            prior_registry,
            installed_registry: successor_registry,
            armed: true,
        })
    }

    /// Compare-and-release only the binding observed before exact attachment
    /// retirement (or before a resumed-provision rollback). A replacement
    /// binding is never touched, and an armed provision claim fails closed
    /// rather than being detached underneath its owner.
    ///
    /// A self-owned binding points at the member's own runtime registry,
    /// which goes away with the retired attachment, so it is removed. A
    /// parent-owned binding points at the coordinator's registry, which
    /// outlives the member's attachment and still holds the coordinator's
    /// mob-child operation for this member, so it is kept: the rebuild or
    /// revival then rebinds under that exact owner context
    /// ([`Self::bind_session_registry_for_revival`]) instead of silently
    /// re-owning the member and orphaning the coordinator's operation.
    pub(crate) fn release_session_binding_for_explicit_resume(
        &self,
        child_session_id: &SessionId,
        expected: Option<SessionOpsBindingWitness>,
    ) -> Result<ExplicitResumeSessionBindingRelease, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(current) = bindings.active.get(&member_key) else {
            return Ok(ExplicitResumeSessionBindingRelease::Absent);
        };
        let Some(expected) = expected else {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' appeared during explicit-resume retirement"
            )));
        };
        if current.binding_id != expected.binding_id
            || !Arc::ptr_eq(&current.registry, &expected.registry)
        {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' changed during explicit-resume retirement"
            )));
        }
        if current.provision_claim.is_some() {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' still has an exact provision claim during explicit resume"
            )));
        }
        if let Some(owner_bridge_session_id) = expected.parent_owner(child_session_id) {
            return Ok(ExplicitResumeSessionBindingRelease::RetainedParentOwner {
                owner_bridge_session_id: owner_bridge_session_id.clone(),
            });
        }
        bindings.active.remove(&member_key);
        Ok(ExplicitResumeSessionBindingRelease::Cleared)
    }

    /// Release the generic session binding a failed provision installed and
    /// never published, while it is still exactly that binding (`installed`:
    /// the same incarnation and registry) with no provision claim. The
    /// attempt published no receipt, so nothing holds the binding as
    /// established: the failed attempt leaves the session without the
    /// binding it installed, and the session's next bind starts from that.
    /// The operation is not touched here. Answers whether it released the
    /// binding.
    pub(crate) fn release_unpublished_session_binding(
        &self,
        child_session_id: &SessionId,
        installed: &SessionOpsBindingWitness,
    ) -> bool {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let unpublished = bindings.active.get(&member_key).is_some_and(|current| {
            current.binding_id == installed.binding_id
                && Arc::ptr_eq(&current.registry, &installed.registry)
                && current.unpublished_attempt
                && current.provision_claim.is_none()
        });
        if unpublished {
            bindings.active.remove(&member_key);
        }
        unpublished
    }

    /// Release the member's session binding after a failed resumed SPAWN
    /// was rolled back.
    ///
    /// Unlike a revival or rebuild rollback
    /// ([`Self::release_session_binding_for_explicit_resume`]), a spawn
    /// rollback removes the member from the roster, so nothing will ever
    /// rebind or retire this binding again. Keeping a coordinator-owned
    /// binding would leak it and make a later spawn of the same session under
    /// another owner fail its strict bind. A parent-owned binding therefore
    /// first settles the coordinator's mob-child operation this attempt used,
    /// through the coordinator's registry, and is then removed. The binding
    /// must still be exactly the one observed before the rollback (same
    /// incarnation and registry, no provision claim), or this fails closed
    /// without mutation.
    ///
    /// The bindings are not held while the coordinator's operation is
    /// settled. The binding is validated and copied, the bindings are let
    /// go, and after the settlement the binding is removed if it is still as
    /// copied. One that was removed meanwhile leaves nothing to remove. One
    /// that was replaced or changed meanwhile is left alone and this fails
    /// closed: the settlement, a terminal transition of the operation this
    /// attempt used, stands.
    pub(crate) fn clear_session_binding_for_spawn_rollback(
        &self,
        child_session_id: &SessionId,
        expected: Option<SessionOpsBindingWitness>,
        operation_id: Option<&OperationId>,
    ) -> Result<SpawnRollbackSessionBindingRelease, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let (copied, owner_bridge_session_id) = {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(current) = bindings.active.get(&member_key) else {
                return Ok(SpawnRollbackSessionBindingRelease::Absent);
            };
            let Some(expected) = expected else {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' appeared during resumed spawn rollback"
                )));
            };
            if current.binding_id != expected.binding_id
                || !Arc::ptr_eq(&current.registry, &expected.registry)
            {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' changed during resumed spawn rollback"
                )));
            }
            if current.provision_claim.is_some() {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' still has an exact provision claim during resumed spawn rollback"
                )));
            }
            let Some(owner_bridge_session_id) = expected.parent_owner(child_session_id).cloned()
            else {
                bindings.active.remove(&member_key);
                return Ok(SpawnRollbackSessionBindingRelease::Cleared);
            };
            (current.clone(), owner_bridge_session_id)
        };
        let settlement = match operation_id {
            None => ParentOperationSettlement::NoOperation,
            Some(operation_id) => Self::settle_parent_operation_of_former_child(
                &copied.registry,
                &owner_bridge_session_id,
                child_session_id,
                operation_id,
            )?,
        };
        self.remove_binding_as_copied(&member_key, &copied, || {
            format!(
                "operation-registry binding for session '{child_session_id}' changed while the resumed spawn rollback settled its operation"
            )
        })?;
        Ok(SpawnRollbackSessionBindingRelease::ClearedParentOwner {
            owner_bridge_session_id,
            settlement,
        })
    }

    /// Remove the binding of `member_key` if it is still what `copied` was
    /// copied from ([`MemberOpsBinding::is_as_copied`]). A binding that went
    /// meanwhile leaves nothing to remove. Another binding, or the same one
    /// in another state, is left alone and refused with `changed`.
    fn remove_binding_as_copied(
        &self,
        member_key: &MemberOpsKey,
        copied: &MemberOpsBinding,
        changed: impl FnOnce() -> String,
    ) -> Result<(), MobError> {
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match bindings
            .active
            .get(member_key)
            .map(|current| current.is_as_copied(copied))
        {
            Some(true) => {
                bindings.active.remove(member_key);
                Ok(())
            }
            None => Ok(()),
            Some(false) => Err(MobError::Internal(changed())),
        }
    }

    /// Drive the coordinator's exact mob-child operation for a session that
    /// is no longer that coordinator's child to a terminal state, through
    /// the coordinator registry's typed transitions. A registry that is no
    /// longer its owner's live authority is left to its successor or owner
    /// teardown. An operation that is not `child_session_id`'s mob-child
    /// operation under the witnessed owner fails closed without mutation.
    fn settle_parent_operation_of_former_child(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: &SessionId,
        child_session_id: &SessionId,
        operation_id: &OperationId,
    ) -> Result<ParentOperationSettlement, MobError> {
        let admission = registry
            .owner_admission()
            .map_err(|error| MobError::Internal(error.to_string()))?;
        if admission != OpsOwnerAdmission::Open {
            return Ok(ParentOperationSettlement::OwnerRegistryClosed(admission));
        }
        let Some(snapshot) = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
        else {
            // Only terminal operations are evicted from a live registry.
            return Ok(ParentOperationSettlement::AlreadyTerminal(
                operation_id.clone(),
            ));
        };
        if snapshot.kind != OperationKind::MobMemberChild
            || snapshot.operation_source
                != Some(OperationSource::session_child(child_session_id.clone()))
            || &snapshot.owner_session_id != owner_bridge_session_id
        {
            return Err(MobError::Internal(format!(
                "operation '{operation_id}' is not session '{child_session_id}''s mob child operation under owner '{owner_bridge_session_id}'; refusing to settle it"
            )));
        }
        if Self::snapshot_is_terminal(&snapshot) {
            return Ok(ParentOperationSettlement::AlreadyTerminal(
                operation_id.clone(),
            ));
        }
        match snapshot.status {
            OperationStatus::Provisioning => match registry
                .abort_provisioning(operation_id, Some("resumed spawn rolled back".to_string()))
            {
                Ok(()) => {}
                Err(error)
                    if Self::invalid_transition_is_idempotent(
                        registry,
                        OperationLifecycleAction::Abort,
                        &error,
                    )? => {}
                Err(error) => return Err(MobError::Internal(error.to_string())),
            },
            OperationStatus::Running | OperationStatus::Retiring => {
                Self::complete_parent_operation_retirement(registry, operation_id)?;
            }
            status => {
                return Err(MobError::Internal(format!(
                    "operation '{operation_id}' has incompatible settlement status {status:?}"
                )));
            }
        }
        Ok(ParentOperationSettlement::Terminalized(
            operation_id.clone(),
        ))
    }

    /// Move a parent-owned member's operation binding to the successor
    /// session an explicit resume repointed it to.
    ///
    /// The superseded session's attachment was retired while its snapshot
    /// was lost, and retirement kept the coordinator-owned binding. Nothing
    /// will address the superseded session again, so its binding and the
    /// coordinator's operation for it must not be left behind. The owner
    /// context is classified through the retained binding's registry exactly
    /// as a revival would:
    ///
    /// - live: a new Running mob-child operation for the successor is
    ///   registered under the same owner in the same registry, the old
    ///   operation is retired, the superseded binding is dropped, and the
    ///   successor is bound (published) under the same owner, so the
    ///   successor's rebuild continues the coordinator's operation. A
    ///   successor that already has a binding keeps it and nothing is
    ///   registered for it; the old operation is still retired and the
    ///   superseded binding dropped;
    /// - ended: the superseded binding is dropped (an operation left
    ///   mid-retirement is terminalized first) and the successor is left to
    ///   its generated self-owned bind;
    /// - ambiguous or unreplayable: fails closed and leaves everything
    ///   untouched.
    ///
    /// The bindings are not held while the coordinator's registry is read
    /// and changed. The superseded binding is validated and copied, and the
    /// bindings are let go while the registry is classified. Then, in one
    /// hold and before anything is registered for the successor, the
    /// superseded binding must still be as copied and the successor's key
    /// is held ([`MemberBindings::repoint_successors`]). A held key is not
    /// a binding: every reader of the bindings goes on seeing the
    /// successor without one, and a call that would bind it is refused. So
    /// the successor is bound by this call or by none while the registry
    /// is changed, and the operation registered for it is never left
    /// behind a binding another caller made in a registry of its own. A
    /// successor that has a binding at that hold keeps it. With the key
    /// held the registry is changed, and in a last hold the superseded
    /// binding, if it is still as copied, is dropped and the successor
    /// bound (published).
    ///
    /// A superseded binding that went meanwhile leaves nothing to drop
    /// where no binding is moved (an ended owner context, a successor with
    /// a binding of its own). Where its binding was to be moved it took
    /// that with it, and this fails closed. One that was replaced or
    /// changed meanwhile is left alone, and this fails closed.
    ///
    /// A refusal leaves the bindings as this call found them, and lets the
    /// successor's key go. A successor that waited for its owner's rebuilt
    /// registration, and was kept from that registration's publication
    /// while its key was held, is bound then as the publication would have
    /// bound it, unless that registration is being replaced in its turn.
    /// After the key was held, the operation registered for the successor
    /// is ended; when the registry refuses that end as well, the error
    /// says so and names the operation, which no binding names then. What
    /// the registry took before the refusal stands: the old operation can
    /// be retired by then.
    pub(crate) fn repoint_parent_owned_session_binding(
        &self,
        superseded_session_id: &SessionId,
        successor_session_id: &SessionId,
    ) -> Result<SessionRepointOpsBinding, MobError> {
        if superseded_session_id == successor_session_id {
            return Err(MobError::Internal(format!(
                "explicit-resume repoint of session '{superseded_session_id}' names itself as its successor"
            )));
        }
        let superseded_key = MemberOpsKey::Session(superseded_session_id.clone());
        let successor_key = MemberOpsKey::Session(successor_session_id.clone());
        let copied = {
            let bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(current) = bindings.active.get(&superseded_key) else {
                return Ok(SessionRepointOpsBinding::NoRetainedBinding);
            };
            if current.provision_claim.is_some() {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for superseded session '{superseded_session_id}' still has an exact provision claim during explicit-resume repoint"
                )));
            }
            let parent_owned_generic = current.display_name.is_none()
                && current.exact_operation_id.is_none()
                && current.operation_source
                    == OperationSource::session_child(superseded_session_id.clone())
                && &current.owner_bridge_session_id != superseded_session_id;
            if !parent_owned_generic {
                return Ok(SessionRepointOpsBinding::NotParentOwned);
            }
            current.clone()
        };
        let owner_bridge_session_id = copied.owner_bridge_session_id.clone();
        let registry = Arc::clone(&copied.registry);
        let superseded_changed = || {
            format!(
                "operation-registry binding for superseded session '{superseded_session_id}' changed during explicit-resume repoint"
            )
        };
        let retired_operation_id = match Self::classify_parent_owner_context(
            &registry,
            &owner_bridge_session_id,
            superseded_session_id,
        )? {
            ParentOwnerContextState::Ended {
                terminalized_operation_id,
            } => {
                self.remove_binding_as_copied(&superseded_key, &copied, superseded_changed)?;
                return Ok(SessionRepointOpsBinding::ParentOwnerEnded {
                    owner_bridge_session_id,
                    terminalized_operation_id,
                });
            }
            ParentOwnerContextState::Live(operation_id) => operation_id,
        };
        let superseded = registry
            .snapshot(&retired_operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "parent-owned operation '{retired_operation_id}' for superseded session '{superseded_session_id}' disappeared during explicit-resume repoint"
                ))
            })?;
        // The successor's key is held before anything is registered for the
        // successor, in the hold that finds the superseded binding still as
        // copied. An operation registered for a successor that another
        // caller binds meanwhile, in a registry of its own, would be named
        // by no binding, and no later call would end it. The held key is
        // not a binding: readers go on seeing the successor without one,
        // and only a call that would bind it is refused.
        let successor_key_state = {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let superseded_as_copied = bindings
                .active
                .get(&superseded_key)
                .map(|current| current.is_as_copied(&copied));
            if superseded_as_copied == Some(false) {
                RepointSuccessorKey::SupersededChanged
            } else if bindings.active.contains_key(&successor_key) {
                RepointSuccessorKey::Bound
            } else if superseded_as_copied == Some(true) {
                if bindings
                    .repoint_successors
                    .contains_key(successor_session_id)
                {
                    return Err(MobError::Internal(format!(
                        "successor session '{successor_session_id}' is the successor of another explicit-resume repoint in flight"
                    )));
                }
                bindings
                    .repoint_successors
                    .insert(successor_session_id.clone(), None);
                RepointSuccessorKey::Held
            } else {
                // The superseded binding went meanwhile, and with it what
                // this repoint was moving.
                RepointSuccessorKey::SupersededChanged
            }
        };
        match successor_key_state {
            RepointSuccessorKey::Held => {}
            RepointSuccessorKey::Bound => {
                Self::complete_parent_operation_retirement(&registry, &retired_operation_id)?;
                self.remove_binding_as_copied(&superseded_key, &copied, superseded_changed)?;
                return Ok(SessionRepointOpsBinding::SuccessorAlreadyBound {
                    owner_bridge_session_id,
                    retired_operation_id,
                });
            }
            RepointSuccessorKey::SupersededChanged => {
                return Err(MobError::Internal(superseded_changed()));
            }
        }
        // Let go on every way out of this call, after the bindings' lock.
        let mut successor_hold = RepointSuccessorHold {
            member_bindings: &self.member_bindings,
            successor: successor_session_id,
            held: true,
        };
        // Register and start the successor operation before retiring the old
        // one: a refused registration leaves everything untouched, and a later
        // failure compensates only the operation this repoint created.
        let successor_operation_id = OperationId::new();
        registry
            .register_operation(OperationSpec {
                id: successor_operation_id.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: owner_bridge_session_id.clone(),
                display_name: superseded.display_name.clone(),
                source_label: superseded.source_label.clone(),
                operation_source: Some(OperationSource::session_child(
                    successor_session_id.clone(),
                )),
                child_session_id: Some(successor_session_id.clone()),
                expect_peer_channel: superseded.expect_peer_channel,
            })
            .map_err(|error| MobError::Internal(error.to_string()))?;
        if let Err(error) = registry.provisioning_succeeded(&successor_operation_id) {
            return Err(Self::repoint_failure_after_successor_registration(
                &registry,
                &successor_operation_id,
                OperationStatus::Provisioning,
                MobError::Internal(error.to_string()),
            ));
        }
        if let Err(error) =
            Self::complete_parent_operation_retirement(&registry, &retired_operation_id)
        {
            return Err(Self::repoint_failure_after_successor_registration(
                &registry,
                &successor_operation_id,
                OperationStatus::Running,
                error,
            ));
        }
        // The registry holds the result. The bindings follow it, if nothing
        // changed them while they were let go.
        let changed = {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let superseded_as_copied = bindings
                .active
                .get(&superseded_key)
                .is_some_and(|current| current.is_as_copied(&copied));
            if !superseded_as_copied {
                // Replaced, changed or removed meanwhile.
                Some(superseded_changed())
            } else if bindings.active.contains_key(&successor_key) {
                // No call that asks for the held key binds the successor
                // meanwhile; a binding that is there all the same is not
                // this call's to replace.
                Some(format!(
                    "operation-registry binding for successor session '{successor_session_id}' appeared during explicit-resume repoint"
                ))
            } else {
                bindings.active.remove(&superseded_key);
                // The key is let go in the hold that binds it, and the hold
                // on it is told: from here on a key held for this session
                // is another repoint's.
                bindings.repoint_successors.remove(successor_session_id);
                successor_hold.bound();
                bindings.install(
                    successor_key,
                    MemberOpsBinding {
                        binding_id: uuid::Uuid::new_v4(),
                        provision_claim: None,
                        // The coordinator's owner context was already published for
                        // this member; the successor binding carries it forward.
                        unpublished_attempt: false,
                        owner_bridge_session_id: owner_bridge_session_id.clone(),
                        registry: Arc::clone(&registry),
                        display_name: None,
                        operation_source: OperationSource::session_child(
                            successor_session_id.clone(),
                        ),
                        exact_operation_id: None,
                    },
                );
                None
            }
        };
        match changed {
            None => Ok(SessionRepointOpsBinding::TransferredParentOwner {
                owner_bridge_session_id,
                retired_operation_id,
                successor_operation_id,
            }),
            Some(changed) => Err(Self::repoint_failure_after_successor_registration(
                &registry,
                &successor_operation_id,
                OperationStatus::Running,
                MobError::Internal(changed),
            )),
        }
    }

    fn repoint_failure_after_successor_registration(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        successor_operation_id: &OperationId,
        successor_status: OperationStatus,
        error: MobError,
    ) -> MobError {
        let cleanup = match successor_status {
            OperationStatus::Provisioning => registry
                .abort_provisioning(
                    successor_operation_id,
                    Some("explicit-resume repoint failed".to_string()),
                )
                .map_err(|error| MobError::Internal(error.to_string())),
            _ => Self::complete_parent_operation_retirement(registry, successor_operation_id),
        };
        match cleanup {
            Ok(()) => error,
            Err(cleanup_error) => MobError::Internal(format!(
                "{error}; successor operation '{successor_operation_id}' cleanup also failed: {cleanup_error}"
            )),
        }
    }

    /// Release the binding of a superseded runtime incarnation before a
    /// member revival binds the new one.
    ///
    /// The runtime may retire an idle member's executor on its own (for
    /// example after a detached-completion wake finds nothing pending), which
    /// leaves this adapter holding a binding to the retired registration's
    /// registry. A revival is authorized only after the member was observed
    /// not live, so that binding is stale; it is removed only if it is still
    /// exactly the one observed before the revival began (same incarnation,
    /// same registry, no provision claim). Anything else fails closed.
    pub(crate) fn release_superseded_session_binding_for_revival(
        &self,
        child_session_id: &SessionId,
        observed: Option<&SessionOpsBindingWitness>,
    ) -> Result<(), MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(current) = bindings.active.get(&member_key) else {
            return Ok(());
        };
        let Some(observed) = observed else {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' appeared during a member revival"
            )));
        };
        if current.binding_id != observed.binding_id
            || !Arc::ptr_eq(&current.registry, &observed.registry)
        {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' changed during a member revival"
            )));
        }
        if current.provision_claim.is_some() {
            return Err(MobError::Internal(format!(
                "operation-registry binding for session '{child_session_id}' still has an exact provision claim during a member revival"
            )));
        }
        bindings.active.remove(&member_key);
        Ok(())
    }

    /// Bind a revived member session under the owner context observed
    /// before the revival began.
    ///
    /// The observed binding must still be current (same incarnation, same
    /// registry, no provision claim) or the revival fails closed, exactly as
    /// [`Self::release_superseded_session_binding_for_revival`]. Then:
    ///
    /// - a self-owned (or absent) binding is superseded by the generated
    ///   self-owned binding of the new registration;
    /// - a parent-owned binding whose coordinator registry still holds the
    ///   member's one live `Running` mob-child operation is kept unchanged, so
    ///   the revival replays that operation under the same owner and registry;
    /// - a parent-owned binding whose owner context has ended (no live
    ///   operation remains: terminal, or the owner's registration retired and
    ///   terminated it) is released and the generated self-owned binding is
    ///   installed. An operation left mid-retirement (`Retiring`) is first
    ///   terminalized through the registry's typed retirement transitions, so
    ///   no non-terminal parent operation is orphaned.
    ///
    /// Any other parent-side shape (several live operations, a live operation
    /// in another status or under another owner) fails closed and leaves the
    /// binding untouched.
    ///
    /// The bindings are not held while the coordinator's registry is read
    /// and, for an operation left mid-retirement, changed. A parent-owned
    /// binding is validated and copied and the bindings are let go; after
    /// the registry is classified the binding must still be as copied. One
    /// that went meanwhile (set aside for its owner's rebuild, or released)
    /// is bound as a member without a binding is: under its own session.
    /// One that was replaced or changed meanwhile fails closed.
    pub(crate) fn bind_session_registry_for_revival(
        &self,
        child_session_id: SessionId,
        observed: Option<&SessionOpsBindingWitness>,
        generated_owner_session_id: SessionId,
        generated_registry: Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<RevivedSessionOpsBinding, MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let generated = |bindings: &mut MemberBindings, member_key: MemberOpsKey| {
            bindings.install(
                member_key,
                Self::new_generic_session_binding(
                    child_session_id.clone(),
                    generated_owner_session_id,
                    generated_registry,
                ),
            );
        };
        let (copied, owner_bridge_session_id) = {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            bindings.refuse_a_repoints_successor(&child_session_id)?;
            let Some(current) = bindings.active.get(&member_key) else {
                generated(&mut bindings, member_key);
                return Ok(RevivedSessionOpsBinding::Generated);
            };
            let Some(observed) = observed else {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' appeared during a member revival"
                )));
            };
            if current.binding_id != observed.binding_id
                || !Arc::ptr_eq(&current.registry, &observed.registry)
            {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' changed during a member revival"
                )));
            }
            if current.provision_claim.is_some() {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' still has an exact provision claim during a member revival"
                )));
            }
            let Some(owner_bridge_session_id) = observed.parent_owner(&child_session_id) else {
                generated(&mut bindings, member_key);
                return Ok(RevivedSessionOpsBinding::Generated);
            };
            (current.clone(), owner_bridge_session_id.clone())
        };
        let parent = Self::classify_parent_owner_context(
            &copied.registry,
            &owner_bridge_session_id,
            &child_session_id,
        )?;
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bindings.refuse_a_repoints_successor(&child_session_id)?;
        match bindings
            .active
            .get(&member_key)
            .map(|current| current.is_as_copied(&copied))
        {
            Some(true) => {}
            None => {
                generated(&mut bindings, member_key);
                return Ok(RevivedSessionOpsBinding::Generated);
            }
            Some(false) => {
                return Err(MobError::Internal(format!(
                    "operation-registry binding for session '{child_session_id}' changed while a member revival read its owner's registry"
                )));
            }
        }
        match parent {
            ParentOwnerContextState::Live(operation_id) => {
                Ok(RevivedSessionOpsBinding::RetainedParentOwner {
                    owner_bridge_session_id,
                    operation_id,
                })
            }
            ParentOwnerContextState::Ended {
                terminalized_operation_id,
            } => {
                generated(&mut bindings, member_key);
                Ok(RevivedSessionOpsBinding::ParentOwnerEnded {
                    owner_bridge_session_id,
                    terminalized_operation_id,
                })
            }
        }
    }

    /// Decide whether a preserved parent owner context can still own
    /// `child_session_id`'s mob-child operation, terminalizing an operation
    /// the same coordinator left mid-retirement.
    ///
    /// A registry that is no longer its owner's live lifecycle authority
    /// (sealed by a ReloadRequired discard or by the removal of its
    /// registration without an unregister, or retired with its owner) is an
    /// ended owner context even while it still lists a non-terminal
    /// operation: its recovered successor, not this revival, owns that
    /// operation, so it is neither continued nor mutated here.
    fn classify_parent_owner_context(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: &SessionId,
        child_session_id: &SessionId,
    ) -> Result<ParentOwnerContextState, MobError> {
        match registry
            .owner_admission()
            .map_err(|error| MobError::Internal(error.to_string()))?
        {
            OpsOwnerAdmission::Open => {}
            OpsOwnerAdmission::Sealed | OpsOwnerAdmission::Retired => {
                return Ok(ParentOwnerContextState::Ended {
                    terminalized_operation_id: None,
                });
            }
        }
        let source = OperationSource::session_child(child_session_id.clone());
        let live = registry
            .list_operations()
            .map_err(|error| MobError::Internal(error.to_string()))?
            .into_iter()
            .filter(|snapshot| {
                snapshot.kind == OperationKind::MobMemberChild
                    && snapshot.operation_source.as_ref() == Some(&source)
                    && !Self::snapshot_is_terminal(snapshot)
            })
            .collect::<Vec<_>>();
        match live.as_slice() {
            [] => Ok(ParentOwnerContextState::Ended {
                terminalized_operation_id: None,
            }),
            [snapshot]
                if snapshot.status == OperationStatus::Running
                    && &snapshot.owner_session_id == owner_bridge_session_id =>
            {
                Ok(ParentOwnerContextState::Live(snapshot.id.clone()))
            }
            [snapshot]
                if snapshot.status == OperationStatus::Retiring
                    && &snapshot.owner_session_id == owner_bridge_session_id =>
            {
                Self::complete_parent_operation_retirement(registry, &snapshot.id)?;
                Ok(ParentOwnerContextState::Ended {
                    terminalized_operation_id: Some(snapshot.id.clone()),
                })
            }
            [snapshot] => Err(MobError::Internal(format!(
                "parent-owned operation '{}' for session '{child_session_id}' is {:?} under owner '{}' (witnessed owner '{owner_bridge_session_id}'); refusing to rebind or re-own it",
                snapshot.id, snapshot.status, snapshot.owner_session_id
            ))),
            _ => Err(MobError::Internal(format!(
                "parent registry holds multiple live mob child operations [{}] for session '{child_session_id}'; refusing to rebind or re-own it",
                Self::format_operation_ids(
                    &live
                        .iter()
                        .map(|snapshot| snapshot.id.clone())
                        .collect::<Vec<_>>()
                )
            ))),
        }
    }

    fn complete_parent_operation_retirement(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        operation_id: &OperationId,
    ) -> Result<(), MobError> {
        match registry.request_retire(operation_id) {
            Ok(()) => {}
            Err(error)
                if Self::invalid_transition_is_idempotent(
                    registry,
                    OperationLifecycleAction::RetireRequested,
                    &error,
                )? => {}
            Err(error) => return Err(MobError::Internal(error.to_string())),
        }
        match registry.mark_retired(operation_id) {
            Ok(()) => Ok(()),
            Err(error)
                if Self::invalid_transition_is_idempotent(
                    registry,
                    OperationLifecycleAction::RetireCompleted,
                    &error,
                )? =>
            {
                Ok(())
            }
            Err(error) => Err(MobError::Internal(error.to_string())),
        }
    }

    pub(crate) fn bind_member_registry(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: impl Into<String>,
        operation_source: OperationSource,
    ) -> Result<(), MobError> {
        let member_key = MemberOpsKey::from_member_ref(member_ref).ok_or_else(|| {
            MobError::Internal(format!(
                "mob ops adapter cannot bind registry for member without canonical key: {member_ref:?}",
            ))
        })?;
        let display_name = display_name.into();
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let MemberOpsKey::BackendPeer {
            peer_id: incoming_peer_id,
            ..
        } = &member_key
        {
            let same_peer_keys = bindings
                .active
                .keys()
                .filter(|key| {
                    matches!(
                        key,
                        MemberOpsKey::BackendPeer { peer_id, .. }
                            if peer_id == incoming_peer_id
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            if let [existing_key] = same_peer_keys.as_slice() {
                let existing = bindings.active.get(existing_key).ok_or_else(|| {
                    MobError::Internal(format!(
                        "member peer '{incoming_peer_id}' binding disappeared during admission"
                    ))
                })?;
                let same_generic_binding = existing_key == &member_key
                    && existing.exact_operation_id.is_none()
                    && existing.owner_bridge_session_id == owner_bridge_session_id
                    && existing.display_name.as_deref() == Some(display_name.as_str())
                    && existing.operation_source == operation_source;
                if !same_generic_binding {
                    return Err(MobError::Internal(format!(
                        "member peer '{incoming_peer_id}' is already bound to a different or exact placed lifecycle operation"
                    )));
                }
            } else if !same_peer_keys.is_empty() {
                return Err(MobError::Internal(format!(
                    "member peer '{incoming_peer_id}' has duplicate live endpoint bindings"
                )));
            }
        }
        if let MemberOpsKey::Session(child) = &member_key {
            bindings.refuse_a_repoints_successor(child)?;
        }
        bindings.install(
            member_key,
            MemberOpsBinding {
                binding_id: uuid::Uuid::new_v4(),
                provision_claim: None,
                unpublished_attempt: false,
                owner_bridge_session_id,
                registry,
                display_name: Some(display_name),
                operation_source,
                exact_operation_id: None,
            },
        );
        Ok(())
    }

    /// Re-establish the operation binding of a peer-only member after an
    /// explicit same-handle resume commit.
    ///
    /// A same-handle stop and resume ends neither a peer-only member's
    /// operation nor its binding: the member's spawn registered the
    /// operation in its owner's registry and reserved the binding for it
    /// ([`Self::reserve_generic_member_provision`]), and both stand while
    /// the member does. Such a binding is retained as it is while its
    /// registry is its owner's live authority, as a session member's
    /// published owner-context binding is
    /// ([`Self::restore_session_binding_for_explicit_resume`]): the
    /// operation stays where the spawn registered it, with the owner it was
    /// registered for. Binding the member again there
    /// ([`Self::bind_member_registry`]) is refused, a peer having one live
    /// binding, which failed every explicit resume of a mob that has an
    /// owner and a peer-only member spawned in the process.
    ///
    /// Everything else is what a start does for a member without a binding
    /// ([`Self::bind_member_registry`], then the provisioned mark): a member
    /// without a binding gets the generated one and an operation under it,
    /// the identical generated binding is an exact retry that registers
    /// nothing more, and a live binding of the same peer under another
    /// endpoint stays refused. So does a binding whose registry is sealed
    /// or retired: its owner context ended, and this restore neither keeps
    /// it nor replaces it.
    pub(crate) async fn restore_peer_binding_for_explicit_resume(
        &self,
        member_ref: &MemberRef,
        generated_owner_session_id: SessionId,
        generated_registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: impl Into<String>,
        operation_source: OperationSource,
    ) -> Result<ExplicitResumePeerBindingRestore, MobError> {
        let member_key = MemberOpsKey::from_member_ref(member_ref).ok_or_else(|| {
            MobError::Internal(format!(
                "mob ops adapter cannot restore the binding of a member without canonical key: {member_ref:?}",
            ))
        })?;
        if !matches!(member_key, MemberOpsKey::BackendPeer { .. }) {
            return Err(MobError::Internal(
                "explicit-resume peer binding restore requires a backend peer key".to_string(),
            ));
        }
        let display_name = display_name.into();
        // The binding is copied out: the bindings are not held across the
        // read of its registry.
        if let Some(existing) = self.binding_for_key(&member_key) {
            let generated = existing.exact_operation_id.is_none()
                && existing.owner_bridge_session_id == generated_owner_session_id
                && existing.display_name.as_deref() == Some(display_name.as_str())
                && existing.operation_source == operation_source;
            if !generated
                && matches!(
                    existing.registry.owner_admission(),
                    Ok(OpsOwnerAdmission::Open)
                )
            {
                return Ok(ExplicitResumePeerBindingRestore::Retained {
                    owner_bridge_session_id: existing.owner_bridge_session_id,
                });
            }
        }
        self.bind_member_registry(
            member_ref,
            generated_owner_session_id,
            generated_registry,
            display_name.clone(),
            operation_source,
        )?;
        let _ = self
            .mark_member_provisioned_for_key(&member_key, &display_name)
            .await?;
        Ok(ExplicitResumePeerBindingRestore::Generated)
    }

    /// Reserve one generic peer identity and pre-register its exact
    /// lifecycle operation before any BindMember/trust side effect. The
    /// operation id is the opaque attempt token: another attempt at the same
    /// PeerId cannot replay, overwrite, finalize, or clear this reservation.
    ///
    /// The reservation is put into the bindings first, in the critical
    /// section that refuses a peer identity already reserved or bound. The
    /// operation is registered after the bindings are let go: the registry
    /// can make a registration wait as long as a store write, and the
    /// bindings are not held meanwhile. Until the registration answers,
    /// the reservation names an operation the registry does not hold yet;
    /// nothing else knows the token. A refused registration takes exactly
    /// this reservation out again.
    pub(crate) fn reserve_generic_member_provision(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: impl Into<String>,
        operation_source: OperationSource,
    ) -> Result<OperationId, MobError> {
        let member_key = Self::require_member_key(member_ref, "reserve generic provision for")?;
        let MemberOpsKey::BackendPeer {
            peer_id: incoming_peer_id,
            ..
        } = &member_key
        else {
            return Err(MobError::Internal(
                "generic peer reservation requires a backend peer key".to_string(),
            ));
        };
        let display_name = display_name.into();
        let operation_id = OperationId::new();
        let reservation_id = uuid::Uuid::new_v4();
        {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if bindings.active.keys().any(|key| {
                matches!(
                    key,
                    MemberOpsKey::BackendPeer { peer_id, .. } if peer_id == incoming_peer_id
                )
            }) {
                return Err(MobError::Internal(format!(
                    "member peer '{incoming_peer_id}' is already reserved or bound"
                )));
            }
            bindings.install(
                member_key.clone(),
                MemberOpsBinding {
                    binding_id: reservation_id,
                    provision_claim: None,
                    unpublished_attempt: false,
                    owner_bridge_session_id: owner_bridge_session_id.clone(),
                    registry: Arc::clone(&registry),
                    display_name: Some(display_name.clone()),
                    operation_source: operation_source.clone(),
                    exact_operation_id: Some(operation_id.clone()),
                },
            );
        }
        if let Err(error) = registry.register_operation(OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: owner_bridge_session_id,
            display_name,
            source_label: "mob_member".to_string(),
            operation_source: Some(operation_source),
            child_session_id: None,
            expect_peer_channel: true,
        }) {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if bindings
                .active
                .get(&member_key)
                .is_some_and(|current| current.binding_id == reservation_id)
            {
                bindings.active.remove(&member_key);
            }
            return Err(MobError::Internal(error.to_string()));
        }
        Ok(operation_id)
    }

    pub(crate) fn complete_generic_member_provision_exact(
        &self,
        member_ref: &MemberRef,
        operation_owner_session_id: &SessionId,
        display_name: &str,
        operation_source: &OperationSource,
        operation_id: &OperationId,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "complete generic provision for")?;
        let binding = self.require_binding_for_key(&member_key, "complete generic provision")?;
        if binding.exact_operation_id.as_ref() != Some(operation_id)
            || &binding.owner_bridge_session_id != operation_owner_session_id
            || binding.display_name.as_deref() != Some(display_name)
            || &binding.operation_source != operation_source
        {
            return Err(MobError::Internal(format!(
                "generic provision reservation '{operation_id}' conflicts with its exact binding tuple"
            )));
        }
        let exact_running = |snapshot: &OperationLifecycleSnapshot| {
            snapshot.id == *operation_id
                && snapshot.kind == OperationKind::MobMemberChild
                && &snapshot.owner_session_id == operation_owner_session_id
                && snapshot.display_name == display_name
                && snapshot.source_label == "mob_member"
                && snapshot.operation_source.as_ref() == Some(operation_source)
                && snapshot.child_session_id.is_none()
                && snapshot.expect_peer_channel
                && !snapshot.terminal
        };
        let snapshot = binding
            .registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "generic provision reservation operation '{operation_id}' is missing"
                ))
            })?;
        if !exact_running(&snapshot)
            || !matches!(
                snapshot.status,
                OperationStatus::Provisioning | OperationStatus::Running
            )
        {
            return Err(MobError::Internal(format!(
                "generic provision reservation operation '{operation_id}' has incompatible tuple/status"
            )));
        }
        if snapshot.status == OperationStatus::Provisioning
            && let Err(error) = binding.registry.provisioning_succeeded(operation_id)
        {
            let current = binding
                .registry
                .snapshot(operation_id)
                .map_err(|read_error| MobError::Internal(read_error.to_string()))?;
            if !current.as_ref().is_some_and(|snapshot| {
                exact_running(snapshot) && snapshot.status == OperationStatus::Running
            }) {
                return Err(MobError::Internal(error.to_string()));
            }
        }
        let running = binding
            .registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "generic provision operation '{operation_id}' disappeared while starting"
                ))
            })?;
        if !exact_running(&running) || running.status != OperationStatus::Running {
            return Err(MobError::Internal(format!(
                "generic provision operation '{operation_id}' did not reach exact Running"
            )));
        }
        Ok(())
    }

    pub(crate) fn abort_generic_member_provision_exact(
        &self,
        member_ref: &MemberRef,
        operation_owner_session_id: &SessionId,
        display_name: &str,
        operation_source: &OperationSource,
        operation_id: &OperationId,
        reason: &str,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "abort generic provision for")?;
        let binding = self.require_binding_for_key(&member_key, "abort generic provision")?;
        if binding.exact_operation_id.as_ref() != Some(operation_id)
            || &binding.owner_bridge_session_id != operation_owner_session_id
            || binding.display_name.as_deref() != Some(display_name)
            || &binding.operation_source != operation_source
        {
            return Err(MobError::Internal(format!(
                "generic provision reservation '{operation_id}' conflicts with cleanup authority"
            )));
        }
        let exact_tuple = |snapshot: &OperationLifecycleSnapshot| {
            snapshot.id == *operation_id
                && snapshot.kind == OperationKind::MobMemberChild
                && &snapshot.owner_session_id == operation_owner_session_id
                && snapshot.display_name == display_name
                && snapshot.source_label == "mob_member"
                && snapshot.operation_source.as_ref() == Some(operation_source)
                && snapshot.child_session_id.is_none()
                && snapshot.expect_peer_channel
        };
        let snapshot = binding
            .registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?;
        if let Some(snapshot) = snapshot {
            if !exact_tuple(&snapshot) {
                return Err(MobError::Internal(format!(
                    "generic provision operation '{operation_id}' conflicts with cleanup tuple"
                )));
            }
            if !snapshot.terminal {
                let result = match snapshot.status {
                    OperationStatus::Provisioning => binding
                        .registry
                        .abort_provisioning(operation_id, Some(reason.to_string())),
                    OperationStatus::Running => binding
                        .registry
                        .cancel_operation(operation_id, Some(reason.to_string())),
                    OperationStatus::Retiring => binding.registry.mark_retired(operation_id),
                    status => {
                        return Err(MobError::Internal(format!(
                            "generic provision operation '{operation_id}' has incompatible cleanup status {status:?}"
                        )));
                    }
                };
                if let Err(error) = result {
                    let current = binding
                        .registry
                        .snapshot(operation_id)
                        .map_err(|read_error| MobError::Internal(read_error.to_string()))?;
                    if !current.as_ref().is_some_and(|snapshot| {
                        exact_tuple(snapshot)
                            && snapshot.terminal
                            && matches!(
                                snapshot.status,
                                OperationStatus::Aborted
                                    | OperationStatus::Cancelled
                                    | OperationStatus::Retired
                            )
                    }) {
                        return Err(MobError::Internal(error.to_string()));
                    }
                }
            } else if !matches!(
                snapshot.status,
                OperationStatus::Aborted | OperationStatus::Cancelled | OperationStatus::Retired
            ) {
                return Err(MobError::Internal(format!(
                    "generic provision operation '{operation_id}' has incompatible terminal cleanup status {:?}",
                    snapshot.status
                )));
            }
            let terminal = binding
                .registry
                .snapshot(operation_id)
                .map_err(|error| MobError::Internal(error.to_string()))?
                .ok_or_else(|| {
                    MobError::Internal(format!(
                        "generic provision operation '{operation_id}' disappeared during cleanup"
                    ))
                })?;
            if !exact_tuple(&terminal)
                || !terminal.terminal
                || !matches!(
                    terminal.status,
                    OperationStatus::Aborted
                        | OperationStatus::Cancelled
                        | OperationStatus::Retired
                )
            {
                return Err(MobError::Internal(format!(
                    "generic provision operation '{operation_id}' did not reach exact cleanup terminal"
                )));
            }
        }
        self.clear_generic_member_binding_exact(
            member_ref,
            operation_owner_session_id,
            display_name,
            operation_source,
            operation_id,
        )
    }

    pub(crate) fn bind_member_registry_for_exact_operation(
        &self,
        member_ref: &MemberRef,
        owner_bridge_session_id: SessionId,
        registry: Arc<dyn OpsLifecycleRegistry>,
        display_name: impl Into<String>,
        operation_source: OperationSource,
        operation_id: OperationId,
    ) -> Result<(), MobError> {
        let member_key = MemberOpsKey::from_member_ref(member_ref).ok_or_else(|| {
            MobError::Internal(format!(
                "mob ops adapter cannot bind exact registry for member without canonical key: {member_ref:?}",
            ))
        })?;
        let MemberOpsKey::BackendPeer {
            peer_id: incoming_peer_id,
            ..
        } = &member_key
        else {
            return Err(MobError::Internal(
                "exact placed operation binding requires a peer endpoint key".to_string(),
            ));
        };
        let display_name = display_name.into();
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let same_operation_keys = bindings
            .active
            .iter()
            .filter(|(_, binding)| binding.exact_operation_id.as_ref() == Some(&operation_id))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        if let [existing_key] = same_operation_keys.as_slice() {
            let existing = bindings.active.get(existing_key).ok_or_else(|| {
                MobError::Internal(format!(
                    "exact placed operation '{operation_id}' binding disappeared during exact admission"
                ))
            })?;
            let exact_replay = existing.owner_bridge_session_id == owner_bridge_session_id
                && existing.display_name.as_deref() == Some(display_name.as_str())
                && existing.operation_source == operation_source
                && existing_key == &member_key;
            if exact_replay {
                let existing = bindings.active.get_mut(existing_key).ok_or_else(|| {
                    MobError::Internal(format!(
                        "exact placed operation '{operation_id}' binding disappeared during registry refresh"
                    ))
                })?;
                // The owner registry object itself may be reconstructed while
                // the adapter survives. The exact carrier tuple authorizes an
                // atomic capability refresh; retaining the old Arc would send
                // later upcalls/cleanup to stale lifecycle state.
                existing.registry = registry;
                return Ok(());
            }
            return Err(MobError::Internal(format!(
                "exact placed operation '{operation_id}' is already bound to a different member endpoint/tuple"
            )));
        } else if !same_operation_keys.is_empty() {
            return Err(MobError::Internal(format!(
                "exact placed operation '{operation_id}' has duplicate live member bindings"
            )));
        }
        let same_peer_keys = bindings
            .active
            .keys()
            .filter(|key| {
                matches!(
                    key,
                    MemberOpsKey::BackendPeer { peer_id, .. }
                        if peer_id == incoming_peer_id
                )
            })
            .cloned()
            .collect::<Vec<_>>();
        if !same_peer_keys.is_empty() {
            // Endpoint keys are canonical transport identity.  A terminal old
            // binding is not implicitly replaceable either: its carrier-owned
            // cleanup must explicitly validate and clear it first.
            return Err(MobError::Internal(format!(
                "placed member endpoint '{member_key:?}' is already bound to a different lifecycle operation"
            )));
        }
        bindings.install(
            member_key,
            MemberOpsBinding {
                binding_id: uuid::Uuid::new_v4(),
                provision_claim: None,
                unpublished_attempt: false,
                owner_bridge_session_id,
                registry,
                display_name: Some(display_name),
                operation_source,
                exact_operation_id: Some(operation_id),
            },
        );
        Ok(())
    }

    fn binding_for_key(&self, member_key: &MemberOpsKey) -> Option<MemberOpsBinding> {
        self.member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(member_key)
            .cloned()
    }

    fn require_binding_for_key(
        &self,
        member_key: &MemberOpsKey,
        operation: &str,
    ) -> Result<MemberOpsBinding, MobError> {
        let bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        bindings.active.get(member_key).cloned().ok_or_else(|| {
            if let MemberOpsKey::Session(child) = member_key
                && let Some(waiting) = bindings.awaiting_owner.get(child)
            {
                return MobError::LifecycleOperationPending {
                    intent: format!("operation_owner_registration_rebuild:{}", waiting.owner),
                };
            }
            MobError::Internal(format!(
                "mob ops adapter cannot {operation} for member '{member_key:?}': missing generated owner operation binding"
            ))
        })
    }

    fn clear_member_binding(&self, member_key: &MemberOpsKey) -> Result<(), MobError> {
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if bindings
            .active
            .get(member_key)
            .is_some_and(|binding| binding.provision_claim.is_some())
        {
            return Err(MobError::Internal(format!(
                "cannot clear member binding '{member_key:?}' while an exact provision claim is armed"
            )));
        }
        bindings.active.remove(member_key);
        Ok(())
    }

    /// Remove the one live endpoint binding for an exact placed operation.
    /// The carrier tuple, not an endpoint rediscovery, authorizes removal.
    /// No binding is restart-idempotent; duplicate exact-id bindings or tuple
    /// drift fail closed so cleanup cannot silently detach another member.
    pub(crate) fn clear_placed_member_binding_exact(
        &self,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let exact_keys = bindings
            .active
            .iter()
            .filter(|(_, binding)| binding.exact_operation_id.as_ref() == Some(operation_id))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        match exact_keys.as_slice() {
            [] => Ok(()),
            [key] => {
                let binding = bindings.active.get(key).ok_or_else(|| {
                    MobError::Internal(format!(
                        "exact placed operation '{operation_id}' binding disappeared during cleanup"
                    ))
                })?;
                if &binding.owner_bridge_session_id != operation_owner_session_id
                    || binding.display_name.as_deref() != Some(display_name)
                {
                    return Err(MobError::Internal(format!(
                        "exact placed operation '{operation_id}' binding conflicts with its carrier owner/display tuple"
                    )));
                }
                bindings.active.remove(key);
                Ok(())
            }
            _ => Err(MobError::Internal(format!(
                "exact placed operation '{operation_id}' has duplicate live member bindings"
            ))),
        }
    }

    pub(crate) fn clear_generic_member_binding_exact(
        &self,
        member_ref: &MemberRef,
        operation_owner_session_id: &SessionId,
        display_name: &str,
        operation_source: &OperationSource,
        operation_id: &OperationId,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "clear generic reservation for")?;
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(binding) = bindings.active.get(&member_key) else {
            return Ok(());
        };
        if binding.exact_operation_id.as_ref() != Some(operation_id)
            || &binding.owner_bridge_session_id != operation_owner_session_id
            || binding.display_name.as_deref() != Some(display_name)
            || &binding.operation_source != operation_source
        {
            return Err(MobError::Internal(format!(
                "generic member reservation '{member_key:?}' conflicts with cleanup authority"
            )));
        }
        bindings.active.remove(&member_key);
        Ok(())
    }

    /// Resolve the live canonical mob-child lifecycle operation for a session.
    ///
    /// This is intentionally stricter than "latest operation for session":
    /// callers that need to mutate or re-bind active member lifecycle truth
    /// must never silently reuse a terminal operation snapshot.
    pub(crate) async fn active_operation_id_for_session(
        &self,
        session_id: &SessionId,
    ) -> Option<OperationId> {
        self.active_operation_id_for_key(&MemberOpsKey::Session(session_id.clone()))
            .await
    }

    pub(crate) async fn active_operation_id_for_member(
        &self,
        member_ref: &MemberRef,
    ) -> Option<OperationId> {
        let member_key = MemberOpsKey::from_member_ref(member_ref)?;
        self.active_operation_id_for_key(&member_key).await
    }

    async fn active_operation_id_for_key(&self, member_key: &MemberOpsKey) -> Option<OperationId> {
        let binding = self.binding_for_key(member_key)?;
        let snapshots = match Self::matching_operations_for_binding(member_key, &binding) {
            Ok(snapshots) => snapshots,
            Err(error) => {
                tracing::error!(
                    member_key = ?member_key,
                    error = %error,
                    "mob ops adapter failed to project operations through generated authority",
                );
                return None;
            }
        };
        let active_ids = Self::active_operation_ids(&snapshots);
        match active_ids.len() {
            1 => {
                let operation_id = active_ids[0].clone();
                if let Err(error) = self.ensure_running_before_live_update(
                    member_key,
                    &operation_id,
                    "resolve active operation",
                ) {
                    tracing::error!(
                        member_key = ?member_key,
                        operation_id = %operation_id,
                        error = %error,
                        "mob ops adapter failed to canonicalize active operation before returning it",
                    );
                    return None;
                }
                Some(operation_id)
            }
            0 => None,
            _ => {
                tracing::error!(
                    member_key = ?member_key,
                    operation_ids = %Self::format_operation_ids(&active_ids),
                    "mob ops adapter found ambiguous active mob child operations; refusing to pick one",
                );
                None
            }
        }
    }

    fn require_member_key(
        member_ref: &MemberRef,
        operation: &str,
    ) -> Result<MemberOpsKey, MobError> {
        MemberOpsKey::from_member_ref(member_ref).ok_or_else(|| {
            MobError::Internal(format!(
                "mob ops adapter cannot {operation} member without canonical lifecycle key: {member_ref:?}",
            ))
        })
    }

    fn matching_operations_for_key(
        &self,
        member_key: &MemberOpsKey,
    ) -> Result<Vec<OperationLifecycleSnapshot>, MobError> {
        let Some(binding) = self.binding_for_key(member_key) else {
            return Ok(Vec::new());
        };
        Self::matching_operations_for_binding(member_key, &binding)
    }

    fn snapshot_matches_binding(
        binding: &MemberOpsBinding,
        snapshot: &OperationLifecycleSnapshot,
    ) -> bool {
        snapshot.kind == OperationKind::MobMemberChild
            && binding.exact_operation_id.as_ref().map_or_else(
                || snapshot.operation_source.as_ref() == Some(&binding.operation_source),
                |operation_id| &snapshot.id == operation_id,
            )
    }

    fn matching_operations_for_binding(
        _member_key: &MemberOpsKey,
        binding: &MemberOpsBinding,
    ) -> Result<Vec<OperationLifecycleSnapshot>, MobError> {
        Ok(binding
            .registry
            .list_operations()
            .map_err(|error| MobError::Internal(error.to_string()))?
            .into_iter()
            .filter(|snapshot| Self::snapshot_matches_binding(binding, snapshot))
            .collect())
    }

    fn require_operation_for_binding(
        member_key: &MemberOpsKey,
        binding: &MemberOpsBinding,
        operation_id: &OperationId,
        operation: &str,
    ) -> Result<OperationLifecycleSnapshot, MobError> {
        let Some(snapshot) = binding
            .registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
        else {
            return Err(MobError::Internal(format!(
                "mob ops adapter cannot {operation}: operation '{operation_id}' not found",
            )));
        };
        if !Self::snapshot_matches_binding(binding, &snapshot) {
            return Err(MobError::Internal(format!(
                "mob ops adapter cannot {operation} for member '{member_key:?}': operation '{operation_id}' is not owned by generated operation source authority"
            )));
        }
        Ok(snapshot)
    }

    fn newest_operation_snapshot(
        snapshots: &[OperationLifecycleSnapshot],
    ) -> Option<&OperationLifecycleSnapshot> {
        snapshots.iter().max_by(|lhs, rhs| {
            lhs.created_at_ms
                .cmp(&rhs.created_at_ms)
                .then_with(|| lhs.id.0.cmp(&rhs.id.0))
        })
    }

    fn snapshot_is_terminal(snapshot: &OperationLifecycleSnapshot) -> bool {
        snapshot.terminal
    }

    fn active_operation_ids(snapshots: &[OperationLifecycleSnapshot]) -> Vec<OperationId> {
        let mut active_ids = Vec::new();
        for snapshot in snapshots {
            if !Self::snapshot_is_terminal(snapshot) {
                active_ids.push(snapshot.id.clone());
            }
        }
        active_ids
    }

    /// The typed refusal of a registry error that says the registry's owner
    /// is retired ([`MobError::MemberOperationOwnerEnded`]); `None` for
    /// every other registry error, which stays the internal error it was.
    /// Decided from the registry's typed answer, never from an error's text.
    fn owner_retired_refusal(error: &OpsLifecycleError) -> Option<MobError> {
        match error {
            OpsLifecycleError::OwnerRetired => Some(MobError::MemberOperationOwnerEnded),
            _ => None,
        }
    }

    fn invalid_transition_is_idempotent(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        action: OperationLifecycleAction,
        error: &OpsLifecycleError,
    ) -> Result<bool, MobError> {
        Self::invalid_transition_is_idempotent_dyn(registry.as_ref(), action, error)
    }

    fn invalid_transition_is_idempotent_dyn(
        registry: &dyn OpsLifecycleRegistry,
        action: OperationLifecycleAction,
        error: &OpsLifecycleError,
    ) -> Result<bool, MobError> {
        match error {
            OpsLifecycleError::InvalidTransition { id, .. } => registry
                .classify_operation_transition_idempotence(id, action)
                .map_err(|error| MobError::Internal(error.to_string())),
            _ => Ok(false),
        }
    }

    fn require_exact_existing_peer_handle(
        registry: &Arc<dyn OpsLifecycleRegistry>,
        operation_id: &OperationId,
        requested_peer_handle: &OperationPeerHandle,
    ) -> Result<(), MobError> {
        let snapshot = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "operation '{operation_id}' reported already peer-ready but has no lifecycle snapshot"
                ))
            })?;
        match snapshot.peer_handle {
            Some(existing) if &existing == requested_peer_handle => Ok(()),
            Some(existing) => Err(MobError::Internal(format!(
                "operation '{operation_id}' is already peer-ready with a different handle: existing={existing:?}, requested={requested_peer_handle:?}"
            ))),
            None => Err(MobError::Internal(format!(
                "operation '{operation_id}' reported already peer-ready without a persisted peer handle"
            ))),
        }
    }

    fn format_operation_ids(ids: &[OperationId]) -> String {
        ids.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(crate) fn operation_status_with_terminality(
        &self,
        session_id: &SessionId,
        operation_id: &OperationId,
    ) -> Result<Option<(OperationStatus, bool)>, MobError> {
        let Some(binding) = self.binding_for_key(&MemberOpsKey::Session(session_id.clone())) else {
            return Ok(None);
        };
        let Some(snapshot) = binding
            .registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .filter(|snapshot| Self::snapshot_matches_binding(&binding, snapshot))
        else {
            return Ok(None);
        };
        let terminal = binding
            .registry
            .classify_operation_terminality(operation_id, snapshot.status)
            .map_err(|error| MobError::Internal(error.to_string()))?;
        Ok(Some((snapshot.status, terminal)))
    }

    fn display_name_for_key(
        &self,
        member_key: &MemberOpsKey,
        operation: &str,
    ) -> Result<String, MobError> {
        let binding = self.require_binding_for_key(member_key, operation)?;
        Ok(binding
            .display_name
            .unwrap_or_else(|| member_key.fallback_display_name()))
    }

    fn registry_for_existing_binding(
        &self,
        member_key: &MemberOpsKey,
        operation: &str,
    ) -> Result<Arc<dyn OpsLifecycleRegistry>, MobError> {
        Ok(self
            .require_binding_for_key(member_key, operation)?
            .registry)
    }

    async fn resolve_or_register_active_operation_id_for_key(
        &self,
        member_key: &MemberOpsKey,
        operation: &str,
        display_name: &str,
    ) -> Result<OperationId, MobError> {
        let binding = self.require_binding_for_key(member_key, operation)?;
        let snapshots = Self::matching_operations_for_binding(member_key, &binding)?;
        let active_ids = Self::active_operation_ids(&snapshots);
        match active_ids.len() {
            1 => Ok(active_ids[0].clone()),
            0 => {
                self.ensure_operation_for_key(member_key, display_name)
                    .await
            }
            _ => Err(MobError::Internal(format!(
                "mob ops adapter cannot {operation} for member '{member_key:?}': multiple active mob child operations [{}]",
                Self::format_operation_ids(&active_ids),
            ))),
        }
    }

    async fn ensure_operation_for_key(
        &self,
        member_key: &MemberOpsKey,
        display_name: &str,
    ) -> Result<OperationId, MobError> {
        let binding = self.require_binding_for_key(member_key, "register operation")?;
        if let Some(exact_operation_id) = binding.exact_operation_id.as_ref() {
            let snapshot = binding
                .registry
                .snapshot(exact_operation_id)
                .map_err(|error| MobError::Internal(error.to_string()))?
                .ok_or_else(|| {
                    MobError::Internal(format!(
                        "exact placed provision operation '{exact_operation_id}' is not registered"
                    ))
                })?;
            if snapshot.kind != OperationKind::MobMemberChild
                || snapshot.owner_session_id != binding.owner_bridge_session_id
                || snapshot.source_label != "mob_member"
                || binding
                    .display_name
                    .as_ref()
                    .is_some_and(|display_name| &snapshot.display_name != display_name)
                || snapshot.terminal
                || !snapshot.expect_peer_channel
                || snapshot
                    .operation_source
                    .as_ref()
                    .is_some_and(|source| source != &binding.operation_source)
                || snapshot.child_session_id != member_key.child_session_id()
            {
                return Err(MobError::Internal(format!(
                    "exact placed provision operation '{exact_operation_id}' conflicts with its member binding"
                )));
            }
            let conflicting = binding
                .registry
                .list_operations()
                .map_err(|error| MobError::Internal(error.to_string()))?
                .into_iter()
                .filter(|candidate| {
                    &candidate.id != exact_operation_id
                        && !candidate.terminal
                        && candidate.kind == OperationKind::MobMemberChild
                        && candidate.operation_source.as_ref() == Some(&binding.operation_source)
                })
                .map(|candidate| candidate.id)
                .collect::<Vec<_>>();
            if !conflicting.is_empty() {
                return Err(MobError::Internal(format!(
                    "exact placed provision operation '{exact_operation_id}' conflicts with active endpoint operations [{}]",
                    Self::format_operation_ids(&conflicting)
                )));
            }
            return Ok(exact_operation_id.clone());
        }
        let snapshots = Self::matching_operations_for_binding(member_key, &binding)?;
        let active_ids = Self::active_operation_ids(&snapshots);
        match active_ids.len() {
            1 => return Ok(active_ids[0].clone()),
            0 => {}
            _ => {
                return Err(MobError::Internal(format!(
                    "cannot provision member '{member_key:?}' with ambiguous active mob child operations [{}]",
                    Self::format_operation_ids(&active_ids)
                )));
            }
        }

        let operation_id = OperationId::new();
        let registry = binding.registry;
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: binding.owner_bridge_session_id,
                display_name: display_name.to_string(),
                source_label: "mob_member".to_string(),
                operation_source: Some(binding.operation_source.clone()),
                child_session_id: member_key.child_session_id(),
                expect_peer_channel: true,
            })
            // The registration of a new operation asks whether the owner is
            // still active. Every caller of this function meets a retired
            // registry's refusal here: the dispatch report of a member
            // whose operation in that registry is terminated, the
            // peer-ready report, and the provision functions.
            .map_err(|error| {
                Self::owner_retired_refusal(&error)
                    .unwrap_or_else(|| MobError::Internal(error.to_string()))
            })?;
        Ok(operation_id)
    }

    /// Register the canonical placed-member operation before any bridge send.
    /// `AlreadyRegistered` is accepted only when the exact id is the same
    /// non-terminal mob-child anchor in this owner registry.
    pub(crate) fn register_placed_provision_operation_exact(
        registry: &dyn OpsLifecycleRegistry,
        owner_session_id: SessionId,
        operation_id: OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let expected_owner_session_id = owner_session_id.clone();
        let spec = OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id,
            display_name: display_name.to_string(),
            source_label: "mob_member".to_string(),
            // The member endpoint does not exist until MaterializeMember ACK.
            // Exact-id binding below replaces endpoint-source discovery.
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: true,
        };
        match registry.register_operation(spec) {
            Ok(()) => Ok(()),
            Err(OpsLifecycleError::AlreadyRegistered(_)) => {
                let snapshot = registry
                    .snapshot(&operation_id)
                    .map_err(|error| MobError::Internal(error.to_string()))?
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "placed provision operation '{operation_id}' reported AlreadyRegistered but has no snapshot"
                        ))
                    })?;
                if snapshot.kind != OperationKind::MobMemberChild
                    || snapshot.owner_session_id != expected_owner_session_id
                    || snapshot.display_name != display_name
                    || snapshot.source_label != "mob_member"
                    || snapshot.operation_source.is_some()
                    || snapshot.child_session_id.is_some()
                    || !snapshot.expect_peer_channel
                    || snapshot.status != OperationStatus::Provisioning
                    || snapshot.peer_ready
                    || snapshot.terminal
                {
                    return Err(MobError::Internal(format!(
                        "placed provision operation '{operation_id}' conflicts with an existing lifecycle anchor"
                    )));
                }
                Ok(())
            }
            Err(error) => Err(MobError::Internal(error.to_string())),
        }
    }

    /// Read-only Running postcondition for a committed placed operation.
    /// Exact-ID reconstruction is performed by
    /// `ensure_committed_placed_provision_operation_exact`; this helper is
    /// also used after ACK/binding to prove no endpoint-based substitution.
    pub(crate) fn verify_committed_placed_provision_operation_exact(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        Self::verify_committed_placed_provision_operation_exact_for_recovery(
            registry,
            operation_owner_session_id,
            operation_id,
            display_name,
            super::provisioner::PlacedOperationRecoveryExpectation::Active,
        )
    }

    fn verify_committed_placed_provision_operation_exact_for_recovery(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
        expectation: super::provisioner::PlacedOperationRecoveryExpectation,
    ) -> Result<(), MobError> {
        let snapshot = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "committed placed provision operation '{operation_id}' is missing"
                ))
            })?;
        if snapshot.kind != OperationKind::MobMemberChild
            || &snapshot.owner_session_id != operation_owner_session_id
            || snapshot.display_name != display_name
            || snapshot.source_label != "mob_member"
            || snapshot.operation_source.is_some()
            || snapshot.child_session_id.is_some()
            || !snapshot.expect_peer_channel
            || !match expectation {
                super::provisioner::PlacedOperationRecoveryExpectation::Active => {
                    snapshot.status == OperationStatus::Running
                }
                super::provisioner::PlacedOperationRecoveryExpectation::Retiring => matches!(
                    snapshot.status,
                    OperationStatus::Running | OperationStatus::Retiring
                ),
            }
            || snapshot.terminal
        {
            return Err(MobError::Internal(format!(
                "committed placed provision operation '{operation_id}' conflicts with its exact Running lifecycle anchor"
            )));
        }
        Ok(())
    }

    /// Reconstruct or resume the exact operation named by a Committed carrier.
    /// Nonterminal lifecycle rows are intentionally not durable across a true
    /// process restart, so absence is repaired by registering the SAME id and
    /// immutable owner/spec tuple, then starting it.  An exact Provisioning
    /// row is likewise started; exact Running is accepted.  Retiring,
    /// terminal, and tuple-conflicting rows fail closed.  This method never
    /// mints or discovers an id.
    pub(crate) fn ensure_committed_placed_provision_operation_exact(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        Self::ensure_committed_placed_provision_operation_exact_for_recovery(
            registry,
            operation_owner_session_id,
            operation_id,
            display_name,
            super::provisioner::PlacedOperationRecoveryExpectation::Active,
        )
    }

    pub(crate) fn ensure_committed_placed_provision_operation_exact_for_recovery(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
        expectation: super::provisioner::PlacedOperationRecoveryExpectation,
    ) -> Result<(), MobError> {
        let snapshot = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?;
        match snapshot {
            None => {
                Self::register_placed_provision_operation_exact(
                    registry,
                    operation_owner_session_id.clone(),
                    operation_id.clone(),
                    display_name,
                )?;
            }
            Some(snapshot) => {
                let exact_tuple = snapshot.kind == OperationKind::MobMemberChild
                    && &snapshot.owner_session_id == operation_owner_session_id
                    && snapshot.display_name == display_name
                    && snapshot.source_label == "mob_member"
                    && snapshot.operation_source.is_none()
                    && snapshot.child_session_id.is_none()
                    && snapshot.expect_peer_channel;
                if !exact_tuple || snapshot.terminal {
                    return Err(MobError::Internal(format!(
                        "committed placed provision operation '{operation_id}' conflicts with its exact lifecycle anchor"
                    )));
                }
                match snapshot.status {
                    OperationStatus::Running => {
                        return Self::verify_committed_placed_provision_operation_exact_for_recovery(
                            registry,
                            operation_owner_session_id,
                            operation_id,
                            display_name,
                            expectation,
                        );
                    }
                    OperationStatus::Retiring
                        if expectation
                            == super::provisioner::PlacedOperationRecoveryExpectation::Retiring =>
                    {
                        return Self::verify_committed_placed_provision_operation_exact_for_recovery(
                            registry,
                            operation_owner_session_id,
                            operation_id,
                            display_name,
                            expectation,
                        );
                    }
                    OperationStatus::Provisioning => {}
                    status => {
                        return Err(MobError::Internal(format!(
                            "committed placed provision operation '{operation_id}' has incompatible recovery status {status:?}"
                        )));
                    }
                }
            }
        }

        if let Err(start_error) = registry.provisioning_succeeded(operation_id) {
            // A same-id concurrent repair may have won the transition.  Only
            // the exact Running postcondition makes that error idempotent.
            if Self::verify_committed_placed_provision_operation_exact_for_recovery(
                registry,
                operation_owner_session_id,
                operation_id,
                display_name,
                expectation,
            )
            .is_err()
            {
                return Err(MobError::Internal(start_error.to_string()));
            }
        }
        Self::verify_committed_placed_provision_operation_exact_for_recovery(
            registry,
            operation_owner_session_id,
            operation_id,
            display_name,
            expectation,
        )
    }

    pub(crate) fn abort_placed_provision_operation_exact(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
        reason: Option<String>,
    ) -> Result<(), MobError> {
        let Some(snapshot) = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
        else {
            return Ok(());
        };
        if snapshot.kind != OperationKind::MobMemberChild
            || &snapshot.owner_session_id != operation_owner_session_id
            || snapshot.display_name != display_name
            || snapshot.source_label != "mob_member"
            || snapshot.operation_source.is_some()
            || snapshot.child_session_id.is_some()
            || !snapshot.expect_peer_channel
        {
            return Err(MobError::Internal(format!(
                "placed provision operation '{operation_id}' conflicts with its pre-dispatch anchor"
            )));
        }
        if snapshot.terminal {
            return if matches!(
                snapshot.status,
                OperationStatus::Aborted | OperationStatus::Cancelled | OperationStatus::Retired
            ) {
                Ok(())
            } else {
                Err(MobError::Internal(format!(
                    "placed provision operation '{operation_id}' has incompatible terminal Pending-cleanup status {:?}",
                    snapshot.status
                )))
            };
        }
        let (action, result) = match snapshot.status {
            OperationStatus::Provisioning => (
                OperationLifecycleAction::Abort,
                registry.abort_provisioning(operation_id, reason),
            ),
            OperationStatus::Running => (
                OperationLifecycleAction::Cancel,
                registry.cancel_operation(operation_id, reason),
            ),
            OperationStatus::Retiring => (
                OperationLifecycleAction::RetireCompleted,
                registry.mark_retired(operation_id),
            ),
            status => {
                return Err(MobError::Internal(format!(
                    "placed provision operation '{operation_id}' has non-terminal cleanup status {status:?}"
                )));
            }
        };
        match result {
            Ok(()) | Err(OpsLifecycleError::NotFound(_)) => {}
            Err(error) => {
                if !Self::invalid_transition_is_idempotent_dyn(registry, action, &error)? {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
        }
        let terminal = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "placed provision operation '{operation_id}' disappeared during Pending cleanup"
                ))
            })?;
        if terminal.kind != OperationKind::MobMemberChild
            || &terminal.owner_session_id != operation_owner_session_id
            || terminal.display_name != display_name
            || terminal.source_label != "mob_member"
            || terminal.operation_source.is_some()
            || terminal.child_session_id.is_some()
            || !terminal.expect_peer_channel
            || !terminal.terminal
            || !matches!(
                terminal.status,
                OperationStatus::Aborted | OperationStatus::Cancelled | OperationStatus::Retired
            )
        {
            return Err(MobError::Internal(format!(
                "placed provision operation '{operation_id}' did not reach an exact compatible Pending-cleanup terminal"
            )));
        }
        Ok(())
    }

    /// Close the exact lifecycle operation after a committed placed member's
    /// host release and durable terminal publication, before its carrier is
    /// deleted.  Missing is success across true restart (nonterminal rows are
    /// not durable); exact Running/Retiring is marked Retired; only exact
    /// Retired is terminal-idempotent.  Other terminals, Provisioning, and
    /// immutable tuple drift fail closed.  No operation is reconstructed or
    /// minted here.
    pub(crate) fn retire_committed_placed_provision_operation_exact(
        registry: &dyn OpsLifecycleRegistry,
        operation_owner_session_id: &SessionId,
        operation_id: &OperationId,
        display_name: &str,
    ) -> Result<(), MobError> {
        let exact_tuple = |snapshot: &OperationLifecycleSnapshot| {
            snapshot.kind == OperationKind::MobMemberChild
                && &snapshot.owner_session_id == operation_owner_session_id
                && snapshot.display_name == display_name
                && snapshot.source_label == "mob_member"
                && snapshot.operation_source.is_none()
                && snapshot.child_session_id.is_none()
                && snapshot.expect_peer_channel
        };
        let Some(snapshot) = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
        else {
            return Ok(());
        };
        if !exact_tuple(&snapshot) {
            return Err(MobError::Internal(format!(
                "committed placed provision operation '{operation_id}' conflicts with its retirement anchor"
            )));
        }
        if snapshot.terminal {
            return if snapshot.status == OperationStatus::Retired {
                Ok(())
            } else {
                Err(MobError::Internal(format!(
                    "committed placed provision operation '{operation_id}' has incompatible terminal retirement status {:?}",
                    snapshot.status
                )))
            };
        }
        if !matches!(
            snapshot.status,
            OperationStatus::Running | OperationStatus::Retiring
        ) {
            return Err(MobError::Internal(format!(
                "committed placed provision operation '{operation_id}' has incompatible retirement status {:?}",
                snapshot.status
            )));
        }
        if let Err(retire_error) = registry.mark_retired(operation_id) {
            let current = registry
                .snapshot(operation_id)
                .map_err(|error| MobError::Internal(error.to_string()))?;
            if !current.as_ref().is_some_and(|snapshot| {
                exact_tuple(snapshot) && snapshot.status == OperationStatus::Retired
            }) {
                return Err(MobError::Internal(retire_error.to_string()));
            }
        }
        let retired = registry
            .snapshot(operation_id)
            .map_err(|error| MobError::Internal(error.to_string()))?
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "committed placed provision operation '{operation_id}' disappeared while retiring"
                ))
            })?;
        if !exact_tuple(&retired) || retired.status != OperationStatus::Retired {
            return Err(MobError::Internal(format!(
                "committed placed provision operation '{operation_id}' did not reach an exact terminal retirement state"
            )));
        }
        Ok(())
    }

    pub(crate) async fn verify_running_placed_member_operation_exact(
        &self,
        member_ref: &MemberRef,
        operation_owner_session_id: &SessionId,
        display_name: &str,
        operation_id: &OperationId,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "verify exact placed operation for")?;
        let binding = self.require_binding_for_key(&member_key, "verify exact placed operation")?;
        if binding.exact_operation_id.as_ref() != Some(operation_id)
            || &binding.owner_bridge_session_id != operation_owner_session_id
            || binding.display_name.as_deref() != Some(display_name)
        {
            return Err(MobError::Internal(format!(
                "placed member binding does not own exact operation '{operation_id}'"
            )));
        }
        // Also detects another active operation claiming the same returned
        // endpoint.  The exact branch never registers a replacement.
        let resolved = self
            .ensure_operation_for_key(&member_key, display_name)
            .await?;
        if &resolved != operation_id {
            return Err(MobError::Internal(format!(
                "placed member binding resolved operation '{resolved}' but carrier requires '{operation_id}'"
            )));
        }
        Self::verify_committed_placed_provision_operation_exact(
            binding.registry.as_ref(),
            operation_owner_session_id,
            operation_id,
            display_name,
        )
    }

    pub(crate) async fn mark_member_provisioned(
        &self,
        session_id: &SessionId,
        display_name: &str,
    ) -> Result<OperationId, MobError> {
        let prepared = self
            .prepare_member_provision_operation(session_id, display_name)
            .await?;
        let committed = prepared.commit()?;
        committed.disarm()
    }

    /// Resolve or register the exact child operation while it is still in the
    /// non-serving materialization transaction. This deliberately stops at
    /// `Provisioning`: the transition to `Running` is committed synchronously
    /// at the executor-attachment linearization point.
    pub(crate) async fn prepare_member_provision_operation(
        &self,
        session_id: &SessionId,
        display_name: &str,
    ) -> Result<PreparedMemberProvisionOperation, MobError> {
        let member_key = MemberOpsKey::Session(session_id.clone());
        let binding = self.require_binding_for_key(&member_key, "prepare provision")?;
        let claim_id = uuid::Uuid::new_v4();
        {
            let mut bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = bindings.active.get_mut(&member_key).ok_or_else(|| {
                MobError::Internal(format!(
                    "mob provision binding for session '{session_id}' disappeared before exact claim"
                ))
            })?;
            if current.binding_id != binding.binding_id {
                return Err(MobError::Internal(format!(
                    "mob provision binding for session '{session_id}' changed before exact claim"
                )));
            }
            if current.provision_claim.is_some() {
                return Err(MobError::Internal(format!(
                    "mob provision binding for session '{session_id}' already has an in-flight exact operation claim"
                )));
            }
            current.provision_claim = Some(claim_id);
        }
        // Arm rollback before registry discovery/registration. Every `?`
        // below now drops an exact binding claim instead of leaking a
        // Provisioning operation or an unowned binding.
        let mut prepared = PreparedMemberProvisionOperation {
            member_bindings: Arc::clone(&self.member_bindings),
            member_key: member_key.clone(),
            binding_id: binding.binding_id,
            claim_id,
            registry: Arc::clone(&binding.registry),
            operation_id: None,
            display_name: display_name.to_string(),
            owns_provisioning: false,
            remove_binding_on_abort: binding.unpublished_attempt,
            armed: true,
        };
        let operation_id = match self
            .ensure_operation_for_key(&member_key, display_name)
            .await
        {
            Ok(operation_id) => operation_id,
            Err(error) => {
                return match prepared.abort("operation preparation failed before registration") {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(MobError::Internal(format!(
                        "{error}; exact operation binding cleanup also failed: {cleanup_error}"
                    ))),
                };
            }
        };
        prepared.operation_id = Some(operation_id.clone());
        let snapshot = match Self::require_operation_for_binding(
            &member_key,
            &binding,
            &operation_id,
            "prepare provision",
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return match prepared.abort("operation snapshot validation failed") {
                    Ok(()) => Err(error),
                    Err(cleanup_error) => Err(MobError::Internal(format!(
                        "{error}; exact operation rollback also failed: {cleanup_error}"
                    ))),
                };
            }
        };
        prepared.owns_provisioning = snapshot.status == OperationStatus::Provisioning;
        if snapshot.display_name != display_name
            || snapshot.terminal
            || !matches!(
                snapshot.status,
                OperationStatus::Provisioning | OperationStatus::Running
            )
        {
            let error = MobError::Internal(format!(
                "mob provision operation '{operation_id}' is not the exact nonterminal Provisioning/Running operation for session '{session_id}'"
            ));
            return match prepared.abort("operation tuple validation failed") {
                Ok(()) => Err(error),
                Err(cleanup_error) => Err(MobError::Internal(format!(
                    "{error}; exact operation rollback also failed: {cleanup_error}"
                ))),
            };
        }
        // A Running replay is established durable state, not an operation
        // this attempt may terminalize or remove on failure.
        if snapshot.status == OperationStatus::Running {
            prepared.remove_binding_on_abort = false;
        }
        Ok(prepared)
    }

    pub(crate) async fn mark_member_provisioned_for_member(
        &self,
        member_ref: &MemberRef,
        display_name: &str,
    ) -> Result<OperationId, MobError> {
        let member_key = Self::require_member_key(member_ref, "mark provisioned for")?;
        self.mark_member_provisioned_for_key(&member_key, display_name)
            .await
    }

    pub(crate) async fn mark_member_provisioned_for_member_exact(
        &self,
        member_ref: &MemberRef,
        display_name: &str,
        operation_id: &OperationId,
    ) -> Result<OperationId, MobError> {
        let member_key = Self::require_member_key(member_ref, "mark exact provisioned for")?;
        let binding = self.require_binding_for_key(&member_key, "mark exact provisioned")?;
        if binding.exact_operation_id.as_ref() != Some(operation_id) {
            return Err(MobError::Internal(format!(
                "mob ops adapter exact placed binding does not own operation '{operation_id}'"
            )));
        }
        let resolved = self
            .mark_member_provisioned_for_key(&member_key, display_name)
            .await?;
        if &resolved != operation_id {
            return Err(MobError::Internal(format!(
                "mob ops adapter resolved operation '{resolved}' but placed carrier requires '{operation_id}'"
            )));
        }
        Ok(resolved)
    }

    async fn mark_member_provisioned_for_key(
        &self,
        member_key: &MemberOpsKey,
        display_name: &str,
    ) -> Result<OperationId, MobError> {
        let operation_id = self
            .ensure_operation_for_key(member_key, display_name)
            .await?;
        let registry = self.registry_for_existing_binding(member_key, "mark provisioned")?;
        match registry.provisioning_succeeded(&operation_id) {
            Ok(()) => {}
            Err(error) => {
                if !Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::Start,
                    &error,
                )? {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
        }
        Ok(operation_id)
    }

    pub(crate) async fn report_member_progress(
        &self,
        member_ref: &MemberRef,
        message: impl Into<String>,
    ) -> Result<(), MobError> {
        tracing::debug!(
            member_ref = ?member_ref,
            "MobOpsAdapter::report_member_progress resolving member key"
        );
        let member_key = Self::require_member_key(member_ref, "report progress for")?;
        tracing::debug!(
            member_key = ?member_key,
            "MobOpsAdapter::report_member_progress resolving display name"
        );
        let display_name = self.display_name_for_key(&member_key, "report progress")?;
        tracing::debug!(
            member_key = ?member_key,
            display_name,
            "MobOpsAdapter::report_member_progress resolving active operation"
        );
        let operation_id = self
            .resolve_or_register_active_operation_id_for_key(
                &member_key,
                "report progress",
                &display_name,
            )
            .await?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress resolved active operation"
        );
        self.ensure_running_before_live_update(&member_key, &operation_id, "report progress")?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress operation running"
        );
        let registry = self.registry_for_existing_binding(&member_key, "report progress")?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress applying progress"
        );
        match registry.report_progress(
            &operation_id,
            OperationProgressUpdate {
                message: message.into(),
                percent: None,
            },
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::ProgressReported,
                    &error,
                )? {
                    Ok(())
                } else {
                    Err(Self::owner_retired_refusal(&error)
                        .unwrap_or_else(|| MobError::Internal(error.to_string())))
                }
            }
        }?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress applied progress"
        );
        Ok(())
    }

    pub(crate) fn report_member_progress_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        message: impl Into<String>,
    ) -> Result<(), MobError> {
        tracing::debug!(
            member_ref = ?member_ref,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress_for_operation resolving member key"
        );
        let member_key = Self::require_member_key(member_ref, "report progress for")?;
        let registry = self.registry_for_existing_binding(&member_key, "report progress")?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress_for_operation applying progress"
        );
        match registry.report_progress(
            operation_id,
            OperationProgressUpdate {
                message: message.into(),
                percent: None,
            },
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::ProgressReported,
                    &error,
                )? {
                    Ok(())
                } else {
                    Err(MobError::Internal(error.to_string()))
                }
            }
        }?;
        tracing::debug!(
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::report_member_progress_for_operation applied progress"
        );
        Ok(())
    }

    pub(crate) async fn mark_member_peer_ready(
        &self,
        member_ref: &MemberRef,
        peer_name: &str,
        trusted_peer: TrustedPeerDescriptor,
    ) -> Result<(), MobError> {
        tracing::debug!(
            peer_name,
            member_ref = ?member_ref,
            "MobOpsAdapter::mark_member_peer_ready resolving member key"
        );
        let member_key = Self::require_member_key(member_ref, "mark peer ready for")?;
        tracing::debug!(
            peer_name,
            member_key = ?member_key,
            "MobOpsAdapter::mark_member_peer_ready resolving active operation"
        );
        let operation_id = self
            .resolve_or_register_active_operation_id_for_key(
                &member_key,
                "mark peer ready",
                peer_name,
            )
            .await?;
        tracing::debug!(
            peer_name,
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::mark_member_peer_ready resolved active operation"
        );
        self.ensure_running_before_live_update(&member_key, &operation_id, "mark peer ready")?;
        tracing::debug!(
            peer_name,
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::mark_member_peer_ready operation running"
        );
        let registry = self.registry_for_existing_binding(&member_key, "mark peer ready")?;
        tracing::debug!(
            peer_name,
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::mark_member_peer_ready applying peer ready"
        );
        let requested_peer_handle = OperationPeerHandle {
            peer_name: meerkat_core::comms::PeerName::new(peer_name)
                .map_err(|e| MobError::Internal(format!("invalid peer name: {e}")))?,
            trusted_peer,
        };
        match registry.peer_ready(&operation_id, requested_peer_handle.clone()) {
            Ok(()) => Ok(()),
            Err(OpsLifecycleError::AlreadyPeerReady(_)) => {
                Self::require_exact_existing_peer_handle(
                    &registry,
                    &operation_id,
                    &requested_peer_handle,
                )
            }
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::PeerReady,
                    &error,
                )? {
                    Self::require_exact_existing_peer_handle(
                        &registry,
                        &operation_id,
                        &requested_peer_handle,
                    )
                } else {
                    Err(MobError::Internal(error.to_string()))
                }
            }
        }?;
        tracing::debug!(
            peer_name,
            member_key = ?member_key,
            operation_id = %operation_id,
            "MobOpsAdapter::mark_member_peer_ready applied peer ready"
        );
        Ok(())
    }

    pub(crate) fn mark_member_peer_ready_for_operation(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        peer_name: &str,
        trusted_peer: TrustedPeerDescriptor,
    ) -> Result<(), MobError> {
        tracing::debug!(
            peer_name,
            operation_id = %operation_id,
            member_ref = ?member_ref,
            "MobOpsAdapter::mark_member_peer_ready_for_operation resolving member key"
        );
        let member_key = Self::require_member_key(member_ref, "mark peer ready for")?;
        tracing::debug!(
            peer_name,
            operation_id = %operation_id,
            member_key = ?member_key,
            "MobOpsAdapter::mark_member_peer_ready_for_operation getting registry"
        );
        let registry = self.registry_for_existing_binding(&member_key, "mark peer ready")?;
        tracing::debug!(
            peer_name,
            operation_id = %operation_id,
            member_key = ?member_key,
            "MobOpsAdapter::mark_member_peer_ready_for_operation applying peer ready"
        );
        let requested_peer_handle = OperationPeerHandle {
            peer_name: meerkat_core::comms::PeerName::new(peer_name)
                .map_err(|e| MobError::Internal(format!("invalid peer name: {e}")))?,
            trusted_peer,
        };
        match registry.peer_ready(operation_id, requested_peer_handle.clone()) {
            Ok(()) => Ok(()),
            Err(OpsLifecycleError::AlreadyPeerReady(_)) => {
                Self::require_exact_existing_peer_handle(
                    &registry,
                    operation_id,
                    &requested_peer_handle,
                )
            }
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::PeerReady,
                    &error,
                )? {
                    Self::require_exact_existing_peer_handle(
                        &registry,
                        operation_id,
                        &requested_peer_handle,
                    )
                } else {
                    Err(MobError::Internal(error.to_string()))
                }
            }
        }?;
        tracing::debug!(
            peer_name,
            operation_id = %operation_id,
            member_key = ?member_key,
            "MobOpsAdapter::mark_member_peer_ready_for_operation applied peer ready"
        );
        Ok(())
    }

    pub(crate) async fn mark_member_retired(&self, member_ref: &MemberRef) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "mark retired for")?;
        let binding = self.require_binding_for_key(&member_key, "mark retired")?;
        let snapshots = Self::matching_operations_for_binding(&member_key, &binding)?;
        let active_ids = Self::active_operation_ids(&snapshots);
        let operation_id = match active_ids.len() {
            1 => active_ids[0].clone(),
            0 => {
                if let Some(latest) = Self::newest_operation_snapshot(&snapshots)
                    && Self::snapshot_is_terminal(latest)
                {
                    // A hard-cancel can terminalize the operation before the
                    // member retirement reaches this adapter. Retirement still
                    // owns release of the adapter-local binding; retaining it
                    // would reject the replacement registry incarnation for
                    // this same durable session.
                    self.clear_member_binding(&member_key)?;
                    return Ok(());
                }
                return Ok(());
            }
            _ => {
                return Err(MobError::Internal(format!(
                    "cannot retire member '{member_key:?}': multiple active mob child operations [{}]",
                    Self::format_operation_ids(&active_ids)
                )));
            }
        };
        if Self::operation_left_at_reload(&member_key, &binding, &operation_id)? {
            // The reload of the member's registration left its operation:
            // the registry the binding names is the replaced registration's
            // and takes no change, and the registration in its place does
            // not hold the operation. There is nothing to retire.
            // Retirement still owns release of the adapter-local binding,
            // which goes while it is still the binding read above.
            return self.remove_binding_as_copied(&member_key, &binding, || {
                format!(
                    "operation-registry binding for member '{member_key:?}' changed while its retirement let go of an operation left at a reload"
                )
            });
        }
        let registry = binding.registry;
        match registry.request_retire(&operation_id) {
            Ok(()) => {}
            Err(error) => {
                if !Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::RetireRequested,
                    &error,
                )? {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
        }
        let result = match registry.mark_retired(&operation_id) {
            Ok(()) => Ok(()),
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::RetireCompleted,
                    &error,
                )? {
                    Ok(())
                } else {
                    Err(MobError::Internal(error.to_string()))
                }
            }
        };
        if result.is_ok() {
            self.clear_member_binding(&member_key)?;
        }
        result
    }

    /// Terminalize only the exact session binding rebound to a recovered cold
    /// successor. The exact terminal operation remains bound as a
    /// retry-recognizable receipt until successor unregister succeeds.
    ///
    /// The bindings are not held while the operation is retired in its
    /// registry. The binding is validated and copied and the bindings are
    /// let go; once the exact operation is retired, the binding must still
    /// be as copied. A replacement or a provision claim that came in
    /// between is refused here, after the retirement of the exact operation
    /// the witness names, which stands.
    pub(crate) fn mark_recovered_session_binding_retired_exact(
        &self,
        child_session_id: &SessionId,
        expected: &ReloadRequiredSessionOpsBindingWitness,
        expected_registry: &Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let binding = {
            let bindings = self
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let binding = bindings.active.get(&member_key).ok_or_else(|| {
                MobError::Internal(format!(
                    "recovered operation-registry binding for session '{child_session_id}' disappeared before retirement"
                ))
            })?;
            if binding.binding_id != expected.binding_id
                || binding.owner_bridge_session_id != expected.owner_bridge_session_id
                || !Arc::ptr_eq(&binding.registry, expected_registry)
                || binding.display_name.is_some()
                || binding.operation_source
                    != OperationSource::session_child(child_session_id.clone())
                || binding.exact_operation_id.is_some()
            {
                return Err(MobError::Internal(format!(
                    "recovered operation-registry binding for session '{child_session_id}' changed before retirement"
                )));
            }
            if binding.provision_claim.is_some() {
                return Err(MobError::Internal(format!(
                    "recovered operation-registry binding for session '{child_session_id}' has an exact provision claim during retirement"
                )));
            }
            binding.clone()
        };
        let snapshots = Self::matching_operations_for_binding(&member_key, &binding)?;
        let exact = snapshots
            .iter()
            .find(|snapshot| snapshot.id == expected.operation_id)
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "recovered operation-registry binding for session '{child_session_id}' lost its exact operation receipt"
                ))
            })?;
        if snapshots.iter().any(|snapshot| {
            snapshot.id != expected.operation_id && !Self::snapshot_is_terminal(snapshot)
        }) {
            return Err(MobError::Internal(format!(
                "recovered operation-registry binding for session '{child_session_id}' gained a competing active operation"
            )));
        }
        if Self::snapshot_is_terminal(exact) {
            return Ok(());
        }
        let operation_id = expected.operation_id.clone();
        match binding.registry.request_retire(&operation_id) {
            Ok(()) => {}
            Err(error)
                if Self::invalid_transition_is_idempotent(
                    &binding.registry,
                    OperationLifecycleAction::RetireRequested,
                    &error,
                )? => {}
            Err(error) => return Err(MobError::Internal(error.to_string())),
        }
        match binding.registry.mark_retired(&operation_id) {
            Ok(()) => {}
            Err(error)
                if Self::invalid_transition_is_idempotent(
                    &binding.registry,
                    OperationLifecycleAction::RetireCompleted,
                    &error,
                )? => {}
            Err(error) => return Err(MobError::Internal(error.to_string())),
        }
        let still_as_copied = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(&member_key)
            .is_some_and(|current| current.is_as_copied(&binding));
        if !still_as_copied {
            return Err(MobError::Internal(format!(
                "recovered operation-registry binding for session '{child_session_id}' changed while its operation was retired"
            )));
        }
        Ok(())
    }

    /// Clear the exact recovered-op retirement receipt only after the cold
    /// successor has been unregistered. Absence, replacement, a provision
    /// claim, or a non-terminal/multiple operation fails closed.
    pub(crate) fn clear_recovered_session_binding_retired_receipt_exact(
        &self,
        child_session_id: &SessionId,
        expected: &ReloadRequiredSessionOpsBindingWitness,
        expected_registry: &Arc<dyn OpsLifecycleRegistry>,
    ) -> Result<(), MobError> {
        let member_key = MemberOpsKey::Session(child_session_id.clone());
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let binding = bindings.active.get(&member_key).ok_or_else(|| {
            MobError::Internal(format!(
                "recovered operation-retirement receipt for session '{child_session_id}' disappeared before unregister completion"
            ))
        })?;
        if binding.binding_id != expected.binding_id
            || binding.owner_bridge_session_id != expected.owner_bridge_session_id
            || !Arc::ptr_eq(&binding.registry, expected_registry)
            || binding.display_name.is_some()
            || binding.operation_source != OperationSource::session_child(child_session_id.clone())
            || binding.exact_operation_id.is_some()
            || binding.provision_claim.is_some()
        {
            return Err(MobError::Internal(format!(
                "recovered operation-retirement receipt for session '{child_session_id}' changed before unregister completion"
            )));
        }
        let snapshots = Self::matching_operations_for_binding(&member_key, binding)?;
        if snapshots
            .iter()
            .find(|snapshot| snapshot.id == expected.operation_id)
            .is_some_and(Self::snapshot_is_terminal)
            && snapshots.iter().all(|snapshot| {
                snapshot.id == expected.operation_id || Self::snapshot_is_terminal(snapshot)
            })
        {
            bindings.active.remove(&member_key);
            Ok(())
        } else {
            Err(MobError::Internal(format!(
                "recovered operation-retirement receipt for session '{child_session_id}' is not an exact terminal operation"
            )))
        }
    }

    /// Project retirement into an operation binding when this process owns
    /// one. Peer-only bindings are intentionally process-local; cold Mob
    /// replay can therefore have durable member authority without a volatile
    /// operation projection to terminalize.
    pub(crate) async fn mark_member_retired_if_bound(
        &self,
        member_ref: &MemberRef,
    ) -> Result<bool, MobError> {
        let member_key = Self::require_member_key(member_ref, "mark retired for")?;
        if self.binding_for_key(&member_key).is_none() {
            return Ok(false);
        }
        self.mark_member_retired(member_ref).await?;
        Ok(true)
    }

    /// Complete the ops-lifecycle half of an archive-confirmed retirement.
    ///
    /// A missing binding remains fail-closed for a fresh archive. It is
    /// idempotent only when the typed disposal authority proves either that
    /// the durable archive already held or that the host-owned runtime release
    /// already reached its stable terminal classification. In both cases an
    /// absent binding is the exact retry state produced after the prior ops
    /// retirement succeeded and cleared its binding.
    ///
    /// A binding that is present with an operation left at a reload
    /// ([`Self::operation_left_at_reload`]) is the third named case:
    /// [`Self::mark_member_retired`] clears it and retires nothing, because
    /// nothing continues the operation. That widens nothing for a missing
    /// binding.
    pub(crate) async fn mark_member_retired_after_disposal(
        &self,
        member_ref: &MemberRef,
        disposal: super::provisioner::MemberSessionDisposalVerdict,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "mark retired for")?;
        if matches!(
            disposal,
            super::provisioner::MemberSessionDisposalVerdict::AlreadyArchived
                | super::provisioner::MemberSessionDisposalVerdict::RuntimeReleasedOnlyHostOwned
        ) && self.binding_for_key(&member_key).is_none()
        {
            tracing::debug!(
                member_key = ?member_key,
                "archive and mob-child retirement already terminal; continuing final publication retry"
            );
            return Ok(());
        }
        self.mark_member_retired(member_ref).await
    }

    pub(crate) async fn abort_member_provision(
        &self,
        session_id: &SessionId,
        operation_id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), MobError> {
        self.abort_member_provision_for_key(
            &MemberOpsKey::Session(session_id.clone()),
            operation_id,
            reason,
        )
        .await
    }

    pub(crate) async fn abort_member_provision_for_member(
        &self,
        member_ref: &MemberRef,
        operation_id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), MobError> {
        let member_key = Self::require_member_key(member_ref, "abort provision for")?;
        self.abort_member_provision_for_key(&member_key, operation_id, reason)
            .await
    }

    async fn abort_member_provision_for_key(
        &self,
        member_key: &MemberOpsKey,
        operation_id: &OperationId,
        reason: Option<String>,
    ) -> Result<(), MobError> {
        let binding = self.require_binding_for_key(member_key, "abort provision")?;
        let registry = Arc::clone(&binding.registry);
        Self::require_operation_for_binding(member_key, &binding, operation_id, "abort provision")?;
        let result = match registry.abort_provisioning(operation_id, reason) {
            Ok(()) => Ok(()),
            Err(OpsLifecycleError::NotFound(_)) => Ok(()),
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::Abort,
                    &error,
                )? {
                    Ok(())
                } else {
                    Err(MobError::Internal(error.to_string()))
                }
            }
        };
        if result.is_ok() {
            self.clear_member_binding(member_key)?;
        }
        result
    }

    fn ensure_running_before_live_update(
        &self,
        member_key: &MemberOpsKey,
        operation_id: &OperationId,
        operation: &str,
    ) -> Result<(), MobError> {
        let binding = self.require_binding_for_key(member_key, operation)?;
        let registry = Arc::clone(&binding.registry);
        let snapshot =
            Self::require_operation_for_binding(member_key, &binding, operation_id, operation)?;
        if snapshot.status != OperationStatus::Provisioning {
            return Ok(());
        }

        match registry.provisioning_succeeded(operation_id) {
            Ok(()) => Ok(()),
            Err(error) => {
                if Self::invalid_transition_is_idempotent(
                    &registry,
                    OperationLifecycleAction::Start,
                    &error,
                )? {
                    Ok(())
                } else {
                    Err(Self::owner_retired_refusal(&error).unwrap_or_else(|| {
                        MobError::Internal(format!(
                            "mob ops adapter cannot {operation}: failed to canonicalize provisioning operation '{operation_id}' into running state: {error}",
                        ))
                    }))
                }
            }
        }
    }
}

#[cfg(feature = "runtime-adapter")]
impl PreparedSessionRegistryRebind {
    pub(crate) fn commit(mut self) {
        self.armed = false;
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for PreparedSessionRegistryRebind {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut bindings = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(current) = bindings.active.get_mut(&self.member_key)
            && current.binding_id == self.binding_id
            && current.provision_claim.is_none()
            && Arc::ptr_eq(&current.registry, &self.installed_registry)
        {
            current.registry = Arc::clone(&self.prior_registry);
        }
        self.armed = false;
    }
}

#[cfg(feature = "runtime-adapter")]
#[allow(clippy::too_many_arguments)]
fn rollback_exact_provision_operation(
    member_bindings: &Arc<Mutex<MemberBindings>>,
    member_key: &MemberOpsKey,
    binding_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    registry: &Arc<dyn OpsLifecycleRegistry>,
    operation_id: &OperationId,
    owns_provisioning: bool,
    remove_binding_on_abort: bool,
    reason: &str,
) -> Result<(), MobError> {
    if !exact_claim_still_bound(member_bindings, member_key, binding_id, claim_id) {
        return Err(MobError::Internal(format!(
            "operation rollback for '{operation_id}' lost its exact binding claim"
        )));
    }
    let snapshot = registry
        .snapshot(operation_id)
        .map_err(|error| MobError::Internal(error.to_string()))?;
    if let Some(snapshot) = snapshot
        && !snapshot.terminal
        && (owns_provisioning
            || (remove_binding_on_abort && snapshot.status == OperationStatus::Provisioning))
    {
        match snapshot.status {
            OperationStatus::Provisioning => {
                if let Err(error) =
                    registry.abort_provisioning(operation_id, Some(reason.to_string()))
                    && !MobOpsAdapter::invalid_transition_is_idempotent(
                        registry,
                        OperationLifecycleAction::Abort,
                        &error,
                    )?
                {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
            OperationStatus::Running | OperationStatus::Retiring => {
                if let Err(error) = registry.request_retire(operation_id)
                    && !MobOpsAdapter::invalid_transition_is_idempotent(
                        registry,
                        OperationLifecycleAction::RetireRequested,
                        &error,
                    )?
                {
                    return Err(MobError::Internal(error.to_string()));
                }
                if let Err(error) = registry.mark_retired(operation_id)
                    && !MobOpsAdapter::invalid_transition_is_idempotent(
                        registry,
                        OperationLifecycleAction::RetireCompleted,
                        &error,
                    )?
                {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
            _ => {
                return Err(MobError::Internal(format!(
                    "operation '{operation_id}' has incompatible rollback status {:?}",
                    snapshot.status
                )));
            }
        }
    }
    if !clear_exact_provision_claim(
        member_bindings,
        member_key,
        binding_id,
        claim_id,
        remove_binding_on_abort,
    ) {
        return Err(MobError::Internal(format!(
            "operation rollback for '{operation_id}' lost its exact binding claim during publication"
        )));
    }
    Ok(())
}

#[cfg(feature = "runtime-adapter")]
impl PreparedMemberProvisionOperation {
    pub(crate) fn operation_id(&self) -> &OperationId {
        self.operation_id.as_ref().unwrap_or_else(|| {
            unreachable!("published prepared operation is missing its operation id")
        })
    }

    pub(crate) fn commit(mut self) -> Result<CommittedMemberProvisionOperation, MobError> {
        let operation_id = self.operation_id.clone().ok_or_else(|| {
            MobError::Internal("prepared operation has no exact operation id".to_string())
        })?;
        if !exact_claim_still_bound(
            &self.member_bindings,
            &self.member_key,
            self.binding_id,
            self.claim_id,
        ) {
            return Err(MobError::Internal(format!(
                "prepared operation '{operation_id}' lost its exact binding claim before commit"
            )));
        }
        let binding = self
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .get(&self.member_key)
            .cloned()
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "prepared operation '{operation_id}' lost its binding before commit"
                ))
            })?;
        let snapshot = MobOpsAdapter::require_operation_for_binding(
            &self.member_key,
            &binding,
            &operation_id,
            "commit prepared provision",
        )?;
        if snapshot.display_name != self.display_name || snapshot.terminal {
            return Err(MobError::Internal(format!(
                "prepared operation '{operation_id}' lost its exact display/terminal tuple"
            )));
        }
        match snapshot.status {
            OperationStatus::Provisioning => {
                if let Err(error) = self.registry.provisioning_succeeded(&operation_id)
                    && !MobOpsAdapter::invalid_transition_is_idempotent(
                        &self.registry,
                        OperationLifecycleAction::Start,
                        &error,
                    )?
                {
                    return Err(MobError::Internal(error.to_string()));
                }
            }
            OperationStatus::Running => {}
            status => {
                return Err(MobError::Internal(format!(
                    "prepared operation '{operation_id}' has incompatible commit status {status:?}"
                )));
            }
        }
        self.armed = false;
        Ok(CommittedMemberProvisionOperation {
            member_bindings: Arc::clone(&self.member_bindings),
            member_key: self.member_key.clone(),
            binding_id: self.binding_id,
            claim_id: self.claim_id,
            registry: Arc::clone(&self.registry),
            operation_id,
            owns_provisioning: self.owns_provisioning,
            armed: true,
        })
    }

    pub(crate) fn abort(mut self, reason: &str) -> Result<(), MobError> {
        let result = match self.operation_id.as_ref() {
            Some(operation_id) => rollback_exact_provision_operation(
                &self.member_bindings,
                &self.member_key,
                self.binding_id,
                self.claim_id,
                &self.registry,
                operation_id,
                self.owns_provisioning,
                self.remove_binding_on_abort,
                reason,
            ),
            None => {
                if clear_exact_provision_claim(
                    &self.member_bindings,
                    &self.member_key,
                    self.binding_id,
                    self.claim_id,
                    self.remove_binding_on_abort,
                ) {
                    Ok(())
                } else {
                    Err(MobError::Internal(
                        "prepared operation lost its exact binding claim before abort".to_string(),
                    ))
                }
            }
        };
        if result.is_ok() {
            self.armed = false;
        }
        result
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for PreparedMemberProvisionOperation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let result = match self.operation_id.as_ref() {
            Some(operation_id) => rollback_exact_provision_operation(
                &self.member_bindings,
                &self.member_key,
                self.binding_id,
                self.claim_id,
                &self.registry,
                operation_id,
                self.owns_provisioning,
                self.remove_binding_on_abort,
                "prepared member provision was cancelled",
            ),
            None => {
                if clear_exact_provision_claim(
                    &self.member_bindings,
                    &self.member_key,
                    self.binding_id,
                    self.claim_id,
                    self.remove_binding_on_abort,
                ) {
                    Ok(())
                } else {
                    Err(MobError::Internal(
                        "prepared operation lost its exact binding claim during drop".to_string(),
                    ))
                }
            }
        };
        if let Err(error) = result {
            tracing::error!(operation_id = ?self.operation_id, %error, "drop-time prepared operation rollback failed");
        }
        self.armed = false;
    }
}

#[cfg(feature = "runtime-adapter")]
impl CommittedMemberProvisionOperation {
    pub(crate) fn disarm(mut self) -> Result<OperationId, MobError> {
        if !publish_exact_provision_claim(
            &self.member_bindings,
            &self.member_key,
            self.binding_id,
            self.claim_id,
        ) {
            return Err(MobError::Internal(format!(
                "committed operation '{}' lost its exact binding claim before receipt publication",
                self.operation_id
            )));
        }
        self.armed = false;
        Ok(self.operation_id.clone())
    }

    pub(crate) fn abort(mut self, reason: &str) -> Result<(), MobError> {
        let result = rollback_exact_provision_operation(
            &self.member_bindings,
            &self.member_key,
            self.binding_id,
            self.claim_id,
            &self.registry,
            &self.operation_id,
            self.owns_provisioning,
            self.owns_provisioning,
            reason,
        );
        if result.is_ok() {
            self.armed = false;
        }
        result
    }
}

#[cfg(feature = "runtime-adapter")]
impl Drop for CommittedMemberProvisionOperation {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Err(error) = rollback_exact_provision_operation(
            &self.member_bindings,
            &self.member_key,
            self.binding_id,
            self.claim_id,
            &self.registry,
            &self.operation_id,
            self.owns_provisioning,
            self.owns_provisioning,
            "committed member provision was not published",
        ) {
            tracing::error!(operation_id = %self.operation_id, %error, "drop-time committed operation rollback failed");
        }
        self.armed = false;
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod binding_change_rows;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod registry_wait_rows;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::comms::{PeerAddress, PeerId, TrustedPeerDescriptor};
    use meerkat_core::ops_lifecycle::OperationStatus;
    use meerkat_runtime::RuntimeOpsLifecycleRegistry;

    #[tokio::test]
    async fn session_registry_binding_rejects_incarnation_overwrite() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let owner_session_id = SessionId::new();
        let first = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let replacement = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id.clone(),
                Arc::clone(&first) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind first registry incarnation");

        let error = adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id,
                Arc::clone(&replacement) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("different registry must not overwrite the exact binding");
        assert!(error.to_string().contains("different operation-registry"));

        let operation_id = adapter
            .mark_member_provisioned(&session_id, "mob/member/exact-binding")
            .await
            .expect("original binding remains usable");
        assert!(first.snapshot(&operation_id).unwrap().is_some());
        assert!(replacement.snapshot(&operation_id).unwrap().is_none());
    }

    /// The sessions that report to an owner are the ones bound under it from
    /// an owner context: a session bound under itself reports to nobody
    /// else, and an owner's children do not report to each other.
    #[test]
    fn the_sessions_reporting_to_an_owner_are_the_ones_bound_under_it() {
        let adapter = MobOpsAdapter::new();
        let owner = SessionId::new();
        let child = SessionId::new();
        let own = SessionId::new();
        for (session, bound_under) in [(&child, &owner), (&own, &own)] {
            adapter
                .bind_session_registry(
                    session.clone(),
                    bound_under.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("bind the session's registry");
        }

        assert_eq!(adapter.sessions_reporting_to(&owner), vec![child.clone()]);
        assert!(adapter.sessions_reporting_to(&own).is_empty());
        assert!(adapter.sessions_reporting_to(&child).is_empty());
    }

    /// A published binding installed from a coordinator's spawn-time owner
    /// context (owner != member session) plus its provisioned operation in
    /// the coordinator's registry.
    async fn published_owner_context_binding(
        adapter: &MobOpsAdapter,
    ) -> (
        SessionId,
        SessionId,
        Arc<RuntimeOpsLifecycleRegistry>,
        OperationId,
    ) {
        let child = SessionId::new();
        let owner = SessionId::new();
        let owner_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                child.clone(),
                owner.clone(),
                Arc::clone(&owner_registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind coordinator owner context");
        let operation_id = adapter
            .mark_member_provisioned(&child, "mob/member/w")
            .await
            .expect("publish coordinator-owned operation");
        (child, owner, owner_registry, operation_id)
    }

    /// How long a row waits for an answer that must come at once.
    const ROW_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

    /// Run `asked` on a thread of its own and take its answer within the
    /// row's bound: `None` when it did not answer.
    fn answered_within_the_bound<R: Send + 'static>(
        asked: impl FnOnce() -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(asked());
        });
        rx.recv_timeout(ROW_BOUND).ok()
    }

    /// A session's operations registry waits for the durable write of one of
    /// its transitions (here the end of a background operation; the commit
    /// of a completed run does the same for the ends the run was told). Two
    /// things a mob does meanwhile are answered: the capture of the binding
    /// of a member that reports to that session, taken ahead of the member's
    /// retirement, which reads that registry, and the read of the sessions
    /// that report to it, which the mob's actor takes when it admits a
    /// retirement.
    #[tokio::test]
    async fn a_registry_that_waits_for_its_durable_write_stops_neither_the_binding_capture_nor_the_actors_read()
     {
        let adapter = Arc::new(MobOpsAdapter::new());
        let (child, owner, owner_registry, _) = published_owner_context_binding(&adapter).await;

        // The owner's persistence worker, answered by this row.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<
            meerkat_runtime::OpsLifecyclePersistenceRequest,
        >();
        owner_registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let (took_tx, took) = std::sync::mpsc::channel();
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                let _ = took_tx.send(());
                // An answer, or the row's end: the snapshot is written.
                let _ = answered.recv();
                request.complete(Ok(()));
            }
        });

        let background = OperationId::new();
        owner_registry
            .register_operation(OperationSpec {
                id: background.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: owner.clone(),
                display_name: "background".into(),
                source_label: "test".into(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the background operation registers");
        owner_registry
            .provisioning_succeeded(&background)
            .expect("the background operation starts");
        let ending = std::thread::spawn({
            let owner_registry = Arc::clone(&owner_registry);
            let background = background.clone();
            move || {
                owner_registry.complete_operation(
                    &background,
                    meerkat_core::ops_lifecycle::OperationResult {
                        id: background.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                )
            }
        });
        took.recv_timeout(ROW_BOUND)
            .expect("the persistence worker takes the end's snapshot");

        // The end waits for its durable write. The member's retirement
        // captures its binding, then the actor reads the owner's reporters.
        let captured = answered_within_the_bound({
            let adapter = Arc::clone(&adapter);
            let child = child.clone();
            move || {
                matches!(
                    adapter.capture_reload_required_session_binding_witness(&child),
                    Ok(ReloadRequiredSessionBindingCapture::Witnessed(_))
                )
            }
        });
        let reporters = answered_within_the_bound({
            let adapter = Arc::clone(&adapter);
            let owner = owner.clone();
            move || adapter.sessions_reporting_to(&owner)
        });

        let _ = answer.send(());
        ending
            .join()
            .expect("the ending thread")
            .expect("the end is durable");
        assert_eq!(
            (captured, reporters),
            (Some(true), Some(vec![child])),
            "while the owner's registry waited for its durable write: the capture of the member's binding (answered: {captured:?}) and the actor's read of the owner's reporters must both answer"
        );
    }

    /// An operations registry whose listing a row holds: every call goes to
    /// `inner`, and `list_operations` tells the row it was entered and
    /// answers only when the row lets it.
    struct HeldListing {
        inner: RuntimeOpsLifecycleRegistry,
        entered: std::sync::mpsc::Sender<()>,
        released: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl OpsLifecycleRegistry for HeldListing {
        fn register_operation(&self, spec: OperationSpec) -> Result<(), OpsLifecycleError> {
            self.inner.register_operation(spec)
        }
        fn provisioning_succeeded(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
            self.inner.provisioning_succeeded(id)
        }
        fn provisioning_failed(
            &self,
            id: &OperationId,
            error: String,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.provisioning_failed(id, error)
        }
        fn peer_ready(
            &self,
            id: &OperationId,
            peer: OperationPeerHandle,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.peer_ready(id, peer)
        }
        fn register_watcher(
            &self,
            id: &OperationId,
        ) -> Result<meerkat_core::ops_lifecycle::OperationCompletionWatch, OpsLifecycleError>
        {
            self.inner.register_watcher(id)
        }
        fn report_progress(
            &self,
            id: &OperationId,
            update: OperationProgressUpdate,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.report_progress(id, update)
        }
        fn complete_operation(
            &self,
            id: &OperationId,
            result: meerkat_core::ops_lifecycle::OperationResult,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.complete_operation(id, result)
        }
        fn fail_operation(&self, id: &OperationId, error: String) -> Result<(), OpsLifecycleError> {
            self.inner.fail_operation(id, error)
        }
        fn abort_provisioning(
            &self,
            id: &OperationId,
            reason: Option<String>,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.abort_provisioning(id, reason)
        }
        fn cancel_operation(
            &self,
            id: &OperationId,
            reason: Option<String>,
        ) -> Result<(), OpsLifecycleError> {
            self.inner.cancel_operation(id, reason)
        }
        fn owner_admission(&self) -> Result<OpsOwnerAdmission, OpsLifecycleError> {
            self.inner.owner_admission()
        }
        fn operation_left_at_owner_reload(
            &self,
            id: &OperationId,
        ) -> Result<bool, OpsLifecycleError> {
            self.inner.operation_left_at_owner_reload(id)
        }
        fn request_retire(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
            self.inner.request_retire(id)
        }
        fn mark_retired(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
            self.inner.mark_retired(id)
        }
        fn snapshot(
            &self,
            id: &OperationId,
        ) -> Result<Option<OperationLifecycleSnapshot>, OpsLifecycleError> {
            self.inner.snapshot(id)
        }
        fn list_operations(&self) -> Result<Vec<OperationLifecycleSnapshot>, OpsLifecycleError> {
            let _ = self.entered.send(());
            let _ = self
                .released
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv();
            self.inner.list_operations()
        }
        fn terminate_owner(&self, reason: String) -> Result<(), OpsLifecycleError> {
            self.inner.terminate_owner(reason)
        }
    }

    /// The capture of a session's binding ahead of its retirement reads the
    /// bound registry. Whatever that read waits for, the bindings are not
    /// held meanwhile: the read of the sessions that report to an owner,
    /// which the mob's actor takes, is answered while the capture's read of
    /// the registry is still in flight.
    #[test]
    fn the_binding_capture_does_not_hold_the_bindings_across_its_read_of_the_registry() {
        let adapter = Arc::new(MobOpsAdapter::new());
        let child = SessionId::new();
        let owner = SessionId::new();
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        adapter
            .bind_session_registry(
                child.clone(),
                owner.clone(),
                Arc::new(HeldListing {
                    inner: RuntimeOpsLifecycleRegistry::new(),
                    entered: entered_tx,
                    released: Mutex::new(released),
                }) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind the member under its owner");

        let capturing = std::thread::spawn({
            let adapter = Arc::clone(&adapter);
            let child = child.clone();
            move || {
                matches!(
                    adapter.capture_reload_required_session_binding_witness(&child),
                    Ok(ReloadRequiredSessionBindingCapture::OperationFree)
                )
            }
        });
        entered
            .recv_timeout(ROW_BOUND)
            .expect("the capture reads the bound registry");

        let reporters = answered_within_the_bound({
            let adapter = Arc::clone(&adapter);
            let owner = owner.clone();
            move || adapter.sessions_reporting_to(&owner)
        });

        // The registry answers the capture's read (also when the row fails).
        let _ = release.send(());
        assert!(
            capturing.join().expect("the capturing thread"),
            "a binding with no operation is captured as operation-free"
        );
        assert_eq!(
            reporters,
            Some(vec![child]),
            "the actor's read of the owner's reporters must answer while the capture's read of the registry is in flight"
        );
    }

    /// The capture taken ahead of a reload or a retirement says where the
    /// member's operation stands. A member seated under another session's
    /// owner context has its operation in that session's registry, and its
    /// witness names that session: a reload of the member's own runtime has
    /// nothing of it to preserve. A member bound under its own session has
    /// its operation in its own registry, and its witness names no owner.
    #[tokio::test]
    async fn the_reload_capture_tells_an_operation_in_another_sessions_registry_from_the_members_own()
     {
        let adapter = MobOpsAdapter::new();
        let (seated, owner, _owner_registry, seated_operation) =
            published_owner_context_binding(&adapter).await;
        let ReloadRequiredSessionBindingCapture::Witnessed(seated_witness) = adapter
            .capture_reload_required_session_binding_witness(&seated)
            .expect("the seated member's binding is captured")
        else {
            panic!("the seated member's binding holds its operation");
        };
        assert_eq!(seated_witness.operation_id(), &seated_operation);
        assert_eq!(
            seated_witness.parent_owner(&seated),
            Some(&owner),
            "the seated member's operation stands in the registry of the session it is seated under"
        );
        assert!(seated_witness.is_parent_owned(&seated));

        let own = SessionId::new();
        adapter
            .bind_session_registry(
                own.clone(),
                own.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind the member under its own session");
        let own_operation = adapter
            .mark_member_provisioned(&own, "mob/member/own")
            .await
            .expect("publish the member's own operation");
        let ReloadRequiredSessionBindingCapture::Witnessed(own_witness) = adapter
            .capture_reload_required_session_binding_witness(&own)
            .expect("the member's own binding is captured")
        else {
            panic!("the member's own binding holds its operation");
        };
        assert_eq!(own_witness.operation_id(), &own_operation);
        assert_eq!(
            own_witness.parent_owner(&own),
            None,
            "a member bound under its own session has its operation in its own registry"
        );
        assert!(!own_witness.is_parent_owned(&own));

        // A session binding with a placed display name is not the
        // adapter-generic shape. Under another owner too, its witness names
        // no owner: only a generic session binding is read as one installed
        // from a spawn-time owner context.
        let named = SessionId::new();
        let named_ref = MemberRef::Session {
            session_id: named.clone(),
        };
        adapter
            .bind_member_registry(
                &named_ref,
                SessionId::new(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
                "mob/member/named",
                OperationSource::session_child(named.clone()),
            )
            .expect("bind a session with a display name under another owner");
        let named_operation = adapter
            .mark_member_provisioned_for_member(&named_ref, "mob/member/named")
            .await
            .expect("publish the named binding's operation");
        let ReloadRequiredSessionBindingCapture::Witnessed(named_witness) = adapter
            .capture_reload_required_session_binding_witness(&named)
            .expect("the named binding is captured")
        else {
            panic!("the named binding holds its operation");
        };
        assert_eq!(named_witness.operation_id(), &named_operation);
        assert_eq!(
            named_witness.parent_owner(&named),
            None,
            "a binding that is not the generic session-child shape names no owner"
        );
        assert!(!named_witness.is_parent_owned(&named));
    }

    #[tokio::test]
    async fn reporter_waits_for_the_exact_owners_successor_or_its_own_new_binding() {
        for self_owned in [false, true] {
            let adapter = MobOpsAdapter::new();
            let (child, owner, old, _) = published_owner_context_binding(&adapter).await;
            let predecessor: Arc<dyn OpsLifecycleRegistry> = old;
            let successor: Arc<dyn OpsLifecycleRegistry> =
                Arc::new(RuntimeOpsLifecycleRegistry::new());
            let own: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
            adapter.set_aside_reporters_for_rebuild(&owner, &successor);
            let member = MemberRef::from_bridge_session_id(child.clone());
            adapter
                .report_member_progress(&member, "still current")
                .await
                .expect("wrong incarnation leaves reporter alone");
            adapter.set_aside_reporters_for_rebuild(&owner, &predecessor);
            assert_eq!(adapter.sessions_reporting_to(&owner), vec![child.clone()]);
            assert!(adapter.binding_registry_for_test(&child).is_none());
            assert!(matches!(
                adapter
                    .report_member_progress(&member, "while replacing")
                    .await,
                Err(MobError::LifecycleOperationPending { .. })
            ));
            if self_owned {
                adapter
                    .bind_session_registry(child.clone(), child.clone(), own.clone())
                    .expect("child rebound");
            }
            adapter
                .bind_session_registry(owner.clone(), owner.clone(), successor.clone())
                .expect("owner rebound");
            adapter.owner_registration_published(&owner, &successor);
            let registry = adapter
                .binding_registry_for_test(&child)
                .expect("reporter now bound");
            assert!(Arc::ptr_eq(
                &registry,
                if self_owned { &own } else { &successor }
            ));
            adapter
                .report_member_progress(&member, "after replacement")
                .await
                .expect("reporter served");
        }
    }

    #[tokio::test]
    async fn explicit_resume_restore_retains_published_owner_context_binding() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let before = adapter
            .capture_session_binding_witness(&child)
            .expect("owner-context binding witness");
        let own_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());

        let restored = adapter
            .restore_session_binding_for_explicit_resume(
                child.clone(),
                child.clone(),
                Arc::clone(&own_registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("published owner-context binding is retained");
        assert_eq!(
            restored,
            ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
                owner_bridge_session_id: owner,
            }
        );
        assert_eq!(
            adapter.capture_session_binding_witness(&child),
            Some(before),
            "the retained binding is the exact same incarnation"
        );

        adapter
            .mark_member_retired(&MemberRef::from_bridge_session_id(child.clone()))
            .await
            .expect("retire through the retained coordinator binding");
        let snapshot = owner_registry
            .snapshot(&operation_id)
            .unwrap()
            .expect("coordinator-owned operation");
        assert_eq!(snapshot.status, OperationStatus::Retired);
        assert!(
            own_registry.list_operations().unwrap().is_empty(),
            "the member's own registry never gains the operation"
        );
        assert!(!adapter.has_session_binding_for_test(&child));
    }

    #[tokio::test]
    async fn explicit_resume_restore_retains_owner_context_binding_with_terminal_operation() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        owner_registry
            .request_retire(&operation_id)
            .expect("coordinator requests retirement");
        owner_registry
            .mark_retired(&operation_id)
            .expect("coordinator terminalizes the child operation");
        let before = adapter
            .capture_session_binding_witness(&child)
            .expect("owner-context binding witness");

        let restored = adapter
            .restore_session_binding_for_explicit_resume(
                child.clone(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("owner-context binding is retained regardless of operation terminality");
        assert_eq!(
            restored,
            ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
                owner_bridge_session_id: owner,
            }
        );
        assert_eq!(
            adapter.capture_session_binding_witness(&child),
            Some(before)
        );
    }

    #[tokio::test]
    async fn explicit_resume_restore_rejects_unpublished_or_claimed_owner_context_binding() {
        let adapter = MobOpsAdapter::new();
        let unpublished = SessionId::new();
        adapter
            .bind_session_registry(
                unpublished.clone(),
                SessionId::new(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind unpublished owner context");
        let before = adapter.capture_session_binding_witness(&unpublished);
        let error = adapter
            .restore_session_binding_for_explicit_resume(
                unpublished.clone(),
                unpublished.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("an unpublished owner-context binding fails closed");
        assert!(error.to_string().contains("different operation-registry"));
        assert_eq!(
            adapter.capture_session_binding_witness(&unpublished),
            before
        );

        let (claimed, _, _, _) = published_owner_context_binding(&adapter).await;
        let prepared = adapter
            .prepare_member_provision_operation(&claimed, "mob/member/w")
            .await
            .expect("hold a live provision claim");
        let error = adapter
            .restore_session_binding_for_explicit_resume(
                claimed.clone(),
                claimed.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a claimed owner-context binding fails closed");
        assert!(error.to_string().contains("different operation-registry"));
        prepared
            .abort("test releases the claim")
            .expect("release claim");
    }

    #[test]
    fn explicit_resume_restore_rejects_self_owned_binding_with_other_registry() {
        let adapter = MobOpsAdapter::new();
        let child = SessionId::new();
        adapter
            .bind_session_registry(
                child.clone(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind self-owned registry A");
        let before = adapter.capture_session_binding_witness(&child);
        let error = adapter
            .restore_session_binding_for_explicit_resume(
                child.clone(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a stale self-owned registry incarnation fails closed");
        assert!(error.to_string().contains("different operation-registry"));
        assert_eq!(adapter.capture_session_binding_witness(&child), before);
    }

    #[test]
    fn explicit_resume_restore_establishes_then_recognizes_generated_binding() {
        let adapter = MobOpsAdapter::new();
        let child = SessionId::new();
        let registry: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        assert_eq!(
            adapter
                .restore_session_binding_for_explicit_resume(
                    child.clone(),
                    child.clone(),
                    Arc::clone(&registry),
                )
                .expect("absent binding is established"),
            ExplicitResumeSessionBindingRestore::EstablishedGenerated
        );
        let established = adapter.capture_session_binding_witness(&child);
        assert!(established.is_some());
        assert_eq!(
            adapter
                .restore_session_binding_for_explicit_resume(
                    child.clone(),
                    child.clone(),
                    Arc::clone(&registry),
                )
                .expect("identical generated binding is an exact retry"),
            ExplicitResumeSessionBindingRestore::GeneratedAlreadyCurrent
        );
        assert_eq!(adapter.capture_session_binding_witness(&child), established);
    }

    #[test]
    fn explicit_resume_restore_rejects_generated_owner_mismatch() {
        let adapter = MobOpsAdapter::new();
        let child = SessionId::new();
        let error = adapter
            .restore_session_binding_for_explicit_resume(
                child.clone(),
                SessionId::new(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a generated owner other than the member session is rejected");
        assert!(error.to_string().contains("not the member session"));
        assert!(!adapter.has_session_binding_for_test(&child));
    }

    #[tokio::test]
    async fn explicit_resume_release_retains_parent_owned_binding_and_clears_self_owned() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, _owner_registry, _operation_id) =
            published_owner_context_binding(&adapter).await;
        let parent_owned = adapter
            .capture_session_binding_witness(&child)
            .expect("parent-owned witness");
        assert_eq!(
            adapter
                .release_session_binding_for_explicit_resume(&child, Some(parent_owned.clone()))
                .expect("release parent-owned binding"),
            ExplicitResumeSessionBindingRelease::RetainedParentOwner {
                owner_bridge_session_id: owner,
            }
        );
        assert_eq!(
            adapter.capture_session_binding_witness(&child),
            Some(parent_owned),
            "the coordinator-owned binding outlives the member's attachment"
        );

        let self_owned = SessionId::new();
        adapter
            .bind_session_registry(
                self_owned.clone(),
                self_owned.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind self-owned registry");
        let witness = adapter.capture_session_binding_witness(&self_owned);
        assert_eq!(
            adapter
                .release_session_binding_for_explicit_resume(&self_owned, witness)
                .expect("release self-owned binding"),
            ExplicitResumeSessionBindingRelease::Cleared
        );
        assert!(!adapter.has_session_binding_for_test(&self_owned));
        assert_eq!(
            adapter
                .release_session_binding_for_explicit_resume(&self_owned, None)
                .expect("absent binding"),
            ExplicitResumeSessionBindingRelease::Absent
        );
    }

    #[tokio::test]
    async fn revival_keeps_live_parent_owner_binding_and_replays_its_operation() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let observed = adapter
            .capture_session_binding_witness(&child)
            .expect("parent-owned witness");
        let own_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());

        assert_eq!(
            adapter
                .bind_session_registry_for_revival(
                    child.clone(),
                    Some(&observed),
                    child.clone(),
                    Arc::clone(&own_registry) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("live parent owner context is kept"),
            RevivedSessionOpsBinding::RetainedParentOwner {
                owner_bridge_session_id: owner,
                operation_id: operation_id.clone(),
            }
        );
        assert_eq!(
            adapter.capture_session_binding_witness(&child),
            Some(observed),
            "the exact coordinator-owned binding is kept"
        );
        let replayed = adapter
            .mark_member_provisioned(&child, "mob/member/w")
            .await
            .expect("revival replays the coordinator's operation");
        assert_eq!(replayed, operation_id);
        assert_eq!(owner_registry.list_operations().unwrap().len(), 1);
        assert!(own_registry.list_operations().unwrap().is_empty());
    }

    #[tokio::test]
    async fn revival_self_owns_member_when_parent_operation_already_ended() {
        for owner_gone in [false, true] {
            let adapter = MobOpsAdapter::new();
            let (child, owner, owner_registry, operation_id) =
                published_owner_context_binding(&adapter).await;
            if owner_gone {
                owner_registry
                    .terminate_owner("coordinator unregistered".to_string())
                    .expect("owner registry terminates its operations");
            } else {
                owner_registry.request_retire(&operation_id).unwrap();
                owner_registry.mark_retired(&operation_id).unwrap();
            }
            let status = owner_registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .status;
            let observed = adapter.capture_session_binding_witness(&child);
            let own_registry: Arc<dyn OpsLifecycleRegistry> =
                Arc::new(RuntimeOpsLifecycleRegistry::new());

            assert_eq!(
                adapter
                    .bind_session_registry_for_revival(
                        child.clone(),
                        observed.as_ref(),
                        child.clone(),
                        Arc::clone(&own_registry),
                    )
                    .expect("ended owner context falls back to self-owned"),
                RevivedSessionOpsBinding::ParentOwnerEnded {
                    owner_bridge_session_id: owner,
                    terminalized_operation_id: None,
                },
                "owner_gone={owner_gone}"
            );
            assert!(
                adapter
                    .binding_registry_for_test(&child)
                    .is_some_and(|registry| Arc::ptr_eq(&registry, &own_registry)),
                "owner_gone={owner_gone}: the member is bound to its own registry"
            );
            let self_owned = adapter
                .mark_member_provisioned(&child, "mob/member/w")
                .await
                .expect("self-owned operation");
            assert_ne!(self_owned, operation_id);
            assert_eq!(
                own_registry
                    .snapshot(&self_owned)
                    .unwrap()
                    .unwrap()
                    .owner_session_id,
                child
            );
            let parent = owner_registry.list_operations().unwrap();
            assert_eq!(parent.len(), 1, "owner_gone={owner_gone}: {parent:?}");
            assert_eq!(parent[0].status, status, "owner_gone={owner_gone}");
        }
    }

    #[tokio::test]
    async fn revival_terminalizes_parent_operation_left_mid_retirement() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        owner_registry.request_retire(&operation_id).unwrap();
        let observed = adapter.capture_session_binding_witness(&child);
        let own_registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(RuntimeOpsLifecycleRegistry::new());

        assert_eq!(
            adapter
                .bind_session_registry_for_revival(
                    child.clone(),
                    observed.as_ref(),
                    child.clone(),
                    Arc::clone(&own_registry),
                )
                .expect("retiring parent operation is terminalized"),
            RevivedSessionOpsBinding::ParentOwnerEnded {
                owner_bridge_session_id: owner,
                terminalized_operation_id: Some(operation_id.clone()),
            }
        );
        let snapshot = owner_registry.snapshot(&operation_id).unwrap().unwrap();
        assert!(snapshot.terminal);
        assert_eq!(snapshot.status, OperationStatus::Retired);
        assert!(
            adapter
                .binding_registry_for_test(&child)
                .is_some_and(|registry| Arc::ptr_eq(&registry, &own_registry))
        );
    }

    #[tokio::test]
    async fn revival_rejects_ambiguous_or_unreplayable_parent_operations() {
        // (live status of the extra operation, retire the original first,
        // register the extra under another owner)
        for (extra_status, retire_original, foreign_owner) in [
            (OperationStatus::Running, false, false),
            (OperationStatus::Provisioning, true, false),
            (OperationStatus::Running, true, true),
            // Mid-retirement under ANOTHER owner: the witnessed owner never
            // owned it, so revival must not finish that retirement.
            (OperationStatus::Retiring, true, true),
        ] {
            let adapter = MobOpsAdapter::new();
            let (child, owner, owner_registry, operation_id) =
                published_owner_context_binding(&adapter).await;
            if retire_original {
                owner_registry.request_retire(&operation_id).unwrap();
                owner_registry.mark_retired(&operation_id).unwrap();
            }
            let extra = OperationId::new();
            owner_registry
                .register_operation(OperationSpec {
                    id: extra.clone(),
                    kind: OperationKind::MobMemberChild,
                    owner_session_id: if foreign_owner {
                        SessionId::new()
                    } else {
                        owner.clone()
                    },
                    display_name: "mob/member/w".to_string(),
                    source_label: "mob_member".to_string(),
                    operation_source: Some(OperationSource::session_child(child.clone())),
                    child_session_id: Some(child.clone()),
                    expect_peer_channel: true,
                })
                .unwrap();
            if matches!(
                extra_status,
                OperationStatus::Running | OperationStatus::Retiring
            ) {
                owner_registry.provisioning_succeeded(&extra).unwrap();
            }
            if extra_status == OperationStatus::Retiring {
                owner_registry.request_retire(&extra).unwrap();
            }
            let observed = adapter.capture_session_binding_witness(&child);

            adapter
                .bind_session_registry_for_revival(
                    child.clone(),
                    observed.as_ref(),
                    child.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect_err("an ambiguous or unreplayable parent operation fails closed");
            assert_eq!(
                adapter.capture_session_binding_witness(&child),
                observed,
                "{extra_status:?} foreign_owner={foreign_owner}: the binding is left untouched"
            );
            let extra_snapshot = owner_registry.snapshot(&extra).unwrap().unwrap();
            assert!(
                !extra_snapshot.terminal && extra_snapshot.status == extra_status,
                "{extra_status:?} foreign_owner={foreign_owner}: nothing is transitioned on the refusal path: {extra_snapshot:?}"
            );
        }
    }

    #[tokio::test]
    async fn revival_treats_sealed_owner_registry_as_ended_owner_context() {
        // A ReloadRequired discard seals the coordinator's registry without
        // terminal transitions; its recovered successor owns the operation.
        for leave_retiring in [false, true] {
            let adapter = MobOpsAdapter::new();
            let (child, owner, owner_registry, operation_id) =
                published_owner_context_binding(&adapter).await;
            if leave_retiring {
                owner_registry.request_retire(&operation_id).unwrap();
            }
            let status = owner_registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .status;
            owner_registry
                .seal_owner_for_reload_required_discard_for_test()
                .expect("seal the coordinator's registry");
            assert_eq!(
                owner_registry.owner_admission().unwrap(),
                OpsOwnerAdmission::Sealed
            );
            let observed = adapter.capture_session_binding_witness(&child);
            let own_registry: Arc<dyn OpsLifecycleRegistry> =
                Arc::new(RuntimeOpsLifecycleRegistry::new());

            assert_eq!(
                adapter
                    .bind_session_registry_for_revival(
                        child.clone(),
                        observed.as_ref(),
                        child.clone(),
                        Arc::clone(&own_registry),
                    )
                    .expect("a sealed owner registry is an ended owner context"),
                RevivedSessionOpsBinding::ParentOwnerEnded {
                    owner_bridge_session_id: owner,
                    terminalized_operation_id: None,
                },
                "leave_retiring={leave_retiring}"
            );
            let snapshot = owner_registry.snapshot(&operation_id).unwrap().unwrap();
            assert!(
                !snapshot.terminal && snapshot.status == status,
                "leave_retiring={leave_retiring}: the sealed registry's operation is neither continued nor mutated: {snapshot:?}"
            );
            assert!(
                adapter
                    .binding_registry_for_test(&child)
                    .is_some_and(|registry| Arc::ptr_eq(&registry, &own_registry)),
                "leave_retiring={leave_retiring}: the member is bound to its own registry"
            );
        }
    }

    #[tokio::test]
    async fn spawn_rollback_clears_parent_owned_binding_and_settles_its_operation() {
        let adapter = MobOpsAdapter::new();
        let (child, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let witness = adapter.capture_session_binding_witness(&child);
        assert_eq!(
            adapter
                .clear_session_binding_for_spawn_rollback(&child, witness, Some(&operation_id))
                .expect("spawn rollback releases the parent-owned binding"),
            SpawnRollbackSessionBindingRelease::ClearedParentOwner {
                owner_bridge_session_id: owner,
                settlement: ParentOperationSettlement::Terminalized(operation_id.clone()),
            }
        );
        assert!(!adapter.has_session_binding_for_test(&child));
        let snapshot = owner_registry.snapshot(&operation_id).unwrap().unwrap();
        assert!(snapshot.terminal, "{snapshot:?}");
        assert_eq!(snapshot.status, OperationStatus::Retired);
        // The session can now be bound strictly under another owner.
        adapter
            .bind_session_registry(
                child.clone(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("a later spawn binds the session under another owner");

        // A sealed coordinator registry is left to its successor.
        let (sealed_child, sealed_owner, sealed_registry, sealed_operation) =
            published_owner_context_binding(&adapter).await;
        sealed_registry
            .seal_owner_for_reload_required_discard_for_test()
            .unwrap();
        let witness = adapter.capture_session_binding_witness(&sealed_child);
        assert_eq!(
            adapter
                .clear_session_binding_for_spawn_rollback(
                    &sealed_child,
                    witness,
                    Some(&sealed_operation)
                )
                .expect("sealed owner registry"),
            SpawnRollbackSessionBindingRelease::ClearedParentOwner {
                owner_bridge_session_id: sealed_owner,
                settlement: ParentOperationSettlement::OwnerRegistryClosed(
                    OpsOwnerAdmission::Sealed
                ),
            }
        );
        assert!(!adapter.has_session_binding_for_test(&sealed_child));
        assert_eq!(
            sealed_registry
                .snapshot(&sealed_operation)
                .unwrap()
                .unwrap()
                .status,
            OperationStatus::Running
        );

        // An operation that is not this child's under the witnessed owner
        // fails closed and leaves the binding in place.
        let (foreign_child, _, foreign_registry, _) =
            published_owner_context_binding(&adapter).await;
        let foreign = OperationId::new();
        foreign_registry
            .register_operation(OperationSpec {
                id: foreign.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: SessionId::new(),
                display_name: "mob/member/other".to_string(),
                source_label: "mob_member".to_string(),
                operation_source: Some(OperationSource::session_child(foreign_child.clone())),
                child_session_id: Some(foreign_child.clone()),
                expect_peer_channel: true,
            })
            .unwrap();
        foreign_registry.provisioning_succeeded(&foreign).unwrap();
        let witness = adapter.capture_session_binding_witness(&foreign_child);
        adapter
            .clear_session_binding_for_spawn_rollback(
                &foreign_child,
                witness.clone(),
                Some(&foreign),
            )
            .expect_err("a foreign operation is never settled");
        assert_eq!(
            adapter.capture_session_binding_witness(&foreign_child),
            witness
        );
        assert!(
            !foreign_registry
                .snapshot(&foreign)
                .unwrap()
                .unwrap()
                .terminal
        );

        // Self-owned bindings are simply cleared.
        let self_owned = SessionId::new();
        adapter
            .bind_session_registry(
                self_owned.clone(),
                self_owned.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .unwrap();
        let witness = adapter.capture_session_binding_witness(&self_owned);
        assert_eq!(
            adapter
                .clear_session_binding_for_spawn_rollback(&self_owned, witness, None)
                .unwrap(),
            SpawnRollbackSessionBindingRelease::Cleared
        );
        assert_eq!(
            adapter
                .clear_session_binding_for_spawn_rollback(&self_owned, None, None)
                .unwrap(),
            SpawnRollbackSessionBindingRelease::Absent
        );
    }

    #[tokio::test]
    async fn repoint_moves_live_parent_owner_context_to_the_successor_session() {
        let adapter = MobOpsAdapter::new();
        let (superseded, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let successor = SessionId::new();

        let repointed = adapter
            .repoint_parent_owned_session_binding(&superseded, &successor)
            .expect("live owner context moves to the successor");
        let SessionRepointOpsBinding::TransferredParentOwner {
            owner_bridge_session_id,
            retired_operation_id,
            successor_operation_id,
        } = repointed
        else {
            panic!("expected a transfer, got {repointed:?}");
        };
        assert_eq!(owner_bridge_session_id, owner);
        assert_eq!(retired_operation_id, operation_id);
        let retired = owner_registry.snapshot(&operation_id).unwrap().unwrap();
        assert_eq!(retired.status, OperationStatus::Retired);
        let successor_operation = owner_registry
            .snapshot(&successor_operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(successor_operation.status, OperationStatus::Running);
        assert_eq!(successor_operation.owner_session_id, owner);
        assert_eq!(successor_operation.display_name, retired.display_name);
        assert_eq!(
            successor_operation.operation_source,
            Some(OperationSource::session_child(successor.clone()))
        );
        assert!(!adapter.has_session_binding_for_test(&superseded));

        // The successor's rebuild continues the coordinator's operation.
        let observed = adapter
            .capture_session_binding_witness(&successor)
            .expect("successor is bound under the coordinator");
        let own_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        assert_eq!(
            adapter
                .bind_session_registry_for_revival(
                    successor.clone(),
                    Some(&observed),
                    successor.clone(),
                    Arc::clone(&own_registry) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("the successor rebuild keeps the coordinator owner"),
            RevivedSessionOpsBinding::RetainedParentOwner {
                owner_bridge_session_id: owner.clone(),
                operation_id: successor_operation_id.clone(),
            }
        );
        assert_eq!(
            adapter
                .mark_member_provisioned(&successor, &retired.display_name)
                .await
                .expect("the rebuild replays the successor operation"),
            successor_operation_id
        );
        assert!(own_registry.list_operations().unwrap().is_empty());
        // The published successor binding is retained by the post-commit
        // owner-context restore instead of being re-owned.
        assert_eq!(
            adapter
                .restore_session_binding_for_explicit_resume(
                    successor.clone(),
                    successor.clone(),
                    Arc::clone(&own_registry) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("post-commit restore keeps the moved owner context"),
            ExplicitResumeSessionBindingRestore::RetainedOwnerContext {
                owner_bridge_session_id: owner,
            }
        );
    }

    #[tokio::test]
    async fn repoint_drops_superseded_binding_when_owner_context_ended_or_successor_bound() {
        // Ended owner context: the successor is left to its self-owned bind.
        let adapter = MobOpsAdapter::new();
        let (superseded, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        owner_registry.request_retire(&operation_id).unwrap();
        owner_registry.mark_retired(&operation_id).unwrap();
        let successor = SessionId::new();
        assert_eq!(
            adapter
                .repoint_parent_owned_session_binding(&superseded, &successor)
                .unwrap(),
            SessionRepointOpsBinding::ParentOwnerEnded {
                owner_bridge_session_id: owner,
                terminalized_operation_id: None,
            }
        );
        assert!(!adapter.has_session_binding_for_test(&superseded));
        assert!(!adapter.has_session_binding_for_test(&successor));
        assert_eq!(owner_registry.list_operations().unwrap().len(), 1);

        // Live owner context, but the successor already has its own binding:
        // it is never overwritten, the old operation is still settled.
        let (superseded, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let successor = SessionId::new();
        let successor_registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                successor.clone(),
                successor.clone(),
                Arc::clone(&successor_registry),
            )
            .unwrap();
        let successor_witness = adapter.capture_session_binding_witness(&successor);
        assert_eq!(
            adapter
                .repoint_parent_owned_session_binding(&superseded, &successor)
                .unwrap(),
            SessionRepointOpsBinding::SuccessorAlreadyBound {
                owner_bridge_session_id: owner,
                retired_operation_id: operation_id.clone(),
            }
        );
        assert_eq!(
            owner_registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .status,
            OperationStatus::Retired
        );
        assert!(!adapter.has_session_binding_for_test(&superseded));
        assert_eq!(
            adapter.capture_session_binding_witness(&successor),
            successor_witness
        );
        assert_eq!(owner_registry.list_operations().unwrap().len(), 1);

        // Ambiguous parent state fails closed and leaves everything as it was.
        let (superseded, owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        let extra = OperationId::new();
        owner_registry
            .register_operation(OperationSpec {
                id: extra.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: owner,
                display_name: "mob/member/w".to_string(),
                source_label: "mob_member".to_string(),
                operation_source: Some(OperationSource::session_child(superseded.clone())),
                child_session_id: Some(superseded.clone()),
                expect_peer_channel: true,
            })
            .unwrap();
        owner_registry.provisioning_succeeded(&extra).unwrap();
        let witness = adapter.capture_session_binding_witness(&superseded);
        let successor = SessionId::new();
        adapter
            .repoint_parent_owned_session_binding(&superseded, &successor)
            .expect_err("ambiguous parent operations fail closed");
        assert_eq!(
            adapter.capture_session_binding_witness(&superseded),
            witness
        );
        assert!(!adapter.has_session_binding_for_test(&successor));
        for id in [&operation_id, &extra] {
            assert_eq!(
                owner_registry.snapshot(id).unwrap().unwrap().status,
                OperationStatus::Running
            );
        }
        assert_eq!(
            adapter
                .repoint_parent_owned_session_binding(&SessionId::new(), &successor)
                .unwrap(),
            SessionRepointOpsBinding::NoRetainedBinding
        );
    }

    #[tokio::test]
    async fn revival_supersedes_self_owned_binding_and_fails_closed_on_drift() {
        let adapter = MobOpsAdapter::new();
        let child = SessionId::new();
        let stale: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(child.clone(), child.clone(), Arc::clone(&stale))
            .unwrap();
        let observed = adapter.capture_session_binding_witness(&child);
        let fresh: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
        assert_eq!(
            adapter
                .bind_session_registry_for_revival(
                    child.clone(),
                    observed.as_ref(),
                    child.clone(),
                    Arc::clone(&fresh),
                )
                .expect("self-owned binding is superseded"),
            RevivedSessionOpsBinding::Generated
        );
        assert!(
            adapter
                .binding_registry_for_test(&child)
                .is_some_and(|registry| Arc::ptr_eq(&registry, &fresh))
        );

        let appeared = adapter
            .bind_session_registry_for_revival(
                child.clone(),
                None,
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a binding that appeared after observation fails closed");
        assert!(
            appeared
                .to_string()
                .contains("appeared during a member revival")
        );
        let changed = adapter
            .bind_session_registry_for_revival(
                child.clone(),
                observed.as_ref(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a replaced binding fails closed");
        assert!(
            changed
                .to_string()
                .contains("changed during a member revival")
        );

        let (claimed, _, _, _) = published_owner_context_binding(&adapter).await;
        let claimed_witness = adapter.capture_session_binding_witness(&claimed);
        let prepared = adapter
            .prepare_member_provision_operation(&claimed, "mob/member/w")
            .await
            .expect("hold a live provision claim");
        let error = adapter
            .bind_session_registry_for_revival(
                claimed.clone(),
                claimed_witness.as_ref(),
                claimed.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect_err("a claimed binding fails closed");
        assert!(error.to_string().contains("exact provision claim"));
        prepared.abort("test releases the claim").unwrap();

        let unbound = SessionId::new();
        assert_eq!(
            adapter
                .bind_session_registry_for_revival(
                    unbound.clone(),
                    None,
                    unbound.clone(),
                    Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("absent binding is established"),
            RevivedSessionOpsBinding::Generated
        );
    }

    #[test]
    fn explicit_resume_ops_cleanup_cannot_remove_replacement_binding() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        // Self-owned: the binding's registry is the member's own and goes
        // away with its retired attachment.
        let owner_session_id = session_id.clone();
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind old registry incarnation");
        let old = adapter
            .capture_session_binding_witness(&session_id)
            .expect("capture old binding witness");
        adapter
            .release_session_binding_for_explicit_resume(&session_id, Some(old.clone()))
            .expect("clear exact old binding");

        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id,
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind replacement registry incarnation");
        let replacement = adapter
            .capture_session_binding_witness(&session_id)
            .expect("capture replacement binding witness");
        assert_ne!(replacement, old);

        let error = adapter
            .release_session_binding_for_explicit_resume(&session_id, Some(old))
            .expect_err("stale explicit-resume cleanup must not clear replacement binding");
        assert!(error.to_string().contains("changed during explicit-resume"));
        assert_eq!(
            adapter.capture_session_binding_witness(&session_id),
            Some(replacement),
            "replacement binding remains installed"
        );
    }

    #[tokio::test]
    async fn explicit_resume_ops_cleanup_cannot_remove_rebound_registry() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                SessionId::new(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind original registry");
        let operation_id = adapter
            .mark_member_provisioned(&session_id, "mob/member/rebound")
            .await
            .expect("publish operation");
        let old = adapter
            .capture_session_binding_witness(&session_id)
            .expect("capture retirement witness");
        let ReloadRequiredSessionBindingCapture::Witnessed(reload) = adapter
            .capture_reload_required_session_binding_witness(&session_id)
            .expect("capture reload witness")
        else {
            panic!("expected exact reload witness");
        };
        registry
            .request_retire(&operation_id)
            .expect("begin exact operation retirement");
        registry
            .mark_retired(&operation_id)
            .expect("retain terminal operation through ordinary cold recovery");
        let snapshot = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .expect("capture persisted operation");
        let successor = Arc::new(
            RuntimeOpsLifecycleRegistry::from_recovered(snapshot)
                .expect("recover successor registry"),
        );
        adapter
            .prepare_session_registry_rebind_after_reload_discard(
                &session_id,
                &reload,
                successor as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("rebind exact operation to successor registry")
            .commit();
        let rebound = adapter
            .capture_session_binding_witness(&session_id)
            .expect("capture rebound witness");
        assert_eq!(old.binding_id, rebound.binding_id);
        assert_ne!(old, rebound);
        adapter
            .release_session_binding_for_explicit_resume(&session_id, Some(old))
            .expect_err("old retirement cannot clear rebound registry");
        assert_eq!(
            adapter.capture_session_binding_witness(&session_id),
            Some(rebound)
        );
    }

    async fn reload_rebind_fixture() -> (
        Arc<MobOpsAdapter>,
        SessionId,
        ReloadRequiredSessionOpsBindingWitness,
        OperationSpec,
    ) {
        let adapter = Arc::new(MobOpsAdapter::new());
        let child = SessionId::new();
        adapter
            .bind_session_registry(
                child.clone(),
                child.clone(),
                Arc::new(RuntimeOpsLifecycleRegistry::new()),
            )
            .unwrap();
        let id = adapter
            .mark_member_provisioned(&child, "mob/member/reload")
            .await
            .unwrap();
        let ReloadRequiredSessionBindingCapture::Witnessed(witness) = adapter
            .capture_reload_required_session_binding_witness(&child)
            .unwrap()
        else {
            panic!("the binding must name the published operation");
        };
        let spec = OperationSpec {
            id,
            kind: OperationKind::MobMemberChild,
            owner_session_id: child.clone(),
            display_name: "mob/member/reload".into(),
            source_label: "mob_member".into(),
            operation_source: Some(OperationSource::session_child(child.clone())),
            child_session_id: Some(child.clone()),
            expect_peer_channel: true,
        };
        (adapter, child, witness, spec)
    }

    fn reload_successor(spec: OperationSpec) -> RuntimeOpsLifecycleRegistry {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let id = spec.id.clone();
        registry.register_operation(spec).unwrap();
        registry.provisioning_succeeded(&id).unwrap();
        registry
    }

    #[tokio::test]
    async fn reload_rebind_checks_kind_source_and_owner_even_when_the_id_matches() {
        let (adapter, child, witness, spec) = reload_rebind_fixture().await;
        let original = adapter.capture_session_binding_witness(&child).unwrap();
        let peer = SessionId::new();
        let cases = [
            OperationSpec {
                kind: OperationKind::BackgroundToolOp,
                ..spec.clone()
            },
            OperationSpec {
                operation_source: Some(OperationSource::session_child(peer.clone())),
                child_session_id: Some(peer.clone()),
                ..spec.clone()
            },
            OperationSpec {
                owner_session_id: peer,
                ..spec.clone()
            },
        ];
        for wrong in cases {
            let candidate = Arc::new(reload_successor(wrong.clone()));
            let outcome = adapter
                .prepare_session_registry_rebind_after_reload_discard(&child, &witness, candidate);
            assert!(
                outcome.is_err(),
                "accepted a different operation: {wrong:?}"
            );
            assert_eq!(
                adapter.capture_session_binding_witness(&child).as_ref(),
                Some(&original)
            );
        }

        let exact: Arc<dyn OpsLifecycleRegistry> = Arc::new(reload_successor(spec));
        adapter
            .prepare_session_registry_rebind_after_reload_discard(
                &child,
                &witness,
                Arc::clone(&exact),
            )
            .expect("an exact live successor may still replace the old registry")
            .commit();
        assert!(Arc::ptr_eq(
            &adapter.binding_registry_for_test(&child).unwrap(),
            &exact,
        ));
    }

    #[tokio::test]
    async fn reload_rebind_rechecks_the_binding_after_listing_the_successor() {
        let (adapter, child, witness, spec) = reload_rebind_fixture().await;
        let original = adapter.capture_session_binding_witness(&child).unwrap();
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let listing = Arc::new(HeldListing {
            inner: reload_successor(spec),
            entered: entered_tx,
            released: Mutex::new(released),
        });
        let preparing = std::thread::spawn({
            let adapter = Arc::clone(&adapter);
            let child = child.clone();
            move || {
                adapter
                    .prepare_session_registry_rebind_after_reload_discard(&child, &witness, listing)
                    .is_err()
            }
        });
        entered.recv_timeout(ROW_BOUND).expect("listing in flight");

        // A replacement may take the binding while the registry is busy.
        // On failure dropping the sender releases the waiting registry too.
        assert!(
            adapter.member_bindings.try_lock().is_ok(),
            "a registry read held all member bindings"
        );
        assert_eq!(
            adapter
                .release_session_binding_for_explicit_resume(&child, Some(original))
                .unwrap(),
            ExplicitResumeSessionBindingRelease::Cleared,
        );
        let replacement: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(child.clone(), child.clone(), Arc::clone(&replacement))
            .unwrap();
        release.send(()).unwrap();
        assert!(preparing.join().unwrap(), "the old witness must be refused");
        assert!(Arc::ptr_eq(
            &adapter.binding_registry_for_test(&child).unwrap(),
            &replacement,
        ));
    }

    #[tokio::test]
    async fn reload_rebind_rejects_replacement_and_claimed_binding() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let owner_session_id = session_id.clone();
        let old_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id.clone(),
                Arc::clone(&old_registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind old registry");
        adapter
            .mark_member_provisioned(&session_id, "mob/member/claimed")
            .await
            .expect("publish exact operation before reload witness capture");
        let ReloadRequiredSessionBindingCapture::Witnessed(stale) = adapter
            .capture_reload_required_session_binding_witness(&session_id)
            .expect("capture reload witness")
        else {
            panic!("expected pinned reload witness for bound operation");
        };
        let prepared = adapter
            .prepare_member_provision_operation(&session_id, "mob/member/claimed")
            .await
            .expect("claim exact operation");
        let replacement_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let claimed_error = adapter
            .prepare_session_registry_rebind_after_reload_discard(
                &session_id,
                &stale,
                Arc::clone(&replacement_registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .err()
            .expect("claimed binding must reject reload rebind");
        assert!(claimed_error.to_string().contains("exact provision claim"));
        drop(prepared);

        assert_eq!(
            adapter
                .release_session_binding_for_explicit_resume(
                    &session_id,
                    adapter.capture_session_binding_witness(&session_id),
                )
                .expect("clear exact old binding"),
            ExplicitResumeSessionBindingRelease::Cleared
        );
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id,
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind replacement incarnation");
        let replacement_error = adapter
            .prepare_session_registry_rebind_after_reload_discard(
                &session_id,
                &stale,
                replacement_registry as Arc<dyn OpsLifecycleRegistry>,
            )
            .err()
            .expect("stale witness must reject replacement incarnation");
        assert!(
            replacement_error
                .to_string()
                .contains("changed during durability-reload")
        );
    }

    #[tokio::test]
    async fn dropping_prepared_operation_aborts_only_its_exact_attempt() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let owner_session_id = SessionId::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind prepared attempt");
        let prepared = adapter
            .prepare_member_provision_operation(&session_id, "mob/member/cancelled")
            .await
            .expect("prepare exact operation");
        let operation_id = prepared.operation_id().clone();

        drop(prepared);

        let snapshot = registry
            .snapshot(&operation_id)
            .unwrap()
            .expect("cancelled operation remains as terminal history");
        assert!(snapshot.terminal);
        let replacement = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id,
                owner_session_id,
                replacement as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("exact cancelled binding was removed");
    }

    #[tokio::test]
    async fn dropping_committed_operation_before_receipt_terminalizes_it() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let owner_session_id = SessionId::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind committed attempt");
        let prepared = adapter
            .prepare_member_provision_operation(&session_id, "mob/member/unpublished")
            .await
            .expect("prepare exact operation");
        let operation_id = prepared.operation_id().clone();
        let committed = prepared.commit().expect("commit operation to running");

        drop(committed);

        let snapshot = registry
            .snapshot(&operation_id)
            .unwrap()
            .expect("unpublished operation remains as terminal history");
        assert!(snapshot.terminal);
    }

    #[tokio::test]
    async fn ops_registry_integration_red_ok_member_adapter_tracks_peer_ready_and_retire() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let session_id = SessionId::new();
        let member_ref = MemberRef::from_bridge_session_id(session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");

        let operation_id = adapter
            .mark_member_provisioned(&session_id, "mob-a/orchestrator/member-alpha")
            .await
            .expect("register member");
        adapter
            .report_member_progress(&member_ref, "turn dispatched")
            .await
            .expect("progress");
        adapter
            .mark_member_peer_ready(
                &member_ref,
                "mob-a/orchestrator/member-alpha",
                TrustedPeerDescriptor::test_only_unsigned(
                    "mob-a/orchestrator/member-alpha",
                    "00000000-0000-4000-8000-000000000002",
                    "inproc://member-alpha",
                )
                .expect("trusted peer"),
            )
            .await
            .expect("peer ready");

        let running_snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(running_snapshot.status, OperationStatus::Running);
        assert!(running_snapshot.peer_ready);
        assert_eq!(running_snapshot.progress_count, 1);

        adapter
            .mark_member_retired(&member_ref)
            .await
            .expect("retire member");

        let retired_snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(retired_snapshot.status, OperationStatus::Retired);
    }

    #[tokio::test]
    async fn retirement_releases_binding_after_operation_was_already_terminalized() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let session_id = SessionId::new();
        let member_ref = MemberRef::from_bridge_session_id(session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_bridge_session_id.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind original session registry");

        let operation_id = adapter
            .mark_member_provisioned(&session_id, "mob/member/hard-cancelled")
            .await
            .expect("register member operation");
        registry
            .cancel_operation(&operation_id, Some("runtime hard cancel".to_string()))
            .expect("terminalize operation before member retirement");

        adapter
            .mark_member_retired(&member_ref)
            .await
            .expect("retirement releases already-terminal binding");
        adapter
            .bind_session_registry(
                session_id,
                owner_bridge_session_id,
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("replacement session registry may bind");
    }

    #[tokio::test]
    async fn operation_peer_ready_retry_requires_the_exact_existing_handle() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let session_id = SessionId::new();
        let member_ref = MemberRef::from_bridge_session_id(session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");
        let operation_id = adapter
            .mark_member_provisioned(&session_id, "mob-a/orchestrator/member-alpha")
            .await
            .expect("register member");
        let peer_name = "mob-a/orchestrator/member-alpha";
        let exact_peer = TrustedPeerDescriptor::test_only_unsigned(
            peer_name,
            "00000000-0000-4000-8000-000000000002",
            "inproc://member-alpha",
        )
        .expect("exact trusted peer");

        adapter
            .mark_member_peer_ready_for_operation(
                &member_ref,
                &operation_id,
                peer_name,
                exact_peer.clone(),
            )
            .expect("first peer-ready publication");
        adapter
            .mark_member_peer_ready_for_operation(
                &member_ref,
                &operation_id,
                peer_name,
                exact_peer.clone(),
            )
            .expect("same exact peer handle is idempotent");
        adapter
            .mark_member_peer_ready(&member_ref, peer_name, exact_peer.clone())
            .await
            .expect("resolved-operation path also accepts the exact existing handle");

        let different_peer = TrustedPeerDescriptor::test_only_unsigned(
            peer_name,
            "00000000-0000-4000-8000-000000000003",
            "inproc://member-alpha-rebound",
        )
        .expect("different trusted peer");
        let resolved_error = adapter
            .mark_member_peer_ready(&member_ref, peer_name, different_peer.clone())
            .await
            .expect_err("resolved-operation path must reject a different peer handle");
        assert!(
            resolved_error
                .to_string()
                .contains("already peer-ready with a different handle"),
            "unexpected resolved-operation mismatch error: {resolved_error}"
        );
        let error = adapter
            .mark_member_peer_ready_for_operation(
                &member_ref,
                &operation_id,
                peer_name,
                different_peer,
            )
            .expect_err("different peer handle must fail closed");
        assert!(
            error
                .to_string()
                .contains("already peer-ready with a different handle"),
            "unexpected mismatch error: {error}"
        );

        let snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(
            snapshot.peer_handle,
            Some(OperationPeerHandle {
                peer_name: meerkat_core::comms::PeerName::new(peer_name)
                    .expect("canonical peer name"),
                trusted_peer: exact_peer,
            }),
            "failed retry must not replace the operation's exact peer handle"
        );
    }

    #[tokio::test]
    async fn bound_session_registry_owns_child_operation_ids() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let child_session_id = SessionId::new();
        let bound_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                child_session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&bound_registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");

        let operation_id = adapter
            .mark_member_provisioned(&child_session_id, "mob/member-bound")
            .await
            .expect("register bound child op");

        let bound_snapshot = bound_registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("bound registry should own exported child operation ids");
        assert_eq!(bound_snapshot.kind, OperationKind::MobMemberChild);
        assert_eq!(bound_snapshot.status, OperationStatus::Running);
        assert_eq!(bound_snapshot.child_session_id, Some(child_session_id));
    }

    #[tokio::test]
    async fn repeated_member_provision_uses_generated_idempotence_classifier() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let child_session_id = SessionId::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                child_session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");

        let first = adapter
            .mark_member_provisioned(&child_session_id, "mob/member-idempotent")
            .await
            .expect("first provision");
        let second = adapter
            .mark_member_provisioned(&child_session_id, "mob/member-idempotent")
            .await
            .expect("generated idempotent start classification");

        assert_eq!(first, second);
        let snapshot = registry
            .snapshot(&first)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(snapshot.status, OperationStatus::Running);
    }

    #[tokio::test]
    async fn already_retiring_member_retire_uses_generated_idempotence_classifier() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let child_session_id = SessionId::new();
        let member_ref = MemberRef::from_bridge_session_id(child_session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                child_session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");

        let operation_id = adapter
            .mark_member_provisioned(&child_session_id, "mob/member-retiring")
            .await
            .expect("provision member");
        registry
            .request_retire(&operation_id)
            .expect("generated retire request");

        adapter
            .mark_member_retired(&member_ref)
            .await
            .expect("generated idempotent retire-request classification");

        let snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(snapshot.status, OperationStatus::Retired);
    }

    #[tokio::test]
    async fn mark_member_retired_without_existing_operation_is_noop() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let session_id = SessionId::new();
        let member_ref = MemberRef::from_bridge_session_id(session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id,
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");

        adapter
            .mark_member_retired(&member_ref)
            .await
            .expect("missing lifecycle entry should retire as no-op");

        assert!(
            registry.list_operations().unwrap().is_empty(),
            "retire must not fabricate a provisioning operation"
        );
    }

    #[tokio::test]
    async fn member_operation_registration_without_owner_binding_fails_closed() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let err = adapter
            .mark_member_provisioned(&session_id, "mob/member-unbound")
            .await
            .expect_err("missing generated owner binding must fail closed");
        assert!(
            err.to_string()
                .contains("missing generated owner operation binding"),
            "unexpected error: {err}"
        );

        let member_ref = MemberRef::BackendPeer {
            peer_id: "peer-a".into(),
            address: "inproc://peer-a".into(),
            pubkey: [7u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let err = adapter
            .mark_member_provisioned_for_member(&member_ref, "mob/backend-peer")
            .await
            .expect_err("peer-only member without generated owner binding must fail closed");
        assert!(
            err.to_string()
                .contains("missing generated owner operation binding"),
            "unexpected error: {err}"
        );
        assert!(
            adapter
                .active_operation_id_for_member(&member_ref)
                .await
                .is_none(),
            "unbound peer-only member must not create fallback operation state"
        );
    }

    #[tokio::test]
    async fn peer_only_operation_identity_uses_generated_operation_source() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let peer_id = PeerId::new();
        let address = PeerAddress::parse("inproc://peer-a").expect("peer address");
        let operation_source = OperationSource::backend_peer(peer_id, address.clone());
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [7u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        adapter
            .bind_member_registry(
                &member_ref,
                owner_bridge_session_id.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "display-before",
                operation_source.clone(),
            )
            .expect("bind peer-only member registry");

        let operation_id = adapter
            .mark_member_provisioned_for_member(&member_ref, "display-before")
            .await
            .expect("register peer-only child operation");
        let snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(snapshot.display_name, "display-before");
        assert_eq!(snapshot.operation_source, Some(operation_source.clone()));

        let relabel_error = adapter
            .bind_member_registry(
                &member_ref,
                owner_bridge_session_id.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "display-after",
                operation_source.clone(),
            )
            .expect_err("ordinary replay must not relabel a generic lifecycle operation");
        assert!(
            relabel_error.to_string().contains("different"),
            "unexpected relabel rejection: {relabel_error}"
        );

        assert_eq!(
            adapter.active_operation_id_for_member(&member_ref).await,
            Some(operation_id.clone())
        );

        // A byte-identical tuple may refresh the registry capability after
        // owner reconstruction. Seed that registry with the same canonical
        // operation, replay the binding, and prove subsequent progress reaches
        // only the replacement capability.
        let replacement_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        replacement_registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: owner_bridge_session_id.clone(),
                display_name: "display-before".to_string(),
                source_label: "mob_member".to_string(),
                operation_source: Some(operation_source.clone()),
                child_session_id: None,
                expect_peer_channel: true,
            })
            .expect("seed replacement registry");
        replacement_registry
            .provisioning_succeeded(&operation_id)
            .expect("start replacement operation");
        adapter
            .bind_member_registry(
                &member_ref,
                owner_bridge_session_id,
                Arc::clone(&replacement_registry) as Arc<dyn OpsLifecycleRegistry>,
                "display-before",
                operation_source,
            )
            .expect("exact generic replay refreshes registry capability");
        adapter
            .report_member_progress(&member_ref, "after generic registry refresh")
            .await
            .expect("progress uses refreshed registry capability");
        assert_eq!(
            registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .progress_count,
            0
        );
        assert_eq!(
            replacement_registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .progress_count,
            1
        );
    }

    /// A peer-only member as its spawn leaves it in the adapter: the binding
    /// the spawn reserved in `registry` under `owner`, with the member's
    /// provision completed.
    struct SpawnedPeer {
        adapter: MobOpsAdapter,
        member_ref: MemberRef,
        peer_id: PeerId,
        operation_source: OperationSource,
        /// The display name a start gives the member's generated binding.
        generated_display_name: String,
        /// The operation the spawn registered for the member.
        operation_id: OperationId,
    }

    fn spawned_peer(
        owner: &SessionId,
        registry: &Arc<dyn OpsLifecycleRegistry>,
        endpoint: &str,
    ) -> SpawnedPeer {
        let adapter = MobOpsAdapter::new();
        let peer_id = PeerId::new();
        let address = PeerAddress::parse(endpoint).expect("peer address");
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [7u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let operation_source = OperationSource::backend_peer(peer_id, address.clone());
        let spawn_display_name = "mob/worker/resume-peer";
        let operation_id = adapter
            .reserve_generic_member_provision(
                &member_ref,
                owner.clone(),
                Arc::clone(registry),
                spawn_display_name,
                operation_source.clone(),
            )
            .expect("the spawn reserves the member's binding");
        adapter
            .complete_generic_member_provision_exact(
                &member_ref,
                owner,
                spawn_display_name,
                &operation_source,
                &operation_id,
            )
            .expect("the spawn completes the member's provision");
        SpawnedPeer {
            adapter,
            member_ref,
            peer_id,
            operation_source,
            generated_display_name: format!("mob_member/backend_peer/{peer_id}@{address}"),
            operation_id,
        }
    }

    fn runtime_registry() -> Arc<dyn OpsLifecycleRegistry> {
        Arc::new(RuntimeOpsLifecycleRegistry::new())
    }

    /// An explicit same-handle resume keeps the binding a peer-only member's
    /// spawn reserved. The operation stays in the registry and with the
    /// owner the spawn registered it for, whichever owner the resume was
    /// authorized for, and nothing is registered for the member a second
    /// time. Binding the member again there is refused (a peer has one live
    /// binding), which is what failed the resume.
    #[tokio::test]
    async fn explicit_resume_restore_retains_a_peer_only_members_spawn_binding() {
        let spawn_owner = SessionId::new();
        let spawn_registry = runtime_registry();
        let peer = spawned_peer(&spawn_owner, &spawn_registry, "inproc://resume-peer");

        // What the resume did before: bind the member again, as a start
        // binds a member that has no binding.
        let refused = peer
            .adapter
            .bind_member_registry(
                &peer.member_ref,
                spawn_owner.clone(),
                Arc::clone(&spawn_registry),
                peer.generated_display_name.clone(),
                peer.operation_source.clone(),
            )
            .expect_err("a peer has one live binding");
        assert!(
            refused
                .to_string()
                .contains("already bound to a different or exact"),
            "unexpected refusal: {refused}"
        );

        for (authorized_for, owner) in [
            ("the spawn's owner", spawn_owner.clone()),
            ("another owner", SessionId::new()),
        ] {
            let resume_registry = runtime_registry();
            let restored = peer
                .adapter
                .restore_peer_binding_for_explicit_resume(
                    &peer.member_ref,
                    owner,
                    Arc::clone(&resume_registry),
                    peer.generated_display_name.clone(),
                    peer.operation_source.clone(),
                )
                .await
                .unwrap_or_else(|error| {
                    panic!("a resume authorized for {authorized_for} keeps the spawn's binding: {error}")
                });
            assert_eq!(
                restored,
                ExplicitResumePeerBindingRestore::Retained {
                    owner_bridge_session_id: spawn_owner.clone(),
                },
                "a resume authorized for {authorized_for}"
            );
            assert!(
                resume_registry
                    .list_operations()
                    .expect("list the resume's registry")
                    .is_empty(),
                "a resume authorized for {authorized_for} registers nothing for the member"
            );
        }
        assert_eq!(
            peer.adapter
                .active_operation_id_for_member(&peer.member_ref)
                .await,
            Some(peer.operation_id.clone()),
            "the member's operation is the one its spawn registered"
        );
        let snapshots = spawn_registry
            .list_operations()
            .expect("list the spawn's registry");
        assert_eq!(
            snapshots.len(),
            1,
            "the spawn's registry holds the member's one operation"
        );
        assert_eq!(snapshots[0].id, peer.operation_id);
        assert_eq!(snapshots[0].status, OperationStatus::Running);
    }

    /// A peer-only member without a binding gets the generated one at an
    /// explicit resume, as a start gives it: the binding under the owner the
    /// resume was authorized for, and the member's operation registered in
    /// that owner's registry and marked provisioned. The same restore again
    /// is an exact retry: the same operation, and nothing more registered.
    #[tokio::test]
    async fn explicit_resume_restore_binds_and_marks_a_peer_only_member_without_a_binding() {
        // The member's identity only: this adapter holds no binding for it.
        let peer = spawned_peer(
            &SessionId::new(),
            &runtime_registry(),
            "inproc://unbound-peer",
        );
        let unbound = MobOpsAdapter::new();
        let generated_owner = SessionId::new();
        let generated_registry = runtime_registry();
        let mut operations = Vec::new();
        for attempt in ["first", "second"] {
            let restored = unbound
                .restore_peer_binding_for_explicit_resume(
                    &peer.member_ref,
                    generated_owner.clone(),
                    Arc::clone(&generated_registry),
                    peer.generated_display_name.clone(),
                    peer.operation_source.clone(),
                )
                .await
                .unwrap_or_else(|error| {
                    panic!("the {attempt} restore installs the generated binding: {error}")
                });
            assert_eq!(
                restored,
                ExplicitResumePeerBindingRestore::Generated,
                "the {attempt} restore of a member without a binding"
            );
            operations.push(
                unbound
                    .active_operation_id_for_member(&peer.member_ref)
                    .await,
            );
        }
        let snapshots = generated_registry
            .list_operations()
            .expect("list the generated owner's registry");
        assert_eq!(
            snapshots.len(),
            1,
            "the two restores registered one operation for the member"
        );
        assert_eq!(
            operations,
            [Some(snapshots[0].id.clone()), Some(snapshots[0].id.clone())],
            "the member's operation after each restore"
        );
        assert_eq!(snapshots[0].status, OperationStatus::Running);
        assert_eq!(snapshots[0].owner_session_id, generated_owner);
        assert_eq!(snapshots[0].display_name, peer.generated_display_name);
        assert!(
            snapshots[0].operation_source.as_ref() == Some(&peer.operation_source),
            "the operation names the member's peer endpoint as its source"
        );
    }

    /// A second endpoint of a peer that has a live binding stays refused at
    /// an explicit resume, as it is at a bind.
    #[tokio::test]
    async fn explicit_resume_restore_refuses_a_second_endpoint_of_a_bound_peer() {
        let spawn_owner = SessionId::new();
        let spawn_registry = runtime_registry();
        let peer = spawned_peer(&spawn_owner, &spawn_registry, "inproc://resume-peer");
        let other_address = PeerAddress::parse("inproc://resume-peer-other").expect("peer address");
        let other_endpoint = MemberRef::BackendPeer {
            peer_id: peer.peer_id.to_string(),
            address: other_address.to_string(),
            pubkey: [7u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let refused = peer
            .adapter
            .restore_peer_binding_for_explicit_resume(
                &other_endpoint,
                spawn_owner,
                Arc::clone(&spawn_registry),
                format!("mob_member/backend_peer/{}@{other_address}", peer.peer_id),
                OperationSource::backend_peer(peer.peer_id, other_address),
            )
            .await
            .expect_err("a second endpoint of a bound peer is refused");
        assert!(
            refused
                .to_string()
                .contains("already bound to a different or exact"),
            "unexpected refusal: {refused}"
        );
    }

    /// A binding whose registry is no longer its owner's live authority is
    /// neither kept nor replaced at an explicit resume: the owner context
    /// ended, and the restore is refused as binding the member again is.
    /// Both ways a registry stops being live are held: sealed (the registry
    /// of a registration that was discarded or removed without an
    /// unregister) and retired (the runtime unregistered the owner's
    /// session).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn explicit_resume_restore_keeps_no_peer_binding_whose_owner_context_ended() {
        // Sealed.
        let sealed_owner = SessionId::new();
        let sealed = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let sealed_registry: Arc<dyn OpsLifecycleRegistry> = sealed.clone();
        let sealed_peer = spawned_peer(&sealed_owner, &sealed_registry, "inproc://sealed-peer");
        sealed
            .seal_owner_for_reload_required_discard_for_test()
            .expect("seal the spawn owner's registry");

        // Retired: the runtime unregisters the session that owns the
        // member's operation.
        let machine = meerkat_runtime::MeerkatMachine::ephemeral();
        let retired_owner = SessionId::new();
        let bindings = machine
            .prepare_local_session_bindings(retired_owner.clone())
            .await
            .expect("the runtime registers the owner's session");
        let retired_registry = Arc::clone(bindings.ops_lifecycle());
        let retired_peer = spawned_peer(&retired_owner, &retired_registry, "inproc://retired-peer");
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            machine.unregister_session(&retired_owner),
        )
        .await
        .expect("the runtime's unregister of the owner's session answers");

        for (ended, peer, registry, admission) in [
            (
                "sealed",
                sealed_peer,
                sealed_registry,
                OpsOwnerAdmission::Sealed,
            ),
            (
                "retired",
                retired_peer,
                retired_registry,
                OpsOwnerAdmission::Retired,
            ),
        ] {
            assert_eq!(
                registry
                    .owner_admission()
                    .expect("the registry answers its admission"),
                admission,
                "the {ended} registry"
            );
            let resume_registry = runtime_registry();
            let refused = peer
                .adapter
                .restore_peer_binding_for_explicit_resume(
                    &peer.member_ref,
                    SessionId::new(),
                    Arc::clone(&resume_registry),
                    peer.generated_display_name.clone(),
                    peer.operation_source.clone(),
                )
                .await
                .expect_err("a binding whose owner context ended is not kept");
            assert!(
                refused
                    .to_string()
                    .contains("already bound to a different or exact"),
                "unexpected refusal for a {ended} registry: {refused}"
            );
            assert!(
                resume_registry
                    .list_operations()
                    .expect("list the resume's registry")
                    .is_empty(),
                "a refused restore registers nothing ({ended})"
            );
        }
    }

    #[tokio::test]
    async fn mark_member_retired_without_owner_binding_fails_closed() {
        let adapter = MobOpsAdapter::new();
        let member_ref = MemberRef::from_bridge_session_id(SessionId::new());

        let err = adapter
            .mark_member_retired(&member_ref)
            .await
            .expect_err("missing generated owner binding must fail closed");

        assert!(
            err.to_string()
                .contains("missing generated owner operation binding"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn abort_member_provision_marks_provisioning_operation_aborted() {
        let adapter = MobOpsAdapter::new();
        let owner_bridge_session_id = SessionId::new();
        let session_id = SessionId::new();
        let operation_id = OperationId::new();
        let operation_source = OperationSource::session_child(session_id.clone());
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        adapter
            .bind_session_registry(
                session_id.clone(),
                owner_bridge_session_id,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind session registry");
        registry
            .register_operation(OperationSpec {
                id: operation_id.clone(),
                kind: OperationKind::MobMemberChild,
                owner_session_id: session_id.clone(),
                display_name: "mob/member-abort".into(),
                source_label: "mob_member".into(),
                operation_source: Some(operation_source),
                child_session_id: Some(session_id.clone()),
                expect_peer_channel: true,
            })
            .expect("register provisioning operation");

        adapter
            .abort_member_provision(&session_id, &operation_id, Some("mob is stopping".into()))
            .await
            .expect("abort provisioning should succeed");

        let snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("snapshot");
        assert_eq!(snapshot.status, OperationStatus::Aborted);
    }

    #[tokio::test]
    async fn abort_member_provision_without_owner_binding_fails_closed() {
        let adapter = MobOpsAdapter::new();
        let session_id = SessionId::new();
        let operation_id = OperationId::new();

        let err = adapter
            .abort_member_provision(&session_id, &operation_id, Some("mob is stopping".into()))
            .await
            .expect_err("missing generated owner binding must fail closed");

        assert!(
            err.to_string()
                .contains("missing generated owner operation binding"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn placed_pending_anchor_registration_is_exact_and_idempotent() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/placed";

        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("register exact Pending anchor");
        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("same exact Pending anchor is idempotent");

        let conflicting_owner = MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            SessionId::new(),
            operation_id.clone(),
            display_name,
        )
        .expect_err("owner drift must fail closed");
        assert!(conflicting_owner.to_string().contains("conflicts"));
        let conflicting_display = MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner,
            operation_id,
            "mob/profile/different",
        )
        .expect_err("spec/display drift must fail closed");
        assert!(conflicting_display.to_string().contains("conflicts"));
    }

    #[test]
    fn committed_placed_recovery_reconstructs_same_id_and_reuses_running_anchor() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/revived";

        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("missing nonterminal row is reconstructed at the carrier id");
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("committed revival accepts the existing Running anchor");

        let snapshots = registry.list_operations().expect("list operations");
        assert_eq!(snapshots.len(), 1, "recovery must never mint another id");
        assert_eq!(snapshots[0].id, operation_id);
        assert_eq!(snapshots[0].status, OperationStatus::Running);
        assert_eq!(snapshots[0].owner_session_id, owner);
    }

    #[test]
    fn committed_placed_recovery_promotes_exact_provisioning_but_rejects_terminal() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/recovery";
        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("register exact Provisioning row");

        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("exact Provisioning row is promoted");
        registry
            .cancel_operation(&operation_id, Some("test terminal".to_string()))
            .expect("terminalize exact operation");

        let error = MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect_err("terminal committed operation must not be resurrected");
        assert!(error.to_string().contains("conflicts"));
    }

    #[test]
    fn retiring_recovery_accepts_exact_retiring_but_active_revival_rejects_it() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/retiring-recovery";
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("seed exact Running operation");
        registry
            .request_retire(&operation_id)
            .expect("enter exact Retiring state");

        MobOpsAdapter::ensure_committed_placed_provision_operation_exact_for_recovery(
            &registry,
            &owner,
            &operation_id,
            display_name,
            crate::runtime::provisioner::PlacedOperationRecoveryExpectation::Retiring,
        )
        .expect("retirement recovery accepts exact Retiring");
        let active = MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect_err("normal active revival must reject Retiring");
        assert!(active.to_string().contains("incompatible recovery status"));
    }

    #[test]
    fn pending_placed_cleanup_is_absence_idempotent_and_terminalizes_exact_running() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/pending-cleanup";

        MobOpsAdapter::abort_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
            Some("absent".to_string()),
        )
        .expect("missing Pending operation is cleanup-idempotent");
        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("register exact Pending operation");
        registry
            .provisioning_succeeded(&operation_id)
            .expect("simulate lost completion after operation reached Running");
        MobOpsAdapter::abort_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
            Some("pending carrier cleanup".to_string()),
        )
        .expect("Running Pending anchor is cancelled exactly");
        MobOpsAdapter::abort_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
            Some("lost cleanup acknowledgement".to_string()),
        )
        .expect("exact Cancelled Pending cleanup is idempotent");

        let snapshot = registry
            .snapshot(&operation_id)
            .expect("snapshot projection")
            .expect("exact operation remains as terminal history");
        assert_eq!(snapshot.status, OperationStatus::Cancelled);
        assert!(snapshot.terminal);
    }

    #[test]
    fn pending_placed_provisioning_abort_is_exactly_idempotent() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/pending-abort";
        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("register exact Provisioning Pending anchor");

        let display_conflict = MobOpsAdapter::abort_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            "mob/profile/wrong-member",
            Some("must not abort another member".to_string()),
        )
        .expect_err("display drift must fail before terminalization");
        assert!(display_conflict.to_string().contains("conflicts"));

        for reason in ["first abort", "lost abort acknowledgement"] {
            MobOpsAdapter::abort_placed_provision_operation_exact(
                &registry,
                &owner,
                &operation_id,
                display_name,
                Some(reason.to_string()),
            )
            .expect("exact Aborted Pending cleanup is idempotent");
        }
        let snapshot = registry
            .snapshot(&operation_id)
            .unwrap()
            .expect("terminal history");
        assert_eq!(snapshot.status, OperationStatus::Aborted);
    }

    #[test]
    fn committed_placed_retirement_is_exact_restart_idempotent_and_never_mints() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/retiring";

        MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("missing nonterminal row after restart is already quiescent");
        assert!(registry.list_operations().unwrap().is_empty());

        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("seed exact Running committed operation");
        MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("Running operation retires exactly");
        MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect("lost retirement acknowledgement is terminal-idempotent");

        let snapshots = registry.list_operations().unwrap();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].id, operation_id);
        assert_eq!(snapshots[0].status, OperationStatus::Retired);
        assert!(snapshots[0].terminal);
    }

    #[test]
    fn committed_placed_retirement_rejects_provisioning_and_tuple_conflict() {
        let registry = RuntimeOpsLifecycleRegistry::new();
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/retirement-conflict";
        MobOpsAdapter::register_placed_provision_operation_exact(
            &registry,
            owner.clone(),
            operation_id.clone(),
            display_name,
        )
        .expect("seed exact Provisioning row");

        let provisioning = MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect_err("Committed cleanup must not hide a never-started operation");
        assert!(provisioning.to_string().contains("Provisioning"));
        let conflict = MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &SessionId::new(),
            &operation_id,
            display_name,
        )
        .expect_err("owner drift must fail closed");
        assert!(conflict.to_string().contains("conflicts"));

        MobOpsAdapter::abort_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
            Some("divergent abort".to_string()),
        )
        .expect("terminalize Pending anchor as Aborted");
        let divergent_terminal = MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            &registry,
            &owner,
            &operation_id,
            display_name,
        )
        .expect_err("Committed cleanup must reject an Aborted lifecycle");
        assert!(
            divergent_terminal
                .to_string()
                .contains("terminal retirement status")
        );
    }

    #[tokio::test]
    async fn exact_placed_binding_never_mints_from_endpoint_source() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let peer_id = PeerId::new();
        let address = PeerAddress::parse("inproc://exact-placed").expect("peer address");
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [9u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/exact-placed",
                OperationSource::backend_peer(peer_id, address),
                operation_id.clone(),
            )
            .expect("bind exact operation id");

        let error = adapter
            .verify_running_placed_member_operation_exact(
                &member_ref,
                &owner,
                "mob/profile/exact-placed",
                &operation_id,
            )
            .await
            .expect_err("missing exact id must not be replaced from endpoint source");
        assert!(error.to_string().contains("not registered"));
        assert!(registry.list_operations().unwrap().is_empty());
    }

    #[tokio::test]
    async fn exact_placed_bind_rejects_two_running_operations_for_one_peer_identity() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let first_id = OperationId::new();
        let second_id = OperationId::new();
        let peer_id = PeerId::new();
        let first_address = PeerAddress::parse("inproc://placed-collision-a").unwrap();
        let second_address = PeerAddress::parse("inproc://placed-collision-b").unwrap();
        for (operation_id, display_name) in [
            (&first_id, "mob/profile/first"),
            (&second_id, "mob/profile/second"),
        ] {
            MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
                registry.as_ref(),
                &owner,
                operation_id,
                display_name,
            )
            .expect("seed exact Running operation");
        }
        let first_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: first_address.to_string(),
            pubkey: [1u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        adapter
            .bind_member_registry_for_exact_operation(
                &first_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/first",
                OperationSource::backend_peer(peer_id, first_address),
                first_id.clone(),
            )
            .expect("bind first exact peer identity");
        let colliding_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: second_address.to_string(),
            pubkey: [2u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let generic_collision = adapter
            .bind_member_registry(
                &colliding_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-collision",
                OperationSource::backend_peer(peer_id, second_address.clone()),
            )
            .expect_err("generic binding must not overwrite an exact placed peer identity");
        assert!(generic_collision.to_string().contains("already bound"));
        let collision = adapter
            .bind_member_registry_for_exact_operation(
                &colliding_ref,
                owner,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/second",
                OperationSource::backend_peer(peer_id, second_address),
                second_id,
            )
            .expect_err("one live peer id cannot alias two exact operations");
        assert!(collision.to_string().contains("already bound"));
        assert_eq!(
            adapter.active_operation_id_for_member(&first_ref).await,
            Some(first_id)
        );
    }

    /// A refused placed revival ack drops the exact binding it created while
    /// the committed operation stays Running, so the durable endpoint can
    /// bind the same operation again on the next revival.
    #[tokio::test]
    async fn refused_revival_clears_the_exact_binding_and_keeps_the_operation() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/revived";
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            registry.as_ref(),
            &owner,
            &operation_id,
            display_name,
        )
        .expect("seed the committed Running operation");
        let refused_peer = PeerId::new();
        let refused_address = PeerAddress::parse("inproc://refused-revival").unwrap();
        let refused_ref = MemberRef::BackendPeer {
            peer_id: refused_peer.to_string(),
            address: refused_address.to_string(),
            pubkey: [4u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        adapter
            .bind_member_registry_for_exact_operation(
                &refused_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                OperationSource::backend_peer(refused_peer, refused_address),
                operation_id.clone(),
            )
            .expect("the refused ack bound its endpoint");
        adapter
            .clear_placed_member_binding_exact(&owner, &operation_id, display_name)
            .expect("clear the refused binding");
        assert!(
            adapter
                .active_operation_id_for_member(&refused_ref)
                .await
                .is_none(),
            "no binding stays on the refused endpoint"
        );
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            registry.as_ref(),
            &owner,
            &operation_id,
            display_name,
        )
        .expect("the committed operation is still Running");
        let durable_peer = PeerId::new();
        let durable_address = PeerAddress::parse("inproc://durable-revival").unwrap();
        let durable_ref = MemberRef::BackendPeer {
            peer_id: durable_peer.to_string(),
            address: durable_address.to_string(),
            pubkey: [5u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        adapter
            .bind_member_registry_for_exact_operation(
                &durable_ref,
                owner,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                OperationSource::backend_peer(durable_peer, durable_address),
                operation_id.clone(),
            )
            .expect("the durable endpoint binds the same operation after the clear");
        assert_eq!(
            adapter.active_operation_id_for_member(&durable_ref).await,
            Some(operation_id)
        );
    }

    #[tokio::test]
    async fn exact_placed_retirement_clears_binding_before_same_peer_reuse() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let first_id = OperationId::new();
        let display_name = "mob/profile/reusable";
        let peer_id = PeerId::new();
        let address = PeerAddress::parse("inproc://placed-reuse").unwrap();
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [3u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            registry.as_ref(),
            &owner,
            &first_id,
            display_name,
        )
        .expect("seed first exact Running operation");
        adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                OperationSource::backend_peer(peer_id, address.clone()),
                first_id.clone(),
            )
            .expect("bind first exact operation");
        MobOpsAdapter::retire_committed_placed_provision_operation_exact(
            registry.as_ref(),
            &owner,
            &first_id,
            display_name,
        )
        .expect("retire first exact operation");
        adapter
            .clear_placed_member_binding_exact(&owner, &first_id, display_name)
            .expect("clear exact terminal binding");
        assert!(
            adapter
                .active_operation_id_for_member(&member_ref)
                .await
                .is_none()
        );

        let replacement_id = OperationId::new();
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            registry.as_ref(),
            &owner,
            &replacement_id,
            display_name,
        )
        .expect("seed replacement exact Running operation");
        adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                OperationSource::backend_peer(peer_id, address),
                replacement_id.clone(),
            )
            .expect("cleared peer identity admits replacement operation");
        assert_eq!(
            adapter.active_operation_id_for_member(&member_ref).await,
            Some(replacement_id)
        );
    }

    #[tokio::test]
    async fn exact_placed_replay_refreshes_reconstructed_owner_registry() {
        let adapter = MobOpsAdapter::new();
        let old_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let new_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let operation_id = OperationId::new();
        let display_name = "mob/profile/registry-rotation";
        for registry in [&old_registry, &new_registry] {
            MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
                registry.as_ref(),
                &owner,
                &operation_id,
                display_name,
            )
            .expect("seed exact operation in reconstructed registry");
        }
        let peer_id = PeerId::new();
        let address = PeerAddress::parse("inproc://placed-registry-rotation").unwrap();
        let member_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [4u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let source = OperationSource::backend_peer(peer_id, address);
        adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner.clone(),
                Arc::clone(&old_registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                source.clone(),
                operation_id.clone(),
            )
            .expect("bind old registry");
        adapter
            .bind_member_registry_for_exact_operation(
                &member_ref,
                owner.clone(),
                Arc::clone(&new_registry) as Arc<dyn OpsLifecycleRegistry>,
                display_name,
                source,
                operation_id.clone(),
            )
            .expect("exact replay refreshes registry capability");
        let projected_member_ref = match &member_ref {
            MemberRef::BackendPeer {
                peer_id,
                address,
                pubkey,
                bootstrap_token,
                ..
            } => MemberRef::BackendPeer {
                peer_id: peer_id.clone(),
                address: address.clone(),
                pubkey: *pubkey,
                bootstrap_token: bootstrap_token.clone(),
                // This is the host-resident session projected for delivery
                // fencing. It must never become an operation-owner session.
                session_id: Some(SessionId::new()),
            },
            MemberRef::Session { .. } => unreachable!("placed fixture is peer-shaped"),
        };
        adapter
            .report_member_progress(&projected_member_ref, "after registry rotation")
            .await
            .expect("subsequent lookup uses refreshed registry");

        assert_eq!(
            old_registry
                .snapshot(&operation_id)
                .unwrap()
                .unwrap()
                .progress_count,
            0
        );
        let updated = new_registry.snapshot(&operation_id).unwrap().unwrap();
        assert_eq!(updated.progress_count, 1);
        assert_eq!(updated.owner_session_id, owner);
        assert_eq!(
            updated.child_session_id, None,
            "host-resident projected session must not become the operation owner/child key"
        );
    }

    #[test]
    fn generic_exact_reservation_linearizes_same_peer_attempts_and_cleans_by_token() {
        // A committed exact placed binding owns its PeerId before the generic
        // pre-side-effect reservation seam runs. Rejection must happen before
        // the candidate registry receives even a Provisioning operation.
        let placed_adapter = MobOpsAdapter::new();
        let placed_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let candidate_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let placed_owner = SessionId::new();
        let placed_peer_id = PeerId::new();
        let placed_address = PeerAddress::parse("inproc://placed-first").unwrap();
        let placed_source = OperationSource::backend_peer(placed_peer_id, placed_address.clone());
        let placed_ref = MemberRef::BackendPeer {
            peer_id: placed_peer_id.to_string(),
            address: placed_address.to_string(),
            pubkey: [4u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let placed_operation_id = OperationId::new();
        let placed_display_name = "mob/profile/placed-first";
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            placed_registry.as_ref(),
            &placed_owner,
            &placed_operation_id,
            placed_display_name,
        )
        .expect("seed committed placed operation");
        placed_adapter
            .bind_member_registry_for_exact_operation(
                &placed_ref,
                placed_owner.clone(),
                Arc::clone(&placed_registry) as Arc<dyn OpsLifecycleRegistry>,
                placed_display_name,
                placed_source,
                placed_operation_id,
            )
            .expect("bind exact placed operation first");
        let generic_same_peer_ref = MemberRef::BackendPeer {
            peer_id: placed_peer_id.to_string(),
            address: "inproc://generic-collision".to_string(),
            pubkey: [9u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let generic_collision = placed_adapter
            .reserve_generic_member_provision(
                &generic_same_peer_ref,
                SessionId::new(),
                Arc::clone(&candidate_registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-collision",
                OperationSource::backend_peer(
                    placed_peer_id,
                    PeerAddress::parse("inproc://generic-collision").unwrap(),
                ),
            )
            .expect_err("generic reservation cannot displace exact placed PeerId ownership");
        assert!(generic_collision.to_string().contains("already reserved"));
        assert!(
            candidate_registry.list_operations().unwrap().is_empty(),
            "placed-first collision must reject before registering a generic operation"
        );

        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let owner = SessionId::new();
        let peer_id = PeerId::new();
        let first_address = PeerAddress::parse("inproc://generic-reservation-a").unwrap();
        let second_address = PeerAddress::parse("inproc://generic-reservation-b").unwrap();
        let first_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: first_address.to_string(),
            pubkey: [5u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let first_source = OperationSource::backend_peer(peer_id, first_address);
        let first_id = adapter
            .reserve_generic_member_provision(
                &first_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-first",
                first_source.clone(),
            )
            .expect("first attempt reserves before BindMember");

        let competing_ref = MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: second_address.to_string(),
            pubkey: [6u8; 32],
            bootstrap_token: None,
            session_id: None,
        };
        let competing = adapter
            .reserve_generic_member_provision(
                &competing_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-second",
                OperationSource::backend_peer(peer_id, second_address),
            )
            .expect_err("different identity/address cannot share a reserved PeerId");
        assert!(competing.to_string().contains("already reserved"));
        let replay = adapter
            .reserve_generic_member_provision(
                &first_ref,
                owner.clone(),
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-first",
                first_source.clone(),
            )
            .expect_err("same-identity concurrent attempt gets a different token and must wait");
        assert!(replay.to_string().contains("already reserved"));
        let snapshots = registry.list_operations().unwrap();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].id, first_id);
        assert_eq!(snapshots[0].status, OperationStatus::Provisioning);

        // The retained generic token is also a quarantine against an exact
        // placed operation trying to claim the same PeerId. This is the local
        // state left by post-Bind compensation when remote retirement is not
        // confirmed.
        let exact_candidate_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let exact_candidate_id = OperationId::new();
        let exact_candidate_display = "mob/profile/exact-after-uncertain-generic";
        MobOpsAdapter::ensure_committed_placed_provision_operation_exact(
            exact_candidate_registry.as_ref(),
            &owner,
            &exact_candidate_id,
            exact_candidate_display,
        )
        .expect("seed exact candidate operation");
        let exact_collision = adapter
            .bind_member_registry_for_exact_operation(
                &competing_ref,
                owner.clone(),
                Arc::clone(&exact_candidate_registry) as Arc<dyn OpsLifecycleRegistry>,
                exact_candidate_display,
                OperationSource::backend_peer(
                    peer_id,
                    PeerAddress::parse("inproc://generic-reservation-b").unwrap(),
                ),
                exact_candidate_id,
            )
            .expect_err("retained generic reservation must quarantine PeerId from exact reuse");
        assert!(exact_collision.to_string().contains("already bound"));
        assert_eq!(
            registry.snapshot(&first_id).unwrap().unwrap().status,
            OperationStatus::Provisioning,
            "collision must not mutate the quarantining generic operation"
        );

        adapter
            .complete_generic_member_provision_exact(
                &first_ref,
                &owner,
                "mob/profile/generic-first",
                &first_source,
                &first_id,
            )
            .expect("only exact token finalizes");
        adapter
            .abort_generic_member_provision_exact(
                &first_ref,
                &owner,
                "mob/profile/generic-first",
                &first_source,
                &first_id,
                "test compensation",
            )
            .expect("exact token cancels and clears reservation");
        assert_eq!(
            registry.snapshot(&first_id).unwrap().unwrap().status,
            OperationStatus::Cancelled
        );
        let replacement = adapter
            .reserve_generic_member_provision(
                &first_ref,
                owner,
                Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
                "mob/profile/generic-first",
                first_source,
            )
            .expect("cleared reservation admits a new exact attempt");
        assert_ne!(replacement, first_id);
    }

    /// A member's own session binding with its operation running, and the
    /// reload witness of it.
    async fn own_binding_with_its_reload_witness(
        adapter: &MobOpsAdapter,
        registry: &Arc<RuntimeOpsLifecycleRegistry>,
    ) -> (SessionId, ReloadRequiredSessionOpsBindingWitness) {
        let session_id = SessionId::new();
        adapter
            .bind_session_registry(
                session_id.clone(),
                session_id.clone(),
                Arc::clone(registry) as Arc<dyn OpsLifecycleRegistry>,
            )
            .expect("bind the member's own registry");
        adapter
            .mark_member_provisioned(&session_id, "mob/member/left-at-reload")
            .await
            .expect("the member's operation runs");
        let ReloadRequiredSessionBindingCapture::Witnessed(witness) = adapter
            .capture_reload_required_session_binding_witness(&session_id)
            .expect("capture the reload witness")
        else {
            panic!("expected a pinned reload witness for the bound operation");
        };
        (session_id, witness)
    }

    /// What a reload makes of `registry` when the registration it puts in
    /// its place holds none of its operations: the registry sealed, and
    /// each operation that had not ended recorded as left.
    fn a_reload_leaves_the_operations_of(registry: &RuntimeOpsLifecycleRegistry) {
        registry
            .seal_owner_for_reload_required_discard_for_test()
            .expect("the reload seals the registry it replaces");
        registry
            .record_operations_left_at_owner_reload_for_test(&RuntimeOpsLifecycleRegistry::new())
            .expect("the reload records the operations it leaves");
    }

    /// Whether the capture of `session_id`'s binding answers the typed case
    /// of an operation left at a reload.
    fn captured_as_left_at_reload(adapter: &MobOpsAdapter, session_id: &SessionId) -> bool {
        matches!(
            adapter
                .capture_reload_required_session_binding_witness(session_id)
                .expect("capture the binding"),
            ReloadRequiredSessionBindingCapture::OperationLeftAtReload
        )
    }

    /// The capture answers its typed case once the registry the binding
    /// names records the operation as left at a reload, and not before: a
    /// sealed registry alone is the registry of a reload that may keep the
    /// operation. The three functions that act on a witnessed binding each
    /// refuse such a binding by the text they already had, and change
    /// nothing: the binding stays as it was, on the registry it named.
    #[tokio::test]
    async fn the_capture_answers_an_operation_the_registry_records_as_left_at_a_reload() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;

        registry
            .seal_owner_for_reload_required_discard_for_test()
            .expect("the reload seals the registry it replaces");
        assert!(
            !captured_as_left_at_reload(&adapter, &session_id),
            "a sealed registry alone made the capture answer an operation left at a reload"
        );
        a_reload_leaves_the_operations_of(&registry);
        assert!(
            captured_as_left_at_reload(&adapter, &session_id),
            "the capture does not answer the registry's record of an operation left at a reload"
        );

        // The rebind misses the operation in the successor; the exact
        // retirement is refused by the seal; the receipt's clear finds the
        // operation not ended.
        let registry_dyn = Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>;
        let successor =
            Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>;
        let rebind = adapter
            .prepare_session_registry_rebind_after_reload_discard(&session_id, &witness, successor)
            .err()
            .expect("the rebind refuses a binding whose operation the successor does not hold");
        assert!(
            rebind
                .to_string()
                .contains("does not preserve the exact recovered operation identity"),
            "{rebind}"
        );
        let retirement = adapter
            .mark_recovered_session_binding_retired_exact(&session_id, &witness, &registry_dyn)
            .expect_err("the exact retirement is refused by the seal");
        assert!(
            retirement
                .to_string()
                .contains("operation owner is retired"),
            "{retirement}"
        );
        let clear = adapter
            .clear_recovered_session_binding_retired_receipt_exact(
                &session_id,
                &witness,
                &registry_dyn,
            )
            .expect_err("the receipt's clear refuses an operation that has not ended");
        assert!(
            clear
                .to_string()
                .contains("is not an exact terminal operation"),
            "{clear}"
        );
        assert_eq!(
            registry
                .snapshot(witness.operation_id())
                .expect("the registry answers")
                .expect("the registry still holds the operation")
                .status,
            OperationStatus::Running,
            "a refused call changed the operation in the registry the binding names"
        );
        assert!(
            Arc::ptr_eq(
                &adapter
                    .binding_registry_for_test(&session_id)
                    .expect("the binding stays"),
                &registry_dyn
            ),
            "the binding moved to another registry"
        );
        assert!(
            captured_as_left_at_reload(&adapter, &session_id),
            "a refused call changed what the capture answers"
        );
    }

    /// The typed case is the member's own unclaimed generic binding's alone.
    /// A binding with a provision claim in flight and a binding under
    /// another session's owner context keep their witness, whatever the
    /// registry they name records.
    #[tokio::test]
    async fn no_other_binding_is_captured_as_left_at_a_reload() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, _witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;
        let prepared = adapter
            .prepare_member_provision_operation(&session_id, "mob/member/left-at-reload")
            .await
            .expect("claim the exact operation");
        a_reload_leaves_the_operations_of(&registry);
        assert!(
            !captured_as_left_at_reload(&adapter, &session_id),
            "a claimed binding was captured as left at a reload"
        );
        drop(prepared);
        assert!(
            captured_as_left_at_reload(&adapter, &session_id),
            "the same binding without its claim is not captured as left at a reload"
        );

        let (child, _owner, owner_registry, operation_id) =
            published_owner_context_binding(&adapter).await;
        a_reload_leaves_the_operations_of(&owner_registry);
        assert!(
            owner_registry
                .operation_left_at_owner_reload(&operation_id)
                .expect("the owner's registry answers"),
            "the row's premise: the owner's registry records the member's operation as left"
        );
        assert!(
            !captured_as_left_at_reload(&adapter, &child),
            "a binding under another session's owner context was captured as left at a reload"
        );
    }

    /// The member's retirement clears a binding whose operation was left at
    /// a reload and retires nothing: on the first drive, with the verdict of
    /// a fresh archive. A missing binding stays refused for a fresh archive.
    #[tokio::test]
    async fn a_retirement_clears_a_binding_whose_operation_was_left_at_a_reload() {
        use crate::runtime::provisioner::MemberSessionDisposalVerdict;
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;
        let operation_id = witness.operation_id().clone();
        let member_ref = MemberRef::from_bridge_session_id(session_id.clone());

        // Sealed and not recorded as left, the registry refuses the
        // retirement of its operation: the binding stays.
        registry
            .seal_owner_for_reload_required_discard_for_test()
            .expect("the reload seals the registry it replaces");
        let refused = adapter
            .mark_member_retired_after_disposal(&member_ref, MemberSessionDisposalVerdict::Archived)
            .await
            .expect_err("a sealed registry refuses the retirement of an operation it still holds");
        assert!(
            refused.to_string().contains("operation owner is retired"),
            "{refused}"
        );
        assert!(
            adapter.has_session_binding_for_test(&session_id),
            "a refused retirement removed the binding"
        );

        a_reload_leaves_the_operations_of(&registry);
        adapter
            .mark_member_retired_after_disposal(&member_ref, MemberSessionDisposalVerdict::Archived)
            .await
            .expect("the retirement's ops half passes on its first drive");
        assert!(
            !adapter.has_session_binding_for_test(&session_id),
            "the retirement left the binding"
        );
        assert_eq!(
            registry
                .snapshot(&operation_id)
                .expect("the registry answers")
                .expect("the registry still holds the operation")
                .status,
            OperationStatus::Running,
            "the retirement retired an operation in the registry the binding named"
        );

        let missing = adapter
            .mark_member_retired_after_disposal(&member_ref, MemberSessionDisposalVerdict::Archived)
            .await
            .expect_err("a missing binding stays refused for a fresh archive");
        assert!(
            missing
                .to_string()
                .contains("missing generated owner operation binding"),
            "{missing}"
        );
        adapter
            .mark_member_retired_after_disposal(
                &member_ref,
                MemberSessionDisposalVerdict::AlreadyArchived,
            )
            .await
            .expect("a missing binding is the retry state of an archive that already held");
    }

    /// A revival supersedes a binding whose operation was left at a reload,
    /// as it supersedes any binding of the member's own: the member lives
    /// again on a binding of the new registration.
    #[tokio::test]
    async fn a_revival_supersedes_a_binding_whose_operation_was_left_at_a_reload() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, _witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;
        a_reload_leaves_the_operations_of(&registry);

        let observed = adapter.capture_session_binding_witness(&session_id);
        let generated =
            Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>;
        let revived = adapter
            .bind_session_registry_for_revival(
                session_id.clone(),
                observed.as_ref(),
                session_id.clone(),
                Arc::clone(&generated),
            )
            .expect("the revival binds the member again");
        assert!(
            matches!(revived, RevivedSessionOpsBinding::Generated),
            "the revival did not install the generated binding"
        );
        assert!(
            Arc::ptr_eq(
                &adapter
                    .binding_registry_for_test(&session_id)
                    .expect("the revived member is bound"),
                &generated
            ),
            "the revived member's binding does not name the new registration's registry"
        );
        assert!(
            !captured_as_left_at_reload(&adapter, &session_id),
            "the superseding binding is captured as left at a reload"
        );
    }

    /// The ordinary bind replaces a binding whose operation was left at a
    /// reload, as it replaces one whose registration was unregistered:
    /// nothing continues what the binding named. While the registry does
    /// not record the operation as left, sealed or not, the same binding is
    /// another incarnation and is refused.
    #[tokio::test]
    async fn an_ordinary_bind_replaces_a_binding_whose_operation_was_left_at_a_reload() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, _witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;
        let next = Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>;

        let refused = adapter
            .bind_session_registry(session_id.clone(), session_id.clone(), Arc::clone(&next))
            .expect_err("a binding that still names its operation is another incarnation");
        assert!(
            refused.to_string().contains("different operation-registry"),
            "{refused}"
        );
        registry
            .seal_owner_for_reload_required_discard_for_test()
            .expect("the reload seals the registry it replaces");
        let sealed = adapter
            .bind_session_registry(session_id.clone(), session_id.clone(), Arc::clone(&next))
            .expect_err("a sealed registry alone does not make the binding stale");
        assert!(
            sealed.to_string().contains("different operation-registry"),
            "{sealed}"
        );

        a_reload_leaves_the_operations_of(&registry);
        adapter
            .bind_session_registry(session_id.clone(), session_id.clone(), Arc::clone(&next))
            .expect("the ordinary bind replaces a binding whose operation was left");
        assert!(
            Arc::ptr_eq(
                &adapter
                    .binding_registry_for_test(&session_id)
                    .expect("the member is bound"),
                &next
            ),
            "the member's binding does not name the registry it was bound to"
        );
        assert!(
            !captured_as_left_at_reload(&adapter, &session_id),
            "the replacing binding is captured as left at a reload"
        );
    }

    /// The ordinary bind refuses a binding whose operation has ended, as it
    /// did: no operation of it was left at a reload, because none of its
    /// operations was running when the reload wrote its record. The sealed
    /// registry and its record change nothing of that, and the binding stays
    /// as it was.
    #[tokio::test]
    async fn an_ordinary_bind_refuses_a_binding_whose_operation_has_ended() {
        let adapter = MobOpsAdapter::new();
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (session_id, witness) = own_binding_with_its_reload_witness(&adapter, &registry).await;
        let next = Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>;
        registry
            .cancel_operation(
                witness.operation_id(),
                Some("the member's operation ends".to_string()),
            )
            .expect("the member's operation ends");
        a_reload_leaves_the_operations_of(&registry);

        let refused = adapter
            .bind_session_registry(session_id.clone(), session_id.clone(), Arc::clone(&next))
            .expect_err("a binding that holds no running operation is another incarnation");
        assert!(
            refused.to_string().contains("different operation-registry"),
            "{refused}"
        );
        assert!(
            !Arc::ptr_eq(
                &adapter
                    .binding_registry_for_test(&session_id)
                    .expect("the member is bound"),
                &next
            ),
            "the refused bind replaced the member's binding"
        );
    }
}
