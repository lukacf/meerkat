//! The console methods that seat a member under a name or record something
//! under one (a new member, a fork's child, the agents of a create, a
//! WorkGraph target) answer a caller the access rules refuse with the rules'
//! refusal, alike for a name a member hidden from the caller holds and for
//! a name no member holds, each spelled as the caller spelled it. A caller
//! the rules allow is answered `unknown identity` for the hidden name (for
//! a topology apply's end, in the topology's words for an end no member
//! holds), and nothing is seated or recorded under it for either caller.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use meerkat_core::types::SessionId;
use serde_json::{Value, json};

use super::console_private_side_chat_tests::{
    alice_claims, bearer, bob_claims, enforced_console, fork_on_console, root_claims,
};
use super::console_side_chat_tests::{persistent_gateway_runtime_in, seeded_member};
use super::*;
use crate::access::{AccessControlConfig, AccessRule};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const ALICE: &str = "alice@example.test";
const BOB: &str = "bob@example.test";
/// The member every row forks from, visible to both people.
const SOURCE: &str = "alpha";
/// A side chat private to Alice: hidden from Bob.
const HIDDEN: &str = "alpha-side";
/// A name no member holds and no record knows.
const NOBODY: &str = "never-recorded";

/// The answer of the console RPC `method` with `params` for the holder of
/// `bearer`.
async fn rpc_answer(app: &Router, bearer: &str, method: &str, params: Value) -> Value {
    use tower::ServiceExt;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(axum::body::Body::from(
                    json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
                        .to_string(),
                ))
                .expect("rpc request"),
        )
        .await
        .expect("rpc response");
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).unwrap_or(Value::Null)
}

/// Enforced rules: Alice may do everything to every agent, with or without
/// one; Bob is given `bob`.
fn rules_with(bob: Vec<AccessRule>) -> AccessControlConfig {
    let mut rules = vec![AccessRule {
        id: "alice-does-everything".to_string(),
        subjects: vec![ALICE.to_string()],
        actions: vec!["*".to_string()],
        ..AccessRule::default()
    }];
    rules.extend(bob);
    AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules,
        ..AccessControlConfig::default()
    }
}

/// Bob may view every agent and nothing else: the rules refuse him a seat,
/// a create and a WorkGraph change.
fn bob_is_refused() -> AccessControlConfig {
    rules_with(vec![AccessRule {
        id: "bob-views-every-agent".to_string(),
        subjects: vec![BOB.to_string()],
        actions: vec!["agent.view".to_string()],
        agents: vec!["*".to_string()],
        ..AccessRule::default()
    }])
}

/// Bob may do everything, with or without an agent.
fn bob_is_allowed() -> AccessControlConfig {
    rules_with(vec![AccessRule {
        id: "bob-does-everything".to_string(),
        subjects: vec![BOB.to_string()],
        actions: vec!["*".to_string()],
        ..AccessRule::default()
    }])
}

/// Bob may view every agent, and seat a member under exactly `name`.
fn bob_may_seat_exactly(name: &str) -> AccessControlConfig {
    let mut config = bob_is_refused();
    config.rules.push(AccessRule {
        id: "bob-seats-one-name".to_string(),
        subjects: vec![BOB.to_string()],
        actions: vec!["agent.spawn".to_string()],
        agents: vec![name.to_string()],
        ..AccessRule::default()
    });
    config
}

/// One runtime with [`SOURCE`] seated and [`HIDDEN`] forked from it by
/// Alice, and the console of that runtime under `config` for each of
/// `configs`, in order. Every console requires sign-in.
async fn consoles(
    mob_id: &str,
    configs: Vec<AccessControlConfig>,
) -> TestResult<(tempfile::TempDir, MobRuntime, Vec<Router>)> {
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), mob_id, "", "").await?;
    seeded_member(&runtime, "worker", SOURCE, &[]).await?;
    let mut apps = Vec::new();
    for config in configs {
        apps.push(console_json_router_with_state(enforced_console(
            &runtime,
            Some(AccessController::new(config)?),
        )));
    }
    let first = apps.first().ok_or("at least one console")?;
    let forked = fork_on_console(first, Some(&bearer(alice_claims())), SOURCE, HIDDEN).await;
    if !forked["error"].is_null() {
        return Err(format!("the side chat was not forked: {forked}").into());
    }
    Ok((state, runtime, apps))
}

/// The requests of one method that name `name` in its recorded field: once,
/// and where the method takes one, also under a second spelling of the same
/// member.
fn requests_naming(method: &str, name: &str) -> Vec<Value> {
    match method {
        "meta/ensure_member" => vec![
            json!({ "role": "worker", "agent_identity": name }),
            json!({ "role": "worker", "agent_identity": name, "member_id": name }),
        ],
        "meta/spawn_helper" => {
            let helper = |second: bool| {
                let mut params = json!({
                    "agent_identity": name,
                    "task": "Say ok.",
                    "options": { "role": "worker" },
                    "result_label": "answer",
                    "max_text_bytes": 1024,
                });
                if second {
                    params["member_id"] = json!(name);
                }
                params
            };
            vec![helper(false), helper(true)]
        }
        "meta/attach_existing_session" => {
            let session = SessionId::new().to_string();
            vec![
                json!({ "role": "worker", "agent_identity": name, "session_id": session }),
                json!({
                    "role": "worker",
                    "agent_identity": name,
                    "agent_id": name,
                    "session_id": session,
                }),
            ]
        }
        "meta/fork_member" => vec![json!({ "source_member_id": SOURCE, "agent_identity": name })],
        "meta/fork_helper" => vec![json!({
            "source_member_id": SOURCE,
            "agent_identity": name,
            "task": "Say ok.",
            "result_label": "answer",
            "max_text_bytes": 1024,
        })],
        crate::rpc::identity_methods::IDENTITY_CREATE => vec![
            json!({ "agents": [{ "name": name, "profile": "worker" }] }),
            json!({ "agents": [
                { "name": "a-new-name", "profile": "worker" },
                { "name": name, "profile": "worker" },
            ]}),
        ],
        "meta/workgraph/goal/create" => vec![json!({
            "title": "A goal",
            "target": { "identity": name },
        })],
        "meta/workgraph/attention/reassign" | "meta/workgraph/attention/break_glass_reassign" => {
            vec![json!({
                "item_id": "item-1",
                "target": { "identity": name },
                "reason": "handover",
            })]
        }
        other => panic!("no request for {other}"),
    }
}

/// For each of `methods`, Bob's answers on `app` to the same request naming
/// [`HIDDEN`] and naming [`NOBODY`] must be the same bytes once the name is
/// masked, and the answer for [`NOBODY`] must be the rules' refusal of
/// `action`. What differs is added to `wrong`.
async fn compare_refused(app: &Router, methods: &[&str], action: &str, wrong: &mut Vec<String>) {
    let bob = bearer(bob_claims());
    for method in methods {
        let hidden_requests = requests_naming(method, HIDDEN);
        let absent_requests = requests_naming(method, NOBODY);
        for (index, (hidden_request, absent_request)) in
            hidden_requests.into_iter().zip(absent_requests).enumerate()
        {
            let hidden = rpc_answer(app, &bob, method, hidden_request).await;
            let absent = rpc_answer(app, &bob, method, absent_request).await;
            if index == 0
                && (absent["error"]["code"] != json!(ACCESS_DENIED_RPC_CODE)
                    || absent["error"]["message"] != json!(format!("access denied: {action}"))
                    || !absent["result"].is_null())
            {
                wrong.push(format!(
                    "{method}: a name no member holds is not refused {action} by the rules: \
                     {absent}"
                ));
            }
            if hidden.to_string().replace(HIDDEN, "<member>")
                != absent.to_string().replace(NOBODY, "<member>")
            {
                wrong.push(format!(
                    "{method} (request {index}): the hidden name is not answered as a name no \
                     member holds: hidden {hidden}, absent {absent}"
                ));
            }
        }
    }
}

/// Whether the mob of `runtime` seats a member named `name`.
async fn seated(runtime: &MobRuntime, name: &str) -> TestResult<bool> {
    Ok(runtime
        .handle()
        .get_member(&AgentIdentity::from(name))
        .await?
        .is_some())
}

const SEAT_METHODS: [&str; 3] = [
    "meta/ensure_member",
    "meta/spawn_helper",
    "meta/attach_existing_session",
];
const FORK_METHODS: [&str; 2] = ["meta/fork_member", "meta/fork_helper"];
const WORKGRAPH_METHODS: [&str; 3] = [
    "meta/workgraph/goal/create",
    "meta/workgraph/attention/reassign",
    "meta/workgraph/attention/break_glass_reassign",
];

/// A seat under a name: an ensure, a helper spawn, an attach.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_under_a_hidden_name_is_refused_by_the_rules_as_under_a_name_no_member_holds()
-> TestResult {
    let (_state, _runtime, apps) = consoles("seat-refused", vec![bob_is_refused()]).await?;
    let mut wrong = Vec::new();
    compare_refused(&apps[0], &SEAT_METHODS, "agent.spawn", &mut wrong).await;
    assert!(wrong.is_empty(), "a seat under a name: {wrong:#?}");
    Ok(())
}

/// A fork whose child takes the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_whose_child_takes_a_hidden_name_is_refused_by_the_rules_as_for_a_name_no_member_holds()
-> TestResult {
    let (_state, _runtime, apps) = consoles("fork-refused", vec![bob_is_refused()]).await?;
    let mut wrong = Vec::new();
    compare_refused(&apps[0], &FORK_METHODS, "agent.spawn", &mut wrong).await;
    assert!(wrong.is_empty(), "a fork's child: {wrong:#?}");
    Ok(())
}

/// A create of long-term agents, one of them under the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_create_under_a_hidden_name_is_refused_by_the_rules_as_under_a_name_no_agent_holds()
-> TestResult {
    let (_state, _runtime, apps) = consoles("create-refused", vec![bob_is_refused()]).await?;
    let mut wrong = Vec::new();
    compare_refused(
        &apps[0],
        &[crate::rpc::identity_methods::IDENTITY_CREATE],
        crate::access::ACTION_AGENT_IDENTITY_CREATE,
        &mut wrong,
    )
    .await;
    assert!(wrong.is_empty(), "an agent create: {wrong:#?}");
    Ok(())
}

/// A WorkGraph goal or attention binding aimed at the name, in its identity
/// form.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_workgraph_target_naming_a_hidden_member_is_refused_by_the_rules_as_a_name_no_member_holds()
-> TestResult {
    let (_state, _runtime, apps) = consoles("workgraph-refused", vec![bob_is_refused()]).await?;
    let mut wrong = Vec::new();
    compare_refused(
        &apps[0],
        &WORKGRAPH_METHODS,
        crate::access::ACTION_WORKGRAPH_MANAGE,
        &mut wrong,
    )
    .await;
    assert!(wrong.is_empty(), "a WorkGraph target: {wrong:#?}");
    Ok(())
}

/// What stays: a caller the rules allow, and a caller of a console whose
/// rules are off, is answered `unknown identity` for the hidden name by
/// every one of these methods, with the name as the caller spelled it and
/// nothing else in the error; the hidden member stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_the_rules_allow_is_answered_unknown_identity_for_a_hidden_name_as_before()
-> TestResult {
    let (_state, runtime, apps) = consoles(
        "allowed-unknown",
        vec![bob_is_allowed(), AccessControlConfig::default()],
    )
    .await?;
    let bob = bearer(bob_claims());
    let owner_of_hidden = |runtime: &MobRuntime| {
        let handle = runtime.handle();
        async move {
            handle
                .list_members()
                .await
                .into_iter()
                .find(|member| member.agent_identity.as_str() == HIDDEN)
                .and_then(|member| {
                    member
                        .labels
                        .get(super::console_private_side_chat_tests::PRIVATE_TO)
                        .cloned()
                })
        }
    };
    let owner_before = owner_of_hidden(&runtime).await;
    assert!(
        owner_before.is_some(),
        "the hidden member is private to a person"
    );
    let expected = serde_json::to_value(unknown_identity_rpc_error(HIDDEN))?;
    let mut wrong = Vec::new();
    let every_method: Vec<&str> = SEAT_METHODS
        .iter()
        .chain(&FORK_METHODS)
        .chain(&WORKGRAPH_METHODS)
        .copied()
        .chain([crate::rpc::identity_methods::IDENTITY_CREATE])
        .collect();
    for (console, app) in ["rules that allow", "rules that are off"].iter().zip(&apps) {
        for method in &every_method {
            for request in requests_naming(method, HIDDEN) {
                let answer = rpc_answer(app, &bob, method, request).await;
                if answer["error"] != expected || !answer["result"].is_null() {
                    wrong.push(format!("{console}, {method}: {answer}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "an allowed caller: {wrong:#?}");
    assert_eq!(
        owner_of_hidden(&runtime).await,
        owner_before,
        "the hidden member stays its owner's"
    );
    Ok(())
}

/// A topology apply that wires `name` to the source member.
fn apply_naming(name: &str) -> Value {
    apply_under(name, &format!("wire-{name}"))
}

/// A topology apply that wires `name` to the source member, under the
/// idempotency key `key`.
fn apply_under(name: &str, key: &str) -> Value {
    json!({
        "expected_revision": 0,
        "idempotency_key": key,
        "operations": [{
            "action": "connect",
            "edge": { "a": { "identity": name }, "b": { "identity": SOURCE } },
        }],
    })
}

/// Bob's answers on `app` to a topology apply naming [`HIDDEN`] and naming
/// [`NOBODY`], each with the name masked.
async fn apply_answers(app: &Router) -> (String, String) {
    let bob = bearer(bob_claims());
    let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;
    let hidden = rpc_answer(app, &bob, method, apply_naming(HIDDEN)).await;
    let absent = rpc_answer(app, &bob, method, apply_naming(NOBODY)).await;
    (
        hidden.to_string().replace(HIDDEN, "<member>"),
        absent.to_string().replace(NOBODY, "<member>"),
    )
}

/// `config` with one more rule for Bob: `actions` on `agents`.
fn bob_also(
    mut config: AccessControlConfig,
    id: &str,
    actions: &[&str],
    agents: &[&str],
) -> AccessControlConfig {
    config.rules.push(AccessRule {
        id: id.to_string(),
        subjects: vec![BOB.to_string()],
        actions: actions.iter().map(ToString::to_string).collect(),
        agents: agents.iter().map(ToString::to_string).collect(),
        ..AccessRule::default()
    });
    config
}

/// One runtime with [`SOURCE`] seated and [`HIDDEN`] forked from it by
/// Alice, its console under `config` with topology control by `controller`,
/// and that control's handle. The console requires sign-in.
async fn topology_console(
    mob_id: &str,
    config: AccessControlConfig,
    controller: crate::topology_control::TopologyController,
) -> TestResult<(
    tempfile::TempDir,
    MobRuntime,
    Router,
    crate::topology_control::TopologyRuntimeHandle,
)> {
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), mob_id, "", "").await?;
    seeded_member(&runtime, "worker", SOURCE, &[]).await?;
    let topology = crate::topology_control::TopologyRuntimeHandle::new(
        runtime.handle(),
        None,
        std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::BTreeSet::new())),
        controller,
        None,
        false,
    );
    let mut console = enforced_console(&runtime, Some(AccessController::new(config)?));
    console.topology = Some(topology.clone());
    let app = console_json_router_with_state(console);
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), SOURCE, HIDDEN).await;
    if !forked["error"].is_null() {
        return Err(format!("the side chat was not forked: {forked}").into());
    }
    Ok((state, runtime, app, topology))
}

/// The page of the topology's operation records the holder of `bearer`
/// reads on `app`.
async fn operation_records_page(app: &Router, bearer: &str) -> TestResult<Value> {
    let answer = rpc_answer(
        app,
        bearer,
        crate::rpc::topology_methods::TOPOLOGY_AUDIT_METHOD,
        json!({}),
    )
    .await;
    if !answer["error"].is_null() {
        return Err(format!("the operation records were not read: {answer}").into());
    }
    Ok(answer["result"].clone())
}

/// The names of the ends of every operation record on `page`.
fn page_endpoints(page: &Value) -> Vec<String> {
    let mut names = Vec::new();
    for record in page["records"].as_array().into_iter().flatten() {
        for operation in record["operations"].as_array().into_iter().flatten() {
            for end in ["a", "b"] {
                if let Some(name) = operation["edge"][end]["identity"].as_str() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

/// A topology apply on a console with topology control: a caller the rules
/// refuse reads the rules' refusal for an endpoint a hidden member holds as
/// for a name no member holds. Each refused apply is kept in the topology's
/// operation records as a denied one that holds no operation: neither name
/// is stored, and nothing derived from one (the two names under one
/// idempotency key leave records of one operation id).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topology_apply_naming_a_hidden_endpoint_is_refused_by_the_rules_as_a_name_no_member_holds()
-> TestResult {
    let (_state, _runtime, app, topology) = topology_console(
        "apply-refused",
        bob_is_refused(),
        crate::topology_control::TopologyController::default(),
    )
    .await?;

    let (hidden, absent) = apply_answers(&app).await;
    assert!(
        absent.contains("\"code\":-32030") && absent.contains("access denied: topology."),
        "a name no member holds is refused by the rules: {absent}"
    );
    assert_eq!(
        hidden, absent,
        "the hidden endpoint against a name no member holds"
    );
    let bob = bearer(bob_claims());
    let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;
    for name in [HIDDEN, NOBODY] {
        rpc_answer(&app, &bob, method, apply_under(name, "one-key")).await;
    }

    let records = topology
        .controller()
        .all_operation_records_after(None)
        .await
        .map_err(|error| error.to_string())?
        .records;
    assert_eq!(
        records.len(),
        4,
        "each refused apply leaves one record, the hidden member's alike: {records:?}"
    );
    assert!(
        records.iter().all(|record| {
            record.operations.is_empty()
                && record.status == crate::topology_control::TopologyOperationRecordStatus::Denied
        }),
        "each is a denied record that holds no operation: {records:?}"
    );
    let stored = serde_json::to_string(&records)?;
    assert!(
        !stored.contains(HIDDEN) && !stored.contains(NOBODY),
        "no record stores a name: {stored}"
    );
    let under_one_key: Vec<&str> = records
        .iter()
        .skip(2)
        .map(|record| record.operation_id.as_str())
        .collect();
    assert_eq!(
        under_one_key.first(),
        under_one_key.last(),
        "the two names under one idempotency key leave records of one operation id"
    );
    Ok(())
}

/// A caller the rules refuse the apply, who may read the topology's
/// operation records for some other agent, reads the same count of records
/// after an apply naming an endpoint a hidden member holds as after one
/// naming a name no member holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_topology_apply_moves_the_operation_records_alike_for_a_hidden_endpoint_and_a_name_no_member_holds()
-> TestResult {
    let (_state, _runtime, app, _topology) = topology_console(
        "apply-record-count",
        bob_also(
            bob_is_refused(),
            "bob-reads-the-records-of-another-agent",
            &["topology.audit"],
            &["elsewhere"],
        ),
        crate::topology_control::TopologyController::default(),
    )
    .await?;
    let bob = bearer(bob_claims());
    let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;
    let latest = |page: Value| page["latest_seq"].as_u64().ok_or("the page's latest_seq");

    let before = latest(operation_records_page(&app, &bob).await?)?;
    let refused = rpc_answer(&app, &bob, method, apply_naming(NOBODY)).await;
    assert_eq!(
        refused["error"]["code"],
        json!(ACCESS_DENIED_RPC_CODE),
        "{refused}"
    );
    let after_a_free_name = latest(operation_records_page(&app, &bob).await?)?;
    rpc_answer(&app, &bob, method, apply_naming(HIDDEN)).await;
    let page = operation_records_page(&app, &bob).await?;
    let after_a_hidden_name = latest(page.clone())?;

    assert_eq!(
        after_a_free_name - before,
        1,
        "control: the refused apply of a name no member holds leaves one record"
    );
    assert_eq!(
        after_a_hidden_name - after_a_free_name,
        after_a_free_name - before,
        "the refused apply of a hidden endpoint moves the records as that of a name no member \
         holds"
    );
    assert!(
        page_endpoints(&page).is_empty(),
        "the caller is shown neither record: {page}"
    );
    Ok(())
}

/// A caller who may view the topology and read its operation records, and
/// may not wire a name, reads the rules' refusal, which carries the name as
/// sent, for an endpoint a hidden member holds as for a name no member
/// holds, and its page of the records shows the same after either: neither
/// record, both counted. The two records hold no operation and are shown
/// to an access administrator, and to nobody for seeing the member: not to
/// the person the hidden member is private to. A refused apply whose ends
/// all name agents the records know keeps its record with its names, shown
/// as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_topology_apply_of_a_name_the_records_do_not_know_is_recorded_without_it_for_administrators_only()
-> TestResult {
    let mut config = bob_also(
        bob_also(
            bob_is_refused(),
            "bob-reads-the-topology",
            &["topology.view", "topology.audit"],
            &["*"],
        ),
        "bob-wires-the-source",
        &["topology.connect"],
        &[SOURCE],
    );
    // Alice, whom the hidden member is private to, may do everything to
    // every agent and read every record of the topology, and administers
    // no access.
    if let Some(alice) = config.rules.first_mut() {
        alice.actions = vec!["agent.*".to_string(), "topology.*".to_string()];
    }
    let (_state, runtime, app, _topology) = topology_console(
        "apply-record-readers",
        config,
        crate::topology_control::TopologyController::default(),
    )
    .await?;
    let bob = bearer(bob_claims());
    let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;

    let hidden = rpc_answer(&app, &bob, method, apply_naming(HIDDEN)).await;
    let after_hidden = operation_records_page(&app, &bob).await?;
    let absent = rpc_answer(&app, &bob, method, apply_naming(NOBODY)).await;
    let after_absent = operation_records_page(&app, &bob).await?;
    let absent = absent.to_string().replace(NOBODY, "<member>");
    assert!(
        absent.contains("\"code\":-32030")
            && absent.contains("access denied: topology.connect")
            && absent.contains("\"resource\":\"<member>\""),
        "a name no member holds is refused by the rules, by name: {absent}"
    );
    assert_eq!(
        hidden.to_string().replace(HIDDEN, "<member>"),
        absent,
        "the hidden endpoint against a name no member holds"
    );
    assert_eq!(
        (
            after_hidden["records"].clone(),
            after_hidden["latest_seq"].clone(),
            after_absent["records"].clone(),
            after_absent["latest_seq"].clone(),
        ),
        (json!([]), json!(1), json!([]), json!(2)),
        "the caller's page shows neither record and counts each: {after_hidden} {after_absent}"
    );

    let owners = operation_records_page(&app, &bearer(alice_claims())).await?;
    assert_eq!(
        owners["records"],
        json!([]),
        "seeing the member shows nobody its record: {owners}"
    );
    let administrators = operation_records_page(&app, &bearer(root_claims())).await?;
    let shown = administrators["records"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        shown.len(),
        2,
        "an administrator is shown both: {administrators}"
    );
    assert!(
        shown
            .iter()
            .all(|record| record["operations"] == json!([]) && record["status"] == json!("denied")),
        "each is a denied record that holds no operation: {administrators}"
    );
    let page = administrators.to_string();
    assert!(
        !page.contains(HIDDEN) && !page.contains(NOBODY),
        "no record stores a name: {page}"
    );

    // What stays: both ends name agents the records know.
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let known = rpc_answer(&app, &bob, method, apply_naming("beta")).await;
    assert_eq!(known["error"]["data"]["resource"], json!("beta"), "{known}");
    let callers = page_endpoints(&operation_records_page(&app, &bob).await?);
    assert!(
        callers.iter().any(|name| name == "beta") && callers.iter().any(|name| name == SOURCE),
        "the caller is shown its refused apply between two agents the records know, by name: \
         {callers:?}"
    );
    Ok(())
}

/// A person the rules grant the administration of access, from whom the
/// member is hidden all the same, is shown the records of both refused
/// applies: each holds no operation and no name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_access_administrator_by_rule_reads_the_record_of_a_refused_topology_apply_without_a_name()
-> TestResult {
    let config = bob_also(
        bob_also(
            bob_is_refused(),
            "bob-administers-access",
            &["access.admin"],
            &[],
        ),
        "bob-reads-the-records-of-another-agent",
        &["topology.audit"],
        &["elsewhere"],
    );
    let (_state, _runtime, app, _topology) = topology_console(
        "apply-record-rule-administrator",
        config,
        crate::topology_control::TopologyController::default(),
    )
    .await?;
    let bob = bearer(bob_claims());
    let member = |name: &str| json!({ "identity": name });
    assert_eq!(
        rpc_answer(&app, &bob, "meta/get_member", member(HIDDEN))
            .await
            .to_string()
            .replace(HIDDEN, "<member>"),
        rpc_answer(&app, &bob, "meta/get_member", member(NOBODY))
            .await
            .to_string()
            .replace(NOBODY, "<member>"),
        "control: the member is hidden from this administrator"
    );

    let (hidden, absent) = apply_answers(&app).await;
    assert!(
        absent.contains("\"code\":-32030") && absent.contains("access denied: topology."),
        "a name no member holds is refused by the rules: {absent}"
    );
    assert_eq!(
        hidden, absent,
        "the hidden endpoint against a name no member holds"
    );

    let page = operation_records_page(&app, &bob).await?;
    let shown = page["records"].as_array().cloned().unwrap_or_default();
    assert_eq!(shown.len(), 2, "the administrator is shown both: {page}");
    assert!(
        shown
            .iter()
            .all(|record| record["operations"] == json!([]) && record["status"] == json!("denied")),
        "each is a denied record that holds no operation: {page}"
    );
    let page = page.to_string();
    assert!(
        !page.contains(HIDDEN) && !page.contains(NOBODY),
        "no record stores a name: {page}"
    );
    Ok(())
}

/// When the record of a refused apply cannot be written, the caller reads
/// that failure for an endpoint a hidden member holds as for a name no
/// member holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_topology_apply_whose_record_cannot_be_written_answers_alike_for_a_hidden_endpoint()
-> TestResult {
    let records = tempfile::tempdir()?;
    let store = records.path().join("topology");
    let controller = crate::topology_control::TopologyController::load_or_default(
        crate::topology_control::TopologyControlPolicy::default(),
        store.join("intent.json"),
    )
    .map_err(|error| error.to_string())?;
    let (_state, _runtime, app, _topology) =
        topology_console("apply-record-write-fails", bob_is_refused(), controller).await?;
    // The directory of the records becomes a file: no record can be written.
    std::fs::remove_dir_all(&store)?;
    std::fs::write(&store, b"")?;

    let (hidden, absent) = apply_answers(&app).await;
    assert!(
        absent.contains("\"error\"") && !absent.contains("access denied"),
        "control: the caller reads the failed write, not the rules' refusal: {absent}"
    );
    assert_eq!(
        hidden, absent,
        "the hidden endpoint against a name no member holds"
    );
    Ok(())
}

/// Rules that allow the topology's actions under exact names. A plan and
/// an apply whose end is a name a member hidden from the caller holds are
/// answered the same bytes as the same request for a name no member holds,
/// under every rule shape: the rules judge the end as the caller spelled
/// it, and the topology answers it as it answers an end no member holds.
/// Under an allow of exactly the names neither answer is the rules'
/// refusal. Each request leaves the same count of operation records for
/// the one name as for the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topology_plan_and_apply_answer_a_hidden_end_as_a_name_no_member_holds_under_every_rule_shape()
-> TestResult {
    let shapes = rule_shapes(
        &[BOB],
        &["agent.view", "topology.*"],
        &[HIDDEN, NOBODY, SOURCE],
    );
    let state = tempfile::tempdir()?;
    let runtime =
        persistent_gateway_runtime_in(state.path(), "topology-shapes-alike", "", "").await?;
    seeded_member(&runtime, "worker", SOURCE, &[]).await?;
    let mut consoles = Vec::new();
    for (index, (_, config, _)) in shapes.iter().enumerate() {
        // A topology that takes an apply, so a request for an end no member
        // holds is answered by the topology itself.
        let controller = crate::topology_control::TopologyController::load_or_default(
            crate::topology_control::TopologyControlPolicy {
                mode: crate::topology_control::TopologyControlMode::Editable,
                ..crate::topology_control::TopologyControlPolicy::default()
            },
            state.path().join(format!("topology-intent-{index}.json")),
        )
        .map_err(|error| error.to_string())?;
        let topology = crate::topology_control::TopologyRuntimeHandle::new(
            runtime.handle(),
            None,
            std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::BTreeSet::new())),
            controller,
            None,
            false,
        );
        let mut console = enforced_console(&runtime, Some(AccessController::new(config.clone())?));
        console.topology = Some(topology.clone());
        consoles.push((console_json_router_with_state(console), topology));
    }
    let forking = console_json_router_with_state(enforced_console(
        &runtime,
        Some(AccessController::new(bob_is_allowed())?),
    ));
    let forked = fork_on_console(&forking, Some(&bearer(alice_claims())), SOURCE, HIDDEN).await;
    assert!(forked["error"].is_null(), "the side chat opens: {forked}");

    let bob = bearer(bob_claims());
    let request = |method: &str, name: &str| {
        let mut request = apply_naming(name);
        if method == crate::rpc::topology_methods::TOPOLOGY_PLAN_METHOD
            && let Some(request) = request.as_object_mut()
        {
            request.remove("idempotency_key");
        }
        request
    };
    let mut wrong = Vec::new();
    for ((shape, _, refused), (app, topology)) in shapes.iter().zip(&consoles) {
        for method in [
            crate::rpc::topology_methods::TOPOLOGY_PLAN_METHOD,
            crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD,
        ] {
            let mut answers = Vec::new();
            let mut records = Vec::new();
            for name in [HIDDEN, NOBODY] {
                let before = topology
                    .controller()
                    .all_operation_records_after(None)
                    .await
                    .map_err(|error| error.to_string())?
                    .records
                    .len();
                let answer = rpc_answer(app, &bob, method, request(method, name)).await;
                let after = topology
                    .controller()
                    .all_operation_records_after(None)
                    .await
                    .map_err(|error| error.to_string())?
                    .records
                    .len();
                answers.push(answer.to_string().replace(name, "<member>"));
                records.push(after - before);
            }
            let (hidden, absent) = (&answers[0], &answers[1]);
            println!(
                "ROW: {shape}, {method}: hidden {hidden} ({} records)",
                records[0]
            );
            println!(
                "ROW: {shape}, {method}: absent {absent} ({} records)",
                records[1]
            );
            if hidden != absent {
                wrong.push(format!("{shape}, {method}:\n  {hidden}\n  {absent}"));
            }
            if absent.contains("access denied") != *refused {
                wrong.push(format!(
                    "{shape}, {method}: refused by the rules {}, expected {refused}: {absent}",
                    !refused
                ));
            }
            // Each request leaves the same count of operation records for
            // the one name as for the other, refused by the rules or not.
            if records[0] != records[1] {
                wrong.push(format!(
                    "{shape}, {method}: the hidden end leaves {} operation records, the name no \
                     member holds {}",
                    records[0], records[1]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// A topology apply on a console with no topology control: the method is
/// not served, and every caller, refused by the rules or allowed, reads
/// that for an endpoint a hidden member holds as for a name no member
/// holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topology_apply_naming_a_hidden_endpoint_is_answered_as_a_name_no_member_holds_where_it_is_not_served()
-> TestResult {
    let (_state, _runtime, apps) =
        consoles("apply-not-served", vec![bob_is_refused(), bob_is_allowed()]).await?;
    for (caller, app) in ["refused", "allowed"].iter().zip(&apps) {
        let (hidden, absent) = apply_answers(app).await;
        assert!(absent.contains("Method not found"), "{caller}: {absent}");
        assert_eq!(hidden, absent, "{caller}");
    }
    Ok(())
}

/// What stays: on a console whose topology control takes an apply, a caller
/// the rules allow is answered, for an endpoint a hidden member holds, in
/// the words the topology answers an end no member holds in, under the name
/// as sent. The request is kept as one operation record that holds no
/// operation and no name, as the same request for a name no member holds
/// is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_the_rules_allow_is_answered_for_a_hidden_endpoint_in_the_words_of_an_end_no_member_holds()
-> TestResult {
    let intent = tempfile::tempdir()?;
    let (_state, _runtime, app, topology) = topology_console(
        "apply-allowed",
        bob_is_allowed(),
        crate::topology_control::TopologyController::load_or_default(
            crate::topology_control::TopologyControlPolicy {
                mode: crate::topology_control::TopologyControlMode::Editable,
                ..crate::topology_control::TopologyControlPolicy::default()
            },
            intent.path().join("topology-intent.json"),
        )
        .map_err(|error| error.to_string())?,
    )
    .await?;

    let answer = rpc_answer(
        &app,
        &bearer(bob_claims()),
        crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD,
        apply_naming(HIDDEN),
    )
    .await;
    assert_eq!(
        answer["error"],
        serde_json::to_value(crate::rpc::topology_methods::member_not_found_rpc_error(
            HIDDEN
        ))?,
        "{answer}"
    );
    let records = topology
        .controller()
        .all_operation_records_after(None)
        .await
        .map_err(|error| error.to_string())?
        .records;
    assert!(
        records.len() == 1 && records.iter().all(|record| record.operations.is_empty()),
        "the request is kept as one record that holds no operation: {records:?}"
    );
    let stored = serde_json::to_string(&records)?;
    assert!(
        !stored.contains(HIDDEN),
        "no record stores the name: {stored}"
    );
    Ok(())
}

/// A topology apply the topology takes is kept as a record that holds the
/// request's operations and the operation id of its receipt, whatever form
/// the record was written from at admission; so is the same apply when it
/// is answered with the receipt of the filed operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topology_apply_the_topology_takes_is_recorded_with_its_operations_and_its_receipts_operation_id()
-> TestResult {
    const OTHER: &str = "beta";
    let intent = tempfile::tempdir()?;
    let (_state, runtime, _app, topology) = topology_console(
        "apply-taken-record",
        bob_is_allowed(),
        crate::topology_control::TopologyController::load_or_default(
            crate::topology_control::TopologyControlPolicy {
                mode: crate::topology_control::TopologyControlMode::Editable,
                ..crate::topology_control::TopologyControlPolicy::default()
            },
            intent.path().join("topology-intent.json"),
        )
        .map_err(|error| error.to_string())?,
    )
    .await?;
    seeded_member(&runtime, "worker", OTHER, &[]).await?;
    let request: crate::topology_control::TopologyApplyRequest =
        serde_json::from_value(apply_under(OTHER, "wire-beta"))?;
    // The form a surface hands for the record when an end of the request
    // was one no member held at its own read, right before the apply.
    let without_operations = crate::topology_control::TopologyApplyRequest {
        operations: Vec::new(),
        ..request.clone()
    };
    let mut wrong = Vec::new();
    for case in [
        "an apply the topology takes",
        "the same apply answered with its filed receipt",
    ] {
        let receipt = topology
            .apply_recorded_in_scope(
                request.clone(),
                Some(&without_operations),
                &crate::topology_control::TopologyApplyScope::Host,
                Some(BOB),
                "local-host",
            )
            .await
            .map_err(|error| format!("fixture: {case}: {error}"))?;
        let records = topology
            .controller()
            .all_operation_records_after(None)
            .await
            .map_err(|error| error.to_string())?
            .records;
        let record = records.last().ok_or("fixture: the apply wrote a record")?;
        let stored = serde_json::to_string(record)?;
        println!(
            "ROW: {case}: status {:?}, {} operations, operation id of the receipt {}",
            record.status,
            record.operations.len(),
            record.operation_id == receipt.operation_id
        );
        if record.operations.len() != 1
            || !stored.contains(OTHER)
            || record.operation_id != receipt.operation_id
        {
            wrong.push(format!("{case}: {stored}"));
        }
    }
    println!("ROW: 2 cases, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A console with no runtime of its own serves none of these methods. A
/// caller the rules refuse reads their refusal for a seat under a hidden
/// name as under a name no member holds; a caller they allow reads
/// `unknown identity` for the hidden name; and a topology apply, which the
/// shared check does not judge, is answered alike for both names to both
/// callers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_console_with_no_runtime_answers_a_hidden_name_in_a_recorded_field_by_the_same_order()
-> TestResult {
    async fn answer(controller: &AccessController, method: &str, params: Value) -> Value {
        let view = controller.view_for_caller(Some(BOB), Some("person:bob"));
        handle_console_aggregator_rpc(
            None,
            JsonRpcRequest {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id: Some(json!(1)),
                method: method.to_string(),
                params,
            },
            true,
            false,
            None,
            Some(controller),
            Some(&view),
            &crate::console_aggregator::ConsoleSendScope::Anonymous,
            None,
        )
        .await
    }
    let controller_under = |config: AccessControlConfig| -> TestResult<AccessController> {
        let controller = AccessController::new(config)?;
        controller.record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: HIDDEN.to_string(),
            agent_id: None,
            role: None,
            labels: std::collections::BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                "person:alice".to_string(),
            )]),
        });
        Ok(controller)
    };
    let refused = controller_under(bob_is_refused())?;
    let allowed = controller_under(bob_is_allowed())?;
    assert!(
        refused
            .view_for_caller(Some(BOB), Some("person:bob"))
            .hides_agent(HIDDEN),
        "the member is hidden from the caller"
    );
    let seat = |name: &str| json!({ "role": "worker", "agent_identity": name });
    let masked = |answer: &Value, name: &str| answer.to_string().replace(name, "<member>");

    // A seat, for the caller the rules refuse.
    let hidden = answer(&refused, "meta/ensure_member", seat(HIDDEN)).await;
    let absent = answer(&refused, "meta/ensure_member", seat(NOBODY)).await;
    assert_eq!(
        absent["error"]["code"],
        json!(ACCESS_DENIED_RPC_CODE),
        "{absent}"
    );
    assert_eq!(masked(&hidden, HIDDEN), masked(&absent, NOBODY));

    // A seat, for the caller the rules allow.
    let hidden = answer(&allowed, "meta/ensure_member", seat(HIDDEN)).await;
    assert_eq!(
        hidden["error"],
        serde_json::to_value(unknown_identity_rpc_error(HIDDEN))?,
        "{hidden}"
    );

    // A topology apply, for both callers.
    for (caller, controller) in [("refused", &refused), ("allowed", &allowed)] {
        let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;
        let hidden = answer(controller, method, apply_naming(HIDDEN)).await;
        let absent = answer(controller, method, apply_naming(NOBODY)).await;
        assert_eq!(
            masked(&hidden, HIDDEN),
            masked(&absent, NOBODY),
            "{caller}: a topology apply"
        );
    }
    Ok(())
}

/// Every function that resolves the members of a request either gives the
/// refusal a recorded field is owed, after its access check, or hands the
/// resolution only methods that have no recorded field. A function that
/// calls the resolution and is not listed here fails the row until it is.
#[test]
fn every_caller_of_the_member_resolution_gives_the_recorded_refusal_or_names_no_recorded_field() {
    let source = include_str!("http_console.rs");
    let production = &source[..source
        .find("\nmod tests {")
        .expect("the inline test module")];
    // Each call site with the function that holds it and that function's
    // text from the call to its end.
    let lines: Vec<&str> = production.lines().collect();
    let function_at = |line: usize| {
        lines[..=line].iter().rev().find_map(|text| {
            let text = text
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ")
                .trim_start_matches("async ");
            text.strip_prefix("fn ")
                .and_then(|rest| rest.split(['(', '<']).next())
        })
    };
    let mut callers = std::collections::BTreeMap::new();
    for (index, text) in lines.iter().enumerate() {
        let code = text.trim_start();
        let calls = code.contains("console_rpc_resolve_members(")
            || code.contains("console_rpc_resolve_members_with(");
        if !calls || code.starts_with("//") || code.contains("fn console_rpc_resolve_members") {
            continue;
        }
        let function = function_at(index).expect("a call site is inside a function");
        let end = lines[index..]
            .iter()
            .position(|text| *text == "}")
            .map_or(lines.len(), |offset| index + offset);
        callers.insert(function, lines[index..end].join("\n"));
    }
    let gives_the_refusal = [
        "handle_console_aggregator_rpc",
        "handle_console_runtime_rpc_with_visibility",
    ];
    let names_no_recorded_field = [
        // The wrapper of the resolution itself.
        "console_rpc_resolve_members",
        // The voice verbs.
        "handle_console_voice_rpc",
        // The multipart send: `meta/console/send`.
        "console_rpc_multipart_answer",
    ];
    assert_eq!(
        callers.keys().copied().collect::<Vec<_>>(),
        {
            let mut expected: Vec<&str> = gives_the_refusal
                .iter()
                .chain(&names_no_recorded_field)
                .copied()
                .collect();
            expected.sort_unstable();
            expected
        },
        "the functions that resolve a request's members"
    );
    for function in gives_the_refusal {
        assert!(
            callers[function].contains(".recorded_refusal("),
            "{function} gives the refusal a recorded field is owed"
        );
    }
    // No method with a recorded field is a voice verb or the send.
    let recorded_methods = SEAT_METHODS
        .iter()
        .chain(&FORK_METHODS)
        .chain(&WORKGRAPH_METHODS)
        .copied()
        .chain([
            crate::rpc::identity_methods::IDENTITY_CREATE,
            crate::rpc::mob_methods::ADOPT_MEMBER_IDENTITY_DECLARATION,
            crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD,
        ]);
    let voice_verbs = [
        crate::console_voice::VOICE_OPEN_METHOD,
        crate::console_voice::VOICE_PREPARE_METHOD,
        crate::console_voice::VOICE_READINESS_METHOD,
        crate::console_voice::VOICE_CLOSE_METHOD,
        crate::console_voice::VOICE_ANSWER_RECEIVED_METHOD,
        crate::console_voice::VOICE_REPLACEMENT_METHOD,
        crate::console_voice::VOICE_ACTIVITY_METHOD,
        crate::console_voice::VOICE_CONTEXT_STATUS_METHOD,
        crate::console_voice::VOICE_CAPTIONS_METHOD,
    ];
    for method in recorded_methods {
        assert!(
            console_method_member_fields(method).is_some_and(|fields| fields
                .iter()
                .any(|field| field.kind == ConsoleMemberFieldKind::Recorded)),
            "{method} names a member in a recorded field"
        );
        assert!(
            method != "meta/console/send"
                && !voice_verbs.contains(&method)
                && !crate::console_voice::is_channel_method(method),
            "{method} is not a method of a caller that gives no refusal"
        );
    }
    assert!(
        callers["console_rpc_multipart_answer"].contains("\"meta/console/send\","),
        "the multipart send resolves the members of the send alone"
    );
    assert!(
        console_method_member_fields("meta/console/send").is_some_and(|fields| fields
            .iter()
            .all(|field| field.kind == ConsoleMemberFieldKind::Subject)),
        "the send names its member in a subject field"
    );
}

/// Rules that allow the seat under exactly the hidden name: the rules
/// judge the name as the caller spelled it and allow the request, and the
/// caller is answered as every caller the rules allow is, `unknown
/// identity` with the name as the caller spelled it. Nothing is seated
/// and the hidden member stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_allowed_a_seat_under_exactly_a_hidden_name_is_answered_unknown_identity()
-> TestResult {
    let (_state, runtime, apps) =
        consoles("exact-name", vec![bob_may_seat_exactly(HIDDEN)]).await?;
    let bob = bearer(bob_claims());
    let expected = serde_json::to_value(unknown_identity_rpc_error(HIDDEN))?;
    let mut wrong = Vec::new();
    for method in SEAT_METHODS {
        let request = requests_naming(method, HIDDEN).swap_remove(0);
        let answer = rpc_answer(&apps[0], &bob, method, request).await;
        if answer["error"] != expected || !answer["result"].is_null() {
            wrong.push(format!("{method}: {answer}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "a rule naming exactly the name: {wrong:#?}"
    );
    assert!(seated(&runtime, HIDDEN).await?);
    Ok(())
}

/// No request of a caller the rules refuse seats or records anything: one
/// method of each kind, under the hidden name and under a name no member
/// holds, leaves the roster as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_request_seats_and_records_nothing() -> TestResult {
    let (_state, runtime, apps) = consoles("refused-no-effect", vec![bob_is_refused()]).await?;
    let bob = bearer(bob_claims());
    let roster = |runtime: &MobRuntime| {
        let handle = runtime.handle();
        async move {
            let mut names: Vec<String> = handle
                .list_members()
                .await
                .into_iter()
                .map(|member| member.agent_identity.to_string())
                .collect();
            names.sort();
            names
        }
    };
    let before = roster(&runtime).await;
    for method in [
        "meta/ensure_member",
        "meta/fork_member",
        crate::rpc::identity_methods::IDENTITY_CREATE,
        "meta/workgraph/goal/create",
    ] {
        for name in [HIDDEN, NOBODY] {
            for request in requests_naming(method, name) {
                let answer = rpc_answer(&apps[0], &bob, method, request).await;
                assert!(
                    answer["result"].is_null() && !answer["error"].is_null(),
                    "{method} naming {name}: {answer}"
                );
            }
        }
    }
    assert_eq!(roster(&runtime).await, before, "the roster is as it was");
    assert!(!seated(&runtime, NOBODY).await?);
    assert!(!seated(&runtime, "a-new-name").await?);
    Ok(())
}

/// The methods judged on the member a request names in a subject field: a
/// read of the roster's row, a read of the member's status, and a
/// lifecycle change.
const MEMBER_JUDGED_METHODS: [&str; 3] = [
    "meta/member_status",
    "meta/get_member",
    "meta/retire_member",
];

/// One rule for Bob over the two names the rows ask about, the name the
/// hidden member holds and the name no member holds, with `effect` and
/// what the rule selects set by `selecting`.
fn bob_rule(
    id: &str,
    effect: crate::access::AccessEffect,
    selecting: impl FnOnce(&mut AccessRule),
) -> AccessRule {
    let mut rule = AccessRule {
        id: id.to_string(),
        effect,
        subjects: vec![BOB.to_string()],
        actions: vec!["agent.view".to_string(), "agent.retire".to_string()],
        ..AccessRule::default()
    };
    selecting(&mut rule);
    rule
}

/// The holder of `bearer`'s answers on `app` to `method` naming [`HIDDEN`]
/// and naming [`NOBODY`], each with its name masked.
async fn answers_for_the_two_names(app: &Router, bearer: &str, method: &str) -> (String, String) {
    let hidden = rpc_answer(app, bearer, method, json!({ "member_id": HIDDEN })).await;
    let absent = rpc_answer(app, bearer, method, json!({ "member_id": NOBODY })).await;
    (
        hidden.to_string().replace(HIDDEN, "<member>"),
        absent.to_string().replace(NOBODY, "<member>"),
    )
}

/// A caller whose only allow names exact names is answered the same bytes
/// for a name a member hidden from the caller holds and for a name no
/// member holds: the rules judge the name as the caller spelled it, and
/// the method answers it as it answers a name no member holds. The allow
/// reaches both names, so neither answer is the rules' refusal, and the
/// hidden member stays seated.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_allowed_exactly_by_name_is_answered_alike_for_a_hidden_member_and_no_member()
-> TestResult {
    let allowed_by_name = rules_with(vec![bob_rule(
        "bob-two-exact-names",
        crate::access::AccessEffect::Allow,
        |rule| rule.agents = vec![HIDDEN.to_string(), NOBODY.to_string()],
    )]);
    let (_state, runtime, apps) = consoles("exact-names-alike", vec![allowed_by_name]).await?;
    let bob = bearer(bob_claims());
    let mut wrong = Vec::new();
    for method in MEMBER_JUDGED_METHODS {
        let (hidden, absent) = answers_for_the_two_names(&apps[0], &bob, method).await;
        println!("ROW: {method}: hidden {hidden}");
        println!("ROW: {method}: absent {absent}");
        if absent.contains("access denied") {
            wrong.push(format!(
                "{method}: the allow does not reach a name no member holds: {absent}"
            ));
        }
        if hidden != absent {
            wrong.push(format!(
                "{method}: a hidden member's name against a name no member holds:\n  {hidden}\n  \
                 {absent}"
            ));
        }
    }
    assert!(wrong.is_empty(), "an allow by exact name: {wrong:#?}");
    assert!(seated(&runtime, HIDDEN).await?, "the hidden member stays");
    Ok(())
}

/// What stays for the other rule shapes and for an administrator. A deny
/// that names the names beside a wider allow, an allow for every agent, an
/// allow by role alone, and a console whose rules are off each answer the
/// two names the same bytes; the deny and the role allow with the rules'
/// refusal, the other two with the method's own answer. An administrator
/// reads the hidden member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_other_rule_shapes_answer_a_hidden_member_and_no_member_alike_as_before() -> TestResult
{
    use crate::access::AccessEffect::{Allow, Deny};
    let every_agent = |rule: &mut AccessRule| rule.agents = vec!["*".to_string()];
    let shapes = [
        (
            "a deny that names the names",
            rules_with(vec![
                bob_rule("bob-every-agent", Allow, every_agent),
                bob_rule("bob-not-these", Deny, |rule| {
                    rule.agents = vec![HIDDEN.to_string(), NOBODY.to_string()];
                }),
            ]),
            true,
        ),
        (
            "an allow for every agent",
            rules_with(vec![bob_rule("bob-every-agent", Allow, every_agent)]),
            false,
        ),
        (
            "an allow by role alone",
            rules_with(vec![bob_rule("bob-by-role", Allow, |rule| {
                rule.roles = vec!["worker".to_string()];
            })]),
            true,
        ),
        ("rules that are off", AccessControlConfig::default(), false),
    ];
    let (names, configs, refused): (Vec<_>, Vec<_>, Vec<_>) =
        shapes
            .into_iter()
            .fold((Vec::new(), Vec::new(), Vec::new()), |mut all, shape| {
                all.0.push(shape.0);
                all.1.push(shape.1);
                all.2.push(shape.2);
                all
            });
    let (_state, runtime, apps) = consoles("other-shapes-alike", configs).await?;
    let bob = bearer(bob_claims());
    let mut wrong = Vec::new();
    for ((shape, app), refused) in names.iter().zip(&apps).zip(&refused) {
        for method in MEMBER_JUDGED_METHODS {
            let (hidden, absent) = answers_for_the_two_names(app, &bob, method).await;
            if hidden != absent {
                wrong.push(format!("{shape}, {method}:\n  {hidden}\n  {absent}"));
            }
            if absent.contains("access denied") != *refused {
                wrong.push(format!(
                    "{shape}, {method}: refused by the rules {}, expected {refused}: {absent}",
                    !refused
                ));
            }
        }
    }
    // An administrator is hidden nothing: the read answers the member.
    let root = bearer(root_claims());
    let read = rpc_answer(
        &apps[0],
        &root,
        "meta/get_member",
        json!({ "member_id": HIDDEN }),
    )
    .await;
    if read["result"].is_null() || !read["error"].is_null() {
        wrong.push(format!(
            "an administrator's read of the hidden member: {read}"
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(seated(&runtime, HIDDEN).await?, "the hidden member stays");
    Ok(())
}

/// The rule shapes the rows below ask about, each with its name, its rules
/// and whether those rules refuse a name no member holds. Each gives
/// `subjects` (nobody named: every caller) `actions` by another selection:
/// an allow of exactly `names`; a deny of the two names the rows compare
/// beside an allow for every agent; an allow for every agent; an allow by
/// role alone; and rules that are off.
fn rule_shapes(
    subjects: &[&str],
    actions: &[&str],
    names: &[&str],
) -> Vec<(&'static str, AccessControlConfig, bool)> {
    use crate::access::AccessEffect::{Allow, Deny};
    let rule =
        |id: &str, effect: crate::access::AccessEffect, selecting: &dyn Fn(&mut AccessRule)| {
            let mut rule = AccessRule {
                id: id.to_string(),
                effect,
                subjects: subjects.iter().map(ToString::to_string).collect(),
                actions: actions.iter().map(ToString::to_string).collect(),
                ..AccessRule::default()
            };
            selecting(&mut rule);
            rule
        };
    let every_agent = |rule: &mut AccessRule| rule.agents = vec!["*".to_string()];
    vec![
        (
            "an allow of exact names",
            rules_with(vec![rule("exact-names", Allow, &|rule| {
                rule.agents = names.iter().map(ToString::to_string).collect();
            })]),
            false,
        ),
        (
            "a deny that names the names",
            rules_with(vec![
                rule("every-agent", Allow, &every_agent),
                rule("not-these", Deny, &|rule| {
                    rule.agents = vec![HIDDEN.to_string(), NOBODY.to_string()];
                }),
            ]),
            true,
        ),
        (
            "an allow for every agent",
            rules_with(vec![rule("every-agent", Allow, &every_agent)]),
            false,
        ),
        (
            "an allow by role alone",
            rules_with(vec![rule("by-role", Allow, &|rule| {
                rule.roles = vec!["worker".to_string()];
            })]),
            true,
        ),
        ("rules that are off", AccessControlConfig::default(), false),
    ]
}

/// The source of a fork. Under every rule shape a fork from a member hidden
/// from the caller is answered the same bytes as the same fork from a name
/// no member holds, by both fork methods: the rules judge the source as the
/// caller spelled it, and the fork answers it as it answers a source no
/// member holds. Under an allow of exactly the two names neither answer is
/// the rules' refusal. Nothing is seated and the hidden member stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fork_from_a_hidden_source_is_answered_as_one_from_a_name_no_member_holds_under_every_rule_shape()
-> TestResult {
    // The read of a source and, for a side chat, the send to it; every
    // shape also lets the caller seat the fork's child.
    let shapes = rule_shapes(&[BOB], &["agent.view", "agent.send"], &[HIDDEN, NOBODY]);
    let configs = shapes
        .iter()
        .map(|(_, config, _)| {
            if config.enabled {
                bob_also(
                    config.clone(),
                    "bob-seats-any-name",
                    &["agent.spawn"],
                    &["*"],
                )
            } else {
                config.clone()
            }
        })
        .collect();
    let (_state, runtime, apps) = consoles("fork-source-shapes-alike", configs).await?;
    let bob = bearer(bob_claims());
    let mut wrong = Vec::new();
    let mut children = Vec::new();
    for (index, ((shape, _, refused), app)) in shapes.iter().zip(&apps).enumerate() {
        for method in FORK_METHODS {
            let kind = method.trim_start_matches("meta/fork_");
            let mut answers = Vec::new();
            for (which, source) in [("first", HIDDEN), ("second", NOBODY)] {
                let child = format!("child-{index}-{which}-{kind}");
                let mut request = requests_naming(method, &child).swap_remove(0);
                request["source_member_id"] = json!(source);
                let answer = rpc_answer(app, &bob, method, request).await;
                answers.push(
                    answer
                        .to_string()
                        .replace(&child, "<child>")
                        .replace(source, "<source>"),
                );
                children.push(child);
            }
            let (hidden, absent) = (&answers[0], &answers[1]);
            println!("ROW: {shape}, {method}: hidden {hidden}");
            println!("ROW: {shape}, {method}: absent {absent}");
            if hidden != absent {
                wrong.push(format!("{shape}, {method}:\n  {hidden}\n  {absent}"));
            }
            if absent.contains("access denied") != *refused {
                wrong.push(format!(
                    "{shape}, {method}: refused by the rules {}, expected {refused}: {absent}",
                    !refused
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for child in children {
        assert!(!seated(&runtime, &child).await?, "{child} is not seated");
    }
    assert!(seated(&runtime, HIDDEN).await?, "the hidden member stays");
    Ok(())
}

/// The agent event stream. Under every rule shape the stream of a member
/// hidden from the caller is answered the same status and body as the
/// stream of a name no member holds: the rules judge the name the request
/// used, and a name they allow is answered as a member the console does not
/// hold. Under an allow of exactly the two names neither answer is the
/// rules' refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_event_stream_of_a_hidden_member_is_answered_as_one_of_a_name_no_member_holds_under_every_rule_shape()
-> TestResult {
    use tower::ServiceExt;
    // Every caller of the stream route, which this row calls with no token.
    let shapes = rule_shapes(&[], &["agent.view"], &[HIDDEN, NOBODY]);
    let (_state, runtime, _apps) = consoles("stream-shapes-alike", vec![bob_is_allowed()]).await?;
    // The stream of a name no member holds does not open.
    let subscribe: crate::http_sse::AgentEventReplaySubscribeFn =
        std::sync::Arc::new(move |agent_id, _cursor| {
            Box::pin(async move {
                Err::<crate::http_sse::AgentEventReplay, _>(
                    crate::mob_handle_runtime::MobRuntimeError::Mob(
                        meerkat_mob::MobError::MemberNotFound(meerkat_mob::AgentIdentity::from(
                            agent_id.as_str(),
                        )),
                    ),
                )
            })
        });
    let mut wrong = Vec::new();
    for (shape, config, refused) in shapes {
        let app = crate::http_sse::agent_events_sse_router_with_access_and_priming(
            std::sync::Arc::clone(&subscribe),
            None,
            Some(AccessController::new(config)?),
            Some(runtime.clone()),
            None,
            std::sync::Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
            crate::auth::session_fence::ConsoleSessionFences::detached(),
        );
        let mut answers = Vec::new();
        for name in [HIDDEN, NOBODY] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(format!("/agents/{name}/events"))
                        .body(axum::body::Body::empty())?,
                )
                .await?;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 1 << 20).await?;
            answers.push(
                format!("{status} {}", String::from_utf8_lossy(&body)).replace(name, "<member>"),
            );
        }
        let (hidden, absent) = (&answers[0], &answers[1]);
        println!("ROW: {shape}: hidden {hidden}");
        println!("ROW: {shape}: absent {absent}");
        if hidden != absent {
            wrong.push(format!("{shape}:\n  {hidden}\n  {absent}"));
        }
        if absent.starts_with("403") != refused {
            wrong.push(format!(
                "{shape}: refused by the rules {}, expected {refused}: {absent}",
                !refused
            ));
        }
        if !refused && !absent.starts_with("404") {
            wrong.push(format!(
                "{shape}: a name no member holds is not answered as a member the console does \
                 not hold: {absent}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// The door of a console with no runtime of its own asks the rules about
/// the name as the caller spelled it too. Under an allow of exactly the two
/// names, a method judged on the member it names answers a name a member
/// hidden from the caller holds the same bytes as a name no member holds,
/// and neither with the rules' refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_door_of_a_console_with_no_runtime_asks_the_rules_about_the_name_as_spelled()
-> TestResult {
    let controller = AccessController::new(rules_with(vec![bob_rule(
        "bob-two-exact-names",
        crate::access::AccessEffect::Allow,
        |rule| rule.agents = vec![HIDDEN.to_string(), NOBODY.to_string()],
    )]))?;
    controller.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: HIDDEN.to_string(),
        agent_id: None,
        role: None,
        labels: std::collections::BTreeMap::from([(
            crate::access::PRIVATE_TO_LABEL.to_string(),
            "person:alice".to_string(),
        )]),
    });
    let view = controller.view_for_caller(Some(BOB), Some("person:bob"));
    assert!(
        view.hides_agent(HIDDEN),
        "the member is hidden from the caller"
    );
    let mut wrong = Vec::new();
    for method in MEMBER_JUDGED_METHODS {
        let mut answers = Vec::new();
        for name in [HIDDEN, NOBODY] {
            let answer = handle_console_aggregator_rpc(
                None,
                JsonRpcRequest {
                    jsonrpc: JSONRPC_VERSION.to_string(),
                    id: Some(json!(1)),
                    method: method.to_string(),
                    params: json!({ "member_id": name }),
                },
                true,
                false,
                None,
                Some(&controller),
                Some(&view),
                &crate::console_aggregator::ConsoleSendScope::Anonymous,
                None,
            )
            .await;
            answers.push(answer.to_string().replace(name, "<member>"));
        }
        let (hidden, absent) = (&answers[0], &answers[1]);
        println!("ROW: {method}: hidden {hidden}");
        println!("ROW: {method}: absent {absent}");
        if absent.contains("access denied") {
            wrong.push(format!(
                "{method}: the allow does not reach a name no member holds: {absent}"
            ));
        }
        if hidden != absent {
            wrong.push(format!("{method}:\n  {hidden}\n  {absent}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

/// Every refusal of a topology apply. For a caller the rules allow
/// everything, an apply whose end is a name a member hidden from the caller
/// holds is answered the same bytes as the same apply for a name no member
/// holds at each of the topology's refusals: a topology control that is
/// off, one that is read-only, more than one operation where that is off,
/// more operations than the policy takes, a risk tier the topology does
/// not take, a revision the topology is not at, an idempotency key filed
/// for another request, and an end no member holds. Each of the two
/// requests leaves the same operation records, in count and in what they
/// hold, and moves what the caller reads of the records alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_topology_apply_naming_a_hidden_end_is_answered_and_recorded_as_one_naming_no_member_at_every_refusal()
-> TestResult {
    use crate::topology_control::{
        TopologyControlMode, TopologyControlPolicy, TopologyController, TopologyRuntimeHandle,
    };
    /// A second member every caller may see.
    const OTHER: &str = "beta";
    struct Case {
        name: &'static str,
        policy: TopologyControlPolicy,
        /// The kind of the refusal a name no member holds reads.
        kind: &'static str,
        revision: u64,
        two_operations: bool,
        risk_tier: Option<&'static str>,
        /// The request's key is filed first, by an apply that is taken.
        key_filed: bool,
    }
    let editable = |allow_bulk: bool, max_batch_size: usize| TopologyControlPolicy {
        mode: TopologyControlMode::Editable,
        allow_bulk,
        max_batch_size,
        ..TopologyControlPolicy::default()
    };
    let default_batch = TopologyControlPolicy::default().max_batch_size;
    let case = |name: &'static str, policy: TopologyControlPolicy, kind: &'static str| Case {
        name,
        policy,
        kind,
        revision: 0,
        two_operations: false,
        risk_tier: None,
        key_filed: false,
    };
    let cases = vec![
        case(
            "a topology control that is off",
            TopologyControlPolicy::default(),
            "topology_control_disabled",
        ),
        case(
            "a topology control that is read-only",
            TopologyControlPolicy {
                mode: TopologyControlMode::ReadOnly,
                ..TopologyControlPolicy::default()
            },
            "topology_control_read_only",
        ),
        Case {
            two_operations: true,
            ..case(
                "more than one operation where that is off",
                editable(false, default_batch),
                "topology_bulk_disabled",
            )
        },
        Case {
            two_operations: true,
            ..case(
                "more operations than the policy takes",
                editable(true, 1),
                "topology_batch_too_large",
            )
        },
        Case {
            risk_tier: Some("r2"),
            ..case(
                "a risk tier the topology does not take",
                editable(false, default_batch),
                "topology_approval_unsupported",
            )
        },
        Case {
            revision: 7,
            ..case(
                "a revision the topology is not at",
                editable(false, default_batch),
                "topology_revision_conflict",
            )
        },
        case(
            "an end no member holds",
            editable(false, default_batch),
            "topology_member_not_found",
        ),
        Case {
            key_filed: true,
            ..case(
                "an idempotency key filed for another request",
                editable(false, default_batch),
                "topology_idempotency_conflict",
            )
        },
    ];

    let state = tempfile::tempdir()?;
    let runtime =
        persistent_gateway_runtime_in(state.path(), "apply-every-refusal", "", "").await?;
    seeded_member(&runtime, "worker", SOURCE, &[]).await?;
    seeded_member(&runtime, "worker", OTHER, &[]).await?;
    let forking = console_json_router_with_state(enforced_console(
        &runtime,
        Some(AccessController::new(bob_is_allowed())?),
    ));
    let forked = fork_on_console(&forking, Some(&bearer(alice_claims())), SOURCE, HIDDEN).await;
    assert!(forked["error"].is_null(), "the side chat opens: {forked}");

    let bob = bearer(bob_claims());
    let method = crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD;
    let connect = |a: &str, b: &str| json!({ "action": "connect", "edge": { "a": { "identity": a }, "b": { "identity": b } } });
    // A record as it is kept, without what differs between any two
    // records, and with `name` written as a placeholder.
    let kept = |record: &crate::topology_control::TopologyOperationRecord,
                name: &str|
     -> TestResult<String> {
        let mut record = serde_json::to_value(record)?;
        if let Some(record) = record.as_object_mut() {
            for volatile in ["seq", "record_id", "requested_at", "updated_at"] {
                record.remove(volatile);
            }
        }
        Ok(record.to_string().replace(name, "<member>"))
    };
    let mut wrong = Vec::new();
    for (index, case) in cases.into_iter().enumerate() {
        let controller = TopologyController::load_or_default(
            case.policy.clone(),
            state.path().join(format!("topology-intent-{index}.json")),
        )
        .map_err(|error| error.to_string())?;
        let topology = TopologyRuntimeHandle::new(
            runtime.handle(),
            None,
            std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::BTreeSet::new())),
            controller,
            None,
            false,
        );
        let mut console =
            enforced_console(&runtime, Some(AccessController::new(bob_is_allowed())?));
        console.topology = Some(topology.clone());
        let app = console_json_router_with_state(console);
        let key = format!("key-{index}");
        let mut revision = case.revision;
        if case.key_filed {
            let filed = rpc_answer(
                &app,
                &bob,
                method,
                json!({
                    "expected_revision": 0,
                    "idempotency_key": key,
                    "operations": [connect(SOURCE, OTHER)],
                }),
            )
            .await;
            if filed["result"]["status"] != json!("applied") {
                wrong.push(format!(
                    "{}: the key was not filed by an apply that is taken: {filed}",
                    case.name
                ));
                continue;
            }
            revision = filed["result"]["revision"].as_u64().unwrap_or(1);
        }
        let read_by_the_caller = |page: &Value| {
            (
                page["records"].as_array().map_or(0, Vec::len),
                page["latest_seq"].as_u64().unwrap_or_default(),
            )
        };
        let mut answers = Vec::new();
        let mut records = Vec::new();
        let mut moved = Vec::new();
        for name in [HIDDEN, NOBODY] {
            let held_before = topology
                .controller()
                .all_operation_records_after(None)
                .await
                .map_err(|error| error.to_string())?
                .records
                .len();
            let read_before = read_by_the_caller(&operation_records_page(&app, &bob).await?);
            let operations = if case.two_operations {
                json!([connect(name, SOURCE), connect(name, OTHER)])
            } else {
                json!([connect(name, SOURCE)])
            };
            let mut request = json!({
                "expected_revision": revision,
                "idempotency_key": key,
                "operations": operations,
            });
            if let Some(tier) = case.risk_tier {
                request["risk_tier"] = json!(tier);
            }
            let answer = rpc_answer(&app, &bob, method, request).await;
            let held = topology
                .controller()
                .all_operation_records_after(None)
                .await
                .map_err(|error| error.to_string())?
                .records;
            let mut left = Vec::new();
            for record in held.iter().skip(held_before) {
                left.push(kept(record, name)?);
            }
            let read_after = read_by_the_caller(&operation_records_page(&app, &bob).await?);
            answers.push(answer.to_string().replace(name, "<member>"));
            records.push(left);
            moved.push((
                read_after.0.saturating_sub(read_before.0),
                read_after.1.saturating_sub(read_before.1),
            ));
        }
        let (hidden, absent) = (&answers[0], &answers[1]);
        println!("ROW: {}: hidden {hidden}", case.name);
        println!("ROW: {}: absent {absent}", case.name);
        println!(
            "ROW: {}: hidden leaves {:?}, read by the caller {:?}",
            case.name, records[0], moved[0]
        );
        println!(
            "ROW: {}: absent leaves {:?}, read by the caller {:?}",
            case.name, records[1], moved[1]
        );
        if !absent.contains(&format!("\"kind\":\"{}\"", case.kind)) {
            wrong.push(format!(
                "{}: a name no member holds is not answered {}: {absent}",
                case.name, case.kind
            ));
        }
        if hidden != absent {
            wrong.push(format!("{}:\n  {hidden}\n  {absent}", case.name));
        }
        if records[0] != records[1] {
            wrong.push(format!(
                "{}: the hidden end leaves {:?}, the name no member holds {:?}",
                case.name, records[0], records[1]
            ));
        }
        if records[1].len() != 1 || records[1].iter().any(|record| record.contains("<member>")) {
            wrong.push(format!(
                "{}: a name no member holds does not leave one record that holds no name: {:?}",
                case.name, records[1]
            ));
        }
        if moved[0] != moved[1] {
            wrong.push(format!(
                "{}: what the caller reads of the records moves by {:?} for the hidden end, by \
                 {:?} for the name no member holds",
                case.name, moved[0], moved[1]
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}
