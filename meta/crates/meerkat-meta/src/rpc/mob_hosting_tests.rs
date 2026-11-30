//! Rows of the methods over the mobs of a host: `meta/mobs/*`.
//!
//! The fixture is a launch that declares its mob to its mob set, as the
//! gateways do, in memory. Every request goes through the stdio dispatch,
//! as a host's own request does. Every launch lets a request resolve the
//! mobs its mob set built for the host, which is what makes the runtime
//! name the mobs it keeps an entry for and serve the family.

#![allow(clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use meerkat::{AgentFactory, Config, FactoryAgentBuilder};
use meerkat_mob::{MobDefinition, MobId, SpawnMemberSpec};
use serde_json::{Value, json};

use crate::blob_store::{Base64BlobStoreAdapter, ObjectStoreBlobStore};
use crate::mob_handle_runtime::{MobBootstrapOptions, MobBootstrapSpec};
use crate::runtime::{InMemoryMetadataStore, RuntimeOptions};
use crate::{DiscoverySpec, MetaConfig, MobRuntimeDelivery, UnifiedRuntime};

/// The code of the family's own refusals.
const REFUSED: i64 = -32059;

/// The TOML of a definition with one profile under the id `mob_id`.
pub(crate) fn config(mob_id: &str) -> String {
    format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n[profiles.worker.tools]\ncomms = true\n"
    )
}

/// An id of its own that sorts by `lead`.
fn id(lead: &str) -> String {
    format!("{lead}-mob-hosting-{}", uuid::Uuid::new_v4().simple())
}

fn definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&config(mob_id)).expect("a definition with one profile")
}

/// A runtime whose launch declares the mob `mob_id` to its mob set, in
/// memory: its requests resolve the mobs that set builds for the host.
pub(crate) async fn host(temp: &tempfile::TempDir, mob_id: &str) -> UnifiedRuntime {
    launched(temp, mob_id, false).await
}

/// [`host`] whose launch mob and the mobs the host creates beside it are
/// kept in stores under `temp`: the mob set can load each of them again.
pub(crate) async fn stored_host(temp: &tempfile::TempDir, mob_id: &str) -> UnifiedRuntime {
    launched(temp, mob_id, true).await
}

/// The launch of [`host`] and [`stored_host`]: it declares its mob to its
/// mob set.
async fn launched(temp: &tempfile::TempDir, mob_id: &str, stored: bool) -> UnifiedRuntime {
    launched_keeping(temp, mob_id, stored, Arc::new(InMemoryMetadataStore::new())).await
}

/// [`launched`] whose host keeps its records in `metadata`.
async fn launched_keeping(
    temp: &tempfile::TempDir,
    mob_id: &str,
    stored: bool,
    metadata: Arc<dyn crate::runtime::PersistentMetadataStore>,
) -> UnifiedRuntime {
    launched_on(
        temp,
        mob_id,
        stored,
        metadata,
        Arc::new(meerkat_client::TestClient::default()),
    )
    .await
}

/// [`launched_keeping`] whose members run on `model`.
async fn launched_on(
    temp: &tempfile::TempDir,
    mob_id: &str,
    stored: bool,
    metadata: Arc<dyn crate::runtime::PersistentMetadataStore>,
    model: Arc<dyn meerkat_client::LlmClient>,
) -> UnifiedRuntime {
    launched_with_its_machine(temp, mob_id, stored, metadata, model)
        .await
        .0
}

/// [`launched_on`], with the runtime machine the launch's sessions run on.
async fn launched_with_its_machine(
    temp: &tempfile::TempDir,
    mob_id: &str,
    stored: bool,
    metadata: Arc<dyn crate::runtime::PersistentMetadataStore>,
    model: Arc<dyn meerkat_client::LlmClient>,
) -> (UnifiedRuntime, Arc<meerkat_runtime::MeerkatMachine>) {
    let (mut runtime, machine) = bootstrapped_on(temp, mob_id, stored, metadata, model).await;
    // What a gateway without an identity plane does after its bootstrap: a
    // launch mob an earlier host of the same state stopped at its shutdown
    // is run again.
    runtime
        .activate_without_identity_context()
        .await
        .expect("the launch runs its mob");
    (runtime, machine)
}

/// The bootstrap of [`launched_on`], before the launch runs its mob or
/// installs an identity plane, with the runtime machine its sessions run
/// on.
async fn bootstrapped_on(
    temp: &tempfile::TempDir,
    mob_id: &str,
    stored: bool,
    metadata: Arc<dyn crate::runtime::PersistentMetadataStore>,
    model: Arc<dyn meerkat_client::LlmClient>,
) -> (UnifiedRuntime, Arc<meerkat_runtime::MeerkatMachine>) {
    let definition = definition(mob_id);
    let store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let blobs: Arc<dyn meerkat_core::BlobStore> = Arc::new(Base64BlobStoreAdapter::new(Arc::new(
        ObjectStoreBlobStore::memory(),
    )));
    let machine = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(store.clone(), blobs.clone())
            .expect("the runtime machine"),
    );
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(meerkat::MemoryDetachedJobStore::new());
    let mut builder = FactoryAgentBuilder::new(
        AgentFactory::new(temp.path()).builtins(false).comms(true),
        Config::default(),
    );
    builder.default_detached_job_store = Some(Arc::clone(&jobs));
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        builder,
        8,
        Arc::new(meerkat_store::MemoryStore::new()),
        store.clone(),
        blobs,
    ));
    let namespace = definition.id.to_string();
    let (launch_store, child_mobs) = if stored {
        (
            crate::mob_composition_manifest::declared_mob_store(
                temp.path().join("launch_mob.sqlite3"),
            ),
            crate::ChildMobStorage::Durable(
                crate::storage_layout::MetaStorageLayout::with_injected_roots(
                    temp.path().to_path_buf(),
                    None,
                ),
            ),
        )
    } else {
        (
            crate::mob_composition_manifest::DeclaredMobStore::in_memory(),
            crate::ChildMobStorage::ProcessBound,
        )
    };
    let spec = MobBootstrapSpec::declared(definition, launch_store, service)
        .with_session_runtime_adapter(Arc::clone(&machine))
        .expect("the launch adopts the runtime machine")
        .with_runtime_delivery(MobRuntimeDelivery::new(store, jobs))
        .with_agent_mob_tools(Arc::new(std::sync::RwLock::new(None)))
        .expect("the agent mob tools")
        .with_child_mob_storage(child_mobs)
        .with_options(MobBootstrapOptions {
            allow_ephemeral_sessions: false,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(model),
        });
    let runtime = Box::pin(UnifiedRuntime::bootstrap_with_options(
        spec,
        MetaConfig {
            modules: Vec::new(),
            discovery: DiscoverySpec {
                namespace,
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        },
        Vec::new(),
        Duration::from_secs(2),
        RuntimeOptions::default(),
        metadata,
    ))
    .await
    .expect("a runtime over a declared store");
    (runtime, machine)
}

/// The launch's mob set.
fn set_of(host: &UnifiedRuntime) -> Arc<meerkat_mob_mcp::MobMcpState> {
    host.mob_runtime()
        .agent_mob_mcp_state()
        .expect("the launch's mob set")
}

/// Shut down the mobs `others` through the set, then the runtime.
async fn shut_down(host: &UnifiedRuntime, others: &[&str]) {
    let set = set_of(host);
    for mob_id in others {
        if let Ok(handle) = set.handle_for(&MobId::from(*mob_id)).await {
            let _ = handle.shutdown().await;
        }
    }
    tokio::time::timeout(Duration::from_secs(30), host.shutdown())
        .await
        .expect("the runtime shuts down");
}

/// One request on the stdio dispatch: its whole answer.
async fn ask(host: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let request =
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    let answer = tokio::time::timeout(
        Duration::from_mins(1),
        crate::rpc::handle_unified_rpc_json(host, &request, Duration::from_secs(1), None, None),
    )
    .await
    .expect("the dispatch answers in time");
    serde_json::from_str(&answer).expect("a JSON answer")
}

/// The result of a request that must succeed.
pub(crate) async fn result(host: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let answer = ask(host, method, params).await;
    assert!(
        answer.get("error").is_none(),
        "{method} succeeds: {}",
        answer["error"]
    );
    answer["result"].clone()
}

/// The error of a request that must be refused.
pub(crate) async fn refusal(host: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let answer = ask(host, method, params).await;
    assert!(
        answer.get("result").is_none() && answer.get("error").is_some(),
        "{method} is refused: {answer}"
    );
    answer["error"].clone()
}

/// The entries of `meta/mobs/list`.
async fn listed(host: &UnifiedRuntime) -> Vec<Value> {
    result(host, "meta/mobs/list", json!({})).await["mobs"]
        .as_array()
        .expect("a list of mobs")
        .clone()
}

/// The entry of `meta/mobs/get` for `mob_id`.
async fn got(host: &UnifiedRuntime, mob_id: &str) -> Value {
    result(host, "meta/mobs/get", json!({"mob_id": mob_id})).await["mob"].clone()
}

/// Whether `error` is the stdio dispatch's refusal of an id the host does
/// not have, naming `requested` and the host's launch mob.
fn is_not_a_mob_of_the_host(error: &Value, requested: &str, default_mob: &str) -> bool {
    error["code"] == json!(-32602)
        && error["data"]["kind"] == json!("foreign_mob_target")
        && error["data"]["requested_mob_id"] == json!(requested)
        && error["data"]["gateway_mob_id"] == json!(default_mob)
}

/// The names of an entry's members, sorted.
fn members(entry: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = entry
        .as_object()
        .expect("an entry is an object")
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    names
}

/// A mob a member of the launch mob created: its id.
pub(crate) async fn member_created_mob(host: &UnifiedRuntime, mob_id: &str) -> MobId {
    let owner = meerkat_mob::AgentIdentity::from("owner");
    Box::pin(host.spawn(SpawnMemberSpec::new("worker", "owner")))
        .await
        .expect("the owner member");
    let owner_session = host
        .mob_handle()
        .resolve_bridge_session_id(&owner)
        .await
        .expect("the owner member's session");
    Box::pin(
        set_of(host).mob_create_definition_with_owner_bridge_session(
            definition(mob_id),
            owner_session,
            true,
            false,
        ),
    )
    .await
    .expect("a mob the member owns")
}

/// A mob a member of the mob `parent`, a mob the host created beside its
/// launch mob, created: its id.
pub(crate) async fn member_created_mob_in(
    host: &UnifiedRuntime,
    parent: &MobId,
    mob_id: &str,
) -> MobId {
    let owner = meerkat_mob::AgentIdentity::from("owner");
    let parent = set_of(host)
        .handle_for(parent)
        .await
        .expect("the mob set serves the parent mob");
    Box::pin(parent.spawn_spec(SpawnMemberSpec::new("worker", "owner")))
        .await
        .expect("the owner member of the parent mob");
    let owner_session = parent
        .resolve_bridge_session_id(&owner)
        .await
        .expect("the owner member's session");
    Box::pin(
        set_of(host).mob_create_definition_with_owner_bridge_session(
            definition(mob_id),
            owner_session,
            true,
            false,
        ),
    )
    .await
    .expect("a mob the parent mob's member owns")
}

/// The mobs of a host are listed with the launch mob first and the others
/// by id, each with its id, whether it is the launch mob, its phase and
/// who created it. A host of one mob lists that mob.
#[tokio::test]
async fn the_mobs_of_a_host_are_listed_the_launch_mob_first_then_by_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;

    let alone = listed(&host).await;
    assert_eq!(
        alone,
        vec![json!({
            "mob_id": default_mob,
            "default": true,
            "state": "running",
            "provenance": "host",
        })],
        "a host of one mob lists its launch mob"
    );

    let (late, early) = (id("z"), id("a"));
    for mob_id in [&late, &early] {
        Box::pin(set_of(&host).mob_create_definition(definition(mob_id)))
            .await
            .expect("the mob set creates a mob of the host");
    }
    let mobs = listed(&host).await;
    let ids: Vec<&str> = mobs
        .iter()
        .map(|mob| mob["mob_id"].as_str().expect("an id"))
        .collect();
    assert_eq!(
        ids,
        vec![default_mob.as_str(), early.as_str(), late.as_str()]
    );
    let defaults: Vec<bool> = mobs
        .iter()
        .map(|mob| mob["default"].as_bool().expect("a flag"))
        .collect();
    assert_eq!(defaults, vec![true, false, false]);
    for mob in &mobs {
        assert_eq!(mob["state"], json!("running"), "{mob}");
        assert_eq!(mob["provenance"], json!("host"), "{mob}");
        assert_eq!(
            members(mob),
            vec!["default", "mob_id", "provenance", "state"],
            "an entry of a list carries what the mob set's records keep and nothing else"
        );
    }
    shut_down(&host, &[&late, &early]).await;
}

/// A listed mob carries its own phase: a mob that was stopped reads
/// `stopped` on the list and on `get`, and the other mobs keep theirs.
#[tokio::test]
async fn a_mob_of_a_host_is_read_with_its_own_phase() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let second = id("s");
    Box::pin(set_of(&host).mob_create_definition(definition(&second)))
        .await
        .expect("a second mob of the host");
    set_of(&host)
        .mob_stop(&MobId::from(second.as_str()))
        .await
        .expect("the second mob stops");

    let states: Vec<(String, String)> = listed(&host)
        .await
        .iter()
        .map(|mob| {
            (
                mob["mob_id"].as_str().expect("an id").to_string(),
                mob["state"].as_str().expect("a state").to_string(),
            )
        })
        .collect();
    assert_eq!(
        states,
        vec![
            (default_mob.clone(), "running".to_string()),
            (second.clone(), "stopped".to_string()),
        ]
    );
    assert_eq!(
        got(&host, &second).await,
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 1,
        })
    );
    assert_eq!(
        got(&host, &default_mob).await,
        json!({
            "mob_id": default_mob,
            "default": true,
            "state": "running",
            "provenance": "host",
            "revision": 1,
        })
    );
    shut_down(&host, &[&second]).await;
}

/// The methods that act on one mob name it: without a `mob_id` each is
/// invalid params, never a request for the launch mob; an id that is no
/// string is refused as on every method; an id the host does not have is
/// the dispatch's refusal of such an id, before anything else of the
/// request is judged.
#[tokio::test]
async fn a_method_that_acts_on_one_mob_never_takes_the_launch_mob_for_want_of_an_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;

    for method in [
        "meta/mobs/get",
        "meta/mobs/standing",
        "meta/mobs/lifecycle",
        "meta/mobs/redefine",
        "meta/mobs/destroy",
    ] {
        for params in [json!({}), json!({"mob_id": null}), Value::Null] {
            let error = refusal(&host, method, params.clone()).await;
            assert_eq!(error["code"], json!(-32602), "{method} {params}: {error}");
            assert_eq!(
                error["message"],
                json!("Invalid params: mob_id is required"),
                "{method} {params}"
            );
        }
        let error = refusal(&host, method, json!({"mob_id": 7})).await;
        assert_eq!(
            error["message"],
            json!("Invalid params: mob_id must be a string"),
            "{method}"
        );
        // Nothing else of the request is right either: the id is judged
        // first.
        let error = refusal(&host, method, json!({"mob_id": "no-such-mob", "extra": 1})).await;
        assert!(
            is_not_a_mob_of_the_host(&error, "no-such-mob", &default_mob),
            "{method}: {error}"
        );
    }
    let state = got(&host, &default_mob).await["state"].clone();
    assert_eq!(state, json!("running"), "the launch mob was not stopped");

    let error = refusal(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": default_mob, "action": "pause"}),
    )
    .await;
    assert_eq!(
        error["code"],
        json!(-32602),
        "an action it does not know: {error}"
    );
    let error = refusal(
        &host,
        "meta/mobs/get",
        json!({"mob_id": default_mob, "extra": 1}),
    )
    .await;
    assert_eq!(
        error["code"],
        json!(-32602),
        "a member it does not know: {error}"
    );
    shut_down(&host, &[]).await;
}

/// `create` makes a mob of the host from a definition: the mob set creates
/// it under the definition's id with the host as its creator, it runs, and
/// the answer is its entry. It is listed from then on.
#[tokio::test]
async fn create_makes_a_mob_of_the_host_and_answers_its_entry() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let second = id("s");

    let created = result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(
        created,
        json!({"mob": {
            "mob_id": second,
            "default": false,
            "state": "running",
            "provenance": "host",
            "revision": 1,
        }})
    );
    let handle = set_of(&host)
        .handle_for(&MobId::from(second.as_str()))
        .await
        .expect("the mob set manages the created mob");
    assert_eq!(
        handle.provenance().await.ok(),
        Some(meerkat_mob::MobProvenance::Host),
        "the mob's creation record names the host"
    );
    let ids: Vec<String> = listed(&host)
        .await
        .iter()
        .map(|mob| mob["mob_id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(ids, vec![default_mob.clone(), second.clone()]);
    assert!(
        host.resolve_mob(Some(&MobId::from(second.as_str())))
            .await
            .is_ok(),
        "the created mob is one this host serves requests for"
    );
    shut_down(&host, &[&second]).await;
}

/// The refusals of `create`. An id a mob of the host has, the launch mob's
/// among them, is `mob_exists`; a definition without an id is
/// `invalid_mob_id`: both under the family's one code, with the mob id,
/// `retryable: false` and the sentence again as `detail`. A definition that
/// does not parse is invalid params with the launch's text, and so are
/// params that are not the method's.
#[tokio::test]
async fn create_refuses_a_taken_id_a_blank_id_and_a_definition_it_cannot_read() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    for taken in [&second, &default_mob] {
        let error = refusal(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(taken)}),
        )
        .await;
        assert_eq!(error["code"], json!(REFUSED), "{taken}: {error}");
        assert_eq!(error["data"]["kind"], json!("mob_exists"), "{error}");
        assert_eq!(error["data"]["mob_id"], json!(taken), "{error}");
        assert_eq!(error["data"]["retryable"], json!(false), "{error}");
        assert_eq!(error["data"]["detail"], error["message"], "{error}");
        assert_eq!(
            members(&error["data"]),
            vec!["detail", "kind", "mob_id", "retryable"]
        );
    }

    for blank in ["", "   "] {
        let error = refusal(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(blank)}),
        )
        .await;
        assert_eq!(error["code"], json!(REFUSED), "{blank:?}: {error}");
        assert_eq!(error["data"]["kind"], json!("invalid_mob_id"), "{error}");
        assert_eq!(error["data"]["mob_id"], json!(blank), "{error}");
        assert_eq!(error["data"]["retryable"], json!(false), "{error}");
    }

    let error = refusal(
        &host,
        "meta/mobs/create",
        json!({"mob_config": "[mob\nid ="}),
    )
    .await;
    assert_eq!(error["code"], json!(-32602), "{error}");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("Invalid mob_config TOML: ")),
        "a definition that does not parse answers as the launch does: {error}"
    );
    for params in [
        json!({}),
        json!({"mob_config": 7}),
        json!({"mob_config": config(&id("x")), "extra": 1}),
    ] {
        let error = refusal(&host, "meta/mobs/create", params.clone()).await;
        assert_eq!(error["code"], json!(-32602), "{params}: {error}");
    }
    assert_eq!(listed(&host).await.len(), 2, "no refused create made a mob");
    shut_down(&host, &[&second]).await;
}

/// A `create` the host's create admission refuses is answered as Meerkat
/// answers a refused create, unchanged: the code, the sentence and the data
/// (`kind` `mob_create_refused`, the `mob_id`, `retryable: false` and the
/// `reason`) are those the mob set's own create of that id answers on the
/// host, and not the family's own code. No mob is made. Shown on a host
/// whose metadata store has no release of a mob's records: what an earlier
/// mob of the id left there could not be released, so the admission
/// refuses every create.
#[tokio::test]
async fn a_create_the_hosts_admission_refuses_is_answered_as_a_refused_create_and_makes_no_mob() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = launched_keeping(
        &temp,
        &default_mob,
        false,
        Arc::new(crate::console_audit::test_support::ListingStore::default()),
    )
    .await;
    let second = id("s");

    let error = refusal(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    assert_eq!(
        error["data"]["kind"],
        json!("mob_create_refused"),
        "{error}"
    );
    assert_eq!(error["data"]["mob_id"], json!(second), "{error}");
    assert_eq!(error["data"]["retryable"], json!(false), "{error}");
    assert_eq!(
        error["data"]["reason"],
        json!(crate::private_owners::CREATE_RELEASE_FAILED),
        "{error}"
    );
    assert_eq!(
        members(&error["data"]),
        vec!["kind", "mob_id", "reason", "retryable"]
    );
    assert_ne!(
        error["code"],
        json!(REFUSED),
        "not one of the family's own refusals: {error}"
    );
    let of_the_set = Box::pin(set_of(&host).mob_create_definition(definition(&second)))
        .await
        .expect_err("the mob set's own create of the id is refused on this host");
    assert!(
        meerkat_mob_mcp::MobMcpState::is_create_refusal(&of_the_set),
        "the mob set answers a refused create: {of_the_set}"
    );
    let (code, data) = crate::identity_first::runtime::mob_error_wire(&of_the_set)
        .expect("the refusal's wire form");
    assert_eq!(error["code"], json!(code), "{error}");
    assert_eq!(error["message"], json!(of_the_set.to_string()), "{error}");
    assert_eq!(Some(error["data"].clone()), data, "{error}");

    let ids: Vec<String> = listed(&host)
        .await
        .iter()
        .map(|mob| mob["mob_id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(
        ids,
        vec![default_mob.clone()],
        "the refused create made no mob"
    );
    let error = refusal(&host, "meta/mobs/get", json!({"mob_id": second})).await;
    assert!(
        is_not_a_mob_of_the_host(&error, &second, &default_mob),
        "the id is one the host does not have: {error}"
    );
    shut_down(&host, &[]).await;
}

/// `lifecycle` stops and resumes the mob it names and no other: the answer
/// carries the mob's entry after the action and, for a stop, the mob's own
/// stop report. The launch mob is not stopped or resumed through the
/// family: both are refused with the kind `default_mob`, and the launch
/// mob runs on. The host's own way to stop its mob is unchanged.
#[tokio::test]
async fn lifecycle_stops_and_resumes_the_named_mob_alone() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    let stopped = result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    assert_eq!(stopped["mob"]["mob_id"], json!(second));
    assert_eq!(stopped["mob"]["state"], json!("stopped"));
    assert!(
        stopped["stop_report"].is_object(),
        "a stop answers the mob's stop report: {stopped}"
    );
    assert_eq!(got(&host, &default_mob).await["state"], json!("running"));

    let resumed = result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "resume"}),
    )
    .await;
    assert_eq!(resumed["mob"]["state"], json!("running"));
    assert!(
        resumed.get("stop_report").is_none(),
        "a resume answers no stop report: {resumed}"
    );

    for action in ["stop", "resume"] {
        let error = refusal(
            &host,
            "meta/mobs/lifecycle",
            json!({"mob_id": default_mob, "action": action}),
        )
        .await;
        assert_eq!(error["code"], json!(REFUSED), "{action}: {error}");
        assert_eq!(
            error["data"]["kind"],
            json!("default_mob"),
            "{action}: {error}"
        );
        assert_eq!(
            error["data"]["mob_id"],
            json!(default_mob),
            "{action}: {error}"
        );
        assert_eq!(
            got(&host, &default_mob).await["state"],
            json!("running"),
            "{action}: the launch mob runs on"
        );
    }
    assert_eq!(got(&host, &second).await["state"], json!("running"));
    shut_down(&host, &[&second]).await;
}

/// `destroy` removes a mob the host created: the answer names the mob and
/// carries the mob set's destroy report, the mob is listed no more and
/// read as an id the host does not have, the runtime keeps no entry for it,
/// and its id is free for a new mob.
#[tokio::test]
async fn destroy_removes_a_mob_of_the_host_and_frees_its_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert!(
        host.resolve_mob(Some(&MobId::from(second.as_str())))
            .await
            .is_ok()
    );

    let destroyed = result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(destroyed["mob_id"], json!(second));
    assert!(
        destroyed["destroy_report"].is_object(),
        "a destroy answers the mob set's report: {destroyed}"
    );
    assert_eq!(members(&destroyed), vec!["destroy_report", "mob_id"]);

    let ids: Vec<String> = listed(&host)
        .await
        .iter()
        .map(|mob| mob["mob_id"].as_str().expect("an id").to_string())
        .collect();
    assert_eq!(ids, vec![default_mob.clone()]);
    for method in ["meta/mobs/get", "meta/mobs/destroy"] {
        let error = refusal(&host, method, json!({"mob_id": second})).await;
        assert!(
            is_not_a_mob_of_the_host(&error, &second, &default_mob),
            "{method} of a destroyed mob: {error}"
        );
    }
    assert!(
        host.resolve_mob(Some(&MobId::from(second.as_str())))
            .await
            .is_err(),
        "a destroyed mob resolves on no request"
    );
    assert_eq!(
        host.mob_entries_in_tests(),
        Vec::<MobId>::new(),
        "the runtime keeps no entry of a destroyed mob"
    );

    let again = result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(again["mob"]["state"], json!("running"));
    shut_down(&host, &[&second]).await;
}

/// The launch mob stays its launch's: a destroy of it is refused
/// `default_mob` under the family's code, and the mob runs on.
#[tokio::test]
async fn destroy_of_the_launch_mob_is_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;

    let error = refusal(&host, "meta/mobs/destroy", json!({"mob_id": default_mob})).await;
    assert_eq!(error["code"], json!(REFUSED), "{error}");
    assert_eq!(
        error["data"],
        json!({
            "kind": "default_mob",
            "mob_id": default_mob,
            "retryable": false,
            "detail": error["message"],
        })
    );
    assert_eq!(got(&host, &default_mob).await["state"], json!("running"));
    shut_down(&host, &[]).await;
}

/// A mob a member created is a mob of the host's mob set: it is listed, and
/// `get` reads it with who created it. It is its owner's to stop, resume
/// and destroy: `lifecycle` and `destroy` answer for it as for an id the
/// host does not have, and it runs on.
#[tokio::test]
async fn a_mob_a_member_created_is_read_and_never_changed_by_the_hosts_methods() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let child = member_created_mob(&host, &id("c")).await;

    let mobs = listed(&host).await;
    let entry = mobs
        .iter()
        .find(|mob| mob["mob_id"] == json!(child.as_str()))
        .expect("a mob a member created is listed");
    assert_eq!(entry["default"], json!(false));
    assert_eq!(entry["state"], json!("running"));
    assert_eq!(
        entry["provenance"],
        json!("member"),
        "the mob set's records name who created the mob, without a read: {entry}"
    );
    assert!(
        entry.get("revision").is_none(),
        "a list reads no mob's event log: {entry}"
    );
    let read = got(&host, child.as_str()).await;
    assert_eq!(read["provenance"], json!("member"), "{read}");

    for (method, params) in [
        (
            "meta/mobs/lifecycle",
            json!({"mob_id": child.as_str(), "action": "stop"}),
        ),
        (
            "meta/mobs/redefine",
            redefines(child.as_str(), config(child.as_str()), 1),
        ),
        ("meta/mobs/destroy", json!({"mob_id": child.as_str()})),
    ] {
        let error = refusal(&host, method, params).await;
        assert!(
            is_not_a_mob_of_the_host(&error, child.as_str(), &default_mob),
            "{method} of a mob a member created: {error}"
        );
    }
    assert_eq!(got(&host, child.as_str()).await["state"], json!("running"));
    shut_down(&host, &[child.as_str()]).await;
}

/// The host's records judge a mob before a request's own parameters are
/// read. A mob one of the host's agents created is answered as an id the
/// host does not have by `lifecycle`, `redefine` and `destroy` also when
/// the request for it is malformed. The same malformed requests for a mob
/// the host created are refused for their parameters. Neither mob is
/// changed.
#[tokio::test]
async fn a_mob_a_member_created_is_refused_before_a_requests_parameters_are_read() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;
    let child = member_created_mob(&host, &id("c")).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let malformed = |mob_id: &str| {
        [
            (
                "meta/mobs/lifecycle",
                json!({"mob_id": mob_id, "action": "sideways"}),
            ),
            ("meta/mobs/redefine", json!({"mob_id": mob_id})),
            (
                "meta/mobs/destroy",
                json!({"mob_id": mob_id, "and": "more"}),
            ),
        ]
    };

    for (method, params) in malformed(child.as_str()) {
        let error = refusal(&host, method, params).await;
        assert!(
            is_not_a_mob_of_the_host(&error, child.as_str(), &default_mob),
            "{method} of a mob a member created, malformed: {error}"
        );
    }
    for (method, params) in malformed(second.as_str()) {
        let error = refusal(&host, method, params).await;
        assert!(
            error["code"] == json!(-32602) && error["data"]["kind"] != json!("foreign_mob_target"),
            "{method} of a mob the host created, malformed, is refused for its parameters: \
             {error}"
        );
    }
    assert_eq!(got(&host, child.as_str()).await["state"], json!("running"));
    assert_eq!(got(&host, &second).await["state"], json!("running"));
    shut_down(&host, &[child.as_str(), second.as_str()]).await;
}

/// The family's methods are the host's: a request that names a mob the host
/// does not have with the addressing id is refused on `list` and `create`
/// as on every method, and the launch mob's id there changes nothing.
#[tokio::test]
async fn list_and_create_take_the_addressing_id_like_a_method_of_the_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let default_mob = id("m");
    let host = host(&temp, &default_mob).await;

    let error = refusal(&host, "meta/mobs/list", json!({"mob_id": "no-such-mob"})).await;
    assert!(
        is_not_a_mob_of_the_host(&error, "no-such-mob", &default_mob),
        "{error}"
    );
    let named = result(&host, "meta/mobs/list", json!({"mob_id": default_mob})).await;
    assert_eq!(named["mobs"].as_array().map(Vec::len), Some(1));
    let second = id("s");
    let created = result(
        &host,
        "meta/mobs/create",
        json!({"mob_id": default_mob, "mob_config": config(&second)}),
    )
    .await;
    assert_eq!(created["mob"]["mob_id"], json!(second));
    shut_down(&host, &[&second]).await;
}

/// A launch that must act nowhere refuses the methods that change the mobs
/// of the host, and answers the reads.
#[test]
fn a_candidate_launch_refuses_the_changes_and_answers_the_reads() {
    for (method, refused) in [
        ("meta/mobs/create", true),
        ("meta/mobs/lifecycle", true),
        ("meta/mobs/redefine", true),
        ("meta/mobs/destroy", true),
        ("meta/mobs/list", false),
        ("meta/mobs/get", false),
        ("meta/mobs/standing", false),
    ] {
        assert_eq!(
            crate::rpc::candidate_launch_refuses(method, &json!({}), None),
            refused,
            "{method}"
        );
    }
}

/// A host whose launch declared its mob to no mob set serves none of the
/// family and announces nothing of it, on the stdio dispatch and on the
/// console, though its requests resolve the mobs of its mob set. That a
/// request resolves a second mob is one of the two things a host needs;
/// the other is its own: its launch declared its mob to its mob set. The
/// set of this host exists and holds no launch mob, so its mobs are not
/// this host's to list, create or destroy. Each of the seven is answered
/// as a method the gateway does not know, on both doors, and nothing is
/// stopped or destroyed.
#[tokio::test]
async fn a_host_whose_launch_declared_its_mob_to_no_mob_set_serves_nothing_though_its_requests_resolve_a_second_mob()
 {
    let runtime = UnifiedRuntime::builder()
        .definition(definition(&id("m")))
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
        .build()
        .await
        .expect("runtime builds");
    assert!(
        runtime.mob_resolver().resolves_host_mobs(),
        "the fixture of this row is a host whose requests resolve the mobs of its mob set"
    );
    assert!(
        runtime
            .mob_runtime()
            .agent_mob_mcp_state()
            .is_some_and(|set| set.default_mob_id().is_none()),
        "the fixture of this row is a launch whose mob set holds no launch mob"
    );
    let default_mob = runtime.mob_handle().mob_id().to_string();
    let requests = || {
        [
            ("meta/mobs/list", json!({})),
            ("meta/mobs/create", json!({"mob_config": config(&id("s"))})),
            ("meta/mobs/get", json!({"mob_id": default_mob})),
            ("meta/mobs/standing", json!({"mob_id": default_mob})),
            (
                "meta/mobs/lifecycle",
                json!({"mob_id": default_mob, "action": "stop"}),
            ),
            (
                "meta/mobs/redefine",
                json!({"mob_id": default_mob, "mob_config": config(&default_mob), "expected_revision": 1}),
            ),
            ("meta/mobs/destroy", json!({"mob_id": default_mob})),
        ]
    };

    let (features, methods) = announced(&result(&runtime, "meta/capabilities", json!({})).await);
    assert!(
        !features.iter().any(|name| name == "hosted_mobs"),
        "the host names no feature: {features:?}"
    );
    assert!(
        !methods
            .iter()
            .any(|method| method.starts_with("meta/mobs/")),
        "and lists none of the methods: {methods:?}"
    );
    for (method, params) in requests() {
        let error = refusal(&runtime, method, params).await;
        assert_eq!(error["code"], json!(-32601), "{method}: {error}");
        assert_eq!(error["message"], json!("Method not found"), "{method}");
    }

    // The console of that host: the same answers, and the same silence.
    let app = console_of(&runtime, false);
    let (features, methods) =
        announced(&console_result(&app, "meta/capabilities", json!({})).await);
    assert!(
        !features.iter().any(|name| name == "hosted_mobs"),
        "the console names no feature: {features:?}"
    );
    assert!(
        !methods
            .iter()
            .any(|method| method.starts_with("meta/mobs/")),
        "and lists none of the methods: {methods:?}"
    );
    for (method, params) in requests() {
        let error = console_refusal(&app, method, params).await;
        assert_eq!(
            error["code"],
            json!(-32601),
            "{method} on the console: {error}"
        );
        assert_eq!(
            error["message"],
            json!("Method not found"),
            "{method} on the console"
        );
    }
    drop(app);

    assert_eq!(
        runtime.mob_handle().lifecycle_observation().phase,
        meerkat_mob::MobState::Running,
        "nothing was stopped or destroyed"
    );
    let _ = tokio::time::timeout(Duration::from_secs(30), runtime.shutdown()).await;
}
/// The reference application of `host`, as an open console: every caller
/// may call every method. A read-only console refuses changes.
fn console_of(host: &UnifiedRuntime, read_only: bool) -> axum::Router {
    host.build_reference_app_router(crate::runtime::RuntimeDecisionState::local_console(
        crate::ConsolePolicy {
            require_app_auth: false,
            read_only,
            ..Default::default()
        },
        None,
    ))
}

/// One request on the console RPC: its whole answer.
async fn ask_console(app: &axum::Router, method: &str, params: Value) -> Value {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": "row", "method": method, "params": params}).to_string(),
        ))
        .expect("console request");
    let response = tokio::time::timeout(Duration::from_mins(1), app.clone().oneshot(request))
        .await
        .expect("the console answers in time")
        .expect("the console answers");
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("the answer's body");
    serde_json::from_slice(&body).expect("a JSON answer")
}

/// The result of a console request that must succeed.
async fn console_result(app: &axum::Router, method: &str, params: Value) -> Value {
    let answer = ask_console(app, method, params).await;
    assert!(
        answer.get("error").is_none(),
        "{method} succeeds on the console: {}",
        answer["error"]
    );
    answer["result"].clone()
}

/// The error of a console request that must be refused.
async fn console_refusal(app: &axum::Router, method: &str, params: Value) -> Value {
    let answer = ask_console(app, method, params).await;
    assert!(
        answer.get("result").is_none() && answer.get("error").is_some(),
        "{method} is refused on the console: {answer}"
    );
    answer["error"].clone()
}

/// The console serves the methods as the stdio dispatch does: it lists the
/// mobs of the host, creates one, reads it, stops it and destroys it, and
/// each answer is the one the host itself gets. An id the host does not
/// have is refused as a door that has callers refuses it: by the id the
/// request named and no other mob.
#[tokio::test]
async fn the_console_serves_the_methods_over_the_mobs_of_the_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let app = console_of(&host, false);

    assert_eq!(
        console_result(&app, "meta/mobs/list", json!({})).await["mobs"],
        json!(listed(&host).await)
    );
    let second = id("s");
    let created = console_result(
        &app,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(
        created,
        json!({"mob": {
            "mob_id": second,
            "default": false,
            "state": "running",
            "provenance": "host",
            "revision": 1,
        }})
    );
    assert_eq!(
        console_result(&app, "meta/mobs/get", json!({"mob_id": second})).await["mob"],
        got(&host, &second).await
    );
    assert_eq!(
        console_result(&app, "meta/mobs/list", json!({})).await["mobs"],
        json!(listed(&host).await),
        "the console and the host list the same mobs"
    );
    let stood = stood(&host, &second, "idle").await;
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
        stood,
        "the console and the host are told the same standing"
    );
    let stopped = console_result(
        &app,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    assert_eq!(stopped["mob"]["state"], json!("stopped"));
    assert!(stopped["stop_report"].is_object(), "{stopped}");
    assert_eq!(got(&host, &launch_mob).await["state"], json!("running"));

    let own = console_refusal(&app, "meta/mobs/destroy", json!({"mob_id": launch_mob})).await;
    assert_eq!(own["code"], json!(REFUSED), "{own}");
    assert_eq!(own["data"]["kind"], json!("default_mob"), "{own}");

    let destroyed = console_result(&app, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(destroyed["mob_id"], json!(second));
    assert_eq!(listed(&host).await.len(), 1, "the host has one mob again");

    for method in ["meta/mobs/get", "meta/mobs/standing", "meta/mobs/destroy"] {
        let error = console_refusal(&app, method, json!({"mob_id": second})).await;
        assert_eq!(error["code"], json!(-32602), "{method}: {error}");
        assert_eq!(
            error["data"],
            json!({"kind": "foreign_mob_target", "requested_mob_id": second}),
            "{method}: a door that has callers names the requested id and no other mob"
        );
    }
    drop(app);
    shut_down(&host, &[]).await;
}

/// The handle of the mob `mob_id` of `host`, from the launch's mob set.
async fn handle_of(host: &UnifiedRuntime, mob_id: &MobId) -> meerkat_mob::MobHandle {
    set_of(host)
        .handle_for(mob_id)
        .await
        .expect("the set serves the mob")
}

/// Seat the agent `name` in `mob` through the mob's own handle, private to
/// the person `private_to` or to no one. The handle is let go before this
/// returns: a mob whose handle is held is not destroyed to its end.
async fn seat(mob: meerkat_mob::MobHandle, name: &str, private_to: Option<&str>) {
    let spec = SpawnMemberSpec::new("worker", name);
    let spec = match private_to {
        Some(person) => spec.with_labels(std::collections::BTreeMap::from([(
            crate::access::PRIVATE_TO_LABEL.to_string(),
            person.to_string(),
        )])),
        None => spec,
    };
    Box::pin(mob.spawn_spec(spec))
        .await
        .expect("the agent is seated");
}

/// A mob the Console creates under the id of a mob it destroyed is judged
/// by none of the attributes the Console read of the earlier mob's agents.
///
/// A host that keeps its mobs in stores, with the access controller its
/// Console judges with (the runtime's own, given before the Console is
/// built), a second and a third mob created on the Console, and agents
/// seated in each. A Console request served for a mob reads that mob's
/// roster into the controller. The row reads the controller as the
/// announcements' audience reads it for a member of another mob, for a
/// person on a console that identifies its people: whether the name is
/// known, and whether the member is hidden (it is private to someone
/// else, or the name is not known). It also reads whether an alias
/// recorded for an agent of the earlier mob still counts as that name's
/// current one.
///
/// The second mob's `desk` is private to no one, and so is its `courier`.
/// After the destroy on the Console the entries are kept. After the create
/// on the Console under the id, where `desk` is private to a person and no
/// `courier` exists, and before any request is served for the new mob:
/// neither name is known, and both are hidden. After a request served for
/// the new mob: `desk` is known and hidden as the new agent is private,
/// `courier` is not known, and the earlier alias is no current one. The
/// third mob's agent and the launch mob's are read as before throughout.
#[tokio::test]
async fn a_mob_the_console_creates_under_a_destroyed_mobs_id_is_judged_by_none_of_the_earlier_mobs_agents()
 {
    const OWNER: &str = "person:owner@example.test";
    const OTHER: &str = "other@example.test";
    /// What a view answers for a name: (known, hidden).
    type Answers = (bool, bool);
    /// One reading of the row.
    type Reading = (String, Answers, Answers);
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let mut host = stored_host(&temp, &launch_mob).await;
    let access = crate::AccessController::new(crate::access::AccessControlConfig::default())
        .expect("an access controller with no rules");
    host.set_access_controller(access.clone());
    let app = console_of(&host, false);
    let (second, third) = (id("s"), id("t"));
    let (second_id, third_id) = (MobId::from(second.as_str()), MobId::from(third.as_str()));
    for mob in [&second, &third] {
        console_result(&app, "meta/mobs/create", json!({"mob_config": config(mob)})).await;
    }
    seat(host.mob_handle(), "desk", None).await;
    seat(handle_of(&host, &second_id).await, "desk", None).await;
    seat(handle_of(&host, &second_id).await, "courier", None).await;
    seat(handle_of(&host, &third_id).await, "scout", Some(OWNER)).await;
    // A request served for each mob: the Console reads that mob's roster.
    for served in [
        json!({}),
        json!({"mob_id": second}),
        json!({"mob_id": third}),
    ] {
        console_result(&app, "meta/list_members", served).await;
    }
    // What a read of an identity plane records beside an agent: its
    // current runtime alias.
    access.record_current_runtime_aliases_in(
        &second_id,
        [("desk".to_string(), Some("rt:desk:1".to_string()))],
    );

    // (known, hidden) of `name` in `mob` (none: the launch mob) for the
    // other person, and whether the earlier alias of the second mob's
    // `desk` names a current agent.
    let view_of = |mob: Option<&MobId>| {
        access
            .view_for_caller(Some(OTHER), Some("person:other@example.test"))
            .on_console(true)
            .in_stored_mob(mob)
    };
    let answers = |mob: Option<&MobId>, name: &str| {
        let view = view_of(mob);
        (
            view.knows_agent(name),
            view.hides_agent(name) || view.withholds_unknown_member(name),
        )
    };
    let alias_is_current = || view_of(Some(&second_id)).lineage_links("rt:desk:1") > 0;
    let shown = (true, false);
    let private = (true, true);
    let not_known = (false, true);
    // Each reading: what was read, what was found, what is wanted.
    let mut readings: Vec<Reading> = Vec::new();
    let others = |when: &str| {
        [
            (
                format!("{when}: the third mob's `scout`"),
                answers(Some(&third_id), "scout"),
                private,
            ),
            (
                format!("{when}: the launch mob's `desk`"),
                answers(None, "desk"),
                shown,
            ),
        ]
    };

    // The scene: without these entries the row shows nothing of a create.
    for name in ["desk", "courier"] {
        readings.push((
            format!("before the destroy: the second mob's `{name}`"),
            answers(Some(&second_id), name),
            shown,
        ));
    }
    readings.extend(others("before the destroy"));
    let alias_before = alias_is_current();

    console_result(&app, "meta/mobs/destroy", json!({"mob_id": second})).await;
    for _ in 0..200 {
        if !host.mob_entries_in_tests().contains(&second_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The readings after the destroy.
    for name in ["desk", "courier"] {
        readings.push((
            format!("after the destroy: the destroyed mob's `{name}`"),
            answers(Some(&second_id), name),
            shown,
        ));
    }

    console_result(
        &app,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    seat(handle_of(&host, &second_id).await, "desk", Some(OWNER)).await;
    for name in ["desk", "courier"] {
        readings.push((
            format!("after the create, before a request is served for the new mob: `{name}`"),
            answers(Some(&second_id), name),
            not_known,
        ));
    }
    readings.extend(others("after the create"));

    console_result(&app, "meta/list_members", json!({"mob_id": second})).await;
    readings.push((
        "after a request served for the new mob: the new mob's `desk`, private to a person"
            .to_string(),
        answers(Some(&second_id), "desk"),
        private,
    ));
    readings.push((
        "after a request served for the new mob: `courier`, a name only the earlier mob held"
            .to_string(),
        answers(Some(&second_id), "courier"),
        not_known,
    ));
    readings.extend(others("after a request served for the new mob"));
    let alias_after = alias_is_current();

    let mut wrong: Vec<String> = readings
        .into_iter()
        .filter(|(_, found, wanted)| found != wanted)
        .map(|(what, found, wanted)| {
            format!("{what}: (known, hidden) is {found:?}, not {wanted:?}")
        })
        .collect();
    if (alias_before, alias_after) != (true, false) {
        wrong.push(format!(
            "the earlier `desk`'s alias: current (before the destroy, after the new mob was \
             read) is ({alias_before}, {alias_after}), not (true, false)"
        ));
    }

    drop(app);
    shut_down(&host, &[&second, &third]).await;
    assert!(
        wrong.is_empty(),
        "a mob the Console created under a destroyed mob's id met the earlier mob's \
         attributes:\n{}",
        wrong.join("\n")
    );
}

/// A member build's request, as the pre-build hook of the base session
/// layer is handed it: for the member `member` of the mob `mob_id`, private
/// to the person `private_to` or to no one, built in the mob at
/// `incarnation` (none: a build that names no incarnation).
fn member_build(
    mob_id: &MobId,
    member: &str,
    private_to: Option<&str>,
    incarnation: Option<meerkat_core::service::LiveMobIncarnation>,
) -> meerkat_core::service::CreateSessionRequest {
    let labels = private_to
        .map(|person| {
            std::collections::BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                person.to_string(),
            )])
        })
        .unwrap_or_default();
    meerkat_core::service::CreateSessionRequest {
        model: "gpt-5.5".to_string(),
        prompt: meerkat_core::types::ContentInput::Text("hello".to_string()),
        system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
        max_tokens: None,
        event_tx: None,
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        build: Some(meerkat_core::service::SessionBuildOptions {
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: "worker".to_string(),
                member: member.to_string(),
            }),
            mob_incarnation: incarnation,
            ..Default::default()
        }),
        labels: Some(labels),
        deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::default(),
        injected_context: Vec::new(),
    }
}

/// Hand `request` to the launch's record of whom each member is private
/// to, as the pre-build hook of a member build does.
async fn built(host: &UnifiedRuntime, mut request: meerkat_core::service::CreateSessionRequest) {
    let nothing_before: crate::mob_handle_runtime::PreBuildHook = Arc::new(
        |_request: &mut meerkat_core::service::CreateSessionRequest| Box::pin(async { Ok(()) }),
    );
    let hook = host
        .mob_runtime()
        .private_owners()
        .after_hook(nothing_before);
    hook(&mut request).await.expect("the hook runs");
}

/// What the launch's record holds of the member `member` of the mob
/// `mob_id`: whom it is private to, that it is private to no one, or that
/// the record does not hold it.
fn held(
    host: &UnifiedRuntime,
    mob_id: &MobId,
    member: &str,
) -> crate::mob_announcements::MemberPerson {
    host.mob_runtime()
        .private_owners()
        .person_of(mob_id.as_str(), member)
}

/// The record of whom each member is private to takes no write from a
/// member build of a mob that has ended. A mob of the host with a private
/// member is destroyed by the mob set and a mob is created under its id,
/// with a member of the same name that is private to no one. A build of
/// the earlier mob that reaches the record after the create writes
/// nothing: the standing member of that name is still private to no one,
/// and a name only the earlier mob held is not held. A build that names no
/// incarnation is recorded, and so is a build of the standing mob. The
/// members of another mob and of the launch mob are held as before.
#[tokio::test]
async fn a_member_build_of_an_ended_mob_writes_nothing_in_the_owner_record() {
    use crate::mob_announcements::MemberPerson;
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let (second, third) = (id("s"), id("t"));
    let (launch_id, second_id, third_id) = (
        MobId::from(launch_mob.as_str()),
        MobId::from(second.as_str()),
        MobId::from(third.as_str()),
    );
    for mob in [&second, &third] {
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(mob)}),
        )
        .await;
    }
    seat(host.mob_handle(), "ledger", Some(OWNER)).await;
    seat(handle_of(&host, &second_id).await, "desk", Some(OWNER)).await;
    seat(handle_of(&host, &third_id).await, "scout", Some(OWNER)).await;
    let earlier = handle_of(&host, &second_id).await.live_incarnation();
    let private = MemberPerson::Private(OWNER.to_string());
    assert_eq!(
        [
            held(&host, &second_id, "desk"),
            held(&host, &third_id, "scout"),
            held(&host, &launch_id, "ledger"),
        ],
        [private.clone(), private.clone(), private.clone()],
        "the scene: each member's own build recorded whom it is private to"
    );

    // The mob set destroys the second mob, and a mob is created under its
    // id with a `desk` that is private to no one.
    let destroyed = Box::pin(set_of(&host).mob_destroy(&second_id)).await;
    assert!(
        destroyed.is_ok(),
        "the set destroys the second mob: {:?}",
        destroyed.as_ref().err()
    );
    for _ in 0..200 {
        if !host.mob_entries_in_tests().contains(&second_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    seat(handle_of(&host, &second_id).await, "desk", None).await;
    let standing = handle_of(&host, &second_id).await.live_incarnation();
    assert_ne!(
        earlier.incarnation(),
        standing.incarnation(),
        "the scene: the mob created under the id is another incarnation"
    );
    assert_eq!(
        held(&host, &second_id, "desk"),
        MemberPerson::Shared,
        "the scene: the standing mob's `desk` is private to no one"
    );

    // Builds of the earlier mob reach the record now.
    built(
        &host,
        member_build(&second_id, "desk", Some(OWNER), Some(earlier)),
    )
    .await;
    built(
        &host,
        member_build(&second_id, "courier", Some(OWNER), Some(earlier)),
    )
    .await;
    // A build that names no incarnation, and a build of the standing mob.
    built(&host, member_build(&second_id, "porter", Some(OWNER), None)).await;
    built(
        &host,
        member_build(&second_id, "clerk", Some(OWNER), Some(standing)),
    )
    .await;

    assert_eq!(
        [
            held(&host, &second_id, "desk"),
            held(&host, &second_id, "courier"),
        ],
        [MemberPerson::Shared, MemberPerson::NotKnown],
        "a build of the ended mob writes nothing: (the standing member of the name, a name \
         only the ended mob held)"
    );
    assert_eq!(
        [
            held(&host, &second_id, "porter"),
            held(&host, &second_id, "clerk"),
            held(&host, &third_id, "scout"),
            held(&host, &launch_id, "ledger"),
        ],
        [private.clone(), private.clone(), private.clone(), private,],
        "(a build that names no incarnation, a build of the standing mob, another mob's \
         member, the launch mob's member)"
    );
    shut_down(&host, &[&second, &third]).await;
}

/// A mob the host's own destroy ended: a build of it that reaches the
/// record of whom each member is private to afterwards writes nothing,
/// with no mob created under the id since. A build under the id that names
/// no incarnation is recorded.
#[tokio::test]
async fn a_member_build_of_a_mob_the_host_destroyed_writes_nothing_in_the_owner_record() {
    use crate::mob_announcements::MemberPerson;
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let second = id("s");
    let second_id = MobId::from(second.as_str());
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let earlier = handle_of(&host, &second_id).await.live_incarnation();
    let destroyed = result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(destroyed["mob_id"], json!(second), "{destroyed}");

    built(
        &host,
        member_build(&second_id, "desk", Some(OWNER), Some(earlier)),
    )
    .await;
    built(&host, member_build(&second_id, "porter", Some(OWNER), None)).await;
    assert_eq!(
        [
            held(&host, &second_id, "desk"),
            held(&host, &second_id, "porter"),
        ],
        [
            MemberPerson::NotKnown,
            MemberPerson::Private(OWNER.to_string()),
        ],
        "(a build of the mob the host destroyed, a build that names no incarnation)"
    );
    shut_down(&host, &[]).await;
}

/// A destroy by the host that could not finish and that its repeat
/// continued has ended its mob as well: a build of that mob that reaches
/// the record of whom each member is private to after the repeat writes
/// nothing, with no mob created under the id since. A build under the id
/// that names no incarnation is recorded.
#[tokio::test]
async fn a_member_build_of_a_mob_whose_destroy_its_repeat_continued_writes_nothing_in_the_owner_record()
 {
    use crate::mob_announcements::MemberPerson;
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    let second_id = MobId::from(second.as_str());
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let earlier = handle_of(&host, &second_id).await.live_incarnation();
    // The mob is destroyed while a reader holds its store open: the
    // destroy's storage cleanup stays owed, and its repeat continues it
    // once the reader has gone.
    let reader = meerkat_mob::MobStorage::persistent(store_file_of(&temp, &second))
        .expect("a reader of the mob's store");
    let incomplete = refusal(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert!(
        incomplete["message"]
            .as_str()
            .is_some_and(|message| message.contains("storage cleanup outstanding")),
        "the scene: the destroy answers what it still owes: {incomplete}"
    );
    drop(reader);
    let repeated = result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(
        repeated["mob_id"],
        json!(second),
        "the scene: the repeat answers the destroy: {repeated}"
    );

    built(
        &host,
        member_build(&second_id, "desk", Some(OWNER), Some(earlier)),
    )
    .await;
    built(&host, member_build(&second_id, "porter", Some(OWNER), None)).await;
    assert_eq!(
        [
            held(&host, &second_id, "desk"),
            held(&host, &second_id, "porter"),
        ],
        [
            MemberPerson::NotKnown,
            MemberPerson::Private(OWNER.to_string()),
        ],
        "(a build of the mob whose destroy the repeat continued, a build that names no \
         incarnation)"
    );
    shut_down(&host, &[]).await;
}

/// A member build of a mob that stands is recorded, also after a destroy
/// of that mob was asked and answered. A mob of the host is destroyed and
/// a mob is created under its id. The destroy of the later mob judges it
/// and is held before the mob set is asked; the mob is unloaded meanwhile,
/// and the request is then answered while the later mob stands, not
/// loaded, at its incarnation. A build of the later mob that reaches the
/// record of whom each member is private to afterwards is recorded.
#[tokio::test]
async fn a_member_build_of_a_mob_that_stands_after_a_destroy_of_it_was_answered_is_recorded() {
    use crate::mob_announcements::MemberPerson;
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    let second_id = MobId::from(second.as_str());
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let destroyed = result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(
        destroyed["mob_id"],
        json!(second),
        "the scene: a destroy under the id that is done: {destroyed}"
    );
    for _ in 0..200 {
        if !host.mob_entries_in_tests().contains(&second_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The later mob, stopped: a stopped mob is unloaded when it is idle.
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let standing = handle_of(&host, &second_id).await.live_incarnation();

    let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next_destroy_of(&second);
    let late = ask(&host, "meta/mobs/destroy", json!({"mob_id": second}));
    tokio::pin!(late);
    until_held(late.as_mut(), &hold).await;
    let set = set_of(&host);
    set.unload_idle_mobs_for_tests().await;
    let not_loaded_when_asked = set
        .mob_inventory()
        .await
        .expect("the inventory reads")
        .dormant
        .contains(&second_id);
    hold.release.notify_one();
    let answer = late.await;
    let stands_at_its_incarnation = handle_of(&host, &second_id)
        .await
        .live_incarnation()
        .incarnation()
        == standing.incarnation();

    built(
        &host,
        member_build(&second_id, "desk", Some(OWNER), Some(standing)),
    )
    .await;
    let recorded = held(&host, &second_id, "desk");
    shut_down(&host, &[&second]).await;
    assert!(
        not_loaded_when_asked,
        "the scene: the later mob is not loaded when the mob set is asked"
    );
    assert!(
        stands_at_its_incarnation,
        "the scene: the later mob stands at its incarnation after the request was answered: \
         {answer}"
    );
    assert_eq!(
        recorded,
        MemberPerson::Private(OWNER.to_string()),
        "a build of the mob that stands is recorded"
    );
}

/// A read-only console answers the reads and refuses the three changes
/// with its own refusal, and nothing is created, stopped or destroyed.
#[tokio::test]
async fn a_read_only_console_refuses_the_changes_and_answers_the_reads() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let app = console_of(&host, true);

    assert_eq!(
        console_result(&app, "meta/mobs/list", json!({})).await["mobs"],
        json!(listed(&host).await)
    );
    assert_eq!(
        console_result(&app, "meta/mobs/get", json!({"mob_id": second})).await["mob"],
        got(&host, &second).await
    );
    let stood = stood(&host, &second, "idle").await;
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
        stood,
        "the standing is a read: a read-only console answers it"
    );
    for (method, params) in [
        ("meta/mobs/create", json!({"mob_config": config(&id("t"))})),
        (
            "meta/mobs/lifecycle",
            json!({"mob_id": second, "action": "stop"}),
        ),
        (
            "meta/mobs/redefine",
            json!({"mob_id": second, "mob_config": config(&second), "expected_revision": 1}),
        ),
        ("meta/mobs/destroy", json!({"mob_id": second})),
    ] {
        let error = console_refusal(&app, method, params).await;
        assert_eq!(error["code"], json!(-32010), "{method}: {error}");
        assert_eq!(
            error["data"]["kind"],
            json!("read_only"),
            "{method}: {error}"
        );
    }
    assert_eq!(
        listed(&host).await,
        vec![
            json!({"mob_id": launch_mob, "default": true, "state": "running", "provenance": "host"}),
            json!({"mob_id": second, "default": false, "state": "running", "provenance": "host"}),
        ],
        "a refused change changed nothing"
    );
    drop(app);
    shut_down(&host, &[&second]).await;
}

/// The answer of `meta/mobs/standing` for `mob_id`, asked until its
/// `standing` is `word`: what a create, a spawn or a stop left behind
/// drains on the mob's own loop. An `unknown` on the way names its cause.
pub(crate) async fn stood(host: &UnifiedRuntime, mob_id: &str, word: &str) -> Value {
    let mut last = Value::Null;
    let waited = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let answered = result(host, "meta/mobs/standing", json!({"mob_id": mob_id})).await;
            if answered["standing"] == json!(word) {
                break answered;
            }
            if answered["standing"] == json!("unknown") {
                assert!(
                    answered["causes"]
                        .as_array()
                        .is_some_and(|causes| !causes.is_empty()),
                    "an unknown standing names its cause: {answered}"
                );
            }
            last = answered;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    waited.unwrap_or_else(|elapsed| {
        panic!("the mob {mob_id} never stood {word} ({elapsed}); last answer: {last}")
    })
}

/// The four counts of a standing, all at zero.
fn zero_counts() -> Value {
    json!({
        "roster_transitions": 0,
        "runs": 0,
        "parked_admission": 0,
        "foreground_owners": 0,
    })
}

/// `standing` hands on the mob set's own answer for a mob of the host,
/// member for member: the launch mob and a mob the host created read
/// `idle` with the four counts at zero and no cause, a stopped mob reads
/// `stopped`, a mob a member created is answered too, and each answer is
/// the one `MobMcpState::mob_standing` gives at that moment. An id the host
/// does not have is the dispatch's refusal of such an id and never the mob
/// set's word for an absent mob; a member the request does not have is
/// invalid params.
#[tokio::test]
async fn standing_hands_on_the_mob_sets_answer_for_a_mob_of_the_host() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let set = set_of(&host);
    let of_the_set = |mob_id: String| {
        let set = Arc::clone(&set);
        async move {
            json!(
                set.mob_standing(&MobId::from(mob_id.as_str()))
                    .await
                    .expect("the mob set answers the standing")
            )
        }
    };

    let idle = stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        idle,
        json!({"mob_id": launch_mob, "standing": "idle", "counts": zero_counts()}),
        "a quiet launch mob: the word, its counts, no reason and no cause"
    );
    assert_eq!(
        idle,
        of_the_set(launch_mob.clone()).await,
        "the method answers what the mob set answers"
    );

    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(
        stood(&host, &second, "idle").await,
        json!({"mob_id": second, "standing": "idle", "counts": zero_counts()})
    );
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let stopped = stood(&host, &second, "stopped").await;
    assert_eq!(
        stopped,
        json!({"mob_id": second, "standing": "stopped", "counts": zero_counts()}),
        "a stopped mob that is loaded: the word and its counts"
    );
    assert_eq!(stopped, of_the_set(second.clone()).await);
    assert_eq!(
        got(&host, &second).await["state"],
        json!("stopped"),
        "the read resumed nothing"
    );

    let child = member_created_mob(&host, &id("c")).await;
    let of_the_child = stood(&host, child.as_str(), "idle").await;
    assert_eq!(
        of_the_child,
        json!({"mob_id": child.as_str(), "standing": "idle", "counts": zero_counts()}),
        "a mob a member created is answered, as `get` answers it"
    );

    let nobody = id("n");
    let error = refusal(&host, "meta/mobs/standing", json!({"mob_id": nobody})).await;
    assert!(
        is_not_a_mob_of_the_host(&error, &nobody, &launch_mob),
        "an id the host does not have is refused, not answered `absent`: {error}"
    );
    let error = refusal(
        &host,
        "meta/mobs/standing",
        json!({"mob_id": launch_mob, "extra": 1}),
    )
    .await;
    assert_eq!(
        error["code"],
        json!(-32602),
        "a member it does not know: {error}"
    );
    shut_down(&host, &[&second, child.as_str()]).await;
}

/// `standing` loads nothing. A stopped mob of the host that is not loaded
/// reads `stopped` and a member's mob that is not loaded reads `dormant`,
/// each from the mob set's records and without counts (no actor was
/// asked), and the mobs the set has loaded are the same before and after.
/// A `get` of the host's own mob would have loaded it.
#[tokio::test]
async fn standing_of_a_mob_that_is_not_loaded_is_answered_from_the_records_and_loads_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let members_mob = member_created_mob(&host, &id("c")).await;
    let second_id = MobId::from(second.as_str());
    let set = set_of(&host);
    let loaded = || async {
        let mut loaded: Vec<MobId> = set
            .mob_inventory()
            .await
            .expect("the inventory reads")
            .managed
            .into_iter()
            .map(|(mob_id, _)| mob_id)
            .collect();
        loaded.sort();
        loaded
    };

    set.unload_idle_mobs_for_tests().await;
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory.dormant.contains(&second_id) && inventory.dormant_stopped.contains(&second_id),
        "the fixture of this row is a stopped mob that is not loaded and whose stop the \
         records keep: {inventory:?}"
    );
    assert!(
        inventory.dormant.contains(&members_mob),
        "the fixture of this row is a member's mob that is not loaded: {inventory:?}"
    );
    let before = loaded().await;

    assert_eq!(
        result(&host, "meta/mobs/standing", json!({"mob_id": second})).await,
        json!({"mob_id": second, "standing": "stopped"}),
        "not loaded and stopped: the word, and no counts"
    );
    assert_eq!(
        result(
            &host,
            "meta/mobs/standing",
            json!({"mob_id": members_mob.as_str()})
        )
        .await,
        json!({"mob_id": members_mob.as_str(), "standing": "dormant"}),
        "not loaded: the word, and no counts"
    );
    assert_eq!(loaded().await, before, "a standing read loads nothing");
    shut_down(&host, &[&second, members_mob.as_str()]).await;
}

/// A model whose calls hold while its gate is shut and then answer one
/// complete turn; a call that finds the gate open answers at once. `held`
/// counts the calls that met a shut gate.
struct ModelThatHolds {
    gate: tokio::sync::watch::Receiver<bool>,
    held: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for ModelThatHolds {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        let held = Arc::clone(&self.held);
        let mut gate = self.gate.clone();
        Box::pin(async_stream::try_stream! {
            let shut = !*gate.borrow_and_update();
            if shut {
                held.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = gate.wait_for(|open| *open).await;
            }
            yield meerkat_client::LlmEvent::TextDelta { delta: "done".to_string(), meta: None };
            yield meerkat_client::LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            yield meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            };
        })
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The gate of a [`ModelThatHolds`]: shut by [`TurnsHeld::hold`], opened by
/// [`TurnsHeld::let_go`] and when the row unwinds, so a failed assertion
/// ends the held turn instead of leaving the teardown to wait for it.
struct TurnsHeld {
    gate: tokio::sync::watch::Sender<bool>,
    held: Arc<std::sync::atomic::AtomicUsize>,
}

impl TurnsHeld {
    /// The next turns hold at the model.
    fn hold(&self) {
        self.gate.send_replace(false);
    }

    /// The held turns end, and later turns answer at once.
    fn let_go(&self) {
        self.gate.send_replace(true);
    }

    /// Wait until `count` calls have met the shut gate.
    async fn until_held(&self, count: usize) {
        tokio::time::timeout(Duration::from_secs(30), async {
            while self.held.load(std::sync::atomic::Ordering::SeqCst) < count {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the turn reaches the model");
    }
}

impl Drop for TurnsHeld {
    fn drop(&mut self) {
        self.let_go();
    }
}

/// [`host`] whose members run on a model the row can hold. The gate is
/// open at first.
async fn host_on_a_model_that_holds(
    temp: &tempfile::TempDir,
    mob_id: &str,
) -> (UnifiedRuntime, TurnsHeld) {
    let (gate, at_the_model) = tokio::sync::watch::channel(true);
    let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let host = launched_on(
        temp,
        mob_id,
        false,
        Arc::new(InMemoryMetadataStore::new()),
        Arc::new(ModelThatHolds {
            gate: at_the_model,
            held: Arc::clone(&held),
        }),
    )
    .await;
    (host, TurnsHeld { gate, held })
}

/// Start one turn of the member `name` of `mob` on a task of its own: the
/// task ends when the turn has ended.
fn turn_of(mob: &meerkat_mob::MobHandle, name: &str) -> tokio::task::JoinHandle<()> {
    let (mob, name) = (mob.clone(), name.to_string());
    tokio::spawn(async move {
        let member = mob
            .member(&meerkat_mob::AgentIdentity::from(name.as_str()))
            .await
            .expect("the member's handle");
        let _ = member.internal_turn("a turn of the row").await;
    })
}

/// Wait for a turn [`turn_of`] started to end.
async fn ended(turn: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(Duration::from_secs(30), turn)
        .await
        .expect("the turn ends once the model lets it go")
        .expect("the turn's task ends");
}

/// The name of the agent [`every_caller_views_agents`] keeps from every
/// caller by a deny of its view.
const KEPT_BY_A_RULE: &str = "vault";

/// An access configuration that is enforced and gives every caller the
/// view of agents and nothing else: in the launch mob, and in each mob of
/// `mobs`, which it so lets every caller address. One rule denies the view
/// of the agent [`KEPT_BY_A_RULE`]. Nobody the rows ask as is its
/// administrator, and no rule gives the runtime admin grant.
fn every_caller_views_agents(mobs: &[&str]) -> crate::AccessController {
    let views = |id: &str, mobs: Vec<String>| crate::access::AccessRule {
        id: id.to_string(),
        actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
        mobs,
        ..crate::access::AccessRule::default()
    };
    let mut rules = vec![
        views("views-the-launch-mob", Vec::new()),
        crate::access::AccessRule {
            id: "keeps-one-agent".to_string(),
            effect: crate::access::AccessEffect::Deny,
            actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
            agents: vec![KEPT_BY_A_RULE.to_string()],
            ..crate::access::AccessRule::default()
        },
    ];
    if !mobs.is_empty() {
        rules.push(views(
            "views-the-listed-mobs",
            mobs.iter().map(ToString::to_string).collect(),
        ));
    }
    crate::AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules,
        ..crate::access::AccessControlConfig::default()
    })
    .expect("an enforced access configuration")
}

/// The answer a caller reads who is not shown every member the standing of
/// `mob_id` would be read from: the word, the one cause, and nothing else.
fn withheld(mob_id: &str) -> Value {
    json!({"mob_id": mob_id, "standing": "unknown", "causes": ["members_not_visible"]})
}

/// The names `meta/list_members` answers on the console for `mob_id`.
async fn listed_on_the_console(app: &axum::Router, mob_id: &str) -> Vec<String> {
    let mut names: Vec<String> =
        console_result(app, "meta/list_members", json!({"mob_id": mob_id}))
            .await
            .as_array()
            .expect("a list of members")
            .iter()
            .filter_map(|row| {
                row.get("agent_identity")
                    .or_else(|| row.get("member_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
    names.sort_unstable();
    names
}

/// One `meta/mobs/standing` on the console RPC: the status of its answer
/// and the bytes of its body. The answer's headers are not returned.
async fn standing_bytes_on_the_console(
    app: &axum::Router,
    mob_id: &str,
) -> (axum::http::StatusCode, Vec<u8>) {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({
                "jsonrpc": "2.0",
                "id": "row",
                "method": "meta/mobs/standing",
                "params": {"mob_id": mob_id},
            })
            .to_string(),
        ))
        .expect("console request");
    let response = tokio::time::timeout(Duration::from_mins(1), app.clone().oneshot(request))
        .await
        .expect("the console answers in time")
        .expect("the console answers");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("the answer's body")
        .to_vec();
    (status, body)
}

/// A mob's standing needs no admin grant on a console that enforces access
/// rules: a caller who holds the view of agents and no runtime admin grant
/// is refused `meta/mobs/get` by the access check and is answered
/// `meta/mobs/standing` for the launch mob, which every caller addresses.
/// The caller is shown the mob's one member, so it reads what the host
/// reads. Its `meta/capabilities` lists the method and the feature
/// `mob_standing`, and neither `hosted_mobs` nor any of the family's other
/// six methods. A mob the caller may not address is refused as an id no
/// mob has. Once the mob has
/// a second member, whose view a rule denies the caller, the same caller
/// reads the withheld answer while the host reads `idle`: the caller is not
/// handed the host's answer whatever it is shown.
#[tokio::test]
async fn a_caller_without_the_admin_grant_reads_the_standing_of_a_mob_it_may_address() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let mut host = host(&temp, &launch_mob).await;
    host.set_access_controller(every_caller_views_agents(&[]));
    let app = console_of(&host, false);
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    seat(host.mob_handle(), "desk", None).await;

    let refused = console_refusal(&app, "meta/mobs/get", json!({"mob_id": launch_mob})).await;
    assert_eq!(
        (&refused["data"]["kind"], &refused["data"]["action"]),
        (
            &json!("access_denied"),
            &json!(crate::access::ACTION_RUNTIME_ADMIN)
        ),
        "the fixture of this row is a caller without the admin grant: {refused}"
    );
    let listed = listed_on_the_console(&app, &launch_mob).await;
    assert!(
        matches!(listed.as_slice(), [only] if only.contains("desk")),
        "the fixture of this row is a caller who is shown the mob's one member: {listed:?}"
    );

    let of_the_host = stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await,
        of_the_host,
        "a caller without the admin grant reads the standing, as the host reads it"
    );

    let (features, methods) =
        announced(&console_result(&app, "meta/capabilities", json!({})).await);
    assert!(
        methods.iter().any(|method| method == "meta/mobs/standing")
            && features.iter().any(|name| name == "mob_standing"),
        "the caller is listed the method and its feature: {methods:?} {features:?}"
    );
    let needs_the_grant = [
        "meta/mobs/create",
        "meta/mobs/destroy",
        "meta/mobs/get",
        "meta/mobs/lifecycle",
        "meta/mobs/list",
        "meta/mobs/redefine",
    ];
    let listed_one_that_needs_the_grant = methods
        .iter()
        .any(|method| needs_the_grant.contains(&method.as_str()));
    assert!(
        !listed_one_that_needs_the_grant && !features.iter().any(|name| name == "hosted_mobs"),
        "the caller is listed no method that needs the grant: {methods:?} {features:?}"
    );

    let nobody = id("n");
    for mob_id in [&second, &nobody] {
        let error = console_refusal(&app, "meta/mobs/standing", json!({"mob_id": mob_id})).await;
        assert_eq!(error["code"], json!(-32602), "{error}");
        assert_eq!(
            error["data"],
            json!({"kind": "foreign_mob_target", "requested_mob_id": mob_id}),
            "a mob the caller may not address and an id no mob has are refused alike"
        );
    }

    seat(host.mob_handle(), KEPT_BY_A_RULE, None).await;
    let listed = listed_on_the_console(&app, &launch_mob).await;
    assert!(
        matches!(listed.as_slice(), [only] if only.contains("desk")),
        "the fixture of this row is a caller a rule keeps the second member from: {listed:?}"
    );
    let of_the_host = stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        of_the_host,
        json!({"mob_id": launch_mob, "standing": "idle", "counts": zero_counts()}),
        "the host reads the mob idle with both members"
    );
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await,
        withheld(&launch_mob),
        "the caller is not shown every member now: the withheld answer, not the host's"
    );
    drop(app);
    shut_down(&host, &[&second]).await;
}

/// A caller who is shown every member reads what the host reads, word for
/// word: `idle` at rest, `busy` with the run counted while a member's turn
/// is held at its model, `idle` again after it. In each of the three states
/// the host is asked first and the caller right after it.
#[tokio::test]
async fn a_caller_shown_every_member_reads_what_the_host_reads() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (host, turns) = host_on_a_model_that_holds(&temp, &launch_mob).await;
    let app = console_of(&host, false);
    seat(host.mob_handle(), "desk", None).await;
    let on_the_console = || async {
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await
    };

    let idle = stood(&host, &launch_mob, "idle").await;
    assert_eq!(on_the_console().await, idle, "at rest");

    turns.hold();
    let turn = turn_of(&host.mob_handle(), "desk");
    turns.until_held(1).await;
    let busy = stood(&host, &launch_mob, "busy").await;
    assert!(
        busy["counts"]["runs"]
            .as_u64()
            .is_some_and(|runs| runs >= 1),
        "the host counts the held turn: {busy}"
    );
    assert_eq!(
        on_the_console().await,
        busy,
        "while a member the caller is shown is busy, the caller reads busy with the counts"
    );

    turns.let_go();
    ended(turn).await;
    let idle_again = stood(&host, &launch_mob, "idle").await;
    assert_eq!(on_the_console().await, idle_again, "after the turn");
    drop(app);
    shut_down(&host, &[]).await;
}

/// A caller who is shown some of a mob's members reads `unknown` with the
/// one cause `members_not_visible`: no count, no reason, no other cause and
/// no member's name. The mob has a member the caller's member list shows
/// and a member private to another person, which that list leaves out. The
/// host, asked right before the caller, reads `idle` with its counts.
#[tokio::test]
async fn a_caller_shown_some_members_reads_unknown_with_the_one_cause_and_no_counts() {
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let mut host = host(&temp, &launch_mob).await;
    host.set_access_controller(
        crate::AccessController::new(crate::access::AccessControlConfig::default())
            .expect("an access controller with no rules"),
    );
    let app = console_of(&host, false);
    seat(host.mob_handle(), "desk", None).await;
    seat(host.mob_handle(), "scout", Some(OWNER)).await;

    let listed = listed_on_the_console(&app, &launch_mob).await;
    assert!(
        matches!(listed.as_slice(), [only] if only.contains("desk")),
        "the fixture of this row is a caller whose member list leaves the private member out: {listed:?}"
    );
    let of_the_host = stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        of_the_host,
        json!({"mob_id": launch_mob, "standing": "idle", "counts": zero_counts()}),
        "the host is shown every member and reads the mob idle"
    );
    let read = console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await;
    assert_eq!(
        read,
        withheld(&launch_mob),
        "the word, the one cause, and nothing else"
    );
    assert!(
        !read.to_string().contains("scout"),
        "the answer names no member: {read}"
    );
    drop(app);
    shut_down(&host, &[]).await;
}

/// The answer to a caller who is not shown every member is the same answer
/// whatever the members it is not shown are doing: byte for byte. A member
/// private to another person is quiet, then holds a turn at its model, then
/// is quiet again. The host reads `idle`, `busy` with the run counted, and
/// `idle`; the caller's three answers are equal in their status and in the
/// bytes of their body. The row does not compare the answers' headers, and
/// it does not compare how long each answer took.
#[tokio::test]
async fn a_hidden_busy_member_and_a_hidden_quiet_member_read_byte_equal_answers() {
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (mut host, turns) = host_on_a_model_that_holds(&temp, &launch_mob).await;
    host.set_access_controller(
        crate::AccessController::new(crate::access::AccessControlConfig::default())
            .expect("an access controller with no rules"),
    );
    let app = console_of(&host, false);
    seat(host.mob_handle(), "desk", None).await;
    seat(host.mob_handle(), "scout", Some(OWNER)).await;
    let listed = listed_on_the_console(&app, &launch_mob).await;
    assert!(
        matches!(listed.as_slice(), [only] if only.contains("desk")),
        "the fixture of this row is a caller whose member list leaves the private member out: {listed:?}"
    );

    stood(&host, &launch_mob, "idle").await;
    let while_quiet = standing_bytes_on_the_console(&app, &launch_mob).await;

    turns.hold();
    let turn = turn_of(&host.mob_handle(), "scout");
    turns.until_held(1).await;
    let busy = stood(&host, &launch_mob, "busy").await;
    assert!(
        busy["counts"]["runs"]
            .as_u64()
            .is_some_and(|runs| runs >= 1),
        "the host counts the hidden member's held turn: {busy}"
    );
    let while_busy = standing_bytes_on_the_console(&app, &launch_mob).await;

    turns.let_go();
    ended(turn).await;
    stood(&host, &launch_mob, "idle").await;
    let quiet_again = standing_bytes_on_the_console(&app, &launch_mob).await;

    assert_eq!(
        (while_quiet.0, String::from_utf8_lossy(&while_quiet.1)),
        (while_busy.0, String::from_utf8_lossy(&while_busy.1)),
        "a hidden busy member and a hidden quiet member read the same status and bytes"
    );
    assert_eq!(while_busy, quiet_again, "and so after the turn");
    assert_eq!(while_busy.0, axum::http::StatusCode::OK);
    let answer: Value = serde_json::from_slice(&while_busy.1).expect("a JSON answer");
    assert_eq!(
        answer["result"],
        withheld(&launch_mob),
        "the bytes are the withheld answer: {answer}"
    );
    drop(app);
    shut_down(&host, &[]).await;
}

/// A mob that is not loaded has no roster to judge and no actor to ask:
/// the host reads a word of its records. On the console that word goes to a
/// caller whom `meta/mobs/get` tells the mob's state, and to no other
/// caller; nothing is loaded for either. On a console without access rules
/// every caller is told the state and reads the host's word. On a console
/// that enforces rules, a caller who may address the mob and holds no admin
/// grant is refused the `get` and reads the withheld answer.
#[tokio::test]
async fn the_standing_of_a_mob_that_is_not_loaded_on_the_console() {
    for enforced in [false, true] {
        let temp = tempfile::tempdir().expect("tempdir");
        let launch_mob = id("m");
        let mut host = stored_host(&temp, &launch_mob).await;
        let second = id("s");
        if enforced {
            host.set_access_controller(every_caller_views_agents(&[&second]));
        }
        let app = console_of(&host, false);
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(&second)}),
        )
        .await;
        let second_id = MobId::from(second.as_str());
        let set = set_of(&host);
        set.unload_idle_mobs_for_tests().await;
        let not_loaded = || async {
            set.mob_inventory()
                .await
                .expect("the inventory reads")
                .dormant
                .contains(&second_id)
        };
        assert!(
            not_loaded().await,
            "the fixture of this row is a mob of the host that is not loaded"
        );

        let of_the_host = result(&host, "meta/mobs/standing", json!({"mob_id": second})).await;
        assert_eq!(
            of_the_host,
            json!({"mob_id": second, "standing": "dormant"}),
            "the host reads the word of its records"
        );
        let told_the_state = ask_console(&app, "meta/mobs/get", json!({"mob_id": second})).await;
        if enforced {
            assert_eq!(
                told_the_state["error"]["data"]["action"],
                json!(crate::access::ACTION_RUNTIME_ADMIN),
                "the fixture of this row is a caller `meta/mobs/get` refuses: {told_the_state}"
            );
            assert_eq!(
                console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
                withheld(&second),
                "a caller who is not told the mob's state reads the withheld answer"
            );
            assert!(not_loaded().await, "the standing read loaded nothing");
        } else {
            // The `get` of a caller it answers loads a mob of the host:
            // the standing is asked of a mob unloaded again.
            assert!(
                told_the_state["result"]["mob"]["mob_id"] == json!(second),
                "the fixture of this row is a caller `meta/mobs/get` answers: {told_the_state}"
            );
            set.unload_idle_mobs_for_tests().await;
            assert!(not_loaded().await, "the mob is not loaded again");
            assert_eq!(
                console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
                of_the_host,
                "a caller who is told the mob's state reads the word of the records"
            );
            assert!(not_loaded().await, "the standing read loaded nothing");
        }
        drop(set);
        drop(app);
        shut_down(&host, &[&second]).await;
    }
}

/// What a door answers the family about the caller of one standing read,
/// as the row sets it: the members shown and the two caller facts.
struct SightOfTheRow {
    shown: crate::rpc::mob_hosting::MembersShown,
    told_the_mobs_state: bool,
    administrator: bool,
}

impl crate::rpc::mob_hosting::MemberSight for SightOfTheRow {
    fn members_shown<'a>(
        &'a self,
        _mob_id: &'a MobId,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = crate::rpc::mob_hosting::MembersShown> + Send + 'a>,
    > {
        Box::pin(async move { self.shown })
    }

    fn is_told_the_mobs_state(&self) -> bool {
        self.told_the_mobs_state
    }

    fn is_administrator(&self) -> bool {
        self.administrator
    }
}

/// `meta/mobs/standing` of `mob_id` for the caller `sight` speaks for, on a
/// door that has callers.
async fn standing_for(host: &UnifiedRuntime, mob_id: &str, sight: &SightOfTheRow) -> Value {
    crate::rpc::mob_hosting::handle_mob_standing_for_a_caller(
        &host.mob_resolver(),
        crate::rpc::mob_addressing::MobRefusalDoor::Callers,
        &json!({"mob_id": mob_id}),
        sight,
    )
    .await
    .expect("the standing is answered")
}

/// The members of a mob another mob's member created are not the door's
/// to judge: it reads no roster of that mob. Its standing goes to an
/// administrator, who reads the mob's own answer, and any other caller
/// reads the withheld one.
///
/// The row sets the door's answers itself ([`SightOfTheRow`]): it shows the
/// family's decision, and not that a Console gives these answers for such a
/// mob. A Console with a real administrator is the row
/// `an_administrator_reads_the_standing_of_a_mob_a_member_created_on_a_console_with_sign_in`.
#[tokio::test]
async fn the_standing_of_a_mob_a_member_created_goes_to_an_administrator_alone() {
    use crate::rpc::mob_hosting::MembersShown::NoRoster;
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let child = member_created_mob(&host, &id("c")).await;

    let of_the_child = stood(&host, child.as_str(), "idle").await;
    assert_eq!(
        standing_for(
            &host,
            child.as_str(),
            &SightOfTheRow {
                shown: NoRoster,
                told_the_mobs_state: true,
                administrator: true,
            }
        )
        .await,
        of_the_child,
        "an administrator reads the standing of a mob a member created"
    );
    assert_eq!(
        standing_for(
            &host,
            child.as_str(),
            &SightOfTheRow {
                shown: NoRoster,
                told_the_mobs_state: true,
                administrator: false,
            }
        )
        .await,
        withheld(child.as_str()),
        "any other caller reads the withheld answer for it"
    );
    shut_down(&host, &[child.as_str()]).await;
}

/// The same on the console, for its one caller who is no administrator: a
/// mob a member created reads the withheld answer where the host reads
/// `idle`. The mob has no member, so no member is kept from the caller: a
/// door that read the mob's roster would show the caller every member and
/// hand on the host's answer. The withheld answer is therefore the answer
/// for a mob whose roster the door does not read, to a caller who is no
/// administrator. The row does not show an administrator's read; the row
/// after it does.
#[tokio::test]
async fn a_mob_a_member_created_on_the_console() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let app = console_of(&host, false);
    let child = member_created_mob(&host, &id("c")).await;

    assert_eq!(
        stood(&host, child.as_str(), "idle").await["standing"],
        json!("idle")
    );
    assert_eq!(
        console_result(
            &app,
            "meta/mobs/standing",
            json!({"mob_id": child.as_str()})
        )
        .await,
        withheld(child.as_str()),
        "a mob a member created, to a caller who is no administrator"
    );
    drop(app);
    shut_down(&host, &[child.as_str()]).await;
}

/// The secret the sign-in tokens of the rows are signed with.
const SIGNING_SECRET: &str = "mob-hosting-rows-signing";
/// An administrator of the access configuration of the row with a sign-in.
const ADMINISTRATOR: &str = "root@example.test";
/// A person a rule lets address the mob a member created, and who is no
/// administrator and holds no runtime admin grant.
const VIEWER: &str = "viewer@example.test";

/// A sign-in token of `email` for the console of the row with a sign-in.
fn sign_in_token(email: &str) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "iss": "http://127.0.0.1/meta-gateway",
            "aud": "persistent-gateway",
            "sub": email,
            "email": email,
            "exp": chrono::Utc::now().timestamp() + 300,
        }),
        &jsonwebtoken::EncodingKey::from_secret(SIGNING_SECRET.as_bytes()),
    )
    .expect("token")
}

/// One request on the console RPC with a sign-in of `email`: its whole
/// answer.
async fn ask_console_as(app: &axum::Router, email: &str, method: &str, params: Value) -> Value {
    let (_, body) = console_bytes_as(app, email, method, params).await;
    serde_json::from_slice(&body).unwrap_or_else(|error| {
        panic!("a JSON answer: {error}: {}", String::from_utf8_lossy(&body))
    })
}

/// One request on the console RPC with a sign-in of `email`: the status of
/// its answer and the bytes of its body. The answer's headers are not
/// returned.
async fn console_bytes_as(
    app: &axum::Router,
    email: &str,
    method: &str,
    params: Value,
) -> (axum::http::StatusCode, Vec<u8>) {
    use tower::ServiceExt;
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .header(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", sign_in_token(email)),
        )
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": "row", "method": method, "params": params}).to_string(),
        ))
        .expect("console request");
    let response = tokio::time::timeout(Duration::from_mins(1), app.clone().oneshot(request))
        .await
        .expect("the console answers in time")
        .expect("the console answers");
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("the answer's body")
        .to_vec();
    (status, body)
}

/// A Console that requires a sign-in, with access rules that name an
/// administrator: the administrator reads the standing of a mob a member
/// created as the host reads it, and a signed-in person a rule lets address
/// that mob, who is no administrator, reads the withheld answer for it.
/// The three are asked one after another on a mob at rest: the host, then
/// the administrator, then the second person. The mob has no member, so no
/// member is kept from the second person: what is withheld from them is the
/// answer for a mob whose roster the Console does not read.
#[tokio::test]
async fn an_administrator_reads_the_standing_of_a_mob_a_member_created_on_a_console_with_sign_in() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let members_mob = id("c");
    let mut host = host(&temp, &launch_mob).await;
    host.set_access_controller(
        crate::AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![ADMINISTRATOR.to_string()],
            rules: vec![crate::access::AccessRule {
                id: "views-the-members-mob".to_string(),
                subjects: vec![VIEWER.to_string()],
                actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
                mobs: vec![members_mob.clone()],
                ..crate::access::AccessRule::default()
            }],
            ..crate::access::AccessControlConfig::default()
        })
        .expect("an enforced access configuration"),
    );
    let app = host.build_reference_app_router(
        crate::console_auth_config::parse_console_auth_config(&json!({
            "shared_secret": SIGNING_SECRET,
            "email_allowlist": [ADMINISTRATOR, VIEWER],
        }))
        .expect("console sign-in configuration"),
    );
    let child = member_created_mob(&host, &members_mob).await;
    assert_eq!(
        child.as_str(),
        members_mob,
        "the fixture of this row is a mob under the id the rule lists"
    );
    let names_the_mob = json!({"mob_id": child.as_str()});

    // The fixture: the first person holds the grant as an administrator
    // (the mob's entry is read to them), the second holds none.
    let entry = ask_console_as(&app, ADMINISTRATOR, "meta/mobs/get", names_the_mob.clone()).await;
    assert_eq!(
        entry["result"]["mob"]["mob_id"],
        json!(child.as_str()),
        "the fixture of this row is an administrator the Console signs in: {entry}"
    );
    let refused = ask_console_as(&app, VIEWER, "meta/mobs/get", names_the_mob.clone()).await;
    assert_eq!(
        refused["error"]["data"]["action"],
        json!(crate::access::ACTION_RUNTIME_ADMIN),
        "the fixture of this row is a second person who addresses the mob without the grant: \
         {refused}"
    );

    let of_the_host = stood(&host, child.as_str(), "idle").await;
    let to_the_administrator = ask_console_as(
        &app,
        ADMINISTRATOR,
        "meta/mobs/standing",
        names_the_mob.clone(),
    )
    .await;
    assert_eq!(
        to_the_administrator["result"], of_the_host,
        "an administrator reads the mob's own answer: {to_the_administrator}"
    );
    let to_the_other = ask_console_as(&app, VIEWER, "meta/mobs/standing", names_the_mob).await;
    assert_eq!(
        to_the_other["result"],
        withheld(child.as_str()),
        "a person who is no administrator reads the withheld answer: {to_the_other}"
    );
    drop(app);
    shut_down(&host, &[child.as_str()]).await;
}

/// The mob tools of the member `member` of the launch mob, as the member's
/// own agent has them: bound to the operations registry the runtime holds
/// for the member's session, so a member it seats in a mob of its own
/// stands under that session.
async fn own_mob_tools_of(
    host: &UnifiedRuntime,
    machine: &meerkat_runtime::MeerkatMachine,
    member: &str,
) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    let session = host
        .mob_handle()
        .resolve_bridge_session_id(&meerkat_mob::AgentIdentity::from(member))
        .await
        .expect("the member's session");
    let registry = machine
        .ops_lifecycle_registry(&session)
        .await
        .expect("the runtime holds a registry for the member's session");
    let surface: Arc<dyn meerkat_core::AgentToolDispatcher> =
        Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
            set_of(host),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()
                .expect("the generated authority of a member's mob tools"),
            "gpt-5.5".to_string(),
            session.clone(),
            None,
            None,
            None,
        ));
    surface
        .bind_ops_lifecycle(registry, session)
        .expect("the tools bind to the session's registry")
        .into_dispatcher()
}

/// One call of the tool `name` through `tools`: its result.
async fn calls_its_tool(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    name: &'static str,
    args: Value,
) -> Value {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("tool arguments");
    let outcome = tools
        .dispatch(meerkat_core::types::ToolCallView {
            id: "mob-hosting-row-call",
            name,
            args: &raw,
        })
        .await
        .unwrap_or_else(|error| panic!("the member's {name}: {error:?}"));
    serde_json::from_str(&outcome.result.text_content()).expect("a JSON tool result")
}

/// The answer the mob set composes for `mob_id` over the mobs its members
/// own: the composed word, the mob's own counts at zero, no cause, and the
/// mark with what the mob said by itself.
fn composed(mob_id: &str, word: &str) -> Value {
    json!({
        "mob_id": mob_id,
        "standing": word,
        "counts": zero_counts(),
        "composed": {
            "own_standing": "unknown",
            "own_causes": ["owned_mob_members_unread"],
        },
    })
}

/// The host's answer for `mob_id`, asked until it is `expected`: what a
/// create, a spawn or an ended turn left behind drains on the mobs' own
/// loops.
async fn stands(host: &UnifiedRuntime, mob_id: &str, expected: &Value, when: &str) -> Value {
    let mut last = Value::Null;
    let waited = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let answered = result(host, "meta/mobs/standing", json!({"mob_id": mob_id})).await;
            if answered == *expected {
                break answered;
            }
            last = answered;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    waited.unwrap_or_else(|elapsed| {
        panic!("{when}: the mob {mob_id} never stood {expected} ({elapsed}); last answer: {last}")
    })
}

/// A composed standing goes to the host and to an administrator, and a
/// caller who is no administrator reads nothing of the mobs below.
///
/// A Console with a sign-in and access rules that name an administrator
/// and give a second person the view of the launch mob's agents: that
/// person is shown every member of the launch mob and is no administrator.
/// The launch mob's one member creates a mob with its own tool and seats a
/// member in it. Then, for the launch mob:
///
/// - both mobs quiet: the host and the administrator read `idle` with the
///   mark `composed` and the mob's own counts at zero;
/// - a turn of the helper mob's member held at its model: both read `busy`
///   with the mark, the counts still at zero;
/// - the helper mob's next observation held past the bound: both read
///   `unknown` with the one cause `observation_timed_out` and no counts;
/// - the helper mob stopped: both read the mob's own `unknown` with
///   `owned_mob_members_unread`, and never `idle` or `busy` on the way.
///
/// In each of the four states the second person reads the withheld answer,
/// with the same status and the same bytes as in the quiet state, and in
/// the held state its answer comes while the host's read is still waiting:
/// the mob below is not asked for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_composed_standing_goes_to_an_administrator_and_no_other_caller_reads_the_mobs_below() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let helper = id("h");
    let (gate, at_the_model) = tokio::sync::watch::channel(true);
    let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (mut host, machine) = launched_with_its_machine(
        &temp,
        &launch_mob,
        false,
        Arc::new(InMemoryMetadataStore::new()),
        Arc::new(ModelThatHolds {
            gate: at_the_model,
            held: Arc::clone(&held),
        }),
    )
    .await;
    let turns = TurnsHeld { gate, held };
    host.set_access_controller(
        crate::AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![ADMINISTRATOR.to_string()],
            rules: vec![crate::access::AccessRule {
                id: "views-the-launch-mobs-agents".to_string(),
                subjects: vec![VIEWER.to_string()],
                actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
                ..crate::access::AccessRule::default()
            }],
            ..crate::access::AccessControlConfig::default()
        })
        .expect("an enforced access configuration"),
    );
    let app = host.build_reference_app_router(
        crate::console_auth_config::parse_console_auth_config(&json!({
            "shared_secret": SIGNING_SECRET,
            "email_allowlist": [ADMINISTRATOR, VIEWER],
        }))
        .expect("console sign-in configuration"),
    );
    seat(host.mob_handle(), "planner", None).await;
    let names_the_mob = json!({"mob_id": launch_mob});
    let to_the_administrator = || async {
        ask_console_as(
            &app,
            ADMINISTRATOR,
            "meta/mobs/standing",
            names_the_mob.clone(),
        )
        .await["result"]
            .clone()
    };
    let to_the_other = || async {
        console_bytes_as(&app, VIEWER, "meta/mobs/standing", names_the_mob.clone()).await
    };

    // The fixture: the second person is shown the launch mob's one member,
    // and reads the mob's own answer while its member owns no mob.
    let shown = ask_console_as(&app, VIEWER, "meta/list_members", names_the_mob.clone()).await;
    assert!(
        shown["result"]
            .as_array()
            .is_some_and(|rows| rows.len() == 1 && rows[0].to_string().contains("planner")),
        "the fixture of this row is a second person shown the mob's one member: {shown}"
    );
    let at_rest = stood(&host, &launch_mob, "idle").await;
    assert!(
        at_rest.get("composed").is_none(),
        "the mob's own idle carries no mark: {at_rest}"
    );
    assert_eq!(to_the_administrator().await, at_rest, "at rest");
    let (status, body) = to_the_other().await;
    assert_eq!(
        (
            status,
            serde_json::from_slice::<Value>(&body)
                .ok()
                .map(|answer| answer["result"].clone())
        ),
        (axum::http::StatusCode::OK, Some(at_rest.clone())),
        "at rest the second person reads the mob's own answer"
    );

    // The member creates a mob with its own tool and seats a member in it.
    let tools = own_mob_tools_of(&host, &machine, "planner").await;
    calls_its_tool(
        &tools,
        "mob_create",
        json!({"definition": {
            "id": helper,
            "profiles": {"helper": {"model": "gpt-5.5", "tools": {"comms": true}}},
        }}),
    )
    .await;
    calls_its_tool(
        &tools,
        "mob_spawn_member",
        json!({
            "mob_id": helper,
            "profile": "helper",
            "member_id": "helper-one",
            "runtime_mode": "turn_driven",
        }),
    )
    .await;

    // Quiet: the set reads both mobs and composes `idle`.
    let composed_idle = composed(&launch_mob, "idle");
    let quiet = stands(&host, &launch_mob, &composed_idle, "both mobs quiet").await;
    assert_eq!(to_the_administrator().await, quiet, "both mobs quiet");
    let withheld_quiet = to_the_other().await;
    assert_eq!(
        (
            withheld_quiet.0,
            serde_json::from_slice::<Value>(&withheld_quiet.1)
                .ok()
                .map(|answer| answer["result"].clone())
        ),
        (axum::http::StatusCode::OK, Some(withheld(&launch_mob))),
        "the second person reads the withheld answer for a mob whose member owns a mob"
    );

    // Busy: a turn of the helper mob's member is held at its model.
    turns.hold();
    let turn = turn_of(
        &handle_of(&host, &MobId::from(helper.as_str())).await,
        "helper-one",
    );
    turns.until_held(1).await;
    let composed_busy = composed(&launch_mob, "busy");
    let busy = stands(&host, &launch_mob, &composed_busy, "a turn held below").await;
    assert_eq!(to_the_administrator().await, busy, "a turn held below");
    assert_eq!(
        to_the_other().await,
        withheld_quiet,
        "the second person reads the same status and bytes while a mob below is busy"
    );
    turns.let_go();
    ended(turn).await;
    stands(&host, &launch_mob, &quiet, "after the turn below ended").await;

    // Late: the helper mob's next observation is held past the bound. The
    // read that asks it runs into the bound; the second person's read does
    // not ask it and answers while that read still waits.
    let late = json!({
        "mob_id": launch_mob,
        "standing": "unknown",
        "causes": ["observation_timed_out"],
    });
    for reader in ["the host", "the administrator"] {
        let (reached, release) =
            meerkat_mob::MobHandle::arm_idle_observation_test_gate(MobId::from(helper.as_str()));
        let asked = std::time::Instant::now();
        let composing = async {
            let answered = if reader == "the host" {
                result(&host, "meta/mobs/standing", names_the_mob.clone()).await
            } else {
                to_the_administrator().await
            };
            (answered, asked.elapsed())
        };
        let not_composing = async {
            reached
                .await
                .expect("the composing read reaches the helper mob's observation");
            (to_the_other().await, asked.elapsed())
        };
        let ((answered, answered_after), (other, other_after)) =
            tokio::join!(composing, not_composing);
        drop(release);
        assert_eq!(
            answered, late,
            "{reader} reads the bound's answer while a mob below is late"
        );
        assert_eq!(
            other, withheld_quiet,
            "the second person reads the same status and bytes while a mob below is late"
        );
        assert!(
            other_after < answered_after,
            "the second person's answer came after {other_after:?}, before {reader}'s read \
             gave up after {answered_after:?}: the mob below was not asked for it"
        );
    }
    stands(
        &host,
        &launch_mob,
        &quiet,
        "after the held observations were let go",
    )
    .await;

    // Not read: the helper mob is stopped, so the set composes nothing.
    let set = set_of(&host);
    set.mob_stop(&MobId::from(helper.as_str()))
        .await
        .expect("the helper mob stops");
    stood(&host, &helper, "stopped").await;
    let unread = json!({
        "mob_id": launch_mob,
        "standing": "unknown",
        "causes": ["owned_mob_members_unread"],
        "counts": zero_counts(),
    });
    let stopped_below = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let answered = result(&host, "meta/mobs/standing", names_the_mob.clone()).await;
            assert!(
                answered["standing"] != json!("idle") && answered["standing"] != json!("busy"),
                "a mob whose member's mob is stopped is never told idle or busy: {answered}"
            );
            if answered == unread {
                break answered;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the launch mob reads its own unknown while the mob below is stopped");
    assert_eq!(
        to_the_administrator().await,
        stopped_below,
        "a mob below stopped"
    );
    assert_eq!(
        to_the_other().await,
        withheld_quiet,
        "the second person reads the same status and bytes while a mob below is stopped"
    );
    set.mob_resume(&MobId::from(helper.as_str()))
        .await
        .expect("the helper mob resumes");
    stands(&host, &launch_mob, &quiet, "after the mob below resumed").await;
    drop(app);
    shut_down(&host, &[helper.as_str()]).await;
}

/// A Console without access rules has no administrator: it hands a
/// composed standing on to nobody. Its one caller is shown the launch
/// mob's one member, reads the mob's own answer at rest, and reads the
/// withheld answer once that member owns a mob with a member, while the
/// host reads the composed `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_without_access_rules_hands_a_composed_standing_on_to_nobody() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let helper = id("h");
    let (host, machine) = launched_with_its_machine(
        &temp,
        &launch_mob,
        false,
        Arc::new(InMemoryMetadataStore::new()),
        Arc::new(meerkat_client::TestClient::default()),
    )
    .await;
    let app = console_of(&host, false);
    seat(host.mob_handle(), "planner", None).await;
    let names_the_mob = json!({"mob_id": launch_mob});
    let at_rest = stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        console_result(&app, "meta/mobs/standing", names_the_mob.clone()).await,
        at_rest,
        "at rest the caller reads the mob's own answer"
    );

    let tools = own_mob_tools_of(&host, &machine, "planner").await;
    calls_its_tool(
        &tools,
        "mob_create",
        json!({"definition": {
            "id": helper,
            "profiles": {"helper": {"model": "gpt-5.5", "tools": {"comms": true}}},
        }}),
    )
    .await;
    calls_its_tool(
        &tools,
        "mob_spawn_member",
        json!({
            "mob_id": helper,
            "profile": "helper",
            "member_id": "helper-one",
            "runtime_mode": "turn_driven",
        }),
    )
    .await;
    let composed_idle = composed(&launch_mob, "idle");
    stands(&host, &launch_mob, &composed_idle, "both mobs quiet").await;
    assert_eq!(
        listed_on_the_console(&app, &launch_mob).await,
        ["planner"],
        "the caller is shown the launch mob's one member"
    );
    assert_eq!(
        console_result(&app, "meta/mobs/standing", names_the_mob).await,
        withheld(&launch_mob),
        "the caller of a Console without access rules is no administrator"
    );
    drop(app);
    shut_down(&host, &[helper.as_str()]).await;
}

/// [`host`] with an identity plane, on a model the row can hold: its
/// launch declares its mob to its mob set, as [`host`]'s does, and then
/// installs an identity runtime over the launch's own session service with
/// a roster of the agents `agents`, each turn-driven, and bootstraps it.
/// The third value is that identity runtime.
async fn identity_first_host(
    temp: &tempfile::TempDir,
    mob_id: &str,
    agents: &[&str],
) -> (
    UnifiedRuntime,
    TurnsHeld,
    Arc<crate::identity_first::IdentityRuntime>,
) {
    use crate::identity_first::{
        AgentIdentity, DurabilityPolicy, DurableAgentSpec, IdentityFirstRuntimeContext,
        IdentityRuntime, IdentityRuntimeConfig, LocalContinuityStore, LocalLeaseProvider,
        MobSessionBridge, MutableRosterProvider, RosterProvider,
    };
    let (gate, at_the_model) = tokio::sync::watch::channel(true);
    let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (mut host, _machine) = bootstrapped_on(
        temp,
        mob_id,
        false,
        Arc::new(InMemoryMetadataStore::new()),
        Arc::new(ModelThatHolds {
            gate: at_the_model,
            held: Arc::clone(&held),
        }),
    )
    .await;
    let service = host
        .mob_runtime()
        .session_service()
        .cloned()
        .expect("the launch's session service");
    let identities = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory().expect("continuity store")),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: mob_id.to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(Arc::new(MobSessionBridge::with_session_service(
            host.mob_handle(),
            service,
        ))),
        default_timeout: None,
    }));
    let roster: Vec<DurableAgentSpec> = agents
        .iter()
        .map(|name| {
            crate::unified_runtime::held_identity_test_support::member(
                &AgentIdentity::parse(name).expect("an agent's name"),
            )
        })
        .collect();
    host.install_identity_first_context(Arc::new(IdentityFirstRuntimeContext::new(
        Arc::clone(&identities),
        Arc::new(MutableRosterProvider::new(roster.clone())) as Arc<dyn RosterProvider>,
        None,
        None,
        Some(host.mob_handle().definition().clone()),
    )));
    if let Err(error) = host
        .bootstrap_installed_identity_first_context(&roster)
        .await
    {
        panic!("the identity bootstrap of the launch: {error}");
    }
    (host, TurnsHeld { gate, held }, identities)
}

/// The generated runtime id the identity runtime has registered for
/// `agent` now.
async fn registered_id_of(
    identities: &crate::identity_first::IdentityRuntime,
    agent: &crate::identity_first::AgentIdentity,
) -> Option<String> {
    identities
        .status(agent)
        .await
        .expect("the agent's status")
        .agent_runtime_id
        .map(|id| id.as_str().to_string())
}

/// The ids of the mob's roster, the retiring entries too, as the mob's own
/// handle lists them.
async fn roster_ids(host: &UnifiedRuntime) -> Vec<String> {
    let mut ids: Vec<String> = host
        .mob_handle()
        .list_members_including_retiring()
        .await
        .iter()
        .map(|entry| entry.agent_identity.as_str().to_string())
        .collect();
    ids.sort_unstable();
    ids
}

/// One read of the mob's standing on the Console between two reads of the
/// host that agree: the host's answer and the Console's for one state of
/// the mob. Asked again while the host's own answer still moves.
async fn on_both_doors(host: &UnifiedRuntime, app: &axum::Router, mob_id: &str) -> (Value, Value) {
    let names_the_mob = json!({"mob_id": mob_id});
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let before = result(host, "meta/mobs/standing", names_the_mob.clone()).await;
            let on_the_console =
                console_result(app, "meta/mobs/standing", names_the_mob.clone()).await;
            let after = result(host, "meta/mobs/standing", names_the_mob.clone()).await;
            if before == after {
                break (before, on_the_console);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the host's own answer holds still")
}

/// A respawn of an agent leaves no roster entry the Console's member list
/// shows to nobody. On a gateway with an identity plane the roster holds an
/// agent's member under the agent's own name, at every generation: the
/// agent is registered under `rt:desk:0`, a respawn asked for while its
/// turn is held at its model ends that turn and registers `rt:desk:1`, and
/// a respawn at rest registers `rt:desk:2`. Each time the roster holds the
/// one entry `desk`, the Console lists it, and the Console reads the mob's
/// standing as the host reads it (one read on the Console between two of
/// the host that agree): never the withheld answer.
///
/// The row shows no state in which an earlier incarnation is held in its
/// retirement: the respawn here returns with the held turn ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_respawned_agent_is_listed_and_the_console_reads_what_the_host_reads() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (host, turns, identities) = identity_first_host(&temp, &launch_mob, &["desk"]).await;
    let app = console_of(&host, false);
    let desk = crate::identity_first::AgentIdentity::parse("desk").expect("an agent's name");
    let on_the_console = || async {
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await
    };

    for (when, registered) in [
        ("before any respawn", "rt:desk:0"),
        ("after a respawn under a held turn", "rt:desk:1"),
        ("after a respawn at rest", "rt:desk:2"),
    ] {
        if registered == "rt:desk:1" {
            turns.hold();
            let turn = turn_of(&host.mob_handle(), "desk");
            turns.until_held(1).await;
            let busy = stood(&host, &launch_mob, "busy").await;
            assert_eq!(
                on_the_console().await,
                busy,
                "while the agent's turn is held"
            );
            tokio::time::timeout(Duration::from_secs(30), identities.respawn_tracked(&desk))
                .await
                .expect("the respawn returns while the model still holds")
                .expect("the respawn under a held turn");
            ended(turn).await;
            turns.let_go();
        }
        if registered == "rt:desk:2" {
            identities
                .respawn_tracked(&desk)
                .await
                .expect("the respawn at rest");
        }
        assert_eq!(
            registered_id_of(&identities, &desk).await.as_deref(),
            Some(registered),
            "{when}"
        );
        let (of_the_host, read_on_the_console) = on_both_doors(&host, &app, &launch_mob).await;
        assert_eq!(roster_ids(&host).await, ["desk"], "{when}");
        assert_eq!(
            listed_on_the_console(&app, &launch_mob).await,
            ["desk"],
            "{when}: the Console lists the roster's one entry"
        );
        assert!(
            of_the_host["counts"].is_object(),
            "{when}: the mob's actor answered the host: {of_the_host}"
        );
        assert_eq!(
            read_on_the_console, of_the_host,
            "{when}: the Console reads what the host reads"
        );
    }
    drop(app);
    shut_down(&host, &[]).await;
}

/// A member seated through the mob's own handle under a generated runtime
/// id is shown to nobody on the Console, and no member method of the
/// gateway ends it. Two such ids: `rt:ghost:3`, of an agent the identity
/// runtime does not know, and `rt:desk:99`, of the agent `desk`, whose
/// registered id is `rt:desk:0`.
///
/// - The mob's handle seats the member: the roster holds it beside `desk`.
///   Only the handle does: the gateway's own creation of a member refuses
///   such an id, and so do an agent's own mob tools (rowed in the gateway
///   target, on the launch mob and on a mob the agent created).
/// - The Console's member list holds `desk` alone, and the Console answers
///   the mob's standing with the withheld answer, on a Console without
///   access rules, while the host reads its own verdict.
/// - `meta/retire_member` refuses the member under its id, on the Console
///   and on the stdio door alike (`stale_identity_runtime_binding`, naming
///   the agent's registered id or none), and under the encoded roster id
///   (`-32602`). The entry stands, and the Console still withholds.
/// - Retired through the mob's handle, the entry is gone, and the Console
///   reads what the host reads again.
///
/// The row does not try `meta/mobs/lifecycle`.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_under_a_generated_id_is_shown_to_nobody_and_no_member_method_ends_it() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (host, _turns, identities) = identity_first_host(&temp, &launch_mob, &["desk"]).await;
    let app = console_of(&host, false);
    let desk = crate::identity_first::AgentIdentity::parse("desk").expect("an agent's name");
    assert_eq!(
        registered_id_of(&identities, &desk).await.as_deref(),
        Some("rt:desk:0"),
        "the fixture of this row is an agent registered under its first generation"
    );
    let on_the_console = || async {
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await
    };
    let (at_rest, read_at_rest) = on_both_doors(&host, &app, &launch_mob).await;
    assert_eq!(read_at_rest, at_rest, "before any such member");

    for (name, registered) in [
        ("rt:ghost:3", Value::Null),
        ("rt:desk:99", json!("rt:desk:0")),
    ] {
        let roster_id = crate::member_comms_id::mob_member_id_str(name).into_owned();
        Box::pin(
            host.mob_handle()
                .spawn_spec(SpawnMemberSpec::new("worker", roster_id.as_str())),
        )
        .await
        .expect("the mob's handle seats a member under a generated id");
        assert_eq!(
            roster_ids(&host).await,
            ["desk", roster_id.as_str()],
            "{name}: the roster holds the member"
        );
        let shown_to_nobody = || async {
            assert_eq!(
                listed_on_the_console(&app, &launch_mob).await,
                ["desk"],
                "{name}: the Console's member list leaves the entry out"
            );
            let of_the_host =
                result(&host, "meta/mobs/standing", json!({"mob_id": launch_mob})).await;
            assert!(
                of_the_host["counts"].is_object()
                    && of_the_host["causes"] != json!(["members_not_visible"]),
                "{name}: the host reads its own verdict: {of_the_host}"
            );
            assert_eq!(
                on_the_console().await,
                withheld(&launch_mob),
                "{name}: the Console withholds the standing from its caller"
            );
        };
        shown_to_nobody().await;

        let names_the_member = json!({"mob_id": launch_mob, "member_id": name});
        for refused in [
            console_refusal(&app, "meta/retire_member", names_the_member.clone()).await,
            refusal(&host, "meta/retire_member", json!({"member_id": name})).await,
        ] {
            assert_eq!(
                (
                    &refused["data"]["kind"],
                    &refused["data"]["live_runtime_member_id"],
                    &refused["data"]["registered_runtime_member_id"],
                ),
                (
                    &json!("stale_identity_runtime_binding"),
                    &json!(name),
                    &registered
                ),
                "{name}: a retire under the id is refused as a stale binding: {refused}"
            );
        }
        let names_the_roster_id = json!({"mob_id": launch_mob, "member_id": roster_id});
        for refused in [
            console_refusal(&app, "meta/retire_member", names_the_roster_id.clone()).await,
            refusal(&host, "meta/retire_member", json!({"member_id": roster_id})).await,
        ] {
            assert_eq!(
                refused["code"],
                json!(-32602),
                "{name}: a retire under the encoded roster id is refused: {refused}"
            );
        }
        assert_eq!(
            roster_ids(&host).await,
            ["desk", roster_id.as_str()],
            "{name}: the entry stands after the refused retires"
        );
        shown_to_nobody().await;

        host.mob_handle()
            .retire(crate::member_comms_id::mob_member_id(name))
            .await
            .expect("the mob's handle retires the member");
        tokio::time::timeout(Duration::from_secs(30), async {
            while roster_ids(&host).await != ["desk"] {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{name}: the entry leaves the roster"));
        let (of_the_host, read_again) = on_both_doors(&host, &app, &launch_mob).await;
        assert!(
            of_the_host["counts"].is_object(),
            "{name}: the mob's actor answered the host: {of_the_host}"
        );
        assert_eq!(
            read_again, of_the_host,
            "{name}: the Console reads what the host reads again"
        );
    }
    drop(app);
    shut_down(&host, &[]).await;
}

/// The names of `meta/capabilities.feature_capabilities` and `methods` in
/// an answer.
fn announced(capabilities: &Value) -> (Vec<String>, Vec<String>) {
    let names = |member: &str| -> Vec<String> {
        capabilities[member]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    (names("feature_capabilities"), names("methods"))
}

/// A gateway that serves the methods says so: `meta/capabilities` names
/// the feature `hosted_mobs` and lists the seven methods, on the stdio
/// dispatch and on the console; a read-only console lists the reads alone
/// and still names the feature. With the family it names `mob_standing`,
/// once, on every door that lists `meta/mobs/standing`. A host whose launch declared its mob to no
/// mob set serves none of them and announces nothing of them.
#[tokio::test]
async fn a_gateway_that_serves_the_methods_announces_them() {
    const METHODS: [&str; 7] = [
        "meta/mobs/create",
        "meta/mobs/destroy",
        "meta/mobs/get",
        "meta/mobs/lifecycle",
        "meta/mobs/list",
        "meta/mobs/redefine",
        "meta/mobs/standing",
    ];
    let names_the_standing_once = |features: &[String]| {
        features
            .iter()
            .filter(|name| name.as_str() == "mob_standing")
            .count()
            == 1
    };
    let temp = tempfile::tempdir().expect("tempdir");
    let host = host(&temp, &id("m")).await;

    let (features, methods) = announced(&result(&host, "meta/capabilities", json!({})).await);
    assert_eq!(
        features
            .iter()
            .filter(|name| name.as_str() == "hosted_mobs")
            .count(),
        1,
        "the stdio dispatch names the feature once: {features:?}"
    );
    assert!(
        names_the_standing_once(&features),
        "the stdio dispatch names `mob_standing` once: {features:?}"
    );
    for method in METHODS {
        assert!(
            methods.iter().any(|listed| listed == method),
            "the stdio dispatch lists {method}"
        );
    }

    let app = console_of(&host, false);
    let (features, methods) =
        announced(&console_result(&app, "meta/capabilities", json!({})).await);
    assert!(
        features.iter().any(|name| name == "hosted_mobs"),
        "the console names the feature: {features:?}"
    );
    assert!(
        names_the_standing_once(&features),
        "the console names `mob_standing` once: {features:?}"
    );
    for method in METHODS {
        assert!(
            methods.iter().any(|listed| listed == method),
            "the console lists {method}"
        );
    }
    drop(app);

    let read_only = console_of(&host, true);
    let (features, methods) =
        announced(&console_result(&read_only, "meta/capabilities", json!({})).await);
    assert!(features.iter().any(|name| name == "hosted_mobs"));
    assert!(
        names_the_standing_once(&features),
        "a read-only console names `mob_standing` once: {features:?}"
    );
    let listed_of_the_family: Vec<&str> = methods
        .iter()
        .map(String::as_str)
        .filter(|method| method.starts_with("meta/mobs/"))
        .collect();
    assert_eq!(
        listed_of_the_family,
        vec!["meta/mobs/get", "meta/mobs/list", "meta/mobs/standing"],
        "a read-only console lists the reads alone"
    );
    drop(read_only);
    shut_down(&host, &[]).await;

    let undeclared = UnifiedRuntime::builder()
        .definition(definition(&id("u")))
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
        .build()
        .await
        .expect("runtime builds");
    let (features, methods) = announced(&result(&undeclared, "meta/capabilities", json!({})).await);
    assert!(
        !features
            .iter()
            .any(|name| name == "hosted_mobs" || name == "mob_standing"),
        "a host that serves none of the methods names no feature: {features:?}"
    );
    assert!(
        !methods
            .iter()
            .any(|method| method.starts_with("meta/mobs/")),
        "and lists none of them: {methods:?}"
    );
    let _ = tokio::time::timeout(Duration::from_secs(30), undeclared.shutdown()).await;
}

/// [`config`] with a second profile, `reviewer`.
fn config_with_a_reviewer(mob_id: &str) -> String {
    format!(
        "{}\n[profiles.reviewer]\nmodel = \"gpt-5.5\"\n\n[profiles.reviewer.tools]\ncomms = true\n",
        config(mob_id)
    )
}

/// How many profiles the definition of the mob `mob_id` has, as the mob set
/// serves the mob now.
async fn profiles_of(host: &UnifiedRuntime, mob_id: &str) -> usize {
    set_of(host)
        .handle_for(&MobId::from(mob_id))
        .await
        .expect("the mob set serves the mob")
        .definition()
        .profiles
        .len()
}

fn redefines(mob_id: &str, mob_config: String, expected_revision: u64) -> Value {
    json!({"mob_id": mob_id, "mob_config": mob_config, "expected_revision": expected_revision})
}

/// `redefine` replaces the definition of a stopped mob the host created, on
/// the revision `get` reads: the answer is the mob's entry, still stopped
/// and at the next revision, and the receipt of the commit. The mob set
/// serves the mob with the new definition, the mob resumes with it, and the
/// launch mob is as it was. The console serves the method too.
#[tokio::test]
async fn redefine_replaces_a_stopped_mobs_definition_and_leaves_it_stopped() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(got(&host, &second).await["revision"], json!(1));
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;

    let redefined = result(
        &host,
        "meta/mobs/redefine",
        redefines(&second, config_with_a_reviewer(&second), 1),
    )
    .await;
    assert_eq!(
        redefined["mob"],
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 2,
        }),
        "the redefined mob is loaded again, stopped, at the next revision"
    );
    let receipt = &redefined["receipt"];
    assert_eq!(
        members(receipt),
        vec![
            "committed_revision",
            "declared_fields",
            "event_cursor",
            "mob_id",
            "previous_revision",
            "projection_revision",
        ],
        "{receipt}"
    );
    assert_eq!(receipt["mob_id"], json!(second), "{receipt}");
    assert_eq!(receipt["previous_revision"], json!(1), "{receipt}");
    assert_eq!(receipt["committed_revision"], json!(2), "{receipt}");
    assert!(
        receipt["projection_revision"].is_u64() && receipt["event_cursor"].is_u64(),
        "{receipt}"
    );
    assert!(
        receipt["declared_fields"]
            .as_array()
            .is_some_and(|fields| fields.iter().any(|field| field
                .as_str()
                .is_some_and(|field| field.contains("profiles")))),
        "the receipt names what the new definition changed: {receipt}"
    );
    assert_eq!(got(&host, &second).await, redefined["mob"]);
    assert_eq!(profiles_of(&host, &second).await, 2);

    let launch = got(&host, &launch_mob).await;
    assert_eq!(launch["state"], json!("running"), "{launch}");
    assert_eq!(launch["revision"], json!(1), "{launch}");

    let resumed = result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "resume"}),
    )
    .await;
    assert_eq!(resumed["mob"]["state"], json!("running"), "{resumed}");
    assert_eq!(resumed["mob"]["revision"], json!(2), "{resumed}");
    assert_eq!(profiles_of(&host, &second).await, 2);

    let app = console_of(&host, false);
    console_result(
        &app,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let back = console_result(
        &app,
        "meta/mobs/redefine",
        redefines(&second, config(&second), 2),
    )
    .await;
    assert_eq!(back["mob"]["state"], json!("stopped"), "{back}");
    assert_eq!(back["mob"]["revision"], json!(3), "{back}");
    assert_eq!(back["receipt"]["previous_revision"], json!(2), "{back}");
    assert_eq!(profiles_of(&host, &second).await, 1);
    drop(app);
    shut_down(&host, &[&second]).await;
}

/// What `redefine` refuses, and that a refusal changes nothing: a mob that
/// is not stopped and the launch mob under the family's code; a revision
/// the mob is not at, a definition the mob has already and a definition
/// that names another mob with the refusal a launch answers for a
/// definition update it declared; a definition that does not parse and a
/// request without a revision as invalid params; an id the host does not
/// have as on every method of the family.
#[tokio::test]
async fn redefine_refuses_what_it_cannot_replace_and_changes_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    let running = refusal(
        &host,
        "meta/mobs/redefine",
        redefines(&second, config_with_a_reviewer(&second), 1),
    )
    .await;
    assert_eq!(running["code"], json!(REFUSED), "{running}");
    assert_eq!(running["data"]["kind"], json!("mob_not_stopped"));
    assert_eq!(running["data"]["mob_id"], json!(second), "{running}");
    assert_eq!(running["data"]["retryable"], json!(false), "{running}");
    // The mob's phase is judged before the revision: a request that is
    // stale too is told that the mob is not stopped.
    let running_and_stale = refusal(
        &host,
        "meta/mobs/redefine",
        redefines(&second, config_with_a_reviewer(&second), 7),
    )
    .await;
    assert_eq!(
        running_and_stale["data"]["kind"],
        json!("mob_not_stopped"),
        "{running_and_stale}"
    );

    let own = refusal(
        &host,
        "meta/mobs/redefine",
        redefines(&launch_mob, config_with_a_reviewer(&launch_mob), 1),
    )
    .await;
    assert_eq!(own["code"], json!(REFUSED), "{own}");
    assert_eq!(own["data"]["kind"], json!("default_mob"), "{own}");
    assert_eq!(own["data"]["mob_id"], json!(launch_mob), "{own}");

    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let declared_update_refused = json!(crate::STORAGE_RESOLUTION_CODE);
    for (what, params, says) in [
        (
            "a revision the mob is not at",
            redefines(&second, config_with_a_reviewer(&second), 7),
            "is at revision 1, not the expected revision 7",
        ),
        (
            // The revision is judged before the definition.
            "a revision the mob is not at, with the definition the mob has",
            redefines(&second, config(&second), 7),
            "is at revision 1, not the expected revision 7",
        ),
        (
            "the definition the mob has",
            redefines(&second, config(&second), 1),
            "already matches",
        ),
        (
            "a definition that names another mob",
            redefines(&second, config(&id("x")), 1),
            "the definition it carries names",
        ),
    ] {
        let error = refusal(&host, "meta/mobs/redefine", params).await;
        assert_eq!(error["code"], declared_update_refused, "{what}: {error}");
        let message = error["message"].as_str().expect("a message");
        assert!(
            message.starts_with("declared mob spec update refused: ") && message.contains(says),
            "{what}: {error}"
        );
    }
    for (what, params) in [
        (
            "a definition that does not parse",
            redefines(&second, "[mob".to_string(), 1),
        ),
        (
            "no revision",
            json!({"mob_id": second, "mob_config": config_with_a_reviewer(&second)}),
        ),
    ] {
        let error = refusal(&host, "meta/mobs/redefine", params).await;
        assert_eq!(error["code"], json!(-32602), "{what}: {error}");
    }
    let unknown = id("n");
    let error = refusal(
        &host,
        "meta/mobs/redefine",
        redefines(&unknown, config(&unknown), 1),
    )
    .await;
    assert!(
        is_not_a_mob_of_the_host(&error, &unknown, &launch_mob),
        "{error}"
    );

    assert_eq!(
        got(&host, &second).await,
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 1,
        }),
        "no refusal changed the mob"
    );
    assert_eq!(profiles_of(&host, &second).await, 1);
    assert_eq!(got(&host, &launch_mob).await["revision"], json!(1));
    shut_down(&host, &[&second]).await;
}

/// A mob that lives in memory has no store the host could load it from
/// again, so its definition is not replaced: `redefine` answers the refusal
/// of a declared definition update, and the mob stays loaded and stopped.
#[tokio::test]
async fn redefine_of_a_mob_that_lives_in_memory_is_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;

    let error = refusal(
        &host,
        "meta/mobs/redefine",
        redefines(&second, config_with_a_reviewer(&second), 1),
    )
    .await;
    assert_eq!(
        error["code"],
        json!(crate::STORAGE_RESOLUTION_CODE),
        "{error}"
    );
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.starts_with("declared mob spec update refused: ")
            && message.contains("no store this host can load it from again"),
        "{error}"
    );
    let kept = got(&host, &second).await;
    assert_eq!(kept["state"], json!("stopped"), "{kept}");
    assert_eq!(kept["revision"], json!(1), "{kept}");
    assert_eq!(profiles_of(&host, &second).await, 1);
    shut_down(&host, &[&second]).await;
}

/// A stopped mob that still holds something (here a foreground owner's
/// lease) does not close for its unload: `redefine` is refused under the
/// family's code as a request that can be repeated, the mob stays loaded
/// and stopped with its definition, and the same request succeeds once the
/// lease is released.
#[tokio::test]
async fn redefine_of_a_stopped_mob_that_still_holds_work_can_be_repeated() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let lease = set_of(&host)
        .handle_for(&MobId::from(second.as_str()))
        .await
        .expect("the mob set serves the mob")
        .acquire_owner()
        .expect("an owner's lease on the stopped mob");

    let request = redefines(&second, config_with_a_reviewer(&second), 1);
    let busy = refusal(&host, "meta/mobs/redefine", request.clone()).await;
    assert_eq!(busy["code"], json!(REFUSED), "{busy}");
    assert_eq!(busy["data"]["kind"], json!("mob_busy"), "{busy}");
    assert_eq!(busy["data"]["mob_id"], json!(second), "{busy}");
    assert_eq!(busy["data"]["retryable"], json!(true), "{busy}");
    assert_eq!(
        busy["data"]["detail"],
        json!(format!(
            "'{second}' is stopped and does not close for a new definition; held: owner"
        )),
        "the detail ends with one closed word for each thing held: {busy}"
    );
    let kept = got(&host, &second).await;
    assert_eq!(kept["state"], json!("stopped"), "{kept}");
    assert_eq!(kept["revision"], json!(1), "{kept}");
    assert_eq!(profiles_of(&host, &second).await, 1);

    drop(lease);
    let redefined = result(&host, "meta/mobs/redefine", request).await;
    assert_eq!(redefined["mob"]["state"], json!("stopped"), "{redefined}");
    assert_eq!(redefined["mob"]["revision"], json!(2), "{redefined}");
    assert_eq!(profiles_of(&host, &second).await, 2);
    shut_down(&host, &[&second]).await;
}

/// A `redefine` repeated after its commit is answered as the first was: the
/// same receipt, with the fields that commit changed, and the mob's entry
/// at the revision it made. Nothing is committed a second time.
#[tokio::test]
async fn redefine_repeated_after_its_commit_answers_the_same_receipt() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;

    let request = redefines(&second, config_with_a_reviewer(&second), 1);
    let first = result(&host, "meta/mobs/redefine", request.clone()).await;
    assert!(
        first["receipt"]["declared_fields"]
            .as_array()
            .is_some_and(|fields| !fields.is_empty()),
        "the first answer names the fields it changed: {first}"
    );
    let again = result(&host, "meta/mobs/redefine", request).await;
    assert_eq!(
        again["receipt"], first["receipt"],
        "the repeated request is answered the receipt of the commit it made"
    );
    assert_eq!(again["mob"], first["mob"], "{again}");
    assert_eq!(got(&host, &second).await["revision"], json!(2));
    assert_eq!(profiles_of(&host, &second).await, 2);
    shut_down(&host, &[&second]).await;
}

/// A `destroy` destroys the mob it judged and no other. The late destroy
/// here found the mob the host created and is held before its change;
/// meanwhile that mob is destroyed and a member creates a mob of its own
/// under the id. The late destroy is then refused as an id the host does
/// not have, and the member's mob is as it was.
#[tokio::test]
async fn destroy_never_destroys_a_mob_created_under_the_id_after_it_judged_the_mob() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next_destroy_of(&second);
    let late = ask(&host, "meta/mobs/destroy", json!({"mob_id": second}));
    tokio::pin!(late);
    tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            tokio::select! {
                answer = &mut late => {
                    panic!("the late destroy answered before it was held: {answer}")
                }
                () = tokio::time::sleep(Duration::from_millis(5)) => {
                    if hold.reached.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("the late destroy judges the mob and reaches its change");

    result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    let members = member_created_mob(&host, &second).await;
    hold.release.notify_one();
    let answer = tokio::time::timeout(Duration::from_mins(1), late)
        .await
        .expect("the late destroy answers");

    let mut wrong = Vec::new();
    let inventory = set_of(&host)
        .mob_inventory()
        .await
        .expect("the inventory reads");
    if !inventory.managed.iter().any(|(id, _)| id == &members) {
        wrong.push(format!(
            "the member's mob was destroyed by a destroy that judged the host's mob: {answer}"
        ));
    }
    if answer.get("result").is_some()
        || !is_not_a_mob_of_the_host(&answer["error"], &second, &launch_mob)
    {
        wrong.push(format!(
            "the late destroy is not refused as an id the host does not have: {answer}"
        ));
    }
    shut_down(&host, &[&second]).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Drive the request `late` until the change it asks for is held at the
/// handler's seam, after the handler judged its mob.
pub(crate) async fn until_held(
    mut late: std::pin::Pin<&mut impl std::future::Future<Output = Value>>,
    hold: &crate::rpc::mob_hosting::destroy_seam::Hold,
) {
    tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            tokio::select! {
                answer = &mut late => {
                    panic!("the request answered before its change was held: {answer}")
                }
                () = tokio::time::sleep(Duration::from_millis(5)) => {
                    if hold.reached.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                }
            }
        }
    })
    .await
    .expect("the request judges its mob and reaches its change");
}

/// A `destroy` that could not finish is continued by its repeat. Here the
/// mob is destroyed while a reader holds its store open, so the storage
/// cleanup is left owed and the answer is the destroy's own "incomplete".
/// While it is owed no mob is created under the id. Once the reader is
/// gone the repeated destroy answers the destroy's report, and a create
/// under the id succeeds.
#[tokio::test]
async fn destroy_that_could_not_finish_is_continued_by_its_repeat_and_frees_the_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let reader = meerkat_mob::MobStorage::persistent(store_file_of(&temp, &second))
        .expect("a reader of the mob's store");

    let incomplete = refusal(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(incomplete["code"], json!(-32603), "{incomplete}");
    assert!(
        incomplete["message"]
            .as_str()
            .is_some_and(|message| message.contains("storage cleanup outstanding")),
        "the destroy answers what it still owes: {incomplete}"
    );
    let taken = refusal(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert!(
        taken["message"]
            .as_str()
            .is_some_and(|message| message.contains("retry that destroy")),
        "no mob is created under the id while the cleanup is owed: {taken}"
    );

    drop(reader);
    let repeated = result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    assert_eq!(repeated["mob_id"], json!(second), "{repeated}");
    assert!(
        repeated["destroy_report"].is_object(),
        "the repeat answers the destroy's report: {repeated}"
    );
    let created = result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(created["mob"]["state"], json!("running"), "{created}");
    shut_down(&host, &[&second]).await;
}

/// A `redefine` redefines the mob it judged and no other. The late
/// redefine here found the stopped mob the host created and is held before
/// its change; meanwhile that mob is destroyed and a member creates a mob
/// of its own under the id, stopped at the same revision. The late
/// redefine is then refused as an id the host does not have, and the
/// member's mob keeps its definition.
#[tokio::test]
async fn redefine_never_redefines_a_mob_created_under_the_id_after_it_judged_the_mob() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;

    let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("redefine", &second);
    let late = ask(
        &host,
        "meta/mobs/redefine",
        redefines(&second, config_with_a_reviewer(&second), 1),
    );
    tokio::pin!(late);
    until_held(late.as_mut(), &hold).await;

    result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    let members = member_created_mob(&host, &second).await;
    set_of(&host)
        .mob_stop(&members)
        .await
        .expect("the member's mob is stopped");
    hold.release.notify_one();
    let answer = tokio::time::timeout(Duration::from_mins(1), late)
        .await
        .expect("the late redefine answers");

    let mut wrong = Vec::new();
    let profiles = set_of(&host)
        .handle_for(&members)
        .await
        .expect("the member's mob is served")
        .definition()
        .profiles
        .len();
    if profiles != 1 {
        wrong.push(format!(
            "the member's mob was redefined by a redefine that judged the host's mob: it has \
             {profiles} profiles: {answer}"
        ));
    }
    if answer.get("result").is_some()
        || !is_not_a_mob_of_the_host(&answer["error"], &second, &launch_mob)
    {
        wrong.push(format!(
            "the late redefine is not refused as an id the host does not have: {answer}"
        ));
    }
    shut_down(&host, &[&second]).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A `lifecycle` stops the mob it judged and no other. The late stop here
/// found the mob the host created and is held before its change; meanwhile
/// that mob is destroyed and a member creates a mob of its own under the
/// id. The late stop is then answered an error, and the member's mob runs
/// on.
#[tokio::test]
async fn lifecycle_never_stops_a_mob_created_under_the_id_after_it_judged_the_mob() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;

    let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("lifecycle", &second);
    let late = ask(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    );
    tokio::pin!(late);
    until_held(late.as_mut(), &hold).await;

    result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    let members = member_created_mob(&host, &second).await;
    hold.release.notify_one();
    let answer = tokio::time::timeout(Duration::from_mins(1), late)
        .await
        .expect("the late stop answers");

    let phase = set_of(&host)
        .mob_status(&members)
        .await
        .expect("the member's mob is served");
    shut_down(&host, &[&second]).await;
    assert_eq!(
        phase,
        meerkat_mob::MobState::Running,
        "the member's mob was not stopped by a stop that judged the host's mob: {answer}"
    );
    assert!(
        answer.get("result").is_none() && answer.get("error").is_some(),
        "the late stop is answered an error: {answer}"
    );
}
/// The store file of the mob `mob_id` that a [`stored_host`] over `temp`
/// created.
fn store_file_of(temp: &tempfile::TempDir, mob_id: &str) -> std::path::PathBuf {
    fn walk(dir: &std::path::Path, mob_id: &str, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, mob_id, found);
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(mob_id) && name.ends_with(".db"))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(temp.path(), mob_id, &mut found);
    assert_eq!(found.len(), 1, "one store file of {mob_id}: {found:?}");
    found.remove(0)
}

/// End a [`stored_host`] as a process ends: the runtime stops its launch
/// mob, stands the mobs of its set down and releases their root, so that a
/// host can start again over the same state. The row holds nothing of the
/// host's mob set while it ends.
pub(crate) async fn end(host: UnifiedRuntime) {
    let report = tokio::time::timeout(Duration::from_mins(1), host.shutdown())
        .await
        .expect("the runtime shuts down");
    assert!(
        matches!(
            report.child_mob_stand_down,
            crate::child_mob_storage::ChildMobStandDownOutcome::Released { .. }
        ),
        "the host released the root of the mobs it created: {:?}",
        report.child_mob_stand_down
    );
    drop(host);
}

/// A host that starts again over the same state has the mobs it created
/// before: a second mob that was stopped is listed and read `stopped` at
/// its revision, with the host as its creator, and resumes.
#[tokio::test]
async fn a_host_that_starts_again_has_the_mobs_it_created_as_they_were() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let second = id("s");
    {
        let host = stored_host(&temp, &launch_mob).await;
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(&second)}),
        )
        .await;
        result(
            &host,
            "meta/mobs/lifecycle",
            json!({"mob_id": second, "action": "stop"}),
        )
        .await;
        result(
            &host,
            "meta/mobs/redefine",
            redefines(&second, config_with_a_reviewer(&second), 1),
        )
        .await;
        end(host).await;
    }

    let host = stored_host(&temp, &launch_mob).await;
    // A host reads the stores of the mobs it has not loaded after its
    // start, in a task of its own: the list names who created the second
    // mob once that read came by.
    let read_by = tokio::time::Instant::now() + Duration::from_secs(30);
    while listed(&host)
        .await
        .iter()
        .any(|mob| mob.get("provenance").is_none())
    {
        assert!(
            tokio::time::Instant::now() < read_by,
            "the host that started again read the stores of its mobs: {:?}",
            listed(&host).await
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        listed(&host).await,
        vec![
            json!({"mob_id": launch_mob, "default": true, "state": "running", "provenance": "host"}),
            json!({"mob_id": second, "default": false, "state": "stopped", "provenance": "host"}),
        ],
        "the host that started again lists both mobs as they were"
    );
    assert_eq!(
        got(&host, &second).await,
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 2,
        })
    );
    assert_eq!(profiles_of(&host, &second).await, 2);
    let resumed = result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "resume"}),
    )
    .await;
    assert_eq!(resumed["mob"]["state"], json!("running"), "{resumed}");
    end(host).await;
}

/// A `get` names one mob, and a mob the host created that is not loaded is
/// loaded for it as its store has it: a stopped mob loads stopped, with the
/// revision of its definition, and nothing of it is started. A `list` loads
/// nothing, and neither does a `get` of a mob one of the host's agents
/// created or of an id no mob has.
#[tokio::test]
async fn get_loads_a_stopped_mob_of_the_host_that_is_not_loaded_and_a_list_loads_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let members_mob = member_created_mob(&host, &id("c")).await;
    let second_id = MobId::from(second.as_str());
    let set = set_of(&host);
    let loaded = || async {
        let mut loaded: Vec<MobId> = set
            .mob_inventory()
            .await
            .expect("the inventory reads")
            .managed
            .into_iter()
            .map(|(mob_id, _)| mob_id)
            .collect();
        loaded.sort();
        loaded
    };

    set.unload_idle_mobs_for_tests().await;
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory.dormant.contains(&second_id) && inventory.dormant_stopped.contains(&second_id),
        "the fixture of this row is a stopped mob that is not loaded and whose stop the \
         records keep: {inventory:?}"
    );
    assert!(
        inventory.dormant.contains(&members_mob),
        "the fixture of this row is a member's mob that is not loaded: {inventory:?}"
    );
    let before = loaded().await;

    // A list loads nothing.
    let mobs = listed(&host).await;
    assert!(
        mobs.iter().any(|mob| mob["mob_id"] == json!(second)),
        "the list names the mob that is not loaded: {mobs:?}"
    );
    assert_eq!(loaded().await, before, "a list loads nothing");

    // A mob one of the host's agents created is answered from the records,
    // and an id no mob has is refused: nothing is loaded for either.
    let members_entry = got(&host, members_mob.as_str()).await;
    assert_eq!(
        members_entry["provenance"],
        json!("member"),
        "{members_entry}"
    );
    assert!(
        members_entry.get("revision").is_none(),
        "a mob a member created is not loaded for a get: {members_entry}"
    );
    let nobody = id("n");
    let error = refusal(&host, "meta/mobs/get", json!({"mob_id": nobody})).await;
    assert!(
        is_not_a_mob_of_the_host(&error, &nobody, &launch_mob),
        "{error}"
    );
    assert_eq!(
        loaded().await,
        before,
        "a get of a member's mob and of an id no mob has loads nothing"
    );

    // The host's own mob is loaded for the get that names it, stopped.
    assert_eq!(
        got(&host, &second).await,
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 1,
        }),
        "a get answers the mob the host created with its phase and its revision"
    );
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    let phase = inventory
        .managed
        .iter()
        .find(|(mob_id, _)| mob_id == &second_id)
        .map(|(_, observation)| observation.phase);
    assert_eq!(
        phase,
        Some(meerkat_mob::MobState::Stopped),
        "the get loaded the mob, and loaded it stopped: {inventory:?}"
    );
    let mut with_the_second = before.clone();
    with_the_second.push(second_id.clone());
    with_the_second.sort();
    assert_eq!(loaded().await, with_the_second, "and loaded no other mob");

    // The list after it loads nothing either, and reads the mob as stopped.
    let mobs = listed(&host).await;
    let entry = mobs
        .iter()
        .find(|mob| mob["mob_id"] == json!(second))
        .expect("the list names the mob");
    assert_eq!(entry["state"], json!("stopped"), "{entry}");
    assert_eq!(loaded().await, with_the_second, "a list loads nothing");
    shut_down(&host, &[&second, members_mob.as_str()]).await;
}

/// A `get` in the stretch after a start, before the host's own read of the
/// stores it has not loaded has come by, reads who created the mob it
/// names from that mob's store and decides by it: a mob the host created is
/// loaded for the `get`, as its store has it, and a mob one of the host's
/// agents created is not. The row holds the host's own read at the first of
/// the two stores it reaches (the test seam of the store's reads), so no
/// creation of the two is in the host's records when the `get`s are asked.
#[tokio::test]
async fn a_get_before_the_hosts_own_read_of_a_store_reads_who_created_the_mob_and_loads_the_hosts_own()
 {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let second = id("s");
    let members_mob = {
        let host = stored_host(&temp, &launch_mob).await;
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(&second)}),
        )
        .await;
        result(
            &host,
            "meta/mobs/lifecycle",
            json!({"mob_id": second, "action": "stop"}),
        )
        .await;
        let members_mob = member_created_mob(&host, &id("c")).await;
        end(host).await;
        members_mob
    };
    let second_id = MobId::from(second.as_str());

    // The host that starts again reads the stores of the mobs it has not
    // loaded in a task of its own. That read is held at the first of the
    // two stores it opens; the park of the other is taken away, so nothing
    // else of this row waits at it.
    let mut at_the_second =
        meerkat_mob::park_next_store_read_for_test(&store_file_of(&temp, &second));
    let mut at_the_members =
        meerkat_mob::park_next_store_read_for_test(&store_file_of(&temp, members_mob.as_str()));
    let host = stored_host(&temp, &launch_mob).await;
    let reached_the_second = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            _ = at_the_second.opened() => true,
            _ = at_the_members.opened() => false,
        }
    })
    .await
    .expect("the host's own read reaches one of the two stores and is held there");
    let held = if reached_the_second {
        drop(at_the_members);
        at_the_second
    } else {
        drop(at_the_second);
        at_the_members
    };
    let set = set_of(&host);
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory.dormant.contains(&second_id) && inventory.dormant.contains(&members_mob),
        "the fixture of this row is two mobs that are not loaded: {inventory:?}"
    );
    assert!(
        !inventory.dormant_creation.contains_key(&second_id)
            && !inventory.dormant_creation.contains_key(&members_mob),
        "the fixture of this row is the stretch in which the host's records say of neither \
         mob who created it: {inventory:?}"
    );

    // A mob one of the host's agents created: read from its store, not loaded.
    let members_entry = got(&host, members_mob.as_str()).await;
    assert_eq!(
        members_entry["provenance"],
        json!("member"),
        "{members_entry}"
    );
    assert!(
        members_entry.get("revision").is_none(),
        "a mob a member created is not loaded for a get: {members_entry}"
    );
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory.dormant.contains(&members_mob)
            && !inventory
                .managed
                .iter()
                .any(|(mob_id, _)| mob_id == &members_mob),
        "the member's mob stays not loaded: {inventory:?}"
    );

    // The mob the host created: read from its store, then loaded, stopped.
    assert_eq!(
        got(&host, &second).await,
        json!({
            "mob_id": second,
            "default": false,
            "state": "stopped",
            "provenance": "host",
            "revision": 1,
        }),
        "a get in that stretch loads the mob the host created"
    );
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory
            .managed
            .iter()
            .any(|(mob_id, _)| mob_id == &second_id),
        "the get loaded the host's own mob: {inventory:?}"
    );

    // The host's own read goes on.
    drop(held);
    shut_down(&host, &[&second, members_mob.as_str()]).await;
}

/// A `get` judges its request's own parameters before it reads a store: a
/// request that names a mob of the host that is not loaded and carries a
/// member the method does not take is refused as invalid params, and the
/// mob stays not loaded. The same request without that member loads it.
#[tokio::test]
async fn a_get_refused_for_its_parameters_loads_nothing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let second_id = MobId::from(second.as_str());
    let set = set_of(&host);
    let is_loaded = || async {
        set.mob_inventory()
            .await
            .expect("the inventory reads")
            .managed
            .iter()
            .any(|(mob_id, _)| mob_id == &second_id)
    };
    set.unload_idle_mobs_for_tests().await;
    assert!(
        !is_loaded().await,
        "the fixture of this row is a mob of the host that is not loaded"
    );

    let error = refusal(
        &host,
        "meta/mobs/get",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    assert_eq!(error["code"], json!(-32602), "{error}");
    assert!(
        !is_loaded().await,
        "a get refused for its parameters loads nothing"
    );

    assert_eq!(got(&host, &second).await["revision"], json!(1));
    assert!(is_loaded().await, "the same get without that member loads");
    shut_down(&host, &[&second]).await;
}

/// A `get` whose load fails answers what the mob set's records hold after
/// it: a store that cannot be opened is kept quarantined, and the entry
/// says so with the mob set's row of the quarantine, without a revision.
#[tokio::test]
async fn a_get_whose_load_meets_a_store_that_cannot_be_opened_answers_the_quarantined_entry() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;
    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    result(
        &host,
        "meta/mobs/lifecycle",
        json!({"mob_id": second, "action": "stop"}),
    )
    .await;
    let second_id = MobId::from(second.as_str());
    let set = set_of(&host);
    set.unload_idle_mobs_for_tests().await;
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        inventory.dormant.contains(&second_id),
        "the fixture of this row is a mob of the host that is not loaded: {inventory:?}"
    );

    // The store of the mob that is not loaded is damaged under the running
    // host: the load the get asks for cannot open it.
    let store = store_file_of(&temp, &second);
    std::fs::write(&store, b"this is not a mob store").expect("damage the second mob's store");
    let entry = got(&host, &second).await;
    assert_eq!(entry["state"], json!("quarantined"), "{entry}");
    assert!(
        entry["quarantine"].is_object(),
        "the entry carries the mob set's row of the quarantine: {entry}"
    );
    assert!(entry.get("revision").is_none(), "{entry}");
    let inventory = set.mob_inventory().await.expect("the inventory reads");
    assert!(
        !inventory
            .managed
            .iter()
            .any(|(mob_id, _)| mob_id == &second_id),
        "the mob whose load failed is not loaded: {inventory:?}"
    );
    shut_down(&host, &[]).await;
}

/// PIN of what holds today, not of the wanted end: a mob whose store cannot
/// be opened when the host starts again is kept quarantined. It is listed
/// and read as `quarantined` with the mob set's row of the quarantine; a
/// stop, a redefinition and a destroy of it answer the mob set's refusal of
/// a quarantined mob, and so does a create under its id: the id stays taken
/// until the store is repaired. The other mobs of the host are served.
#[tokio::test]
async fn a_mob_whose_store_cannot_be_opened_is_quarantined_and_keeps_its_id() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let second = id("s");
    {
        let host = stored_host(&temp, &launch_mob).await;
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(&second)}),
        )
        .await;
        end(host).await;
    }
    let store = store_file_of(&temp, &second);
    std::fs::write(&store, b"this is not a mob store").expect("damage the second mob's store");

    let host = stored_host(&temp, &launch_mob).await;
    let read = got(&host, &second).await;
    assert_eq!(read["state"], json!("quarantined"), "{read}");
    assert_eq!(read["default"], json!(false), "{read}");
    assert!(read["quarantine"]["class"].is_string(), "{read}");
    assert!(
        read.get("provenance").is_none() && read.get("revision").is_none(),
        "nothing of a store that cannot be opened is read: {read}"
    );
    let mobs = listed(&host).await;
    assert_eq!(mobs.len(), 2, "{mobs:?}");
    assert_eq!(mobs[0]["mob_id"], json!(launch_mob));
    assert_eq!(mobs[0]["state"], json!("running"));
    assert_eq!(mobs[1], read, "the list and the read agree");

    for (method, params) in [
        (
            "meta/mobs/lifecycle",
            json!({"mob_id": second, "action": "stop"}),
        ),
        (
            "meta/mobs/redefine",
            redefines(&second, config_with_a_reviewer(&second), 1),
        ),
        ("meta/mobs/destroy", json!({"mob_id": second})),
    ] {
        let error = refusal(&host, method, params).await;
        assert_eq!(
            error["data"]["kind"],
            json!("mob_quarantined"),
            "{method}: {error}"
        );
    }
    let taken = refusal(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    assert_eq!(taken["data"]["kind"], json!("mob_quarantined"), "{taken}");
    assert_eq!(taken["data"]["mob_id"], json!(second), "{taken}");
    assert_eq!(
        got(&host, &second).await["state"],
        json!("quarantined"),
        "the store is kept as found"
    );
    shut_down(&host, &[]).await;
}

/// What the storage doctor's census of the mobs a host created reports for
/// the state directory `temp`: each finding's path and message.
async fn host_created_census(temp: &tempfile::TempDir) -> Vec<(std::path::PathBuf, String)> {
    let scope =
        meerkat_core::storage_diagnostics::DiagnoseScope::new(vec![temp.path().to_path_buf()]);
    crate::storage_doctor::diagnose_state_dir(&scope)
        .await
        .findings
        .into_iter()
        .filter(|finding| finding.code == "host-created-mobs")
        .map(|finding| {
            (
                finding.path.expect("a census finding names its path"),
                finding.message,
            )
        })
        .collect()
}

/// The storage doctor counts the mob `meta/mobs/create` made. Over a host
/// that keeps its mobs in files, read while the host runs: before a create
/// the census counts no mob the host created; after a create through the
/// family it reports that mob's store, by its file, and counts one; a mob
/// one of the host's agents created is a store it reads and does not
/// count; after the destroy it counts none again.
#[tokio::test]
async fn the_storage_doctor_counts_the_mob_a_create_made_and_no_mob_an_agent_created() {
    const TOTAL: &str = "hosted-mob census: ";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = stored_host(&temp, &launch_mob).await;

    let before = host_created_census(&temp).await;
    assert_eq!(before.len(), 1, "{before:#?}");
    assert!(
        before[0].1.starts_with(&format!(
            "{TOTAL}0 mob(s) the host created beside its launch mob in 0 mob store(s)"
        )),
        "a host of one mob has created none beside it: {before:#?}"
    );

    let second = id("s");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    let members = id("c");
    member_created_mob(&host, &members).await;

    let counted = host_created_census(&temp).await;
    assert_eq!(counted.len(), 2, "{counted:#?}");
    assert_eq!(
        counted[0].0,
        store_file_of(&temp, &second),
        "the finding names the store of the mob the create made: {counted:#?}"
    );
    assert!(
        counted[0]
            .1
            .starts_with("this mob store holds a mob the host created beside its launch mob:"),
        "{counted:#?}"
    );
    assert!(
        counted[1].1.starts_with(&format!(
            "{TOTAL}1 mob(s) the host created beside its launch mob in 2 mob store(s)"
        )),
        "the member's mob is read and not counted: {counted:#?}"
    );

    result(&host, "meta/mobs/destroy", json!({"mob_id": second})).await;
    let after = host_created_census(&temp).await;
    assert_eq!(after.len(), 1, "{after:#?}");
    assert!(
        after[0].1.starts_with(&format!(
            "{TOTAL}0 mob(s) the host created beside its launch mob in 1 mob store(s)"
        )),
        "the destroyed mob is counted no more: {after:#?}"
    );
    shut_down(&host, &[&members]).await;
}
