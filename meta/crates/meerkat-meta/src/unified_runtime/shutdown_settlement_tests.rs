//! The terminal shutdown's budgets: the root mob's teardown waits for its
//! members' runtime unregisters within its budget, and the durable child
//! root stands down in a window of its own once the root has returned.
//! Within the root's budget the shutdown also waits for the root mob's actor
//! to exit, so a successor in this process composes on the same state
//! directory once the runtime has dropped.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use meerkat_core::types::SessionId;
use meerkat_mob::{
    AgentIdentity, MobDefinition, MobId, MobRuntimeMode, ProfileName, SpawnMemberSpec,
};
use serde_json::json;
use tokio::sync::oneshot;

use crate::child_mob_storage::{
    ChildMobRootClaim, ChildMobStandDownOutcome, ChildMobStorage, child_mob_root,
};
use crate::storage_layout::MetaStorageLayout;
use crate::{DiscoverySpec, MetaConfig, MobBootstrapSpec, MobTerminalShutdownOutcome};

use super::UnifiedRuntime;

/// How long T1's held unregister runs: past the 5 s the root teardown was
/// given before, inside the budget it has now.
const SLOW_UNREGISTER: Duration = Duration::from_secs(6);

/// Bound for a held saga's release task; it only turns a hang into a
/// failure.
const RELEASE_BOUND: Duration = Duration::from_mins(1);

/// How long the row that holds the root mob's actor exit waits for shutdown
/// before it lets the exit go: far longer than the steps shutdown runs after
/// its mob's answer, so a shutdown that does not wait for the actor has
/// returned by then.
const ACTOR_EXIT_HOLD: Duration = Duration::from_secs(5);

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", NEXT_MOB.fetch_add(1, Ordering::Relaxed))
}

fn root_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.coordinator]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\n[profiles.coordinator.tools]\ncomms = true\n"
    ))
    .expect("root definition")
}

fn child_definition(mob_id: &MobId) -> MobDefinition {
    serde_json::from_value(json!({
        "id": mob_id.to_string(),
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true }
        } }
    }))
    .expect("child definition")
}

/// A runtime over a persistent root mob in `dir`, with durable child mobs when
/// `durable_children`, and the runtime machine its members register with.
async fn persistent_runtime(
    dir: &Path,
    durable_children: bool,
) -> (UnifiedRuntime, Arc<meerkat_runtime::MeerkatMachine>) {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    let mut spec = MobBootstrapSpec::persistent(
        root_definition(&unique("terminal-root")),
        storage,
        provenance,
        dir.to_path_buf(),
        8,
    )
    .await
    .expect("persistent spec");
    if durable_children {
        spec = spec.with_child_mob_storage(ChildMobStorage::Durable(
            MetaStorageLayout::with_injected_roots(dir.to_path_buf(), None),
        ));
    }
    let adapter = spec
        .runtime_adapter
        .clone()
        .expect("the persistent composition carries its runtime adapter");
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .mob_spec(spec)
            .module_config(MetaConfig {
                modules: vec![],
                discovery: DiscoverySpec {
                    namespace: unique("terminal-budget"),
                    modules: vec![],
                },
                pre_spawn: vec![],
            })
            .timeout(Duration::from_secs(10))
            .build(),
    )
    .await
    .expect("build the runtime");
    (runtime, adapter)
}

/// Seat the root's runtime-backed coordinator; returns it and its session.
async fn coordinator(runtime: &UnifiedRuntime) -> (AgentIdentity, SessionId) {
    let identity = AgentIdentity::from("coordinator");
    Box::pin(runtime.mob_handle().spawn_spec(SpawnMemberSpec::new(
        ProfileName::from("coordinator"),
        identity.clone(),
    )))
    .await
    .expect("spawn the coordinator");
    let session = runtime
        .mob_handle()
        .resolve_bridge_session_id(&identity)
        .await
        .expect("coordinator session");
    (identity, session)
}

/// Create a durable child mob owned by `owner`, as agent `mob_create` does,
/// and seat its turn-driven workers.
async fn create_child(runtime: &UnifiedRuntime, owner: SessionId) {
    let child_id = MobId::from(unique("terminal-child").as_str());
    let state = runtime
        .mob_runtime()
        .agent_mob_mcp_state()
        .expect("agent mob state");
    state
        .mob_create_definition_with_owner_bridge_session(
            child_definition(&child_id),
            owner,
            true,
            false,
        )
        .await
        .expect("create the child mob");
    for worker in ["worker-a", "worker-b"] {
        state
            .mob_spawn(
                &child_id,
                ProfileName::from("worker"),
                AgentIdentity::from(worker),
                Some(MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("seat a child worker");
    }
}

/// Hold the next runtime unregister saga until `hold` after it enters the
/// hold, then release it.
fn hold_next_unregister(
    adapter: &meerkat_runtime::MeerkatMachine,
    hold: Duration,
) -> tokio::task::JoinHandle<()> {
    let (entered, release) = adapter.test_hold_next_unregister_saga();
    tokio::spawn(async move {
        entered.await.expect("the held saga reports its entry");
        tokio::time::sleep(hold).await;
        let _ = release.send(());
    })
}

/// A root mob's terminal teardown waits for a member's runtime unregister
/// that runs longer than the 5 s the teardown used to get: the member is
/// reported unregistered and its registration is gone when shutdown
/// returns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_teardown_slower_than_five_seconds_still_unregisters_every_member() {
    let dir = tempfile::tempdir().expect("state dir");
    let (runtime, adapter) = persistent_runtime(dir.path(), false).await;
    let (member, session) = coordinator(&runtime).await;
    // Armed right before shutdown: the mob stop before the terminal teardown
    // unregisters nothing, so the held saga is the member's own.
    let released = hold_next_unregister(&adapter, SLOW_UNREGISTER);

    let report = runtime.shutdown().await;

    let MobTerminalShutdownOutcome::Completed(terminal) = &report.mob_terminal_shutdown else {
        panic!("the terminal teardown completes: {report:?}");
    };
    assert!(
        matches!(
            terminal.members.get(&member),
            Some(meerkat_mob::MemberShutdownOutcome::Unregistered)
        ),
        "the member's unregister settles within the terminal budget: {terminal:?}"
    );
    assert!(terminal.is_clean(), "{terminal:?}");
    assert!(report.cleanup_completed(), "{report:?}");
    assert!(
        adapter
            .current_session_registration_witness(&session)
            .await
            .is_none(),
        "the member's registration is gone when shutdown returns"
    );
    tokio::time::timeout(RELEASE_BOUND, released)
        .await
        .expect("the held saga is released")
        .expect("the release task");
}

/// A root teardown that spends its whole budget leaves the durable child
/// root a stand-down window of its own: the live child answers its
/// admission close, its workers unregister, and the root is released for a
/// successor in the same process.
///
/// The child root can be released independently. The incomplete root
/// teardown must still withhold the whole runtime's cleanup attestation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_that_spends_its_whole_budget_leaves_the_child_root_its_own_window() {
    let dir = tempfile::tempdir().expect("state dir");
    let (runtime, adapter) = persistent_runtime(dir.path(), true).await;
    let (_member, owner) = coordinator(&runtime).await;
    create_child(&runtime, owner).await;
    // The root's member unregister outlives the root budget below.
    let released = hold_next_unregister(&adapter, Duration::from_secs(2));

    let report = runtime
        .shutdown_with_root_budget(Duration::from_secs(1))
        .await;

    assert_eq!(
        report.child_mob_stand_down,
        ChildMobStandDownOutcome::Released { child_mobs: 1 },
        "the child root stands down in its own window: {report:?}"
    );
    assert!(!report.cleanup_completed(), "{report:?}");
    assert_eq!(report.phases_not_completed(), ["mob_terminal_shutdown"]);
    ChildMobRootClaim::acquire(&child_mob_root(dir.path()))
        .expect("the released root is claimable in the same process");
    tokio::time::timeout(RELEASE_BOUND, released)
        .await
        .expect("the held saga is released")
        .expect("the release task");
}

/// The same slow root with a durable child root that holds no child mobs, the
/// shape a production shutdown hit: the child root is released.
///
/// Hold the exact registration through the observation. Releasing the
/// child root must not imply that the coordinator has unregistered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_that_spends_its_whole_budget_releases_an_empty_child_root() {
    let dir = tempfile::tempdir().expect("state dir");
    let (runtime, adapter) = persistent_runtime(dir.path(), true).await;
    let (member, session) = coordinator(&runtime).await;
    let (entered, release) = adapter.test_hold_next_unregister_saga();

    let report = tokio::time::timeout(
        RELEASE_BOUND,
        runtime.shutdown_with_root_budget(Duration::from_secs(1)),
    )
    .await
    .expect("shutdown returns while the unregister is held");
    tokio::time::timeout(RELEASE_BOUND, entered)
        .await
        .expect("the coordinator unregister reached its hold")
        .expect("the hold reported its entry");
    assert!(
        adapter
            .current_session_registration_witness(&session)
            .await
            .is_some(),
        "Core still holds the coordinator registration"
    );

    assert_eq!(
        report.child_mob_stand_down,
        ChildMobStandDownOutcome::Released { child_mobs: 0 },
        "{report:?}"
    );
    assert!(!report.cleanup_completed(), "{report:?}");
    assert_eq!(report.phases_not_completed(), ["mob_terminal_shutdown"]);
    ChildMobRootClaim::acquire(&child_mob_root(dir.path()))
        .expect("the released root is claimable in the same process");
    let native = match &report.mob_terminal_shutdown {
        MobTerminalShutdownOutcome::Completed(native)
        | MobTerminalShutdownOutcome::ActorExitPending(native) => native,
        other => panic!("expected the root's native member report, got {other:?}"),
    };
    let Some(meerkat_mob::MemberShutdownOutcome::UnregisterPending { settlement, .. }) =
        native.members.get(&member)
    else {
        panic!("the held coordinator unregister is pending: {native:?}");
    };
    let mut settlement = settlement.clone();
    assert_eq!(
        settlement.try_state(),
        meerkat_mob::MemberUnregisterState::Pending
    );
    release.send(()).expect("release the unregister");
    assert_eq!(
        settlement
            .settle_within(std::time::Instant::now() + RELEASE_BOUND)
            .await,
        meerkat_mob::MemberUnregisterState::Settled,
    );
}

/// The persistent composition of mob `mob_id` over `dir`, its child mobs
/// process-bound. The held-exit row depends on it: with a claimed durable
/// child root, the child stand-down closes the root mob's admission with a
/// command its actor answers only once it has dropped itself, and waits for
/// that answer or the root's task end, so even a shutdown that does not wait
/// for the actor would not return while the actor's exit is held.
async fn process_bound_spec(
    dir: &Path,
    mob_id: &str,
) -> Result<MobBootstrapSpec, crate::storage_health::StorageResolutionError> {
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(dir.join("mob.sqlite3"))
            .expect("root mob storage");
    let spec = MobBootstrapSpec::persistent(
        root_definition(mob_id),
        storage,
        provenance,
        dir.to_path_buf(),
        8,
    )
    .await?;
    Ok(spec.with_child_mob_storage(ChildMobStorage::ProcessBound))
}

/// The row's side of [`ActorExitHold`]: unarmed, the hold lets the exit go
/// at once.
#[derive(Default)]
struct ExitGate {
    armed: Mutex<Option<(oneshot::Sender<()>, mpsc::Receiver<()>)>>,
}

impl ExitGate {
    /// Arm the hold. The receiver resolves once the actor's exit reaches it;
    /// sending on (or dropping) the sender lets the exit go on.
    fn arm(&self) -> (oneshot::Receiver<()>, mpsc::Sender<()>) {
        let (reached_tx, reached) = oneshot::channel();
        let (release, release_rx) = mpsc::channel();
        *self.armed.lock().unwrap_or_else(PoisonError::into_inner) = Some((reached_tx, release_rx));
        (reached, release)
    }
}

/// Holds the root mob actor's exit while its gate is armed. A mob-wide
/// external-tools provider owns it, and only the actor holds that provider:
/// the actor drops it in its exit, after its terminal Shutdown has answered.
/// The wait runs in `block_in_place`, which hands the worker's other tasks to
/// another thread meanwhile.
struct ActorExitHold(Arc<ExitGate>);

impl ActorExitHold {
    /// The provider's answer at a spawn: no external tools.
    fn no_tools(&self) -> Option<Arc<dyn meerkat_core::AgentToolDispatcher>> {
        None
    }
}

impl Drop for ActorExitHold {
    fn drop(&mut self) {
        let armed = self
            .0
            .armed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((reached, release)) = armed {
            let _ = reached.send(());
            tokio::task::block_in_place(|| {
                let _ = release.recv();
            });
        }
    }
}

/// The whole shutdown report of an idle persistent runtime with a durable
/// child root, member by member, and the release of its state directory by
/// the shutdown itself, while the runtime is still alive. However the
/// runtime composes what it holds for its mob, this is what its shutdown
/// reports.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_idle_persistent_runtime_shuts_down_with_this_report() {
    use super::types::RetiredSupervisorCleanupOutcome;
    use super::{IdentityAuthorityReleaseOutcome, MemberMcpSettlement};
    use crate::state_dir_claim::StateDirClaim;

    let dir = tempfile::tempdir().expect("state dir");
    let (runtime, _adapter) = persistent_runtime(dir.path(), true).await;
    StateDirClaim::acquire(dir.path()).expect_err("a live runtime holds its state directory");

    let report = runtime.shutdown().await;

    assert!(!report.drain.timed_out, "{report:?}");
    assert!(
        report.module_shutdown.terminated_modules.is_empty(),
        "{report:?}"
    );
    assert_eq!(report.module_shutdown.orphan_processes, 0, "{report:?}");
    assert!(report.mob_stop.is_ok(), "{report:?}");
    assert_eq!(
        report.identity_authority_release,
        IdentityAuthorityReleaseOutcome::NotConfigured,
        "{report:?}"
    );
    assert!(
        matches!(
            report.retired_supervisor_cleanup,
            RetiredSupervisorCleanupOutcome::NothingPending
        ),
        "{report:?}"
    );
    assert!(
        matches!(
            &report.mob_terminal_shutdown,
            MobTerminalShutdownOutcome::Completed(native) if native.is_clean()
        ),
        "{report:?}"
    );
    assert_eq!(
        report.child_mob_stand_down,
        ChildMobStandDownOutcome::Released { child_mobs: 0 },
        "{report:?}"
    );
    assert_eq!(
        report.member_mcp_settlement,
        MemberMcpSettlement::NothingOwned,
        "{report:?}"
    );
    assert!(report.cleanup_completed(), "{report:?}");
    // The shutdown released the directory; the runtime has not dropped.
    StateDirClaim::acquire(dir.path()).expect("a shut down runtime holds no state directory");
    drop(runtime);
}

async fn runtime_with_exit_gate(dir: &Path, mob_id: &str) -> (UnifiedRuntime, Arc<ExitGate>) {
    let gate = Arc::new(ExitGate::default());
    let hold = ActorExitHold(Arc::clone(&gate));
    let mut spec = process_bound_spec(dir, mob_id)
        .await
        .expect("compose the runtime")
        .with_default_external_tools_provider(Arc::new(move || hold.no_tools()));
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .mob_spec(spec)
            .module_config(MetaConfig {
                modules: vec![],
                discovery: DiscoverySpec {
                    namespace: unique("terminal-successor"),
                    modules: vec![],
                },
                pre_spawn: vec![],
            })
            .timeout(Duration::from_secs(10))
            .build(),
    )
    .await
    .expect("build the runtime");

    (runtime, gate)
}

/// Even with no members, the actor still holds the store while its exit is
/// blocked. Its reply alone cannot authorize a clean shutdown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_root_actor_still_exiting_at_the_deadline_withholds_cleanup() {
    let dir = tempfile::tempdir().expect("state dir");
    let (runtime, gate) = runtime_with_exit_gate(dir.path(), &unique("held-exit")).await;
    let mut actor = runtime.mob_handle().actor_task_watch();
    let (reached, release) = gate.arm();
    let report = tokio::time::timeout(
        RELEASE_BOUND,
        runtime.shutdown_with_root_budget(Duration::from_secs(1)),
    )
    .await
    .expect("the actor exit wait is bounded");
    tokio::time::timeout(RELEASE_BOUND, reached)
        .await
        .expect("the actor reaches its exit")
        .expect("the exit hold is armed");
    assert!(!actor.has_ended());
    assert!(
        matches!(
            &report.mob_terminal_shutdown,
            MobTerminalShutdownOutcome::ActorExitPending(native) if native.is_clean()
        ),
        "{report:?}"
    );
    assert!(!report.cleanup_completed(), "{report:?}");
    assert_eq!(report.phases_not_completed(), ["mob_terminal_shutdown"]);
    release.send(()).expect("release the actor");
    assert_eq!(actor.wait().await, meerkat_mob::MobActorTaskWait::Returned);
}

/// A host that shuts a runtime down, drops it and composes a successor on
/// the same state directory in this process at once is not refused as in
/// use. The root mob's actor answers its terminal Shutdown first and drops
/// what it owns after, Core's execution custody of `runtime.sqlite` among
/// it: shutdown returns only once that actor has exited, so the runtime's
/// own drop leaves nothing holding the custody. Held in its exit, the actor
/// keeps shutdown from returning; let go, the successor composes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_waits_for_the_root_actor_so_a_successor_composes_at_once() {
    let dir = tempfile::tempdir().expect("state dir");
    let mob_id = unique("terminal-successor");
    let (runtime, gate) = runtime_with_exit_gate(dir.path(), &mob_id).await;
    let (reached, release) = gate.arm();
    let (returned_tx, mut returned) = oneshot::channel();
    let shutdown = tokio::spawn(async move {
        let report = runtime.shutdown().await;
        let _ = returned_tx.send(());
        (runtime, report)
    });
    tokio::time::timeout(RELEASE_BOUND, reached)
        .await
        .expect("the root mob's actor exits after its Shutdown")
        .expect("the held exit reports reaching the hold");
    assert!(
        tokio::time::timeout(ACTOR_EXIT_HOLD, &mut returned)
            .await
            .is_err(),
        "shutdown returned while the root mob's actor was still exiting"
    );
    let _ = release.send(());
    let (runtime, report) = shutdown.await.expect("join the shutdown");
    assert!(
        matches!(
            report.mob_terminal_shutdown,
            MobTerminalShutdownOutcome::Completed(_)
        ),
        "{report:?}"
    );
    drop(runtime);

    if let Err(error) = process_bound_spec(dir.path(), &mob_id).await {
        panic!("the successor on the same state directory is refused: {error}");
    }
}

/// A runtime that owns a child root, whose mob's Stop gets no answer inside
/// its bound: the shutdown skips the stand-down of its child mobs and reports
/// it (`SkippedMobStopFailed`, where a runtime without a child root reports
/// `NotConfigured`), the child root stays claimed, and the one warning of the
/// skipped teardown names that outcome in its field `child_mob_stand_down`,
/// beside its sentence about child mobs.
#[tokio::test]
async fn a_stop_that_does_not_complete_skips_the_stand_down_of_an_owned_child_root() {
    use super::lifecycle::stop_degrade_tests::{CapturedLog, TEARDOWN_SKIPPED, field};

    let dir = tempfile::tempdir().expect("tempdir");
    let (runtime, _adapter) = persistent_runtime(dir.path(), true).await;
    assert!(
        runtime.default_mob().mob_runtime.owns_child_mob_root(),
        "the runtime owns a child root"
    );
    super::mob_stop::unanswered_stop_for_test::arm(runtime.mob_handle().mob_id().as_str());

    let log = CapturedLog::default();
    let logged = log.begin();
    let report = runtime.shutdown().await;
    drop(logged);

    assert!(report.mob_stop.is_err(), "{:?}", report.mob_stop);
    assert!(
        matches!(
            report.mob_terminal_shutdown,
            MobTerminalShutdownOutcome::SkippedMobStopFailed
        ),
        "{:?}",
        report.mob_terminal_shutdown
    );
    assert!(
        matches!(
            report.child_mob_stand_down,
            ChildMobStandDownOutcome::SkippedMobStopFailed
        ),
        "{:?}",
        report.child_mob_stand_down
    );
    assert!(!report.cleanup_completed());
    assert!(!report.cleanup_retained_until_process_exit());
    assert!(
        runtime.default_mob().mob_runtime.owns_child_mob_root(),
        "a skipped stand-down leaves the child root claimed"
    );

    let lines = log.lines_with(TEARDOWN_SKIPPED);
    assert_eq!(lines.len(), 1, "one warning: {lines:?}");
    let line = lines[0].as_str();
    assert_eq!(
        field(line, "child_mob_stand_down"),
        Some("SkippedMobStopFailed"),
        "{line}"
    );
    assert_eq!(
        field(line, "mob_terminal_shutdown"),
        Some("skipped_mob_stop_failed"),
        "{line}"
    );
    assert!(
        line.contains(
            "and so is the stand-down of child mobs where this runtime owns a child root"
        ),
        "{line}"
    );
}

/// The word the two shutdown warnings print for what became of the mob's
/// terminal teardown, one for each kind of outcome: a fixed word that holds
/// no member and none of an error's text.
#[test]
fn the_terminal_teardown_outcome_is_said_in_one_fixed_word_for_each_kind() {
    let clean = meerkat_mob::MobShutdownReport::default();
    let mut unsettled = meerkat_mob::MobShutdownReport::default();
    unsettled.members.insert(
        AgentIdentity::from("coordinator"),
        meerkat_mob::MemberShutdownOutcome::EffectCustodyRetained {
            context: "a stand-in for a member that did not settle",
        },
    );
    assert!(clean.is_clean());
    assert!(!unsettled.is_clean());

    let said = [
        (
            MobTerminalShutdownOutcome::SkippedMobStopFailed,
            "skipped_mob_stop_failed",
        ),
        (
            MobTerminalShutdownOutcome::ActorExitPending(clean.clone()),
            "actor_exit_pending",
        ),
        (
            MobTerminalShutdownOutcome::ActorTaskLost(clean.clone()),
            "actor_task_lost",
        ),
        (MobTerminalShutdownOutcome::Completed(clean), "completed"),
        (
            MobTerminalShutdownOutcome::Completed(unsettled),
            "completed_with_unsettled_members",
        ),
        (
            MobTerminalShutdownOutcome::AlreadyShutDown,
            "already_shut_down",
        ),
        (
            MobTerminalShutdownOutcome::Refused {
                error: "the mob actor's own words".to_string(),
            },
            "refused",
        ),
    ];
    for (outcome, word) in said {
        assert_eq!(outcome.diagnostic_label(), word, "{outcome:?}");
    }
}
