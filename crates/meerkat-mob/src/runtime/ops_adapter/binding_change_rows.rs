//! What a call of the adapter does when the binding it works on changes
//! while it has let the bindings go.
//!
//! A call that changes an operations registry for a binding validates and
//! copies the binding under the bindings' lock, lets the bindings go for
//! the registry, and compares the binding with its copy under the lock
//! again before it changes the bindings. Each row here stops such a call
//! inside the registry, changes the bindings from another caller, lets the
//! call go on, and reads what it did.

use super::*;
use meerkat_core::comms::{PeerAddress, PeerId};
use meerkat_core::ops_lifecycle::{OperationCompletionWatch, OperationResult, OperationStatus};
use meerkat_runtime::RuntimeOpsLifecycleRegistry;

/// How long a row waits for an answer that must come at once.
const ROW_BOUND: std::time::Duration = std::time::Duration::from_secs(5);

/// Which call of a [`PausedRegistry`] a row can hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paused {
    Listing,
    Snapshot,
    Registration,
}

/// A row's hold on one call of a [`PausedRegistry`]: told when the call is
/// entered, and what the call waits for.
type Hold = (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>);

/// An operations registry one call of which a row can hold. Every call goes
/// to `inner`. Once the row asks for it, the next call of the chosen kind
/// tells the row it was entered and goes on only when the row lets it.
struct PausedRegistry {
    inner: RuntimeOpsLifecycleRegistry,
    paused: Paused,
    hold: Mutex<Option<Hold>>,
    refuses_registration: bool,
}

impl PausedRegistry {
    fn new(paused: Paused) -> Arc<Self> {
        Arc::new(Self {
            inner: RuntimeOpsLifecycleRegistry::new(),
            paused,
            hold: Mutex::new(None),
            refuses_registration: false,
        })
    }

    /// A registry that refuses every registration.
    fn refusing_registration() -> Arc<Self> {
        Arc::new(Self {
            inner: RuntimeOpsLifecycleRegistry::new(),
            paused: Paused::Registration,
            hold: Mutex::new(None),
            refuses_registration: true,
        })
    }

    /// Hold the next call of the chosen kind. The receiver is told when the
    /// call is entered; the call goes on when the sender is dropped.
    fn hold_the_next_call(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (entered_tx, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        *self
            .hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered_tx, released));
        (entered, release)
    }

    fn pause(&self, call: Paused) {
        if call != self.paused {
            return;
        }
        let hold = self
            .hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((entered, released)) = hold {
            let _ = entered.send(());
            let _ = released.recv();
        }
    }
}

impl OpsLifecycleRegistry for PausedRegistry {
    fn register_operation(&self, spec: OperationSpec) -> Result<(), OpsLifecycleError> {
        self.pause(Paused::Registration);
        if self.refuses_registration {
            return Err(OpsLifecycleError::Internal(
                "this registry refuses registrations".into(),
            ));
        }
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
    ) -> Result<OperationCompletionWatch, OpsLifecycleError> {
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
        result: OperationResult,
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
        self.pause(Paused::Snapshot);
        self.inner.snapshot(id)
    }
    fn list_operations(&self) -> Result<Vec<OperationLifecycleSnapshot>, OpsLifecycleError> {
        self.pause(Paused::Listing);
        self.inner.list_operations()
    }
    fn terminate_owner(&self, reason: String) -> Result<(), OpsLifecycleError> {
        self.inner.terminate_owner(reason)
    }
    fn classify_operation_terminality(
        &self,
        id: &OperationId,
        status: OperationStatus,
    ) -> Result<bool, OpsLifecycleError> {
        self.inner.classify_operation_terminality(id, status)
    }
    fn classify_operation_transition_idempotence(
        &self,
        id: &OperationId,
        action: OperationLifecycleAction,
    ) -> Result<bool, OpsLifecycleError> {
        self.inner
            .classify_operation_transition_idempotence(id, action)
    }
}

/// An owner session, its registry (one call of which the row can hold) and
/// an adapter.
struct Fixture {
    adapter: Arc<MobOpsAdapter>,
    owner: SessionId,
    paused: Arc<PausedRegistry>,
    registry: Arc<dyn OpsLifecycleRegistry>,
}

impl Fixture {
    fn new(paused: Paused) -> Self {
        let paused = PausedRegistry::new(paused);
        Self {
            adapter: Arc::new(MobOpsAdapter::new()),
            owner: SessionId::new(),
            registry: Arc::clone(&paused) as Arc<dyn OpsLifecycleRegistry>,
            paused,
        }
    }

    /// A member session bound under the owner from an owner context, with
    /// its operation running in the owner's registry.
    async fn member(&self, name: &str) -> (SessionId, OperationId) {
        let member = SessionId::new();
        self.adapter
            .bind_session_registry(
                member.clone(),
                self.owner.clone(),
                Arc::clone(&self.registry),
            )
            .expect("bind the member under its owner");
        let operation_id = self
            .adapter
            .mark_member_provisioned(&member, name)
            .await
            .expect("the member's operation runs");
        (member, operation_id)
    }

    /// Start `call` on a thread of its own with the next call of the chosen
    /// kind held, and answer once the call is inside the registry: the
    /// thread, and what lets the registry go on.
    fn stopped_in_the_registry<R: Send + 'static>(
        &self,
        call: impl FnOnce(&MobOpsAdapter) -> R + Send + 'static,
    ) -> (std::thread::JoinHandle<R>, std::sync::mpsc::Sender<()>) {
        let (entered, release) = self.paused.hold_the_next_call();
        let calling = std::thread::spawn({
            let adapter = Arc::clone(&self.adapter);
            move || call(&adapter)
        });
        entered
            .recv_timeout(ROW_BOUND)
            .expect("the call reaches the registry");
        (calling, release)
    }

    /// Change the bindings from another caller, on a thread of its own:
    /// `false` when the change did not get the bindings within the row's
    /// bound.
    fn meanwhile(&self, change: impl FnOnce(&MobOpsAdapter) + Send + 'static) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn({
            let adapter = Arc::clone(&self.adapter);
            move || {
                change(&adapter);
                let _ = tx.send(());
            }
        });
        rx.recv_timeout(ROW_BOUND).is_ok()
    }

    /// The operations of the owner's registry that have not ended.
    fn live_operations(&self) -> usize {
        self.registry
            .list_operations()
            .expect("the registry lists its operations")
            .iter()
            .filter(|snapshot| !snapshot.terminal)
            .count()
    }

    fn status_of(&self, operation_id: &OperationId) -> Option<OperationStatus> {
        self.registry
            .snapshot(operation_id)
            .expect("the registry answers a snapshot")
            .map(|snapshot| snapshot.status)
    }
}

/// Replace `member`'s binding with another incarnation, bound under
/// `owner` in a registry of its own.
fn rebind(adapter: &MobOpsAdapter, member: &SessionId, owner: &SessionId) {
    adapter
        .clear_member_binding(&MemberOpsKey::Session(member.clone()))
        .expect("the binding is cleared");
    adapter
        .bind_session_registry(
            member.clone(),
            owner.clone(),
            Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
        )
        .expect("another incarnation is bound");
}

/// A binding that is replaced while a spawn rollback settles the
/// coordinator's operation is not the rollback's to remove: the rollback
/// fails closed, the replacement stays, and the settlement stands.
#[tokio::test]
async fn a_binding_replaced_during_a_spawn_rollbacks_settlement_is_left_alone() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (member, operation_id) = fixture.member("mob/member/rolled-back").await;
    let witness = fixture.adapter.capture_session_binding_witness(&member);
    let (rolling_back, release) = fixture.stopped_in_the_registry({
        let member = member.clone();
        let operation_id = operation_id.clone();
        move |adapter| {
            adapter.clear_session_binding_for_spawn_rollback(&member, witness, Some(&operation_id))
        }
    });

    let other_owner = SessionId::new();
    let changed = fixture.meanwhile({
        let member = member.clone();
        let other_owner = other_owner.clone();
        move |adapter| rebind(adapter, &member, &other_owner)
    });
    drop(release);
    let released = rolling_back.join().expect("the rollback's thread");

    assert!(
        changed,
        "the bindings are not held while the settlement is in the registry"
    );
    let refused = released.expect_err("a binding replaced meanwhile is not removed");
    assert!(
        refused
            .to_string()
            .contains("changed while the resumed spawn rollback settled its operation"),
        "{refused}"
    );
    assert_eq!(
        fixture.status_of(&operation_id),
        Some(OperationStatus::Retired),
        "the settlement stands"
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![member],
        "the replacement binding is left alone"
    );
}

/// A binding that is removed while a spawn rollback settles the
/// coordinator's operation leaves the rollback nothing to remove: it
/// answers as it does when it removed the binding itself.
#[tokio::test]
async fn a_binding_removed_during_a_spawn_rollbacks_settlement_is_answered_as_cleared() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (member, operation_id) = fixture.member("mob/member/rolled-back").await;
    let witness = fixture.adapter.capture_session_binding_witness(&member);
    let (rolling_back, release) = fixture.stopped_in_the_registry({
        let member = member.clone();
        let operation_id = operation_id.clone();
        move |adapter| {
            adapter.clear_session_binding_for_spawn_rollback(&member, witness, Some(&operation_id))
        }
    });

    let changed = fixture.meanwhile({
        let member = member.clone();
        move |adapter| {
            adapter
                .clear_member_binding(&MemberOpsKey::Session(member))
                .expect("the binding is cleared");
        }
    });
    drop(release);
    let released = rolling_back.join().expect("the rollback's thread");

    assert!(changed);
    assert!(
        matches!(
            &released,
            Ok(SpawnRollbackSessionBindingRelease::ClearedParentOwner {
                settlement: ParentOperationSettlement::Terminalized(settled),
                ..
            }) if settled == &operation_id
        ),
        "{released:?}"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&member));
}

/// A binding that is removed and bound again while a spawn rollback
/// settles, under the same owner in the same registry, and published again,
/// equals the rollback's copy in every field but its incarnation. It is
/// another binding all the same, and not the rollback's to remove: the
/// rollback fails closed, and the member goes on reporting to its owner.
#[tokio::test]
async fn a_binding_bound_again_with_equal_fields_during_a_spawn_rollback_is_left_alone() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (member, operation_id) = fixture.member("mob/member/rolled-back").await;
    let witness = fixture.adapter.capture_session_binding_witness(&member);
    let (rolling_back, release) = fixture.stopped_in_the_registry({
        let member = member.clone();
        let operation_id = operation_id.clone();
        move |adapter| {
            adapter.clear_session_binding_for_spawn_rollback(&member, witness, Some(&operation_id))
        }
    });

    let changed = fixture.meanwhile({
        let member = member.clone();
        let owner = fixture.owner.clone();
        let registry = Arc::clone(&fixture.registry);
        move |adapter| {
            adapter
                .clear_member_binding(&MemberOpsKey::Session(member.clone()))
                .expect("the binding is cleared");
            adapter
                .bind_session_registry(member.clone(), owner, registry)
                .expect("the member is bound again under the same owner and registry");
            // Published again, as the first binding was: the member's
            // operation still runs, so this replays it.
            tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a runtime for the provision")
                .block_on(adapter.mark_member_provisioned(&member, "mob/member/rolled-back"))
                .expect("the member's binding is published again");
        }
    });
    drop(release);
    let released = rolling_back.join().expect("the rollback's thread");

    assert!(
        changed,
        "the bindings are not held while the settlement is in the registry"
    );
    let refused = released.expect_err("a binding bound again meanwhile is not removed");
    assert!(
        refused
            .to_string()
            .contains("changed while the resumed spawn rollback settled its operation"),
        "{refused}"
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![member],
        "the binding bound again is left alone, and the member reports to its owner"
    );
}

/// A successor that is bound while a repoint changes the coordinator's
/// registry keeps its binding, as a successor that was bound before: the
/// operation the repoint registered for it is retired again, the
/// superseded operation is retired, and the superseded binding is dropped.
#[tokio::test]
async fn a_successor_bound_during_a_repoint_keeps_its_binding() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    let changed = fixture.meanwhile({
        let successor = successor.clone();
        move |adapter| {
            adapter
                .bind_session_registry(
                    successor.clone(),
                    successor,
                    Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
                )
                .expect("the successor is bound under its own session");
        }
    });
    drop(release);
    let repointed = repointing.join().expect("the repoint's thread");

    assert!(changed);
    assert!(
        matches!(
            &repointed,
            Ok(SessionRepointOpsBinding::SuccessorAlreadyBound {
                retired_operation_id: retired,
                ..
            }) if retired == &retired_operation_id
        ),
        "{repointed:?}"
    );
    assert_eq!(
        fixture.live_operations(),
        0,
        "the superseded operation is retired, and so is the one registered for the successor"
    );
    assert!(
        fixture
            .adapter
            .sessions_reporting_to(&fixture.owner)
            .is_empty(),
        "the superseded binding is dropped and the successor reports to nobody else"
    );
    assert!(fixture.adapter.has_session_binding_for_test(&successor));
}

/// A superseded binding that is replaced while a repoint changes the
/// coordinator's registry is not the repoint's to move: the repoint fails
/// closed, the operation it registered for the successor is retired again,
/// and the successor is not bound.
#[tokio::test]
async fn a_superseded_binding_replaced_during_a_repoint_is_left_alone() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, _) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    let other_owner = SessionId::new();
    let changed = fixture.meanwhile({
        let superseded = superseded.clone();
        let other_owner = other_owner.clone();
        move |adapter| rebind(adapter, &superseded, &other_owner)
    });
    drop(release);
    let repointed = repointing.join().expect("the repoint's thread");

    assert!(changed);
    let refused = repointed.expect_err("a superseded binding replaced meanwhile is not moved");
    assert!(
        refused
            .to_string()
            .contains("changed during explicit-resume repoint"),
        "{refused}"
    );
    assert_eq!(
        fixture.live_operations(),
        0,
        "the operation registered for the successor is retired again"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![superseded],
        "the replacement binding is left alone"
    );
}

/// A superseded binding that goes while a repoint is in the coordinator's
/// registry, with no successor bound, takes with it what the repoint was
/// moving: the repoint fails closed, the operation it registered for the
/// successor is ended again, and the successor is not bound.
#[tokio::test]
async fn a_superseded_binding_that_goes_during_a_repoint_fails_it_closed() {
    let fixture = Fixture::new(Paused::Registration);
    let (superseded, _) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    let changed = fixture.meanwhile({
        let superseded = superseded.clone();
        move |adapter| {
            adapter
                .clear_member_binding(&MemberOpsKey::Session(superseded))
                .expect("the superseded binding is cleared");
        }
    });
    drop(release);
    let repointed = repointing.join().expect("the repoint's thread");

    assert!(changed);
    let refused = repointed.expect_err("a superseded binding that went meanwhile is not moved");
    assert!(
        refused
            .to_string()
            .contains("changed during explicit-resume repoint"),
        "{refused}"
    );
    assert_eq!(
        fixture.live_operations(),
        0,
        "the superseded operation is retired, and the one registered for the successor is ended again"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
}

/// A parent-owned binding that is set aside for its owner's rebuild while
/// a revival reads the owner's registry is gone when the revival comes
/// back: the revival binds the member under its own session, as it does
/// for a member without a binding.
#[tokio::test]
async fn a_binding_set_aside_during_a_revival_is_bound_as_a_member_without_one() {
    let fixture = Fixture::new(Paused::Listing);
    let (revived, _) = fixture.member("mob/member/revived").await;
    let observed = fixture.adapter.capture_session_binding_witness(&revived);
    let (reviving, release) = fixture.stopped_in_the_registry({
        let revived = revived.clone();
        move |adapter| {
            adapter.bind_session_registry_for_revival(
                revived.clone(),
                observed.as_ref(),
                revived,
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
        }
    });

    let changed = fixture.meanwhile({
        let owner = fixture.owner.clone();
        let registry = Arc::clone(&fixture.registry);
        move |adapter| adapter.set_aside_reporters_for_rebuild(&owner, &registry)
    });
    drop(release);
    let bound = reviving.join().expect("the revival's thread");

    assert!(changed);
    assert!(
        matches!(&bound, Ok(RevivedSessionOpsBinding::Generated)),
        "{bound:?}"
    );
    assert!(
        fixture
            .adapter
            .sessions_reporting_to(&fixture.owner)
            .is_empty(),
        "the member no longer waits for its owner's rebuild"
    );
    assert!(fixture.adapter.has_session_binding_for_test(&revived));
}

/// A parent-owned binding that is replaced while a revival reads the
/// owner's registry fails the revival closed, and the replacement stays.
#[tokio::test]
async fn a_binding_replaced_during_a_revival_is_left_alone() {
    let fixture = Fixture::new(Paused::Listing);
    let (revived, _) = fixture.member("mob/member/revived").await;
    let observed = fixture.adapter.capture_session_binding_witness(&revived);
    let (reviving, release) = fixture.stopped_in_the_registry({
        let revived = revived.clone();
        move |adapter| {
            adapter.bind_session_registry_for_revival(
                revived.clone(),
                observed.as_ref(),
                revived,
                Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            )
        }
    });

    let other_owner = SessionId::new();
    let changed = fixture.meanwhile({
        let revived = revived.clone();
        let other_owner = other_owner.clone();
        move |adapter| rebind(adapter, &revived, &other_owner)
    });
    drop(release);
    let bound = reviving.join().expect("the revival's thread");

    assert!(changed);
    let refused = bound.expect_err("a binding replaced meanwhile fails the revival closed");
    assert!(
        refused
            .to_string()
            .contains("changed while a member revival read its owner's registry"),
        "{refused}"
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![revived],
        "the replacement binding is left alone"
    );
}

/// A provision claim that comes in while a recovered member's operation is
/// retired is refused by the retirement afterwards: the retirement of the
/// exact operation stands, and the call fails closed.
#[tokio::test]
async fn a_claim_taken_during_a_recovered_retirement_fails_it_closed() {
    let fixture = Fixture::new(Paused::Listing);
    let (recovered, operation_id) = fixture.member("mob/member/recovered").await;
    let ReloadRequiredSessionBindingCapture::Witnessed(expected) = fixture
        .adapter
        .capture_reload_required_session_binding_witness(&recovered)
        .expect("the recovered binding is captured")
    else {
        panic!("the recovered binding holds its operation");
    };
    let (retiring, release) = fixture.stopped_in_the_registry({
        let recovered = recovered.clone();
        let registry = Arc::clone(&fixture.registry);
        move |adapter| {
            adapter.mark_recovered_session_binding_retired_exact(&recovered, &expected, &registry)
        }
    });

    let changed = fixture.meanwhile({
        let recovered = recovered.clone();
        move |adapter| {
            adapter
                .member_bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .active
                .get_mut(&MemberOpsKey::Session(recovered))
                .expect("the recovered binding")
                .provision_claim = Some(uuid::Uuid::new_v4());
        }
    });
    drop(release);
    let retired = retiring.join().expect("the retirement's thread");

    assert!(changed);
    let refused = retired.expect_err("a claim taken meanwhile fails the retirement closed");
    assert!(
        refused
            .to_string()
            .contains("changed while its operation was retired"),
        "{refused}"
    );
    assert_eq!(
        fixture.status_of(&operation_id),
        Some(OperationStatus::Retired),
        "the retirement stands"
    );
}

fn peer_member(peer_id: PeerId, address: &str) -> (MemberRef, OperationSource) {
    let address = PeerAddress::parse(address).unwrap();
    (
        MemberRef::BackendPeer {
            peer_id: peer_id.to_string(),
            address: address.to_string(),
            pubkey: [7u8; 32],
            bootstrap_token: None,
            session_id: None,
        },
        OperationSource::backend_peer(peer_id, address),
    )
}

/// While a reservation's operation is being registered, the peer identity
/// is taken: a second attempt at it is refused, and the first completes.
#[test]
fn a_second_attempt_during_a_reservations_registration_is_refused() {
    let fixture = Fixture::new(Paused::Registration);
    let peer_id = PeerId::new();
    let (first_ref, first_source) = peer_member(peer_id, "inproc://reserved-first");
    let (second_ref, second_source) = peer_member(peer_id, "inproc://reserved-second");
    let (reserving, release) = fixture.stopped_in_the_registry({
        let owner = fixture.owner.clone();
        let registry = Arc::clone(&fixture.registry);
        move |adapter| {
            adapter.reserve_generic_member_provision(
                &first_ref,
                owner,
                registry,
                "mob/profile/first",
                first_source,
            )
        }
    });

    let (second_tx, second) = std::sync::mpsc::channel();
    let asked = fixture.meanwhile({
        let owner = fixture.owner.clone();
        move |adapter| {
            let _ = second_tx.send(
                adapter
                    .reserve_generic_member_provision(
                        &second_ref,
                        owner,
                        Arc::new(RuntimeOpsLifecycleRegistry::new())
                            as Arc<dyn OpsLifecycleRegistry>,
                        "mob/profile/second",
                        second_source,
                    )
                    .map_err(|error| error.to_string()),
            );
        }
    });
    drop(release);
    let reserved = reserving.join().expect("the reservation's thread");

    assert!(asked);
    let refused = second
        .recv_timeout(ROW_BOUND)
        .expect("the second attempt answers")
        .expect_err("the peer identity is reserved while its operation is registered");
    assert!(refused.contains("already reserved or bound"), "{refused}");
    let operation_id = reserved.expect("the first attempt completes");
    assert_eq!(
        fixture.status_of(&operation_id),
        Some(OperationStatus::Provisioning)
    );
}

/// A reservation whose registration the registry refuses takes its
/// reservation out again: the peer identity is free for the next attempt.
#[test]
fn a_refused_registration_takes_its_reservation_out_again() {
    let adapter = MobOpsAdapter::new();
    let owner = SessionId::new();
    let peer_id = PeerId::new();
    let (member_ref, source) = peer_member(peer_id, "inproc://reservation-refused");

    let refused = adapter
        .reserve_generic_member_provision(
            &member_ref,
            owner.clone(),
            PausedRegistry::refusing_registration() as Arc<dyn OpsLifecycleRegistry>,
            "mob/profile/refused",
            source.clone(),
        )
        .expect_err("the registry refuses the registration");
    assert!(
        refused.to_string().contains("refuses registrations"),
        "{refused}"
    );

    let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
    let operation_id = adapter
        .reserve_generic_member_provision(
            &member_ref,
            owner,
            Arc::clone(&registry) as Arc<dyn OpsLifecycleRegistry>,
            "mob/profile/next",
            source,
        )
        .expect("the peer identity is free for the next attempt");
    assert!(registry.snapshot(&operation_id).unwrap().is_some());
}

/// A reservation that is replaced while its operation is being registered
/// is not the first attempt's to take out when the registry then refuses
/// the registration: a reservation is taken out by its incarnation, and the
/// one that replaced it stays.
#[test]
fn a_reservation_replaced_during_a_refused_registration_is_left_alone() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let owner = SessionId::new();
    let refusing = PausedRegistry::refusing_registration();
    let (member_ref, source) = peer_member(PeerId::new(), "inproc://reservation-replaced");
    let member_key =
        MobOpsAdapter::require_member_key(&member_ref, "reserve").expect("a peer member's key");

    let (entered, release) = refusing.hold_the_next_call();
    let reserving = std::thread::spawn({
        let adapter = Arc::clone(&adapter);
        let owner = owner.clone();
        let member_ref = member_ref.clone();
        let source = source.clone();
        let refusing = Arc::clone(&refusing) as Arc<dyn OpsLifecycleRegistry>;
        move || {
            adapter.reserve_generic_member_provision(
                &member_ref,
                owner,
                refusing,
                "mob/profile/first",
                source,
            )
        }
    });
    entered
        .recv_timeout(ROW_BOUND)
        .expect("the first attempt reaches the registry");

    adapter
        .clear_member_binding(&member_key)
        .expect("the first reservation is cleared");
    let replacement = adapter
        .reserve_generic_member_provision(
            &member_ref,
            owner,
            Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
            "mob/profile/second",
            source,
        )
        .expect("the peer identity is reserved again");
    drop(release);
    let refused = reserving
        .join()
        .expect("the first attempt's thread")
        .expect_err("the registry refuses the first attempt's registration");

    assert!(
        refused.to_string().contains("refuses registrations"),
        "{refused}"
    );
    let reserved_now = adapter
        .member_bindings
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .active
        .get(&member_key)
        .and_then(|binding| binding.exact_operation_id.clone());
    assert_eq!(
        reserved_now,
        Some(replacement),
        "the reservation that replaced the first one stays"
    );
}
