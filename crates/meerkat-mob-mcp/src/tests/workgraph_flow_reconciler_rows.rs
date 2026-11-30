//! The wake lifecycle of the host's WorkGraph Flow reconciler
//! (`MobMcpState::run_workgraph_flow_reconciler`): once it has consumed a
//! mob's machine change it sleeps until its safety tick; a change that lands
//! between its subscriptions and its snapshot, or while it scans, costs
//! exactly one more pass and is not lost; a mob whose actor ended and a mob
//! that was unloaded neither keep it passing nor stop it watching the
//! others; and the safety tick still runs a pass. One row shows what the mob
//! handle hands out, which is why the reconciler has to make each pass's
//! receiver current itself.
//!
//! A pass is counted by its one read of the durable recovery queue. The rows
//! hold the clock paused where they judge: a paused clock moves only when no
//! task of the runtime has anything left to do, and then only to the next
//! timer. So a reconciler that sleeps is seen as the clock reaching its
//! safety tick, and one that keeps passing is seen as a count that runs away
//! while the clock stands still. No row takes a quiet interval for an answer.
//!
//! Every act on a mob is made with the clock running: seating a worker
//! waits for work the runtime does not see, and a paused clock would run on
//! through safety ticks while it waits.

use super::*;
use chrono::{DateTime, Utc};
use futures::FutureExt as _;
use meerkat::{
    AttentionListRequest, WorkAttentionBinding, WorkAttentionBindingId, WorkEdge,
    WorkExecutionBinding, WorkGraphError, WorkGraphEvent, WorkGraphEventFilter, WorkGraphStore,
    WorkGraphStoreKind, WorkItem, WorkItemFilter, WorkItemId, WorkNamespace,
};
use std::sync::atomic::{AtomicU8, Ordering as AtomicOrdering};

/// How many further scans a reconciler that never sleeps is given before a
/// row stops waiting for it.
const RUNAWAY: u64 = 64;

/// The reconciler's safety tick, as its loop arms it.
const SAFETY_TICK: Duration = Duration::from_secs(30);

/// Where a scan can be held open.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum HoldPoint {
    Nowhere = 0,
    /// After the pass made its subscriptions, before it reads its snapshot.
    BeforeTheSnapshot = 1,
    /// After the pass read its snapshot, while it still works on it.
    AfterTheSnapshot = 2,
}

/// The reconciler's durable store with its recovery scan in view: every scan
/// is counted where it begins, and one scan can be held open before or
/// after its read.
struct ScanProbe {
    store: meerkat::MemoryWorkGraphStore,
    scans: tokio::sync::watch::Sender<u64>,
    /// The clock's reading where the last scan began and where it ended.
    last_scan: std::sync::Mutex<(tokio::time::Instant, tokio::time::Instant)>,
    hold_next: AtomicU8,
    held: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl ScanProbe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            store: meerkat::MemoryWorkGraphStore::new(),
            scans: tokio::sync::watch::Sender::new(0),
            last_scan: std::sync::Mutex::new((
                tokio::time::Instant::now(),
                tokio::time::Instant::now(),
            )),
            hold_next: AtomicU8::new(HoldPoint::Nowhere as u8),
            held: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        })
    }

    fn scans(&self) -> u64 {
        *self.scans.borrow()
    }

    fn last_scan(&self) -> (tokio::time::Instant, tokio::time::Instant) {
        *self
            .last_scan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Where the last scan ended: the reconciler arms its safety tick there.
    fn last_scan_ended(&self) -> tokio::time::Instant {
        self.last_scan().1
    }

    fn note_scan(&self, began: bool) {
        let now = tokio::time::Instant::now();
        let mut last = self
            .last_scan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if began {
            last.0 = now;
        } else {
            last.1 = now;
        }
    }

    /// Hold the next scan open at `point`, and return once a pass stands
    /// there.
    async fn hold_the_next_scan(&self, point: HoldPoint) {
        self.hold_next.store(point as u8, AtomicOrdering::SeqCst);
        self.held.notified().await;
    }

    async fn hold_here(&self, asked: u8, point: HoldPoint) {
        if asked == point as u8 {
            self.held.notify_one();
            self.release.notified().await;
        }
    }

    fn release_the_held_scan(&self) {
        self.release.notify_one();
    }
}

#[async_trait::async_trait]
impl WorkGraphStore for ScanProbe {
    fn kind(&self) -> WorkGraphStoreKind {
        self.store.kind()
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        self.store.get_store_time_utc().await
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.store.insert_item(item, event).await
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.store
            .update_item_cas(item, expected_previous_revision, event)
            .await
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.store
            .update_item_and_attention_cas(
                item,
                expected_previous_revision,
                item_event,
                attention_updates,
            )
            .await
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.store.get_item(realm_id, namespace, id).await
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.store.list_items(filter).await
    }

    async fn insert_goal(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.store
            .insert_goal(item, item_event, attention, attention_event)
            .await
    }

    async fn update_attention_cas(
        &self,
        attention: WorkAttentionBinding,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.store
            .update_attention_cas(attention, expected_previous_revision, event)
            .await
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        self.store
            .get_attention(realm_id, namespace, binding_id)
            .await
    }

    async fn list_attention(
        &self,
        filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.store.list_attention(filter).await
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.store
            .list_attention_matching_bounded(filter, observed_at, limit)
            .await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.store.insert_edge(edge, event).await
    }

    async fn insert_edge_validated(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        self.store.insert_edge_validated(edge, event).await
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.store.list_edges(realm_id, namespace).await
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.store.list_events(filter).await
    }

    /// The reconciler's one read per pass.
    async fn list_execution_bindings_for_recovery(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        self.note_scan(true);
        self.scans.send_modify(|scans| *scans += 1);
        let asked = self
            .hold_next
            .swap(HoldPoint::Nowhere as u8, AtomicOrdering::SeqCst);
        self.hold_here(asked, HoldPoint::BeforeTheSnapshot).await;
        let bindings = self
            .store
            .list_execution_bindings_for_recovery(realm_id, namespace)
            .await;
        self.hold_here(asked, HoldPoint::AfterTheSnapshot).await;
        self.note_scan(false);
        bindings
    }
}

/// A host whose WorkGraph service reads through a [`ScanProbe`], with its
/// reconciler started.
struct Host {
    state: Arc<MobMcpState>,
    probe: Arc<ScanProbe>,
}

fn host_of(state: MobMcpState) -> Host {
    let probe = ScanProbe::new();
    let store: Arc<dyn WorkGraphStore> = probe.clone();
    let state = Arc::new(state.with_workgraph_service(Some(meerkat::WorkGraphService::new(store))));
    state.start_workgraph_flow_reconciler();
    Host { state, probe }
}

/// A host with no store from before: its mobs live in memory.
fn host() -> Host {
    host_of(
        MobMcpState::new(
            Arc::new(MockSessionSvc::new()),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("runtime custody"),
    )
}

/// Seat one more worker in `mob`: its actor publishes machine states.
async fn seat(state: &MobMcpState, mob: &MobId, name: &str) {
    state
        .mob_spawn(
            mob,
            ProfileName::from("worker"),
            AgentIdentity::from(name),
            Some(MobRuntimeMode::TurnDriven),
            None,
            None,
        )
        .await
        .expect("a worker is seated");
}

/// A mob with one worker seated: its actor has published since the hosted
/// set took its handle.
async fn staffed_mob(state: &MobMcpState, id: &str) -> MobId {
    let mob = state
        .mob_create_definition(explicit_definition(id))
        .await
        .expect("a mob is created");
    seat(state, &mob, "worker-1").await;
    mob
}

/// Let the runtime run, the clock paused, until no task has anything left to
/// do, and answer the scans counted by then. `Err` holds the count of a
/// reconciler that made [`RUNAWAY`] further passes while the clock stood
/// still: it never slept.
async fn settled(probe: &ScanProbe) -> Result<u64, u64> {
    let mut scans = probe.scans.subscribe();
    let from = *scans.borrow_and_update();
    let ran_away = tokio::select! {
        biased;
        passed = scans.wait_for(|scans| *scans >= from + RUNAWAY) => passed.is_ok(),
        () = tokio::time::sleep(Duration::from_millis(1)) => false,
    };
    if ran_away {
        Err(probe.scans() - from)
    } else {
        Ok(probe.scans())
    }
}

/// [`settled`], for a reconciler that is expected to sleep.
async fn asleep(probe: &ScanProbe, when: &str) -> u64 {
    match settled(probe).await {
        Ok(scans) => scans,
        Err(more) => panic!(
            "{when}: with nothing changing and the clock standing still the reconciler made \
             {more} more passes and did not sleep"
        ),
    }
}

/// How long the reconciler slept before its next pass after `seen` scans:
/// from the end of its last scan, where it arms its safety tick, to the
/// start of the next one, by the clock's own readings. The clock is paused,
/// so it moves there only by reaching a timer.
async fn slept_until_the_next_pass(probe: &ScanProbe, seen: u64) -> Duration {
    let armed = probe.last_scan_ended();
    let mut scans = probe.scans.subscribe();
    let passed = tokio::time::timeout(
        Duration::from_mins(10),
        scans.wait_for(|scans| *scans > seen),
    )
    .await
    .expect("the reconciler passes again within ten minutes of its clock")
    .is_ok();
    assert!(passed, "the probe is still read");
    probe.last_scan().0.duration_since(armed)
}

/// A sleep that the safety tick ended and nothing sooner.
fn assert_slept_to_the_safety_tick(slept: Duration, when: &str) {
    assert!(
        slept >= SAFETY_TICK && slept < SAFETY_TICK + Duration::from_secs(1),
        "{when}: the next pass came {slept:?} after the pass before it, not at the \
         reconciler's {SAFETY_TICK:?} safety tick"
    );
}

/// Run an act on a mob with the clock running, and pause the clock again.
async fn with_the_clock_running<T>(act: impl std::future::Future<Output = T>) -> T {
    tokio::time::resume();
    let done = act.await;
    tokio::time::pause();
    done
}

/// No safety tick fell between the pass that ended at `armed` and now: the
/// passes made since then were woken by a watch.
fn assert_no_safety_tick_since(armed: tokio::time::Instant, when: &str) {
    let since = tokio::time::Instant::now().duration_since(armed);
    assert!(
        since < SAFETY_TICK,
        "{when}: {since:?} of the reconciler's clock since its last pass before the act; a \
         safety tick may have fallen in it"
    );
}

/// WHAT THE MOB HANDLE HANDS OUT. The handle keeps the receiver it was made
/// with and nothing advances it. So once the mob's actor has published, every
/// receiver the handle hands out reports that publication as not yet seen:
/// the first wait on it completes at once, on a second receiver exactly as
/// on the first, although nothing changed in between. A receiver that waited
/// once is current. (No reconciler runs here: the host has no WorkGraph
/// service.)
#[tokio::test]
async fn mob_handle_hands_out_a_receiver_as_far_behind_as_the_handle() {
    let state = MobMcpState::new(
        Arc::new(MockSessionSvc::new()),
        meerkat_mob::MobControlPrincipal::Owner,
    )
    .expect("runtime custody");
    let mob = staffed_mob(&state, "flow-reconciler-receiver").await;
    let handle = state.handle_for(&mob).await.expect("the mob's handle");
    // Nothing is left to publish: the paused clock moves only when every
    // task is idle.
    tokio::time::pause();
    tokio::time::sleep(Duration::from_millis(1)).await;

    let mut first = handle.machine_state_changes();
    assert!(
        matches!(first.changed().now_or_never(), Some(Ok(()))),
        "the first wait on a receiver the handle hands out completes at once"
    );
    assert!(
        first.changed().now_or_never().is_none(),
        "that receiver is current now, and nothing changes"
    );

    let mut second = handle.machine_state_changes();
    assert!(
        matches!(second.changed().now_or_never(), Some(Ok(()))),
        "a second receiver is as far behind as the first was"
    );
    assert!(second.changed().now_or_never().is_none());
}

/// SETTLED IDLE. A mob's actor has published; the reconciler consumed that.
/// With nothing more changing it makes no pass until its safety tick. One
/// more change wakes it by the mob's watch and is consumed the same way.
#[tokio::test]
async fn reconciler_sleeps_once_it_consumed_a_machine_change() {
    let host = host();
    let mob = staffed_mob(&host.state, "flow-reconciler-settled").await;
    tokio::time::pause();

    let consumed = asleep(&host.probe, "after a worker was seated").await;
    assert!(consumed >= 1, "the reconciler made its first pass");

    let armed = host.probe.last_scan_ended();
    with_the_clock_running(seat(&host.state, &mob, "worker-2")).await;
    let again = asleep(&host.probe, "after a second worker was seated").await;
    assert!(again > consumed, "the second seat woke the reconciler");
    assert_no_safety_tick_since(armed, "after a second worker was seated");

    let slept = slept_until_the_next_pass(&host.probe, again).await;
    assert_slept_to_the_safety_tick(slept, "after the second seat was consumed");
    asleep(&host.probe, "after the safety tick's pass").await;
}

/// One pass is held at `point`; a worker is seated, wholly, while it stands
/// there; the pass is let go. Exactly one more pass follows, and then the
/// reconciler sleeps to its safety tick.
async fn a_change_while_a_pass_is_held_costs_one_pass(point: HoldPoint, id: &str) {
    let host = host();
    let mob = staffed_mob(&host.state, id).await;
    tokio::time::pause();
    let before = asleep(&host.probe, "after a worker was seated").await;

    // The safety tick starts the pass that is held.
    host.probe.hold_the_next_scan(point).await;
    let scanning = host.probe.scans();
    assert_eq!(scanning, before + 1, "one pass is held");

    with_the_clock_running(seat(&host.state, &mob, "worker-2")).await;
    let during = asleep(&host.probe, "while a pass is held").await;
    assert_eq!(during, scanning, "the held pass is still where it was held");

    host.probe.release_the_held_scan();
    let after = asleep(&host.probe, "after the held pass was let go").await;
    assert_eq!(
        after,
        scanning + 1,
        "the change that landed while the pass was held costs exactly one more pass"
    );

    let slept = slept_until_the_next_pass(&host.probe, after).await;
    assert_slept_to_the_safety_tick(slept, "after the concurrent change was consumed");
}

/// A CHANGE BETWEEN THE SUBSCRIPTIONS AND THE SNAPSHOT IS NOT LOST. The pass
/// has made its receivers current and has not read its snapshot yet. A
/// change that lands there is read by this pass's own snapshot, and it
/// still wakes the reconciler: once.
#[tokio::test]
async fn reconciler_loses_no_change_between_its_subscriptions_and_its_snapshot() {
    a_change_while_a_pass_is_held_costs_one_pass(
        HoldPoint::BeforeTheSnapshot,
        "flow-reconciler-before-snapshot",
    )
    .await;
}

/// A CHANGE DURING A SCAN IS NOT LOST AND COSTS ONE PASS. The pass has read
/// its snapshot, which cannot hold the change. Exactly one more pass
/// follows.
#[tokio::test]
async fn reconciler_passes_exactly_once_more_for_a_change_during_its_scan() {
    a_change_while_a_pass_is_held_costs_one_pass(
        HoldPoint::AfterTheSnapshot,
        "flow-reconciler-during-scan",
    )
    .await;
}

/// A MOB WHOSE ACTOR ENDED. The hosted set still holds its handle; its watch
/// is closed. The reconciler does not keep passing over it, and a change of
/// another mob still wakes it by that mob's watch.
#[tokio::test]
async fn reconciler_neither_spins_on_an_ended_mob_nor_stops_watching_the_others() {
    let host = host();
    let ended = staffed_mob(&host.state, "flow-reconciler-ended").await;
    let other = staffed_mob(&host.state, "flow-reconciler-beside-ended").await;
    tokio::time::pause();
    asleep(&host.probe, "with two mobs loaded").await;

    let closed = with_the_clock_running(async {
        let handle = host
            .state
            .handle_for(&ended)
            .await
            .expect("the mob's handle");
        let mut changes = handle.machine_state_changes();
        handle.shutdown().await.expect("the mob's actor ends");
        let closed = tokio::time::timeout(Duration::from_secs(20), async {
            while changes.changed().await.is_ok() {}
        })
        .await;
        closed.is_ok() && changes.is_closed()
    })
    .await;
    assert!(closed, "the ended mob's watch closes");

    let over_the_ended = asleep(&host.probe, "with one mob's actor ended").await;

    let armed = host.probe.last_scan_ended();
    with_the_clock_running(seat(&host.state, &other, "worker-2")).await;
    let woken = asleep(&host.probe, "after the other mob seated a worker").await;
    assert!(
        woken > over_the_ended,
        "the other mob's change woke the reconciler"
    );
    assert_no_safety_tick_since(armed, "after the other mob seated a worker");

    let slept = slept_until_the_next_pass(&host.probe, woken).await;
    assert_slept_to_the_safety_tick(slept, "with one mob's actor ended");
}

/// AN UNLOADED MOB. Two mobs of a host that unloads idle mobs are unloaded.
/// The reconciler does not keep passing; a mob that is served again and
/// changes wakes it at once.
#[tokio::test]
async fn reconciler_neither_spins_on_an_unloaded_mob_nor_stops_watching_the_others() {
    let root = tempfile::tempdir().expect("tempdir");
    let host = host_of(
        MobMcpState::new(
            Arc::new(MockSessionSvc::new()),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("runtime custody")
        .with_persistent_storage_root(Some(root.path().to_path_buf()))
        .with_mob_restore_policy(MobRestorePolicy::OnDemand),
    );
    let unloaded = staffed_mob(&host.state, "flow-reconciler-unloaded").await;
    let served_again = staffed_mob(&host.state, "flow-reconciler-served-again").await;

    let gone = host.state.unload_idle_mobs_for_tests().await;
    assert!(
        gone.contains(&unloaded) && gone.contains(&served_again),
        "both idle mobs are unloaded: {gone:?}"
    );

    tokio::time::pause();
    let over_the_unloaded = asleep(&host.probe, "with both mobs unloaded").await;

    // Served again from its store.
    let armed = host.probe.last_scan_ended();
    with_the_clock_running(seat(&host.state, &served_again, "worker-2")).await;
    let woken = asleep(&host.probe, "after the mob served again seated a worker").await;
    assert!(
        woken > over_the_unloaded,
        "the mob that is served again woke the reconciler"
    );
    assert_no_safety_tick_since(armed, "after the mob served again seated a worker");
    let slept = slept_until_the_next_pass(&host.probe, woken).await;
    assert_slept_to_the_safety_tick(slept, "with one mob unloaded and one served again");
}

/// THE SAFETY TICK. With no mob loaded and nothing changing the reconciler
/// makes one pass at each safety tick, and none between.
#[tokio::test]
async fn reconciler_safety_tick_runs_a_pass_with_no_mob_loaded() {
    let host = host();
    tokio::time::pause();
    let first = asleep(&host.probe, "with no mob").await;
    assert!(first >= 1, "the reconciler made its first pass");

    let slept = slept_until_the_next_pass(&host.probe, first).await;
    assert_slept_to_the_safety_tick(slept, "with no mob");
    let ticked = asleep(&host.probe, "after the first safety tick").await;
    assert_eq!(ticked, first + 1, "one pass per safety tick");

    let slept = slept_until_the_next_pass(&host.probe, ticked).await;
    assert_slept_to_the_safety_tick(slept, "after the first safety tick");
}
