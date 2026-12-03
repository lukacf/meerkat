//! The host start of a mob in a host's mob set.
//!
//! A host gives its mob set its WorkGraph service with the host's pursuit
//! over it, in one call (`MobMcpState::with_workgraph_host_start_pursuit`).
//! From then on each mob that becomes managed in the set is attached to the
//! pursuit, which asks the WorkGraph's one start entry once about each
//! active pursue-mode binding whose target is a member on the mob's roster.
//!
//! These rows run over the production session service and a WorkGraph file
//! on disk. The scripted provider counts every model call.
//!
//! A host that did not opt in to starting attention turns is answered
//! "opted out" for each binding: nothing is handed over, nothing is
//! written, the store gets no weighing ledger and no member takes a turn.
//!
//! A host that opted in (its service is built from its configuration, as
//! the stock hosts build it) has its statement handed to the store before
//! the first pass: the store makes its ledger, with the continuity witness
//! enrolled when the host named a directory that is there. A goal the host
//! makes for a member then owes the member its first turn, and the pursuit
//! starts it. A step that fails (a witness the store cannot hold) is
//! failed for the process: the set creates and loads no mob, so nothing is
//! revived through it and no model is asked.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use meerkat::{
    AttentionContinuityVerdict, AttentionContinuityView, AttentionStartPass,
    AttentionStartPassDecision, AttentionTurnStarts, AttentionWeighingRecordValue,
    AttentionWeighingView, AttentionWitnessView, GoalAttentionStatus, GoalCreateResult,
    GoalStatusRequest, SqliteWorkGraphStore, WorkGraphService, WorkNamespace,
};
use meerkat_mob::{MobBackendKind, MobControlPrincipal, MobId, ProfileName, WorkGraphPursuitPass};
use meerkat_mob_mcp::MobMcpState;
use support::{CouncilFixture, ScriptedTurn, council_definition, identity};

const WAIT: Duration = Duration::from_mins(1);
const MEMBER: &str = "pursuer";
/// The host's own realm.
const HOST_REALM: &str = "pursuit-host-realm";

/// The host's WorkGraph service over `store`, scoped to the host's own
/// realm as a host scopes it. The set rescopes it to each mob's realm.
fn host_service(store: &Arc<SqliteWorkGraphStore>) -> WorkGraphService {
    let store: Arc<dyn meerkat::WorkGraphStore> = store.clone();
    WorkGraphService::with_scope(store, HOST_REALM, WorkNamespace::default())
}

/// What the documents of a host state that opts in to the attention ledger
/// and names `witness_directory` for its continuity witness.
fn opted_in_config(witness_directory: &std::path::Path) -> meerkat::WorkGraphAttentionHostKeys {
    meerkat::WorkGraphAttentionHostKeys::from_toml_str(&format!(
        "[tools]\nworkgraph_attention_ledger_enabled = true\n\
         workgraph_attention_continuity_witness_dir = {:?}\n",
        witness_directory.display().to_string()
    ))
    .expect("the host configuration")
}

/// One host: the fixture's durable session stores and mob root, and a
/// WorkGraph file of its own.
struct Host {
    fixture: CouncilFixture,
    store: Arc<SqliteWorkGraphStore>,
    /// The host's configuration: what it states about the attention ledger.
    config: meerkat::WorkGraphAttentionHostKeys,
    /// The directory the WorkGraph file is in: the host's state root.
    workgraph_dir: tempfile::TempDir,
}

impl Host {
    /// A host whose set was composed by `compose` over the host's
    /// WorkGraph service. It states nothing about the attention ledger.
    fn composed(compose: impl FnOnce(MobMcpState, WorkGraphService) -> MobMcpState) -> Self {
        Self::configured(meerkat::WorkGraphAttentionHostKeys::default(), compose)
    }

    /// A host with the configuration `config`, whose set was composed by
    /// `compose` over the host's WorkGraph service
    /// (`meerkat::surface::host_workgraph_service`, as the stock hosts
    /// build it).
    fn configured(
        config: meerkat::WorkGraphAttentionHostKeys,
        compose: impl FnOnce(MobMcpState, WorkGraphService) -> MobMcpState,
    ) -> Self {
        let workgraph_dir = tempfile::tempdir().expect("workgraph dir");
        let store = Arc::new(
            SqliteWorkGraphStore::open(workgraph_dir.path().join("workgraph.sqlite"))
                .expect("open the WorkGraph file"),
        );
        let service = Self::service_over(&store, &config, workgraph_dir.path());
        let fixture = CouncilFixture::new_with(
            |_request| ScriptedTurn::Text("the member's turn ends at once".to_string()),
            move |state, _root| compose(state, service),
        );
        Self {
            fixture,
            store,
            config,
            workgraph_dir,
        }
    }

    fn service_over(
        store: &Arc<SqliteWorkGraphStore>,
        config: &meerkat::WorkGraphAttentionHostKeys,
        state_root: &std::path::Path,
    ) -> WorkGraphService {
        let store: Arc<dyn meerkat::WorkGraphStore> = store.clone();
        meerkat::surface::host_workgraph_service(store, HOST_REALM, config, Some(state_root))
    }

    /// A host that composes the pursuit as the stock hosts do.
    fn pursuing() -> Self {
        Self::composed(|state, service| state.with_workgraph_host_start_pursuit(Some(service)))
    }

    /// A host that opted in to the attention ledger and composes the
    /// pursuit as the stock hosts do.
    fn pursuing_opted_in(witness_directory: &std::path::Path) -> Self {
        Self::configured(opted_in_config(witness_directory), |state, service| {
            state.with_workgraph_host_start_pursuit(Some(service))
        })
    }

    /// The next launch of this host over the same stores and the same
    /// configuration, composed the same way.
    fn relaunch_pursuing(&self) -> Arc<MobMcpState> {
        let service = Self::service_over(&self.store, &self.config, self.workgraph_dir.path());
        self.fixture.restart_state_with(move |state, _root| {
            state.with_workgraph_host_start_pursuit(Some(service))
        })
    }

    /// The next launch of this host over the same stores, with the
    /// configuration `config`, on a WorkGraph store handle of its own, as a
    /// new process opens one: the handle holds no witness until a start
    /// gives it one.
    fn relaunch_configured(
        &self,
        config: &meerkat::WorkGraphAttentionHostKeys,
    ) -> Arc<MobMcpState> {
        let store = Arc::new(
            SqliteWorkGraphStore::open(self.workgraph_dir.path().join("workgraph.sqlite"))
                .expect("reopen the WorkGraph file"),
        );
        let service = Self::service_over(&store, config, self.workgraph_dir.path());
        self.fixture.restart_state_with(move |state, _root| {
            state.with_workgraph_host_start_pursuit(Some(service))
        })
    }

    fn model_calls(&self) -> usize {
        self.fixture.calls.load(Ordering::SeqCst)
    }

    /// Wait until the scripted model was called `count` times.
    async fn model_called(&self, count: usize) {
        tokio::time::timeout(WAIT, async {
            while self.model_calls() < count {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the model was called {} time(s), not {count}",
                self.model_calls()
            )
        });
    }
}

/// A pursue-mode goal bound to the member `MEMBER` of `mob_id`, created
/// through the mob's realm of the set's WorkGraph service.
async fn bind_goal(state: &MobMcpState, mob_id: &MobId) -> GoalCreateResult {
    let target = meerkat_mob::lower_agent_identity_attention_target(mob_id, &identity(MEMBER))
        .expect("the member's attention target");
    let request = serde_json::from_value(serde_json::json!({
        "title": "a goal the member pursues",
        "target": target,
    }))
    .expect("a goal create request");
    mob_workgraph(state, mob_id)
        .create_goal(request)
        .await
        .expect("create the goal")
}

/// The mob's realm of the set's WorkGraph service: the value the mob's
/// members read their goals through.
fn mob_workgraph(state: &MobMcpState, mob_id: &MobId) -> WorkGraphService {
    state
        .workgraph_service_for_mob(mob_id)
        .expect("the mob's realm")
        .expect("the set has a WorkGraph service")
}

async fn goal_status(
    state: &MobMcpState,
    mob_id: &MobId,
    goal: &GoalCreateResult,
) -> GoalAttentionStatus {
    mob_workgraph(state, mob_id)
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
}

/// The goal's status once the ledger records the end of the started turn
/// (the record reads `weighed`).
async fn weighed_status(
    state: &MobMcpState,
    mob_id: &MobId,
    goal: &GoalCreateResult,
) -> GoalAttentionStatus {
    tokio::time::timeout(WAIT, async {
        loop {
            let status = goal_status(state, mob_id, goal).await;
            if matches!(
                status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: AttentionWeighingRecordValue::Weighed,
                    ..
                })
            ) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the ledger records the end of the started turn")
}

/// The mob's newest start-time pass, once it is complete.
async fn completed_pass(state: &MobMcpState, mob_id: &MobId) -> WorkGraphPursuitPass {
    let pursuit = state
        .workgraph_pursuit()
        .expect("the set holds the host's pursuit");
    tokio::time::timeout(WAIT, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(mob_id)
                && pass.complete
            {
                return pass;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "no complete start-time pass for mob {mob_id}: {:?}",
            pursuit.host_start_pass(mob_id)
        )
    })
}

/// End every mob `state` runs.
async fn end_mobs(state: &MobMcpState) {
    for (mob_id, handle) in state.mob_handles_snapshot().await.unwrap_or_default() {
        if state.mob_destroy(&mob_id).await.is_err() {
            let _ = handle.shutdown().await;
        }
    }
}

/// A mob the set creates is attached at its create: the pass is made before
/// any member is seated, so it asks about nothing. A goal bound afterwards
/// reads that pass as one that did not ask about it. At the host's next
/// launch the set loads the mob from its store, and that load is the host
/// start for it: the pass asks about the member's binding, the machine
/// answers "opted out", and nothing is started or written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loaded_mob_is_asked_once_at_the_host_start_and_answered_opted_out() {
    let host = Host::pursuing();
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;

    let at_create = completed_pass(&host.fixture.state, &mob_id).await;
    assert!(
        at_create.bindings.is_empty(),
        "the create's pass ran before any member was seated: {at_create:?}"
    );
    assert!(
        !at_create.turn_starts_enabled,
        "this host did not opt in: {at_create:?}"
    );

    let goal = bind_goal(&host.fixture.state, &mob_id).await;
    let status = goal_status(&host.fixture.state, &mob_id, &goal).await;
    match status.attention_start_pass {
        Some(AttentionStartPass::Complete {
            ref pass_id,
            decision: AttentionStartPassDecision::NotAsked,
            ..
        }) => assert_eq!(pass_id, &at_create.pass_id),
        other => panic!("a goal bound after the pass was not asked about: {other:?}"),
    }

    // The next launch: the same stores, the same composition.
    host.fixture.shut_down_predecessor().await;
    let relaunched = host.relaunch_pursuing();
    relaunched.mob_list().await.expect("the set restores");

    let pass = completed_pass(&relaunched, &mob_id).await;
    assert_ne!(
        pass.pass_id, at_create.pass_id,
        "each host start makes a pass of its own"
    );
    assert!(!pass.turn_starts_enabled, "{pass:?}");
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(pass.bindings[0].item_id, goal.item.id);
    assert_eq!(pass.bindings[0].member, identity(MEMBER));
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut,
        "the machine's answer for a host that did not opt in"
    );

    let status = goal_status(&relaunched, &mob_id, &goal).await;
    match status.attention_start_pass {
        Some(AttentionStartPass::Complete {
            ref pass_id,
            decision: AttentionStartPassDecision::OptedOut,
            ..
        }) => assert_eq!(pass_id, &pass.pass_id),
        other => panic!("the read shows the load's pass and its answer: {other:?}"),
    }
    // Nothing was written and nothing was started.
    assert_eq!(
        status.attention_weighing,
        Some(AttentionWeighingView::NoLedger),
        "an opted-out host start creates no weighing ledger"
    );
    assert_eq!(
        status.attention_turn_starts,
        Some(AttentionTurnStarts::OptedOut)
    );
    assert_eq!(host.model_calls(), 0, "no member took a turn");

    end_mobs(&relaunched).await;
}

/// A handle a host inserts (the CLI's RPC deploy seeds its mob this way)
/// makes the mob managed, and that is its host start: the pass asks about
/// the bindings of the members it already seats.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mob_a_host_inserts_is_asked_at_its_insertion() {
    let host = Host::pursuing();
    // The mob is built outside the pursuing set, over the same WorkGraph
    // file, by a set that was given no pursuit.
    let builder = MobMcpState::new(host.fixture.service.clone(), MobControlPrincipal::Owner)
        .expect("a set to build the mob with")
        .with_workgraph_service(Some(host_service(&host.store)))
        .into_shared();
    let mob_id = MobId::from(format!("pursuit-seeded-{}", host.fixture.scope));
    builder
        .mob_create_definition(council_definition(mob_id.as_str()))
        .await
        .expect("create the mob");
    builder
        .mob_spawn(
            &mob_id,
            ProfileName::from("participant"),
            identity(MEMBER),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            Some(MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat the member");
    let goal = bind_goal(&builder, &mob_id).await;
    assert!(
        builder.workgraph_pursuit().is_none(),
        "the building set was given no pursuit"
    );
    assert!(
        matches!(
            goal_status(&builder, &mob_id, &goal)
                .await
                .attention_start_pass,
            Some(AttentionStartPass::Unanswered)
        ),
        "a set with no pursuit reports no pass"
    );

    let handle = builder.handle_for(&mob_id).await.expect("the mob's handle");
    host.fixture
        .state
        .try_mob_insert_handle(mob_id.clone(), handle)
        .await
        .expect("the host inserts its mob");

    let pass = completed_pass(&host.fixture.state, &mob_id).await;
    assert_eq!(pass.bindings.len(), 1, "{pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut
    );
    let status = goal_status(&host.fixture.state, &mob_id, &goal).await;
    assert!(
        matches!(
            status.attention_start_pass,
            Some(AttentionStartPass::Complete {
                decision: AttentionStartPassDecision::OptedOut,
                ..
            })
        ),
        "{:?}",
        status.attention_start_pass
    );
    assert_eq!(
        status.attention_weighing,
        Some(AttentionWeighingView::NoLedger)
    );
    assert_eq!(host.model_calls(), 0, "no member took a turn");

    end_mobs(&builder).await;
}

/// A mob that is destroyed is forgotten: once no actor of it runs in the
/// set, the pursuit keeps no pass of it, and the read of its realm says
/// that no pass began. What the pursuit keeps is bounded by the mobs that
/// run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroyed_mob_keeps_no_pass() {
    let host = Host::pursuing();
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;
    let goal = bind_goal(&host.fixture.state, &mob_id).await;
    completed_pass(&host.fixture.state, &mob_id).await;
    // The mob's realm of the service, taken while the mob runs: the read
    // below is made through it after the mob is gone.
    let realm = mob_workgraph(&host.fixture.state, &mob_id);

    host.fixture
        .state
        .mob_destroy(&mob_id)
        .await
        .unwrap_or_else(|error| panic!("destroy the mob: {error:?}"));

    let pursuit = host
        .fixture
        .state
        .workgraph_pursuit()
        .expect("the set holds the host's pursuit");
    tokio::time::timeout(WAIT, async {
        while pursuit.host_start_pass(&mob_id).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the destroyed mob's pass is still kept: {:?}",
            pursuit.host_start_pass(&mob_id)
        )
    });
    let status = realm
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read");
    assert!(
        matches!(
            status.attention_start_pass,
            Some(AttentionStartPass::NotRun {
                reason: meerkat::AttentionStartPassNotRunReason::NoPassBegan
            })
        ),
        "{:?}",
        status.attention_start_pass
    );
    assert_eq!(host.model_calls(), 0);
}

/// A host that keeps the order of its start gives the set the pursuit with
/// the host starts held: whatever becomes managed, nothing is attached and
/// no pass is made, until the host releases them after its own start
/// steps. The release attaches every mob managed by then, once, and every
/// later mob is attached as it becomes managed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_host_starts_attach_nothing_until_the_host_releases_them() {
    let host = Host::composed(|state, service| {
        state.with_workgraph_pursuit_held(meerkat_mob_mcp::host_start_workgraph_pursuit(service))
    });
    let state = &host.fixture.state;
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;
    let goal = bind_goal(state, &mob_id).await;
    let pursuit = state
        .workgraph_pursuit()
        .expect("the set holds the host's pursuit");

    assert!(
        pursuit.host_start_pass(&mob_id).is_none(),
        "held: the managed mob was not attached"
    );
    assert!(
        matches!(
            goal_status(state, &mob_id, &goal)
                .await
                .attention_start_pass,
            Some(AttentionStartPass::NotRun {
                reason: meerkat::AttentionStartPassNotRunReason::NoPassBegan
            })
        ),
        "held: the read says that no pass began"
    );

    state.release_workgraph_host_starts().await;
    let pass = completed_pass(state, &mob_id).await;
    assert_eq!(
        pass.bindings.len(),
        1,
        "the member was seated before the release: {pass:?}"
    );
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut
    );

    // A second release attaches nothing again.
    state.release_workgraph_host_starts().await;
    assert_eq!(completed_pass(state, &mob_id).await.pass_id, pass.pass_id);

    // A mob that becomes managed after the release is attached then.
    let later = MobId::from(format!("pursuit-later-{}", host.fixture.scope));
    state
        .mob_create_definition(council_definition(later.as_str()))
        .await
        .expect("create a later mob");
    let later_pass = completed_pass(state, &later).await;
    assert!(later_pass.bindings.is_empty(), "{later_pass:?}");
    assert_eq!(host.model_calls(), 0, "no member took a turn");

    host.fixture.teardown().await;
}

/// A set that was given the WorkGraph service alone attaches nothing, at a
/// create and at a load alike: it holds no pursuit, no pass is made, and
/// the read says that the host reports no passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_set_given_no_pursuit_makes_no_pass() {
    let host = Host::composed(|state, service| state.with_workgraph_service(Some(service)));
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;
    let goal = bind_goal(&host.fixture.state, &mob_id).await;
    assert!(host.fixture.state.workgraph_pursuit().is_none());

    host.fixture.shut_down_predecessor().await;
    let service = host_service(&host.store);
    let relaunched = host
        .fixture
        .restart_state_with(move |state, _root| state.with_workgraph_service(Some(service)));
    relaunched.mob_list().await.expect("the set restores");
    assert!(relaunched.workgraph_pursuit().is_none());
    let status = goal_status(&relaunched, &mob_id, &goal).await;
    assert!(
        matches!(
            status.attention_start_pass,
            Some(AttentionStartPass::Unanswered)
        ),
        "{:?}",
        status.attention_start_pass
    );
    assert_eq!(host.model_calls(), 0);

    end_mobs(&relaunched).await;
}

/// A host that opted in, with a directory for the continuity witness. The
/// set's first host start hands the host's statement to the store before
/// any pass: the ledger is made with the witness enrolled. A goal the host
/// then makes for a member is another's: the member is owed its first
/// turn, the pursuit is told of the write and the turn starts. At the next
/// launch the same ledger answers the pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_opted_in_host_keeps_a_witnessed_ledger_and_starts_the_owed_turn() {
    let witness = tempfile::tempdir().expect("witness directory");
    let host = Host::pursuing_opted_in(witness.path());
    let state = &host.fixture.state;
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;
    let at_create = completed_pass(state, &mob_id).await;
    assert!(at_create.turn_starts_enabled, "this host opted in");

    // The host's goal for the member owes its first turn; the pursuit is
    // told of the write and the turn starts. The row waits for the turn's
    // end as the ledger records it, not for a pause.
    let goal = bind_goal(state, &mob_id).await;
    host.model_called(1).await;
    let status = weighed_status(state, &mob_id, &goal).await;
    assert_eq!(
        status.attention_turn_starts,
        Some(AttentionTurnStarts::OptedIn)
    );
    assert!(
        matches!(
            status.attention_weighing,
            Some(AttentionWeighingView::Row {
                record: AttentionWeighingRecordValue::Weighed,
                starts: 1,
                ..
            })
        ),
        "the ledger records the one start and its end: {:?}",
        status.attention_weighing
    );
    // The witness's own counts are read as they are stored, and a read
    // settles nothing: the row pins what the ledger counts and that the
    // witness is held, names this ledger and carries it.
    assert!(
        matches!(
            status.attention_continuity,
            Some(AttentionContinuityView::Read {
                ledger_epoch: 1,
                ledger_starts: 1,
                ledger_resolutions: 1,
                enrolled: true,
                witness: AttentionWitnessView::Held {
                    names_ledger: true,
                    epoch: 1,
                    ..
                },
                verdict: AttentionContinuityVerdict::Carried,
            })
        ),
        "the witness was enrolled when the ledger was made, is held and carries it: {:?}",
        status.attention_continuity
    );

    host.fixture.shut_down_predecessor().await;
    let relaunched = host.relaunch_pursuing();
    relaunched.mob_list().await.expect("the set restores");
    let pass = completed_pass(&relaunched, &mob_id).await;
    assert!(pass.turn_starts_enabled);
    assert_eq!(pass.bindings.len(), 1, "{pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::UpToDate,
        "the ledger answers the pass: the turn that was owed was taken"
    );
    let status = goal_status(&relaunched, &mob_id, &goal).await;
    assert!(
        matches!(
            status.attention_weighing,
            Some(AttentionWeighingView::Row {
                record: AttentionWeighingRecordValue::Weighed,
                starts: 1,
                ..
            })
        ),
        "the same row at the next launch: {:?}",
        status.attention_weighing
    );
    assert!(
        matches!(
            status.attention_continuity,
            Some(AttentionContinuityView::Read {
                ledger_epoch: 1,
                enrolled: true,
                witness: AttentionWitnessView::Held {
                    names_ledger: true,
                    ..
                },
                verdict: AttentionContinuityVerdict::Carried,
                ..
            })
        ),
        "the same witnessed ledger at the next launch: {:?}",
        status.attention_continuity
    );
    assert_eq!(
        host.model_calls(),
        1,
        "the next launch starts no second turn"
    );

    end_mobs(&relaunched).await;
}

/// The set's refusal, as a mob's create or load answers it.
fn refused_for_the_ledger_step(error: &meerkat_mob::MobError, reason: &str) -> bool {
    let word = error.to_string();
    word.contains("the WorkGraph attention ledger's host start step failed")
        && word.contains("is not created or loaded")
        && word.contains(reason)
}

/// A host that opted in and names a witness directory that is not there:
/// the ledger's step fails before any ledger is made, and the set refuses
/// the create of a mob with the step's own word. Nothing of the mob
/// exists, no pass began, and a second create is refused the same way
/// (the step is failed for the process, and is not run again).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_ledger_step_refuses_the_create_of_a_mob() {
    let parent = tempfile::tempdir().expect("parent directory");
    let host = Host::pursuing_opted_in(&parent.path().join("not-there"));
    let state = &host.fixture.state;
    let mob_id = host.fixture.source_mob_id();

    for _ in 0..2 {
        let refused = state
            .mob_create_definition(council_definition(mob_id.as_str()))
            .await
            .expect_err("the create is refused after a failed ledger step");
        assert!(
            refused_for_the_ledger_step(&refused, "the witness directory cannot be resolved"),
            "{refused}"
        );
    }
    let listed = state.mob_list().await.expect("the set's mobs");
    assert!(
        !listed.iter().any(|(listed, _)| listed == &mob_id),
        "nothing of the mob exists: {listed:?}"
    );
    let pursuit = state
        .workgraph_pursuit()
        .expect("the set holds the pursuit");
    assert!(pursuit.host_start_pass(&mob_id).is_none(), "no pass began");
    assert_eq!(host.model_calls(), 0, "no model was asked");
}

/// A witness that another handle holds fails the step the same way: one
/// holder has a realm's witness, and a set whose store cannot take it
/// creates no mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_witness_another_handle_holds_refuses_the_create_of_a_mob() {
    let witness = tempfile::tempdir().expect("witness directory");
    let elsewhere = tempfile::tempdir().expect("another store's directory");
    let holder = SqliteWorkGraphStore::open(elsewhere.path().join("holder.sqlite"))
        .expect("the holder's store");
    meerkat::AttentionWitnessPlace::in_directory(witness.path(), elsewhere.path(), HOST_REALM)
        .hold_on(&holder)
        .expect("the other handle holds the realm's witness");

    let host = Host::pursuing_opted_in(witness.path());
    let state = &host.fixture.state;
    let mob_id = host.fixture.source_mob_id();
    let refused = state
        .mob_create_definition(council_definition(mob_id.as_str()))
        .await
        .expect_err("the create is refused while another handle holds the witness");
    assert!(
        refused_for_the_ledger_step(&refused, "another holder"),
        "{refused}"
    );
    assert_eq!(host.model_calls(), 0, "no model was asked");
    drop(holder);
}

/// A failed ledger step refuses the load of a mob too, so nothing is
/// revived through the set. A host that did not opt in makes a mob with a
/// member and a goal for it. Its next launch opts in and names a witness
/// directory that is not there: the mob's store is not loaded (the set
/// keeps it aside with the step's word), the mob has no handle and no
/// pass, and no model is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_ledger_step_refuses_the_load_of_a_mob() {
    let host = Host::pursuing();
    let mob_id = host.fixture.source_mob_id();
    host.fixture.seed_source_mob(&[MEMBER]).await;
    bind_goal(&host.fixture.state, &mob_id).await;
    host.fixture.shut_down_predecessor().await;

    let parent = tempfile::tempdir().expect("parent directory");
    let relaunched = host.relaunch_configured(&opted_in_config(&parent.path().join("not-there")));
    let listed = relaunched.mob_list().await.expect("the set's mobs");
    assert!(
        !listed.iter().any(|(listed, _)| listed == &mob_id),
        "the mob is not served: {listed:?}"
    );
    let refused = relaunched
        .handle_for(&mob_id)
        .await
        .err()
        .expect("the mob was not loaded");
    assert!(
        refused.to_string().contains("quarantined")
            && refused_for_the_ledger_step(&refused, "the witness directory cannot be resolved"),
        "the store is kept aside with the step's word: {refused}"
    );
    let pursuit = relaunched
        .workgraph_pursuit()
        .expect("the set holds the pursuit");
    assert!(pursuit.host_start_pass(&mob_id).is_none(), "no pass began");
    assert_eq!(host.model_calls(), 0, "no model was asked");
}
