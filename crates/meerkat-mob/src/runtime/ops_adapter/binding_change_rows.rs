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
/// tells the row it was entered and goes on only when the row lets it. A row
/// can also have it refuse retirements, and it counts the registrations it
/// was asked for.
struct PausedRegistry {
    inner: RuntimeOpsLifecycleRegistry,
    paused: Paused,
    hold: Mutex<Option<Hold>>,
    refuses_registration: std::sync::atomic::AtomicBool,
    /// While `Some`: every retirement is refused, but that of the
    /// operations listed.
    retirements_refused_except: Mutex<Option<Vec<OperationId>>>,
    registrations: std::sync::atomic::AtomicUsize,
}

impl PausedRegistry {
    fn new(paused: Paused) -> Arc<Self> {
        Arc::new(Self {
            inner: RuntimeOpsLifecycleRegistry::new(),
            paused,
            hold: Mutex::new(None),
            refuses_registration: std::sync::atomic::AtomicBool::new(false),
            retirements_refused_except: Mutex::new(None),
            registrations: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// A registry that refuses every registration.
    fn refusing_registration() -> Arc<Self> {
        let registry = Self::new(Paused::Registration);
        registry.refuse_registrations();
        registry
    }

    /// From now on refuse every registration.
    fn refuse_registrations(&self) {
        self.refuses_registration
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// From now on refuse every retirement, as a registry whose store does
    /// not take the write does, but that of the operations in `kept`.
    fn refuse_retirements_except(&self, kept: &[&OperationId]) {
        *self
            .retirements_refused_except
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(kept.iter().map(|id| (*id).clone()).collect());
    }

    /// Take retirements again.
    fn accept_retirements(&self) {
        *self
            .retirements_refused_except
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn retirement_refused(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        let refused = self
            .retirements_refused_except
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|kept| !kept.contains(id));
        if refused {
            return Err(OpsLifecycleError::Internal(
                "this registry refuses this retirement".into(),
            ));
        }
        Ok(())
    }

    /// How many registrations this registry was asked for.
    fn registrations(&self) -> usize {
        self.registrations.load(std::sync::atomic::Ordering::SeqCst)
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
        self.registrations
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.pause(Paused::Registration);
        if self
            .refuses_registration
            .load(std::sync::atomic::Ordering::SeqCst)
        {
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
    fn operation_left_at_owner_reload(&self, id: &OperationId) -> Result<bool, OpsLifecycleError> {
        self.inner.operation_left_at_owner_reload(id)
    }
    fn request_retire(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        self.retirement_refused(id)?;
        self.inner.request_retire(id)
    }
    fn mark_retired(&self, id: &OperationId) -> Result<(), OpsLifecycleError> {
        self.retirement_refused(id)?;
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

    /// The operations of the owner's registry that have not ended and that
    /// no binding of the adapter names: nothing ends such an operation
    /// before its owner's registration does.
    fn live_operations_no_binding_names(&self) -> usize {
        let live = self
            .registry
            .list_operations()
            .expect("the registry lists its operations");
        let bindings = self
            .adapter
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.iter()
            .filter(|snapshot| !snapshot.terminal)
            .filter(|snapshot| {
                !bindings.active.values().any(|binding| {
                    Arc::ptr_eq(&binding.registry, &self.registry)
                        && MobOpsAdapter::snapshot_matches_binding(binding, snapshot)
                })
            })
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

/// A superseded binding that is replaced before a repoint has registered
/// anything is not the repoint's to move: the repoint fails closed and has
/// changed nothing. Nothing is registered for the successor, the successor
/// is not bound, and the superseded operation is as it was.
#[tokio::test]
async fn a_superseded_binding_replaced_before_a_repoint_registers_is_left_alone() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let registered_before = fixture.paused.registrations();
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
        fixture.paused.registrations(),
        registered_before,
        "nothing is registered for the successor"
    );
    assert_eq!(
        fixture.status_of(&retired_operation_id),
        Some(OperationStatus::Running),
        "the superseded operation is as it was"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![superseded],
        "the replacement binding is left alone"
    );
}

/// A superseded binding that is replaced while a repoint is in the
/// coordinator's registry for the successor is not the repoint's to move:
/// the repoint fails closed, the operation it registered for the successor
/// is ended again, and the successor's key is let go. The retirement of the
/// superseded operation, which the registry took, stands.
#[tokio::test]
async fn a_superseded_binding_replaced_during_a_repoints_registry_work_is_left_alone() {
    let fixture = Fixture::new(Paused::Registration);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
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
        fixture.status_of(&retired_operation_id),
        Some(OperationStatus::Retired),
        "the retirement of the superseded operation stands"
    );
    assert_eq!(
        fixture.live_operations(),
        0,
        "the operation registered for the successor is ended again"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![superseded],
        "the replacement binding is left alone"
    );
    // The key is let go: the successor can be bound again.
    bind_under_its_own_session(&fixture.adapter, &successor);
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
    // The key is let go: the successor can be bound again.
    bind_under_its_own_session(&fixture.adapter, &successor);
}

/// A repoint whose registry refuses the registration of the successor's
/// operation answers the refusal and has changed nothing: the superseded
/// binding names its operation, which still runs, and the successor's key
/// is let go.
#[tokio::test]
async fn a_refused_registration_leaves_a_repoint_undone_and_lets_the_key_go() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    fixture.paused.refuse_registrations();

    let refused = fixture
        .adapter
        .repoint_parent_owned_session_binding(&superseded, &successor)
        .expect_err("the registry refuses the registration");
    assert!(
        refused.to_string().contains("refuses registrations"),
        "{refused}"
    );
    assert_eq!(
        fixture.status_of(&retired_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(fixture.live_operations(), 1);
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![superseded],
        "the superseded binding is as it was"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
    // The key is let go: the successor can be bound again.
    bind_under_its_own_session(&fixture.adapter, &successor);
}

/// Bind `successor` under its own session in a registry of its own, as a
/// caller other than the repoint does.
fn bind_under_its_own_session(adapter: &MobOpsAdapter, successor: &SessionId) {
    adapter
        .bind_session_registry(
            successor.clone(),
            successor.clone(),
            Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>,
        )
        .expect("the successor is bound under its own session");
}

/// A successor that is bound while a repoint reads the coordinator's
/// registry, before the repoint has registered anything, keeps its binding
/// and has nothing registered for it: the repoint does what it does for a
/// successor that was bound before it began, retires the superseded
/// operation and drops the superseded binding. The registry here refuses
/// every retirement but the superseded operation's, and there is no other
/// operation for a refusal to leave behind.
#[tokio::test]
async fn a_successor_bound_before_a_repoint_registers_has_nothing_registered_for_it() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let registered_before = fixture.paused.registrations();
    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    let changed = fixture.meanwhile({
        let successor = successor.clone();
        move |adapter| bind_under_its_own_session(adapter, &successor)
    });
    fixture
        .paused
        .refuse_retirements_except(&[&retired_operation_id]);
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
        fixture.paused.registrations(),
        registered_before,
        "nothing is registered for a successor that has a binding of its own"
    );
    assert_eq!(fixture.live_operations(), 0);
    assert!(
        fixture
            .adapter
            .sessions_reporting_to(&fixture.owner)
            .is_empty(),
        "the superseded binding is dropped and the successor reports to nobody else"
    );
    assert!(fixture.adapter.has_session_binding_for_test(&successor));
}

/// The registry refuses the retirement of the superseded operation while
/// the successor was bound meanwhile: the repoint answers the refusal and
/// has changed nothing. The superseded binding is in place and names its
/// operation, which still runs, and nothing was registered for the
/// successor. The same call of the adapter, made again once the registry
/// takes the retirement, completes. (The row makes that second call
/// itself. The mob's actor asks for a repoint of a pair once.)
#[tokio::test]
async fn a_refused_retirement_leaves_a_repoint_undone_and_the_same_call_made_again_completes() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    let registered_before = fixture.paused.registrations();
    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    let changed = fixture.meanwhile({
        let successor = successor.clone();
        move |adapter| bind_under_its_own_session(adapter, &successor)
    });
    fixture.paused.refuse_retirements_except(&[]);
    drop(release);
    let refused = repointing
        .join()
        .expect("the repoint's thread")
        .expect_err("the registry refuses the retirement");

    assert!(changed);
    assert!(
        refused.to_string().contains("refuses this retirement"),
        "{refused}"
    );
    assert_eq!(
        fixture.paused.registrations(),
        registered_before,
        "nothing was registered for the successor"
    );
    assert_eq!(
        fixture.status_of(&retired_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![superseded.clone()],
        "the superseded binding is as it was"
    );
    assert_eq!(fixture.live_operations_no_binding_names(), 0);

    fixture.paused.accept_retirements();
    let repointed = fixture
        .adapter
        .repoint_parent_owned_session_binding(&superseded, &successor);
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
    assert_eq!(fixture.live_operations(), 0);
    assert!(
        fixture
            .adapter
            .sessions_reporting_to(&fixture.owner)
            .is_empty()
    );
}

/// A repoint stopped inside the registration of its successor's operation:
/// it holds the successor's key, has registered nothing yet, and goes on
/// when the row lets it.
struct StoppedRepoint {
    fixture: Fixture,
    superseded: SessionId,
    successor: SessionId,
    retired_operation_id: OperationId,
    /// The registrations the owner's registry was asked for before the
    /// repoint's own.
    registered_before: usize,
    repointing: std::thread::JoinHandle<Result<SessionRepointOpsBinding, MobError>>,
    release: std::sync::mpsc::Sender<()>,
}

impl StoppedRepoint {
    async fn in_its_registration() -> Self {
        let fixture = Fixture::new(Paused::Registration);
        let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
        let successor = SessionId::new();
        let registered_before = fixture.paused.registrations();
        let (repointing, release) = fixture.stopped_in_the_registry({
            let superseded = superseded.clone();
            let successor = successor.clone();
            move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
        });
        Self {
            fixture,
            superseded,
            successor,
            retired_operation_id,
            registered_before,
            repointing,
            release,
        }
    }

    /// Let the repoint go on, and check that it moved the binding and that
    /// nothing else was registered meanwhile: the superseded operation
    /// retired, the one operation the repoint registered running for the
    /// successor, and the successor alone reporting to the owner.
    fn completes(self) {
        drop(self.release);
        let repointed = self.repointing.join().expect("the repoint's thread");
        let Ok(SessionRepointOpsBinding::TransferredParentOwner {
            retired_operation_id: retired,
            successor_operation_id,
            ..
        }) = &repointed
        else {
            panic!("the repoint moves the binding to the successor: {repointed:?}");
        };
        assert_eq!(retired, &self.retired_operation_id);
        assert_eq!(
            self.fixture.status_of(successor_operation_id),
            Some(OperationStatus::Running)
        );
        assert_eq!(
            self.fixture.paused.registrations(),
            self.registered_before + 1,
            "the repoint's registration is the only one"
        );
        assert_eq!(self.fixture.live_operations(), 1);
        assert_eq!(self.fixture.live_operations_no_binding_names(), 0);
        assert_eq!(
            self.fixture
                .adapter
                .sessions_reporting_to(&self.fixture.owner),
            vec![self.successor]
        );
    }
}

/// While a repoint is in the coordinator's registry for the successor it
/// holds the successor's key, and no caller binds the successor: a bind
/// under the successor's own session, the restore of an explicit resume
/// and the bind of a revival are each refused, and nothing is bound. The
/// repoint completes.
#[tokio::test]
async fn no_caller_binds_the_successor_while_a_repoint_is_in_the_registry() {
    let stopped = StoppedRepoint::in_its_registration().await;
    let adapter = &stopped.fixture.adapter;
    let successor = &stopped.successor;
    let a_registry_of_its_own =
        || Arc::new(RuntimeOpsLifecycleRegistry::new()) as Arc<dyn OpsLifecycleRegistry>;
    let held = "is the successor of an explicit-resume repoint in flight";

    let bound = adapter
        .bind_session_registry(
            successor.clone(),
            successor.clone(),
            a_registry_of_its_own(),
        )
        .expect_err("a bind of the successor is refused");
    assert!(bound.to_string().contains(held), "{bound}");
    let restored = adapter
        .restore_session_binding_for_explicit_resume(
            successor.clone(),
            successor.clone(),
            a_registry_of_its_own(),
        )
        .expect_err("the restore of an explicit resume is refused");
    assert!(restored.to_string().contains(held), "{restored}");
    let revived = adapter
        .bind_session_registry_for_revival(
            successor.clone(),
            None,
            successor.clone(),
            a_registry_of_its_own(),
        )
        .expect_err("the bind of a revival is refused");
    assert!(revived.to_string().contains(held), "{revived}");
    assert!(!adapter.has_session_binding_for_test(successor));

    stopped.completes();
}

/// A second repoint to a successor whose key another repoint holds is
/// refused before it has changed anything, and the first one completes.
#[tokio::test]
async fn a_second_repoint_to_a_held_successor_is_refused_untouched() {
    let stopped = StoppedRepoint::in_its_registration().await;
    let fixture = &stopped.fixture;
    let (other, other_operation_id) = fixture.member("mob/member/other").await;

    let refused = fixture
        .adapter
        .repoint_parent_owned_session_binding(&other, &stopped.successor)
        .expect_err("a successor another repoint holds is not this one's to bind");
    assert!(
        refused
            .to_string()
            .contains("is the successor of another explicit-resume repoint in flight"),
        "{refused}"
    );
    assert_eq!(
        fixture.status_of(&other_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        {
            let mut both = vec![stopped.superseded.clone(), other.clone()];
            both.sort();
            both
        },
        "both superseded bindings are as they were"
    );

    drop(stopped.release);
    let repointed = stopped.repointing.join().expect("the repoint's thread");
    assert!(
        matches!(
            &repointed,
            Ok(SessionRepointOpsBinding::TransferredParentOwner { .. })
        ),
        "{repointed:?}"
    );
    let mut reporters = vec![other, stopped.successor];
    reporters.sort();
    assert_eq!(
        stopped
            .fixture
            .adapter
            .sessions_reporting_to(&stopped.fixture.owner),
        reporters
    );
}

/// A session that was seated under another owner whose registration is
/// being rebuilt: its binding is set aside, and it waits for that owner's
/// rebuilt registration. Answers the other owner, the registry being
/// replaced and the session.
async fn a_session_waiting_for_another_owners_rebuild(
    adapter: &MobOpsAdapter,
) -> (SessionId, Arc<dyn OpsLifecycleRegistry>, SessionId) {
    let other_owner = SessionId::new();
    let other_registry: Arc<dyn OpsLifecycleRegistry> =
        Arc::new(RuntimeOpsLifecycleRegistry::new());
    let waiting = SessionId::new();
    adapter
        .bind_session_registry(
            waiting.clone(),
            other_owner.clone(),
            Arc::clone(&other_registry),
        )
        .expect("bind the session under another owner");
    adapter
        .mark_member_provisioned(&waiting, "mob/member/successor")
        .await
        .expect("the session's operation runs");
    adapter.set_aside_reporters_for_rebuild(&other_owner, &other_registry);
    assert!(!adapter.has_session_binding_for_test(&waiting));
    assert_eq!(
        adapter.sessions_reporting_to(&other_owner),
        vec![waiting.clone()],
        "the session waits for its owner's rebuilt registration"
    );
    (other_owner, other_registry, waiting)
}

/// A session that waits for the rebuilt registration of the owner it was
/// seated under, and whose key a repoint holds as its successor, is not
/// bound when that owner's registration is published: the publication
/// binds no session a repoint holds. The repoint then binds it under the
/// coordinator, as it does when the publication comes after it.
#[tokio::test]
async fn a_held_successor_that_waits_for_its_owners_rebuild_is_not_bound_by_the_publication() {
    let fixture = Fixture::new(Paused::Registration);
    let (superseded, _) = fixture.member("mob/member/superseded").await;
    let (other_owner, _, successor) =
        a_session_waiting_for_another_owners_rebuild(&fixture.adapter).await;

    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });
    let rebuilt: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
    fixture
        .adapter
        .owner_registration_published(&other_owner, &rebuilt);
    assert!(
        !fixture.adapter.has_session_binding_for_test(&successor),
        "the publication binds no session a repoint holds"
    );
    drop(release);
    let repointed = repointing.join().expect("the repoint's thread");

    assert!(
        matches!(
            &repointed,
            Ok(SessionRepointOpsBinding::TransferredParentOwner { .. })
        ),
        "{repointed:?}"
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![successor]
    );
    assert!(
        fixture
            .adapter
            .sessions_reporting_to(&other_owner)
            .is_empty()
    );
}

/// The other half: the repoint gives up. The session it held was kept from
/// its owner's publication meanwhile, and nothing publishes that
/// registration again. So the repoint, when it lets the key go, makes up
/// for the publication: the session is bound under the rebuilt
/// registration and its reports are taken, as when the publication comes
/// after a repoint that gave up. It does not go on waiting for a
/// publication that has happened.
#[tokio::test]
async fn a_held_successor_kept_from_its_owners_publication_is_restored_when_the_repoint_gives_up() {
    let fixture = Fixture::new(Paused::Registration);
    let (superseded, superseded_operation_id) = fixture.member("mob/member/superseded").await;
    let (other_owner, _, successor) =
        a_session_waiting_for_another_owners_rebuild(&fixture.adapter).await;

    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });
    let rebuilt: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
    fixture
        .adapter
        .owner_registration_published(&other_owner, &rebuilt);
    assert!(
        !fixture.adapter.has_session_binding_for_test(&successor),
        "the publication binds no session a repoint holds"
    );
    fixture.paused.refuse_registrations();
    drop(release);
    repointing
        .join()
        .expect("the repoint's thread")
        .expect_err("a refused registration fails the repoint");

    // The repoint changed nothing of its own.
    assert_eq!(
        fixture.status_of(&superseded_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![superseded]
    );
    // The session it kept from the publication is where the publication
    // would have put it.
    let bound = fixture
        .adapter
        .binding_registry_for_test(&successor)
        .expect("the session is bound once the repoint has let its key go");
    assert!(
        Arc::ptr_eq(&bound, &rebuilt),
        "it is bound under its owner's rebuilt registration"
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&other_owner),
        vec![successor.clone()]
    );
    fixture
        .adapter
        .report_member_progress(
            &MemberRef::from_bridge_session_id(successor),
            "after the repoint gave up",
        )
        .await
        .expect("its report is taken, not held for a publication that has happened");
}

/// A publication the session was kept from is made up for only while it is
/// the owner's registration. The owner's registration is replaced again
/// while the repoint still holds the session: the repoint that gives up
/// then binds the session nowhere, and it goes on waiting, for the
/// registration that is published next.
#[tokio::test]
async fn a_publication_replaced_again_during_a_repoint_is_not_made_up_for_when_the_repoint_gives_up()
 {
    let fixture = Fixture::new(Paused::Registration);
    let (superseded, _) = fixture.member("mob/member/superseded").await;
    let (other_owner, _, successor) =
        a_session_waiting_for_another_owners_rebuild(&fixture.adapter).await;

    let (repointing, release) = fixture.stopped_in_the_registry({
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });
    let rebuilt: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
    fixture
        .adapter
        .owner_registration_published(&other_owner, &rebuilt);
    // That registration is replaced in its turn.
    fixture
        .adapter
        .set_aside_reporters_for_rebuild(&other_owner, &rebuilt);
    fixture.paused.refuse_registrations();
    drop(release);
    repointing
        .join()
        .expect("the repoint's thread")
        .expect_err("a refused registration fails the repoint");

    assert!(
        !fixture.adapter.has_session_binding_for_test(&successor),
        "a registration that is being replaced binds nobody"
    );
    let member = MemberRef::from_bridge_session_id(successor.clone());
    assert!(matches!(
        fixture
            .adapter
            .report_member_progress(&member, "while the owner is rebuilt again")
            .await,
        Err(MobError::LifecycleOperationPending { .. })
    ));

    let rebuilt_again: Arc<dyn OpsLifecycleRegistry> = Arc::new(RuntimeOpsLifecycleRegistry::new());
    fixture
        .adapter
        .owner_registration_published(&other_owner, &rebuilt_again);
    let bound = fixture
        .adapter
        .binding_registry_for_test(&successor)
        .expect("the next publication binds the session");
    assert!(Arc::ptr_eq(&bound, &rebuilt_again));
    fixture
        .adapter
        .report_member_progress(&member, "after the next publication")
        .await
        .expect("its report is taken");
}

/// A repoint's hold that has bound its successor has let the key go for
/// good. When it is dropped, a key that a later repoint holds for the same
/// session is that repoint's and stays. A hold that gives up takes its own
/// key out.
#[test]
fn a_hold_that_bound_its_successor_leaves_a_later_hold_of_the_same_key_alone() {
    let adapter = MobOpsAdapter::new();
    let successor = SessionId::new();
    let bindings = || {
        adapter
            .member_bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };

    bindings()
        .repoint_successors
        .insert(successor.clone(), None);
    let mut first = RepointSuccessorHold {
        member_bindings: &adapter.member_bindings,
        successor: &successor,
        held: true,
    };
    // The first repoint binds its successor: the key goes in that hold.
    bindings().repoint_successors.remove(&successor);
    first.bound();
    // A later repoint holds the same session before the first hold is
    // dropped.
    bindings()
        .repoint_successors
        .insert(successor.clone(), None);
    drop(first);
    assert!(
        bindings().repoint_successors.contains_key(&successor),
        "the later repoint's key stands"
    );

    let later = RepointSuccessorHold {
        member_bindings: &adapter.member_bindings,
        successor: &successor,
        held: true,
    };
    drop(later);
    assert!(
        !bindings().repoint_successors.contains_key(&successor),
        "a hold that gives up takes its key out"
    );
}

/// A lookup of the successor while a repoint is in the coordinator's
/// registry finds what it found before the repoint: no binding, no
/// operation, no status.
#[tokio::test]
async fn a_lookup_of_the_successor_during_a_repoint_finds_no_binding() {
    let stopped = StoppedRepoint::in_its_registration().await;
    let adapter = &stopped.fixture.adapter;
    let successor = &stopped.successor;

    assert!(!adapter.has_session_binding_for_test(successor));
    assert!(adapter.capture_session_binding_witness(successor).is_none());
    assert!(matches!(
        adapter.capture_reload_required_session_binding_witness(successor),
        Ok(ReloadRequiredSessionBindingCapture::NeverBound)
    ));
    assert_eq!(
        adapter.active_operation_id_for_session(successor).await,
        None
    );
    assert_eq!(
        adapter
            .operation_status_with_terminality(successor, &stopped.retired_operation_id)
            .expect("the status read answers"),
        None
    );

    stopped.completes();
}

/// A report for the successor while a repoint is in the coordinator's
/// registry is refused as for a session without a binding, and registers
/// nothing: neither a progress report nor a provision puts a second
/// operation next to the one the repoint registers, and a retirement finds
/// nothing to retire.
#[tokio::test]
async fn a_report_for_the_successor_during_a_repoint_is_refused_and_registers_nothing() {
    let stopped = StoppedRepoint::in_its_registration().await;
    let adapter = &stopped.fixture.adapter;
    let successor = &stopped.successor;
    let member = MemberRef::from_bridge_session_id(successor.clone());
    let unbound = "missing generated owner operation binding";

    let progress = adapter
        .report_member_progress(&member, "progress")
        .await
        .expect_err("a progress report for a session without a binding is refused");
    assert!(progress.to_string().contains(unbound), "{progress}");
    let provisioned = adapter
        .mark_member_provisioned(successor, "mob/member/superseded")
        .await
        .expect_err("a provision of a session without a binding is refused");
    assert!(provisioned.to_string().contains(unbound), "{provisioned}");
    let retired = adapter
        .mark_member_retired(&member)
        .await
        .expect_err("a retirement of a session without a binding is refused");
    assert!(retired.to_string().contains(unbound), "{retired}");

    stopped.completes();
}

/// The owner's reporters, read while a repoint is in the coordinator's
/// registry, are the ones of before the repoint: the superseded session,
/// and not the successor, which is not bound yet.
#[tokio::test]
async fn the_reporters_of_the_owner_during_a_repoint_are_as_before_it() {
    let stopped = StoppedRepoint::in_its_registration().await;

    assert_eq!(
        stopped
            .fixture
            .adapter
            .sessions_reporting_to(&stopped.fixture.owner),
        vec![stopped.superseded.clone()]
    );
    assert!(
        !stopped
            .fixture
            .adapter
            .session_reports_to_a_retired_owner(&stopped.successor)
    );

    stopped.completes();
}

/// The idle scan's read of every binding, made while a repoint is in the
/// coordinator's registry, holds the superseded session's binding and
/// nothing of the successor.
#[tokio::test]
async fn the_idle_scans_read_during_a_repoint_holds_nothing_of_the_successor() {
    let stopped = StoppedRepoint::in_its_registration().await;

    let owners = stopped
        .fixture
        .adapter
        .try_member_operation_owners()
        .expect("the bindings are not held while the repoint is in the registry");
    assert_eq!(
        owners,
        vec![(
            stopped.fixture.owner.clone(),
            OperationSource::session_child(stopped.superseded.clone())
        )]
    );

    stopped.completes();
}

/// A repoint whose registry refuses the retirement of the superseded
/// operation, and then the end of the operation registered for the
/// successor as well, answers both refusals and names the operation it
/// could not end. The bindings are as the repoint found them: the
/// superseded binding names its operation, which still runs, and the
/// successor has no binding. The operation registered for the successor
/// still runs and no binding names it: nothing ends it before its owner's
/// registration does.
#[tokio::test]
async fn a_repoint_whose_cleanup_is_refused_too_names_the_operation_it_leaves() {
    let fixture = Fixture::new(Paused::Snapshot);
    let (superseded, retired_operation_id) = fixture.member("mob/member/superseded").await;
    let successor = SessionId::new();
    fixture.paused.refuse_retirements_except(&[]);

    let refused = fixture
        .adapter
        .repoint_parent_owned_session_binding(&superseded, &successor)
        .expect_err("the registry refuses the retirement");
    assert!(
        refused.to_string().contains("cleanup also failed"),
        "{refused}"
    );
    let left: Vec<OperationId> = fixture
        .registry
        .list_operations()
        .expect("the registry lists its operations")
        .into_iter()
        .filter(|snapshot| !snapshot.terminal && snapshot.id != retired_operation_id)
        .map(|snapshot| snapshot.id)
        .collect();
    let [left] = left.as_slice() else {
        panic!("one operation was registered for the successor, and it still runs: {left:?}");
    };
    assert!(
        refused.to_string().contains(&left.to_string()),
        "the error names the operation that is left: {refused}"
    );
    assert_eq!(
        fixture.status_of(&retired_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(
        fixture.adapter.sessions_reporting_to(&fixture.owner),
        vec![superseded],
        "the superseded binding is as it was"
    );
    assert!(!fixture.adapter.has_session_binding_for_test(&successor));
    assert_eq!(
        fixture.live_operations_no_binding_names(),
        1,
        "the operation the registry would not end is named by no binding"
    );
    // The key is let go: the successor can be bound again.
    bind_under_its_own_session(&fixture.adapter, &successor);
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
