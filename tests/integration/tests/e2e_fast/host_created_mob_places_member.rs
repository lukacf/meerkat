//! A mob its host created places a member on a bound member host, where the
//! host gives its mobs no tools of its own.
//!
//! Three rows, each with a real in-process member host over loopback:
//!
//! - a host that composes the shared mob surface (`MobMcpState`) itself, as
//!   an embedding host does: it creates a mob for itself (no session owns
//!   it), binds the member host to it, seats one member locally and one on
//!   that host;
//! - the control: the stock JSON-RPC server's own composition of that
//!   surface (`compose_rpc_mob_state`), driven over its router as a client
//!   drives it (`mob/create`, `mob/bind_host`, then `mob/spawn` with the
//!   bind report's host id as `placement`). That server gives every mob a
//!   tools provider of its own, so the placement is refused, with
//!   MobMachine's own word for the cause, and nothing is placed;
//! - the shared host bind of a mob that is not running: the owner the bind
//!   offers first is refused, and the bind's own answer stands.
//!
//! Deterministic: scripted clients, loopback listeners, no provider.

#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::sync::Arc;

use super::{council_support, support};

use council_support::{
    CouncilFixture, ScriptedCouncilClient, ScriptedTurn, identity, participant_profile,
};
use meerkat::{AgentFactory, Config};
use meerkat_core::{ConfigRuntime, MemoryConfigStore};
use meerkat_mob::definition::SkillSource;
use meerkat_mob::{MobBackendKind, MobDefinition, MobRuntimeMode, ProfileBinding, ProfileName};
use meerkat_rpc::protocol::{RpcError, RpcId, RpcRequest};
use meerkat_rpc::router::{MethodRouter, NotificationSink};
use meerkat_rpc::session_runtime::SessionRuntime;
use serde_json::{Value, json};
use support::{
    HostFixtureOptions, REAL_COMMS_TEST_LOCK, descriptor_to_bind_request, spawn_host_daemon_fixture,
};
use tokio::sync::mpsc;

/// A mob with one profile that needs nothing of the controlling host to be
/// built elsewhere: a skill of its own, no WorkGraph tools, no external
/// tools.
fn portable_definition(id: &str) -> MobDefinition {
    let mut profile = participant_profile("host-created mob participant");
    profile.skills = vec!["participant-base".to_string()];
    let mut definition = MobDefinition::explicit(id);
    // The shared acceptor is the controller's reverse lane. Do not let the
    // definition's private bridge default shadow this process-wide binding.
    if let Some(external) = definition.backend.external.as_mut() {
        external.supervisor_bridge = None;
    }
    definition.profiles.insert(
        ProfileName::from("participant"),
        ProfileBinding::Inline(Box::new(profile)),
    );
    definition.skills.insert(
        "participant-base".to_string(),
        SkillSource::Inline {
            content: "Answer the prompt you are given concisely.".to_string(),
        },
    );
    definition
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mob_its_host_created_places_a_member_on_a_bound_host() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = CouncilFixture::new_with(
        |_request| ScriptedTurn::Text("local member ready".to_string()),
        |state, _root| {
            let acceptor = meerkat_mob::ControllingAcceptorConfig::for_session_service(
                "127.0.0.1:0".parse().expect("loopback controller acceptor"),
                None,
                state.session_service(),
            );
            state.with_controlling_acceptor(acceptor)
        },
    );
    let mob_id = fixture.source_mob_id();

    let host_client = Arc::new(ScriptedCouncilClient::new(|_request| {
        ScriptedTurn::Text("placed member ready".to_string())
    }));
    let host = spawn_host_daemon_fixture(HostFixtureOptions {
        member_llm_client: Some(host_client),
        ..HostFixtureOptions::named("host-created-mob-host").with_member_build()
    })
    .await
    .expect("real member-build host");

    // The host creates the mob itself, as `mob/create` does: no session owns
    // it.
    fixture
        .state
        .mob_create_definition(portable_definition(mob_id.as_str()))
        .await
        .expect("the host creates its mob");
    fixture
        .state
        .mob_spawn(
            &mob_id,
            ProfileName::from("participant"),
            identity("local-one"),
            Some(MobRuntimeMode::TurnDriven),
            Some(MobBackendKind::Session),
            None,
        )
        .await
        .expect("seat a local member");

    let bound = fixture
        .state
        .mob_bind_host(
            &mob_id,
            descriptor_to_bind_request(&host.current_descriptor()),
        )
        .await
        .expect("bind the member host to the host's mob");

    fixture
        .state
        .mob_spawn(
            &mob_id,
            ProfileName::from("participant"),
            identity("placed-one"),
            Some(MobRuntimeMode::TurnDriven),
            None,
            Some(bound.host_id.clone().into()),
        )
        .await
        .expect("a mob its host created places a member on its bound host");

    // The mob lists both members, and the host holds the placed one.
    let handle = fixture
        .state
        .handle_for(&mob_id)
        .await
        .expect("the mob's handle");
    let roster = handle.roster().await;
    let mut seated = roster
        .list()
        .map(|entry| entry.agent_identity.to_string())
        .collect::<Vec<_>>();
    seated.sort();
    assert_eq!(seated, ["local-one", "placed-one"]);
    let hosts = fixture
        .state
        .mob_hosts(&mob_id)
        .await
        .expect("the mob's hosts");
    assert_eq!(hosts.hosts.len(), 1, "{hosts:?}");
    assert_eq!(hosts.hosts[0].materialized_member_count, 1, "{hosts:?}");
}

/// The definition of the JSON-RPC row, as a client sends it: the same one
/// profile, with a skill of its own and no tool of the controlling host.
fn portable_definition_json(id: &str) -> Value {
    json!({
        "id": id,
        "skills": {
            "participant-base": {
                "source": "inline",
                "content": "Answer the prompt you are given concisely."
            }
        },
        "profiles": {
            "participant": {
                "model": "claude-sonnet-4-5",
                "skills": ["participant-base"],
                "tools": { "comms": true },
                "peer_description": "host-created mob participant",
                "runtime_mode": "turn_driven"
            }
        },
        "wiring": { "auto_wire_orchestrator": false, "role_wiring": [] }
    })
}

/// The stock JSON-RPC server in process: its session runtime, its own
/// composition of the mob surface with the controller's reverse lane, and a
/// router over both. No default model client is installed, as the stock
/// server has none.
struct StockRpc {
    router: MethodRouter,
    _notifications: mpsc::Receiver<meerkat_rpc::protocol::RpcNotification>,
    _root: tempfile::TempDir,
}

fn stock_rpc() -> StockRpc {
    let temp = tempfile::TempDir::new().expect("row directory");
    let root = temp.path();
    let project_root = root.join("project-root");
    std::fs::create_dir_all(&project_root).expect("project root");
    let runtime_root = root.join("runtime-root");
    let factory = AgentFactory::new(runtime_root.join("factory-store"))
        .user_config_root(root.join("user-config"))
        .runtime_root(runtime_root.clone())
        .project_root(project_root.clone())
        .context_root(project_root)
        .builtins(false)
        .shell(false)
        .comms(true)
        .mob(true);
    let config = Config::default();
    let persistence = meerkat::PersistenceBundle::new(
        Arc::new(meerkat::MemoryStore::new()),
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    )
    .expect("construct runtime authority");
    let runtime = SessionRuntime::new(
        factory,
        config.clone(),
        64,
        persistence,
        NotificationSink::noop(),
    )
    .expect("compose the RPC session runtime");
    let config_store: Arc<dyn meerkat_core::ConfigStore> =
        Arc::new(MemoryConfigStore::new(config, meerkat_models::canonical()));
    runtime.set_config_runtime(Arc::new(ConfigRuntime::new(
        Arc::clone(&config_store),
        runtime_root.join("config_state.json"),
    )));
    let runtime = Arc::new(runtime);
    let acceptor = meerkat_mob::ControllingAcceptorConfig::for_session_service(
        "127.0.0.1:0".parse().expect("loopback controller acceptor"),
        None,
        runtime.session_service(),
    );
    let mob_state =
        meerkat_rpc::router::compose_rpc_mob_state(&runtime, &config_store, Some(acceptor))
            .expect("the stock RPC composition of the mob surface");
    let (notif_tx, notifications) = mpsc::channel(256);
    let router = MethodRouter::new_with_mob_state(
        runtime,
        config_store,
        NotificationSink::new(notif_tx),
        mob_state,
    );
    StockRpc {
        router,
        _notifications: notifications,
        _root: temp,
    }
}

/// One call over the router, as a client makes it: the result, or the
/// server's error as the client reads it.
async fn rpc_answer(router: &MethodRouter, method: &str, params: Value) -> Result<Value, RpcError> {
    let response = router
        .dispatch(RpcRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(RpcId::Num(1)),
            method: method.to_string(),
            params: Some(
                serde_json::value::RawValue::from_string(params.to_string())
                    .expect("request parameters"),
            ),
        })
        .await
        .unwrap_or_else(|| panic!("{method} was not answered"));
    match response.error {
        Some(error) => Err(error),
        None => Ok(
            serde_json::from_str(response.result.as_ref().expect("result").get())
                .expect("result JSON"),
        ),
    }
}

/// A call the row needs answered: a refusal fails the row with the server's
/// own error.
async fn rpc_call(router: &MethodRouter, method: &str, params: Value) -> Value {
    rpc_answer(router, method, params)
        .await
        .unwrap_or_else(|error| panic!("{method} was refused: {error:?}"))
}

/// The stock JSON-RPC server does not place a member, and names the cause.
///
/// The server gives every mob it builds a tools provider of its own (its
/// clients' callback tools), and a member built on another host cannot
/// carry such tools. MobMachine refuses a placement in a mob that has them
/// instead of launching a member without them. The walk is the guide's:
/// `mob/create`, `mob/bind_host`, `mob/spawn` with the bind report's host id
/// as `placement`. The bind goes through; the spawn is refused, nothing is
/// built on the host and the mob seats nobody. The refusal carries
/// MobMachine's token for the cause in its message and has no data member,
/// so the row reads the token and not the sentence around it.
#[tokio::test(flavor = "multi_thread")]
async fn the_stock_rpc_server_refuses_a_placement_for_its_mobs_own_tools() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let stock = stock_rpc();

    let host_client = Arc::new(ScriptedCouncilClient::new(|_request| {
        ScriptedTurn::Text("placed member ready".to_string())
    }));
    let host = spawn_host_daemon_fixture(HostFixtureOptions {
        member_llm_client: Some(host_client),
        ..HostFixtureOptions::named("stock-rpc-refuses-host").with_member_build()
    })
    .await
    .expect("real member-build host");

    // A mob the server creates for its client: no session owns it.
    let mob_id = format!("stock-rpc-refuses-{}", uuid::Uuid::new_v4().simple());
    let created = rpc_call(
        &stock.router,
        "mob/create",
        json!({ "definition": portable_definition_json(&mob_id) }),
    )
    .await;
    assert_eq!(created["mob_id"], json!(mob_id), "{created}");
    let bound = rpc_call(
        &stock.router,
        "mob/bind_host",
        json!({ "mob_id": mob_id, "descriptor": host.current_descriptor() }),
    )
    .await;
    let host_id = bound["host_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the bind report names no host: {bound}"))
        .to_string();

    let refusal = rpc_answer(
        &stock.router,
        "mob/spawn",
        json!({
            "mob_id": mob_id,
            "profile": "participant",
            "agent_identity": "placed-one",
            "placement": host_id,
        }),
    )
    .await
    .expect_err("the stock server places no member");
    assert_eq!(
        refusal.code, -32602,
        "the placement is refused as a request the server cannot take: {refusal:?}"
    );
    assert!(
        refusal
            .message
            .contains("NonPortableMobDefaultExternalTools"),
        "the placement is refused for the mob's own tools, by MobMachine's token: {refusal:?}"
    );

    // Nothing was built on the host, and the mob seats nobody.
    let hosts = rpc_call(&stock.router, "mob/hosts", json!({ "mob_id": mob_id })).await;
    assert_eq!(
        hosts["hosts"][0]["materialized_member_count"],
        json!(0),
        "{hosts}"
    );
    let members = rpc_call(&stock.router, "mob/members", json!({ "mob_id": mob_id })).await;
    assert!(
        !members.to_string().contains("placed-one"),
        "a refused placement seats nobody: {members}"
    );
}

/// The shared host bind of a mob that is not running answers as the bind
/// itself does.
///
/// The shared bind offers the mob an owner first, and only a running mob
/// takes one. That refusal is not the bind's answer: the bind below it
/// decides, as it did before the shared bind gave any mob an owner. So a
/// stopped mob answers the shared bind what its handle answers the same
/// request, and it has no owner afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn the_shared_host_bind_of_a_stopped_mob_answers_as_the_bind_itself_does() {
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = CouncilFixture::new_with(
        |_request| ScriptedTurn::Text("no member is seated".to_string()),
        |state, _root| {
            let acceptor = meerkat_mob::ControllingAcceptorConfig::for_session_service(
                "127.0.0.1:0".parse().expect("loopback controller acceptor"),
                None,
                state.session_service(),
            );
            state.with_controlling_acceptor(acceptor)
        },
    );
    let mob_id = fixture.source_mob_id();
    let host = spawn_host_daemon_fixture(HostFixtureOptions::named("stopped-mob-host"))
        .await
        .expect("real member host");

    fixture
        .state
        .mob_create_definition(portable_definition(mob_id.as_str()))
        .await
        .expect("the host creates its mob");
    fixture.state.mob_stop(&mob_id).await.expect("stop the mob");
    let handle = fixture
        .state
        .handle_for(&mob_id)
        .await
        .expect("the mob's handle");

    let by_the_handle = match handle
        .bind_host(descriptor_to_bind_request(&host.current_descriptor()))
        .await
    {
        Ok(_) => panic!("a stopped mob took a host through its handle"),
        Err(error) => error.to_string(),
    };
    let by_the_shared_bind = match fixture
        .state
        .mob_bind_host(
            &mob_id,
            descriptor_to_bind_request(&host.current_descriptor()),
        )
        .await
    {
        Ok(_) => panic!("a stopped mob took a host through the shared bind"),
        Err(error) => error.to_string(),
    };
    assert_eq!(
        by_the_shared_bind, by_the_handle,
        "the shared bind answers the bind's own refusal"
    );
    assert_eq!(
        handle.owner_bridge_session_lifecycle_authority(),
        None,
        "a mob that is not running took no owner"
    );
}
