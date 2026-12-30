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

/// The entry of `mob_id` once it reads `quarantined`: the fact a row waits
/// for when the store is judged by a task of the host and not by the row's
/// own request. The bound is a hang guard: a store that is never judged
/// fails the row here, with the entry last read.
async fn got_once_quarantined(host: &UnifiedRuntime, mob_id: &str) -> Value {
    let mut last = Value::Null;
    let judged = tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            last = got(host, mob_id).await;
            if last["state"] == json!("quarantined") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        judged.is_ok(),
        "the host never judged the store of {mob_id}; its entry last read: {last}"
    );
    last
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
    let of_the_host = stood(&host, &second, "idle").await;
    assert_eq!(of_the_host["standing"], json!("idle"), "{of_the_host}");
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
        withheld(&second),
        "the console answers the standing; its caller is no administrator and reads the \
         withheld answer"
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
    let of_the_host = stood(&host, &second, "idle").await;
    assert_eq!(of_the_host["standing"], json!("idle"), "{of_the_host}");
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": second})).await,
        withheld(&second),
        "the standing is a read: a read-only console answers it, to a caller who is no \
         administrator with the withheld answer"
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

/// The answer a caller who is no administrator reads for the loaded mob
/// `mob_id` when the door shows it no member of the mob: the word, the one
/// cause, and nothing else.
fn withheld(mob_id: &str) -> Value {
    json!({"mob_id": mob_id, "standing": "unknown", "causes": ["members_not_visible"]})
}

/// The answer a caller who is no administrator reads for the loaded mob
/// `mob_id` when the door shows it members of the mob: the withheld word
/// of the mob ([`withheld`]) and, beside it, the standing `word` of the
/// `members_read` members it is shown.
fn withheld_beside_the_members_shown(mob_id: &str, word: &str, members_read: u64) -> Value {
    json!({
        "mob_id": mob_id,
        "standing": "unknown",
        "causes": ["members_not_visible"],
        "members_standing": {"standing": word, "members_read": members_read},
    })
}

/// The `result` of the console answer `answered` (its status and bytes),
/// when the answer is a success.
fn result_of(answered: &(axum::http::StatusCode, Vec<u8>)) -> Option<Value> {
    (answered.0 == axum::http::StatusCode::OK)
        .then(|| serde_json::from_slice::<Value>(&answered.1).ok())
        .flatten()
        .map(|answer| answer["result"].clone())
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
/// The caller is no administrator, so it reads the withheld answer for the
/// mob, though it is shown the mob's one member and the host reads `idle`;
/// beside it the caller reads that the one member it is shown was read
/// quiet. The member is seated as the host's own: the rules of this row
/// hold a deny that names another agent, and the roster's record rules
/// that deny out for a member the host seated (a member whose record does
/// not say who seated it is the row
/// `a_member_whose_record_does_not_say_who_seated_it_is_not_counted_loaded_or_not`).
/// Its
/// `meta/capabilities` lists the method and the feature `mob_standing`, and
/// neither `hosted_mobs` nor any of the family's other six methods. A mob
/// the caller may not address is refused as an id no mob has.
#[tokio::test]
async fn a_caller_without_the_admin_grant_reads_the_withheld_standing_of_a_mob_it_may_address() {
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
    seat_as_the_host(host.mob_handle(), "desk").await;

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
        of_the_host,
        json!({"mob_id": launch_mob, "standing": "idle", "counts": zero_counts()}),
        "the host reads the mob idle"
    );
    assert_eq!(
        console_result(&app, "meta/mobs/standing", json!({"mob_id": launch_mob})).await,
        withheld_beside_the_members_shown(&launch_mob, "idle", 1),
        "a caller without the admin grant is answered: the withheld word of the mob, and \
         the standing of the one member it is shown"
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
    drop(app);
    shut_down(&host, &[&second]).await;
}

/// The Console takes a fresh sample after the host read idle. As in Core's
/// `idle_on_a_direct_ask`, evidence may move or a member read may be
/// unavailable. Only the standing and its causes may differ in that case.
fn transient_administrator_read(answer: &Value, idle: &Value) -> bool {
    let allowed = [
        json!(["unstable"]),
        json!(["member_work_unvalidated"]),
        json!(["unstable", "member_work_unvalidated"]),
        json!(["member_work_unvalidated", "unstable"]),
    ];
    if !allowed.contains(&answer["causes"]) {
        return false;
    }
    let mut expected = idle.clone();
    expected["standing"] = json!("unknown");
    expected["causes"] = answer["causes"].clone();
    *answer == expected
}

#[test]
fn only_an_unstable_or_unvalidated_read_of_the_same_quiet_mob_is_retried() {
    let idle = json!({"mob_id": "m", "standing": "idle", "counts": zero_counts()});
    let mut answer = json!({"mob_id": "m", "standing": "unknown", "counts": zero_counts()});
    assert!(!transient_administrator_read(&answer, &idle));
    for causes in [
        json!([]),
        json!(["unstable", "member_inbox_unread"]),
        json!(["unstable", "unstable"]),
    ] {
        answer["causes"] = causes;
        assert!(!transient_administrator_read(&answer, &idle), "{answer}");
    }
    for causes in [
        json!(["unstable"]),
        json!(["member_work_unvalidated"]),
        json!(["unstable", "member_work_unvalidated"]),
    ] {
        answer["causes"] = causes;
        assert!(transient_administrator_read(&answer, &idle), "{answer}");
    }
    for (field, value) in [
        ("standing", json!("busy")),
        ("mob_id", json!("other")),
        ("members_standing", json!({})),
    ] {
        let mut changed = answer.clone();
        changed[field] = value;
        assert!(!transient_administrator_read(&changed, &idle), "{changed}");
    }
    answer["counts"]["runs"] = json!(1);
    assert!(!transient_administrator_read(&answer, &idle));
}

/// What a caller reads of a loaded mob's standing follows what the caller
/// is entitled to, and nothing the mob holds.
///
/// A Console with a sign-in and access rules that name an administrator
/// and give a second person the view of the launch mob's agents. The launch
/// mob goes through seven scenes: no member; one member the second person
/// is shown; a second member, private to a third person, which the second
/// person's member list leaves out; that member's turn held at its model;
/// the turn ended; the shown member's turn held at its model; that turn
/// ended.
///
/// - The host reads `idle`, `idle`, `idle`, `busy` with the run counted,
///   `idle`, `busy`, `idle`.
/// - The administrator reads what the host reads, in each scene, and its
///   answer has no `members_standing`.
/// - The second person reads the withheld word of the mob in each scene.
///   With no member shown the answer is that word alone. From the scene in
///   which it is shown one member, it reads beside the word that this one
///   member was read quiet, with the same status and the same bytes while
///   a member is kept from that person, while that member is busy and
///   after: what the kept member does changes nothing of it. It reads
///   `busy` for the member it is shown while that member's turn is held,
///   and the earlier bytes again once the turn ended.
///
/// The row does not compare the answers' headers, and it does not compare
/// how long each answer took.
#[tokio::test]
async fn a_loaded_mobs_standing_is_read_by_what_the_caller_is_entitled_to_alone() {
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (mut host, turns) = host_on_a_model_that_holds(&temp, &launch_mob).await;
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
    let assert_administrator_idle = async |idle: &Value, scene: &str| {
        let mut last = Value::Null;
        let waited = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let answer = to_the_administrator().await;
                if !transient_administrator_read(&answer, idle) {
                    assert_eq!(&answer, idle, "{scene}");
                    break;
                }
                last = answer;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        waited.unwrap_or_else(|elapsed| {
            panic!("{scene} ({elapsed}), expected {idle}, last administrator answer {last}")
        });
    };
    let to_the_other = || async {
        console_bytes_as(&app, VIEWER, "meta/mobs/standing", names_the_mob.clone()).await
    };
    let shown_to_the_other = || async {
        let listed = ask_console_as(&app, VIEWER, "meta/list_members", names_the_mob.clone()).await;
        let mut names: Vec<String> = listed["result"]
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
    };

    // No member.
    let empty = stood(&host, &launch_mob, "idle").await;
    assert_eq!(to_the_administrator().await, empty, "no member");
    assert!(
        shown_to_the_other().await.is_empty(),
        "no member: the fixture of this row is an empty member list"
    );
    assert_eq!(
        result_of(&to_the_other().await),
        Some(withheld(&launch_mob)),
        "no member: the second person reads the withheld word and nothing beside it"
    );

    // One member, shown to the second person.
    seat(host.mob_handle(), "desk", None).await;
    let one_member = stood(&host, &launch_mob, "idle").await;
    assert_administrator_idle(&one_member, "one member").await;
    assert!(
        one_member.get("members_standing").is_none(),
        "the host and the administrator are given no standing of members shown: {one_member}"
    );
    let shown = shown_to_the_other().await;
    assert!(
        matches!(shown.as_slice(), [only] if only.contains("desk")),
        "one member: the fixture of this row is a second person shown every member: {shown:?}"
    );
    let withheld_at_first = to_the_other().await;
    assert_eq!(
        result_of(&withheld_at_first),
        Some(withheld_beside_the_members_shown(&launch_mob, "idle", 1)),
        "one member, shown: the withheld word, and the one member shown read quiet"
    );

    // A second member, private to a third person.
    seat(host.mob_handle(), "scout", Some(OWNER)).await;
    let two_members = stood(&host, &launch_mob, "idle").await;
    assert_administrator_idle(&two_members, "a member kept").await;
    let shown = shown_to_the_other().await;
    assert!(
        matches!(shown.as_slice(), [only] if only.contains("desk")),
        "a member kept: the fixture of this row is a member list that leaves one out: {shown:?}"
    );
    assert_eq!(
        to_the_other().await,
        withheld_at_first,
        "a member kept from the second person: the same status and bytes"
    );

    // The kept member's turn, held at its model.
    turns.hold();
    let turn = turn_of(&host.mob_handle(), "scout");
    turns.until_held(1).await;
    let busy = stood(&host, &launch_mob, "busy").await;
    assert!(
        busy["counts"]["runs"]
            .as_u64()
            .is_some_and(|runs| runs >= 1),
        "the host counts the held turn: {busy}"
    );
    assert_eq!(
        to_the_administrator().await,
        busy,
        "the administrator reads busy with the counts"
    );
    assert_eq!(
        to_the_other().await,
        withheld_at_first,
        "the kept member busy: the same status and bytes"
    );

    turns.let_go();
    ended(turn).await;
    let idle_again = stood(&host, &launch_mob, "idle").await;
    assert_administrator_idle(&idle_again, "after the turn").await;
    assert_eq!(
        to_the_other().await,
        withheld_at_first,
        "after the turn: the same status and bytes"
    );

    // The shown member's turn, held at its model.
    turns.hold();
    let turn = turn_of(&host.mob_handle(), "desk");
    turns.until_held(2).await;
    let busy = stood(&host, &launch_mob, "busy").await;
    assert_eq!(
        to_the_administrator().await,
        busy,
        "the shown member busy: the administrator reads busy with the counts"
    );
    assert_eq!(
        result_of(&to_the_other().await),
        Some(withheld_beside_the_members_shown(&launch_mob, "busy", 1)),
        "the shown member busy: the second person reads `busy` for the member it is shown"
    );

    turns.let_go();
    ended(turn).await;
    stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        to_the_other().await,
        withheld_at_first,
        "after the shown member's turn: the status and bytes of the quiet scenes"
    );
    drop(app);
    shut_down(&host, &[]).await;
}

/// The standing of the members a door shows its caller is read from those
/// members alone, and goes to a caller who is no administrator and to no
/// other reader.
///
/// The row names the caller's facts and the members the door shows it
/// itself ([`Shows`]): it shows the family's decision, and not what a
/// Console's member list shows a person; the Console rows show that. The
/// launch mob has two members, `desk` and `scout`.
///
/// - The host's answer and an administrator's have no `members_standing`,
///   whatever the door would show.
/// - A caller who is no administrator reads the withheld word of the mob
///   in every case. Shown no member, and on a door that has no member list
///   of the mob, it reads that word alone. Shown `desk`, it reads beside
///   the word that the one member was read quiet; shown both, that two
///   were.
/// - A name that is no member of the mob is not read: shown only such a
///   name the caller reads `unknown` with no member read, and shown `desk`
///   and such a name it reads what it reads shown `desk` alone.
/// - While `scout`'s turn is held at its model: the caller shown `desk`
///   reads the bytes it read while both were quiet; the caller shown
///   `scout`, and the caller shown both, read `busy`.
/// - After the turn the answers are the quiet ones again.
#[tokio::test]
async fn the_standing_of_the_members_shown_is_read_from_those_members_alone() {
    use crate::rpc::mob_hosting::StandingCaller;
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let (host, turns) = host_on_a_model_that_holds(&temp, &launch_mob).await;
    seat(host.mob_handle(), "desk", None).await;
    seat(host.mob_handle(), "scout", None).await;
    let no_administrator = StandingCaller {
        administrator: false,
        told_the_mobs_state: false,
    };
    let administrator = StandingCaller {
        administrator: true,
        told_the_mobs_state: true,
    };
    let read = |caller: StandingCaller, shown: Shows| {
        let (host, launch_mob) = (&host, &launch_mob);
        async move {
            standing_asked_for_shown(host, launch_mob, caller, &shown)
                .await
                .expect("the standing is answered")
                .to_string()
        }
    };
    let beside = |word: &str, members_read: u64| {
        withheld_beside_the_members_shown(&launch_mob, word, members_read).to_string()
    };

    let of_the_host = stood(&host, &launch_mob, "idle").await;
    assert!(
        of_the_host.get("members_standing").is_none(),
        "the host's answer has no standing of members shown: {of_the_host}"
    );
    assert_eq!(
        read(administrator, Shows::the_members(&["desk", "scout"])).await,
        of_the_host.to_string(),
        "an administrator reads what the host reads, and no standing of members shown"
    );
    assert_eq!(
        read(no_administrator, Shows::no_member()).await,
        withheld(&launch_mob).to_string(),
        "shown no member: the withheld word alone"
    );
    assert_eq!(
        read(no_administrator, Shows(None)).await,
        withheld(&launch_mob).to_string(),
        "on a door with no member list of the mob: the withheld word alone"
    );
    let shown_desk = read(no_administrator, Shows::the_members(&["desk"])).await;
    println!("ROW shown desk, both quiet: {shown_desk}");
    assert_eq!(shown_desk, beside("idle", 1), "shown desk, both quiet");
    assert_eq!(
        read(no_administrator, Shows::the_members(&["desk", "scout"])).await,
        beside("idle", 2),
        "shown both, both quiet"
    );
    assert_eq!(
        read(no_administrator, Shows::the_members(&["nobody"])).await,
        beside("unknown", 0),
        "shown only a name that is no member: no member read"
    );
    assert_eq!(
        read(no_administrator, Shows::the_members(&["desk", "nobody"])).await,
        shown_desk,
        "a name that is no member is not read"
    );

    turns.hold();
    let turn = turn_of(&host.mob_handle(), "scout");
    turns.until_held(1).await;
    stood(&host, &launch_mob, "busy").await;
    let while_scout_works = read(no_administrator, Shows::the_members(&["desk"])).await;
    println!("ROW shown desk, scout's turn held: {while_scout_works}");
    assert_eq!(
        while_scout_works, shown_desk,
        "shown desk while scout works: the bytes of the quiet answer"
    );
    assert_eq!(
        read(no_administrator, Shows::the_members(&["scout"])).await,
        beside("busy", 1),
        "shown scout while scout works"
    );
    assert_eq!(
        read(no_administrator, Shows::the_members(&["desk", "scout"])).await,
        beside("busy", 2),
        "shown both while scout works"
    );
    assert_eq!(
        read(no_administrator, Shows::no_member()).await,
        withheld(&launch_mob).to_string(),
        "shown no member while scout works: the withheld word alone"
    );

    turns.let_go();
    ended(turn).await;
    stood(&host, &launch_mob, "idle").await;
    assert_eq!(
        read(no_administrator, Shows::the_members(&["desk", "scout"])).await,
        beside("idle", 2),
        "shown both, after the turn"
    );
    shut_down(&host, &[]).await;
}

/// A mob that is not loaded has no roster to judge and no actor to ask:
/// the host reads a word of its records. On the console that word goes to a
/// caller whom `meta/mobs/get` tells the mob's state, and to no other
/// caller; nothing is loaded for either. On a console without access rules
/// every caller is told the state and reads the host's word, though none is
/// an administrator: the word is the records', not a mob's own. On a console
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

/// The standing of the members a caller is shown is the same whether their
/// mob is loaded or not, and nothing is loaded to read it.
///
/// A host that keeps its mobs in stores, with a Console that enforces
/// access rules and has one caller, who views agents and holds no admin
/// grant; one rule denies the view of one agent by its name. Beside the
/// launch mob the host has two mobs with one member each, seated as the
/// host's own: the caller is shown the second mob's member, and the third
/// mob's member is the agent the rule names, so it is shown no member of
/// the third.
///
/// - Both loaded: for the second mob the caller reads the withheld word and
///   that the one member it is shown was read quiet (the deny names another
///   agent, and the record says the host seated this one); for the third it
///   reads the withheld word alone.
/// - Both unloaded: for each the caller reads the status and the bytes it
///   read while the mob was loaded, and the read loads neither. A caller
///   cannot tell from its answer whether the mob is loaded.
/// - The caller's own member list of the second mob loads it, and the
///   standing has the same status and bytes again.
///
/// This row was `the_standing_of_the_members_shown_is_absent_while_the_mob_is_not_loaded`:
/// it read no `members_standing` for the second mob while that mob was not
/// loaded. It is pinned anew because the members are now judged on the
/// roster's own record, which a store answers as a loaded mob does.
#[tokio::test]
async fn the_standing_of_the_members_shown_is_the_same_whether_the_mob_is_loaded_or_not() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let mut host = stored_host(&temp, &launch_mob).await;
    let (second, third) = (id("s"), id("t"));
    host.set_access_controller(every_caller_views_agents(&[&second, &third]));
    let app = console_of(&host, false);
    for (mob_id, member) in [(&second, "desk"), (&third, KEPT_BY_A_RULE)] {
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(mob_id)}),
        )
        .await;
        seat_as_the_host(
            handle_of(&host, &MobId::from(mob_id.as_str())).await,
            member,
        )
        .await;
    }
    let set = set_of(&host);
    let not_loaded = |mob_id: &str| {
        let (set, mob_id) = (&set, MobId::from(mob_id));
        async move {
            set.mob_inventory()
                .await
                .expect("the inventory reads")
                .dormant
                .contains(&mob_id)
        }
    };
    let shown = listed_on_the_console(&app, &second).await;
    assert!(
        matches!(shown.as_slice(), [only] if only.contains("desk")),
        "the fixture of this row is a caller shown the second mob's member: {shown:?}"
    );
    assert!(
        listed_on_the_console(&app, &third).await.is_empty(),
        "the fixture of this row is a caller shown no member of the third mob"
    );

    // Both loaded.
    stood(&host, &second, "idle").await;
    stood(&host, &third, "idle").await;
    let second_loaded = standing_bytes_on_the_console(&app, &second).await;
    assert_eq!(
        result_of(&second_loaded),
        Some(withheld_beside_the_members_shown(&second, "idle", 1)),
        "loaded, shown a member: the withheld word and the member read quiet"
    );
    let third_loaded = standing_bytes_on_the_console(&app, &third).await;
    assert_eq!(
        result_of(&third_loaded),
        Some(withheld(&third)),
        "loaded, shown no member: the withheld word alone"
    );

    // Both unloaded.
    set.unload_idle_mobs_for_tests().await;
    assert!(
        not_loaded(&second).await && not_loaded(&third).await,
        "the fixture of this row is two mobs of the host that are not loaded"
    );
    assert_eq!(
        standing_bytes_on_the_console(&app, &second).await,
        second_loaded,
        "shown a member: the same status and bytes whether the mob is loaded or not"
    );
    assert_eq!(
        standing_bytes_on_the_console(&app, &third).await,
        third_loaded,
        "shown no member: the same status and bytes whether the mob is loaded or not"
    );
    assert!(
        not_loaded(&second).await && not_loaded(&third).await,
        "the standing reads loaded nothing"
    );

    // The caller's own member list loads the second mob again.
    let shown = listed_on_the_console(&app, &second).await;
    assert!(
        matches!(shown.as_slice(), [only] if only.contains("desk")),
        "the member list of a mob that was not loaded shows its member: {shown:?}"
    );
    assert!(!not_loaded(&second).await, "the member list loaded the mob");
    stood(&host, &second, "idle").await;
    assert_eq!(
        standing_bytes_on_the_console(&app, &second).await,
        second_loaded,
        "loaded again: the status and bytes of the first read"
    );
    drop(set);
    drop(app);
    shut_down(&host, &[&second, &third]).await;
}

/// What a door shows one caller, as a row states it: the members it shows
/// that caller of every mob, whatever the mob's roster records, or `None`
/// for a door that has no judgment of the mob.
struct Shows(Option<Vec<meerkat_mob::AgentIdentity>>);

impl Shows {
    /// A door that shows its caller no member.
    fn no_member() -> Self {
        Self(Some(Vec::new()))
    }

    /// A door that shows its caller the members `names`.
    fn the_members(names: &[&str]) -> Self {
        Self(Some(
            names
                .iter()
                .map(|name| meerkat_mob::AgentIdentity::from(*name))
                .collect(),
        ))
    }
}

impl crate::rpc::mob_hosting::MembersShownToACaller for Shows {
    fn members_shown(
        &self,
        _mob_id: &MobId,
        _roster: &[crate::rpc::mob_hosting::RecordedMember],
    ) -> Option<Vec<meerkat_mob::AgentIdentity>> {
        self.0.clone()
    }
}

/// `meta/mobs/standing` of `mob_id` for the caller `caller`, on a door that
/// has callers and shows this one no member.
async fn standing_for(
    host: &UnifiedRuntime,
    mob_id: &str,
    caller: crate::rpc::mob_hosting::StandingCaller,
) -> Value {
    standing_asked_for(host, mob_id, caller)
        .await
        .expect("the standing is answered")
}

/// [`standing_for`], with the door's refusal kept apart from an answer.
async fn standing_asked_for(
    host: &UnifiedRuntime,
    mob_id: &str,
    caller: crate::rpc::mob_hosting::StandingCaller,
) -> Result<Value, crate::rpc::JsonRpcError> {
    standing_asked_for_shown(host, mob_id, caller, &Shows::no_member()).await
}

/// `meta/mobs/standing` of `mob_id` for the caller `caller`, on a door that
/// has callers and shows this one what `shown` says.
async fn standing_asked_for_shown(
    host: &UnifiedRuntime,
    mob_id: &str,
    caller: crate::rpc::mob_hosting::StandingCaller,
    shown: &Shows,
) -> Result<Value, crate::rpc::JsonRpcError> {
    crate::rpc::mob_hosting::handle_mob_standing_for_a_caller(
        &host.mob_resolver(),
        crate::rpc::mob_addressing::MobRefusalDoor::Callers,
        &json!({"mob_id": mob_id}),
        caller,
        shown,
    )
    .await
}

/// The access rules of the rows that read, on a Console with a sign-in, the
/// standing of the members of the mob `mob_id`: an administrator, and one
/// allow that gives the second person the view of that mob's agents and so
/// lets it address the mob. With `kept`, one deny keeps the agent of that
/// name from the second person.
fn the_viewer_views_the_agents_of(mob_id: &str, kept: Option<&str>) -> crate::AccessController {
    let mut rules = vec![crate::access::AccessRule {
        id: "views-the-mobs-agents".to_string(),
        subjects: vec![VIEWER.to_string()],
        actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
        mobs: vec![mob_id.to_string()],
        ..crate::access::AccessRule::default()
    }];
    if let Some(kept) = kept {
        rules.push(crate::access::AccessRule {
            id: "keeps-one-agent".to_string(),
            effect: crate::access::AccessEffect::Deny,
            subjects: vec![VIEWER.to_string()],
            actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
            agents: vec![kept.to_string()],
            ..crate::access::AccessRule::default()
        });
    }
    crate::AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![ADMINISTRATOR.to_string()],
        rules,
        ..crate::access::AccessControlConfig::default()
    })
    .expect("an enforced access configuration")
}

/// The Console of `host` with a sign-in for the administrator and the
/// second person.
fn console_with_a_sign_in(host: &UnifiedRuntime) -> axum::Router {
    host.build_reference_app_router(
        crate::console_auth_config::parse_console_auth_config(&json!({
            "shared_secret": SIGNING_SECRET,
            "email_allowlist": [ADMINISTRATOR, VIEWER],
        }))
        .expect("console sign-in configuration"),
    )
}

/// The names `meta/list_members` answers the second person for `mob_id`,
/// sorted.
async fn listed_to_the_viewer(app: &axum::Router, mob_id: &str) -> Vec<String> {
    let listed = ask_console_as(app, VIEWER, "meta/list_members", json!({"mob_id": mob_id})).await;
    let mut names: Vec<String> = listed["result"]
        .as_array()
        .unwrap_or_else(|| panic!("a list of members: {listed}"))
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

/// The standing of the members a caller is shown does not follow the load
/// of their mob: the caller reads the same status and the same bytes while
/// a member it is kept from works, after that member went quiet and after
/// the host unloaded the mob. After the host started again the caller is
/// shown no member of the mob until the mob has been loaded once, and from
/// then on reads the same bytes again, loaded or not.
///
/// A host that keeps its mobs in stores, with a Console that has a sign-in
/// and access rules: the second person views the agents of a second mob,
/// is no administrator and holds no runtime admin grant, so it is not told
/// the mob's state. The second mob has two members: `desk`, which the
/// second person is shown, and `scout`, private to a third person.
///
/// - Both quiet, the mob loaded: the withheld word of the mob and, beside
///   it, the one member shown read quiet. These bytes are what every later
///   scene is compared with.
/// - `scout`'s turn held at its model (the host reads `busy`): the same.
/// - The turn ended: the same.
/// - The mob unloaded while idle: the same, and the read loads nothing. A
///   caller cannot tell from its answer that the members it is kept from
///   went quiet and the host unloaded their mob.
/// - The host ended and started again over the same stores, the mob not
///   loaded since: the withheld word alone. The launch's record of whom
///   each mob is private to reads a mob when it is loaded, and the members
///   of a mob beside the launch mob whose owner it cannot tell are withheld
///   from everyone but an administrator. The read loads nothing.
/// - The mob loaded once: the bytes of the first scene, once the record has
///   read it.
/// - The mob unloaded again: the same.
///
/// The row does not compare the answers' headers, and it does not compare
/// how long each answer took.
#[tokio::test]
async fn the_standing_of_the_members_shown_is_the_same_loaded_or_not_and_after_a_restart_once_loaded()
 {
    const OWNER: &str = "person:owner@example.test";
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let second = id("s");
    let second_id = MobId::from(second.as_str());
    let names_the_mob = json!({"mob_id": second});
    let quiet;
    {
        let (gate, at_the_model) = tokio::sync::watch::channel(true);
        let held = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut host = launched_on(
            &temp,
            &launch_mob,
            true,
            Arc::new(InMemoryMetadataStore::new()),
            Arc::new(ModelThatHolds {
                gate: at_the_model,
                held: Arc::clone(&held),
            }),
        )
        .await;
        let turns = TurnsHeld { gate, held };
        host.set_access_controller(the_viewer_views_the_agents_of(&second, None));
        let app = console_with_a_sign_in(&host);
        result(
            &host,
            "meta/mobs/create",
            json!({"mob_config": config(&second)}),
        )
        .await;
        seat(handle_of(&host, &second_id).await, "desk", None).await;
        seat(handle_of(&host, &second_id).await, "scout", Some(OWNER)).await;
        let set = set_of(&host);
        let not_loaded = || async {
            set.mob_inventory()
                .await
                .expect("the inventory reads")
                .dormant
                .contains(&second_id)
        };
        let to_the_viewer = || async {
            console_bytes_as(&app, VIEWER, "meta/mobs/standing", names_the_mob.clone()).await
        };

        // Both quiet, the mob loaded.
        assert_eq!(
            listed_to_the_viewer(&app, &second).await,
            ["desk"],
            "the fixture of this row is a second person shown one member and kept from another"
        );
        stood(&host, &second, "idle").await;
        quiet = to_the_viewer().await;
        println!(
            "ROW loaded, both quiet: {} {}",
            quiet.0,
            String::from_utf8_lossy(&quiet.1)
        );
        assert_eq!(
            result_of(&quiet),
            Some(withheld_beside_the_members_shown(&second, "idle", 1)),
            "loaded, both quiet: the withheld word, and the one member shown read quiet"
        );

        // The kept member's turn, held at its model.
        turns.hold();
        let turn = turn_of(&handle_of(&host, &second_id).await, "scout");
        turns.until_held(1).await;
        stood(&host, &second, "busy").await;
        assert_eq!(
            to_the_viewer().await,
            quiet,
            "the kept member works: the same status and bytes"
        );
        turns.let_go();
        ended(turn).await;
        stood(&host, &second, "idle").await;
        assert_eq!(
            to_the_viewer().await,
            quiet,
            "the kept member went quiet: the same status and bytes"
        );

        // The host unloads the idle mob.
        set.unload_idle_mobs_for_tests().await;
        assert!(
            not_loaded().await,
            "the fixture of this row is a mob of the host that is not loaded"
        );
        let unloaded = to_the_viewer().await;
        println!(
            "ROW not loaded: {} {}",
            unloaded.0,
            String::from_utf8_lossy(&unloaded.1)
        );
        assert_eq!(
            unloaded, quiet,
            "the mob not loaded: the same status and bytes as while it was loaded"
        );
        assert!(not_loaded().await, "the standing read loaded nothing");
        drop(set);
        drop(app);
        drop(turns);
        end(host).await;
    }

    // The host starts again over the same stores.
    let mut host = stored_host(&temp, &launch_mob).await;
    host.set_access_controller(the_viewer_views_the_agents_of(&second, None));
    let app = console_with_a_sign_in(&host);
    let set = set_of(&host);
    let known_by = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let inventory = set.mob_inventory().await.expect("the inventory reads");
        if inventory.dormant.contains(&second_id) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < known_by,
            "the host that started again has the second mob, not loaded"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Not loaded since the host started: the launch's record of whom each
    // mob is private to has not read the second mob, so its members are
    // withheld from everyone but an administrator, and the second person is
    // shown none.
    let to_the_viewer = || async {
        console_bytes_as(&app, VIEWER, "meta/mobs/standing", names_the_mob.clone()).await
    };
    let not_loaded = || async {
        set.mob_inventory()
            .await
            .expect("the inventory reads")
            .dormant
            .contains(&second_id)
    };
    let after_the_restart = to_the_viewer().await;
    println!(
        "ROW after a restart, not loaded since: {} {}",
        after_the_restart.0,
        String::from_utf8_lossy(&after_the_restart.1)
    );
    assert_eq!(
        result_of(&after_the_restart),
        Some(withheld(&second)),
        "after a restart, the mob not loaded since: the withheld word and no member's standing"
    );
    assert!(
        not_loaded().await,
        "the standing read after the restart loaded nothing"
    );

    // Loaded once: the record reads the mob, and the answer is the one from
    // before the restart.
    drop(handle_of(&host, &second_id).await);
    let read_by = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let answered = to_the_viewer().await;
        if answered == quiet {
            break;
        }
        assert!(
            tokio::time::Instant::now() < read_by,
            "after the mob's first load since the restart the answer is the one from before: {} {}",
            answered.0,
            String::from_utf8_lossy(&answered.1)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // And not loaded again: the same.
    set.unload_idle_mobs_for_tests().await;
    assert!(
        not_loaded().await,
        "the mob is not loaded again after its first load since the restart"
    );
    let unloaded_again = to_the_viewer().await;
    println!(
        "ROW after a restart, loaded once and not loaded again: {} {}",
        unloaded_again.0,
        String::from_utf8_lossy(&unloaded_again.1)
    );
    assert_eq!(
        unloaded_again, quiet,
        "loaded once since the restart and not loaded again: the same status and bytes"
    );
    assert!(not_loaded().await, "the standing read loaded nothing");
    drop(set);
    drop(app);
    end(host).await;
}

/// A member the Console's member list hides by a fact the roster's record
/// does not hold is not among the members whose standing a caller reads,
/// whether the mob is loaded or not.
///
/// A host that keeps its mobs in stores, with a Console that has a sign-in
/// and access rules: the second person views the agents of a second mob,
/// and one deny keeps the agent `lead` from it. The second mob has three
/// members. `lead` and `desk` are seated as the host's own. `helper` is
/// seated with a plain spec, so its seat record does not say who seated
/// it, and the Console's spawn registry holds that `lead` spawned it: what
/// the registry alone knows of a member.
///
/// - The member list shows the second person `desk` alone: `lead` by the
///   deny, `helper` by the spawner the registry names.
/// - The standing reads the withheld word of the mob and, beside it, one
///   member read quiet, loaded and not loaded, with the same status and
///   bytes. That member is `desk`: the record says the host seated it, so
///   the deny that names another agent does not reach it. `helper` is not
///   counted: its record does not say who seated it, so the record cannot
///   rule the deny out for it.
#[tokio::test]
async fn a_member_whose_record_does_not_say_who_seated_it_is_not_counted_loaded_or_not() {
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let second = id("s");
    let second_id = MobId::from(second.as_str());
    let names_the_mob = json!({"mob_id": second});
    let mut host = stored_host(&temp, &launch_mob).await;
    host.set_access_controller(the_viewer_views_the_agents_of(&second, Some("lead")));
    let app = console_with_a_sign_in(&host);
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&second)}),
    )
    .await;
    seat_as_the_host(handle_of(&host, &second_id).await, "lead").await;
    seat_as_the_host(handle_of(&host, &second_id).await, "desk").await;
    seat(handle_of(&host, &second_id).await, "helper", None).await;
    // What a spawn tool's call registers with the Console of the mob once
    // it seated the member: `lead` spawned `helper`.
    {
        let served = host
            .mob_resolver()
            .resolve(Some(&second_id))
            .await
            .expect("the host serves the second mob");
        let sink = served
            .mob_runtime()
            .console_spawn_sink()
            .expect("the Console's spawn registry");
        let handle = handle_of(&host, &second_id).await;
        sink.settle_before_registering(&second, Some(&handle)).await;
        sink.project_spawned_member(&crate::console_spawn::ConsoleSpawnSeed {
            mob_id: Some(second.clone()),
            member_id: "helper".to_string(),
            identity: "helper".to_string(),
            initial_message: None,
            labels: std::collections::BTreeMap::new(),
            spawned_by: Some("lead".to_string()),
            spawned_by_session: None,
            session_id: None,
            via_tool: "spawn_member".to_string(),
        })
        .await;
        sink.note_registered_seat(&handle, "helper", "helper").await;
    }
    let set = set_of(&host);
    let not_loaded = || async {
        set.mob_inventory()
            .await
            .expect("the inventory reads")
            .dormant
            .contains(&second_id)
    };
    let to_the_viewer = || async {
        console_bytes_as(&app, VIEWER, "meta/mobs/standing", names_the_mob.clone()).await
    };

    assert_eq!(
        listed_to_the_viewer(&app, &second).await,
        ["desk"],
        "the fixture of this row is a member list that hides one member by a deny and one by \
         the spawner its registry names"
    );
    stood(&host, &second, "idle").await;
    let loaded = to_the_viewer().await;
    println!(
        "ROW loaded: {} {}",
        loaded.0,
        String::from_utf8_lossy(&loaded.1)
    );
    assert_eq!(
        result_of(&loaded),
        Some(withheld_beside_the_members_shown(&second, "idle", 1)),
        "loaded: the one member the record says the host seated is counted, and no other"
    );

    set.unload_idle_mobs_for_tests().await;
    assert!(
        not_loaded().await,
        "the fixture of this row is a mob of the host that is not loaded"
    );
    let unloaded = to_the_viewer().await;
    println!(
        "ROW not loaded: {} {}",
        unloaded.0,
        String::from_utf8_lossy(&unloaded.1)
    );
    assert_eq!(unloaded, loaded, "not loaded: the same status and bytes");
    assert!(not_loaded().await, "the standing read loaded nothing");
    drop(set);
    drop(app);
    shut_down(&host, &[&second]).await;
}

/// Seat the agent `name` in `mob` with the seat attested as the host's own
/// (`SpawnMemberSpec::host_root`), as the identity runtime seats a
/// long-term agent: the member's seat record says the host seated it, where
/// the plain seat of [`seat`] records that who seated the member could not
/// be shown.
async fn seat_as_the_host(mob: meerkat_mob::MobHandle, name: &str) {
    Box::pin(mob.spawn_spec(SpawnMemberSpec::host_root("worker", name)))
        .await
        .expect("the agent is seated as the host's own");
}

/// A member that a member of another mob seated follows its creator by the
/// creator's name alone: the creator sits in another mob, whose record the
/// judgment does not read.
///
/// A host with a Console that has a sign-in. The launch mob's member
/// `planner` creates a mob with its own tool and seats one member in it
/// with `mob_spawn_member`: that member's seat record names `planner` of
/// the launch mob. The second person may address the mob below and is no
/// administrator. Two sets of rules, each on a host of its own:
///
/// - Its one allow names the creator as the Console names it from the mob
///   below (the launch mob's id, `/`, `planner`) and no other agent: the
///   second person reads the withheld word of the mob below and, beside
///   it, the one member read quiet. A rule that names the creator decides
///   for the member it seated.
/// - Its allow covers every agent of the mob below, and one deny names
///   another agent: the second person reads the withheld word alone. The
///   record of the mob below holds nothing of the creator but its name, so
///   it cannot rule out that the deny names an agent above the creator.
///
/// The mob below stays loaded in this row: the record is the one the rows
/// of a mob that is not loaded read.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_seated_from_another_mob_follows_its_creator_by_name_alone() {
    for (names_the_creator, expected_members) in [(true, Some(1)), (false, None)] {
        let temp = tempfile::tempdir().expect("tempdir");
        let launch_mob = id("m");
        let helper = id("h");
        let (mut host, machine) = launched_with_its_machine(
            &temp,
            &launch_mob,
            false,
            Arc::new(InMemoryMetadataStore::new()),
            Arc::new(meerkat_client::TestClient::default()),
        )
        .await;
        let views = |agents: Vec<String>| crate::access::AccessRule {
            id: "views-the-mob-below".to_string(),
            subjects: vec![VIEWER.to_string()],
            actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
            agents,
            mobs: vec![helper.clone()],
            ..crate::access::AccessRule::default()
        };
        let rules = if names_the_creator {
            vec![views(vec![format!("{launch_mob}/planner")])]
        } else {
            vec![
                views(Vec::new()),
                crate::access::AccessRule {
                    id: "keeps-another-agent".to_string(),
                    effect: crate::access::AccessEffect::Deny,
                    subjects: vec![VIEWER.to_string()],
                    actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
                    agents: vec![KEPT_BY_A_RULE.to_string()],
                    ..crate::access::AccessRule::default()
                },
            ]
        };
        host.set_access_controller(
            crate::AccessController::new(crate::access::AccessControlConfig {
                enabled: true,
                admins: vec![ADMINISTRATOR.to_string()],
                rules,
                ..crate::access::AccessControlConfig::default()
            })
            .expect("an enforced access configuration"),
        );
        let app = console_with_a_sign_in(&host);
        seat(host.mob_handle(), "planner", None).await;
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
        stood(&host, &helper, "idle").await;

        let answered = console_bytes_as(
            &app,
            VIEWER,
            "meta/mobs/standing",
            json!({"mob_id": helper}),
        )
        .await;
        println!(
            "ROW the creator named {names_the_creator}: {} {}",
            answered.0,
            String::from_utf8_lossy(&answered.1)
        );
        let expected = match expected_members {
            Some(members_read) => withheld_beside_the_members_shown(&helper, "idle", members_read),
            None => withheld(&helper),
        };
        assert_eq!(
            result_of(&answered),
            Some(expected),
            "the creator named by the caller's allow: {names_the_creator}"
        );
        drop(app);
        shut_down(&host, &[helper.as_str()]).await;
    }
}

/// What the roster's record decides for each kind of seat, at the judgment
/// the Console's door makes (`members_shown_by_the_roster_record`): the
/// members of one mob, built by the row with the seat each record holds,
/// and the callers below.
///
/// - A caller who views the mob's agents and is denied the agent `lead`:
///   a member the host seated is shown; `lead` is not; a member `lead`
///   seated, and a member forked in `lead`'s own turn, are not (the deny
///   reaches them through `lead`); a member another shown member seated is
///   shown; a member whose record does not say who seated it is not; a
///   member a member of another mob seated is not; a member seated by an
///   earlier incarnation of a name is not; a row named by a generated
///   runtime alias is not.
/// - A caller allowed only the role `front`: a `front` member the host
///   seated is shown, and so is a `worker` it seated (the allow reaches it
///   through its seater); a `worker` the host seated is not; a `worker`
///   whose record does not say who seated it is not.
/// - A caller who views the mob's agents and is denied the label
///   `tier = secret`: a member the host seated without the label is shown
///   and one with it is not; a member another member seated whose row does
///   not hold the key is not shown (a label only its spawn call carried is
///   not in the record), and one whose row holds another value is.
/// - A member that a member of another mob seated follows that member by
///   its name alone (its mob and its name): an allow that names the creator
///   shows it, a deny that names the creator keeps it out, and an allow by
///   a role does not reach through the creator, whose role this mob's
///   record does not hold.
#[test]
fn the_roster_record_decides_each_kind_of_seat() {
    use crate::access::{AccessControlConfig, AccessEffect, AccessRule};
    use crate::rpc::mob_hosting::{RecordedMember, SeatedBy};

    let mob_id = MobId::from("record-rows");
    let other_mob = MobId::from("record-rows-elsewhere");
    let generation = |of: u64| meerkat_mob::Generation::new(of);
    // The session each member of these rosters sits on, by its name.
    let sessions: std::collections::BTreeMap<&str, meerkat_core::SessionId> =
        ["desk", "lead", "by-lead", "by-desk", "front-desk", "open"]
            .into_iter()
            .map(|name| (name, meerkat_core::SessionId::new()))
            .collect();
    let member =
        |name: &str, role: &str, labels: &[(&str, &str)], seated_by: SeatedBy| RecordedMember {
            member: meerkat_mob::AgentIdentity::from(name),
            generation: generation(1),
            session: Some(
                sessions
                    .get(name)
                    .cloned()
                    .unwrap_or_else(meerkat_core::SessionId::new),
            ),
            role: role.to_string(),
            labels: labels
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect(),
            spawned_by: None,
            fork_source: None,
            seated_by,
        };
    // A seat made by the member `name` of `mob` at the generation `at`, on
    // the session the rosters here hold that member on (a session of its
    // own for a member of another mob).
    let seated_by = |name: &str, at: u64, mob: &MobId| SeatedBy::Member {
        mob_id: mob.clone(),
        member: meerkat_mob::AgentIdentity::from(name),
        generation: generation(at),
        session: sessions
            .get(name)
            .filter(|_| mob == &mob_id)
            .cloned()
            .unwrap_or_else(meerkat_core::SessionId::new),
    };
    let allows = |id: &str, roles: &[&str]| AccessRule {
        id: id.to_string(),
        subjects: vec![VIEWER.to_string()],
        actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
        roles: roles.iter().map(ToString::to_string).collect(),
        mobs: vec![mob_id.to_string()],
        ..AccessRule::default()
    };
    let denies = |id: &str, agents: &[&str], labels: &[(&str, &str)]| AccessRule {
        id: id.to_string(),
        effect: AccessEffect::Deny,
        subjects: vec![VIEWER.to_string()],
        actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
        agents: agents.iter().map(ToString::to_string).collect(),
        match_labels: labels
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect(),
        ..AccessRule::default()
    };
    let shown = |rules: Vec<AccessRule>, roster: &[RecordedMember]| {
        let controller = crate::AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec![ADMINISTRATOR.to_string()],
            rules,
            ..AccessControlConfig::default()
        })
        .expect("an enforced access configuration");
        let view = controller.view_for_subject(Some(VIEWER)).in_mob(&mob_id);
        let mut names: Vec<String> =
            crate::http_console::members_shown_by_the_roster_record(&view, &mob_id, roster)
                .into_iter()
                .map(|member| member.to_string())
                .collect();
        names.sort_unstable();
        names
    };

    // Denied one agent by its name.
    let mut forked = member("forked-by-lead", "worker", &[], SeatedBy::NotTold);
    forked.spawned_by = Some(meerkat_mob::AgentIdentity::from("lead"));
    let roster = [
        member("desk", "worker", &[], SeatedBy::Nobody),
        member("lead", "worker", &[], SeatedBy::Nobody),
        member("by-lead", "worker", &[], seated_by("lead", 1, &mob_id)),
        forked,
        member("by-desk", "worker", &[], seated_by("desk", 1, &mob_id)),
        member("unsaid", "worker", &[], SeatedBy::NotTold),
        member(
            "from-elsewhere",
            "worker",
            &[],
            seated_by("desk", 1, &other_mob),
        ),
        member(
            "by-an-earlier-desk",
            "worker",
            &[],
            seated_by("desk", 7, &mob_id),
        ),
        // The seat names `desk` at the generation the roster holds it at,
        // on a session the roster's `desk` does not sit on: another member
        // held the name then.
        member(
            "by-another-holder-of-the-name",
            "worker",
            &[],
            SeatedBy::Member {
                mob_id: mob_id.clone(),
                member: meerkat_mob::AgentIdentity::from("desk"),
                generation: generation(1),
                session: meerkat_core::SessionId::new(),
            },
        ),
        member("rt:desk:3", "worker", &[], SeatedBy::Nobody),
    ];
    assert_eq!(
        shown(
            vec![allows("views", &[]), denies("keeps-lead", &["lead"], &[])],
            &roster
        ),
        ["by-desk", "desk"],
        "a caller denied one agent by its name"
    );

    // Allowed one role alone. A copy whose spawner only the journal names
    // is not followed to the member under that name now.
    let mut named_by_the_journal = member("named-by-the-journal", "worker", &[], SeatedBy::NotTold);
    named_by_the_journal.spawned_by = Some(meerkat_mob::AgentIdentity::from("front-desk"));
    let roster = [
        member("front-desk", "front", &[], SeatedBy::Nobody),
        member(
            "its-worker",
            "worker",
            &[],
            seated_by("front-desk", 1, &mob_id),
        ),
        member("a-worker", "worker", &[], SeatedBy::Nobody),
        member("unsaid", "worker", &[], SeatedBy::NotTold),
        named_by_the_journal,
    ];
    assert_eq!(
        shown(vec![allows("views-front", &["front"])], &roster),
        ["front-desk", "its-worker"],
        "a caller allowed one role alone"
    );

    // Denied one label value.
    let roster = [
        member("open", "worker", &[], SeatedBy::Nobody),
        member("vault", "worker", &[("tier", "secret")], SeatedBy::Nobody),
        member(
            "unlabelled-child",
            "worker",
            &[],
            seated_by("open", 1, &mob_id),
        ),
        member(
            "labelled-child",
            "worker",
            &[("tier", "open")],
            seated_by("open", 1, &mob_id),
        ),
    ];
    assert_eq!(
        shown(
            vec![
                allows("views", &[]),
                denies("keeps-the-secret-tier", &[], &[("tier", "secret")])
            ],
            &roster
        ),
        ["labelled-child", "open"],
        "a caller denied one label value"
    );

    // A member that a member of another mob seated follows that member by
    // its name alone: a rule that names the creator decides, and a rule
    // keyed on a role does not reach through it.
    let creator = format!("{other_mob}/lead");
    let roster = [
        member("desk", "worker", &[], SeatedBy::Nobody),
        member(
            "from-elsewhere",
            "worker",
            &[],
            seated_by("lead", 1, &other_mob),
        ),
    ];
    let names_the_creator = |id: &str, effect: AccessEffect| AccessRule {
        id: id.to_string(),
        effect,
        subjects: vec![VIEWER.to_string()],
        actions: vec![crate::access::ACTION_AGENT_VIEW.to_string()],
        agents: vec![creator.clone()],
        mobs: vec![mob_id.to_string()],
        ..AccessRule::default()
    };
    assert_eq!(
        shown(
            vec![names_the_creator("views-the-creator", AccessEffect::Allow)],
            &roster
        ),
        ["from-elsewhere"],
        "an allow that names the creator of another mob shows the member it seated"
    );
    assert_eq!(
        shown(
            vec![
                allows("views", &[]),
                names_the_creator("keeps-the-creator", AccessEffect::Deny)
            ],
            &roster
        ),
        ["desk"],
        "a deny that names the creator of another mob keeps the member it seated out"
    );
    assert!(
        shown(vec![allows("views-front", &["front"])], &roster).is_empty(),
        "an allow by a role does not reach through a creator whose role the record does not hold"
    );

    // A member that carries a private owner, its own or the one its mob
    // gave it, is kept from every other caller; so is a member of a mob
    // whose owner cannot be told, which is withheld from all but
    // administrators.
    let mut undecided = std::collections::BTreeMap::new();
    crate::private_owners::withhold_from_all_but_admins(&mut undecided);
    let undecided: Vec<(&str, &str)> = undecided
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let roster = [
        member("open", "worker", &[], SeatedBy::Nobody),
        member(
            "anothers",
            "worker",
            &[(
                crate::access::PRIVATE_TO_LABEL,
                "person:another@example.test",
            )],
            SeatedBy::Nobody,
        ),
        member(
            "of-a-mob-nobody-can-tell",
            "worker",
            &undecided,
            SeatedBy::Nobody,
        ),
    ];
    assert_eq!(
        shown(vec![allows("views", &[])], &roster),
        ["open"],
        "a member private to another person, and one whose mob's owner cannot be told"
    );
}

/// The standing of a mob another mob's member created goes to an
/// administrator, who reads the mob's own answer as the host reads it, and
/// any other caller reads the withheld one, as for every loaded mob.
///
/// The row names the caller's two facts itself
/// ([`crate::rpc::mob_hosting::StandingCaller`]): it shows the family's
/// decision, and not that a Console gives these facts for such a mob. A
/// Console with a real administrator is the row
/// `an_administrator_reads_the_standing_of_a_mob_a_member_created_on_a_console_with_sign_in`.
#[tokio::test]
async fn the_standing_of_a_mob_a_member_created_goes_to_an_administrator_alone() {
    use crate::rpc::mob_hosting::StandingCaller;
    let temp = tempfile::tempdir().expect("tempdir");
    let launch_mob = id("m");
    let host = host(&temp, &launch_mob).await;
    let child = member_created_mob(&host, &id("c")).await;

    let of_the_child = stood(&host, child.as_str(), "idle").await;
    assert_eq!(
        standing_for(
            &host,
            child.as_str(),
            StandingCaller {
                administrator: true,
                told_the_mobs_state: true,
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
            StandingCaller {
                administrator: false,
                told_the_mobs_state: true,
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
/// `idle`, though the mob has no member. The row does not show an
/// administrator's read; the row after it does.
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
/// the administrator, then the second person. The mob has no member: the
/// second person reads the withheld answer because that person is no
/// administrator, not because a member is kept from them.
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
    let waited = tokio::time::timeout(Duration::from_mins(1), async {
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
/// caller who is no administrator reads nothing of the mobs below, not even
/// that one exists.
///
/// A Console with a sign-in and access rules that name an administrator
/// and give a second person the view of the launch mob's agents: that
/// person is shown every member of the launch mob and is no administrator.
/// Before the launch mob's one member owns a mob, the host and the
/// administrator read the mob's own `idle`. The member then creates a mob
/// with its own tool and seats a member in it. Then, for the launch mob:
///
/// - both mobs quiet: the host and the administrator read `idle` with the
///   mark `composed` and the mob's own counts at zero;
/// - a turn of the helper mob's member held at its model: both read `busy`
///   with the mark, the counts still at zero;
/// - the helper mob's next observation held past the bound: both read
///   `unknown` with the one cause `observation_timed_out` and no counts;
/// - the helper mob stopped: both read the mob's own `unknown` with
///   `owned_mob_members_unread`, and never `idle` or `busy` on the way;
/// - the launch mob's own observation held past the bound: the host reads
///   `unknown` with `observation_timed_out`.
///
/// Before a mob below exists and in each of the five states after it the
/// second person reads the withheld word of the mob and, beside it, that
/// the one member it is shown was read quiet, with the same status and the
/// same bytes: the member it is shown created the mob below and seated a
/// member in it, and what that mob and its member do is no work of the
/// shown member. In the two held states its answer comes while the host's
/// read is still waiting: no mob's actor is asked for it.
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

    // The fixture: the second person is shown the launch mob's one member.
    // While that member owns no mob the second person already reads the
    // withheld answer: the bytes every later state is compared with.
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
    let withheld_with_nothing_below = to_the_other().await;
    assert_eq!(
        result_of(&withheld_with_nothing_below),
        Some(withheld_beside_the_members_shown(&launch_mob, "idle", 1)),
        "with no mob below the second person reads the withheld word, and the one member \
         it is shown read quiet"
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
        withheld_quiet, withheld_with_nothing_below,
        "the second person reads the same status and bytes whether a mob below exists or not"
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

    // The launch mob's own actor, held at its observation: the host's read
    // asks it and runs into the bound. The second person's read asks no
    // actor for the standing of the member it is shown, and answers while
    // the host's read still waits.
    {
        let (reached, release) = meerkat_mob::MobHandle::arm_idle_observation_test_gate(
            MobId::from(launch_mob.as_str()),
        );
        let asked = std::time::Instant::now();
        let asking = async {
            let answered = result(&host, "meta/mobs/standing", names_the_mob.clone()).await;
            (answered, asked.elapsed())
        };
        let not_asking = async {
            reached
                .await
                .expect("the host's read reaches the launch mob's observation");
            (to_the_other().await, asked.elapsed())
        };
        let ((answered, answered_after), (other, other_after)) = tokio::join!(asking, not_asking);
        drop(release);
        assert_eq!(
            answered["causes"],
            json!(["observation_timed_out"]),
            "the host reads the bound's answer while the mob's own actor is held: {answered}"
        );
        assert_eq!(
            other, withheld_quiet,
            "the second person reads the same status and bytes while the mob's own actor is held"
        );
        assert!(
            other_after < answered_after,
            "the second person's answer came after {other_after:?}, before the host's read gave \
             up after {answered_after:?}: the mob's actor was not asked for it"
        );
    }
    stands(
        &host,
        &launch_mob,
        &quiet,
        "after the launch mob's held observation was let go",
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

/// A Console without a sign-in has no administrator: nobody reads a
/// loaded mob's standing there. Its one caller is shown the launch mob's
/// one member and reads the withheld word of the mob, and beside it that
/// the one member was read quiet, while that member owns no mob
/// and the host reads the mob's own `idle`, and reads the same answer once
/// that member owns a mob with a member and the host reads the composed
/// `idle`.
#[tokio::test(flavor = "multi_thread")]
async fn on_a_console_without_an_administrator_nobody_reads_a_loaded_mobs_standing() {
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
    let at_rest = stood(&host, &launch_mob, "idle").await;
    assert!(
        at_rest.get("composed").is_none(),
        "the mob's own idle carries no mark: {at_rest}"
    );
    assert_eq!(
        listed_on_the_console(&app, &launch_mob).await,
        ["planner"],
        "the caller is shown the launch mob's one member"
    );
    let with_nothing_below = standing_bytes_on_the_console(&app, &launch_mob).await;
    assert_eq!(
        result_of(&with_nothing_below),
        Some(withheld_beside_the_members_shown(&launch_mob, "idle", 1)),
        "the one caller of a Console without a sign-in is no administrator: it reads the \
         withheld word, and the one member it is shown read quiet"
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
        standing_bytes_on_the_console(&app, &launch_mob).await,
        with_nothing_below,
        "the same status and bytes whether a mob below exists or not"
    );
    drop(app);
    shut_down(&host, &[helper.as_str()]).await;
}

/// A mob that is not loaded when the standing reads the records, and is
/// loaded before the mob set is asked, is answered by its actor: that
/// answer is no word of the records, and a caller who is no administrator
/// is not handed it.
///
/// The row holds the read between the two (the family's test seam) and
/// loads the mob in the hold with a `get` of the host. Every caller here is
/// told the mob's state:
///
/// - without the load in the hold, a caller who is no administrator reads
///   the word of the records, and nothing is loaded;
/// - with the load in the hold, that caller reads the withheld answer;
/// - with the load in the hold, an administrator reads the loaded mob's
///   own answer, with its counts;
/// - a mob destroyed inside the hold is refused to a caller who is no
///   administrator with the refusal of an id the host never had (the code,
///   the message and the data, with the id put in);
/// - with the load in the hold and the loaded mob's observation held past
///   the bound of a standing's answer, that caller reads the withheld
///   answer.
///
/// Not rowed: a read the mob set itself refuses (a set that stood down).
#[tokio::test]
async fn a_mob_loaded_between_the_records_read_and_the_ask_is_not_answered_as_a_word_of_the_records()
 {
    use crate::rpc::mob_hosting::StandingCaller;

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
    let second_id = MobId::from(second.as_str());
    let set = set_of(&host);
    let not_loaded = || async {
        set.mob_inventory()
            .await
            .expect("the inventory reads")
            .dormant
            .contains(&second_id)
    };
    let caller = |administrator: bool| StandingCaller {
        administrator,
        told_the_mobs_state: true,
    };

    // The control: no load in the hold.
    set.unload_idle_mobs_for_tests().await;
    assert!(not_loaded().await, "the mob is not loaded");
    {
        let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("standing", &second);
        let late = standing_for(&host, &second, caller(false));
        tokio::pin!(late);
        until_held(late.as_mut(), &hold).await;
        hold.release.notify_one();
        let answer = tokio::time::timeout(Duration::from_mins(1), late)
            .await
            .expect("the held standing answers");
        assert_eq!(
            answer,
            json!({"mob_id": second, "standing": "dormant"}),
            "a mob still not loaded at the ask is answered the word of the records"
        );
        assert!(not_loaded().await, "the standing read loaded nothing");
    }

    for administrator in [false, true] {
        let case = if administrator {
            "an administrator"
        } else {
            "a caller who is no administrator"
        };
        set.unload_idle_mobs_for_tests().await;
        assert!(not_loaded().await, "{case}: the mob is not loaded again");
        let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("standing", &second);
        let late = standing_for(&host, &second, caller(administrator));
        tokio::pin!(late);
        until_held(late.as_mut(), &hold).await;

        // The host's `get` loads the mob while the read is held.
        result(&host, "meta/mobs/get", json!({"mob_id": second})).await;
        assert!(
            !not_loaded().await,
            "{case}: the fixture of this row is a mob loaded inside the hold"
        );
        hold.release.notify_one();
        let answer = tokio::time::timeout(Duration::from_mins(1), late)
            .await
            .expect("the held standing answers");
        let of_the_loaded_mob =
            result(&host, "meta/mobs/standing", json!({"mob_id": second})).await;
        assert_eq!(
            of_the_loaded_mob["counts"],
            zero_counts(),
            "{case}: the fixture of this row is a loaded mob whose actor answers: \
             {of_the_loaded_mob}"
        );
        if administrator {
            assert_eq!(
                answer["counts"],
                zero_counts(),
                "{case} reads the loaded mob's own answer, with its counts: {answer}"
            );
        } else {
            assert_eq!(
                answer,
                withheld(&second),
                "{case} is not handed an actor's answer as a word of the records"
            );
        }
    }

    // A mob destroyed inside the hold: a caller who is told the state is
    // refused as for an id the host never had. The mob is one of its own,
    // so the steps on the other mob do not depend on this one.
    let third = id("t");
    result(
        &host,
        "meta/mobs/create",
        json!({"mob_config": config(&third)}),
    )
    .await;
    let third_id = MobId::from(third.as_str());
    set.unload_idle_mobs_for_tests().await;
    assert!(
        set.mob_inventory()
            .await
            .expect("the inventory reads")
            .dormant
            .contains(&third_id),
        "the fixture of this step is a second mob that is not loaded"
    );
    let never = id("n");
    let of_an_id_no_mob_has = standing_asked_for(&host, &never, caller(false))
        .await
        .expect_err("an id the host does not have is refused");
    {
        let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("standing", &third);
        let late = standing_asked_for(&host, &third, caller(false));
        tokio::pin!(late);
        tokio::time::timeout(Duration::from_mins(1), async {
            loop {
                tokio::select! {
                    answer = &mut late => {
                        panic!("the request answered before it was held: {answer:?}")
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
        .expect("the request reads the records and reaches the hold");
        result(&host, "meta/mobs/destroy", json!({"mob_id": third})).await;
        hold.release.notify_one();
        let refused = tokio::time::timeout(Duration::from_mins(1), late)
            .await
            .expect("the held standing answers")
            .expect_err("a mob destroyed inside the hold is refused");
        assert_eq!(
            (
                refused.code,
                refused.message.replace(&third, &never),
                refused
                    .data
                    .map(|data| data.to_string().replace(&third, &never)),
            ),
            (
                of_an_id_no_mob_has.code,
                of_an_id_no_mob_has.message,
                of_an_id_no_mob_has.data.map(|data| data.to_string()),
            ),
            "the refusal of a mob that is gone is the refusal of an id the host never had"
        );
    }

    // The mob loaded inside the hold, and its actor's observation held past
    // the bound of a standing's answer: the set's typed read gives no
    // answer in time, and a caller who is no administrator reads the
    // withheld answer.
    set.unload_idle_mobs_for_tests().await;
    assert!(not_loaded().await, "the mob is not loaded again");
    {
        let hold = crate::rpc::mob_hosting::destroy_seam::hold_the_next("standing", &second);
        let late = standing_for(&host, &second, caller(false));
        tokio::pin!(late);
        until_held(late.as_mut(), &hold).await;
        result(&host, "meta/mobs/get", json!({"mob_id": second})).await;
        assert!(
            !not_loaded().await,
            "the fixture of this step is a mob loaded inside the hold"
        );
        let (reached, release) =
            meerkat_mob::MobHandle::arm_idle_observation_test_gate(second_id.clone());
        hold.release.notify_one();
        let answer = tokio::time::timeout(Duration::from_mins(1), late)
            .await
            .expect("the held standing answers");
        tokio::time::timeout(Duration::from_secs(1), reached)
            .await
            .expect("the read reached the mob's observation before it gave up")
            .expect("the observation's gate was reached");
        drop(release);
        assert_eq!(
            answer,
            withheld(&second),
            "a typed read that does not answer within the bound is the withheld answer"
        );
    }
    drop(set);
    shut_down(&host, &[&second]).await;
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
///
/// What judges the store here is the host's own read of its stores after
/// the start (the mob set's sweep, a task of the set), not the row's `get`.
/// A `get` loads a mob only when its creator reads as the host, and after a
/// restart the creator of this mob is in no record of the host and cannot
/// be read from a store that does not open (the mob set's read of it
/// answers "not known"). In the row before this one the mob was created by
/// the same process, so the host's record holds its creator and the `get`'s
/// own load quarantines the store.
///
/// The row reads the entry until it is `quarantined`, under a hang guard.
/// So it shows that the host quarantines such a store with no request
/// loading it. It does not show when: it would also pass if the sweep asked
/// the store again before it loaded it. That the sweep loads a store that
/// cannot be read at its first ask, and does not ask it again, is pinned in
/// the mob set's own rows (meerkat-mob-mcp,
/// `a_dormant_store_that_cannot_be_read_is_loaded_at_its_first_ask_and_quarantined`
/// and
/// `a_dormant_store_whose_read_fails_untyped_is_loaded_at_once_and_not_asked_again`).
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
    let read = got_once_quarantined(&host, &second).await;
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
