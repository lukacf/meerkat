//! The REST host composes the WorkGraph pursuit for its mobs.
//!
//! The observable is the REST host's own composition: an [`AppState`]
//! loaded over a SQLite realm on disk, which composes the host's mob set.
//! A first launch makes a mob and seats a member; a second launch over the
//! same realm restores the mob, and that load is the host start for it. The
//! host's pursuit asks the WorkGraph's one start entry once about the
//! member's pursue-mode binding.
//!
//! The first row's host did not opt in to starting attention turns, so the
//! lifecycle machine answers "opted out": nothing is handed over, the
//! realm's WorkGraph gets no weighing ledger and the member takes no turn.
//! The member's model is a self-hosted server on a loopback port the row
//! listens on and never answers; a request to it would be a turn.
//!
//! The other rows are of a host that opted in, through the realm's
//! configuration: its own start makes the ledger before any mob exists, a
//! member's own goal owes nothing and the next launch's pass is answered
//! from the ledger. A host that cannot hold the witness it names (the
//! directory is not there, another handle holds it) does not start: its
//! load answers the step's error, so no state exists. One row is a kill:
//! the host's process is killed with a member's turn in flight, and the
//! next process asks nothing again for that turn; its start ends
//! incomplete. The model of these rows answers nothing, so no row shows a
//! turn that ran to its end.

use super::*;
use meerkat::{
    AttentionStartPass, AttentionStartPassDecision, AttentionTurnStarts, AttentionWeighingView,
    GoalCreateResult, GoalStatusRequest,
};
use meerkat_mob::{AgentIdentity, MobId, WorkGraphPursuitPass};
use std::sync::atomic::{AtomicUsize, Ordering};

const DEADLINE: std::time::Duration = std::time::Duration::from_mins(1);
const REALM: &str = "rest-pursuit-host-start";
const MOB: &str = "rest_pursuit_host_start_mob";
const MEMBER: &str = "pursuer";
const MODEL: &str = "rest-pursuit-loopback-model";

/// A loopback listener standing for the member's model: it counts the
/// connections made to it and answers none.
struct SilentModel {
    port: u16,
    connections: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl SilentModel {
    async fn listen() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the loopback model");
        let port = listener.local_addr().expect("loopback address").port();
        let connections = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn({
            let connections = Arc::clone(&connections);
            async move {
                let mut held = Vec::new();
                while let Ok((socket, _)) = listener.accept().await {
                    connections.fetch_add(1, Ordering::SeqCst);
                    held.push(socket);
                }
            }
        });
        Self {
            port,
            connections,
            task,
        }
    }
}

impl Drop for SilentModel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn mob_id() -> MobId {
    MobId::from(MOB)
}

fn bootstrap(root: &std::path::Path) -> RuntimeBootstrap {
    let mut bootstrap = RuntimeBootstrap::default();
    bootstrap.realm.selection = RealmSelection::Explicit {
        realm_id: REALM.to_string(),
    };
    bootstrap.realm.backend_hint = Some("sqlite".to_string());
    bootstrap.realm.state_root = Some(root.join("realms"));
    bootstrap.context.context_root = Some(root.to_path_buf());
    bootstrap.context.user_config_root = Some(root.join("user"));
    bootstrap
}

/// The realm's configuration: the mob's members resolve their model to the
/// loopback server, with no credential.
fn write_realm_config(root: &std::path::Path, port: u16) {
    let member_realm = meerkat_core::mob_realm_id(MOB).expect("the mob's realm");
    let paths = meerkat_store::realm_paths_in(&root.join("realms"), REALM);
    std::fs::create_dir_all(&paths.root).expect("realm dir");
    std::fs::write(
        &paths.config_path,
        format!(
            r#"[self_hosted.servers.loopback]
base_url = "http://127.0.0.1:{port}/v1"

[self_hosted.models."{MODEL}"]
server = "loopback"
remote_model = "{MODEL}"

[realm."{member_realm}"]
default_binding = "loopback"

[realm."{member_realm}".backend.loopback]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "loopback"

[realm."{member_realm}".auth.loopback]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{member_realm}".binding.loopback]
backend_profile = "loopback"
auth_profile = "loopback"
"#
        ),
    )
    .expect("write the realm config");
}

async fn launch(root: &std::path::Path) -> AppState {
    AppState::load_from_with_bootstrap(
        root.to_path_buf(),
        bootstrap(root),
        false,
        test_credential_store(root),
    )
    .await
    .expect("the REST host loads")
}

/// End the launch as the end of its process does: its mobs stop and keep
/// their stores, and the state goes.
async fn end_launch(state: AppState) {
    for (mob_id, _) in state.mob_state.mob_list().await.expect("the host's mobs") {
        let handle = state
            .mob_state
            .handle_for(&mob_id)
            .await
            .expect("the host's mob");
        tokio::time::timeout(DEADLINE, handle.shutdown())
            .await
            .expect("bounded mob shutdown")
            .expect("the host's mob shuts down");
    }
    drop(state);
}

/// The mob's realm of the mob set's WorkGraph service.
fn mob_workgraph(state: &AppState) -> WorkGraphService {
    state
        .mob_state
        .workgraph_service_for_mob(&mob_id())
        .expect("the mob's realm")
        .expect("the REST host's mob set has a WorkGraph service")
}

/// A pursue-mode goal bound to the member, in the mob's realm.
async fn bind_goal(state: &AppState) -> GoalCreateResult {
    let target =
        meerkat_mob::lower_agent_identity_attention_target(&mob_id(), &AgentIdentity::from(MEMBER))
            .expect("the member's attention target");
    let request = serde_json::from_value(serde_json::json!({
        "title": "a goal the member pursues",
        "target": target,
    }))
    .expect("a goal create request");
    mob_workgraph(state)
        .create_goal(request)
        .await
        .expect("create the goal")
}

/// The mob's newest start-time pass in this host, once it is complete.
async fn completed_pass(state: &AppState) -> WorkGraphPursuitPass {
    let pursuit = state
        .mob_state
        .workgraph_pursuit()
        .expect("the REST host's mob set holds the host's WorkGraph pursuit");
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(&mob_id())
                && pass.complete
            {
                return pass;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "no complete start-time pass for the mob: {:?}",
            pursuit.host_start_pass(&mob_id())
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rest_host_asks_once_at_a_host_start_and_is_answered_opted_out() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    let model = SilentModel::listen().await;
    write_realm_config(root, model.port);

    // The first launch: the mob and its member.
    let first = launch(root).await;
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{MOB}\"\n\n[profiles.worker]\nmodel = \"{MODEL}\"\nprovider = \"self_hosted\"\n\n[profiles.worker.tools]\ncomms = true\n",
    ))
    .expect("the mob definition");
    first
        .mob_state
        .mob_create_definition(definition)
        .await
        .expect("create the mob");
    first
        .mob_state
        .mob_spawn(
            &mob_id(),
            meerkat_mob::ProfileName::from("worker"),
            AgentIdentity::from(MEMBER),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            Some(meerkat_mob::MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat the member");
    let goal = bind_goal(&first).await;
    end_launch(first).await;

    // The second launch restores the mob from its store: its host start.
    let second = launch(root).await;
    let listed = second.mob_state.mob_list().await.expect("the set restores");
    assert!(
        listed.iter().any(|(listed, _)| listed == &mob_id()),
        "the relaunched host serves the mob: {listed:?}"
    );

    let pass = completed_pass(&second).await;
    assert!(!pass.turn_starts_enabled, "this host did not opt in");
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(pass.bindings[0].member, AgentIdentity::from(MEMBER));
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut,
        "the machine's answer for a host that did not opt in"
    );

    // The read of the mob's realm shows the pass and its answer, and that
    // nothing was written.
    let status = mob_workgraph(&second)
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read");
    match status.attention_start_pass {
        Some(AttentionStartPass::Complete {
            ref pass_id,
            decision: AttentionStartPassDecision::OptedOut,
            ..
        }) => assert_eq!(pass_id, &pass.pass_id),
        other => panic!("the read shows the host start's pass: {other:?}"),
    }
    assert_eq!(
        status.attention_weighing,
        Some(AttentionWeighingView::NoLedger),
        "an opted-out host start creates no weighing ledger"
    );
    assert_eq!(
        status.attention_turn_starts,
        Some(AttentionTurnStarts::OptedOut)
    );
    // Nothing was started: no request reached the member's model in either
    // launch.
    assert_eq!(
        model.connections.load(Ordering::SeqCst),
        0,
        "no member took a turn"
    );

    end_launch(second).await;
}

// ---------------------------------------------------------------------
// A host that opted in.
//
// Each launch of these rows is a process of its own. A launch ends when
// its process ends, and the next launch is a new process over the same
// realm on disk, as a host that restarts: this host has no stop inside a
// process, so a launch that only dropped its state would keep its store
// handle, and with it the continuity witness, for as long as the test's
// process lived. The test's own process only starts the phases, each by
// running this test again by name with the phase in its environment, and
// kills the one that is to die.
// ---------------------------------------------------------------------

const PHASE: &str = "MEERKAT_ROW_PHASE";
const PHASE_DIR: &str = "MEERKAT_ROW_DIR";

/// The phase this process was started as, and the row's directory.
fn phase() -> Option<(String, std::path::PathBuf)> {
    Some((
        std::env::var(PHASE).ok()?,
        std::path::PathBuf::from(std::env::var(PHASE_DIR).ok()?),
    ))
}

/// This test again, as the phase `name` over `dir`, in a process of its own.
#[allow(clippy::disallowed_methods)]
fn phase_process(test: &str, name: &str, dir: &std::path::Path) -> std::process::Command {
    let mut command =
        std::process::Command::new(std::env::current_exe().expect("this test binary"));
    command
        .args(["--exact", test, "--nocapture"])
        .env(PHASE, name)
        .env(PHASE_DIR, dir);
    command
}

/// Run the phase `name` to its end: its process ends as a host's does.
fn run_phase(test: &str, name: &str, dir: &std::path::Path) {
    let status = phase_process(test, name, dir)
        .status()
        .expect("start the phase");
    assert!(status.success(), "the phase `{name}` of {test} failed");
}

/// Start the phase `name`, wait until it wrote `marker` into `dir`, and
/// kill its process there (SIGKILL): nothing of it runs after that.
fn kill_phase_at(test: &str, name: &str, dir: &std::path::Path, marker: &str) {
    let mut child = phase_process(test, name, dir)
        .spawn()
        .expect("start the phase");
    let started = std::time::Instant::now();
    while !dir.join(marker).exists() {
        if let Some(status) = child.try_wait().expect("the phase's state") {
            panic!("the phase `{name}` ended before `{marker}`: {status}");
        }
        assert!(
            started.elapsed() < DEADLINE * 3,
            "the phase `{name}` never wrote `{marker}`"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().expect("kill the phase");
    child.wait().expect("the killed phase");
}

/// The host's root and the witness directory of a row, under its directory.
fn row_dirs(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    (dir.join("host"), dir.join("witness"))
}

/// The realm's configuration of a host that opts in to the attention
/// ledger and names `witness` as the directory of its continuity witness,
/// beside the members' loopback model on `port`.
fn write_opted_in_realm_config(root: &std::path::Path, port: u16, witness: &std::path::Path) {
    write_realm_config(root, port);
    let paths = meerkat_store::realm_paths_in(&root.join("realms"), REALM);
    let models = std::fs::read_to_string(&paths.config_path).expect("the realm config");
    std::fs::write(
        &paths.config_path,
        format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = {:?}\n\n{models}",
            witness.display().to_string()
        ),
    )
    .expect("write the realm config");
}

/// Keep `goal`'s binding id for the row's next phase.
fn keep_binding(dir: &std::path::Path, goal: &GoalCreateResult) {
    std::fs::write(
        dir.join("binding"),
        serde_json::to_string(&goal.attention.binding_id).expect("the binding id"),
    )
    .expect("keep the binding id");
}

/// The binding id an earlier phase kept.
fn kept_binding(dir: &std::path::Path) -> meerkat::WorkAttentionBindingId {
    serde_json::from_str(&std::fs::read_to_string(dir.join("binding")).expect("the binding id"))
        .expect("the binding id")
}

/// Create the mob and seat its member.
async fn seat_member(state: &AppState) {
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{MOB}\"\n\n[profiles.worker]\nmodel = \"{MODEL}\"\nprovider = \"self_hosted\"\n\n[profiles.worker.tools]\ncomms = true\n",
    ))
    .expect("the mob definition");
    state
        .mob_state
        .mob_create_definition(definition)
        .await
        .expect("create the mob");
    state
        .mob_state
        .mob_spawn(
            &mob_id(),
            meerkat_mob::ProfileName::from("worker"),
            AgentIdentity::from(MEMBER),
            Some(meerkat_mob::MobRuntimeMode::TurnDriven),
            Some(meerkat_mob::MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat the member");
}

async fn status_of(
    service: &WorkGraphService,
    binding_id: &meerkat::WorkAttentionBindingId,
) -> meerkat::GoalAttentionStatus {
    service
        .goal_attention_status(GoalStatusRequest {
            binding_id: binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
}

/// The member's goal status once the start that was in flight has ended
/// incomplete and the witness has counted that end: the record reads
/// `ended_incomplete` and the continuity read equals `carried`. A read
/// taken between the ledger's count and the witness's is not settled, and
/// is read again.
async fn status_once_ended_incomplete(
    service: &WorkGraphService,
    binding_id: &meerkat::WorkAttentionBindingId,
    carried: &meerkat::AttentionContinuityView,
) -> meerkat::GoalAttentionStatus {
    let mut last = None;
    let settled = tokio::time::timeout(DEADLINE, async {
        loop {
            let status = status_of(service, binding_id).await;
            if matches!(
                &status.attention_weighing,
                Some(AttentionWeighingView::Row {
                    record: meerkat::AttentionWeighingRecordValue::EndedIncomplete,
                    ..
                })
            ) && status.attention_continuity.as_ref() == Some(carried)
            {
                return status;
            }
            last = Some(status);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    settled.unwrap_or_else(|_| {
        panic!(
            "the start never read ended incomplete with its end counted by the witness: {last:?}"
        )
    })
}

/// Whether the read says the witness is enrolled, held, names the ledger
/// and carries it.
fn witness_carries(status: &meerkat::GoalAttentionStatus) -> bool {
    matches!(
        status.attention_continuity,
        Some(meerkat::AttentionContinuityView::Read {
            ledger_epoch: 1,
            enrolled: true,
            witness: meerkat::AttentionWitnessView::Held {
                names_ledger: true,
                epoch: 1,
                ..
            },
            verdict: meerkat::AttentionContinuityVerdict::Carried,
            ..
        })
    )
}

/// Wait until `count` requests reached the members' model.
async fn model_reached(model: &SilentModel, count: usize) {
    tokio::time::timeout(DEADLINE, async {
        while model.connections.load(Ordering::SeqCst) < count {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "{} request(s) reached the model, not {count}",
            model.connections.load(Ordering::SeqCst)
        )
    });
}

/// The REST host that opted in, with its witness directory. Its own start
/// makes the ledger, with the witness enrolled and held, before any mob
/// exists: a goal the host then makes for a session, through the service
/// its routes use, has a first record (never weighed: another made it). A
/// goal a mob member makes for itself is its target's own: it begins
/// baselined and nothing is owed. The host's process ends; the next
/// launch, a new process, holds the same witness and its pass answers
/// `up_to_date` from the ledger. No request reaches the member's model.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rest_host_keeps_a_witnessed_ledger_that_answers_the_pass() {
    const TEST: &str = "workgraph_pursuit_host_start_tests::\
        the_opted_in_rest_host_keeps_a_witnessed_ledger_that_answers_the_pass";
    let Some((phase, dir)) = phase() else {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(row_dirs(temp.path()).1).unwrap();
        run_phase(TEST, "first launch", temp.path());
        run_phase(TEST, "second launch", temp.path());
        return;
    };
    let (root, witness) = row_dirs(&dir);
    let model = SilentModel::listen().await;
    write_opted_in_realm_config(&root, model.port, &witness);
    let state = launch(&root).await;
    match phase.as_str() {
        "first launch" => {
            // Before any mob: the host's start made the ledger.
            let for_session = state
                .workgraph_service
                .create_goal(
                    serde_json::from_value(serde_json::json!({
                        "title": "a goal the host makes for a session",
                        "target": { "kind": "session", "session_id": meerkat_core::SessionId::new() },
                    }))
                    .expect("a goal create request"),
                )
                .await
                .expect("create the goal");
            let status =
                status_of(&state.workgraph_service, &for_session.attention.binding_id).await;
            assert_eq!(
                status.attention_turn_starts,
                Some(AttentionTurnStarts::OptedIn)
            );
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: meerkat::AttentionWeighingRecordValue::NeverWeighed,
                        starts: 0,
                        ..
                    })
                ),
                "the host's goal for a session has a first record: {:?}",
                status.attention_weighing
            );
            assert!(
                witness_carries(&status),
                "the host's start enrolled the witness and holds it: {:?}",
                status.attention_continuity
            );

            seat_member(&state).await;
            // The member's own goal: made through the mob realm's service
            // value with the member's key as the origin of the write.
            let member_key = meerkat_mob::lower_agent_identity_owner_key(
                &mob_id(),
                &AgentIdentity::from(MEMBER),
            )
            .expect("the member's key");
            let target = meerkat_mob::lower_agent_identity_attention_target(
                &mob_id(),
                &AgentIdentity::from(MEMBER),
            )
            .expect("the member's attention target");
            let goal = mob_workgraph(&state)
                .with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(member_key))
                .create_goal(
                    serde_json::from_value(serde_json::json!({
                        "title": "a goal the member makes for itself",
                        "target": target,
                    }))
                    .expect("a goal create request"),
                )
                .await
                .expect("create the goal");
            let status = status_of(&mob_workgraph(&state), &goal.attention.binding_id).await;
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: meerkat::AttentionWeighingRecordValue::Baselined,
                        starts: 0,
                        ..
                    })
                ),
                "the member's own goal owes nothing: {:?}",
                status.attention_weighing
            );
            keep_binding(&dir, &goal);
            end_launch(state).await;
        }
        "second launch" => {
            let binding_id = kept_binding(&dir);
            state.mob_state.mob_list().await.expect("the set restores");
            let pass = completed_pass(&state).await;
            assert!(pass.turn_starts_enabled, "this host opted in");
            assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
            assert_eq!(pass.bindings[0].binding_id, binding_id);
            assert_eq!(
                pass.bindings[0].decision,
                AttentionStartPassDecision::UpToDate,
                "the ledger answers the pass"
            );
            let status = status_of(&mob_workgraph(&state), &binding_id).await;
            assert!(
                witness_carries(&status),
                "the next launch holds the same witness: {:?}",
                status.attention_continuity
            );
            end_launch(state).await;
        }
        other => panic!("no phase `{other}`"),
    }
    assert_eq!(
        model.connections.load(Ordering::SeqCst),
        0,
        "no member took a turn in this launch"
    );
}

/// After a kill, nothing of the turn that was in flight is asked again. An
/// opted-in host starts a member's owed turn, and its process is killed
/// (SIGKILL) while that turn waits for its model. The next launch, a new
/// process, starts: it holds the witness, which carries the ledger. Its
/// pass answers `already_started` for the one start and hands nothing
/// over. The turn that start was made for never ended, so the launch ends
/// the start incomplete, once (`ended_incomplete`, one start, one
/// incomplete end), and the witness counts that end; no model is asked in
/// that launch, and no second start is made.
///
/// What the row does not show: that the witness was held before the
/// member was revived. A revived run is no longer continued and asks the
/// ledger nothing, so that order leaves no trace here; the rows of a
/// failed start show it (a failed step refuses the load, so nothing is
/// revived). Nor does it show what starts the binding again: the row reads
/// at the moment the record ends incomplete and watches nothing after it.
/// By the machine's rule nothing starts for the binding until a write by a
/// named writer other than the binding's own target is marked past the
/// start, or an operator reconciles it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_kill_the_rest_host_asks_nothing_again_for_the_turn_in_flight() {
    const TEST: &str = "workgraph_pursuit_host_start_tests::\
        after_a_kill_the_rest_host_asks_nothing_again_for_the_turn_in_flight";
    let Some((phase, dir)) = phase() else {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(row_dirs(temp.path()).1).unwrap();
        kill_phase_at(TEST, "killed in flight", temp.path(), "in-flight");
        run_phase(TEST, "after the kill", temp.path());
        return;
    };
    let (root, witness) = row_dirs(&dir);
    let model = SilentModel::listen().await;
    write_opted_in_realm_config(&root, model.port, &witness);
    let state = launch(&root).await;
    match phase.as_str() {
        "killed in flight" => {
            seat_member(&state).await;
            let goal = bind_goal(&state).await;
            // The start is committed and the turn waits for its model.
            model_reached(&model, 1).await;
            let status = status_of(&mob_workgraph(&state), &goal.attention.binding_id).await;
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: meerkat::AttentionWeighingRecordValue::Started,
                        starts: 1,
                        ..
                    })
                ),
                "one start, outstanding: {:?}",
                status.attention_weighing
            );
            keep_binding(&dir, &goal);
            std::fs::write(dir.join("in-flight"), b"").expect("say the turn is in flight");
            // Killed here by the row's own process.
            std::future::pending::<()>().await;
        }
        "after the kill" => {
            let binding_id = kept_binding(&dir);
            state.mob_state.mob_list().await.expect("the set restores");
            let pass = completed_pass(&state).await;
            assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
            assert_eq!(pass.bindings[0].binding_id, binding_id);
            assert_eq!(
                pass.bindings[0].decision,
                AttentionStartPassDecision::AlreadyStarted { starts: Some(1) },
                "the one start is outstanding: nothing is handed over"
            );
            // The relaunch meets the start that was outstanding: the turn it
            // was made for never ended, so the ledger ends it incomplete,
            // once, and the witness counts that end. Read by waiting for
            // the record, not for a time.
            let carried = meerkat::AttentionContinuityView::Read {
                ledger_epoch: 1,
                ledger_starts: 1,
                ledger_resolutions: 1,
                enrolled: true,
                witness: meerkat::AttentionWitnessView::Held {
                    names_ledger: true,
                    epoch: 1,
                    starts: 1,
                    resolutions: 1,
                },
                verdict: meerkat::AttentionContinuityVerdict::Carried,
            };
            let status =
                status_once_ended_incomplete(&mob_workgraph(&state), &binding_id, &carried).await;
            assert!(
                matches!(
                    status.attention_weighing,
                    Some(AttentionWeighingView::Row {
                        record: meerkat::AttentionWeighingRecordValue::EndedIncomplete,
                        starts: 1,
                        incomplete_end_starts: 1,
                        ..
                    })
                ),
                "the one start ended incomplete, and no second one was made: {:?}",
                status.attention_weighing
            );
            assert_eq!(
                status.attention_continuity,
                Some(carried),
                "the launch after the kill holds the witness, and it carries the ledger with \
                 that end counted"
            );
            assert_eq!(
                model.connections.load(Ordering::SeqCst),
                0,
                "no request reached the model for the turn that was in flight"
            );
        }
        other => panic!("no phase `{other}`"),
    }
}

/// The REST host that opted in and cannot hold the witness it names: its
/// load answers the start step's own error, before it composes its mob
/// set. No state exists, so nothing is served and nothing is revived, and
/// no request reaches a model.
async fn the_load_of_a_rest_host_fails(root: &std::path::Path, model: &SilentModel, reason: &str) {
    let failed = AppState::load_from_with_bootstrap(
        root.to_path_buf(),
        bootstrap(root),
        false,
        test_credential_store(root),
    )
    .await
    .err()
    .expect("the opted-in host does not start without its witness")
    .to_string();
    assert!(
        failed.contains("a host that opted in does not start without the witness it named")
            && failed.contains(reason),
        "{failed}"
    );
    assert_eq!(
        model.connections.load(Ordering::SeqCst),
        0,
        "no request reached a model"
    );
}

/// A witness directory that is not there fails the opted-in start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rest_host_without_its_witness_directory_does_not_start() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    let parent = tempfile::TempDir::new().unwrap();
    let model = SilentModel::listen().await;
    write_opted_in_realm_config(root, model.port, &parent.path().join("not-there"));
    the_load_of_a_rest_host_fails(root, &model, "the witness directory cannot be resolved").await;
}

/// A witness that another handle holds fails the opted-in start: one
/// holder has a realm's witness.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_rest_host_beside_a_witness_holder_does_not_start() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path();
    let witness = tempfile::TempDir::new().unwrap();
    let elsewhere = tempfile::TempDir::new().unwrap();
    let holder = meerkat::SqliteWorkGraphStore::open(elsewhere.path().join("holder.sqlite"))
        .expect("the holder's store");
    meerkat::AttentionWitnessPlace::in_directory(witness.path(), elsewhere.path(), REALM)
        .hold_on(&holder)
        .expect("the other handle holds the realm's witness");
    let model = SilentModel::listen().await;
    write_opted_in_realm_config(root, model.port, witness.path());
    the_load_of_a_rest_host_fails(root, &model, "another holder").await;
    drop(holder);
}
