//! The wake lifecycle of the host's WorkGraph Flow reconciler
//! (`MobMcpState::run_workgraph_flow_reconciler`): once it has consumed a
//! mob's machine change it sleeps until its safety tick; a change that lands
//! between its subscriptions and its snapshot, or while it scans, costs
//! exactly one more pass and is not lost; a mob whose actor ended and a mob
//! that was unloaded neither keep it passing nor stop it watching the
//! others; it sleeps with more mobs loaded than one turn of its task may
//! poll; and the safety tick still runs a pass. One row shows what the mob
//! handle hands out, which is why the reconciler has to make each pass's
//! receiver current itself. One row holds a real Flow binding: the end of
//! its run is projected onto the work item by a wake, before any safety
//! tick. Another holds that row's premise: a host with no reconciler
//! projects no run's end by itself, and a reconciler's first pass does.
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

/// A sleep that the safety tick ended and nothing sooner. The lower bound
/// carries that. The upper bound says it was the first tick and not a later
/// one; it is wide because the pass before the sleep may have ended with
/// the clock running, and what passes between a scan's end and the arming
/// of the tick is then the host's own time.
fn assert_slept_to_the_safety_tick(slept: Duration, when: &str) {
    assert!(
        slept >= SAFETY_TICK && slept < SAFETY_TICK * 2,
        "{when}: the next pass came {slept:?} after the pass before it, not at the \
         reconciler's {SAFETY_TICK:?} safety tick"
    );
}

/// The reconciler's two wakes that are not a mob's own watch, subscribed as
/// its loop subscribes to them: the set of served mobs and the binding
/// epoch.
struct OtherWakes {
    mob_set: tokio::sync::watch::Receiver<u64>,
    bindings: tokio::sync::watch::Receiver<u64>,
}

impl OtherWakes {
    fn of(state: &MobMcpState) -> Self {
        Self {
            mob_set: state.hosted.managed_changes(),
            bindings: state.workgraph_flow_reconcile_epoch.subscribe(),
        }
    }

    /// Neither changed since they were subscribed: a pass made in between
    /// that no safety tick started was woken by a mob's own watch.
    fn assert_silent(&self, when: &str) {
        assert!(
            matches!(self.mob_set.has_changed(), Ok(false)),
            "{when}: the set of served mobs changed, so the mob's own watch is not shown to \
             have woken the reconciler"
        );
        assert!(
            matches!(self.bindings.has_changed(), Ok(false)),
            "{when}: the binding epoch changed, so the mob's own watch is not shown to have \
             woken the reconciler"
        );
    }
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
    let others = OtherWakes::of(&host.state);
    with_the_clock_running(seat(&host.state, &mob, "worker-2")).await;
    let again = asleep(&host.probe, "after a second worker was seated").await;
    assert!(again > consumed, "the second seat woke the reconciler");
    assert_no_safety_tick_since(armed, "after a second worker was seated");
    others.assert_silent("after a second worker was seated");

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
    let others = OtherWakes::of(&host.state);
    with_the_clock_running(seat(&host.state, &other, "worker-2")).await;
    let woken = asleep(&host.probe, "after the other mob seated a worker").await;
    assert!(
        woken > over_the_ended,
        "the other mob's change woke the reconciler"
    );
    assert_no_safety_tick_since(armed, "after the other mob seated a worker");
    others.assert_silent("after the other mob seated a worker");

    let slept = slept_until_the_next_pass(&host.probe, woken).await;
    assert_slept_to_the_safety_tick(slept, "with one mob's actor ended");
}

/// AN UNLOADED MOB. Two mobs of a host that unloads idle mobs are unloaded.
/// The reconciler does not keep passing (with no mob loaded it has no mob's
/// watch to wait on, and that held before the correction too). A mob that is
/// served again wakes it: the first seat by the set of served mobs, which
/// changes when the mob is loaded for it. Once the reconciler has consumed
/// that and sleeps, a further seat wakes it by the mob's own watch and by
/// nothing else, and it sleeps again. That last part is what a loop that
/// leaves a served mob's receiver behind fails.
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

    // The mob is loaded now and the reconciler sleeps: one more seat.
    let armed = host.probe.last_scan_ended();
    let others = OtherWakes::of(&host.state);
    with_the_clock_running(seat(&host.state, &served_again, "worker-3")).await;
    let woken_again = asleep(&host.probe, "after the loaded mob seated one more worker").await;
    assert!(
        woken_again > woken,
        "the loaded mob's change woke the reconciler"
    );
    assert_no_safety_tick_since(armed, "after the loaded mob seated one more worker");
    others.assert_silent("after the loaded mob seated one more worker");

    let slept = slept_until_the_next_pass(&host.probe, woken_again).await;
    assert_slept_to_the_safety_tick(slept, "with one mob unloaded and one served again");
}

/// How many mobs the many-mobs row loads: more than the ready polls one
/// turn of a task is given by the runtime (128 in the tokio this workspace
/// locks).
const MANY_MOBS: usize = 200;

/// MORE LOADED MOBS THAN ONE TURN OF THE TASK MAY POLL. A host serves any
/// number of mobs. Every loaded mob here has published, so every receiver
/// the pass takes is behind and has to be made current. The runtime gives
/// one turn of a task a budget of ready polls, and a watch's wait that is
/// polled past it answers "not ready" although a state is unseen. A
/// reconciler whose catching-up polls spend that budget leaves the
/// receivers past it behind, and passes without pause as if it made none
/// current. The reconciler sleeps here as it does with one mob.
#[tokio::test]
async fn reconciler_sleeps_with_more_loaded_mobs_than_one_turn_of_its_task_may_poll() {
    let host = host();
    for n in 0..MANY_MOBS {
        staffed_mob(&host.state, &format!("flow-reconciler-many-{n}")).await;
    }
    tokio::time::pause();

    let when = format!("with {MANY_MOBS} mobs loaded that have all published");
    let consumed = asleep(&host.probe, &when).await;
    assert!(consumed >= 1, "the reconciler made its first pass");

    let slept = slept_until_the_next_pass(&host.probe, consumed).await;
    assert_slept_to_the_safety_tick(slept, &when);
    asleep(
        &host.probe,
        "after the safety tick's pass over the many mobs",
    )
    .await;
}

/// A BOUND FLOW RUN THAT ENDS IS PROJECTED BY A WAKE. A work item's Flow is
/// launched on a host whose reconciler runs. The member's turn takes a
/// while, so the launch answers while the run is still going and projects
/// nothing, and nothing else in this row reconciles the binding: only the
/// reconciler's own passes can project the run's end onto the item. The run
/// then ends by itself (its one step is asked for JSON and answers none).
/// The mob commits the run's end to its store and only then publishes the
/// machine state that announces it, so the pass that publication wakes
/// reads the ended run. The row holds that the evidence is on the item
/// before the reconciler's first safety tick can fall: the binding waits
/// for a wake, not for the tick. It is the control that a reconciler which
/// passes once per change, and no longer without pause, leaves no binding
/// to the tick.
///
/// The clock runs throughout: a member's turn waits for work the runtime
/// does not see. The one bound is the safety tick itself, counted from
/// before the reconciler exists.
#[tokio::test]
async fn reconciler_projects_a_bound_runs_end_by_a_wake_before_any_safety_tick() {
    let first_tick_at_the_earliest = tokio::time::Instant::now() + SAFETY_TICK;
    let workgraph = meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new()));
    let sessions = Arc::new(MockSessionSvc::new());
    // The step's turn answers after this long, inside the step's own limit
    // of one second, so the launch answers first.
    sessions.set_interaction_answer_delay_ms(750);
    let state = Arc::new(
        MobMcpState::new(sessions, meerkat_mob::MobControlPrincipal::Owner)
            .expect("runtime custody")
            .with_workgraph_service(Some(workgraph.clone())),
    );
    // The dispatcher starts the reconciler, as a host's composition does.
    let dispatcher = MobMcpDispatcher::new(state.clone());

    let created = call_tool(
        &dispatcher,
        "mob_create",
        json!({ "definition": flow_enabled_definition("flow-reconciler-bound-run") }),
    )
    .await;
    let mob_id = created["mob_id"].as_str().expect("mob id").to_string();
    call_tool(
        &dispatcher,
        "mob_spawn_member",
        json!({
            "mob_id": mob_id,
            "specs": [{"profile": "worker", "agent_identity": "w1"}]
        }),
    )
    .await;

    let item = workgraph
        .create(meerkat::CreateWorkItemRequest {
            title: "A bound Flow run that ends".to_string(),
            ..Default::default()
        })
        .await
        .expect("a work item");
    let launched = state
        .launch_workgraph_flow(LaunchWorkGraphFlowRequest {
            work_item_id: item.id.clone(),
            realm_id: Some(item.realm_id.clone()),
            namespace: Some(item.namespace.clone()),
            expected_item_revision: item.revision,
            mob_id: meerkat_mob::MobId::from(mob_id.as_str()),
            flow_id: meerkat_mob::FlowId::from("demo"),
            activation_params: json!({"ticket": "WG-1"}),
            idempotency_key: "flow-reconciler-bound-run".to_string(),
            supersedes: None,
        })
        .await
        .expect("the bound Flow is launched");
    assert!(
        !launched.evidence_projected,
        "the launch answered after the run had ended and projected its end itself, so this \
         row would not show the reconciler doing it: run {:?}, evidence {:?}",
        launched.run.as_ref().map(|run| &run.status),
        launched
            .item
            .evidence_refs
            .iter()
            .map(|evidence| format!("{:?}", evidence.kind))
            .collect::<Vec<_>>(),
    );
    let evidence_id = launched.binding.evidence_id();

    let projected = tokio::time::timeout_at(first_tick_at_the_earliest, async {
        loop {
            let read = workgraph
                .get(
                    Some(item.realm_id.clone()),
                    Some(item.namespace.clone()),
                    item.id.clone(),
                )
                .await
                .expect("the work item is read");
            if read.evidence_refs.iter().any(|evidence| {
                evidence.id == evidence_id && evidence.kind == "mob_flow_run_failed"
            }) {
                break read;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    let Ok(item) = projected else {
        panic!(
            "the run's end was not on the work item before the reconciler's first safety tick \
             could fall: the binding waited for the tick, or the row took longer than \
             {SAFETY_TICK:?} altogether"
        );
    };
    assert_eq!(
        item.status,
        meerkat::WorkStatus::Open,
        "a failed run leaves the work item open"
    );
}

/// An unknown ruling cannot start a run or relabel an ordinary launch.
/// Use the host directly so no background reconciler drives the binding.
#[tokio::test]
async fn an_unknown_ruling_cannot_launch_or_relabel_a_workgraph_flow() {
    let store = Arc::new(meerkat::MemoryWorkGraphStore::new());
    let graph = meerkat::WorkGraphService::new(store.clone());
    let state = Arc::new(
        MobMcpState::new(
            Arc::new(MockSessionSvc::new()),
            meerkat_mob::MobControlPrincipal::Owner,
        )
        .expect("runtime custody")
        .with_workgraph_service(Some(graph.clone())),
    );
    let mut input = flow_enabled_definition("flow-unknown-ruling");
    input["flows"]["demo"]["steps"]["start"]["output_format"] = json!("text");
    let definition =
        crate::agent_input::decode_agent_mob_definition(serde_json::from_value(input).unwrap())
            .unwrap();
    let mob = state.mob_create_definition(definition).await.unwrap();
    seat(&state, &mob, "w1").await;

    // The reader holds the item and can read the register. Only the
    // claimed ruling is missing.
    let owner = meerkat::WorkOwnerKey::principal("operator").unwrap();
    let item = graph
        .create(meerkat::CreateWorkItemRequest {
            title: "Launch without an approval citation".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let item = graph
        .claim(meerkat::ClaimWorkItemRequest {
            id: item.id,
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            owner: meerkat::WorkOwner::new(owner.clone()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .unwrap();
    let register = meerkat::WorkRegisterService::new(
        graph.clone(),
        Arc::new(meerkat::MemoryWorkRegisterStore::beside(store)),
    )
    .bound_to(meerkat::WorkActor::host_principal(owner).unwrap());
    register
        .input(meerkat::WorkRegisterRequest::new(
            meerkat::WorkAdmissionKey::new("open").unwrap(),
            meerkat::WorkRegisterInput::open(item.id.clone()),
        ))
        .await
        .unwrap();
    let unknown = meerkat::WorkRulingId::generated();
    let topic = meerkat::WorkDecisionTopic::new("demo.run").unwrap();
    let citation = meerkat::WorkExecutionCitation {
        register: &register,
        topic: &topic,
        ruling: &unknown,
    };
    let request = LaunchWorkGraphFlowRequest {
        work_item_id: item.id,
        realm_id: Some(item.realm_id),
        namespace: Some(item.namespace),
        expected_item_revision: item.revision,
        mob_id: mob.clone(),
        flow_id: meerkat_mob::FlowId::from("demo"),
        activation_params: json!({"ticket": "WG-1"}),
        idempotency_key: "flow-unknown-ruling".into(),
        supersedes: None,
    };
    let bridge = meerkat_mob::WorkGraphFlowBridge::new(state.as_ref());
    let cite = || bridge.launch_workgraph_flow_citing(request.clone(), citation);
    assert!(matches!(
        cite().await,
        Err(meerkat_mob::WorkGraphFlowBridgeError::WorkGraph(
            WorkGraphError::Conflict(_)
        ))
    ));
    assert!(
        graph
            .execution_bindings(Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(state.mob_list_runs(&mob, None).await.unwrap().is_empty());

    let ordinary = bridge.launch_workgraph_flow(request.clone()).await.unwrap();
    assert!(matches!(
        cite().await,
        Err(meerkat_mob::WorkGraphFlowBridgeError::WorkGraph(
            WorkGraphError::Conflict(_)
        ))
    ));
    assert!(
        register
            .execution_decision(&ordinary.binding.binding_id)
            .await
            .unwrap()
            .is_none()
    );
    let replay = bridge.launch_workgraph_flow(request).await.unwrap();
    assert_eq!(replay.binding.binding_id, ordinary.binding.binding_id);
    assert_eq!(state.mob_list_runs(&mob, None).await.unwrap().len(), 1);
}

async fn launch_unreconciled(
    name: &str,
    delay_ms: u64,
    timeout_ms: u64,
) -> (
    meerkat::WorkGraphService,
    Arc<MobMcpState>,
    meerkat_mob::MobId,
    WorkItem,
    meerkat_mob::WorkGraphFlowLaunchResult,
) {
    let workgraph = meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new()));
    let sessions = Arc::new(MockSessionSvc::new());
    sessions.set_interaction_answer_delay_ms(delay_ms);
    let state = Arc::new(
        MobMcpState::new(sessions, meerkat_mob::MobControlPrincipal::Owner)
            .expect("runtime custody")
            .with_workgraph_service(Some(workgraph.clone())),
    );

    // The mob is made through the state's own calls: a dispatcher would
    // start the reconciler.
    let mut input = flow_enabled_definition(name);
    input["flows"]["demo"]["steps"]["start"]["timeout_ms"] = json!(timeout_ms);
    let definition = crate::agent_input::decode_agent_mob_definition(
        serde_json::from_value(input).expect("the definition's input form"),
    )
    .expect("the mob's definition");
    let mob = state
        .mob_create_definition(definition)
        .await
        .expect("a mob is created");
    state
        .mob_spawn(
            &mob,
            ProfileName::from("worker"),
            AgentIdentity::from("w1"),
            None,
            None,
            None,
        )
        .await
        .expect("a worker is seated");

    let item = workgraph
        .create(meerkat::CreateWorkItemRequest {
            title: "A bound Flow run that ends with no reconciler".to_string(),
            ..Default::default()
        })
        .await
        .expect("a work item");
    let launched = state
        .launch_workgraph_flow(LaunchWorkGraphFlowRequest {
            work_item_id: item.id.clone(),
            realm_id: Some(item.realm_id.clone()),
            namespace: Some(item.namespace.clone()),
            expected_item_revision: item.revision,
            mob_id: mob.clone(),
            flow_id: meerkat_mob::FlowId::from("demo"),
            activation_params: json!({"ticket": "WG-1"}),
            idempotency_key: name.to_string(),
            supersedes: None,
        })
        .await
        .expect("the bound Flow is launched");
    assert!(
        !launched.evidence_projected,
        "the launch answered after the run had ended and projected its end itself: run {:?}",
        launched.run.as_ref().map(|run| &run.status),
    );
    (workgraph, state, mob, item, launched)
}

#[tokio::test]
async fn operational_page_observes_only_the_running_bound_attempt_without_reconciliation() {
    use meerkat::WorkRuntimeReader as _;
    let (workgraph, state, mob, _, launched) =
        launch_unreconciled("workgraph-operational-live-sample", 30_000, 60_000).await;
    let bridge = meerkat_mob::WorkGraphFlowBridge::new(state.as_ref());
    let before = workgraph
        .operational_page(Default::default(), None)
        .await
        .unwrap();
    assert_eq!(before.rows.len(), 1);
    assert!(before.rows[0].running.is_none() && before.rows[0].queued.is_none());

    let mut changed = launched.binding.clone();
    changed.correlation_id.push_str("-changed");
    assert!(bridge.observe(&changed).await.is_none());
    let page = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let page = workgraph
                .operational_page(Default::default(), Some(&bridge))
                .await
                .unwrap();
            if page.rows[0].running.is_some() {
                break page;
            }
            if let Some(sample) = &page.rows[0].queued {
                assert_eq!(sample.run_id, launched.binding.target.run_id());
                assert_eq!(page.rows[0].state, meerkat::WorkOperationalState::Queued);
                assert!(page.active().next().is_none() && page.next_ready().is_none());
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("a live run is visible through its exact binding");
    let run_id = launched.run.unwrap().run_id;
    let row = &page.rows[0];
    assert_eq!(row.state, meerkat::WorkOperationalState::Executing);
    assert!(row.queued.is_none());
    assert_eq!(row.running.as_ref().unwrap().run_id, run_id.to_string());
    assert_eq!(page.snapshot.items, before.snapshot.items);
    assert!(page.next_ready().is_none());
    state.mob_cancel_flow(&mob, run_id).await.unwrap();
}

/// WITHOUT A RECONCILER PASS A HOST PROJECTS NO BOUND RUN'S END BY ITSELF.
/// The premise of the row above, held by a row of its own. The same bound
/// Flow is launched on a host whose reconciler was never started (no
/// dispatcher and no public tools call is made, and nothing else starts
/// one). The launch answers while the run is going; the run ends; and the
/// work item carries no evidence of the run's end, although the clock is
/// then let run for two safety ticks with every task of the runtime idle.
/// Then the reconciler is started, and its first pass puts that evidence on
/// the item.
///
/// So of what a host does by itself, only a pass of the reconciler projects
/// a run that ends after its launch answered: a reconciler that made no
/// pass for the run's end would leave the item as this row finds it, until
/// its safety tick. A caller's own reconcile or abandon call projects it
/// too; this row makes none. The absence is judged for what runs on this
/// runtime and by its clock, within two safety ticks.
#[tokio::test]
async fn reconciler_pass_alone_projects_a_bound_runs_end() {
    let (workgraph, state, mob, item, launched) =
        launch_unreconciled("flow-reconciler-bound-run-unreconciled", 750, 1_000).await;
    let evidence_id = launched.binding.evidence_id();
    let run_id = launched
        .run
        .as_ref()
        .expect("the launch answers with its run")
        .run_id
        .clone();
    let evidence_on_the_item = || async {
        workgraph
            .get(
                Some(item.realm_id.clone()),
                Some(item.namespace.clone()),
                item.id.clone(),
            )
            .await
            .expect("the work item is read")
            .evidence_refs
            .iter()
            .any(|evidence| evidence.id == evidence_id && evidence.kind == "mob_flow_run_failed")
    };

    // The run ends by itself, as in the row above.
    let handle = state.handle_for(&mob).await.expect("the mob's handle");
    let ended = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let run = handle
                .flow_status(run_id.clone())
                .await
                .expect("the run's status is read");
            if run.is_some_and(|run| matches!(run.status, meerkat_mob::MobRunStatus::Failed)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(ended.is_ok(), "the bound run ends as failed");

    // The durable binding still says Running. Observing the ended run must
    // neither report execution nor do the reconciler's work.
    let bridge = meerkat_mob::WorkGraphFlowBridge::new(state.as_ref());
    let page = workgraph
        .operational_page(Default::default(), Some(&bridge))
        .await
        .unwrap();
    assert!(page.rows[0].running.is_none() && page.rows[0].queued.is_none());

    // Whatever would project the run's end without a reconciler has every
    // chance here: the paused clock moves only when no task has anything
    // left to do, and it is let run past two safety ticks.
    tokio::time::pause();
    tokio::time::sleep(SAFETY_TICK * 2).await;
    assert!(
        !evidence_on_the_item().await,
        "the evidence of the run's end is on the work item although no reconciler was started \
         and no caller reconciled: something else projects it"
    );
    tokio::time::resume();

    state.start_workgraph_flow_reconciler();
    let projected = tokio::time::timeout(Duration::from_secs(20), async {
        while !evidence_on_the_item().await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(
        projected.is_ok(),
        "the reconciler's first pass projects the ended run onto the work item"
    );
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
