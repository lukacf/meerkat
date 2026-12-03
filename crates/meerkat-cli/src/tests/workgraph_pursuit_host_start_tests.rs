//! The CLI's mob host composes the WorkGraph pursuit for its mobs.
//!
//! The observable is the CLI's own composition of its mob set
//! (`hydrate_mob_state`, reached as `rkat run` reaches it, through
//! `prepare_run_mob_tools`) over a SQLite realm on disk. A first context
//! makes a mob and seats a member through the mob tools; a second context
//! over the same realm restores the mob, and that load is the host start
//! for it. The host's pursuit asks the WorkGraph's one start entry once
//! about the member's pursue-mode binding.
//!
//! The first row's host did not opt in to starting attention turns, so the
//! lifecycle machine answers "opted out": nothing is handed over and the
//! realm's WorkGraph gets no weighing ledger.
//!
//! The next rows are of a host that opted in, through the realm's
//! configuration: the mob set's step before its first mob makes the
//! ledger with its witness held, a member's own goal owes nothing, and a
//! second mob host beside the witness holder cannot take the witness, so
//! it creates and loads no mob. With a witness directory that is not
//! there the step fails and the create of a mob is refused. These rows
//! start no turn, and none restarts the CLI's mob host: their member
//! sessions are a stand-in service that does not outlive a process.
//!
//! The last rows are the operator's two commands on a store a Core host
//! wrote: the reconciliation of the goals a host held before it opted in,
//! and the declared restore.

use super::*;
use meerkat::{
    AttentionStartPass, AttentionStartPassDecision, AttentionTurnStarts, AttentionWeighingView,
    GoalStatusRequest,
};

const DEADLINE: std::time::Duration = std::time::Duration::from_mins(1);
const MEMBER: &str = "pursuer";

/// The mob's realm of the mob set's WorkGraph service.
fn mob_workgraph(
    state: &meerkat_mob_mcp::MobMcpState,
    mob_id: &meerkat_mob::MobId,
) -> meerkat::WorkGraphService {
    state
        .workgraph_service_for_mob(mob_id)
        .expect("the mob's realm")
        .expect("the CLI's mob set has a WorkGraph service")
}

/// The mob's newest start-time pass in this host, once it is complete.
async fn completed_pass(
    state: &meerkat_mob_mcp::MobMcpState,
    mob_id: &meerkat_mob::MobId,
) -> meerkat_mob::WorkGraphPursuitPass {
    let pursuit = state
        .workgraph_pursuit()
        .expect("the CLI's mob set holds the host's WorkGraph pursuit");
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(pass) = pursuit.host_start_pass(mob_id)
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
            pursuit.host_start_pass(mob_id)
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cli_mob_host_asks_once_at_a_host_start_and_is_answered_opted_out() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    // The members' sessions outlive the first context, as a realm's
    // sessions outlive a process.
    let sessions: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(TestMobSessionService::new());

    // The first context: the mob and its member, through the mob tools.
    let first = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the first mob tools context");
    let dispatcher = first.dispatcher();
    let created = call_tool_json(
        &dispatcher,
        "t-create",
        "mob_create",
        serde_json::json!({"definition":{"id":unique_test_mob_id("cli_pursuit_host_start"),"profiles":{"worker":{"model":"claude-sonnet-4-6","tools":{"comms":true}}}}}),
    )
    .await;
    let mob_id = meerkat_mob::MobId::from(
        created["mob_id"]
            .as_str()
            .expect("mob_create returns the mob id")
            .to_string(),
    );
    call_tool_json(
        &dispatcher,
        "t-spawn",
        "mob_spawn_member",
        serde_json::json!({
            "mob_id": mob_id.as_str(),
            "specs": [{"profile": "worker", "agent_identity": MEMBER, "runtime_mode": "turn_driven"}]
        }),
    )
    .await;
    let target = meerkat_mob::lower_agent_identity_attention_target(
        &mob_id,
        &meerkat_mob::AgentIdentity::from(MEMBER),
    )
    .expect("the member's attention target");
    let goal = mob_workgraph(&first.state, &mob_id)
        .create_goal(
            serde_json::from_value(serde_json::json!({
                "title": "a goal the member pursues",
                "target": target,
            }))
            .expect("a goal create request"),
        )
        .await
        .expect("create the goal");
    // The end of the first process: the mob's actor stops and its durable
    // work stays.
    first
        .state
        .handle_for(&mob_id)
        .await
        .expect("the created mob's handle")
        .crash_stop_preserving_durable_work_for_test()
        .await
        .expect("the first mob actor stops");
    drop(dispatcher);
    drop(first);

    // The second context restores the mob from its store: its host start.
    let second = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the second mob tools context");
    let listed = second.state.mob_list().await.expect("the set restores");
    assert!(
        listed.iter().any(|(listed, _)| listed == &mob_id),
        "the rebuilt context serves the mob: {listed:?}"
    );

    let pass = completed_pass(&second.state, &mob_id).await;
    assert!(!pass.turn_starts_enabled, "this host did not opt in");
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(pass.bindings[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        pass.bindings[0].member,
        meerkat_mob::AgentIdentity::from(MEMBER)
    );
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::OptedOut,
        "the machine's answer for a host that did not opt in"
    );

    // The read of the mob's realm shows the pass and its answer, and that
    // nothing was written.
    let status = mob_workgraph(&second.state, &mob_id)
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

    second
        .state
        .handle_for(&mob_id)
        .await
        .expect("the restored mob's handle")
        .crash_stop_preserving_durable_work_for_test()
        .await
        .expect("the second mob actor stops");
}

// ---------------------------------------------------------------------
// A host that opted in.
// ---------------------------------------------------------------------

/// The realm's configuration: this host opts in to the attention ledger
/// and names `witness` as the directory of its continuity witness.
fn write_opted_in_config(scope: &RuntimeScope, witness: &std::path::Path) {
    let paths =
        meerkat_store::realm_paths_in(&scope.locator.state_root, scope.locator.realm.as_str());
    std::fs::create_dir_all(&paths.root).expect("realm dir");
    std::fs::write(
        &paths.config_path,
        format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = {:?}\n",
            witness.display().to_string()
        ),
    )
    .expect("write the realm config");
}

/// Make a mob and seat its member through the mob tools; the mob's id.
async fn seat_member(dispatcher: &Arc<dyn AgentToolDispatcher>, name: &str) -> meerkat_mob::MobId {
    let created = call_tool_json(
        dispatcher,
        "t-create",
        "mob_create",
        serde_json::json!({"definition":{"id":unique_test_mob_id(name),"profiles":{"worker":{"model":"claude-sonnet-4-6","tools":{"comms":true}}}}}),
    )
    .await;
    let mob_id = meerkat_mob::MobId::from(
        created["mob_id"]
            .as_str()
            .expect("mob_create returns the mob id")
            .to_string(),
    );
    call_tool_json(
        dispatcher,
        "t-spawn",
        "mob_spawn_member",
        serde_json::json!({
            "mob_id": mob_id.as_str(),
            "specs": [{"profile": "worker", "agent_identity": MEMBER, "runtime_mode": "turn_driven"}]
        }),
    )
    .await;
    mob_id
}

/// A pursue-mode goal bound to the member, made through `service`.
async fn goal_for_member(
    service: meerkat::WorkGraphService,
    mob_id: &meerkat_mob::MobId,
) -> meerkat::GoalCreateResult {
    let target = meerkat_mob::lower_agent_identity_attention_target(
        mob_id,
        &meerkat_mob::AgentIdentity::from(MEMBER),
    )
    .expect("the member's attention target");
    service
        .create_goal(
            serde_json::from_value(serde_json::json!({
                "title": "a goal the member pursues",
                "target": target,
            }))
            .expect("a goal create request"),
        )
        .await
        .expect("create the goal")
}

async fn status_of(
    state: &meerkat_mob_mcp::MobMcpState,
    mob_id: &meerkat_mob::MobId,
    goal: &meerkat::GoalCreateResult,
) -> meerkat::GoalAttentionStatus {
    mob_workgraph(state, mob_id)
        .goal_attention_status(GoalStatusRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
}

/// Stop the mob's actor as the end of its process does: its durable work
/// stays.
async fn stop_mob(state: &meerkat_mob_mcp::MobMcpState, mob_id: &meerkat_mob::MobId) {
    state
        .handle_for(mob_id)
        .await
        .expect("the mob's handle")
        .crash_stop_preserving_durable_work_for_test()
        .await
        .expect("the mob actor stops");
}

/// The set's refusal, as a mob's create or load answers it.
fn refused_for_the_ledger_step(word: &str, reason: &str) -> bool {
    word.contains("the WorkGraph attention ledger's host start step failed")
        && word.contains("is not created or loaded")
        && word.contains(reason)
}

/// The definition of a mob with one profile, `worker`.
fn worker_mob(name: &str) -> meerkat_mob::MobDefinition {
    meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{}\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-6\"\n\n[profiles.worker.tools]\ncomms = true\n",
        unique_test_mob_id(name)
    ))
    .expect("the mob definition")
}

/// The CLI's mob host that opted in, with its witness directory. The mob
/// set's step before its first mob makes the ledger with the witness
/// enrolled and held. A goal a mob member makes for itself is its target's
/// own: it begins baselined and nothing is owed.
///
/// One handle holds a realm's witness. A second mob host composed on the
/// same realm while the first still holds its store (in this row the first
/// context, kept; in use a second process beside the host) cannot take the
/// witness: its ledger step fails, so it loads no mob and revives no
/// member.
///
/// Not shown here: the CLI's mob host after a restart, holding the witness
/// again. This row's member sessions are a stand-in service that does not
/// outlive a process, and a context that ended keeps its store for as long
/// as the test's process lives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_cli_mob_host_makes_a_witnessed_ledger_and_a_host_beside_it_loads_no_mob() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let witness = tempfile::tempdir().expect("witness directory");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    write_opted_in_config(&scope, witness.path());
    let sessions: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(TestMobSessionService::new());

    let first = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the first mob tools context");
    let mob_id = seat_member(&first.dispatcher(), "cli_pursuit_opted_in").await;
    // The member's own goal: made through the mob realm's service value
    // with the member's key as the origin of the write.
    let member_key = meerkat_mob::lower_agent_identity_owner_key(
        &mob_id,
        &meerkat_mob::AgentIdentity::from(MEMBER),
    )
    .expect("the member's key");
    let goal = goal_for_member(
        mob_workgraph(&first.state, &mob_id)
            .with_commit_origin(meerkat::WorkGraphCommitOrigin::Member(member_key)),
        &mob_id,
    )
    .await;
    let status = status_of(&first.state, &mob_id, &goal).await;
    assert_eq!(
        status.attention_turn_starts,
        Some(AttentionTurnStarts::OptedIn)
    );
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
    assert!(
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
        ),
        "the set's step before its first mob enrolled the witness and holds it: {:?}",
        status.attention_continuity
    );

    // The first context's mob stops and the context is kept: its store
    // handle goes on holding the witness.
    stop_mob(&first.state, &mob_id).await;
    let second = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the second mob tools context");
    let listed = second.state.mob_list().await.expect("the set's mobs");
    assert!(
        !listed.iter().any(|(listed, _)| listed == &mob_id),
        "the second host serves no mob: {listed:?}"
    );
    let refused = second
        .state
        .handle_for(&mob_id)
        .await
        .err()
        .expect("the second host loaded no mob")
        .to_string();
    assert!(
        refused.contains("quarantined") && refused_for_the_ledger_step(&refused, "another holder"),
        "the store is kept aside with the step's word: {refused}"
    );
    let pursuit = second
        .state
        .workgraph_pursuit()
        .expect("the CLI's mob set holds the host's WorkGraph pursuit");
    assert!(pursuit.host_start_pass(&mob_id).is_none(), "no pass began");
    let created = second
        .state
        .mob_create_definition(worker_mob("cli_pursuit_beside"))
        .await
        .expect_err("the second host creates no mob either");
    assert!(
        refused_for_the_ledger_step(&created.to_string(), "another holder"),
        "{created}"
    );
    drop(second);
    drop(first);
}

/// The CLI's mob host that opted in and names a witness directory that is
/// not there: its ledger step fails before any ledger is made, and the set
/// refuses the create of a mob with the step's own word.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_opted_in_cli_mob_host_without_its_witness_directory_creates_no_mob() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let parent = tempfile::tempdir().expect("parent directory");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    write_opted_in_config(&scope, &parent.path().join("not-there"));
    let sessions: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(TestMobSessionService::new());

    let host = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the mob tools context");
    let refused = host
        .state
        .mob_create_definition(worker_mob("cli_pursuit_no_witness"))
        .await
        .expect_err("the create is refused after a failed ledger step");
    assert!(
        refused_for_the_ledger_step(
            &refused.to_string(),
            "the witness directory cannot be resolved"
        ),
        "{refused}"
    );
    let listed = host.state.mob_list().await.expect("the set's mobs");
    assert!(listed.is_empty(), "nothing was created: {listed:?}");
}

/// `rkat config patch` says, for a patch that names a key of the attention
/// ledger, set or removed, when a host obeys the change: the keys are read
/// when a host starts, and the patch's answer does not show them. A patch
/// that names neither key says nothing.
#[test]
fn a_config_patch_of_an_attention_key_says_when_a_host_obeys_it() {
    for (key, value) in [
        (
            "workgraph_attention_ledger_enabled",
            serde_json::json!(true),
        ),
        (
            "workgraph_attention_ledger_enabled",
            serde_json::Value::Null,
        ),
        (
            "workgraph_attention_continuity_witness_dir",
            serde_json::json!("/var/lib/witness"),
        ),
    ] {
        let note = config_patch_note(&serde_json::json!({ "tools": { key: value.clone() } }))
            .expect("a patch that names a key says when it is obeyed");
        assert!(
            note.contains(key) && note.contains("next start"),
            "{key} = {value}: {note}"
        );
    }
    assert_eq!(
        config_patch_note(&serde_json::json!({ "tools": { "workgraph_enabled": true } })),
        None,
        "another key of the same table says nothing"
    );
    assert_eq!(
        config_patch_note(&serde_json::json!({ "max_tokens": 2048 })),
        None
    );
}

/// One process reads the two keys of the attention ledger once. A run or
/// a resume builds several WorkGraph services (the session tools', the
/// runtime executor's, the mob surface's), each from the realm's keys, and
/// a document rewritten while the process runs must not give it two
/// services that disagree. The first service is built over a document that
/// states nothing; the document then opts in and names a witness
/// directory; the second service of the same process, and its read of the
/// keys, answer what the first read answered. The next process of the
/// realm reads the document as it stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_process_reads_the_attention_keys_once_for_all_its_workgraph_services() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let witness = tempfile::tempdir().expect("witness directory");
    let scope = test_scope_with_context(temp.path().to_path_buf());

    let first = open_workgraph_service(&scope)
        .await
        .expect("the first WorkGraph service of the process");
    let read = cli_workgraph_attention_keys(&scope)
        .await
        .expect("the process's read of the keys");
    assert!(
        !read.ledger_enabled,
        "the document states nothing at the first read"
    );

    // The document is rewritten while the process runs.
    write_opted_in_config(&scope, witness.path());

    let second = open_workgraph_service(&scope)
        .await
        .expect("the second WorkGraph service of the process");
    assert_eq!(
        cli_workgraph_attention_keys(&scope)
            .await
            .expect("the same process's keys"),
        read,
        "one process answers one read of the keys"
    );
    assert_eq!(
        second.attention_ledger_opt_in(),
        first.attention_ledger_opt_in(),
        "the two services of one process state the same opt-in"
    );

    // The next process of the realm.
    let next = test_scope_with_context(temp.path().to_path_buf());
    let stated = cli_workgraph_attention_keys(&next)
        .await
        .expect("the next process's keys");
    assert!(
        stated.ledger_enabled,
        "the next process reads the document as it stands"
    );
    assert_eq!(
        stated.continuity_witness_dir.as_deref(),
        Some(witness.path())
    );
}

/// A mobpack deploy states nothing about the attention ledger, on both of
/// its surfaces, whatever the realm's documents say: every WorkGraph
/// service a deploy process builds (the deployed mob's, the rpc surface's,
/// its mob set's) takes the default keys, so the process makes no ledger,
/// enrolls no witness and starts no attention turn. Over a realm whose
/// document opts in and names a witness directory: the cli surface
/// deploys; the rpc surface's own goal status read answers `opted_out` for
/// a binding of the realm and `no_ledger` for its weighing; and after both
/// the witness directory holds nothing, so no ledger was made and no
/// witness enrolled. The cli surface has no read of its own: what the row
/// shows of it is that it deploys and makes nothing.
#[cfg(feature = "rpc-surface")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mobpack_deploy_states_nothing_about_the_attention_ledger() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    let temp = tempfile::tempdir().expect("tempdir must be created");
    let witness = tempfile::tempdir().expect("witness directory");
    let mut scope = test_scope_with_context(temp.path().to_path_buf());
    scope.user_config_root = Some(temp.path().to_path_buf());
    write_opted_in_config(&scope, witness.path());
    assert!(
        cli_workgraph_attention_keys(&scope)
            .await
            .expect("the realm's keys")
            .ledger_enabled,
        "the realm's document does opt in"
    );
    let pack_of = |name: &str| {
        let base = temp.path().join(name);
        std::fs::create_dir_all(&base).expect("the pack's directory");
        (
            create_mobpack_fixture_dir(&base),
            base.join("deploy.mobpack"),
        )
    };

    // The cli surface.
    let (mob_dir, pack) = pack_of("cli");
    execute_mob_pack(&mob_dir, &pack, None)
        .await
        .expect("pack succeeds");
    let output = execute_mob_deploy(
        &scope,
        &pack,
        "hello",
        Some(TrustPolicyArg::Permissive),
        DeploySurfaceArg::Cli,
        CliOverrides::default(),
    )
    .await
    .expect("the pack deploys over a realm that opts in");
    assert!(
        output.contains("deployed\tmob="),
        "unexpected output: {output}"
    );

    // A goal in the realm, written before the rpc deploy opens it, through
    // a service that states nothing: the rpc surface serves the WorkGraph's
    // reads and has no door that creates a goal.
    let binding_id = {
        let (_manifest, persistence) = create_persistence_bundle(&scope)
            .await
            .expect("the realm's persistence");
        let target = serde_json::to_value(meerkat::GoalAttentionTarget::Session {
            session_id: SessionId::new(),
        })
        .expect("a session target");
        let goal = scoped_workgraph_service(
            &scope,
            &persistence,
            &meerkat_core::WorkGraphAttentionHostKeys::default(),
        )
        .create_goal(
            serde_json::from_value(serde_json::json!({
                "title": "a goal on a deploy host",
                "target": target,
            }))
            .expect("a goal create request"),
        )
        .await
        .expect("create the goal");
        serde_json::to_value(&goal.attention.binding_id).expect("the binding id")
    };

    // The rpc surface, read through its own door.
    let (mob_dir, pack) = pack_of("rpc");
    execute_mob_pack(&mob_dir, &pack, None)
        .await
        .expect("pack succeeds");
    let (mut client_in, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(4 * 1024 * 1024);
    let mut responses = BufReader::new(client_out).lines();
    let scope_for_deploy = scope.clone();
    let deploy_task = tokio::spawn(async move {
        let deployment: std::pin::Pin<
            Box<dyn std::future::Future<Output = anyhow::Result<String>> + Send + '_>,
        > = Box::pin(execute_mob_deploy_internal(
            &scope_for_deploy,
            &pack,
            "hello",
            DeployInvocation {
                cli_trust_policy: Some(TrustPolicyArg::Permissive),
                surface: DeploySurfaceArg::Rpc,
                cli_overrides: CliOverrides::default(),
                rpc_io: Some((Box::new(BufReader::new(server_in)), Box::new(server_out))),
                config_observer: None,
            },
        ));
        deployment.await
    });
    let exchange = async {
        deploy_rpc_call(
            &mut client_in,
            &mut responses,
            1,
            "workgraph/goal/status",
            serde_json::json!({"binding_id": binding_id}),
        )
        .await
    };
    let status = tokio::time::timeout(DEADLINE, exchange)
        .await
        .expect("the deploy host answers");
    client_in.shutdown().await.expect("close deploy input");
    let output = deploy_task
        .await
        .expect("deploy task join")
        .expect("deploy exits after its input closes");
    assert!(
        output.contains("surface=rpc"),
        "unexpected output: {output}"
    );
    assert_eq!(
        status["result"]["attention_turn_starts"],
        serde_json::json!("opted_out"),
        "a deploy host reads its switch as off: {status}"
    );
    assert!(
        status["result"]["attention_weighing"]
            .to_string()
            .contains("no_ledger"),
        "a deploy host makes no ledger: {status}"
    );
    let held: Vec<_> = std::fs::read_dir(witness.path())
        .expect("the witness directory")
        .collect();
    assert!(
        held.is_empty(),
        "no witness was enrolled, so no ledger was made: {held:?}"
    );
}

/// The CLI's configuration commands and the two keys of the attention
/// ledger, which are read from the realm's document and are not members of
/// the typed configuration. `config patch` writes them into the document,
/// where the host's own reader finds them; what `config get` renders shows
/// neither; `config set`, a full replace of the typed configuration, keeps
/// what the document states when its input names neither key, and refuses
/// an input that names one, on or off: the keys are set by patch.
#[tokio::test]
async fn the_cli_config_commands_write_keep_and_do_not_show_the_attention_keys() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    let document =
        meerkat_store::realm_paths_in(&scope.locator.state_root, scope.locator.realm.as_str())
            .config_path;
    let stated = || {
        meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(
            &std::fs::read_to_string(&document).unwrap_or_default(),
        )
        .expect("the document's keys")
    };
    // What `config get` renders: the typed configuration of the realm's
    // own document, as text.
    async fn rendered(scope: &RuntimeScope) -> String {
        let (store, base_dir) = resolve_config_store(scope).await.expect("the config store");
        let snapshot = meerkat_core::ConfigRuntime::new(store, base_dir.join("config_state.json"))
            .get()
            .await
            .expect("the configuration");
        toml::to_string_pretty(&snapshot.config).expect("the rendered configuration")
    }

    handle_config_patch(
        None,
        Some(
            serde_json::json!({"tools": {
                "workgraph_attention_ledger_enabled": true,
                "workgraph_attention_continuity_witness_dir": "/var/lib/witness",
            }})
            .to_string(),
        ),
        None,
        &scope,
    )
    .await
    .expect("config patch");
    let after_patch = stated();
    assert!(after_patch.ledger_enabled, "the patch wrote the opt-in");
    assert_eq!(
        after_patch.continuity_witness_dir,
        Some(PathBuf::from("/var/lib/witness"))
    );
    assert_eq!(
        cli_workgraph_attention_keys(&scope)
            .await
            .expect("the host's read of the realm's documents"),
        after_patch,
        "the host reads what the patch wrote"
    );

    let shown = rendered(&scope).await;
    assert!(
        !shown.contains("workgraph_attention"),
        "config get shows neither key: {shown}"
    );

    // A full replace of what was read, with another key changed.
    let mut whole: toml::Table = toml::from_str(&shown).expect("the rendered configuration");
    whole.insert("max_tokens".to_string(), toml::Value::Integer(2048));
    handle_config_set(
        None,
        None,
        Some(toml::to_string(&whole).expect("the payload")),
        None,
        &scope,
    )
    .await
    .expect("config set");
    assert!(rendered(&scope).await.contains("max_tokens = 2048"));
    assert_eq!(stated(), after_patch, "a full replace keeps both keys");

    // A full replace that names a key is refused, on and off, as TOML and
    // as JSON: the typed configuration has no such member and would drop
    // the statement without a word. The refusal names the key and the way
    // to set it, and nothing is written.
    let before = std::fs::read_to_string(&document).expect("the document");
    for (key, value) in [
        (
            "workgraph_attention_ledger_enabled",
            toml::Value::Boolean(false),
        ),
        (
            "workgraph_attention_ledger_enabled",
            toml::Value::Boolean(true),
        ),
        (
            "workgraph_attention_continuity_witness_dir",
            toml::Value::String("/other/witness".to_string()),
        ),
    ] {
        let mut naming = whole.clone();
        naming.insert("max_tokens".to_string(), toml::Value::Integer(4096));
        naming
            .get_mut("tools")
            .and_then(toml::Value::as_table_mut)
            .expect("the tools table")
            .insert(key.to_string(), value.clone());
        let as_toml = toml::to_string(&naming).expect("the payload");
        let as_json = serde_json::to_string(&naming).expect("the payload");
        for (json, toml_payload) in [(None, Some(as_toml)), (Some(as_json), None)] {
            let refused = handle_config_set(None, json, toml_payload, None, &scope)
                .await
                .expect_err("a full replace that names a key is refused");
            let said = refused.to_string();
            assert!(
                said.contains(key) && said.contains("by patch"),
                "{key} = {value}: the refusal names the key and the patch: {said}"
            );
        }
    }
    assert_eq!(
        std::fs::read_to_string(&document).expect("the document"),
        before,
        "a refused replace writes nothing"
    );

    // A patch with a null removes a key.
    handle_config_patch(
        None,
        Some(
            serde_json::json!({"tools": {"workgraph_attention_ledger_enabled": null}}).to_string(),
        ),
        None,
        &scope,
    )
    .await
    .expect("config patch");
    assert!(!stated().ledger_enabled);
    assert_eq!(
        stated().continuity_witness_dir,
        after_patch.continuity_witness_dir
    );
}

// ---------------------------------------------------------------------
// The operator's commands on the attention ledger.
// ---------------------------------------------------------------------

use crate::workgraph_attention_operator::{
    DeclareRestoreOutcome, OperatorRealm, ReconcileOutcome, ReconcileSelection, ReconcileStatement,
    declare_restore, reconcile,
};

/// The realm of `scope`, as the operator's commands take it.
fn operator_realm(scope: &RuntimeScope) -> OperatorRealm {
    OperatorRealm {
        realm_id: scope.locator.realm.to_string(),
        state_root: scope.locator.state_root.clone(),
        realm_root: meerkat_store::realm_paths_in(
            &scope.locator.state_root,
            scope.locator.realm.as_str(),
        )
        .root,
    }
}

/// A store a Core host wrote, and the ledger a Core host's first opted-in
/// start makes over it.
///
/// The CLI's mob host, not opted in, makes a mob and a goal for its member:
/// the store holds a goal and no ledger. The host is stopped. The realm's
/// configuration then opts in and names an existing witness directory, and
/// a host starts on the realm: the start step every stock host runs
/// (`meerkat::surface::run_host_workgraph_start` over
/// `meerkat::surface::host_workgraph_service`), on a store handle of its
/// own, which ends with the step as a process would. Returns the mob, the
/// goal, the witness directory and what that start answered.
async fn a_ledger_a_core_host_made_over_earlier_goals(
    scope: &RuntimeScope,
    parent: &std::path::Path,
    sessions: &Arc<dyn meerkat_mob::MobSessionService>,
    name: &str,
) -> (
    meerkat_mob::MobId,
    meerkat::GoalCreateResult,
    std::path::PathBuf,
    meerkat::AttentionLedgerHostStartOutcome,
) {
    // The host that did not opt in is one process: it reads the keys once
    // and holds them. `scope` stays what the next process of the realm
    // holds, which reads the document as the operator leaves it below.
    let host = prepare_run_mob_tools(&scope.as_another_process(), Arc::clone(sessions))
        .await
        .expect("the host's mob tools context");
    let mob_id = seat_member(&host.dispatcher(), name).await;
    let goal = goal_for_member(mob_workgraph(&host.state, &mob_id), &mob_id).await;
    stop_mob(&host.state, &mob_id).await;
    drop(host);

    let witness = parent.join("witness");
    std::fs::create_dir_all(&witness).expect("the witness directory");
    write_opted_in_config(scope, &witness);
    let realm = operator_realm(scope);
    let attention = cli_workgraph_attention_keys(scope)
        .await
        .expect("what the realm's documents state about the attention ledger");
    let store: Arc<dyn meerkat::WorkGraphStore> = Arc::new(
        meerkat::SqliteWorkGraphStore::open(realm.realm_root.join("workgraph.sqlite3"))
            .expect("the realm's WorkGraph store"),
    );
    let service = meerkat::surface::host_workgraph_service(
        store,
        &realm.realm_id,
        &attention,
        Some(&realm.realm_root),
    );
    let outcome = meerkat::surface::run_host_workgraph_start(&service)
        .await
        .expect("the opted-in start over earlier goals is not a failed start");
    drop(service);
    (mob_id, goal, witness, outcome)
}

/// The read that says the witness is held, names the ledger at `epoch` and
/// carries it.
fn witness_carries_at(status: &meerkat::GoalAttentionStatus, epoch: u64) -> bool {
    matches!(
        &status.attention_continuity,
        Some(meerkat::AttentionContinuityView::Read {
            ledger_epoch,
            enrolled: true,
            witness: meerkat::AttentionWitnessView::Held {
                names_ledger: true,
                epoch: witness_epoch,
                ..
            },
            verdict: meerkat::AttentionContinuityVerdict::Carried,
            ..
        }) if *ledger_epoch == epoch && *witness_epoch == epoch
    )
}

/// `rkat workgraph attention-reconcile` on a store a Core host wrote: the
/// host opted in over a goal its store already held. Its first opted-in
/// start is taken, the witness carries the new ledger, and the earlier
/// goal's record is unresolved: the host starts nothing for it. A dry run
/// lists that record, as the ledger reads it, and writes nothing; it is
/// listed by its binding too. `--all-awaiting --apply`, through the
/// command, reconciles it by an act of its own, attributed to the
/// operator. No declared restore is needed: the witness carries the
/// ledger. A second run finds nothing, and the host's next start reads the
/// record baselined, with the operator's receipt, and its pass
/// `up_to_date`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_reconciliation_opens_the_goals_a_core_host_held_before_it_opted_in() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let parent = tempfile::tempdir().expect("parent directory");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    let sessions: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(TestMobSessionService::new());
    let (mob_id, goal, witness, started) = a_ledger_a_core_host_made_over_earlier_goals(
        &scope,
        parent.path(),
        &sessions,
        "cli_reconcile",
    )
    .await;
    assert_eq!(
        started,
        meerkat::AttentionLedgerHostStartOutcome::Taken,
        "the first opted-in start over an earlier goal is taken"
    );
    let realm = operator_realm(&scope);
    let work_realm = meerkat_core::mob_realm_id(mob_id.as_str())
        .expect("the mob's realm")
        .to_string();
    let namespace = meerkat::WorkNamespace::default();

    // A dry run lists what awaits and writes nothing.
    let awaiting = reconcile(
        &realm,
        &work_realm,
        &namespace,
        &witness,
        ReconcileSelection::AllAwaiting,
        None,
    )
    .await
    .expect("the run");
    let ReconcileOutcome::Awaiting { records } = &awaiting.outcome else {
        panic!(
            "the dry run lists the awaiting records: {:?}",
            awaiting.outcome
        );
    };
    assert_eq!(
        records.len(),
        1,
        "the earlier goal's record awaits: {records:?}"
    );
    assert_eq!(records[0].binding_id, goal.attention.binding_id);
    assert_eq!(
        records[0].record,
        meerkat::AttentionWeighingRecordValue::Unresolved
    );
    assert_eq!((records[0].record_epoch, records[0].ledger_epoch), (1, 1));
    let named = reconcile(
        &realm,
        &work_realm,
        &namespace,
        &witness,
        ReconcileSelection::Binding(goal.attention.binding_id.clone()),
        None,
    )
    .await
    .expect("the run");
    assert!(
        matches!(&named.outcome, ReconcileOutcome::Awaiting { records } if records.len() == 1),
        "the named record takes a reconciliation: {:?}",
        named.outcome
    );

    // Through the command itself.
    handle_workgraph_command(
        WorkGraphCommands::AttentionReconcile {
            witness_dir: witness.clone(),
            binding: None,
            all_awaiting: true,
            mob: Some(mob_id.as_str().to_string()),
            namespace: None,
            starts: None,
            binding_revision: None,
            item_revision: None,
            principal: Some("the row's operator".to_string()),
            reason: Some("the host opted in over goals it already held".to_string()),
            apply: true,
            json: true,
        },
        &scope,
    )
    .await
    .expect("the awaiting record is reconciled");

    // Nothing awaits any more.
    let after = reconcile(
        &realm,
        &work_realm,
        &namespace,
        &witness,
        ReconcileSelection::AllAwaiting,
        Some(ReconcileStatement {
            read: None,
            principal: "the row's operator".to_string(),
            reason: "a second run".to_string(),
        }),
    )
    .await
    .expect("the run");
    assert!(
        matches!(&after.outcome, ReconcileOutcome::ReconciledAwaiting { records } if records.is_empty()),
        "no record awaits after the reconciliation: {:?}",
        after.outcome
    );

    // The host's next start: the record is baselined and nothing is owed.
    let host = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the host's next mob tools context");
    host.state.mob_list().await.expect("the set restores");
    let pass = completed_pass(&host.state, &mob_id).await;
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::UpToDate,
        "nothing is owed for the work already there"
    );
    let status = status_of(&host.state, &mob_id, &goal).await;
    match &status.attention_weighing {
        Some(AttentionWeighingView::Row {
            record: meerkat::AttentionWeighingRecordValue::Baselined,
            starts: 0,
            reconciliations,
            ..
        }) => {
            assert_eq!(reconciliations.len(), 1, "one receipt: {reconciliations:?}");
            assert_eq!(reconciliations[0].principal, "the row's operator");
            assert_eq!(
                reconciliations[0].reason,
                "the host opted in over goals it already held"
            );
        }
        other => panic!("the reconciled record is baselined: {other:?}"),
    }
    assert!(
        witness_carries_at(&status, 1),
        "the witness carries the ledger: {:?}",
        status.attention_continuity
    );
    stop_mob(&host.state, &mob_id).await;
}

/// `rkat workgraph attention-declare-restore` on a store a Core host wrote
/// (the same store: an opted-in ledger over an earlier goal). While a host
/// holds a lease on the realm the command is refused. A dry run declares
/// nothing. `--apply`, through the command, declares: the ledger's epoch
/// rises and the witness is seated on it. The host's next start holds that
/// witness, which carries the ledger at the new epoch; the record of the
/// earlier epoch is no longer carried by the ledger's evidence, so the
/// pass answers `untrusted` and nothing starts; it waits for its
/// reconciliation, which the same handle then takes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_declared_restore_raises_the_epoch_of_a_ledger_a_core_host_wrote() {
    let temp = tempfile::tempdir().expect("tempdir must be created");
    let parent = tempfile::tempdir().expect("parent directory");
    let scope = test_scope_with_context(temp.path().to_path_buf());
    let sessions: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(TestMobSessionService::new());
    let (mob_id, goal, witness, _started) = a_ledger_a_core_host_made_over_earlier_goals(
        &scope,
        parent.path(),
        &sessions,
        "cli_declare_restore",
    )
    .await;
    let realm = operator_realm(&scope);
    let work_realm = meerkat_core::mob_realm_id(mob_id.as_str())
        .expect("the mob's realm")
        .to_string();
    let namespace = meerkat::WorkNamespace::default();

    // A host on the realm: refused, nothing asked of the ledger.
    let lease = meerkat_store::start_realm_lease_in(
        &scope.locator.state_root,
        scope.locator.realm.as_str(),
        Some("instance"),
        "rkat-rpc",
    )
    .await
    .expect("a host's lease");
    let refused = declare_restore(&realm, &witness, true)
        .await
        .expect("the run");
    assert!(
        matches!(&refused.outcome, DeclareRestoreOutcome::Refused { reason } if reason.contains("rkat-rpc")),
        "refused while a host holds the realm: {:?}",
        refused.outcome
    );
    lease.shutdown().await;

    // A dry run declares nothing.
    let dry = declare_restore(&realm, &witness, false)
        .await
        .expect("the run");
    assert_eq!(dry.outcome, DeclareRestoreOutcome::WouldDeclare);

    // Through the command itself.
    handle_workgraph_command(
        WorkGraphCommands::AttentionDeclareRestore {
            witness_dir: witness.clone(),
            apply: true,
            json: true,
        },
        &scope,
    )
    .await
    .expect("the restore is declared");

    // The record of the earlier epoch awaits, as the ledger lists it.
    let awaiting = reconcile(
        &realm,
        &work_realm,
        &namespace,
        &witness,
        ReconcileSelection::AllAwaiting,
        None,
    )
    .await
    .expect("the run");
    let ReconcileOutcome::Awaiting { records } = &awaiting.outcome else {
        panic!(
            "the dry run lists the awaiting records: {:?}",
            awaiting.outcome
        );
    };
    assert_eq!(records.len(), 1, "the earlier record awaits: {records:?}");
    assert_eq!((records[0].record_epoch, records[0].ledger_epoch), (1, 2));

    // The host's next start: the witness carries the declared ledger, and
    // the earlier record starts nothing.
    let host = prepare_run_mob_tools(&scope, Arc::clone(&sessions))
        .await
        .expect("the host's next mob tools context");
    host.state.mob_list().await.expect("the set restores");
    let pass = completed_pass(&host.state, &mob_id).await;
    assert_eq!(pass.bindings.len(), 1, "one eligible binding: {pass:?}");
    assert_eq!(
        pass.bindings[0].decision,
        AttentionStartPassDecision::Untrusted,
        "the earlier record waits for its reconciliation and starts nothing"
    );
    let status = status_of(&host.state, &mob_id, &goal).await;
    assert!(
        witness_carries_at(&status, 2),
        "the declared ledger is carried by its witness at the new epoch: {:?}",
        status.attention_continuity
    );
    stop_mob(&host.state, &mob_id).await;
}
