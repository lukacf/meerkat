//! What a mob's operation adapter, and the calls around it, do while a write
//! of an operations registry waits: for its durable write, or for its turn
//! behind another writer's.
//!
//! The adapter keeps one lock over all its bindings. Every flow of every
//! member reads them, and the mob's actor does. A call that keeps the
//! bindings while it changes a registry keeps them for as long as a store
//! write can take, and each of those readers then stops on its own thread
//! behind it. So no call holds the bindings across a registry write: it
//! validates and copies its binding, lets the bindings go, changes the
//! registry, and takes the bindings again to compare before it changes the
//! map.

use super::*;
use meerkat_core::comms::{PeerAddress, PeerId};
use meerkat_core::ops_lifecycle::OperationStatus;
use meerkat_runtime::RuntimeOpsLifecycleRegistry;

/// How long a row waits for an answer that must come at once.
const ROW_BOUND: std::time::Duration = std::time::Duration::from_secs(5);
/// How long a row gives the calls it started to reach their waits.
const REACH: std::time::Duration = std::time::Duration::from_millis(200);
/// How long a row watches for an answer that must not come.
const WATCH: std::time::Duration = std::time::Duration::from_millis(500);

/// One owner session's registry with a persistence worker a row answers
/// for: the worker takes each snapshot handed to it, tells the row, and
/// answers once the row releases; after that it answers every snapshot at
/// once. A row that ends early (a failed assertion) releases too.
struct HeldOwner {
    owner: SessionId,
    registry: Arc<RuntimeOpsLifecycleRegistry>,
    took: std::sync::mpsc::Receiver<()>,
    answer: Option<std::sync::mpsc::Sender<()>>,
}

impl HeldOwner {
    fn new() -> Self {
        let registry = Arc::new(RuntimeOpsLifecycleRegistry::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<
            meerkat_runtime::OpsLifecyclePersistenceRequest,
        >();
        registry.set_persistence_channel(
            tx,
            meerkat_core::RuntimeEpochId::new(),
            Arc::new(meerkat_core::EpochCursorState::new()),
        );
        let (took_tx, took) = std::sync::mpsc::channel();
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            while let Some(request) = rx.blocking_recv() {
                let _ = took_tx.send(());
                // The row's release, or the row's end: the snapshot is written.
                let _ = answered.recv();
                request.complete(Ok(()));
            }
        });
        Self {
            owner: SessionId::new(),
            registry,
            took,
            answer: Some(answer),
        }
    }

    fn registry(&self) -> Arc<dyn OpsLifecycleRegistry> {
        Arc::clone(&self.registry) as Arc<dyn OpsLifecycleRegistry>
    }

    /// A member session bound under this owner from an owner context, with
    /// its operation running in the owner's registry.
    async fn member(&self, adapter: &MobOpsAdapter, name: &str) -> (SessionId, OperationId) {
        let child = SessionId::new();
        adapter
            .bind_session_registry(child.clone(), self.owner.clone(), self.registry())
            .expect("bind the member under its owner");
        let operation_id = adapter
            .mark_member_provisioned(&child, name)
            .await
            .expect("the member's operation runs");
        (child, operation_id)
    }

    /// Answer once the persistence worker holds a snapshot: the write it
    /// belongs to waits for its durable answer and keeps the registry's
    /// writers' turn.
    fn a_write_waits(&self) {
        self.took
            .recv_timeout(ROW_BOUND)
            .expect("the persistence worker takes the snapshot of the write in flight");
    }

    /// End a background operation of the owner on a thread of its own. Its
    /// end waits for its durable write, so every other write of this
    /// registry waits for its turn until the row releases.
    fn a_background_end_waits(&self) -> std::thread::JoinHandle<Result<(), OpsLifecycleError>> {
        let background = OperationId::new();
        self.registry
            .register_operation(OperationSpec {
                id: background.clone(),
                kind: OperationKind::BackgroundToolOp,
                owner_session_id: self.owner.clone(),
                display_name: "background".into(),
                source_label: "test".into(),
                operation_source: None,
                child_session_id: None,
                expect_peer_channel: false,
            })
            .expect("the background operation registers");
        self.registry
            .provisioning_succeeded(&background)
            .expect("the background operation starts");
        let registry = Arc::clone(&self.registry);
        let ending = std::thread::spawn(move || {
            registry.complete_operation(
                &background,
                meerkat_core::ops_lifecycle::OperationResult {
                    id: background.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
        });
        self.a_write_waits();
        ending
    }

    /// Answer the snapshot the worker holds and every later one.
    fn release(&mut self) {
        self.answer.take();
    }

    fn status_of(&self, operation_id: &OperationId) -> Option<OperationStatus> {
        self.registry
            .snapshot(operation_id)
            .expect("the registry answers a snapshot")
            .map(|snapshot| snapshot.status)
    }
}

/// The sessions that report to `owner`, as the mob's actor reads them, on a
/// thread of its own: `None` when the read did not answer within the row's
/// bound.
fn reporters_within_the_bound(
    adapter: &Arc<MobOpsAdapter>,
    owner: &SessionId,
) -> Option<Vec<SessionId>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn({
        let adapter = Arc::clone(adapter);
        let owner = owner.clone();
        move || {
            let _ = tx.send(adapter.sessions_reporting_to(&owner));
        }
    });
    rx.recv_timeout(ROW_BOUND).ok()
}

/// Run `call`, which changes the owner's registry, while another write of
/// that registry waits for its durable write, and read the owner's
/// reporters meanwhile. Answers what the read answered and, once the other
/// write is released, what the call answered.
fn the_reporters_read_during<R: Send + 'static>(
    adapter: &Arc<MobOpsAdapter>,
    owner: &mut HeldOwner,
    call: impl FnOnce(&MobOpsAdapter) -> R + Send + 'static,
) -> (Option<Vec<SessionId>>, R) {
    let ending = owner.a_background_end_waits();
    let calling = std::thread::spawn({
        let adapter = Arc::clone(adapter);
        move || call(&adapter)
    });
    // The call reaches the registry, whose writers' turn is taken.
    std::thread::sleep(REACH);
    let reporters = reporters_within_the_bound(adapter, &owner.owner);
    owner.release();
    ending
        .join()
        .expect("the ending thread")
        .expect("the background end is durable");
    (reporters, calling.join().expect("the calling thread"))
}

fn sorted(mut sessions: Vec<SessionId>) -> Vec<SessionId> {
    sessions.sort();
    sessions
}

/// A spawn rollback settles the coordinator's operation of the member that
/// left the roster and then removes the member's binding. While the
/// settlement waits in the coordinator's registry, the bindings are not
/// held: the actor's read of that coordinator's reporters is answered, with
/// the member still among them, and the binding goes once the settlement is
/// made.
#[tokio::test]
async fn a_spawn_rollback_does_not_hold_the_bindings_while_it_settles_in_the_registry() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (rolled_back, operation_id) = owner.member(&adapter, "mob/member/rolled-back").await;
    let (stays, _) = owner.member(&adapter, "mob/member/stays").await;
    let witness = adapter.capture_session_binding_witness(&rolled_back);

    let (reporters, released) = the_reporters_read_during(&adapter, &mut owner, {
        let rolled_back = rolled_back.clone();
        let operation_id = operation_id.clone();
        move |adapter| {
            adapter.clear_session_binding_for_spawn_rollback(
                &rolled_back,
                witness,
                Some(&operation_id),
            )
        }
    });

    assert_eq!(
        reporters,
        Some(sorted(vec![rolled_back, stays.clone()])),
        "the read of the owner's reporters must answer while the rollback's settlement waits in the owner's registry"
    );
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
    assert_eq!(
        owner.status_of(&operation_id),
        Some(OperationStatus::Retired)
    );
    assert_eq!(adapter.sessions_reporting_to(&owner.owner), vec![stays]);
}

/// An explicit-resume repoint moves a parent-owned member's binding to its
/// successor session: it registers and starts the successor's operation in
/// the coordinator's registry and retires the superseded one. The bindings
/// are not held meanwhile, and are changed once the registry holds the
/// result.
#[tokio::test]
async fn a_repoint_does_not_hold_the_bindings_while_it_changes_the_registry() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (superseded, retired_operation_id) = owner.member(&adapter, "mob/member/superseded").await;
    let successor = SessionId::new();

    let (reporters, repointed) = the_reporters_read_during(&adapter, &mut owner, {
        let superseded = superseded.clone();
        let successor = successor.clone();
        move |adapter| adapter.repoint_parent_owned_session_binding(&superseded, &successor)
    });

    assert_eq!(
        reporters,
        Some(vec![superseded]),
        "the read of the owner's reporters must answer while the repoint waits in the owner's registry"
    );
    let Ok(SessionRepointOpsBinding::TransferredParentOwner {
        retired_operation_id: retired,
        successor_operation_id,
        ..
    }) = &repointed
    else {
        panic!("the repoint moves the binding to the successor: {repointed:?}");
    };
    assert_eq!(retired, &retired_operation_id);
    assert_eq!(
        owner.status_of(&retired_operation_id),
        Some(OperationStatus::Retired)
    );
    assert_eq!(
        owner.status_of(successor_operation_id),
        Some(OperationStatus::Running)
    );
    assert_eq!(adapter.sessions_reporting_to(&owner.owner), vec![successor]);
}

/// A revival of a parent-owned member whose coordinator left the member's
/// operation mid-retirement completes that retirement in the coordinator's
/// registry before it binds the member under its own session. The bindings
/// are not held while that retirement waits.
#[tokio::test]
async fn a_revival_does_not_hold_the_bindings_while_it_ends_the_parents_operation() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (revived, operation_id) = owner.member(&adapter, "mob/member/revived").await;
    owner
        .registry
        .request_retire(&operation_id)
        .expect("the coordinator began the retirement");
    let observed = adapter.capture_session_binding_witness(&revived);
    let generated_registry = Arc::new(RuntimeOpsLifecycleRegistry::new());

    let (reporters, bound) = the_reporters_read_during(&adapter, &mut owner, {
        let revived = revived.clone();
        move |adapter| {
            adapter.bind_session_registry_for_revival(
                revived.clone(),
                observed.as_ref(),
                revived,
                generated_registry as Arc<dyn OpsLifecycleRegistry>,
            )
        }
    });

    assert_eq!(
        reporters,
        Some(vec![revived.clone()]),
        "the read of the owner's reporters must answer while the revival ends the parent's operation"
    );
    assert!(
        matches!(
            &bound,
            Ok(RevivedSessionOpsBinding::ParentOwnerEnded {
                terminalized_operation_id: Some(terminalized),
                ..
            }) if terminalized == &operation_id
        ),
        "{bound:?}"
    );
    assert_eq!(
        owner.status_of(&operation_id),
        Some(OperationStatus::Retired)
    );
    assert!(
        adapter.sessions_reporting_to(&owner.owner).is_empty(),
        "the revived member is bound under its own session"
    );
    assert!(adapter.has_session_binding_for_test(&revived));
}

/// The reservation of an external member's peer identity registers the
/// member's operation in its owner's registry. The reservation is in the
/// bindings before the registry is asked, and the bindings are not held
/// while the registration waits.
#[tokio::test]
async fn a_reservation_does_not_hold_the_bindings_while_it_registers_its_operation() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (reporter, _) = owner.member(&adapter, "mob/member/reports").await;
    let peer_id = PeerId::new();
    let address = PeerAddress::parse("inproc://reserved-while-held").unwrap();
    let member_ref = MemberRef::BackendPeer {
        peer_id: peer_id.to_string(),
        address: address.to_string(),
        pubkey: [7u8; 32],
        bootstrap_token: None,
        session_id: None,
    };
    let source = OperationSource::backend_peer(peer_id, address);
    let owner_session = owner.owner.clone();
    let registry = owner.registry();

    let (reporters, reserved) = the_reporters_read_during(&adapter, &mut owner, move |adapter| {
        adapter.reserve_generic_member_provision(
            &member_ref,
            owner_session,
            registry,
            "mob/profile/reserved",
            source,
        )
    });

    assert_eq!(
        reporters,
        Some(vec![reporter]),
        "the read of the owner's reporters must answer while the reservation's registration waits"
    );
    let operation_id = reserved.expect("the reservation registers its operation");
    assert_eq!(
        owner.status_of(&operation_id),
        Some(OperationStatus::Provisioning)
    );
}

/// The retirement of a recovered member's exact operation ends it in the
/// registry the binding names. The bindings are not held while that end
/// waits, and the binding stays, as the receipt of the retirement.
#[tokio::test]
async fn a_recovered_retirement_does_not_hold_the_bindings_while_it_ends_the_operation() {
    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (recovered, operation_id) = owner.member(&adapter, "mob/member/recovered").await;
    let ReloadRequiredSessionBindingCapture::Witnessed(expected) = adapter
        .capture_reload_required_session_binding_witness(&recovered)
        .expect("the recovered binding is captured")
    else {
        panic!("the recovered binding holds its operation");
    };

    let registry = owner.registry();

    let (reporters, retired) = the_reporters_read_during(&adapter, &mut owner, {
        let recovered = recovered.clone();
        move |adapter| {
            adapter.mark_recovered_session_binding_retired_exact(&recovered, &expected, &registry)
        }
    });

    assert_eq!(
        reporters,
        Some(vec![recovered.clone()]),
        "the read of the owner's reporters must answer while the recovered retirement waits in the registry"
    );
    retired.expect("the recovered operation is retired");
    assert_eq!(
        owner.status_of(&operation_id),
        Some(OperationStatus::Retired)
    );
    assert_eq!(
        adapter.sessions_reporting_to(&owner.owner),
        vec![recovered],
        "the binding stays as the retirement's receipt"
    );
}

/// What a burst of retirements did.
#[derive(Debug, PartialEq)]
struct Burst {
    /// The retirements a worker had taken up while the first one's durable
    /// write was held.
    started: usize,
    /// Of those, the ones that had captured their binding and gone on to
    /// the end of their operation.
    ending: usize,
    /// The ends the store was handed while it held the first: none, since
    /// the first end keeps the owner's registry's writers' turn until the
    /// store has answered it.
    further_ends_at_the_store: usize,
    /// The adapter's bindings were free: no flow kept them through its
    /// wait.
    bindings_free: bool,
    /// A read of the owner's registry was answered: no flow kept its state.
    registry_read: bool,
    /// An unrelated task of the runtime ran while the first retirement's
    /// durable write was held.
    host_answered_meanwhile: bool,
    /// The flows of the burst that completed once that write was released.
    completed: usize,
}

/// How many members a burst retires: more than the runtimes of these rows
/// have workers.
const RETIREMENTS: usize = 6;
const WORKERS: usize = 2;

/// Wait until `reached` answers true, at most the row's bound, and answer
/// whether it did.
fn within_the_bound(reached: impl Fn() -> bool) -> bool {
    let asked = std::time::Instant::now();
    while !reached() {
        if asked.elapsed() >= ROW_BOUND {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

/// A burst of member retirements on `runtime`: [`RETIREMENTS`] members
/// whose operations one owner's registry holds are retired at once, each as
/// a retirement does it (the capture of its binding, then the end of its
/// operation), and the store's answer to the first end is held back. With
/// `with_a_spawn_rollback`, a spawn rollback's settlement for one more
/// member of that owner runs among them. An unrelated task of the runtime
/// is then given `watch` to run, and where each flow stands is read: on a
/// runtime that went on answering once every retirement has reached the end
/// of its operation, on one that did not once as many retirements as it has
/// workers have (each waited for at most the row's bound). After that the
/// store's answers are released and every flow is awaited.
fn a_burst_of_retirements(
    runtime: tokio::runtime::Runtime,
    with_a_spawn_rollback: bool,
    watch: std::time::Duration,
) -> Burst {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let adapter = Arc::new(MobOpsAdapter::new());
    let mut owner = HeldOwner::new();
    let (members, rolled_back) = runtime.block_on(async {
        let mut members = Vec::new();
        for index in 0..RETIREMENTS {
            let (member, _) = owner
                .member(&adapter, &format!("mob/member/retired-{index}"))
                .await;
            members.push(member);
        }
        let rolled_back = owner.member(&adapter, "mob/member/rolled-back").await;
        (members, rolled_back)
    });
    let started = Arc::new(AtomicUsize::new(0));
    let ending = Arc::new(AtomicUsize::new(0));
    let retire = |member: SessionId| {
        let adapter = Arc::clone(&adapter);
        let started = Arc::clone(&started);
        let ending = Arc::clone(&ending);
        async move {
            started.fetch_add(1, Ordering::SeqCst);
            adapter
                .capture_reload_required_session_binding_witness(&member)
                .map_err(|error| error.to_string())?;
            ending.fetch_add(1, Ordering::SeqCst);
            adapter
                .mark_member_retired(&MemberRef::Session { session_id: member })
                .await
                .map_err(|error| error.to_string())
        }
    };

    let mut members = members.into_iter();
    let mut flows = Vec::new();
    flows.push(runtime.spawn(retire(members.next().expect("a first member"))));
    // The first retirement's end is with the persistence worker.
    owner.a_write_waits();
    if with_a_spawn_rollback {
        let (member, operation_id) = rolled_back;
        let witness = adapter.capture_session_binding_witness(&member);
        let adapter = Arc::clone(&adapter);
        flows.push(runtime.spawn(async move {
            adapter
                .clear_session_binding_for_spawn_rollback(&member, witness, Some(&operation_id))
                .map(|_| ())
                .map_err(|error| error.to_string())
        }));
        // The settlement reaches the owner's registry.
        std::thread::sleep(REACH);
    }
    flows.extend(members.map(|member| runtime.spawn(retire(member))));
    std::thread::sleep(REACH);

    let (unrelated_tx, unrelated) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        let _ = unrelated_tx.send(());
    });
    let host_answered_meanwhile = unrelated.recv_timeout(watch).is_ok();
    if host_answered_meanwhile {
        // The runtime has workers to give: every retirement gets one.
        within_the_bound(|| ending.load(Ordering::SeqCst) == RETIREMENTS);
    } else {
        // Every worker sits in a wait, one retirement on each. A worker
        // that is late to take its retirement up is waited for, so that
        // the row reads where the flows stand and not how fast the host
        // was.
        within_the_bound(|| ending.load(Ordering::SeqCst) >= WORKERS);
    }
    let bindings_free = within_the_bound(|| adapter.member_bindings.try_lock().is_ok());
    let registry_read = {
        let (tx, rx) = std::sync::mpsc::channel();
        let registry = Arc::clone(&owner.registry);
        std::thread::spawn(move || {
            let _ = tx.send(registry.list_operations().is_ok());
        });
        rx.recv_timeout(ROW_BOUND) == Ok(true)
    };
    let further_ends_at_the_store = owner.took.try_iter().count();
    let started = started.load(Ordering::SeqCst);
    let ending = ending.load(Ordering::SeqCst);

    owner.release();
    let completed = runtime.block_on(async {
        let mut completed = 0;
        for flow in flows {
            if matches!(tokio::time::timeout(ROW_BOUND, flow).await, Ok(Ok(Ok(())))) {
                completed += 1;
            }
        }
        completed
    });
    // A worker still held by a wait would hold a plain drop for good.
    runtime.shutdown_background();
    Burst {
        started,
        ending,
        further_ends_at_the_store,
        bindings_free,
        registry_read,
        host_answered_meanwhile,
        completed,
    }
}

/// A multi-thread runtime with [`WORKERS`] workers whose threads carry the
/// runtime crate's thread mark, as a host's own runtime does.
fn marked_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .on_thread_start(meerkat_runtime::host_stack::mark_runtime_thread)
        .enable_all()
        .build()
        .expect("a marked runtime")
}

/// More retirements at once than the host's runtime has workers, the
/// store's answer to the first held back: the host goes on answering, and
/// every retirement completes once the store answers. Each retirement that
/// waits, for its durable write or for its turn in the owner's registry
/// behind the first, has handed its worker back, so every one of them is
/// taken up and reaches the end of its operation.
#[test]
fn a_burst_of_retirements_leaves_a_marked_runtime_answering() {
    assert_eq!(
        a_burst_of_retirements(marked_runtime(), false, ROW_BOUND),
        Burst {
            started: RETIREMENTS,
            ending: RETIREMENTS,
            further_ends_at_the_store: 0,
            bindings_free: true,
            registry_read: true,
            host_answered_meanwhile: true,
            completed: RETIREMENTS,
        }
    );
}

/// The same burst with a spawn rollback's settlement among the
/// retirements. The settlement waits for its turn in the owner's registry
/// too. It does not keep the bindings meanwhile, so the retirements behind
/// it reach their own waits and hand their workers back, instead of
/// stopping on the bindings' lock with their workers.
#[test]
fn a_burst_of_retirements_around_a_spawn_rollback_leaves_a_marked_runtime_answering() {
    assert_eq!(
        a_burst_of_retirements(marked_runtime(), true, ROW_BOUND),
        Burst {
            started: RETIREMENTS,
            ending: RETIREMENTS,
            further_ends_at_the_store: 0,
            bindings_free: true,
            registry_read: true,
            host_answered_meanwhile: true,
            completed: RETIREMENTS + 1,
        }
    );
}

/// On a multi-thread runtime whose threads carry no mark, a wait keeps its
/// worker, and the row shows which wait each of the two workers sits in.
/// One retirement was taken up on each, and both captured their binding
/// and went on to the end of their operation. The first is in its wait for
/// the store: its end is the only one the store was handed. The second is
/// neither at the store nor on the bindings, which are free, nor behind the
/// registry's state, which a reader is given: it waits for its turn among
/// the writers of the owner's registry, which the first keeps. With both
/// workers in those waits the runtime runs nothing else, the other four
/// retirements included, until the store answers; then every retirement
/// completes. A host that builds its own runtime passes the thread mark for
/// this reason.
#[test]
fn a_burst_of_retirements_keeps_every_worker_of_an_unmarked_runtime_until_the_store_answers() {
    let unmarked = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .enable_all()
        .build()
        .expect("an unmarked runtime");
    assert_eq!(
        a_burst_of_retirements(unmarked, false, WATCH),
        Burst {
            started: WORKERS,
            ending: WORKERS,
            further_ends_at_the_store: 0,
            bindings_free: true,
            registry_read: true,
            host_answered_meanwhile: false,
            completed: RETIREMENTS,
        }
    );
}
