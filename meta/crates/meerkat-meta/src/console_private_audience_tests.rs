//! The private-owner rule at every seam of the console: one resolution of
//! every member a request names, with a hidden member answered by the
//! method's own path for a member that does not exist; role-wide dispatch that
//! never reaches a private member; the members a private member creates
//! private too; and lists, events, panels and prechecks that name no member a
//! caller may not know of, with or without an access configuration.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::Arc;

use meerkat_mob::SpawnMemberSpec;
use serde_json::{Value, json};

use super::console_human_admission_tests::BOB;
use super::console_private_side_chat_tests::{
    PRIVATE_TO, ROOT, TestResult, alice_claims, bearer, bob_claims, enforced_console,
    fork_on_console, fork_with_labels, root_claims, row, row_shown_as, runtime, sidebar,
};
use super::console_side_chat_tests::{
    persistent_console_spec, persistent_gateway_runtime_in, seeded_member,
};
use super::console_token_lapse_tests::console_rpc_as;
use super::*;

/// `answer` with `name` replaced by a placeholder, so the answers a method
/// gives two names compare as answers.
fn masked(answer: &Value, name: &str) -> String {
    answer.to_string().replace(name, "<member>")
}

/// The caller scope the console reports for the holder of `bearer`.
async fn caller_scope(app: &Router, bearer: &str) -> String {
    console_rpc_as(app, Some(bearer), "meta/console/whoami", json!({})).await["result"]
        ["caller_scope"]
        .as_str()
        .expect("the caller scope")
        .to_string()
}

/// The labels of `member`'s roster row.
async fn roster_labels(
    handle: &meerkat_mob::MobHandle,
    member: &str,
) -> Result<BTreeMap<String, String>, Box<dyn std::error::Error + Send + Sync>> {
    Ok(handle
        .get_member(&AgentIdentity::from(member))
        .await?
        .ok_or_else(|| format!("{member} is seated"))?
        .labels)
}

/// The requests of every kind of member-scoped console method, each naming
/// `name` where the method takes the member it reads or acts on, with every
/// other parameter the method needs, so each answer is the method's own.
fn member_requests(name: &str) -> Vec<(&'static str, Value)> {
    let remote = "remote-mob/worker/peer";
    vec![
        ("meta/get_member", json!({ "member_id": name })),
        ("meta/member_status", json!({ "member_id": name })),
        ("meta/member_health", json!({ "member_id": name })),
        ("meta/status_identity", json!({ "identity": name })),
        ("meta/inspect_identity", json!({ "identity": name })),
        ("meta/console/inspect_identity", json!({ "identity": name })),
        ("meta/identity/resolved_tools", json!({ "identity": name })),
        ("meta/identity/routing_status", json!({ "identity": name })),
        (
            "meta/send_status",
            json!({
                "identity": name,
                "session_id": "01a1b8c0-96e4-71d4-8671-d7a73527e863",
                "input_id": "00000000-0000-4000-8000-000000000001",
            }),
        ),
        (
            "meta/input_facts",
            json!({
                "identity": name,
                "session_id": "01a1b8c0-96e4-71d4-8671-d7a73527e863",
                "input_id": "00000000-0000-4000-8000-000000000001",
            }),
        ),
        ("meta/schedule/list", json!({ "identity": name })),
        (
            "meta/agent_memory/recall",
            json!({
                "identity": name,
                "selection": "contextual",
                "query_text": "Where is the heron?",
                "query_terms": ["heron"],
            }),
        ),
        ("meta/retire", json!({ "identity": name })),
        ("meta/retire_member", json!({ "member_id": name })),
        ("meta/release_member", json!({ "member_id": name })),
        ("meta/respawn", json!({ "identity": name })),
        ("meta/respawn_member", json!({ "member_id": name })),
        ("meta/reload_member", json!({ "member_id": name })),
        ("meta/reset", json!({ "identity": name })),
        ("meta/force_cancel_member", json!({ "member_id": name })),
        (
            "meta/stop_member_run",
            json!({
                "member_id": name,
                "run_id": "00000000-0000-4000-8000-000000000002",
                "reason": "the row stops a run",
            }),
        ),
        (
            "meta/fork_member",
            json!({ "source_member_id": name, "agent_identity": "bob-side" }),
        ),
        (
            "meta/cross_mob/wire_local",
            json!({
                "local_member_id": name,
                "remote_comms_name": remote,
                "remote_peer_id":
                    meerkat_core::comms::PeerId::from_ed25519_pubkey(&[42_u8; 32]).to_string(),
                "remote_address": format!("inproc://{remote}"),
                // The 32-byte key [42; 32] the peer id is derived from.
                "remote_pubkey_b64": "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=",
            }),
        ),
    ]
}

/// The console of `runtime` (sign-in for Alice and Bob, no access
/// configuration) with every part a member method reads: an identity runtime
/// over a Core that holds `member` live on its own session (registered after
/// the fork that seated the member, which an identity of the name refuses),
/// with agent memory in `memory_dir`, and an aggregator over the runtime.
pub(super) async fn fully_composed_console(
    runtime: &MobRuntime,
    member: &str,
    memory_dir: &std::path::Path,
) -> Result<ConsoleJsonState, Box<dyn std::error::Error + Send + Sync>> {
    use crate::identity_first::core_test_bridge::{CoreReadsBridge, register_live};
    use crate::identity_first::{
        AgentAddressability, AgentMemoryConfig, AgentMemoryRuntimeInjector, DurabilityPolicy,
        DurableAgentSpec, IdentityRuntime, IdentityRuntimeConfig, LocalContinuityStore,
        LocalLeaseProvider, MemberReloadDisposition, PublicIdentityRuntime,
    };

    let bridge = Arc::new(CoreReadsBridge::with_registration_reload(
        MemberReloadDisposition::Discarded,
    ));
    let identity_runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
        continuity_store: Arc::new(LocalContinuityStore::in_memory()?),
        lease_provider: Arc::new(LocalLeaseProvider::new()),
        runtime_instance_id: "fully-composed-console".to_string(),
        has_runtime_store: true,
        durability_policy: DurabilityPolicy::SyncWriteThrough,
        bridge: Some(bridge.clone()),
        default_timeout: None,
    }));
    let session = runtime
        .handle()
        .get_member(&AgentIdentity::from(member))
        .await?
        .ok_or_else(|| format!("{member} is seated"))?
        .bridge_session_id()
        .cloned()
        .ok_or_else(|| format!("{member} has a session"))?;
    register_live(
        &identity_runtime,
        &bridge.core,
        DurableAgentSpec {
            identity: crate::identity_first::AgentIdentity::parse(member)?,
            profile: meerkat_mob::ProfileName::from("worker"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        },
        1,
        session,
    )
    .await?;
    identity_runtime
        .set_agent_memory(Some(AgentMemoryRuntimeInjector::new(
            Arc::new(crate::memory::SqliteAgentMemoryStore::open(memory_dir)?),
            AgentMemoryConfig::default(),
        )))
        .await;
    let aggregator = crate::console_aggregator::MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "default",
        "",
        runtime.clone(),
        None,
        ConsoleEventStore::new(),
        Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
    );
    let mut state = enforced_console(runtime, None);
    state.identity_runtime = Some(PublicIdentityRuntime::new(
        identity_runtime,
        runtime.clone(),
    ));
    state.console_aggregator = Some(aggregator);
    Ok(state)
}

/// Whether `member` has left the roster of `runtime` within five seconds.
async fn leaves_the_roster(
    runtime: &MobRuntime,
    member: &str,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    for _ in 0..50 {
        if runtime
            .handle()
            .get_member(&AgentIdentity::from(member))
            .await?
            .is_none()
        {
            return Ok(true);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Ok(false)
}

/// A request naming a member hidden from its caller takes the method's own
/// path for a member that does not exist: the answer is the one a name no
/// member holds gets, never a refusal of its own, so nothing tells the caller
/// the member exists. The console holds every part a member method reads,
/// so each answer compared is the method's own answer for an absent member,
/// never one for a part the console lacks: its owner's answer for the same
/// member differs from it (a missing part would answer both alike), and the
/// member's owner first records what the reads list (a remembered fact and a
/// schedule). Nothing happens to the hidden member.
#[tokio::test]
async fn a_hidden_member_answers_as_an_absent_one() -> TestResult {
    let (_temp_dir, runtime) = runtime("hidden-answers-as-absent").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    runtime.console_schedules().attach(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default())),
        crate::schedule_wiring::ScheduleFiringHostBinding::external_driver(),
    );
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    for side_chat in ["alpha-side", "alpha-side-closed"] {
        let forked = fork_on_console(&forking, Some(&alice), "alpha", side_chat).await;
        assert!(forked["error"].is_null(), "{forked:#}");
    }
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );
    let remembered = console_rpc_as(
        &app,
        Some(&alice),
        "meta/agent_memory/remember",
        json!({
            "identity": "alpha-side",
            "title": "The heron",
            "body": "The heron is at the north pond.",
            "tags": ["heron"],
        }),
    )
    .await;
    assert!(remembered["error"].is_null(), "{remembered:#}");
    let scheduled = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/create",
        json!({
            "identity": "alpha-side",
            "content": "Post the morning summary.",
            "trigger": {
                "type": "interval",
                "start_at_utc": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                "every_seconds": 3600,
            },
            "name": "Morning summary",
        }),
    )
    .await;
    assert!(scheduled["error"].is_null(), "{scheduled:#}");

    let mut absent_answers = BTreeMap::new();
    for ((method, hidden), (_, absent)) in member_requests("alpha-side")
        .into_iter()
        .zip(member_requests("alpha-gone"))
    {
        let hidden_answer = console_rpc_as(&app, Some(&bob), method, hidden).await;
        let absent_answer = console_rpc_as(&app, Some(&bob), method, absent).await;
        assert_eq!(
            masked(&hidden_answer, "alpha-side"),
            masked(&absent_answer, "alpha-gone"),
            "{method} answers a hidden member as an absent one: \
             hidden {hidden_answer:#}, absent {absent_answer:#}"
        );
        absent_answers.insert(method, masked(&absent_answer, "alpha-gone"));
    }
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("alpha-side"))
            .await?
            .is_some(),
        "the side chat is still seated"
    );

    // Each method tells an existing member from an absent one here. The acts
    // that restart or retire a member come last, and the owner closes her
    // second side chat, whose close is answered as an absent one's is.
    let mut requests = member_requests("alpha-side");
    let last = [
        "meta/respawn",
        "meta/respawn_member",
        "meta/reset",
        "meta/retire",
    ];
    requests.sort_by_key(|(method, _)| last.iter().position(|late| late == method));
    for (method, params) in requests {
        if method == "meta/retire_member" {
            continue;
        }
        let owners = console_rpc_as(&app, Some(&alice), method, params).await;
        assert_ne!(
            masked(&owners, "alpha-side"),
            absent_answers[method],
            "{method} answers its owner for the member as for an absent one: {owners:#}"
        );
    }
    let closed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/retire_member",
        json!({ "member_id": "alpha-side-closed" }),
    )
    .await;
    assert!(closed["error"].is_null(), "{closed:#}");
    assert!(
        leaves_the_roster(&runtime, "alpha-side-closed").await?,
        "the owner's close retires her side chat"
    );
    Ok(())
}

/// Every method literal of the console's dispatch, and every method of the
/// families it serves, is in the one table of the member fields a console
/// method names, so no method that names a member escapes the resolution
/// every request goes through. A method that names no member is in it with
/// no field.
#[test]
fn every_console_method_is_in_the_member_field_table() {
    fn literals(source: &str, out: &mut BTreeSet<String>) {
        for prefix in ["\"meta/", "\"live/"] {
            let mut rest = source;
            while let Some(at) = rest.find(prefix) {
                let tail = &rest[at + 1..];
                let end = tail.find('"').unwrap_or(0);
                let method = &tail[..end];
                if !method.is_empty()
                    && !method.ends_with('/')
                    && method
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_/".contains(c))
                {
                    out.insert(method.to_string());
                }
                rest = &tail[end.max(1)..];
            }
        }
    }
    let mut methods = BTreeSet::new();
    for source in [
        include_str!("http_console.rs"),
        include_str!("console_voice.rs"),
        include_str!("http_console/shared_panels.rs"),
        include_str!("http_console/schedules.rs"),
        include_str!("http_console/audit.rs"),
        include_str!("http_console/mcp_apps.rs"),
    ] {
        literals(source, &mut methods);
    }
    methods.extend(
        crate::approval_operations::ALL
            .iter()
            .filter(|op| op.console().is_some())
            .map(|op| op.method().to_owned()),
    );
    // The console's own methods its dispatch names by constant.
    methods.extend(
        [
            crate::rpc::CONSOLE_WHOAMI_METHOD,
            crate::rpc::CONSOLE_REVOKE_SESSIONS_METHOD,
            crate::rpc::CONSOLE_AUDIT_METHOD,
        ]
        .map(str::to_string),
    );
    methods.extend(
        crate::rpc::workgraph_methods::WORKGRAPH_READ_METHODS
            .iter()
            .chain(crate::rpc::workgraph_methods::WORKGRAPH_MUTATE_METHODS)
            .chain(crate::rpc::workgraph_methods::WORKGRAPH_CONSOLE_MUTATE_METHODS)
            // The work order doors the console serves by a test of their
            // family: the order doors and the exchange's read.
            .chain(crate::rpc::work_order_methods::WORK_ORDER_READ_METHODS)
            .chain(crate::rpc::work_order_methods::WORK_ORDER_MUTATE_METHODS)
            .chain(&[crate::rpc::work_order_exchange_methods::EXCHANGES_GET_METHOD])
            .chain(crate::mob_announcements::rpc::ANNOUNCEMENT_METHODS)
            .chain(crate::rpc::mob_methods::MEMBER_DECLARATION_METHODS)
            .map(|method| (*method).to_string()),
    );
    methods.extend(
        [
            crate::rpc::topology_methods::TOPOLOGY_QUERY_METHOD,
            crate::rpc::topology_methods::TOPOLOGY_PLAN_METHOD,
            crate::rpc::topology_methods::TOPOLOGY_APPLY_METHOD,
            crate::rpc::topology_methods::TOPOLOGY_OPERATION_METHOD,
            crate::rpc::topology_methods::TOPOLOGY_AUDIT_METHOD,
        ]
        .map(str::to_string),
    );
    let missing = methods
        .iter()
        .filter(|method| console_method_member_fields(method).is_none())
        .cloned()
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "console methods missing from the member field table: {missing:?}"
    );
}

/// A side chat whose alias needs the roster's comms-safe encoding (its
/// source's identity holds `:`) is decided by the member it is, not by the
/// spelling a handler holds: another person's readiness and completion
/// listings name it in no spelling, while its owner's do.
#[tokio::test]
async fn an_encoded_private_side_chat_is_absent_from_readiness_and_completions() -> TestResult {
    let (_temp_dir, runtime) = runtime("encoded-private-side-chat").await?;
    let source = crate::member_comms_id::mob_member_id("router:main");
    Box::pin(
        runtime
            .handle()
            .spawn_spec(SpawnMemberSpec::new("worker", source.clone())),
    )
    .await?;
    let member = runtime.handle().member(&source).await?;
    member
        .start_turn(
            meerkat_core::types::ContentInput::Text("The code word is heron.".to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await?
        .wait()
        .await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "router:main", "router:main-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = crate::member_comms_id::mob_member_id("router:main-side");
    runtime.handle().ensure_member_live(&side).await?;

    let names_side_chat = |answer: &Value| {
        let text = answer.to_string();
        text.contains("router:main-side") || text.contains(side.as_str())
    };
    for method in ["meta/wait_ready", "meta/collect_completed"] {
        let params = json!({ "timeout_ms": 5000 });
        let bobs = console_rpc_as(&app, Some(&bob), method, params.clone()).await;
        assert!(
            !names_side_chat(&bobs),
            "{method} names Alice's side chat to Bob: {bobs:#}"
        );
    }
    let alices = console_rpc_as(
        &app,
        Some(&alice),
        "meta/wait_ready",
        json!({ "timeout_ms": 5000 }),
    )
    .await;
    assert!(
        names_side_chat(&alices),
        "its owner's readiness listing names it: {alices:#}"
    );
    Ok(())
}

/// A mob definition tail with one flow whose only step targets the `worker`
/// role, the role a side chat of a worker is seated in.
const WORKER_FLOW_TAIL: &str = r#"
[flows.main]
description = "One step on the worker role."

[flows.main.steps.work]
role = "worker"
message = "Repeat the code word you were told, if any."

[flows.main.root.nodes.node_work]
kind = "step"
step_id = "work"
depends_on = []
depends_on_mode = "all"
"#;

/// Poll `meta/flow_status` of `run_id` as the holder of `bearer` until the
/// run ends; the last answer.
async fn settled_flow_status(app: &Router, bearer: &str, run_id: &str) -> Value {
    let mut status = Value::Null;
    for _ in 0..200 {
        status = console_rpc_as(
            app,
            Some(bearer),
            "meta/flow_status",
            json!({ "run_id": run_id }),
        )
        .await;
        let state = status["result"]["status"].as_str().unwrap_or_default();
        if matches!(state, "completed" | "failed" | "canceled" | "cancelled") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    status
}

/// Another person's role-wide flow of the side chat's role never reaches the
/// private side chat: its step runs on the role's other members, and the run
/// record names the side chat nowhere.
#[tokio::test]
async fn another_persons_role_wide_flow_never_reaches_a_private_side_chat() -> TestResult {
    let (_temp_dir, spec) =
        persistent_console_spec("private-role-wide-flow", "", WORKER_FLOW_TAIL)?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let started = console_rpc_as(
        &app,
        Some(&bob),
        "meta/run_flow",
        json!({ "flow_id": "main" }),
    )
    .await;
    let run_id = started["result"]["run_id"]
        .as_str()
        .ok_or_else(|| format!("the flow started: {started:#}"))?
        .to_string();
    let status = settled_flow_status(&app, &bob, &run_id).await;
    assert_eq!(status["result"]["status"], json!("completed"), "{status:#}");
    assert!(
        !status.to_string().contains("alpha-side"),
        "the role-wide run never reached the private side chat: {status:#}"
    );
    let owners = settled_flow_status(&app, &alice, &run_id).await;
    assert!(
        !owners.to_string().contains("alpha-side"),
        "the side chat's own owner reads no step of it either: {owners:#}"
    );
    Ok(())
}

/// A run its owner bound to her private side chat (an explicit role target)
/// is hers: another person's `meta/flow_status` answers it as a run that does
/// not exist, and `meta/list_runs` lists it to her only.
#[tokio::test]
async fn a_run_that_reached_a_hidden_member_is_shown_to_no_one_else() -> TestResult {
    let (_temp_dir, spec) = persistent_console_spec("private-bound-flow", "", WORKER_FLOW_TAIL)?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let started = console_rpc_as(
        &app,
        Some(&alice),
        "meta/run_flow",
        json!({ "flow_id": "main", "role_targets": { "worker": ["alpha", "alpha-side"] } }),
    )
    .await;
    let run_id = started["result"]["run_id"]
        .as_str()
        .ok_or_else(|| format!("Alice's bound run started: {started:#}"))?
        .to_string();
    let alices = settled_flow_status(&app, &alice, &run_id).await;
    assert!(
        alices.to_string().contains("alpha-side"),
        "its owner reads her run: {alices:#}"
    );

    let bobs = console_rpc_as(
        &app,
        Some(&bob),
        "meta/flow_status",
        json!({ "run_id": run_id }),
    )
    .await;
    let absent = console_rpc_as(
        &app,
        Some(&bob),
        "meta/flow_status",
        json!({ "run_id": "00000000-0000-4000-8000-000000000000" }),
    )
    .await;
    assert_eq!(
        masked(&bobs, &run_id),
        masked(&absent, "00000000-0000-4000-8000-000000000000"),
        "another person reads her run as a run that does not exist"
    );
    let listed = console_rpc_as(&app, Some(&bob), "meta/list_runs", json!({})).await;
    assert!(
        !listed.to_string().contains("alpha-side") && !listed.to_string().contains(&run_id),
        "another person's run listing names neither her run nor her side chat: {listed:#}"
    );
    let listed = console_rpc_as(&app, Some(&alice), "meta/list_runs", json!({})).await;
    assert!(
        listed.to_string().contains(&run_id),
        "her own listing names her run: {listed:#}"
    );
    Ok(())
}

/// The members a private side chat's own turns create in a mob of their own
/// (a `mob_create` mob, and the implicit mob `delegate` runs its helpers in)
/// are private to the side chat's owner, and the shared topology never wires
/// them: each carries the owner on its roster row and is seated exempt from
/// the definition's wiring. Another person sees neither, before and after the
/// gateway restarts; the owner sees both.
#[tokio::test]
async fn members_a_private_side_chat_creates_in_child_mobs_are_private() -> TestResult {
    const MOB: &str = "private-child-mobs";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side_chat = AgentIdentity::from("alpha-side");
    runtime.handle().ensure_member_live(&side_chat).await?;
    let side_session = runtime
        .handle()
        .get_member(&side_chat)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("the side chat has a session")?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;

    // Its `mob_create`: a mob of its own, owned by its session, with a
    // member seated for that session as the agent mob tools seat one.
    let team_id = meerkat_mob::MobId::from("alpha-side-team");
    let team: meerkat_mob::MobDefinition = serde_json::from_value(json!({
        "id": "alpha-side-team",
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true }
        } }
    }))?;
    tools
        .mob_create_definition_with_owner_bridge_session(team, side_session.clone(), true, false)
        .await?;
    let team_handle = tools.handle_for(&team_id).await?;
    Box::pin(
        team_handle.spawn_spec_with_generated_owner_context(
            SpawnMemberSpec::new("worker", AgentIdentity::from("sub-helper"))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            side_session.clone(),
        ),
    )
    .await?;
    // Its `delegate`: the implicit mob of its session, with a helper.
    let implicit = tools
        .get_or_create_implicit_mob_for_bridge_session(&side_session.to_string(), "gpt-5.5")
        .await?;
    let implicit_handle = tools.handle_for(&implicit).await?;
    Box::pin(
        implicit_handle.spawn_spec_with_generated_owner_context(
            SpawnMemberSpec::new("delegate", AgentIdentity::from("delegate-helper"))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            side_session.clone(),
        ),
    )
    .await?;

    for (handle, member) in [
        (&team_handle, "sub-helper"),
        (&implicit_handle, "delegate-helper"),
    ] {
        let entry = handle
            .get_member(&AgentIdentity::from(member))
            .await?
            .ok_or_else(|| format!("{member} is seated"))?;
        assert_eq!(
            entry.labels.get(PRIVATE_TO),
            Some(&alice_scope),
            "{member} is private to the side chat's owner: {:?}",
            entry.labels
        );
        assert_eq!(
            entry.definition_wiring,
            meerkat_mob::DefinitionWiring::Exempt,
            "{member} is seated outside the definition's wiring"
        );
    }
    for member in ["sub-helper", "delegate-helper"] {
        assert!(
            row_shown_as(&sidebar(&app, Some(&bob)).await, member).is_none(),
            "another person does not see {member}"
        );
        assert!(
            row_shown_as(&sidebar(&app, Some(&alice)).await, member).is_some(),
            "its owner sees {member}"
        );
    }

    // The gateway restarts over the same state.
    runtime.handle().shutdown().await?;
    let _ = runtime
        .stand_down_child_mobs(std::time::Instant::now() + std::time::Duration::from_secs(90))
        .await;
    drop(runtime);
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    for member in ["sub-helper", "delegate-helper"] {
        assert!(
            row_shown_as(&sidebar(&app, Some(&bob)).await, member).is_none(),
            "after a restart another person still does not see {member}"
        );
        let read = console_rpc_as(
            &app,
            Some(&bob),
            "meta/get_member",
            json!({ "member_id": member }),
        )
        .await;
        let absent = console_rpc_as(
            &app,
            Some(&bob),
            "meta/get_member",
            json!({ "member_id": "nobody-here" }),
        )
        .await;
        assert_eq!(masked(&read, member), masked(&absent, "nobody-here"));
    }
    Ok(())
}

/// `member`'s own `mob_create` of the mob `mob_id`, made by the agent mob
/// tools of its session as its turn makes one: the mob's creation record
/// names the member as its creator (`MobProvenance::OperatorMember`).
pub(super) async fn own_mob_create(
    runtime: &MobRuntime,
    member: &str,
    mob_id: &str,
) -> Result<meerkat_mob::MobHandle, Box<dyn std::error::Error + Send + Sync>> {
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let surface: Arc<dyn meerkat_core::AgentToolDispatcher> =
        Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
            Arc::clone(&tools),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()?,
            "gpt-5.5".to_string(),
            member_session(runtime, member).await?,
            None,
            None,
            None,
        ));
    agent_tool_call(
        &surface,
        "mob_create",
        json!({ "definition": {
            "id": mob_id,
            "profiles": { "worker": {
                "model": "gpt-5.5",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true },
            } },
        } }),
    )
    .await?;
    let handle = tools.handle_for(&meerkat_mob::MobId::from(mob_id)).await?;
    let provenance = handle.provenance().await?;
    assert!(
        matches!(
            &provenance,
            meerkat_mob::MobProvenance::OperatorMember { creator_identity, .. }
                if creator_identity.as_str() == member
        ),
        "the create is recorded as {member}'s own: {provenance:?}"
    );
    Ok(handle)
}

/// The private owner on the roster row of `member`, seated in `mob` for
/// `owner_session` as the agent mob tools seat a member.
pub(super) async fn seated_private_owner(
    mob: &meerkat_mob::MobHandle,
    member: &str,
    owner_session: meerkat_core::types::SessionId,
) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
    Box::pin(
        mob.spawn_spec_with_generated_owner_context(
            SpawnMemberSpec::new("worker", AgentIdentity::from(member))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
            owner_session,
        ),
    )
    .await?;
    Ok(roster_labels(mob, member).await?.remove(PRIVATE_TO))
}

/// `runtime` stopped and composed again over its state directory `state`,
/// as a gateway restart composes it, once its record of who its members are
/// private to has read every durable record.
pub(super) async fn restarted(
    runtime: MobRuntime,
    state: &std::path::Path,
    mob: &str,
) -> Result<MobRuntime, Box<dyn std::error::Error + Send + Sync>> {
    runtime.handle().shutdown().await?;
    let _ = runtime
        .stand_down_child_mobs(std::time::Instant::now() + std::time::Duration::from_secs(90))
        .await;
    drop(runtime);
    let runtime = persistent_gateway_runtime_in(state, mob, "", "").await?;
    let handle = runtime.handle();
    assert!(
        runtime.private_owners().seeded(&handle).await.landed(),
        "the restarted runtime reads who its members are private to"
    );
    Ok(runtime)
}

/// A mob a private side chat creates with its own `mob_create` (the agent
/// mob tools' create, whose record names the side chat as the creator)
/// stays private to the side chat's owner after the gateway restarts: who
/// the mob is private to is read again from its creation record, so a
/// member seated in it after the restart is private to that person, as one
/// seated before the restart is, and another person does not see it.
#[tokio::test]
async fn a_mob_a_private_side_chat_creates_itself_stays_private_after_a_restart() -> TestResult {
    const MOB: &str = "private-own-child-mob";
    const CREW: &str = "alpha-side-crew";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let crew = own_mob_create(&runtime, "alpha-side", CREW).await?;
    assert_eq!(
        seated_private_owner(
            &crew,
            "crew-before",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        Some(alice_scope.clone()),
        "before the restart the mob is private to the side chat's owner"
    );
    drop(crew);
    drop(app);

    let runtime = restarted(runtime, state.path(), MOB).await?;
    let crew = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(&meerkat_mob::MobId::from(CREW))
        .await?;
    assert_eq!(
        seated_private_owner(
            &crew,
            "crew-after",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        Some(alice_scope),
        "after the restart the mob is still private to the side chat's owner"
    );
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    assert!(
        row_shown_as(
            &sidebar(&app, Some(&bearer(bob_claims()))).await,
            "crew-after"
        )
        .is_none(),
        "another person does not see a member seated in it after the restart"
    );
    assert!(
        row_shown_as(&sidebar(&app, Some(&alice)).await, "crew-after").is_some(),
        "its owner sees it"
    );
    Ok(())
}

/// A mob a shared member creates with its own `mob_create` is private to no
/// one, before and after the gateway restarts: its creation record names a
/// member that is private to no one, so a member seated in it carries no
/// private owner and every person sees it. A member of the same name that is
/// private to a person, seated in another mob, changes nothing: the creator
/// is read in the mob the record names.
#[tokio::test]
async fn a_mob_a_shared_member_creates_itself_stays_shared_after_a_restart() -> TestResult {
    const MOB: &str = "shared-own-child-mob";
    const CREW: &str = "alpha-crew";
    const SIDE_CREW: &str = "alpha-side-crew";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    // The creator's namesake: a private side chat's own mob seats a member
    // called `alpha`, private to the side chat's owner.
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side_crew = own_mob_create(&runtime, "alpha-side", SIDE_CREW).await?;
    assert_eq!(
        seated_private_owner(
            &side_crew,
            "alpha",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        Some(alice_scope),
        "the namesake in the side chat's mob is private to the side chat's owner"
    );
    drop(side_crew);
    drop(app);
    let crew = own_mob_create(&runtime, "alpha", CREW).await?;
    assert_eq!(
        seated_private_owner(
            &crew,
            "shared-crew-before",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        None,
        "before the restart the mob is private to no one"
    );
    drop(crew);

    let runtime = restarted(runtime, state.path(), MOB).await?;
    let crew = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(&meerkat_mob::MobId::from(CREW))
        .await?;
    assert_eq!(
        seated_private_owner(
            &crew,
            "shared-crew-after",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        None,
        "after the restart the mob is still private to no one"
    );
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    for person in [bearer(alice_claims()), bearer(bob_claims())] {
        assert!(
            row_shown_as(&sidebar(&app, Some(&person)).await, "shared-crew-after").is_some(),
            "every person sees a member seated in it after the restart"
        );
    }
    Ok(())
}

/// The agent mob tools of `member`'s session, as its turn holds them.
async fn member_mob_tools(
    runtime: &MobRuntime,
    member: &str,
) -> Result<Arc<dyn meerkat_core::AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
    Ok(Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
        runtime.agent_mob_mcp_state().ok_or("agent mob tools")?,
        None,
        meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()?,
        "gpt-5.5".to_string(),
        member_session(runtime, member).await?,
        None,
        None,
        None,
    )))
}

/// `member`'s own `mob_destroy` of the mob `mob_id` it created, made by the
/// agent mob tools of its session as its turn makes one: afterwards no mob
/// is hosted under the id.
async fn own_mob_destroy(runtime: &MobRuntime, member: &str, mob_id: &str) -> TestResult {
    let surface = member_mob_tools(runtime, member).await?;
    agent_tool_call(&surface, "mob_destroy", json!({ "mob_id": mob_id })).await?;
    let hosted = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(&meerkat_mob::MobId::from(mob_id))
        .await;
    assert!(
        matches!(hosted, Err(meerkat_mob::MobError::MobNotFound(_))),
        "no mob is hosted under '{mob_id}' once {member} destroyed it"
    );
    Ok(())
}

/// `member`'s own `mob_create` of a mob `mob_id` whose only profile names a
/// model nothing defines: the create is admitted, and fails when the mob is
/// built, so no mob is hosted under the id.
async fn own_mob_create_that_fails(runtime: &MobRuntime, member: &str, mob_id: &str) -> TestResult {
    let surface = member_mob_tools(runtime, member).await?;
    let failed = agent_tool_call(
        &surface,
        "mob_create",
        json!({ "definition": {
            "id": mob_id,
            "profiles": { "worker": {
                "model": "a-model-nothing-defines",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true },
            } },
        } }),
    )
    .await;
    assert!(
        failed.is_err(),
        "{member}'s create of '{mob_id}' fails: {failed:?}"
    );
    let hosted = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(&meerkat_mob::MobId::from(mob_id))
        .await;
    assert!(
        matches!(hosted, Err(meerkat_mob::MobError::MobNotFound(_))),
        "no mob is hosted under '{mob_id}' after {member}'s create of it failed"
    );
    Ok(())
}

/// `member`'s own `mob_create` under the id of the hosted mob `hosted`: the
/// create is refused before anything of a new mob exists, and the mob
/// hosted under the id stays the one it was.
async fn own_mob_create_under_a_hosted_id(
    runtime: &MobRuntime,
    member: &str,
    hosted: &meerkat_mob::MobHandle,
) -> TestResult {
    let mob_id = hosted.mob_id().to_string();
    let surface = member_mob_tools(runtime, member).await?;
    let refused = agent_tool_call(
        &surface,
        "mob_create",
        json!({ "definition": {
            "id": mob_id,
            "profiles": { "worker": {
                "model": "gpt-5.5",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true },
            } },
        } }),
    )
    .await;
    assert!(
        refused.is_err(),
        "{member}'s create under the hosted id '{mob_id}' is refused: {refused:?}"
    );
    let now = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(hosted.mob_id())
        .await?;
    assert!(
        now.incarnation() == hosted.incarnation(),
        "the mob hosted under '{mob_id}' is the one it was"
    );
    Ok(())
}

/// How a member is seated in a mob a member created, and who sees it.
#[derive(Debug, PartialEq, Eq)]
struct Seat {
    /// The private owner on its roster row.
    private_to: Option<String>,
    /// Whether it is seated exempt from the definition's wiring rules.
    exempt: bool,
    /// Whether Alice's sidebar lists it.
    alice_sees: bool,
    /// Whether Bob's sidebar lists it.
    bob_sees: bool,
}

/// `member`, seated in `mob` for `owner_session` as the agent mob tools seat
/// a member, as its roster row and the two people's sidebars show it. The
/// console answers a sidebar from its last walk of the rosters and walks
/// again in the background, so the sidebars are read until a walk made
/// after the seating answers: one that lists the member for Alice, who sees
/// it whether it is private to her or to no one. Bob's is read after hers.
async fn seat_in(
    app: &Router,
    mob: &meerkat_mob::MobHandle,
    member: &str,
    owner_session: meerkat_core::types::SessionId,
) -> Result<Seat, Box<dyn std::error::Error + Send + Sync>> {
    let private_to = seated_private_owner(mob, member, owner_session).await?;
    let exempt = mob
        .get_member(&AgentIdentity::from(member))
        .await?
        .ok_or_else(|| format!("{member} is seated"))?
        .definition_wiring
        == meerkat_mob::DefinitionWiring::Exempt;
    let alice = bearer(alice_claims());
    let mut alice_sees = false;
    for _ in 0..100 {
        alice_sees = row_shown_as(&sidebar(app, Some(&alice)).await, member).is_some();
        if alice_sees {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let bob_sees = row_shown_as(&sidebar(app, Some(&bearer(bob_claims()))).await, member).is_some();
    Ok(Seat {
        private_to,
        exempt,
        alice_sees,
        bob_sees,
    })
}

/// [`seat_in`], for a mob whose owner the record may have to read from the
/// mob's creation record first: a spawn refused as retryable is made again
/// once the record answers for the mob. Answers the seat, and how many
/// spawns were refused before it.
async fn seat_in_once_read(
    runtime: &MobRuntime,
    app: &Router,
    mob: &meerkat_mob::MobHandle,
    member: &str,
    owner_session: meerkat_core::types::SessionId,
) -> Result<(Seat, usize), Box<dyn std::error::Error + Send + Sync>> {
    let mut refused = 0;
    loop {
        match seat_in(app, mob, member, owner_session.clone()).await {
            Ok(seat) => return Ok((seat, refused)),
            Err(error) if refused < 3 && error.to_string().contains("retry") => refused += 1,
            Err(error) => return Err(error),
        }
        let answers = async {
            loop {
                let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from(member));
                if runtime
                    .private_owners()
                    .apply_child(mob.mob_id().as_str(), None, &mut spec)
                    .is_ok()
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(20), answers)
            .await
            .map_err(|_| format!("the record never answered for the mob of {member}"))?;
    }
}

/// The seat of a member private to the person whose caller scope is `owner`
/// (Alice): her roster label, outside the definition's wiring, on her
/// sidebar and not on Bob's.
fn private_seat(owner: &str) -> Seat {
    Seat {
        private_to: Some(owner.to_string()),
        exempt: true,
        alice_sees: true,
        bob_sees: false,
    }
}

/// The seat of a member private to no one: no owner, the definition's
/// wiring, on every person's sidebar.
fn shared_seat() -> Seat {
    Seat {
        private_to: None,
        exempt: false,
        alice_sees: true,
        bob_sees: true,
    }
}

/// A gateway runtime over `state` with a shared member `alpha` and Alice's
/// private side chat `alpha-side`, its console, and Alice's caller scope.
pub(super) async fn runtime_with_a_private_side_chat(
    state: &std::path::Path,
    mob: &str,
) -> Result<(MobRuntime, Router, String), Box<dyn std::error::Error + Send + Sync>> {
    let runtime = persistent_gateway_runtime_in(state, mob, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    Ok((runtime, app, alice_scope))
}

/// A mob a private side chat creates under an id a shared member's mob held
/// before it was destroyed is private to the side chat's owner: the members
/// seated in it carry the owner, sit outside the definition's wiring, and
/// another person does not see them. The earlier mob under the id was private
/// to no one, and that is not what the later mob is.
#[tokio::test]
async fn a_private_mob_under_an_id_a_shared_mob_used_is_private_to_its_own_creators_owner()
-> TestResult {
    const CREW: &str = "crew-shared-then-private";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "reused-id-shared-first").await?;

    let shared = own_mob_create(&runtime, "alpha", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &shared,
            "shared-first-helper",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        shared_seat(),
        "the shared member's mob is private to no one"
    );
    drop(shared);
    own_mob_destroy(&runtime, "alpha", CREW).await?;

    let private = own_mob_create(&runtime, "alpha-side", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &private,
            "private-second-helper",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        private_seat(&alice_scope),
        "the side chat's mob under the same id is private to the side chat's owner"
    );
    let bob = bearer(bob_claims());
    let read = console_rpc_as(
        &app,
        Some(&bob),
        "meta/get_member",
        json!({ "member_id": "private-second-helper" }),
    )
    .await;
    let absent = console_rpc_as(
        &app,
        Some(&bob),
        "meta/get_member",
        json!({ "member_id": "nobody-here" }),
    )
    .await;
    assert_eq!(
        masked(&read, "private-second-helper"),
        masked(&absent, "nobody-here"),
        "another person reads the side chat's helper as a member that does not exist"
    );
    Ok(())
}

/// A mob a shared member creates under an id a private side chat's mob held
/// before it was destroyed is private to no one: the members seated in it
/// carry no owner, take the definition's wiring, and every person sees them.
/// The earlier mob under the id was private to the side chat's owner, and
/// that is not what the later mob is.
#[tokio::test]
async fn a_shared_mob_under_an_id_a_private_mob_used_is_private_to_no_one() -> TestResult {
    const CREW: &str = "crew-private-then-shared";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "reused-id-private-first").await?;

    let private = own_mob_create(&runtime, "alpha-side", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &private,
            "private-first-helper",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        private_seat(&alice_scope),
        "the side chat's mob is private to the side chat's owner"
    );
    drop(private);
    own_mob_destroy(&runtime, "alpha-side", CREW).await?;

    let shared = own_mob_create(&runtime, "alpha", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &shared,
            "shared-second-helper",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        shared_seat(),
        "the shared member's mob under the same id is private to no one"
    );
    Ok(())
}

/// A shared member's create that fails after it was admitted decides
/// nothing for the mob a private side chat then creates under its id: that
/// mob is private to the side chat's owner, and its first member is seated
/// as that person's.
#[tokio::test]
async fn a_shared_members_failed_create_decides_nothing_for_a_private_mob_under_its_id()
-> TestResult {
    const CREW: &str = "crew-shared-create-failed";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "failed-create-shared-first").await?;
    assert!(
        runtime
            .private_owners()
            .seeded(&runtime.handle())
            .await
            .landed(),
        "the runtime has read who its members are private to"
    );

    own_mob_create_that_fails(&runtime, "alpha", CREW).await?;
    let private = own_mob_create(&runtime, "alpha-side", CREW).await?;
    let (seat, _) = seat_in_once_read(
        &runtime,
        &app,
        &private,
        "private-after-failed-helper",
        member_session(&runtime, "alpha-side").await?,
    )
    .await?;
    assert_eq!(
        seat,
        private_seat(&alice_scope),
        "after a shared member's failed create, the side chat's mob under the id is private \
         to the side chat's owner"
    );
    Ok(())
}

/// The reverse: a private side chat's create that fails after it was
/// admitted decides nothing for the mob a shared member then creates under
/// its id. That mob is private to no one.
#[tokio::test]
async fn a_private_members_failed_create_decides_nothing_for_a_shared_mob_under_its_id()
-> TestResult {
    const CREW: &str = "crew-private-create-failed";
    let state = tempfile::tempdir()?;
    let (runtime, app, _alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "failed-create-private-first").await?;
    assert!(
        runtime
            .private_owners()
            .seeded(&runtime.handle())
            .await
            .landed(),
        "the runtime has read who its members are private to"
    );

    own_mob_create_that_fails(&runtime, "alpha-side", CREW).await?;
    let shared = own_mob_create(&runtime, "alpha", CREW).await?;
    let (seat, _) = seat_in_once_read(
        &runtime,
        &app,
        &shared,
        "shared-after-failed-helper",
        member_session(&runtime, "alpha").await?,
    )
    .await?;
    assert_eq!(
        seat,
        shared_seat(),
        "after a side chat's failed create, the shared member's mob under the id is private \
         to no one"
    );
    Ok(())
}

/// A create refused before it is admitted, because a mob is hosted under
/// its id, decides nothing for that mob: the members seated in the hosted
/// mob afterwards are private to whom its own creator is private to. In
/// both orders: a shared member's create under the id of a private side
/// chat's mob, and a private side chat's create under the id of a shared
/// member's mob.
#[tokio::test]
async fn a_create_refused_under_a_hosted_id_decides_nothing_for_the_hosted_mob() -> TestResult {
    const PRIVATE: &str = "crew-hosted-private";
    const SHARED: &str = "crew-hosted-shared";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "create-under-hosted-id").await?;

    let private = own_mob_create(&runtime, "alpha-side", PRIVATE).await?;
    own_mob_create_under_a_hosted_id(&runtime, "alpha", &private).await?;
    assert_eq!(
        seat_in(
            &app,
            &private,
            "private-hosted-helper",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        private_seat(&alice_scope),
        "the side chat's mob stays private to the side chat's owner"
    );

    let shared = own_mob_create(&runtime, "alpha", SHARED).await?;
    own_mob_create_under_a_hosted_id(&runtime, "alpha-side", &shared).await?;
    assert_eq!(
        seat_in(
            &app,
            &shared,
            "shared-hosted-helper",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        shared_seat(),
        "the shared member's mob stays private to no one"
    );
    Ok(())
}

/// A mob created again under its id by a creator of the same owner is
/// seated at once, with no refusal: after a destroy, for a private side
/// chat and for a shared member, and after the same creator's failed
/// create.
#[tokio::test]
async fn a_mob_created_again_for_the_same_owner_is_seated_without_a_refusal() -> TestResult {
    const PRIVATE: &str = "crew-again-private";
    const SHARED: &str = "crew-again-shared";
    const FAILED: &str = "crew-again-after-failed";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "created-again-same-owner").await?;

    for (creator, mob_id, seat) in [
        ("alpha-side", PRIVATE, private_seat(&alice_scope)),
        ("alpha", SHARED, shared_seat()),
    ] {
        let first = own_mob_create(&runtime, creator, mob_id).await?;
        assert_eq!(
            seat_in(
                &app,
                &first,
                &format!("{mob_id}-first-helper"),
                member_session(&runtime, creator).await?
            )
            .await?,
            seat,
            "{creator}'s first mob '{mob_id}'"
        );
        drop(first);
        own_mob_destroy(&runtime, creator, mob_id).await?;
        let again = own_mob_create(&runtime, creator, mob_id).await?;
        assert_eq!(
            seat_in(
                &app,
                &again,
                &format!("{mob_id}-second-helper"),
                member_session(&runtime, creator).await?
            )
            .await?,
            seat,
            "{creator}'s mob '{mob_id}' created again is seated at once"
        );
    }

    own_mob_create_that_fails(&runtime, "alpha-side", FAILED).await?;
    let after_failed = own_mob_create(&runtime, "alpha-side", FAILED).await?;
    assert_eq!(
        seat_in(
            &app,
            &after_failed,
            "again-after-failed-helper",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        private_seat(&alice_scope),
        "the side chat's mob after its own failed create is seated at once"
    );
    Ok(())
}

/// What the record of who a created mob is private to answers a spawn into
/// the mob `mob_id`: the person a member would be seated for (`None` for no
/// one), or the refusal's text while the record holds nothing certain.
fn recorded_mob_owner(runtime: &MobRuntime, mob_id: &str) -> Result<Option<String>, String> {
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("record-probe"));
    runtime
        .private_owners()
        .apply_child(mob_id, None, &mut spec)
        .map(|()| {
            spec.labels
                .as_ref()
                .and_then(|labels| labels.get(PRIVATE_TO).cloned())
        })
        .map_err(|error| error.to_string())
}

/// A destroy that is made again drops nothing of another mob. While a
/// destroyed mob's storage cleanup is still owed, its id takes no other mob:
/// another person's side chat is refused the create before it is admitted,
/// so nothing is recorded for that person. Once the destroy made again has
/// settled the cleanup, the other side chat creates a mob under the id,
/// private to its own person. A further destroy call by the first mob's
/// creator is refused and releases nothing: the later mob keeps its owner,
/// and its first member is seated without a refusal, private to that person
/// and not shown to the first.
#[tokio::test]
async fn a_destroy_made_again_drops_nothing_of_a_later_mob_under_the_id() -> TestResult {
    const CREW: &str = "crew-two-private-creators";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "destroy-made-again").await?;
    let bob = bearer(bob_claims());
    let bob_scope = caller_scope(&app, &bob).await;
    assert_ne!(alice_scope, bob_scope, "two people");
    let forked = fork_on_console(&app, Some(&bob), "alpha", "alpha-side-bob").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let crew = meerkat_mob::MobId::from(CREW);
    let definition = json!({ "definition": {
        "id": CREW,
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true },
        } },
    } });

    // The first person's side chat creates the mob: it is hers.
    let first = own_mob_create(&runtime, "alpha-side", CREW).await?;
    assert_eq!(
        recorded_mob_owner(&runtime, CREW),
        Ok(Some(alice_scope.clone())),
        "the first mob is private to its creator's person"
    );
    drop(first);

    // A reader of the mob's store keeps its destroy's storage cleanup owed.
    // The destroy and the one made again are the host's: the release runs
    // the same for every caller of a destroy.
    let store = child_mob_store(state.path(), CREW).ok_or("the created mob has a store")?;
    let reader = meerkat_mob::MobStorage::persistent(&store).map_err(|error| error.to_string())?;
    let incomplete = tools
        .mob_destroy(&crew)
        .await
        .err()
        .ok_or("the destroy's storage cleanup stays owed while the reader holds the store")?;
    assert!(
        matches!(
            incomplete,
            meerkat_mob_mcp::MobMcpDestroyError::Incomplete { .. }
        ),
        "{incomplete}"
    );
    assert!(
        matches!(
            tools.handle_for(&crew).await,
            Err(meerkat_mob::MobError::MobNotFound(_))
        ),
        "the destroy itself completed: no mob is hosted under the id"
    );

    // While that cleanup is owed, the id takes no other mob, and the create
    // that is refused decides nothing for its creator's person.
    let second_creator = member_mob_tools(&runtime, "alpha-side-bob").await?;
    let refused = agent_tool_call(&second_creator, "mob_create", definition)
        .await
        .err()
        .ok_or("no mob is created under an id whose destroyed mob's cleanup is owed")?;
    assert!(
        refused.to_string().contains("still outstanding"),
        "{refused}"
    );
    assert_ne!(
        recorded_mob_owner(&runtime, CREW),
        Ok(Some(bob_scope.clone())),
        "the refused create recorded nothing for its creator's person"
    );

    // The destroy made again by its caller, once the reader is gone, runs
    // the release again and settles the cleanup.
    drop(reader);
    tools
        .mob_destroy(&crew)
        .await
        .map_err(|error| error.to_string())?;

    // The other person's side chat creates a mob under the id: it is his.
    let second = own_mob_create(&runtime, "alpha-side-bob", CREW).await?;
    assert_eq!(
        recorded_mob_owner(&runtime, CREW),
        Ok(Some(bob_scope.clone())),
        "the later mob is private to its own creator's person"
    );

    // A further destroy call by the first creator reaches neither mob.
    let first_creator = member_mob_tools(&runtime, "alpha-side").await?;
    let further = agent_tool_call(&first_creator, "mob_destroy", json!({ "mob_id": CREW })).await;
    eprintln!("the first creator's further destroy call answers: {further:?}");
    assert!(
        matches!(
            &further,
            Err(meerkat_core::ToolError::AccessDenied { name }) if name == "mob_destroy"
        ),
        "the first creator has no say over the later mob: {further:?}"
    );
    assert_eq!(
        tools.handle_for(&crew).await?.incarnation(),
        second.incarnation(),
        "the later mob is still the one hosted under the id"
    );
    assert_eq!(
        recorded_mob_owner(&runtime, CREW),
        Ok(Some(bob_scope.clone())),
        "the later mob keeps its owner"
    );
    let (seat, refused_spawns) = seat_in_once_read(
        &runtime,
        &app,
        &second,
        "second-creators-helper",
        member_session(&runtime, "alpha-side-bob").await?,
    )
    .await?;
    assert_eq!(
        refused_spawns, 0,
        "its first member is seated without a refusal"
    );
    assert_eq!(
        seat,
        Seat {
            private_to: Some(bob_scope),
            exempt: true,
            alice_sees: false,
            bob_sees: true,
        },
        "private to the later creator's person, and not shown to the first"
    );
    Ok(())
}

/// A gateway restart keeps nothing of the record but what the mobs' own
/// creation records say. A mob a private side chat created under an id a
/// shared member's destroyed mob used is read after a restart from its own
/// creation record: a member seated in it then is private to the side
/// chat's owner. Once that mob is destroyed and the gateway restarts again,
/// nothing is left of it, and a mob a shared member creates under the id is
/// private to no one.
#[tokio::test]
async fn a_restart_reads_a_mob_under_a_reused_id_from_its_own_creation_record() -> TestResult {
    const MOB: &str = "reused-id-restart";
    const CREW: &str = "crew-reused-across-restarts";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) = runtime_with_a_private_side_chat(state.path(), MOB).await?;

    let shared = own_mob_create(&runtime, "alpha", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &shared,
            "shared-before-restart-helper",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        shared_seat(),
        "the shared member's mob is private to no one"
    );
    drop(shared);
    own_mob_destroy(&runtime, "alpha", CREW).await?;
    drop(own_mob_create(&runtime, "alpha-side", CREW).await?);
    drop(app);

    // Between the create and a later spawn.
    let runtime = restarted(runtime, state.path(), MOB).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let private = runtime
        .agent_mob_mcp_state()
        .ok_or("agent mob tools")?
        .handle_for(&meerkat_mob::MobId::from(CREW))
        .await?;
    assert_eq!(
        seat_in(
            &app,
            &private,
            "private-after-restart-helper",
            member_session(&runtime, "alpha-side").await?
        )
        .await?,
        private_seat(&alice_scope),
        "after a restart the side chat's mob is private to the side chat's owner"
    );
    drop(private);
    own_mob_destroy(&runtime, "alpha-side", CREW).await?;
    drop(app);

    // Between the destroy and the next create.
    let runtime = restarted(runtime, state.path(), MOB).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let shared = own_mob_create(&runtime, "alpha", CREW).await?;
    assert_eq!(
        seat_in(
            &app,
            &shared,
            "shared-after-restart-helper",
            member_session(&runtime, "alpha").await?
        )
        .await?,
        shared_seat(),
        "after the destroy and a restart, the shared member's mob under the id is private \
         to no one"
    );
    Ok(())
}

/// A spawn into a hosted mob the record holds nothing for is refused as
/// retryable, never seated as private to no one. The record then reads the
/// mob's own creation record, and the spawn made again is seated by it: as
/// private to the side chat's owner in a side chat's mob, and as private to
/// no one in a shared member's. The record's own reading of the created mob
/// is waited for before the record is made to hold nothing for it, and the
/// reading that follows is the one its reading of the mob set makes.
#[tokio::test]
async fn a_spawn_into_a_hosted_mob_the_record_does_not_know_is_refused_until_it_is_read()
-> TestResult {
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "unknown-hosted-mob").await?;
    let owners = runtime.private_owners();
    assert!(
        owners.seeded(&runtime.handle()).await.landed(),
        "the runtime has read who its members are private to"
    );
    for (creator, mob_id, expected) in [
        (
            "alpha-side",
            "crew-unknown-private",
            private_seat(&alice_scope),
        ),
        ("alpha", "crew-unknown-shared", shared_seat()),
    ] {
        let mob = own_mob_create(&runtime, creator, mob_id).await?;
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while !owners.has_read_the_mob(mob_id) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .map_err(|_| format!("the record never read the mob '{mob_id}'"))?;
        owners.forget_mob_in_tests(mob_id);
        let helper = format!("{mob_id}-helper");
        let session = member_session(&runtime, creator).await?;
        let refusal = seat_in(&app, &mob, &helper, session.clone())
            .await
            .err()
            .ok_or("a spawn into a mob the record holds nothing for is refused")?
            .to_string();
        assert!(
            refusal.contains("retry"),
            "the first spawn into '{mob_id}' is refused as retryable while the record does not \
             know the mob: {refusal}"
        );
        owners.read_loaded_mobs().await?;
        assert_eq!(
            seat_in(&app, &mob, &helper, session).await?,
            expected,
            "{creator}'s mob '{mob_id}' is seated by its own creation record"
        );
    }
    Ok(())
}

/// The store file the agent mob tools keep mob `mob_id` in, under `state`.
fn child_mob_store(state: &std::path::Path, mob_id: &str) -> Option<std::path::PathBuf> {
    let name = format!("mob--{mob_id}.db");
    let mut dirs = vec![state.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.file_name().is_some_and(|file| file == name.as_str()) {
                return Some(path);
            }
        }
    }
    None
}

/// A mob whose creation record cannot say which member created it (several
/// rosters named the session that created it, and the record picks none) is
/// not taken to be private to no one when its record is read again, as it is
/// after a restart: who it is private to cannot be read, so a spawn into it
/// is refused, and the refusal asks for no retry. A mob the host created is
/// read by the same seed as private to no one, and a spawn into it is left as
/// it is.
#[tokio::test]
async fn a_spawn_into_a_mob_whose_record_names_several_rosters_is_refused() -> TestResult {
    const SEVERAL: &str = "several-rosters-mob";
    const HOSTS: &str = "host-created-mob";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), "undecided-creator", "", "").await?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let sessions = runtime
        .session_service()
        .ok_or("the runtime's session service")?
        .clone();
    for (mob_id, provenance) in [
        (
            SEVERAL,
            Some(meerkat_mob::MobProvenance::Ambiguous {
                matching_rosters: 2,
            }),
        ),
        (HOSTS, None),
    ] {
        let definition: meerkat_mob::MobDefinition = serde_json::from_value(json!({
            "id": mob_id,
            "profiles": { "worker": {
                "model": "gpt-5.5",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true }
            } }
        }))?;
        let mut builder =
            meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
                .with_session_service(Arc::clone(&sessions))
                .with_default_llm_client(Arc::new(meerkat_client::TestClient::default()));
        if let Some(provenance) = provenance {
            builder = builder.with_provenance(provenance);
        }
        let mob = builder.create().await?;
        tools
            .try_mob_insert_handle(meerkat_mob::MobId::from(mob_id), mob)
            .await?;
    }
    // The record as a restart builds it: a new one, read from the durable
    // records of the same mobs.
    let owners = crate::private_owners::PrivateOwners::default();
    owners.bind_child_mobs(&tools);
    assert!(
        owners.seeded(&runtime.handle()).await.landed(),
        "the record reads every mob's durable records"
    );

    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
    let refusal = owners
        .apply_child(SEVERAL, None, &mut spec)
        .expect_err("a spawn into a mob whose creator its record cannot name is refused")
        .to_string();
    assert!(
        refusal.contains(SEVERAL) && !refusal.contains("retry"),
        "the refusal names the mob and asks for no retry: {refusal}"
    );

    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
    owners.apply_child(HOSTS, None, &mut spec)?;
    assert_eq!(
        spec.labels
            .as_ref()
            .and_then(|labels| labels.get(PRIVATE_TO)),
        None,
        "a spawn into a mob the host created is private to no one"
    );
    Ok(())
}

/// A mob built with `provenance` as its creation record (the host's when
/// none is given) and handed to the agent mob tools of `runtime` as a mob
/// they manage: it reaches them with no create admission.
async fn inserted_mob(
    runtime: &MobRuntime,
    mob_id: &str,
    provenance: Option<meerkat_mob::MobProvenance>,
) -> Result<meerkat_mob::MobHandle, Box<dyn std::error::Error + Send + Sync>> {
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let sessions = runtime
        .session_service()
        .ok_or("the runtime's session service")?
        .clone();
    let definition: meerkat_mob::MobDefinition = serde_json::from_value(json!({
        "id": mob_id,
        "profiles": { "worker": {
            "model": "gpt-5.5",
            "runtime_mode": "turn_driven",
            "tools": { "comms": true }
        } }
    }))?;
    let mut builder =
        meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
            .with_session_service(sessions)
            .with_default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    if let Some(provenance) = provenance {
        builder = builder.with_provenance(provenance);
    }
    let mob = builder.create().await?;
    tools
        .try_mob_insert_handle(meerkat_mob::MobId::from(mob_id), mob.clone())
        .await?;
    Ok(mob)
}

/// A creation record that names the member `creator` of the mob `mob` as
/// that mob ran at `incarnation`.
fn created_by_a_member(
    mob: &meerkat_mob::MobId,
    incarnation: meerkat_core::service::MobIncarnationId,
    creator: &str,
) -> meerkat_mob::MobProvenance {
    meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: mob.clone(),
        parent_incarnation: incarnation,
        creator_identity: AgentIdentity::from(creator),
        creator_generation: meerkat_mob::Generation::INITIAL,
        owner_session: meerkat_core::types::SessionId::new(),
    }
}

/// A creation record that names the member `creator` of the mob `mob` as it
/// is seated there: at its generation, on its session.
async fn created_by_the_seated_member(
    mob: &meerkat_mob::MobHandle,
    creator: &str,
) -> Result<meerkat_mob::MobProvenance, Box<dyn std::error::Error + Send + Sync>> {
    let seated = mob
        .get_member(&AgentIdentity::from(creator))
        .await?
        .ok_or("the creating member is seated")?;
    Ok(meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: mob.mob_id().clone(),
        parent_incarnation: mob.incarnation(),
        creator_identity: AgentIdentity::from(creator),
        creator_generation: seated.generation,
        owner_session: seated
            .bridge_session_id()
            .cloned()
            .ok_or("the creating member has a session")?,
    })
}

/// A mob whose creation record names a creating member that nothing says
/// the owner of (the member's mob is not hosted at the incarnation the
/// record holds, and no record of the member was read) is not taken to be
/// private to no one when its record is read, as it is after a restart: a
/// spawn into it is refused, and the refusal says what the mob waits for.
/// The creating member is the one the record names: a member of the mob
/// that ran at the incarnation the record holds. Another mob hosted under
/// that mob's id, with a member of the creating member's name, is not that
/// mob and says nothing. The mob that runs at the record's incarnation
/// settles it, by its member's own record there: private to no one for a
/// shared member, private to its person for a private one.
#[tokio::test]
async fn a_mob_read_whose_creating_members_owner_nothing_says_is_not_private_to_no_one()
-> TestResult {
    const NOT_HOSTED: &str = "crew-of-a-creator-nothing-hosts";
    const NAMESAKE: &str = "crew-of-a-creators-namesake";
    const BY_SHARED: &str = "crew-of-a-shared-creator";
    const BY_PRIVATE: &str = "crew-of-a-private-creator";
    const CREATORS_MOB: &str = "mob-of-a-creator";
    const CREATOR: &str = "creator";
    let state = tempfile::tempdir()?;
    let (runtime, _app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "unknown-creating-member").await?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;

    // The creating member's mob, hosted, with the member seated in it:
    // private to no one.
    let creators_mob = inserted_mob(&runtime, CREATORS_MOB, None).await?;
    Box::pin(
        creators_mob.spawn_spec(
            SpawnMemberSpec::new("worker", AgentIdentity::from(CREATOR))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ),
    )
    .await?;
    // Four mobs, by what their creation records name: a member of a mob
    // nothing hosts; the member's name in the hosted mob's id at an
    // incarnation no mob runs at; that member at the hosted mob's own
    // incarnation; and the private side chat of the runtime's own mob.
    let own_mob = runtime.handle();
    let by_shared = created_by_the_seated_member(&creators_mob, CREATOR).await?;
    let by_private = created_by_the_seated_member(&own_mob, "alpha-side").await?;
    for (mob_id, provenance) in [
        (
            NOT_HOSTED,
            created_by_a_member(
                &meerkat_mob::MobId::from("a-mob-nothing-hosts"),
                meerkat_core::service::MobIncarnationId::mint(),
                CREATOR,
            ),
        ),
        (
            NAMESAKE,
            created_by_a_member(
                creators_mob.mob_id(),
                meerkat_core::service::MobIncarnationId::mint(),
                CREATOR,
            ),
        ),
        (BY_SHARED, by_shared),
        (BY_PRIVATE, by_private),
    ] {
        inserted_mob(&runtime, mob_id, Some(provenance)).await?;
    }

    // The record as a restart builds it: a new one, read from the durable
    // records of the same mobs.
    let owners = crate::private_owners::PrivateOwners::default();
    owners.bind_child_mobs(&tools);
    assert!(
        owners.seeded(&runtime.handle()).await.landed(),
        "the record reads every mob's durable records"
    );
    let seated = |mob_id: &str| {
        let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
        owners
            .apply_child(mob_id, None, &mut spec)
            .map(|()| spec.labels.and_then(|mut labels| labels.remove(PRIVATE_TO)))
    };
    for (mob_id, when) in [
        (
            NOT_HOSTED,
            "no mob is hosted under the creating member's mob id",
        ),
        (
            NAMESAKE,
            "another mob is hosted under the creating member's mob id, a namesake seated in it",
        ),
    ] {
        let refusal = seated(mob_id)
            .expect_err("a mob whose creating member's owner nothing says is not seated into")
            .to_string();
        assert!(
            refusal.contains(mob_id)
                && refusal.contains("is not known")
                && !refusal.contains("retry"),
            "{when}: the refusal names the mob and says what it waits for: {refusal}"
        );
    }
    assert_eq!(
        seated(BY_SHARED)?,
        None,
        "a creating member of the mob hosted at the record's incarnation settles the mob by its \
         own record there: private to no one"
    );
    assert_eq!(
        seated(BY_PRIVATE)?,
        Some(alice_scope),
        "a creating member private to a person: the mob is that person's"
    );
    Ok(())
}

/// The quarantine of mob `mob_id`, as the agent mob tools list it: its
/// class, the restore attempts that ended since it was quarantined, and
/// whether one is in flight.
async fn quarantine_of(
    tools: &meerkat_mob_mcp::MobMcpState,
    mob_id: &str,
) -> Result<(meerkat_mob::MobQuarantineClass, u64, bool), Box<dyn std::error::Error + Send + Sync>>
{
    let row = tools
        .quarantined_mobs()
        .await?
        .into_iter()
        .find(|row| row.mob_id.as_str() == mob_id)
        .ok_or_else(|| format!("'{mob_id}' is quarantined"))?;
    Ok((row.class, row.attempts, row.retrying))
}

/// The mob of a creating member is never loaded, and no restore of it is
/// tried, to decide who the mob that member created is private to. A
/// private side chat's mob seats a member that creates a mob of its own.
/// At the next start the store of the side chat's mob does not restore and
/// is quarantined, and the mob its member created is hosted without it. A
/// spawn into that mob is refused, with the refusal for a creating member
/// that is not seated in a hosted mob, and is not seated as private to no
/// one. The quarantined mob is as it was found: no restore of it was tried.
///
/// That answer is not final. Once the side chat's mob is hosted again, at
/// the incarnation the creation record holds (its store is put back and
/// its restore is tried again by the host), the record reads the mob again
/// by itself, and a spawn made after that is seated private to the side
/// chat's owner, with no restart.
#[tokio::test]
async fn a_spawn_into_a_mob_whose_creators_mob_is_quarantined_is_refused_and_restores_nothing()
-> TestResult {
    const MOB: &str = "quarantined-creators-mob";
    const PARENT: &str = "crew-parent-quarantined";
    const GRANDCHILD: &str = "crew-grandchild-of-quarantined";
    const LEAD: &str = "parent-lead";
    let state = tempfile::tempdir()?;
    let (runtime, app, alice_scope) = runtime_with_a_private_side_chat(state.path(), MOB).await?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;

    let parent = own_mob_create(&runtime, "alpha-side", PARENT).await?;
    let ran_at = parent.incarnation();
    assert_eq!(
        seated_private_owner(&parent, LEAD, member_session(&runtime, "alpha-side").await?).await?,
        Some(alice_scope.clone()),
        "the member of the side chat's mob is private to the side chat's owner"
    );
    let lead_session = parent
        .get_member(&AgentIdentity::from(LEAD))
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("the member of the side chat's mob has a session")?;
    let lead_tools: Arc<dyn meerkat_core::AgentToolDispatcher> =
        Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
            Arc::clone(&tools),
            None,
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()?,
            "gpt-5.5".to_string(),
            lead_session.clone(),
            None,
            None,
            None,
        ));
    agent_tool_call(
        &lead_tools,
        "mob_create",
        json!({ "definition": {
            "id": GRANDCHILD,
            "profiles": { "worker": {
                "model": "gpt-5.5",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true },
            } },
        } }),
    )
    .await?;
    let grandchild = tools
        .handle_for(&meerkat_mob::MobId::from(GRANDCHILD))
        .await?;
    let creation = grandchild.provenance().await?;
    assert!(
        matches!(
            &creation,
            meerkat_mob::MobProvenance::OperatorMember { parent_mob_id, creator_identity, .. }
                if parent_mob_id.as_str() == PARENT && creator_identity.as_str() == LEAD
        ),
        "the mob's creation record names the member of the side chat's mob: {creation:?}"
    );
    drop((parent, grandchild, lead_tools, app));

    // The gateway stops, and the store of the side chat's mob is one that
    // does not restore when it starts again.
    runtime.handle().shutdown().await?;
    let _ = runtime
        .stand_down_child_mobs(std::time::Instant::now() + std::time::Duration::from_secs(90))
        .await;
    drop(tools);
    drop(runtime);
    let store = child_mob_store(state.path(), PARENT).ok_or("the store of the side chat's mob")?;
    // The store as the stopped gateway left it, with the files beside it.
    let store_files = ["", "-wal", "-shm"].map(|suffix| {
        let path = std::path::PathBuf::from(format!("{}{suffix}", store.display()));
        let kept = std::fs::read(&path).ok();
        (path, kept)
    });
    std::fs::write(&store, b"not a sqlite database")?;
    for sidecar in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{sidecar}", store.display()));
    }

    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    assert!(
        runtime
            .private_owners()
            .seeded(&runtime.handle())
            .await
            .landed(),
        "the restarted runtime reads who its members are private to"
    );
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let found = quarantine_of(&tools, PARENT).await?;
    let grandchild = tools
        .handle_for(&meerkat_mob::MobId::from(GRANDCHILD))
        .await?;
    let spawn_late = || {
        Box::pin(
            grandchild.spawn_spec_with_generated_owner_context(
                SpawnMemberSpec::new("worker", AgentIdentity::from("grandchild-late"))
                    .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
                lead_session.clone(),
            ),
        )
    };
    let refusal = spawn_late()
        .await
        .err()
        .ok_or("a spawn into the mob of a member whose mob is quarantined is refused")?
        .to_string();
    assert!(
        refusal.contains(GRANDCHILD)
            && refusal.contains("is not known")
            && !refusal.contains("retry"),
        "the refusal names the mob and says what it waits for: {refusal}"
    );
    assert!(
        grandchild
            .get_member(&AgentIdentity::from("grandchild-late"))
            .await?
            .is_none(),
        "nothing was seated"
    );
    assert_eq!(
        quarantine_of(&tools, PARENT).await?,
        found,
        "the quarantined mob is as it was found: no restore of it was tried"
    );

    // The store of the side chat's mob is put back, and the host has its
    // restore tried again: the mob is hosted at the incarnation it ran at.
    for (path, kept) in &store_files {
        match kept {
            Some(bytes) => std::fs::write(path, bytes)?,
            None => {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    let restored = tools
        .mob_restore_retry(&meerkat_mob::MobId::from(PARENT))
        .await?;
    assert!(
        matches!(restored, meerkat_mob_mcp::MobRestoreRetryOutcome::Restored),
        "the side chat's mob is restored: {restored:?}"
    );
    let parent = tools.handle_for(&meerkat_mob::MobId::from(PARENT)).await?;
    assert!(
        parent.incarnation() == ran_at,
        "the side chat's mob is hosted at the incarnation it ran at"
    );

    // The record reads the mobs the set came to manage by itself: the mob
    // is read again, now that its creating member's mob is hosted.
    let owners = runtime.private_owners();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("grandchild-late"));
            if owners.apply_child(GRANDCHILD, None, &mut spec).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| "the mob was never read again")?;
    spawn_late().await?;
    assert_eq!(
        roster_labels(&grandchild, "grandchild-late")
            .await?
            .remove(PRIVATE_TO),
        Some(alice_scope),
        "once its creator's mob is hosted again, the mob is private to the side chat's owner"
    );
    Ok(())
}

/// A temporary council's mob read from its records is decided by the
/// members the lookup finds for the session that convened the council, as
/// the create admission decides it. One member: the mob is private to
/// whoever that member is private to, or to no one for a shared member. One
/// member whose owner nothing says for certain (its mob is not hosted): the
/// mob is not taken to be private to no one; a spawn into it is refused
/// until that member's mob is hosted. No member (the council's record holds
/// a convener, and no roster names its session any more) and several
/// members: who the mob is private to cannot be read, and a spawn into it
/// is refused for good. A record of its own is used, so nothing but this
/// row writes it.
#[tokio::test]
async fn a_council_mob_read_again_is_decided_by_the_members_its_conveners_session_names()
-> TestResult {
    let state = tempfile::tempdir()?;
    let (runtime, _app, alice_scope) =
        runtime_with_a_private_side_chat(state.path(), "council-read-again").await?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let root = runtime.handle().mob_id().clone();
    let runs_at = runtime.handle().incarnation();
    // Each member as the lookup of its session finds it: seated at its
    // generation, on its session.
    let mut generation_of = BTreeMap::new();
    let mut session_of = BTreeMap::new();
    for name in ["alpha", "alpha-side"] {
        let seated = runtime
            .handle()
            .get_member(&AgentIdentity::from(name))
            .await?
            .ok_or("the member is seated")?;
        generation_of.insert(name, seated.generation);
        session_of.insert(
            name,
            seated
                .bridge_session_id()
                .cloned()
                .ok_or("the member has a session")?,
        );
    }
    let member = |name: &str| -> Result<crate::private_owners::Convener, String> {
        let generation = generation_of
            .get(name)
            .copied()
            .ok_or("a member this row seated")?;
        Ok((root.clone(), runs_at, AgentIdentity::from(name), generation))
    };
    let convened_on = |name: &str| {
        session_of
            .get(name)
            .cloned()
            .ok_or("a member this row seated")
    };
    let owners = crate::private_owners::PrivateOwners::default();
    owners.bind_child_mobs(&tools);
    let seated = |mob_id: &str| {
        let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
        owners
            .apply_child(mob_id, None, &mut spec)
            .map(|()| spec.labels.and_then(|mut labels| labels.remove(PRIVATE_TO)))
    };

    owners
        .record_council_mob_convened_by(
            &tools,
            "by-a-private-member",
            &[member("alpha-side")?],
            &convened_on("alpha-side")?,
        )
        .await;
    assert_eq!(
        seated("by-a-private-member")?,
        Some(alice_scope),
        "one member, private to a person: the mob is that person's"
    );
    owners
        .record_council_mob_convened_by(
            &tools,
            "by-a-shared-member",
            &[member("alpha")?],
            &convened_on("alpha")?,
        )
        .await;
    assert_eq!(
        seated("by-a-shared-member")?,
        None,
        "one member, private to no one: the mob is private to no one"
    );

    let elsewhere = (
        meerkat_mob::MobId::from("a-mob-nothing-hosts"),
        meerkat_core::service::MobIncarnationId::mint(),
        AgentIdentity::from("nobody"),
        member("alpha")?.3,
    );
    owners
        .record_council_mob_convened_by(
            &tools,
            "by-a-member-not-hosted",
            std::slice::from_ref(&elsewhere),
            &convened_on("alpha")?,
        )
        .await;
    let refusal = seated("by-a-member-not-hosted")
        .expect_err("a convener whose owner nothing says leaves the mob unknown")
        .to_string();
    assert!(
        refusal.contains("is not known") && !refusal.contains("retry"),
        "the refusal says what is not known and asks for no retry: {refusal}"
    );

    for (mob_id, conveners) in [
        ("by-no-member-now", Vec::new()),
        (
            "by-one-of-several",
            vec![member("alpha")?, member("alpha-side")?],
        ),
    ] {
        owners
            .record_council_mob_convened_by(&tools, mob_id, &conveners, &convened_on("alpha")?)
            .await;
        let refusal = seated(mob_id)
            .expect_err("a convener the lookup cannot name leaves the mob undecided")
            .to_string();
        assert!(
            refusal.contains("cannot be read") && !refusal.contains("retry"),
            "{mob_id}: the refusal stands for as long as the mob does: {refusal}"
        );
    }
    Ok(())
}

/// The creating member of a mob is the member its creation record names:
/// the one seated at the generation and on the session the record holds. A
/// member seated later under the same name is another member. One person's
/// private member creates a mob and ends; another person's member is seated
/// under its name in the same mob. Read from its records, as after a
/// restart, the created mob is private to the person its creating member
/// was private to, and not to the person the name's later holder is
/// private to.
#[tokio::test]
async fn a_mob_is_its_creating_members_persons_whoever_holds_that_members_name_later() -> TestResult
{
    const CREW: &str = "crew-of-a-member-that-ended";
    const NAME: &str = "namesake";
    const FIRST: &str = "console-caller:v1:first-person";
    const SECOND: &str = "console-caller:v1:second-person";
    let state = tempfile::tempdir()?;
    let runtime =
        persistent_gateway_runtime_in(state.path(), "creator-name-held-later", "", "").await?;
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let launch = runtime.handle();
    let name = AgentIdentity::from(NAME);
    let seated_for = |person: &str| {
        SpawnMemberSpec::new("worker", name.clone())
            .with_labels(std::collections::BTreeMap::from([(
                PRIVATE_TO.to_string(),
                person.to_string(),
            )]))
            .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven)
    };

    // The first person's member creates a mob: the creation record names
    // the member, the generation it is seated at and its session.
    Box::pin(launch.spawn_spec(seated_for(FIRST))).await?;
    let creator = launch
        .get_member(&name)
        .await?
        .ok_or("the creating member is seated")?;
    let creation = meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: launch.mob_id().clone(),
        parent_incarnation: launch.incarnation(),
        creator_identity: name.clone(),
        creator_generation: creator.generation,
        owner_session: creator
            .bridge_session_id()
            .cloned()
            .ok_or("the creating member has a session")?,
    };
    inserted_mob(&runtime, CREW, Some(creation)).await?;

    // That member ends, and another person's member is seated under its
    // name in the same mob.
    launch.retire(name.clone()).await?;
    assert!(
        leaves_the_roster(&runtime, NAME).await?,
        "the creating member left its roster"
    );
    Box::pin(launch.spawn_spec(seated_for(SECOND))).await?;
    let later = launch
        .get_member(&name)
        .await?
        .ok_or("the later member is seated")?;
    assert_ne!(
        later.generation, creator.generation,
        "the later member is another member under the name"
    );

    // The record as a restart builds it: a new one, read from the durable
    // records of the same mobs.
    let owners = crate::private_owners::PrivateOwners::default();
    owners.bind_child_mobs(&tools);
    assert!(
        owners.seeded(&launch).await.landed(),
        "the record reads every mob's durable records"
    );
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
    let seated = owners
        .apply_child(CREW, None, &mut spec)
        .map(|()| spec.labels.and_then(|mut labels| labels.remove(PRIVATE_TO)))
        .map_err(|error| error.to_string());
    assert_ne!(
        seated,
        Ok(Some(SECOND.to_string())),
        "the mob is not private to the person the later holder of the name is private to"
    );
    assert_eq!(
        seated,
        Ok(Some(FIRST.to_string())),
        "the mob is private to the person its creating member was private to"
    );
    Ok(())
}

/// A launch in whose own mob a member private to one person created the
/// mob `crew` and was then seated again on its session by a respawn: the
/// member now sits at a later generation on the session the mob's creation
/// record names. Answers the runtime and that person.
async fn a_crew_whose_creator_was_seated_again_on_its_session(
    state: &std::path::Path,
    launch_name: &str,
    crew: &str,
) -> Result<(MobRuntime, &'static str), Box<dyn std::error::Error + Send + Sync>> {
    const NAME: &str = "rebuilt";
    const FIRST: &str = "console-caller:v1:first-person";
    let runtime = persistent_gateway_runtime_in(state, launch_name, "", "").await?;
    let launch = runtime.handle();
    let name = AgentIdentity::from(NAME);
    Box::pin(
        launch.spawn_spec(
            SpawnMemberSpec::new("worker", name.clone())
                .with_labels(std::collections::BTreeMap::from([(
                    PRIVATE_TO.to_string(),
                    FIRST.to_string(),
                )]))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ),
    )
    .await?;
    let creator = launch
        .get_member(&name)
        .await?
        .ok_or("the creating member is seated")?;
    let session = creator
        .bridge_session_id()
        .cloned()
        .ok_or("the creating member has a session")?;
    let creation = meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: launch.mob_id().clone(),
        parent_incarnation: launch.incarnation(),
        creator_identity: name.clone(),
        creator_generation: creator.generation,
        owner_session: session.clone(),
    };
    inserted_mob(&runtime, crew, Some(creation)).await?;

    Box::pin(launch.respawn_member(name.clone(), meerkat_mob::MemberRespawn::new())).await?;
    let later = launch
        .get_member(&name)
        .await?
        .ok_or("the member is seated again")?;
    if later.generation == creator.generation {
        return Err("the respawn seated no later generation".into());
    }
    if later.bridge_session_id() != Some(&session) {
        return Err("the respawn did not keep the member's session".into());
    }
    Ok((runtime, FIRST))
}

/// What a record that reads the mobs' durable records afresh, as a restart
/// builds it, answers a spawn into the mob `crew`: the person the spawned
/// member is private to, or the spawn's refusal.
async fn a_fresh_read_seats_into(
    runtime: &MobRuntime,
    crew: &str,
) -> Result<Result<Option<String>, String>, Box<dyn std::error::Error + Send + Sync>> {
    let tools = runtime.agent_mob_mcp_state().ok_or("agent mob tools")?;
    let owners = crate::private_owners::PrivateOwners::default();
    owners.bind_child_mobs(&tools);
    if !owners.seeded(&runtime.handle()).await.landed() {
        return Err("the record did not read every mob's durable records".into());
    }
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from("late"));
    Ok(owners
        .apply_child(crew, None, &mut spec)
        .map(|()| spec.labels.and_then(|mut labels| labels.remove(PRIVATE_TO)))
        .map_err(|error| error.to_string()))
}

/// A creating member seated again on its session is the same member: a
/// respawn seats it at a later generation on the session the mob's creation
/// record names, in one step the mob's journal records. Read from its
/// records, as after a restart, the mob it created before the respawn is
/// private to the person that member is private to.
#[tokio::test]
async fn a_mob_stays_its_creating_members_persons_after_that_member_is_seated_again_on_its_session()
-> TestResult {
    const CREW: &str = "crew-of-a-member-seated-again";
    let state = tempfile::tempdir()?;
    let (runtime, first) = a_crew_whose_creator_was_seated_again_on_its_session(
        state.path(),
        "creator-seated-again",
        CREW,
    )
    .await?;
    assert_eq!(
        a_fresh_read_seats_into(&runtime, CREW).await?,
        Ok(Some(first.to_string())),
        "the mob is private to the person its creating member is private to"
    );
    Ok(())
}

/// A chain that a mob reset broke proves nothing. The creating member is
/// seated again on its session, and its mob is then reset: the journal
/// holds a mob reset, so the later binding of the session the creation
/// record names answers no chain back to the creating member. Read from
/// its records, the mob it created is not taken to be that person's, nor
/// private to no one: a spawn into it is refused, and not as retryable.
#[tokio::test]
async fn a_mob_is_not_certain_when_a_mob_reset_broke_its_creating_members_chain() -> TestResult {
    const CREW: &str = "crew-of-a-chain-a-reset-broke";
    let state = tempfile::tempdir()?;
    let (runtime, _first) = a_crew_whose_creator_was_seated_again_on_its_session(
        state.path(),
        "creator-chain-reset",
        CREW,
    )
    .await?;
    runtime.handle().reset().await?;
    let refusal = a_fresh_read_seats_into(&runtime, CREW)
        .await?
        .expect_err("a chain a mob reset broke says nothing of the creating member");
    assert!(
        refusal.contains("is not known") && !refusal.contains("retry"),
        "the refusal is the one of a creating member nothing says for certain: {refusal}"
    );
    Ok(())
}

/// A member seated under the creating member's name at the generation
/// number the creation record holds, on another session than the record's,
/// is not the creating member: the record names a session the journal of
/// the member's mob never bound. A generation number alone does not name a
/// member. Read from its records, the mob is not taken to be that member's
/// person's: a spawn into it is refused, and not as retryable.
#[tokio::test]
async fn a_member_at_the_records_generation_number_on_another_session_is_not_the_creating_member()
-> TestResult {
    const CREW: &str = "crew-of-another-session";
    const NAME: &str = "same-number";
    const PERSON: &str = "console-caller:v1:first-person";
    let state = tempfile::tempdir()?;
    let runtime =
        persistent_gateway_runtime_in(state.path(), "creator-other-session", "", "").await?;
    let launch = runtime.handle();
    let name = AgentIdentity::from(NAME);
    Box::pin(
        launch.spawn_spec(
            SpawnMemberSpec::new("worker", name.clone())
                .with_labels(std::collections::BTreeMap::from([(
                    PRIVATE_TO.to_string(),
                    PERSON.to_string(),
                )]))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ),
    )
    .await?;
    let seated = launch
        .get_member(&name)
        .await?
        .ok_or("the member is seated")?;
    let another_session = meerkat_core::types::SessionId::new();
    assert_ne!(
        seated.bridge_session_id(),
        Some(&another_session),
        "the record names a session the member does not hold"
    );
    let creation = meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: launch.mob_id().clone(),
        parent_incarnation: launch.incarnation(),
        creator_identity: name.clone(),
        creator_generation: seated.generation,
        owner_session: another_session,
    };
    inserted_mob(&runtime, CREW, Some(creation)).await?;

    let refusal = a_fresh_read_seats_into(&runtime, CREW)
        .await?
        .expect_err("a generation number on another session says nothing of the creating member");
    assert!(
        refusal.contains("is not known") && !refusal.contains("retry"),
        "the refusal is the one of a creating member nothing says for certain: {refusal}"
    );
    Ok(())
}

/// The creating member's own binding answers alone once a later member
/// holds its name. A member private to no one creates a mob and ends; a
/// member private to a person is seated under its name. Read from its
/// records, as after a restart, the mob is private to no one, as its
/// creating member was, and not to the later member's person.
#[tokio::test]
async fn a_shared_members_mob_stays_private_to_no_one_when_a_private_member_takes_its_name()
-> TestResult {
    const CREW: &str = "crew-of-a-shared-member-that-ended";
    const NAME: &str = "shared-then-private";
    const SECOND: &str = "console-caller:v1:second-person";
    let state = tempfile::tempdir()?;
    let runtime =
        persistent_gateway_runtime_in(state.path(), "shared-creator-name-held-later", "", "")
            .await?;
    let launch = runtime.handle();
    let name = AgentIdentity::from(NAME);
    Box::pin(
        launch.spawn_spec(
            SpawnMemberSpec::new("worker", name.clone())
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ),
    )
    .await?;
    let creator = launch
        .get_member(&name)
        .await?
        .ok_or("the creating member is seated")?;
    let creation = meerkat_mob::MobProvenance::OperatorMember {
        parent_mob_id: launch.mob_id().clone(),
        parent_incarnation: launch.incarnation(),
        creator_identity: name.clone(),
        creator_generation: creator.generation,
        owner_session: creator
            .bridge_session_id()
            .cloned()
            .ok_or("the creating member has a session")?,
    };
    inserted_mob(&runtime, CREW, Some(creation)).await?;

    launch.retire(name.clone()).await?;
    assert!(
        leaves_the_roster(&runtime, NAME).await?,
        "the creating member left its roster"
    );
    Box::pin(
        launch.spawn_spec(
            SpawnMemberSpec::new("worker", name.clone())
                .with_labels(std::collections::BTreeMap::from([(
                    PRIVATE_TO.to_string(),
                    SECOND.to_string(),
                )]))
                .with_runtime_mode(meerkat_mob::MobRuntimeMode::TurnDriven),
        ),
    )
    .await?;

    assert_eq!(
        a_fresh_read_seats_into(&runtime, CREW).await?,
        Ok(None),
        "the mob is private to no one, as its creating member was"
    );
    Ok(())
}

/// Another person's `meta/reset_all` neither closes a private side chat nor
/// names it.
#[tokio::test]
async fn reset_all_leaves_other_peoples_private_side_chats_alone() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-reset-all").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let reset = console_rpc_as(&app, Some(&bob), "meta/reset_all", json!({})).await;
    assert!(
        !reset.to_string().contains("alpha-side"),
        "the answer names Alice's side chat nowhere: {reset:#}"
    );
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("alpha-side"))
            .await?
            .is_some(),
        "Alice's side chat is still seated: {reset:#}"
    );
    assert!(
        row(&sidebar(&app, Some(&alice)).await, "alpha-side").is_some(),
        "and its owner still sees it"
    );
    Ok(())
}

/// A person's `meta/reset_all` acts on the members that person sees and on
/// no others: it neither closes nor names another person's private side
/// chat, and it acts on a member the person sees whose roster row holds a
/// label naming a mob, as on any member of the runtime's own mob.
#[tokio::test]
async fn reset_all_acts_on_the_members_its_caller_sees_and_on_no_others() -> TestResult {
    let (_temp_dir, runtime) = runtime("reset-all-callers-members").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(
        &runtime,
        "worker",
        "beta",
        &[("source_mob_id", "another-mob")],
    )
    .await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let reset = console_rpc_as(&app, Some(&bob), "meta/reset_all", json!({})).await;
    assert!(
        !reset.to_string().contains("alpha-side"),
        "the answer names Alice's side chat nowhere: {reset:#}"
    );
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("alpha-side"))
            .await?
            .is_some(),
        "Alice's side chat is still seated: {reset:#}"
    );
    let body = if reset["result"].is_object() {
        &reset["result"]
    } else {
        &reset["error"]["data"]
    };
    let acted_on = body["retired_delegates"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        acted_on
            .iter()
            .any(|detail| detail["identity"] == json!("beta") && detail.get("mob_id").is_none()),
        "the member Bob sees is acted on as a member of the runtime's own mob: {reset:#}"
    );
    assert!(
        !body["failed"].to_string().contains("beta"),
        "and nothing of it fails: {reset:#}"
    );
    Ok(())
}

/// A shared member wired to a private side chat names it in no peer list
/// another person reads: its console row's `wired_to` and the identity
/// inspection's peers leave it out, while the owner's name it.
#[tokio::test]
async fn peer_lists_name_no_hidden_member() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-peer-lists").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    runtime
        .handle()
        .wire(
            AgentIdentity::from("alpha"),
            AgentIdentity::from("alpha-side"),
        )
        .await?;

    let bobs_row = row(&sidebar(&app, Some(&bob)).await, "alpha")
        .cloned()
        .ok_or("Bob sees alpha")?;
    assert!(
        !bobs_row.to_string().contains("alpha-side"),
        "Bob's row of alpha names the side chat nowhere: {bobs_row:#}"
    );
    let bobs_member = console_rpc_as(
        &app,
        Some(&bob),
        "meta/get_member",
        json!({ "member_id": "alpha" }),
    )
    .await;
    assert!(
        !bobs_member.to_string().contains("alpha-side"),
        "{bobs_member:#}"
    );
    let bobs_inspection = console_rpc_as(
        &app,
        Some(&bob),
        "meta/inspect_identity",
        json!({ "identity": "alpha" }),
    )
    .await;
    assert!(
        !bobs_inspection.to_string().contains("alpha-side"),
        "{bobs_inspection:#}"
    );
    let alices_row = row(&sidebar(&app, Some(&alice)).await, "alpha")
        .cloned()
        .ok_or("Alice sees alpha")?;
    assert!(
        alices_row["wired_to"].to_string().contains("alpha-side"),
        "the owner's row names her side chat among alpha's peers: {alices_row:#}"
    );
    Ok(())
}

/// On a console with sign-in, a non-administrator is shown no identity scope
/// whose member the console does not know (it ended before this process
/// read who it belonged to): the member may have been private to someone.
/// A member the console knows as shared shows.
#[tokio::test]
async fn an_unknown_ended_members_memory_shows_to_no_non_administrator() -> TestResult {
    use crate::AgentMemoryProvider as _;

    let memory_dir = tempfile::tempdir()?;
    let store = crate::memory::SqliteAgentMemoryStore::open(memory_dir.path())?;
    let realm = crate::AgentMemoryConfig::default().realm;
    for identity in ["ghost", "alpha"] {
        store
            .remember(
                &realm,
                &crate::identity_first::AgentIdentity::parse(identity)?,
                crate::NewAgentMemory {
                    title: format!("{identity} note"),
                    body: format!("what {identity} wrote"),
                    tags: Vec::new(),
                },
            )
            .await?;
    }
    let controller = AccessController::audience_only();
    controller.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha".to_string(),
        agent_id: Some("alpha".to_string()),
        role: Some("worker".to_string()),
        labels: BTreeMap::new(),
    });
    let bob = controller.view_for_caller(Some(BOB), Some("bob-key"));
    let panel_store: &dyn crate::memory::capabilities::MemoryPanelStore = &store;
    let answer = handle_memory_panel_records(
        Some(panel_store),
        MemoryPanelCaller::own(Some(&bob)),
        &json!({}),
        json!(1),
    )
    .await;
    let text = answer.to_string();
    assert!(
        text.contains("alpha note"),
        "a known shared member shows: {answer:#}"
    );
    assert!(
        !text.contains("ghost note"),
        "a member the console does not know shows to no non-administrator: {answer:#}"
    );
    Ok(())
}

/// On a console with sign-in, a non-administrator attaches no session whose
/// member the console may not show them: a private side chat's session, a
/// session no member owns and a session that does not exist are all answered
/// alike, and nothing is seated.
#[tokio::test]
async fn a_session_a_caller_may_not_know_is_attached_by_no_non_administrator() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-attach-session").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side_chat = AgentIdentity::from("alpha-side");
    runtime.handle().ensure_member_live(&side_chat).await?;
    let side_session = runtime
        .handle()
        .get_member(&side_chat)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("the side chat has a session")?;
    let missing = meerkat_core::types::SessionId::new();

    let attach = |alias: &'static str, session: String| {
        let app = app.clone();
        let bob = bob.clone();
        async move {
            console_rpc_as(
                &app,
                Some(&bob),
                "meta/attach_existing_session",
                json!({ "role": "worker", "agent_identity": alias, "session_id": session }),
            )
            .await
        }
    };
    let private = attach("bob-reader-1", side_session.to_string()).await;
    let nonexistent = attach("bob-reader-2", missing.to_string()).await;
    assert_eq!(
        masked(&private, &side_session.to_string()).replace("bob-reader-1", "<alias>"),
        masked(&nonexistent, &missing.to_string()).replace("bob-reader-2", "<alias>"),
        "a private side chat's session answers as a session that does not exist"
    );
    for alias in ["bob-reader-1", "bob-reader-2"] {
        assert!(
            runtime
                .handle()
                .get_member(&AgentIdentity::from(alias))
                .await?
                .is_none(),
            "nothing is seated as {alias}"
        );
    }
    Ok(())
}

/// The memory panel lists no proposal a member hidden from the caller wrote.
#[tokio::test]
async fn the_memory_panel_lists_no_proposal_a_hidden_member_wrote() -> TestResult {
    use crate::AgentMemoryProvider as _;
    use crate::memory::records::MemoryAuthor;

    let memory_dir = tempfile::tempdir()?;
    let store = crate::memory::SqliteAgentMemoryStore::open(memory_dir.path())?;
    store
        .propose(
            &crate::MemoryScope::Mob {
                realm: "default".to_string(),
                mob: "team".to_string(),
            },
            crate::NewMemoryRecord {
                kind: crate::MemoryKind::Fact,
                title: "PRIVATE-TITLE: a private member's proposal".to_string(),
                description: "private description".to_string(),
                body: "PRIVATE-BODY".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "alpha-side".to_string(),
            },
        )
        .await?;
    let controller = AccessController::audience_only();
    controller.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha-side".to_string(),
        agent_id: Some("alpha-side".to_string()),
        role: Some("worker".to_string()),
        labels: BTreeMap::from([(PRIVATE_TO.to_string(), "alice-key".to_string())]),
    });
    let bob = controller.view_for_caller(Some(BOB), Some("bob-key"));
    let panel_store: &dyn crate::memory::capabilities::MemoryPanelStore = &store;
    let answer = handle_memory_panel_proposals(
        Some(panel_store),
        MemoryPanelCaller::own(Some(&bob)),
        &json!({}),
        json!(1),
    )
    .await;
    assert!(
        !answer.to_string().contains("PRIVATE-TITLE") && !answer.to_string().contains("alpha-side"),
        "Bob is shown nothing of the private member's proposal: {answer:#}"
    );
    let alice = controller.view_for_caller(Some("alice@example.test"), Some("alice-key"));
    let answer = handle_memory_panel_proposals(
        Some(panel_store),
        MemoryPanelCaller::own(Some(&alice)),
        &json!({}),
        json!(1),
    )
    .await;
    assert!(
        answer.to_string().contains("PRIVATE-TITLE"),
        "its owner is shown it: {answer:#}"
    );
    Ok(())
}

/// The host's send precheck refuses a target hidden from the viewer exactly
/// as `/console/send` does, on a console without access configuration too.
#[tokio::test]
async fn the_host_send_precheck_refuses_a_hidden_target_as_the_send_does() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-send-precheck").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let state = enforced_console(&runtime, None);
    let app = console_json_router_with_state(state.clone());
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let precheck = ConsoleSendPrecheck::new(state.decisions.clone(), Some(runtime.clone()), None);
    let bob = super::console_human_admission_tests::authenticate(&state, bob_claims())
        .ok_or("Bob authenticates")?;
    let viewer = ConsoleViewerContext {
        principal: bob.principal.clone(),
        service_identity: bob.service_identity,
        access_view: bob.access_view.clone(),
        human: bob.human.clone(),
    };
    let hidden = precheck.check(&viewer, "alpha-side").await;
    let absent = precheck.check(&viewer, "alpha-gone").await;
    assert_eq!(
        format!("{hidden:?}").replace("alpha-side", "<member>"),
        format!("{absent:?}").replace("alpha-gone", "<member>"),
        "the precheck answers a hidden target as an unknown one"
    );
    assert!(hidden.is_err(), "the precheck refuses the hidden target");
    Ok(())
}

/// The dreams panels stay readable beside a private member's memory: the
/// realm's private identity scopes, which dreams no longer cover, withhold
/// no run from another person and tell them nothing about private memory.
#[tokio::test]
async fn dreams_stay_readable_beside_private_memory() -> TestResult {
    use crate::AgentMemoryProvider as _;

    let memory_dir = tempfile::tempdir()?;
    let store = crate::memory::SqliteAgentMemoryStore::open(memory_dir.path())?;
    let realm = crate::AgentMemoryConfig::default().realm;
    for identity in ["alpha", "alpha-side"] {
        store
            .remember(
                &realm,
                &crate::identity_first::AgentIdentity::parse(identity)?,
                crate::NewAgentMemory {
                    title: format!("{identity} note"),
                    body: format!("what {identity} wrote"),
                    tags: Vec::new(),
                },
            )
            .await?;
    }
    let controller = AccessController::audience_only();
    for (identity, labels) in [
        ("alpha", BTreeMap::new()),
        (
            "alpha-side",
            BTreeMap::from([(PRIVATE_TO.to_string(), "alice-key".to_string())]),
        ),
    ] {
        controller.record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: identity.to_string(),
            agent_id: Some(identity.to_string()),
            role: Some("worker".to_string()),
            labels,
        });
    }
    let bob = controller.view_for_caller(Some(BOB), Some("bob-key"));
    let panel_store: &dyn crate::memory::capabilities::MemoryPanelStore = &store;
    assert!(
        memory_panel_realm_fully_readable(panel_store, MemoryPanelCaller::own(Some(&bob)), &realm)
            .await?,
        "a private member's memory withholds no dream from another person"
    );
    for method in ["meta/memory/panel/dreams", "meta/memory/panel/dream_runs"] {
        let answer = match method {
            "meta/memory/panel/dreams" => {
                handle_memory_panel_dreams(
                    Some(panel_store),
                    MemoryPanelCaller::own(Some(&bob)),
                    &json!({}),
                    json!(1),
                )
                .await
            }
            _ => {
                handle_memory_panel_dream_runs(
                    Some(panel_store),
                    MemoryPanelCaller::own(Some(&bob)),
                    &json!({}),
                    json!(1),
                )
                .await
            }
        };
        assert!(
            !answer.to_string().contains("withheld_by_access\":true"),
            "{method} tells another person nothing about private memory: {answer:#}"
        );
    }
    Ok(())
}

/// The member rows of a console without access configuration, and every
/// read that decides a member by them, hide a member private to another
/// person: the agent and structural streams, timeline frames with and
/// without captured provenance, the topology query, the identity records and
/// the memory panel. (Rows with an access configuration pin the same checks
/// under enforcement.)
#[tokio::test]
async fn a_private_member_is_hidden_on_every_read_without_access_configuration() -> TestResult {
    use crate::console_aggregator::{
        ConsoleFrameSource, ConsoleFrameSourceKind, ConsoleFrameStatus, MetaConsoleAggregator,
        NewConsoleFrame,
    };

    let (_temp_dir, runtime) = runtime("private-reads-no-access").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let state = enforced_console(&runtime, None);
    let app = console_json_router_with_state(state.clone());
    let alice_scope = caller_scope(&app, &bearer(alice_claims())).await;
    fork_with_labels(
        &runtime,
        "alpha",
        "alpha-side",
        &[
            (crate::side_chat::SIDE_CHAT_OF_LABEL, "alpha"),
            (PRIVATE_TO, alice_scope.as_str()),
        ],
    )
    .await?;
    let view = |claims: Value| {
        super::console_human_admission_tests::authenticate(&state, claims)
            .map(|auth| auth.audience)
            .expect("the console resolves the caller's audience")
    };
    let (alice, bob) = (view(alice_claims()), view(bob_claims()));
    assert!(!bob.enforced(), "no access configuration is installed");
    prime_access_cache_from_runtime(&runtime, &bob.controller()).await;
    prime_access_cache_from_runtime(&runtime, &alice.controller()).await;

    // The agent stream of the member.
    assert!(
        crate::http_sse::agent_stream_hidden(&bob, "alpha-side", "alpha-side"),
        "the agent stream is refused to another person"
    );
    assert!(!crate::http_sse::agent_stream_hidden(
        &alice,
        "alpha-side",
        "alpha-side"
    ));

    // The structural stream: an event attributed to the member by its alias
    // alone (no exact authority, as the low-level router projects one) is
    // shown to its owner and to no one else.
    let attributed = || crate::unified_runtime::mob_events::ProjectedMobEvent {
        envelope: crate::MobStructuralEventEnvelope {
            event_id: "mob-evt-private".to_string(),
            cursor: 1,
            mob_id: "private-reads-no-access".to_string(),
            timestamp_ms: 1_000,
            kind: "peers_wired".to_string(),
            run_id: None,
            step_id: None,
            agent_identity: Some("alpha-side".to_string()),
            mob_labels: BTreeMap::new(),
            run_labels: BTreeMap::new(),
            data: json!({ "note": "PRIVATE-EVENT" }),
        },
        member_authority: None,
        endpoints: Vec::new(),
    };
    for (view, shown) in [(&bob, false), (&alice, true)] {
        let decided = crate::http_sse::project_structural_envelope_for_console(
            &runtime.handle(),
            Some(&runtime),
            &crate::console_aggregator::AllowAllConsoleVisibilityPolicy,
            Some(view),
            attributed(),
            false,
        )
        .await;
        assert_eq!(
            decided.is_some(),
            shown,
            "the structural event of the side chat is shown only to its owner: {decided:?}"
        );
    }

    // Timeline frames, with captured provenance and without.
    let entry = runtime
        .handle()
        .get_member(&AgentIdentity::from("alpha-side"))
        .await?
        .ok_or("the side chat is seated")?;
    let side_session = entry
        .bridge_session_id()
        .map(ToString::to_string)
        .ok_or("the side chat's session")?;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "private-reads",
        "",
        runtime.clone(),
        None,
        ConsoleEventStore::new(),
        Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
    );
    let provenance = aggregator
        .capture_member_provenance_for_test("private-reads", "alpha-side", &side_session)
        .await
        .ok_or("the owner captures the side chat")?;
    let frame = |key: &str, provenance: Option<_>| NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: key.to_string(),
        timestamp_ms: 2_000,
        runtime_key: "private-reads".to_string(),
        identity: "alpha-side".to_string(),
        conversation_id: Some("alpha-side".to_string()),
        session_id: Some(side_session.clone()),
        kind: "text_delta".to_string(),
        status: ConsoleFrameStatus::Completed,
        payload: json!({ "delta": "heron" }),
        source: ConsoleFrameSource {
            member_provenance: provenance,
            kind: ConsoleFrameSourceKind::ConsoleEvent,
            source_cursor: None,
        },
        source_event_id: Some(key.to_string()),
        interaction_id: None,
        turn_id: None,
        run_id: None,
        parent_frame_id: None,
        caused_by_frame_id: None,
    };
    let captured = aggregator
        .store()
        .append_if_absent(frame("captured", Some(provenance)))
        .await?
        .frame;
    let uncaptured = aggregator
        .store()
        .append_if_absent(frame("uncaptured", None))
        .await?
        .frame;
    for frame in [&captured, &uncaptured] {
        assert!(!crate::console_aggregator::timeline_frame_visible_to(
            &bob, frame
        ));
        assert_eq!(
            crate::console_aggregator::timeline_frame_visible_to(&alice, frame),
            frame.source.member_provenance.is_some(),
            "the owner reads the frame that carries her member's witness; one with none is \
             read by an administrator only"
        );
        let decider = crate::console_aggregator::TimelineFrameDecider::new(bob.clone());
        assert!(!decider.visible(frame));
    }
    assert!(!bob.can_view_uncaptured_member("alpha-side"));

    // The topology query and the identity records.
    let topology = crate::topology_control::TopologyRuntimeHandle::new(
        runtime.handle(),
        None,
        Arc::new(tokio::sync::RwLock::new(BTreeSet::new())),
        crate::topology_control::TopologyController::default(),
        None,
        false,
    );
    let queried =
        crate::rpc::topology_methods::handle_query(&topology, json!(1), Some(&bob), false).await;
    let queried = serde_json::to_value(&queried)?;
    assert!(
        queried["error"].is_null() && !queried.to_string().contains("alpha-side"),
        "the topology query names the side chat nowhere: {queried:#}"
    );
    let queried =
        crate::rpc::topology_methods::handle_query(&topology, json!(1), Some(&alice), false).await;
    assert!(
        serde_json::to_value(&queried)?
            .to_string()
            .contains("alpha-side"),
        "its owner's query names it"
    );
    let records = Box::pin(visible_identity_records(&aggregator, Some(&bob))).await?;
    assert!(
        !serde_json::to_string(&records)?.contains("alpha-side"),
        "the identity records name it nowhere"
    );

    // The memory panel's identity scope of it.
    assert!(!memory_panel_identity_visible(
        MemoryPanelCaller::own(Some(&bob)),
        "alpha-side"
    ));
    assert!(memory_panel_identity_visible(
        MemoryPanelCaller::own(Some(&alice)),
        "alpha-side"
    ));
    Ok(())
}

/// Priming records a private member that ended, and that this process knows
/// was private, with its owner: another person's view still hides it.
#[test]
fn priming_records_an_ended_private_member_with_its_owner() {
    let controller = AccessController::audience_only();
    record_live_and_registered_attributes(
        &controller,
        Vec::new(),
        &crate::console_spawn::SpawnRegistry::default(),
        &BTreeSet::new(),
        &BTreeSet::new(),
        &BTreeMap::from([("alpha-side".to_string(), Some("alice-key".to_string()))]),
        "",
    );
    let bob = controller.view_for_caller(Some(BOB), Some("bob-key"));
    let alice = controller.view_for_caller(Some("alice@example.test"), Some("alice-key"));
    assert!(bob.hides_agent("alpha-side"));
    assert!(!alice.hides_agent("alpha-side"));
}

/// A stale runtime alias of a private member is the member it names: hidden
/// from another person, as its current alias is.
#[test]
fn a_stale_runtime_alias_of_a_private_member_is_hidden() {
    let controller = AccessController::audience_only();
    controller.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha-side".to_string(),
        agent_id: Some("rt:alpha-side:1".to_string()),
        role: Some("worker".to_string()),
        labels: BTreeMap::from([(PRIVATE_TO.to_string(), "alice-key".to_string())]),
    });
    controller.record_current_runtime_aliases([(
        "alpha-side".to_string(),
        Some("rt:alpha-side:1".to_string()),
    )]);
    let bob = controller.view_for_caller(Some(BOB), Some("bob-key"));
    assert!(bob.hides_agent("rt:alpha-side:1"));
    assert!(bob.hides_agent("rt:alpha-side:0"), "a stale alias too");
    assert!(
        bob.hides_agent(crate::member_comms_id::mob_member_id("alpha-side").as_str()),
        "and the roster's own spelling"
    );
}

/// A Meta fork of a member that carries a side chat's lineage blanks each
/// of those labels on the child the child's own spec does not set, so the
/// child is no side chat of its source's source.
#[tokio::test]
async fn a_meta_fork_blanks_the_lineage_labels_its_source_carries() -> TestResult {
    let (_temp_dir, runtime) = runtime("meta-fork-blanks-lineage").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    fork_with_labels(
        &runtime,
        "alpha",
        "alpha-side",
        &[
            (crate::side_chat::SIDE_CHAT_OF_LABEL, "alpha"),
            (
                crate::side_chat::SIDE_CHAT_CREATOR_LABEL,
                "alice@example.test",
            ),
        ],
    )
    .await?;
    fork_with_labels(&runtime, "alpha-side", "alpha-side-copy", &[]).await?;
    let labels = roster_labels(&runtime.handle(), "alpha-side-copy").await?;
    for key in [
        crate::side_chat::SIDE_CHAT_OF_LABEL,
        crate::side_chat::SIDE_CHAT_CREATOR_LABEL,
    ] {
        assert_eq!(
            labels.get(key).map(String::as_str),
            Some(""),
            "the fork's own row blanks {key}: {labels:?}"
        );
    }
    Ok(())
}

/// The member creation surfaces outside the console refuse a label only
/// Meta writes, naming it, and seat nothing: `UnifiedRuntime::spawn`, the
/// host fork API and the SDK gateway's `meta/ensure_member`. The identity
/// creation policy counts the four among the label keys Meta itself sets.
#[tokio::test]
async fn reserved_labels_are_refused_by_host_and_sdk_member_creation() -> TestResult {
    // `alpha` has had a turn, so it is a fork source the host fork API can
    // copy: a fork that names a reserved label fails on the label alone.
    let (_state, runtime, _app) = signed_in_unified_runtime("reserved-host-labels").await?;
    for key in crate::member_comms_id::RESERVED_AUTHORITY_LABELS {
        let labels = BTreeMap::from([(key.to_string(), "alpha".to_string())]);
        let refused = runtime
            .spawn(
                SpawnMemberSpec::new("worker", AgentIdentity::from("eve"))
                    .with_labels(labels.clone()),
            )
            .await
            .expect_err("UnifiedRuntime::spawn refuses the label");
        assert!(refused.to_string().contains(key), "{key}: {refused}");
        let refused = runtime
            .fork_member(
                "alpha",
                SpawnMemberSpec::new("worker", AgentIdentity::from("eve")).with_labels(labels),
                None,
            )
            .await
            .expect_err("the host fork API refuses the label");
        assert!(
            matches!(refused, crate::fork::ForkMemberError::InvalidRequest(ref message) if message.contains(key)),
            "{key}: {refused}"
        );
        assert!(
            crate::identity_creation::META_RESERVED_LABEL_KEYS.contains(&key),
            "the identity creation policy counts {key} among Meta's own label keys"
        );
        let request = json!({
            "jsonrpc": "2.0",
            "id": "reserved",
            "method": "meta/ensure_member",
            "params": { "role": "worker", "agent_identity": "eve", "labels": { key: "alpha" } },
        })
        .to_string();
        let raw = crate::rpc::handle_unified_rpc_json(
            &runtime,
            &request,
            std::time::Duration::from_secs(5),
            None,
            None,
        )
        .await;
        let answer: Value = serde_json::from_str(&raw)?;
        assert_eq!(answer["error"]["code"], json!(-32602), "{key}: {answer:#}");
        assert!(
            answer["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(key)),
            "the refusal names {key}: {answer:#}"
        );
    }
    assert!(
        runtime
            .mob_handle()
            .get_member(&AgentIdentity::from("eve"))
            .await?
            .is_none(),
        "nothing is seated"
    );
    Ok(())
}

/// One identity adoption (`mob/adopt_member_identity_declaration`) of
/// `member`, through the dispatcher both of Meta's doors use: its
/// declaration states `labels` (or none when `None`) and everything else as
/// the member's row has it. The answer as JSON.
async fn adoption_stating(
    runtime: &MobRuntime,
    member: &str,
    request_id: &str,
    labels: Option<&BTreeMap<String, String>>,
) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
    let handle = runtime.handle();
    let entry = handle
        .get_member(&AgentIdentity::from(member))
        .await?
        .ok_or_else(|| format!("{member} is seated"))?;
    let session = entry
        .bridge_session_id()
        .ok_or_else(|| format!("{member} has a session"))?
        .to_string();
    let mut declared = json!({
        "profile_name": serde_json::to_value(&entry.role)?,
        "runtime_mode": serde_json::to_value(entry.runtime_mode)?,
        "execution": { "execution": "controlling_session" },
    });
    if let Some(labels) = labels {
        declared["labels"] = json!(labels);
    }
    let params = json!({
        "mob_id": handle.mob_id().as_str(),
        "agent_identity": member,
        "request_id": request_id,
        "precondition": "expected_absent",
        "declaration_scope": "private-owner-adoption",
        "declaration_revision": 1,
        "session": {
            "session_id": session,
            "lineage_id": format!("session:{session}"),
            "lineage_generation": 0,
            "authority_policy": "require_existing"
        },
        "member": declared,
        "owned_wiring": [],
        "convergence": { "kind": "drain", "max_wait_ms": 5000 }
    });
    let answer = crate::rpc::mob_methods::handle_member_declaration_rpc(
        crate::rpc::mob_addressing::MobRefusalDoor::Host,
        &handle,
        None,
        crate::rpc::mob_methods::DeclarationLaunch {
            speaks_for_composition: true,
            member_auth_binding: None,
        },
        crate::rpc::mob_methods::ADOPT_MEMBER_IDENTITY_DECLARATION,
        json!(1),
        &params,
    )
    .await
    .ok_or("the adoption is a member declaration method")?;
    Ok(serde_json::to_value(answer)?)
}

/// An identity adoption (`mob/adopt_member_identity_declaration`) leaves who
/// a member is private to as it is. A declaration that names a person for a
/// member private to no one, names another person for a member private to
/// one, or leaves that member's person out, is refused by the adoption's own
/// baseline rule; no identity intent is recorded and the member's row keeps
/// its labels. A declaration that states the row's labels is not refused on
/// that ground, and the member is still private to its person afterwards.
#[tokio::test]
async fn an_identity_adoption_leaves_who_a_member_is_private_to_as_it_is() -> TestResult {
    const MOB: &str = "private-owner-adoption";
    const BASELINE: &str = "identity adoption declaration changes active runtime mode or labels";
    const OWNER: &str = "console-caller:v1:aa";
    const OTHER: &str = "console-caller:v1:bb";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "shared", &[]).await?;
    seeded_member(&runtime, "worker", "owned", &[(PRIVATE_TO, OWNER)]).await?;
    let handle = runtime.handle();
    let shared_row = roster_labels(&handle, "shared").await?;
    let owned_row = roster_labels(&handle, "owned").await?;
    assert_eq!(crate::access::private_owner(&shared_row), None);
    assert_eq!(crate::access::private_owner(&owned_row), Some(OWNER));

    let mut added = shared_row.clone();
    added.insert(PRIVATE_TO.to_string(), OWNER.to_string());
    let mut changed = owned_row.clone();
    changed.insert(PRIVATE_TO.to_string(), OTHER.to_string());
    let mut dropped = owned_row.clone();
    dropped.remove(PRIVATE_TO);
    for (case, member, labels, row) in [
        ("added", "shared", Some(&added), &shared_row),
        ("changed", "owned", Some(&changed), &owned_row),
        ("dropped", "owned", Some(&dropped), &owned_row),
        ("left-out", "owned", None, &owned_row),
    ] {
        let refused = adoption_stating(&runtime, member, &format!("adopt-{case}"), labels).await?;
        assert!(
            refused["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains(BASELINE)),
            "{case}: the adoption is refused by its baseline rule: {refused:#}"
        );
        assert!(refused["result"].is_null(), "{case}: {refused:#}");
        assert!(
            matches!(
                handle.identity_intent(&AgentIdentity::from(member)).await,
                Ok(meerkat_mob::identity::IdentityStoredObservation::Missing)
            ),
            "{case}: no identity intent is recorded"
        );
        assert_eq!(
            &roster_labels(&handle, member).await?,
            row,
            "{case}: the row keeps its labels"
        );
    }

    // The declaration that states the row's labels passes the baseline rule,
    // so the label is what the four refusals above were about.
    let stated = adoption_stating(&runtime, "owned", "adopt-stated", Some(&owned_row)).await?;
    eprintln!("an adoption that states the row's labels answers: {stated}");
    assert!(
        !stated["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains(BASELINE)),
        "stating the row's labels is not refused by the baseline rule: {stated:#}"
    );
    // An adoption that was taken may rebuild the member on its session: read
    // its row once it is seated again.
    let mut after = None;
    for _ in 0..100 {
        if let Some(entry) = handle.get_member(&AgentIdentity::from("owned")).await? {
            after = Some(entry.labels);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let after = after.ok_or("the adopted member is seated")?;
    assert_eq!(
        crate::access::private_owner(&after),
        Some(OWNER),
        "the member is still private to its person: {after:?}"
    );
    Ok(())
}

/// A unified runtime with persistent sessions, one worker `alpha` that has
/// had a turn, and its reference app with sign-in for Alice, Bob and root.
async fn signed_in_unified_runtime(
    mob_id: &str,
) -> Result<
    (tempfile::TempDir, Arc<crate::UnifiedRuntime>, Router),
    Box<dyn std::error::Error + Send + Sync>,
> {
    let state_dir = tempfile::tempdir()?;
    let runtime = Arc::new(
        crate::UnifiedRuntime::builder()
            .definition(meerkat_mob::MobDefinition::from_toml(&format!(
                "[mob]\nid = '{mob_id}'\n[profiles.worker]\nmodel = 'gpt-5.5'\n\
                 runtime_mode = 'turn_driven'\nexternal_addressable = true\n\
                 [profiles.worker.tools]\ncomms = true\n"
            ))?)
            .persistent_state(state_dir.path())
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build()
            .await?,
    );
    runtime
        .spawn(SpawnMemberSpec::new("worker", AgentIdentity::from("alpha")))
        .await?;
    runtime
        .mob_handle()
        .member(&AgentIdentity::from("alpha"))
        .await?
        .start_turn(
            meerkat_core::types::ContentInput::Text("The code word is heron.".to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await?
        .wait()
        .await?;
    let mut decisions = super::console_human_admission_tests::state().decisions;
    decisions.auth.email_allowlist.extend([
        "alice@example.test".to_string(),
        "root@example.test".to_string(),
    ]);
    let app = runtime.build_reference_app_router(decisions);
    Ok((state_dir, runtime, app))
}

/// A wiring event that names a member hidden from the caller reaches no one
/// else: the mob event query drops an event one of whose endpoints the
/// caller's audience hides, and the owner still reads it.
#[tokio::test]
async fn wiring_events_naming_a_hidden_member_reach_no_one_else() -> TestResult {
    let (_state, runtime, app) = signed_in_unified_runtime("private-wiring-events").await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    runtime
        .mob_handle()
        .wire(
            AgentIdentity::from("alpha"),
            AgentIdentity::from("alpha-side"),
        )
        .await?;

    let bobs = console_rpc_as(&app, Some(&bob), "meta/mob_events/query", json!({})).await;
    assert!(bobs["error"].is_null(), "{bobs:#}");
    assert!(
        !bobs.to_string().contains("alpha-side"),
        "no event Bob reads names Alice's side chat: {bobs:#}"
    );
    let alices = console_rpc_as(&app, Some(&alice), "meta/mob_events/query", json!({})).await;
    assert!(
        alices.to_string().contains("alpha-side"),
        "its owner reads the events of her side chat: {alices:#}"
    );
    Ok(())
}

/// An announcement subscription names the member it delivers into: a
/// request naming a member hidden from its caller is answered as the same
/// request naming a name no member holds, by the method itself, so no one
/// subscribes another person's private member to anything. (The rows with
/// an announcement owner are in `console_announcement_audience_tests`.)
#[tokio::test]
async fn announcement_requests_naming_a_hidden_member_are_answered_as_naming_nobody() -> TestResult
{
    let (_temp_dir, runtime) = runtime("private-announcements").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let put = |identity: &str| {
        console_rpc_as(
            &app,
            Some(&bob),
            "meta/mob_announcements/subscriptions/put",
            json!({
                "operation_id": "op-bob",
                "subscription_id": "sub-bob",
                "member": { "mob_id": "private-announcements", "identity": identity },
                "topics": ["news"],
            }),
        )
    };
    let hidden = put("alpha-side").await;
    let absent = put("omega").await;
    assert!(hidden["result"].is_null(), "{hidden:#}");
    assert_eq!(masked(&hidden, "alpha-side"), masked(&absent, "omega"));
    Ok(())
}

/// A WorkGraph goal records the member it aims at, so another person may not
/// aim one at a member hidden from them: the request is refused as one
/// naming an unknown member, and no goal targets the hidden member.
#[tokio::test]
async fn a_workgraph_goal_aimed_at_a_hidden_member_targets_no_one() -> TestResult {
    let (_state, runtime, app) = signed_in_unified_runtime("private-workgraph-goal").await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");

    let refused = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/goal/create",
        json!({
            "title": "Bob's goal for alpha-side",
            "target": { "kind": "identity", "identity": "alpha-side" },
        }),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32001), "{refused:#}");
    assert_eq!(
        refused["error"]["message"],
        json!("unknown identity: alpha-side"),
        "{refused:#}"
    );
    let items = runtime
        .workgraph_service()
        .ok_or("the runtime keeps a work graph")?
        .list(meerkat::WorkItemFilter::default())
        .await?;
    assert!(
        !serde_json::to_string(&items)?.contains("Bob's goal for alpha-side"),
        "no goal targets the hidden member"
    );
    Ok(())
}

/// A console with no local runtime (sign-in for Alice and Bob, no access
/// configuration) over an aggregator of a runtime with the worker `alpha`
/// and Alice's private side chat `alpha-side`, which has one frame that
/// carries the side chat's witness (`PRIVATE-DELTA`).
async fn aggregator_only_console(
    mob_id: &str,
) -> Result<(tempfile::TempDir, MobRuntime, Router), Box<dyn std::error::Error + Send + Sync>> {
    use crate::console_aggregator::{
        ConsoleFrameSource, ConsoleFrameSourceKind, ConsoleFrameStatus, MetaConsoleAggregator,
        NewConsoleFrame,
    };

    let (temp_dir, runtime) = runtime(mob_id).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let alice_scope = caller_scope(
        &console_json_router_with_state(enforced_console(&runtime, None)),
        &bearer(alice_claims()),
    )
    .await;
    fork_with_labels(
        &runtime,
        "alpha",
        "alpha-side",
        &[
            (crate::side_chat::SIDE_CHAT_OF_LABEL, "alpha"),
            (PRIVATE_TO, alice_scope.as_str()),
        ],
    )
    .await?;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "agg",
        "",
        runtime.clone(),
        None,
        ConsoleEventStore::new(),
        Arc::new(crate::console_aggregator::AllowAllConsoleVisibilityPolicy),
    );
    let side_session = runtime
        .handle()
        .get_member(&AgentIdentity::from("alpha-side"))
        .await?
        .and_then(|entry| entry.bridge_session_id().map(ToString::to_string))
        .ok_or("the side chat's session")?;
    let provenance = aggregator
        .capture_member_provenance_for_test("agg", "alpha-side", &side_session)
        .await
        .ok_or("the owner captures the side chat")?;
    aggregator
        .store()
        .append_if_absent(NewConsoleFrame {
            mob_id: None,
            id: None,
            dedupe_key: "captured-private".to_string(),
            timestamp_ms: 2_000,
            runtime_key: "agg".to_string(),
            identity: "alpha-side".to_string(),
            conversation_id: Some("alpha-side".to_string()),
            session_id: Some(side_session),
            kind: "text_delta".to_string(),
            status: ConsoleFrameStatus::Completed,
            payload: json!({ "delta": "PRIVATE-DELTA" }),
            source: ConsoleFrameSource {
                member_provenance: Some(provenance),
                kind: ConsoleFrameSourceKind::ConsoleEvent,
                source_cursor: None,
            },
            source_event_id: Some("captured-private".to_string()),
            interaction_id: None,
            turn_id: None,
            run_id: None,
            parent_frame_id: None,
            caused_by_frame_id: None,
        })
        .await?;
    let mut state = enforced_console(&runtime, None);
    state.runtime = None;
    state.console_aggregator = Some(aggregator);
    Ok((temp_dir, runtime, console_json_router_with_state(state)))
}

/// A console with no local runtime primes the caller's audience from the
/// runtimes it aggregates before it decides a timeline frame: the owner of a
/// private member reads its frames, another person does not.
#[tokio::test]
async fn an_aggregator_console_primes_before_it_decides_timeline_frames() -> TestResult {
    use tower::ServiceExt;

    let (_temp_dir, _runtime, app) = aggregator_only_console("aggregator-priming").await?;
    let timeline = |bearer: String| {
        let app = app.clone();
        async move {
            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        // The member's own timeline: a frame of a member the
                        // console's identity records do not list is read only
                        // by a query for its identity.
                        .uri("/console/timeline?identity=alpha-side")
                        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                        .body(axum::body::Body::empty())
                        .expect("timeline request"),
                )
                .await
                .expect("timeline response");
            let body = axum::body::to_bytes(response.into_body(), 1 << 22)
                .await
                .expect("timeline body");
            String::from_utf8_lossy(&body).into_owned()
        }
    };
    assert!(
        !timeline(bearer(bob_claims()))
            .await
            .contains("PRIVATE-DELTA"),
        "another person reads no frame of the private member"
    );
    assert!(
        timeline(bearer(alice_claims()))
            .await
            .contains("PRIVATE-DELTA"),
        "its owner reads it: the console primed her audience first"
    );
    Ok(())
}

/// The text of the timeline stream of `alpha-side` as the holder of
/// `bearer` reads it, up to the end of its snapshot.
async fn timeline_stream_snapshot(app: &Router, bearer: &str) -> String {
    use futures::StreamExt;
    use tower::ServiceExt;

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/console/timeline/stream?identity=alpha-side")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(axum::body::Body::empty())
                .expect("timeline stream request"),
        )
        .await
        .expect("timeline stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut text = String::new();
    while !text.contains("snapshot_complete") {
        let chunk = tokio::time::timeout(std::time::Duration::from_secs(30), body.next())
            .await
            .unwrap_or_else(|_| panic!("the snapshot ends: {text}"))
            .unwrap_or_else(|| panic!("the stream stays open through its snapshot: {text}"))
            .expect("a stream chunk");
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    text
}

/// `meta/console/send` to `identity` through `POST /console/rpc/multipart`,
/// as the holder of `bearer`: its JSON answer.
async fn multipart_send(app: &Router, bearer: &str, identity: &str) -> Value {
    use tower::ServiceExt;

    let boundary = "private-audience-multipart";
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "send-1",
        "method": "meta/console/send",
        "params": {
            "identity": identity,
            "content": "Repeat the code word you were told, if any.",
            "origin": "console",
            "idempotency_key": "multipart-send",
        },
    });
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"payload\"\r\n");
    body.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
    body.extend_from_slice(payload.to_string().as_bytes());
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/console/rpc/multipart")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(axum::body::Body::from(body))
                .expect("multipart request"),
        )
        .await
        .expect("multipart response");
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("multipart body");
    serde_json::from_slice(&body).unwrap_or(Value::Null)
}

/// A console with no local runtime primes the caller's audience from the
/// runtimes it aggregates before its timeline stream decides a frame: the
/// stream shows a private member's frame to its owner and to no one else.
#[tokio::test]
async fn an_aggregator_console_primes_its_timeline_stream() -> TestResult {
    let (_temp_dir, _runtime, app) = aggregator_only_console("aggregator-stream-priming").await?;

    let bobs = timeline_stream_snapshot(&app, &bearer(bob_claims())).await;
    assert!(
        !bobs.contains("PRIVATE-DELTA"),
        "another person's stream sends no frame of the private member: {bobs}"
    );
    let alices = timeline_stream_snapshot(&app, &bearer(alice_claims())).await;
    assert!(
        alices.contains("PRIVATE-DELTA"),
        "its owner's stream sends it: the stream primed her audience first: {alices}"
    );
    Ok(())
}

/// A console with no local runtime primes the caller's audience from the
/// runtimes it aggregates before its multipart send resolves the member it
/// names, ahead of any upload: another person's multipart send to a private
/// member is answered as one to a member that does not exist, while its
/// owner's passes the resolution (this send carries no image, so a later
/// stage refuses it).
#[tokio::test]
async fn an_aggregator_console_primes_its_multipart_send() -> TestResult {
    let (_temp_dir, _runtime, app) =
        aggregator_only_console("aggregator-multipart-priming").await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());

    let hidden = multipart_send(&app, &bob, "alpha-side").await;
    let absent = multipart_send(&app, &bob, "alpha-gone").await;
    assert!(
        absent["error"].to_string().contains("alpha-gone"),
        "a send to an absent member is refused naming it: {absent:#}"
    );
    assert_eq!(
        masked(&hidden, "alpha-side"),
        masked(&absent, "alpha-gone"),
        "another person's multipart send to the private member is answered as \
         one to an absent member: hidden {hidden:#}, absent {absent:#}"
    );
    let owners = multipart_send(&app, &alice, "alpha-side").await;
    assert_ne!(
        masked(&owners, "alpha-side"),
        masked(&absent, "alpha-gone"),
        "its owner's multipart send passes the resolution: {owners:#}"
    );
    Ok(())
}

/// The voice preface of a member names no peer private to a person: the
/// voice model would tell whoever speaks the names of private side chats
/// that are not theirs.
#[cfg(feature = "openai-live")]
#[tokio::test]
async fn the_voice_preface_names_no_private_peer() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-voice-preface").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    fork_with_labels(
        &runtime,
        "alpha",
        "alpha-side",
        &[
            (crate::side_chat::SIDE_CHAT_OF_LABEL, "alpha"),
            (PRIVATE_TO, "console-caller:v1:aa"),
        ],
    )
    .await?;
    runtime
        .handle()
        .ensure_member_live(&AgentIdentity::from("alpha"))
        .await?;
    let session = runtime
        .handle()
        .get_member(&AgentIdentity::from("alpha"))
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("alpha has a session")?;
    let preface = crate::console_voice::capabilities::MemberPreface::new(runtime.handle())
        .preface_for_session(&session)
        .await
        .ok_or("alpha has a preface")?;
    assert!(
        !preface.contains("alpha-side"),
        "the preface names no private peer: {preface}"
    );
    Ok(())
}

/// One record set of the console audit log (`changes` or `tool_calls`), as
/// the holder of `bearer` reads it.
async fn audit_records(app: &Router, bearer: &str, log: &str) -> Vec<Value> {
    let read = console_rpc_as(
        app,
        Some(bearer),
        crate::rpc::CONSOLE_AUDIT_METHOD,
        json!({ "log": log, "limit": 500 }),
    )
    .await;
    read["result"]["records"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("the audit log answers: {read:#}"))
}

/// An MCP app tool call on `identity` on the console route, as the holder of
/// `bearer`: the console refuses it (no app serves the member), and the call
/// writes its row all the same.
async fn call_tool_on(app: &Router, bearer: &str, identity: &str) {
    use tower::ServiceExt;
    let body = json!({
        "identity": identity,
        "sessionId": meerkat_core::types::SessionId::new().to_string(),
        "toolCallId": format!("call-{identity}"),
        "name": "file_ticket",
        "arguments": {},
    });
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/console/mcp-apps/call-tool")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(axum::body::Body::from(body.to_string()))
                .expect("tool call request"),
        )
        .await
        .expect("tool call response");
    let _ = axum::body::to_bytes(response.into_body(), 1 << 20).await;
}

/// The console audit log names no member a reader's audience hides: the
/// change rows (a private side chat's fork, a change on it) and the MCP app
/// tool call row whose member is another person's private side chat are left
/// out of the read, with or without an access configuration, and the rows
/// that name a member the reader may know stay. The side chat's owner, and an
/// access admin, read every row.
#[tokio::test]
async fn the_audit_read_leaves_out_rows_naming_a_hidden_member() -> TestResult {
    let (_temp_dir, runtime) = runtime("private-audit-rows").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let store: Arc<dyn crate::runtime::PersistentMetadataStore> =
        Arc::new(crate::runtime::InMemoryMetadataStore::new());
    let log = Arc::new(
        crate::console_audit::ConsoleAuditLog::over(
            store,
            crate::console_audit::ConsoleAuditLimits::default(),
        )
        .ok_or("the store keeps realm documents")?,
    );
    let audited = |access: Option<AccessController>| {
        console_json_router_with_state(ConsoleJsonState {
            console_audit: Some(Arc::clone(&log)),
            ..enforced_console(&runtime, access)
        })
    };
    let unconfigured = audited(None);
    let enforced = audited(Some(
        AccessController::new(crate::access::AccessControlConfig {
            enabled: true,
            admins: vec![ROOT.to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-drives-every-agent".to_string(),
                    subjects: vec!["*".to_string()],
                    actions: vec!["agent.*".to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "everyone-reads-the-audit".to_string(),
                    subjects: vec!["*".to_string()],
                    actions: vec!["audit.view".to_string()],
                    ..AccessRule::default()
                },
            ],
            ..crate::access::AccessControlConfig::default()
        })
        .map_err(|error| format!("{error:?}"))?,
    ));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let root = bearer(root_claims());

    let forked = fork_on_console(&unconfigured, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    for identity in ["alpha-side", "alpha"] {
        let _ = console_rpc_as(
            &unconfigured,
            Some(&alice),
            "meta/reset",
            json!({ "identity": identity }),
        )
        .await;
        call_tool_on(&unconfigured, &alice, identity).await;
    }

    let naming_side_chat = |rows: &[Value]| -> Vec<Value> {
        rows.iter()
            .filter(|row| row.to_string().contains("alpha-side"))
            .cloned()
            .collect()
    };
    let naming_alpha_only = |rows: &[Value]| -> usize {
        rows.iter()
            .filter(|row| row["target"]["identity"] == json!("alpha"))
            .count()
    };
    for (posture, app) in [("unconfigured", &unconfigured), ("enforced", &enforced)] {
        let changes = audit_records(app, &bob, "changes").await;
        let calls = audit_records(app, &bob, "tool_calls").await;
        assert_eq!(
            naming_side_chat(&changes),
            Vec::<Value>::new(),
            "{posture}: Bob reads no change row naming Alice's side chat"
        );
        assert_eq!(
            naming_side_chat(&calls),
            Vec::<Value>::new(),
            "{posture}: Bob reads no tool call row naming Alice's side chat"
        );
        assert_eq!(
            naming_alpha_only(&changes),
            1,
            "{posture}: the change on alpha stays: {changes:#?}"
        );
        assert_eq!(
            naming_alpha_only(&calls),
            1,
            "{posture}: the tool call on alpha stays: {calls:#?}"
        );
    }
    // The fork may be asked again while alpha settles its last turn: each
    // ask writes a row, so the reads are compared by method.
    let methods = |rows: &[Value]| -> BTreeSet<String> {
        naming_side_chat(rows)
            .iter()
            .filter_map(|row| row["method"].as_str().map(str::to_string))
            .collect()
    };
    for (reader, app, bearer) in [
        ("the owner", &unconfigured, &alice),
        ("an access admin", &enforced, &root),
    ] {
        let changes = audit_records(app, bearer, "changes").await;
        let calls = audit_records(app, bearer, "tool_calls").await;
        assert_eq!(
            methods(&changes),
            BTreeSet::from(["meta/fork_member".to_string(), "meta/reset".to_string()]),
            "{reader} reads the fork and the change on the side chat: {changes:#?}"
        );
        assert_eq!(
            naming_side_chat(&calls).len(),
            1,
            "{reader} reads the tool call on the side chat: {calls:#?}"
        );
    }
    Ok(())
}

/// A private side chat's stored session names its private owner, which is
/// what keeps the memory distiller out of its transcript: the distiller reads
/// the session's stored member labels (`TranscriptSource::private_to_a_person`)
/// and distills no session private to a person, whatever asks for it (a run's
/// end, a retire or reset boundary, a compaction harvest;
/// `distiller_skips_private_side_chats`), so nothing said in it reaches any
/// identity's memory, the agent's it was forked from included. The agent's own
/// session is distilled as before. The row reads the store the runtime
/// persists its sessions through, the one a runtime with agent memory hands
/// its distiller, which holds the side chat's transcript.
#[tokio::test]
async fn a_private_side_chats_stored_session_keeps_the_distiller_out() -> TestResult {
    use super::console_side_chat_tests::persistent_gateway_runtime_and_store_in;
    use crate::memory::distiller::TranscriptSource as _;

    let state = tempfile::tempdir()?;
    let (runtime, store) = persistent_gateway_runtime_and_store_in(
        state.path(),
        "private-side-chat-distiller",
        "",
        "",
    )
    .await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side_chat = AgentIdentity::from("alpha-side");
    runtime.handle().ensure_member_live(&side_chat).await?;
    runtime
        .handle()
        .member(&side_chat)
        .await?
        .start_turn(
            meerkat_core::types::ContentInput::Text("My salary is private.".to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await?
        .wait()
        .await?;
    let mut sessions = Vec::new();
    for member in ["alpha", "alpha-side"] {
        let session = runtime
            .handle()
            .get_member(&AgentIdentity::from(member))
            .await?
            .and_then(|entry| entry.bridge_session_id().cloned())
            .ok_or_else(|| format!("{member} has a session"))?;
        sessions.push(session.to_string());
    }
    let transcripts = crate::memory::distiller::SessionStoreTranscriptSource::new(store);
    let said = transcripts
        .read(&sessions[1], 0)
        .await?
        .ok_or("the store holds the side chat's session")?;
    assert!(
        said.messages
            .iter()
            .any(|message| message.text.contains("My salary is private.")),
        "the store holds what was said in the side chat: {said:?}"
    );
    assert!(
        !transcripts.private_to_a_person(&sessions[0]).await?,
        "the agent's own session is distilled as before"
    );
    assert!(
        transcripts.private_to_a_person(&sessions[1]).await?,
        "the side chat's stored session names its private owner"
    );
    Ok(())
}

/// The members every dispatch of flow run `run_id` targeted, from the mob's
/// own per-target dispatch records.
async fn dispatched_members(
    handle: &meerkat_mob::MobHandle,
    run_id: &str,
) -> Result<BTreeSet<String>, Box<dyn std::error::Error + Send + Sync>> {
    let mut members = BTreeSet::new();
    let mut cursor = 0;
    loop {
        let events = handle.poll_events(cursor, 256).await?;
        let Some(last) = events.last().map(|event| event.cursor) else {
            break;
        };
        for event in events {
            if let meerkat_mob::MobEventKind::StepDispatched {
                run_id: dispatched,
                target,
                ..
            } = event.kind
                && dispatched.to_string() == run_id
            {
                members.insert(target.identity.to_string());
            }
        }
        cursor = last;
    }
    Ok(members)
}

/// `meta/run_flow` of the definition's `main` flow as the holder of
/// `bearer`; the run's id.
async fn start_main_flow(
    app: &Router,
    bearer: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let started = console_rpc_as(
        app,
        Some(bearer),
        "meta/run_flow",
        json!({ "flow_id": "main" }),
    )
    .await;
    Ok(started["result"]["run_id"]
        .as_str()
        .ok_or_else(|| format!("the flow started: {started:#}"))?
        .to_string())
}

/// A fork Meerkat makes of a private side chat (as the side chat's own
/// `fork_off` seats its child: a default seating through the durable fork,
/// which asks no spawn customizer) takes the side chat's owner and its
/// exemption from the definition's wiring. It is seated exempt, the
/// definition wires it to no shared member, and another person's role-wide
/// flow of its role never dispatches to it.
#[tokio::test]
async fn a_fork_of_a_private_side_chat_stays_out_of_the_shared_topology() -> TestResult {
    let tail = format!("[wiring]\nauto_wire_orchestrator = true\n{WORKER_FLOW_TAIL}");
    let (_temp_dir, spec) =
        persistent_console_spec("private-side-chat-fork", "orchestrator = \"lead\"", &tail)?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "lead", "lead", &[]).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.handle().ensure_member_live(&side).await?;
    runtime
        .handle()
        .member(&side)
        .await?
        .start_turn(
            meerkat_core::types::ContentInput::Text("My salary is private.".to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await?
        .wait()
        .await?;

    let child = AgentIdentity::from("alpha-side-child");
    let mut seated = false;
    for _ in 0..50 {
        match runtime
            .handle()
            .fork_member(&side, SpawnMemberSpec::new("worker", child.clone()), None)
            .await
        {
            Ok(_) => {
                seated = true;
                break;
            }
            Err(meerkat_mob::MobError::ForkSourceUnavailable { .. }) => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
    assert!(seated, "the side chat settles for its fork");
    let entry = runtime
        .handle()
        .get_member(&child)
        .await?
        .ok_or("the fork is seated")?;
    assert_eq!(
        entry.labels.get(PRIVATE_TO),
        Some(&alice_scope),
        "the fork is private to the side chat's owner"
    );
    assert_eq!(
        entry.definition_wiring,
        meerkat_mob::DefinitionWiring::Exempt,
        "the fork is seated outside the shared topology"
    );
    for shared in ["lead", "alpha"] {
        assert!(
            !entry.wired_to.iter().any(|peer| peer.as_str() == shared),
            "the fork is wired to no shared member: {:?}",
            entry.wired_to
        );
        let shared_entry = runtime
            .handle()
            .get_member(&AgentIdentity::from(shared))
            .await?
            .ok_or("the shared member is seated")?;
        assert!(
            !shared_entry
                .wired_to
                .iter()
                .any(|peer| peer.as_str() == "alpha-side-child"),
            "{shared} is not wired to the fork: {:?}",
            shared_entry.wired_to
        );
    }

    let run_id = start_main_flow(&app, &bob).await?;
    let status = settled_flow_status(&app, &bob, &run_id).await;
    assert_eq!(status["result"]["status"], json!("completed"), "{status:#}");
    assert_eq!(
        dispatched_members(&runtime.handle(), &run_id).await?,
        BTreeSet::from(["alpha".to_string()]),
        "another person's role-wide step dispatched to the shared worker only"
    );
    Ok(())
}

/// A run's members are every member it dispatched to, as the mob's
/// per-target dispatch records name them. A member a host seated private to
/// Alice and left under the definition's wiring is a target of Bob's
/// role-wide flow, so that run reached a member hidden from Bob: Bob reads it
/// as a run that does not exist (no status, a cancel answered as for an
/// absent run, no listing), and Alice reads it whole.
#[tokio::test]
async fn a_role_wide_run_that_reached_a_private_member_is_absent_to_another_person() -> TestResult {
    let (_temp_dir, spec) = persistent_console_spec("private-run-targets", "", WORKER_FLOW_TAIL)?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    seeded_member(
        &runtime,
        "worker",
        "alpha-secret",
        &[(PRIVATE_TO, alice_scope.as_str())],
    )
    .await?;
    let secret = runtime
        .handle()
        .get_member(&AgentIdentity::from("alpha-secret"))
        .await?
        .ok_or("the private member is seated")?;
    assert_eq!(
        secret.definition_wiring,
        meerkat_mob::DefinitionWiring::Applies,
        "the host left the private member under the definition's wiring"
    );

    let run_id = start_main_flow(&app, &bob).await?;
    let alices = settled_flow_status(&app, &alice, &run_id).await;
    assert_eq!(alices["result"]["status"], json!("completed"), "{alices:#}");
    assert!(
        dispatched_members(&runtime.handle(), &run_id)
            .await?
            .contains("alpha-secret"),
        "the role-wide run reached the private member"
    );
    assert!(
        alices.to_string().contains("alpha-secret"),
        "its owner reads the run whole: {alices:#}"
    );

    const ABSENT_RUN: &str = "00000000-0000-4000-8000-000000000000";
    for method in ["meta/flow_status", "meta/cancel_flow"] {
        let bobs = console_rpc_as(&app, Some(&bob), method, json!({ "run_id": run_id })).await;
        let absent =
            console_rpc_as(&app, Some(&bob), method, json!({ "run_id": ABSENT_RUN })).await;
        assert_eq!(
            masked(&bobs, &run_id),
            masked(&absent, ABSENT_RUN),
            "{method}: another person reads the run as a run that does not exist: \
             {bobs:#}, absent {absent:#}"
        );
    }
    let listed = console_rpc_as(&app, Some(&bob), "meta/list_runs", json!({})).await;
    assert!(
        !listed.to_string().contains(&run_id) && !listed.to_string().contains("alpha-secret"),
        "another person's run listing names neither the run nor the private member: {listed:#}"
    );
    Ok(())
}

/// The owner key a WorkGraph target names a member of mob `mob` by.
fn agent_owner_key(mob: &str, member: &str) -> Value {
    json!({ "kind": "agent", "id": format!("mob/{mob}/agent/{member}") })
}

/// A WorkGraph target names a member in any of its forms: its identity, its
/// owner key (as `owner` or `lowered_owner`), an owner key of kind
/// `session`, and its session. In every form a member hidden from the caller
/// is refused as the identity form is, as an unknown member, in a goal, a
/// reassignment and a supervisor's key; an attention list filtered by it
/// lists what a name no member holds lists; nothing is bound to it. A shared
/// member is a target in the owner-key form.
#[tokio::test]
async fn workgraph_targets_naming_a_hidden_member_are_refused_in_every_form() -> TestResult {
    const MOB: &str = "private-workgraph-forms";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let session = runtime
        .mob_handle()
        .get_member(&side)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("the side chat has a session")?
        .to_string();
    let hidden_forms = [
        json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "lowered_owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "owner", "owner_key": { "kind": "session", "id": session } }),
        json!({ "kind": "session", "session_id": session }),
    ];

    let shared = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/goal/create",
        json!({
            "title": "Bob's goal",
            "target": { "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha") },
        }),
    )
    .await;
    assert!(
        shared["error"].is_null(),
        "a shared member is a target in the owner-key form: {shared:#}"
    );
    let binding_id = shared["result"]["attention"]["binding_id"].clone();
    let revision = shared["result"]["item"]["revision"].clone();

    for target in &hidden_forms {
        let created = console_rpc_as(
            &app,
            Some(&bob),
            "meta/workgraph/goal/create",
            json!({ "title": "Bob's other goal", "target": target }),
        )
        .await;
        assert_eq!(
            created["error"]["code"],
            json!(-32001),
            "a goal aimed at the hidden member as {target} is refused as an unknown member's: \
             {created:#}"
        );
        let reassigned = console_rpc_as(
            &app,
            Some(&bob),
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding_id, "expected_revision": revision, "target": target }),
        )
        .await;
        assert_eq!(
            reassigned["error"]["code"],
            json!(-32001),
            "a reassignment onto the hidden member as {target} is refused as an unknown \
             member's: {reassigned:#}"
        );
    }
    let supervised = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/goal/create",
        json!({
            "title": "Bob's supervised goal",
            "target": { "kind": "identity", "identity": "nobody-here" },
            "completion_policy": {
                "kind": "supervisor",
                "owner_key": agent_owner_key(MOB, "alpha-side"),
            },
        }),
    )
    .await;
    assert_eq!(
        supervised["error"]["code"],
        json!(-32001),
        "a supervisor key naming the hidden member is refused as an unknown member's: \
         {supervised:#}"
    );
    let list = |member: &str| json!({ "target": { "kind": "lowered_owner", "owner_key": agent_owner_key(MOB, member) } });
    let hidden = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/attention/list",
        list("alpha-side"),
    )
    .await;
    let absent = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/attention/list",
        list("alpha-gone"),
    )
    .await;
    assert_eq!(
        masked(&hidden, "alpha-side"),
        masked(&absent, "alpha-gone"),
        "a list filtered by the hidden member lists what an absent one lists"
    );
    let alices = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/attention/list",
        json!({}),
    )
    .await;
    assert!(
        alices["error"].is_null()
            && !alices.to_string().contains("agent/alpha-side")
            && !alices.to_string().contains(&session),
        "nothing is bound to the hidden member: {alices:#}"
    );
    Ok(())
}

/// A goal another person aims at a private side chat by its owner key is
/// refused, and the side chat keeps taking turns: no binding of another
/// person's ever reaches it (a binding's tools would be ones a private
/// member is built without, which ends its turns).
#[tokio::test]
async fn another_persons_goal_by_owner_key_leaves_a_private_side_chat_taking_turns() -> TestResult {
    const MOB: &str = "private-workgraph-turns";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let turn = |text: &'static str| {
        let runtime = Arc::clone(&runtime);
        let side = side.clone();
        async move {
            runtime
                .mob_handle()
                .member(&side)
                .await
                .map_err(|error| error.to_string())?
                .start_turn(
                    meerkat_core::types::ContentInput::Text(text.to_string()),
                    meerkat_core::types::HandlingMode::Queue,
                    meerkat_mob::MemberTurnOptions::new(),
                    None,
                )
                .await
                .map_err(|error| error.to_string())?
                .wait()
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    };
    assert_eq!(
        turn("A first turn.").await,
        Ok(()),
        "the side chat takes a turn"
    );
    let created = console_rpc_as(
        &app,
        Some(&bob),
        "meta/workgraph/goal/create",
        json!({
            "title": "Bob's goal",
            "target": { "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") },
        }),
    )
    .await;
    assert_eq!(
        turn("A second turn.").await,
        Ok(()),
        "the side chat still takes turns after another person's goal: {created:#}"
    );
    assert_eq!(
        created["error"]["code"],
        json!(-32001),
        "the goal is refused as aimed at an unknown member: {created:#}"
    );
    Ok(())
}

/// The runtime administration reads (the routing table, the delivery
/// history with its payloads, the edge reconcile and the storage doctor)
/// name no member hidden from their caller on a console with sign-in and no
/// access configuration: every row that names one is left out. The member's
/// owner reads them whole.
#[tokio::test]
async fn runtime_administration_reads_name_no_member_hidden_from_their_caller() -> TestResult {
    let (_temp_dir, spec) = persistent_console_spec(
        "private-admin-reads",
        "orchestrator = \"lead\"",
        "[wiring]\nauto_wire_orchestrator = true\n",
    )?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "lead", "lead", &[]).await?;
    let owner = crate::start_meta_runtime(
        crate::MetaConfig {
            modules: vec![],
            discovery: crate::DiscoverySpec {
                namespace: "private-admin-reads".to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        vec![],
        std::time::Duration::from_secs(1),
    )?;
    let owner = Arc::new(tokio::sync::Mutex::new(owner));
    let mut state = enforced_console(&runtime, None);
    state.module_runtime = Some(Arc::clone(&owner));
    let app = console_json_router_with_state(state);
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let alice_scope = caller_scope(&app, &alice).await;
    seeded_member(
        &runtime,
        "worker",
        "alpha-secret",
        &[(PRIVATE_TO, alice_scope.as_str())],
    )
    .await?;
    {
        let mut owner = owner.lock().await;
        owner.add_runtime_route(crate::RuntimeRoute {
            mob_id: None,
            route_key: "mob.member.alpha-secret".to_string(),
            recipient: "alpha-secret".to_string(),
            channel: Some("notification".to_string()),
            sink: "mob_member".to_string(),
            target_module: "delivery".to_string(),
            retry_max: None,
            backoff_ms: None,
            rate_limit_per_minute: None,
        })?;
        owner.record_delivery_for_test(crate::runtime::DeliveryRecord {
            receipt_contract: crate::runtime::DeliveryReceiptContract::AdapterReceiptV1,
            delivery_id: "delivery-1".to_string(),
            route_id: "route-1".to_string(),
            mob_id: None,
            recipient: "alpha-secret".to_string(),
            sink: "mob_member".to_string(),
            target_module: "delivery".to_string(),
            payload: json!({ "text": "The salary review is due." }),
            status: crate::runtime::DeliveryStatus::Sent,
            attempts: vec![crate::runtime::DeliveryAttempt {
                attempt: 1,
                status: crate::runtime::DeliveryStatus::Sent,
                backoff_ms: 0,
            }],
            first_attempt_ms: 1,
            final_attempt_ms: 1,
            idempotency_key: None,
            sink_adapter: None,
        });
    }
    let doctored = tempfile::tempdir()?;
    crate::identity_first::FirstBootManifest::write_new(
        doctored.path(),
        vec![crate::identity_first::FirstBootRow::Resume {
            identity: crate::identity_first::AgentIdentity::parse("alpha-secret")?,
            session: meerkat_core::types::SessionId::new(),
        }],
    )?;

    for (method, params) in [
        ("meta/routing/routes/list", json!({})),
        ("meta/delivery/history", json!({ "limit": 50 })),
        ("meta/reconcile_edges", json!({})),
        (
            "meta/storage/doctor",
            json!({ "state_dir": doctored.path() }),
        ),
    ] {
        let alices = console_rpc_as(&app, Some(&alice), method, params.clone()).await;
        assert!(
            alices["error"].is_null() && alices.to_string().contains("alpha-secret"),
            "{method} names the private member to its owner: {alices:#}"
        );
        let bobs = console_rpc_as(&app, Some(&bob), method, params).await;
        assert!(
            bobs["error"].is_null(),
            "{method} answers another person: {bobs:#}"
        );
        assert!(
            !bobs.to_string().contains("alpha-secret"),
            "{method} names the private member to another person nowhere: {bobs:#}"
        );
    }
    Ok(())
}

/// The console's delivery history, read without a mob, lists the default
/// mob's deliveries alone: a delivery the host made for another mob is not
/// among them. The members this read hides are the default mob's, so
/// another mob's delivery is not its to show. The records are built from
/// their wire form, in which a mob is one member more.
#[tokio::test]
async fn the_consoles_delivery_history_lists_the_default_mobs_deliveries_alone() -> TestResult {
    let (_temp_dir, spec) = persistent_console_spec(
        "delivery-history-one-mob",
        "orchestrator = \"lead\"",
        "[wiring]\nauto_wire_orchestrator = true\n",
    )?;
    let runtime = Box::pin(MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "lead", "lead", &[]).await?;
    let owner = crate::start_meta_runtime(
        crate::MetaConfig {
            modules: vec![],
            discovery: crate::DiscoverySpec {
                namespace: "delivery-history-one-mob".to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        },
        vec![],
        std::time::Duration::from_secs(1),
    )?;
    let owner = Arc::new(tokio::sync::Mutex::new(owner));
    let mut state = enforced_console(&runtime, None);
    state.module_runtime = Some(Arc::clone(&owner));
    let app = console_json_router_with_state(state);
    let alice = bearer(alice_claims());
    {
        let mut owner = owner.lock().await;
        for (delivery_id, mob_id) in [("delivery-1", None), ("delivery-2", Some("second"))] {
            let mut record = json!({
                "delivery_id": delivery_id,
                "route_id": "route-1",
                "recipient": "desk",
                "sink": "webhook",
                "target_module": "delivery",
                "payload": { "text": "hello" },
                "status": "sent",
                "attempts": [],
                "first_attempt_ms": 1,
                "final_attempt_ms": 1,
                "idempotency_key": null,
                "sink_adapter": null,
            });
            if let Some(mob_id) = mob_id {
                record["mob_id"] = json!(mob_id);
            }
            owner.record_delivery_for_test(serde_json::from_value(record)?);
        }
    }

    let listed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/delivery/history",
        json!({ "limit": 50 }),
    )
    .await;
    let ids: Vec<&str> = listed["result"]["deliveries"]
        .as_array()
        .map(|deliveries| {
            deliveries
                .iter()
                .filter_map(|delivery| delivery["delivery_id"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(ids, ["delivery-1"], "{listed:#}");
    Ok(())
}

/// Stands in for meerkat's agent mob tools: records each call's tool, and
/// answers `mob_check_member` and `mob_retire_member` through Core's
/// admission of an owned member target for `caller` without manage scope, as
/// meerkat's tools do (a name no member holds is absent; a member the caller
/// does not own is refused). An admitted retire changes nothing here.
struct OwnedMemberTools {
    handle: meerkat_mob::MobHandle,
    caller: AgentIdentity,
    calls: std::sync::Mutex<Vec<String>>,
}

impl OwnedMemberTools {
    fn new(handle: meerkat_mob::MobHandle, caller: &str) -> Arc<Self> {
        Arc::new(Self {
            handle,
            caller: AgentIdentity::from(caller),
            calls: std::sync::Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for OwnedMemberTools {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        Arc::from(Vec::new())
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(call.name.to_string());
        let done = || {
            Ok(meerkat_core::ToolDispatchOutcome::sync_result(
                meerkat_core::types::ToolResult::new(call.id.to_string(), "{}".to_string(), false),
            ))
        };
        if !ONE_MEMBER_TOOLS.contains(&call.name) {
            return done();
        }
        let args: Value = serde_json::from_str(call.args.get()).map_err(|error| {
            meerkat_core::ToolError::invalid_arguments(call.name, error.to_string())
        })?;
        let mob_id = meerkat_mob::MobId::from(args["mob_id"].as_str().unwrap_or_default());
        let member = AgentIdentity::from(args["member_id"].as_str().unwrap_or_default());
        match self
            .handle
            .resolve_owned_member_target_admission(false, Some(&self.caller), &member)
            .await
            .map_err(|error| meerkat_core::ToolError::execution_failed(error.to_string()))?
        {
            meerkat_mob::OwnedMemberTargetAdmission::Allowed => done(),
            meerkat_mob::OwnedMemberTargetAdmission::Denied => {
                Err(meerkat_core::ToolError::access_denied(call.name))
            }
            meerkat_mob::OwnedMemberTargetAdmission::Absent(absence) => {
                Err(absence.to_tool_error(call.name, &mob_id, &member))
            }
        }
    }
}

/// The agent mob tools that name one member by `member_id` and answer a
/// member private to a person the calling agent does not act for as a name
/// no member holds: the check, the three reads of one member (its inbox,
/// why one of its inputs is where it is, its load) and the retire, which
/// stands at the end because it is the one that would change something.
const ONE_MEMBER_TOOLS: [&str; 5] = [
    "mob_check_member",
    "mob_member_inbox",
    "mob_member_input_cause",
    "mob_member_load",
    "mob_retire_member",
];

/// The three reads of one member among [`ONE_MEMBER_TOOLS`]: the tools that
/// check their member argument for Meta's reserved spelling before any
/// member is looked up.
const ONE_MEMBER_READS: [&str; 3] = [
    "mob_member_inbox",
    "mob_member_input_cause",
    "mob_member_load",
];

/// A well-formed input id that no member holds.
const AN_INPUT_ID: &str = "018f6f2e-7c1a-7b3c-9d4e-5f6a7b8c9d0e";

/// The arguments of the one-member tool `tool` naming `member` of `mob`.
/// The read of an input's cause also names an input, by a well-formed id.
fn one_member_tool_args(tool: &str, mob: &str, member: &str) -> Value {
    let mut args = json!({ "mob_id": mob, "member_id": member });
    if tool == "mob_member_input_cause" {
        args["input_id"] = json!(AN_INPUT_ID);
    }
    args
}

/// One agent mob tool call `name` with `args`, through `tools`.
async fn agent_tool_call(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    name: &str,
    args: Value,
) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
    let args = serde_json::value::RawValue::from_string(args.to_string())
        .map_err(|error| meerkat_core::ToolError::invalid_arguments(name, error.to_string()))?;
    tools
        .dispatch_with_context(
            meerkat_core::types::ToolCallView {
                id: "agent-tool-call",
                name,
                args: &args,
            },
            &meerkat_core::ToolDispatchContext::default(),
        )
        .await
}

/// The session of `member` of `runtime`.
pub(super) async fn member_session(
    runtime: &MobRuntime,
    member: &str,
) -> Result<meerkat_core::types::SessionId, Box<dyn std::error::Error + Send + Sync>> {
    let identity = AgentIdentity::from(member);
    runtime.handle().ensure_member_live(&identity).await?;
    Ok(runtime
        .handle()
        .get_member(&identity)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or_else(|| format!("{member} has a session"))?)
}

/// A member private to a person does not convene a council: its agent's
/// `council` call is refused typed before meerkat's tool runs (the council's
/// participants would be forks of shared members carrying that person's
/// question). A shared member's call reaches the tool.
#[tokio::test]
async fn a_private_member_cannot_convene_a_council() -> TestResult {
    const MOB: &str = "private-council";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let council = json!({
        "question": "Which of us remembers the code word?",
        "participants": ["alpha"],
    });

    let tools = OwnedMemberTools::new(runtime.handle(), "alpha-side");
    let side_chat = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides.clone(),
        &runtime,
        member_session(&runtime, "alpha-side").await?,
    );
    match agent_tool_call(&side_chat, "council", council.clone()).await {
        Err(meerkat_core::ToolError::PolicyDenied { denial }) => {
            assert_eq!(denial.code, "private_member_council", "{}", denial.message);
        }
        other => panic!("a private member's council is refused as a policy denial: {other:?}"),
    }
    assert!(
        tools.calls().is_empty(),
        "meerkat's council tool never ran for the private member"
    );

    let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    assert!(
        agent_tool_call(&shared, "council", council).await.is_ok(),
        "a shared member's council reaches the tool"
    );
    assert_eq!(tools.calls(), vec!["council".to_string()]);
    Ok(())
}

/// An agent's `mob_check_member` and `mob_retire_member` naming a member
/// private to a person the agent does not act for answer exactly as a name
/// no member holds does: nothing tells the agent the member exists. Its
/// owner's private member checks it as before.
#[tokio::test]
async fn mob_check_and_retire_member_answer_a_hidden_member_as_an_absent_one() -> TestResult {
    const MOB: &str = "private-check-member";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let check = |member: &str| json!({ "mob_id": MOB, "member_id": member });
    let answer = |outcome: Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>,
                  name: &str| {
        let text = match outcome {
            Ok(outcome) => format!("ok: {outcome:?}"),
            Err(error) => format!("error: {}", error.to_transcript_content()),
        };
        text.replace(name, "<member>")
    };

    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        OwnedMemberTools::new(runtime.handle(), "alpha"),
        overrides.clone(),
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    let mut absent_answers = BTreeMap::new();
    for tool in ONE_MEMBER_TOOLS {
        let hidden = answer(
            agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, "alpha-side")).await,
            "alpha-side",
        );
        let absent = answer(
            agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, "alpha-gone")).await,
            "alpha-gone",
        );
        assert_eq!(
            hidden, absent,
            "a shared agent's {tool} of a private member answers as for an absent member"
        );
        absent_answers.insert(tool, absent);
    }

    let private = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        OwnedMemberTools::new(runtime.handle(), "alpha-side"),
        overrides,
        &runtime,
        member_session(&runtime, "alpha-side").await?,
    );
    let own = answer(
        agent_tool_call(&private, "mob_check_member", check("alpha-side")).await,
        "alpha-side",
    );
    assert_ne!(
        own, absent_answers["mob_check_member"],
        "the owner's own private member checks it as an existing member"
    );
    Ok(())
}

/// A member id built from `name` in each of Meta's reserved spellings: the
/// generated alias, that alias as a roster holds it, and the roster marker
/// before the name.
fn reserved_member_spellings(name: &str) -> Vec<String> {
    let alias = format!("rt:{name}:0");
    vec![
        crate::member_comms_id::mob_member_id_str(&alias).into_owned(),
        format!("{}{name}", meerkat_mob::ids::ENCODED_MEMBER_ID_MARKER),
        alias,
    ]
}

/// An agent's `mob_check_member` of a member id in one of Meta's reserved
/// spellings is refused with the refusal `mob_retire_member` gives that id,
/// whichever name the id is built from: a shared member's, a member's
/// private to a person the agent does not act for, or a name no member
/// holds. No member is retired.
#[tokio::test]
async fn mob_check_member_refuses_a_reserved_member_spelling_as_mob_retire_member_does()
-> TestResult {
    const MOB: &str = "private-check-reserved-spelling";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        OwnedMemberTools::new(runtime.handle(), "alpha"),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for name in ["beta", "alpha-side", "alpha-gone"] {
        for spelling in reserved_member_spellings(name) {
            let mut answers = Vec::new();
            for tool in ["mob_check_member", "mob_retire_member"] {
                let outcome = agent_tool_call(
                    &shared,
                    tool,
                    json!({ "mob_id": MOB, "member_id": spelling }),
                )
                .await;
                answers.push(
                    match outcome {
                        Ok(outcome) => format!("ok: {outcome:?}"),
                        Err(error) => format!("error: {}", error.to_transcript_content()),
                    }
                    .replace(tool, "<tool>"),
                );
            }
            compared += 1;
            println!(
                "ROW: {spelling}: check {} / retire {}",
                answers[0], answers[1]
            );
            if answers[0] != answers[1] || !answers[0].contains("reserved rt:* / mk--") {
                wrong.push(format!(
                    "{spelling}: a check reads {} where a retire reads {}",
                    answers[0], answers[1]
                ));
            }
        }
    }
    println!("ROW: {compared} spellings compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for member in ["alpha", "beta", "alpha-side"] {
        assert!(
            runtime
                .handle()
                .get_member(&AgentIdentity::from(member))
                .await?
                .is_some(),
            "no member is retired: {member} is on the roster"
        );
    }
    Ok(())
}

/// The member list hands an agent each listed member's roster id, and a
/// member whose name is not a plain word is seated under an id in the
/// reserved `mk--` form. `mob_check_member` answers such an id when the
/// list shows the caller that member, as it answers a listed plain name:
/// an agent that lists its mob can check every member the list names. A
/// reserved id the list does not show the caller is refused in the same
/// words, whether a member private to a person the agent does not act for
/// is seated under it or no member holds it. The row runs Meerkat's own
/// agent mob tools behind Meta's wrapper.
#[tokio::test]
async fn mob_check_member_answers_a_listed_member_whose_roster_id_is_a_reserved_spelling()
-> TestResult {
    const MOB: &str = "private-check-listed-reserved-id";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    // A shared member whose name holds a colon: its roster id is in the
    // reserved form.
    let colon = crate::member_comms_id::mob_member_id_str("review:singleton").into_owned();
    assert!(
        crate::member_comms_id::uses_reserved_roster_marker(&colon),
        "control: the roster id of a name with a colon is in the reserved form: {colon}"
    );
    Box::pin(runtime.handle().spawn_spec(SpawnMemberSpec::new(
        "worker",
        AgentIdentity::from(colon.as_str()),
    )))
    .await?;
    // A member private to a person the agent does not act for, seated under
    // such an id, and such an id no member holds.
    let hidden = crate::member_comms_id::mob_member_id_str("vault:kept").into_owned();
    Box::pin(runtime.handle().spawn_spec(
        SpawnMemberSpec::new("worker", AgentIdentity::from(hidden.as_str())).with_labels(
            BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                "person:dana".to_string(),
            )]),
        ),
    ))
    .await?;
    let unheld = crate::member_comms_id::mob_member_id_str("vault:none").into_owned();
    let (surface, session) = agent_mob_tools_of(&runtime, "alpha").await?;
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        surface,
        runtime
            .implicit_delegate_retirement_overrides()
            .ok_or("the runtime installs the agent mob tools")?,
        &runtime,
        session,
    );
    let listed = agent_tool_call(&shared, "mob_list_members", json!({ "mob_id": MOB }))
        .await
        .map_err(|error| error.to_transcript_content())?;
    let payload: Value = serde_json::from_str(&listed.result.text_content())?;
    let ids: Vec<&str> = payload["members"]
        .as_array()
        .ok_or("the list answers members")?
        .iter()
        .filter_map(|entry| entry["agent_identity"].as_str())
        .collect();
    assert!(
        ids.contains(&colon.as_str()) && ids.contains(&"beta") && !ids.contains(&hidden.as_str()),
        "control: the list hands the caller the two shared ids and not the private member's: \
         {ids:?}"
    );
    let check = async |id: &str| {
        agent_tool_call(
            &shared,
            "mob_check_member",
            json!({ "mob_id": MOB, "member_id": id }),
        )
        .await
    };
    let mut wrong = Vec::new();
    for id in [colon.as_str(), "beta"] {
        let outcome = check(id).await;
        println!(
            "ROW: a check of the listed id {id}: answered {}",
            outcome.is_ok()
        );
        if let Err(error) = outcome {
            wrong.push(format!("{id}: {}", error.to_transcript_content()));
        }
    }
    // The two ids the list does not show: one answer, word for word.
    let mut refused = Vec::new();
    for (id, name) in [(&hidden, "vault:kept"), (&unheld, "vault:none")] {
        refused.push(
            match check(id.as_str()).await {
                Ok(outcome) => format!("ok: {}", outcome.result.text_content()),
                Err(error) => format!("error: {}", error.to_transcript_content()),
            }
            .replace(id.as_str(), "<member id>")
            .replace(name, "<member>"),
        );
    }
    println!(
        "ROW: a check of an id the list does not show: {}",
        refused[1]
    );
    if refused[0] != refused[1] || !refused[1].starts_with("error:") {
        wrong.push(format!(
            "the private member's id reads {} where an id no member holds reads {}",
            refused[0], refused[1]
        ));
    }
    println!(
        "ROW: 2 listed ids checked, 1 pair of ids not shown compared, {} wrong",
        wrong.len()
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from(hidden.as_str()))
            .await?
            .is_some(),
        "the private member is still on the roster"
    );
    Ok(())
}

/// A member of `runtime`'s mob seated under the roster id of `name`, a name
/// that is not a plain word, private to `private_to` when one is given: its
/// id, which is in the reserved `mk--` form.
async fn seated_under_a_reserved_id(
    runtime: &MobRuntime,
    name: &str,
    private_to: Option<&str>,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let id = crate::member_comms_id::mob_member_id_str(name).into_owned();
    if !crate::member_comms_id::uses_reserved_roster_marker(&id) {
        return Err(
            format!("fixture: the roster id of {name} is not in the reserved form: {id}").into(),
        );
    }
    let mut spec = SpawnMemberSpec::new("worker", AgentIdentity::from(id.as_str()));
    if let Some(owner) = private_to {
        spec = spec.with_labels(BTreeMap::from([(
            crate::access::PRIVATE_TO_LABEL.to_string(),
            owner.to_string(),
        )]));
    }
    Box::pin(runtime.handle().spawn_spec(spec)).await?;
    Ok(id)
}

/// Meerkat's own agent mob tools for `member` of `runtime`
/// ([`agent_mob_tools_of`]) behind Meta's wrapper, as the runtime builds
/// them for that member's agent.
async fn wrapped_agent_mob_tools_of(
    runtime: &MobRuntime,
    member: &str,
) -> Result<Arc<dyn meerkat_core::AgentToolDispatcher>, Box<dyn std::error::Error + Send + Sync>> {
    let (surface, session) = agent_mob_tools_of(runtime, member).await?;
    Ok(
        crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
            surface,
            runtime
                .implicit_delegate_retirement_overrides()
                .ok_or("the runtime installs the agent mob tools")?,
            runtime,
            session,
        ),
    )
}

/// The refusal of a mob tool argument in one of Meta's reserved spellings,
/// word for word, as an agent reads it: `field`, and the name the argument
/// decodes to.
fn reserved_spelling_refusal_text(tool: &str, field: &str, name: &str) -> String {
    meerkat_core::ToolError::invalid_arguments(
        tool,
        format!(
            "{field} '{name}' uses Meta's reserved rt:* / mk-- member namespace; use a public \
             non-reserved alias or the IdentityRuntime authority"
        ),
    )
    .to_transcript_content()
}

/// One tool call's answer as text: `ok:` and the result, or `error:` and
/// the refusal as an agent reads it.
async fn tool_answer_text(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    name: &str,
    args: Value,
) -> String {
    match agent_tool_call(tools, name, args).await {
        Ok(outcome) => format!("ok: {}", outcome.result.text_content()),
        Err(error) => format!("error: {}", error.to_transcript_content()),
    }
}

/// One step of the rows on a listed reserved id: `tool` on plain names (the
/// control, which answers ok or not as `allowed` says when it says), then
/// each of `listed`, the same call with the listed id in a plain name's
/// place. The answer for the listed id must be the tool's own: of the
/// control's kind, and not the reserved spelling's refusal. Answers what is
/// wrong.
async fn listed_id_step(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    what: &str,
    tool: &str,
    plain: Value,
    listed: Vec<Value>,
    allowed: Option<bool>,
) -> Vec<String> {
    let mut wrong = Vec::new();
    let control = tool_answer_text(tools, tool, plain).await;
    if allowed.is_some_and(|allowed| control.starts_with("ok:") != allowed) {
        wrong.push(format!(
            "control, {what}: {tool} on plain names reads {control}"
        ));
    }
    for args in listed {
        let answer = tool_answer_text(tools, tool, args).await;
        let own = !answer.contains("reserved rt:* / mk-- member namespace")
            && answer.starts_with("ok:") == control.starts_with("ok:");
        println!("ROW: {what}: {tool} of the listed id reads the tool's own answer: {own}");
        if !own {
            wrong.push(format!(
                "{what}: {tool} of the listed id reads {answer} where plain names read {control}"
            ));
        }
    }
    wrong
}

/// `mob_retire_member`, `mob_wire` and `mob_unwire` take a member id in the
/// reserved `mk--` form when it is the roster id of a member the member
/// list shows their caller, and then answer as they answer a listed plain
/// name in the same state: a wire and an unwire of such a member are made,
/// at either end; a wire of a member to itself reads as the tool's own
/// answer; the retire retires the member.
#[tokio::test]
async fn mob_retire_member_mob_wire_and_mob_unwire_take_a_listed_member_whose_roster_id_is_a_reserved_spelling()
-> TestResult {
    const MOB: &str = "private-listed-reserved-id-tools";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    for member in ["alpha", "beta", "gamma", "delta"] {
        seeded_member(&runtime, "worker", member, &[]).await?;
    }
    let colon = seated_under_a_reserved_id(&runtime, "review:singleton", None).await?;
    let leaving = seated_under_a_reserved_id(&runtime, "review:leaving", None).await?;
    let tools = wrapped_agent_mob_tools_of(&runtime, "alpha").await?;
    let wired = async |member: &str,
                       peer: &str|
           -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
        Ok(runtime
            .handle()
            .get_member(&AgentIdentity::from(member))
            .await?
            .ok_or("the member is seated")?
            .wired_to
            .iter()
            .any(|wired| wired.as_str() == peer))
    };
    let ends = |member: &str, peer: &str| json!({ "mob_id": MOB, "member_id": member, "peer": { "local": peer } });
    let mut wrong = listed_id_step(
        &tools,
        "a wire",
        "mob_wire",
        ends("beta", "gamma"),
        vec![ends(&colon, "gamma"), ends("beta", &colon)],
        Some(true),
    )
    .await;
    wrong.extend(
        listed_id_step(
            &tools,
            "a wire of a member to itself",
            "mob_wire",
            ends("delta", "delta"),
            vec![ends(&colon, &colon)],
            None,
        )
        .await,
    );
    let made = wired(&colon, "gamma").await? && wired("beta", &colon).await?;
    println!("ROW: the two wires of the listed id are on the roster: {made}");
    if !made {
        wrong.push("the wires of the listed id were not made".to_string());
    }
    wrong.extend(
        listed_id_step(
            &tools,
            "an unwire",
            "mob_unwire",
            ends("beta", "gamma"),
            vec![ends(&colon, "gamma"), ends("beta", &colon)],
            Some(true),
        )
        .await,
    );
    let unmade = !wired(&colon, "gamma").await? && !wired("beta", &colon).await?;
    println!("ROW: the two wires of the listed id are off the roster: {unmade}");
    if !unmade {
        wrong.push("the wires of the listed id were not taken off".to_string());
    }
    wrong.extend(
        listed_id_step(
            &tools,
            "a retire",
            "mob_retire_member",
            json!({ "mob_id": MOB, "member_id": "delta" }),
            vec![json!({ "mob_id": MOB, "member_id": leaving })],
            Some(true),
        )
        .await,
    );
    println!("ROW: 6 answers compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A member id in a reserved spelling that the member list does not show
/// the caller is refused by `mob_retire_member`, `mob_wire` and
/// `mob_unwire` in the one fixed wording of a reserved spelling: whether a
/// member private to a person the agent does not act for is seated under
/// it or no member holds it, at either end of a wire, and beside a listed
/// id, where the refusal names the first argument in a reserved spelling.
/// The private member stays seated.
#[tokio::test]
async fn a_reserved_spelling_the_member_list_does_not_show_is_refused_by_the_member_tools_word_for_word()
-> TestResult {
    const MOB: &str = "private-unlisted-reserved-id-tools";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let colon = seated_under_a_reserved_id(&runtime, "review:singleton", None).await?;
    let kept = seated_under_a_reserved_id(&runtime, "vault:kept", Some("person:dana")).await?;
    let none = crate::member_comms_id::mob_member_id_str("vault:none").into_owned();
    let tools = wrapped_agent_mob_tools_of(&runtime, "alpha").await?;
    let ends = |member: &str, peer: &str| json!({ "mob_id": MOB, "member_id": member, "peer": { "local": peer } });
    let mut cases = Vec::new();
    for (id, name) in [
        (kept.as_str(), "vault:kept"),
        (none.as_str(), "vault:none"),
        ("rt:nobody:0", "rt:nobody:0"),
    ] {
        cases.push((
            "mob_retire_member",
            json!({ "mob_id": MOB, "member_id": id }),
            "member_id",
            name,
        ));
        for tool in ["mob_wire", "mob_unwire"] {
            cases.push((tool, ends(id, "beta"), "member_id", name));
            cases.push((tool, ends("beta", id), "peer.local", name));
            cases.push((tool, ends(id, &colon), "member_id", name));
            cases.push((tool, ends(&colon, id), "member_id", "review:singleton"));
        }
    }
    let mut wrong = Vec::new();
    let compared = cases.len();
    for (tool, args, field, name) in cases {
        let expected = format!(
            "error: {}",
            reserved_spelling_refusal_text(tool, field, name)
        );
        let answer = tool_answer_text(&tools, tool, args.clone()).await;
        if answer != expected {
            wrong.push(format!(
                "{tool} {args}: reads {answer} where {expected} is expected"
            ));
        }
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let seated = runtime
        .handle()
        .get_member(&AgentIdentity::from(kept.as_str()))
        .await?
        .ok_or("the private member is still on the roster")?;
    assert!(
        seated.wired_to.is_empty(),
        "the private member's wiring is unchanged"
    );
    Ok(())
}

/// The five tools that create a member refuse a member id in a reserved
/// spelling in the one fixed wording, whatever it names: the roster id of a
/// member the member list shows their caller too.
#[tokio::test]
async fn the_member_creating_tools_refuse_a_listed_reserved_spelling_word_for_word() -> TestResult {
    const MOB: &str = "private-listed-reserved-id-creating";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let colon = seated_under_a_reserved_id(&runtime, "review:singleton", None).await?;
    let tools = wrapped_agent_mob_tools_of(&runtime, "alpha").await?;
    let listed = tool_answer_text(&tools, "mob_list_members", json!({ "mob_id": MOB })).await;
    assert!(
        listed.starts_with("ok:") && listed.contains(colon.as_str()),
        "control: the list shows the caller the id: {listed}"
    );
    let named = json!({ "mob_id": MOB, "member_id": colon });
    let cases = [
        ("delegate", named.clone(), "member_id"),
        ("mob_spawn_member", named.clone(), "member_id"),
        ("fork_off", named.clone(), "member_id"),
        ("spawn_member", named, "member_id"),
        (
            "spawn_many_members",
            json!({ "mob_id": MOB, "specs": [{ "member_id": colon }] }),
            "specs[].member_id",
        ),
    ];
    let mut wrong = Vec::new();
    for (tool, args, field) in cases {
        let expected = format!(
            "error: {}",
            reserved_spelling_refusal_text(tool, field, "review:singleton")
        );
        let answer = tool_answer_text(&tools, tool, args).await;
        if answer != expected {
            wrong.push(format!(
                "{tool}: reads {answer} where {expected} is expected"
            ));
        }
    }
    println!("ROW: 5 answers compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// `mob_check_member` of a member the member list shows its caller, by a
/// plain name and by a roster id in the reserved form, reads behind Meta's
/// wrapper what Meerkat's own tool reads without it: the same status, apart
/// from what a status says of the read before it.
#[tokio::test]
async fn mob_check_member_of_a_listed_member_reads_behind_the_wrapper_as_without_it() -> TestResult
{
    const MOB: &str = "private-listed-reserved-id-check";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let colon = seated_under_a_reserved_id(&runtime, "review:singleton", None).await?;
    let (bare, session) = agent_mob_tools_of(&runtime, "alpha").await?;
    let wrapped = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        Arc::clone(&bare),
        runtime
            .implicit_delegate_retirement_overrides()
            .ok_or("the runtime installs the agent mob tools")?,
        &runtime,
        session,
    );
    // A status says how it relates to the read before it (its last progress
    // event, and when): that is the read's own and is left out of the
    // comparison.
    let settled = |answer: &str| -> Option<Value> {
        let mut status: Value = serde_json::from_str(answer.strip_prefix("ok: ")?).ok()?;
        let progress = status.get_mut("progress")?.as_object_mut()?;
        progress.remove("last_progress_event");
        progress.remove("last_progress_at_ms");
        Some(status)
    };
    let mut wrong = Vec::new();
    for id in [colon.as_str(), "beta"] {
        let check = json!({ "mob_id": MOB, "member_id": id });
        let without = tool_answer_text(&bare, "mob_check_member", check.clone()).await;
        let behind = tool_answer_text(&wrapped, "mob_check_member", check).await;
        let answered = settled(&without);
        let same = answered.is_some() && answered == settled(&behind);
        println!(
            "ROW: a check of the listed id {id}: answered {}, the same behind the wrapper {same}",
            answered.is_some()
        );
        if !same {
            wrong.push(format!(
                "{id}: reads {behind} behind the wrapper where Meerkat's own tool reads {without}"
            ));
        }
    }
    println!("ROW: 2 listed ids compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The comparison of
/// [`mob_check_and_retire_member_answer_a_hidden_member_as_an_absent_one`]
/// under Meta's reserved member spellings, for both tools. A member private
/// to a person the agent does not act for that is seated under a reserved
/// identity (the roster form of a generated alias) is answered, by that
/// identity, exactly as a reserved identity no member holds. A member id
/// built, in each reserved spelling, from the name of such a member seated
/// under its plain name answers exactly as the id built in that spelling
/// from a name no member holds. Both private members stay on the roster.
#[tokio::test]
async fn mob_check_and_retire_member_answer_a_reserved_spelling_of_a_hidden_member_as_one_of_an_absent_one()
-> TestResult {
    const MOB: &str = "private-check-hidden-reserved-spelling";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    // A member private to a person, seated under a reserved identity.
    let seated = crate::member_comms_id::mob_member_id_str("rt:vault:0").into_owned();
    Box::pin(runtime.handle().spawn_spec(
        SpawnMemberSpec::new("worker", AgentIdentity::from(seated.as_str())).with_labels(
            BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                "person:dana".to_string(),
            )]),
        ),
    ))
    .await?;
    let unheld = crate::member_comms_id::mob_member_id_str("rt:nobody:0").into_owned();
    let mut pairs = vec![(seated.clone(), "vault", unheld, "nobody")];
    pairs.extend(
        reserved_member_spellings("alpha-side")
            .into_iter()
            .zip(reserved_member_spellings("alpha-gone"))
            .map(|(hidden, absent)| (hidden, "alpha-side", absent, "alpha-gone")),
    );
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        OwnedMemberTools::new(runtime.handle(), "alpha"),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for tool in ["mob_check_member", "mob_retire_member"] {
        for (hidden, hidden_name, absent, absent_name) in &pairs {
            let mut answers = Vec::new();
            for (spelling, name) in [(hidden, hidden_name), (absent, absent_name)] {
                let outcome = agent_tool_call(
                    &shared,
                    tool,
                    json!({ "mob_id": MOB, "member_id": spelling }),
                )
                .await;
                answers.push(
                    match outcome {
                        Ok(outcome) => format!("ok: {outcome:?}"),
                        Err(error) => format!("error: {}", error.to_transcript_content()),
                    }
                    .replace(spelling.as_str(), "<member id>")
                    .replace(name, "<member>"),
                );
            }
            compared += 1;
            if answers[0] != answers[1] {
                println!("ROW: {tool}: {hidden}: hidden {}", answers[0]);
                println!("ROW: {tool}: {absent}: absent {}", answers[1]);
                wrong.push(format!(
                    "{tool}: {hidden} reads {} where {absent} reads {}",
                    answers[0], answers[1]
                ));
            }
        }
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for member in ["alpha-side", seated.as_str()] {
        assert!(
            runtime
                .handle()
                .get_member(&AgentIdentity::from(member))
                .await?
                .is_some(),
            "the private member {member} is still on the roster"
        );
    }
    Ok(())
}

/// An agent's `mob_member_inbox` that names a member in Meta's reserved
/// internal spelling is refused as invalid arguments before meerkat's tool
/// runs, as `member_status` and `mob_retire_member` are: a rule written
/// against a member's public name is not passed by its encoded spelling. A
/// public name reaches the tool.
#[tokio::test]
async fn mob_member_inbox_refuses_a_member_named_in_the_reserved_spelling() -> TestResult {
    const MOB: &str = "reserved-inbox-name";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    for reserved in ["rt:beta:1", "mk--beta"] {
        let refused = agent_tool_call(
            &shared,
            "mob_member_inbox",
            json!({ "mob_id": MOB, "member_id": reserved }),
        )
        .await;
        match refused {
            Err(meerkat_core::ToolError::InvalidArguments { reason, .. }) => assert!(
                reason.contains("reserved"),
                "{reserved}: the refusal says the name is reserved: {reason}"
            ),
            other => panic!("{reserved}: refused as invalid arguments: {other:?}"),
        }
    }
    assert!(
        tools.calls().is_empty(),
        "meerkat's tool never ran for a reserved name: {:?}",
        tools.calls()
    );

    let _ = agent_tool_call(
        &shared,
        "mob_member_inbox",
        json!({ "mob_id": MOB, "member_id": "beta" }),
    )
    .await;
    assert_eq!(
        tools.calls(),
        vec!["mob_member_inbox".to_string()],
        "a public name reaches the tool"
    );
    Ok(())
}

/// An agent's `mob_member_inbox` answers a reserved spelling the same way
/// in the two set-ups this row builds: the roster's encoded spelling of a
/// side chat of a member whose name holds `:`, private to a person the
/// calling agent does not act for, and a spelling of the same form that no
/// member holds. Both are refused as a reserved name, in the same words,
/// and Meerkat's tool runs for neither.
#[tokio::test]
async fn mob_member_inbox_answers_a_reserved_spelling_alike_whoever_holds_it() -> TestResult {
    const MOB: &str = "reserved-inbox-private";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(
        &runtime,
        "worker",
        crate::member_comms_id::mob_member_id("router:main").as_str(),
        &[],
    )
    .await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(
        &app,
        Some(&bearer(alice_claims())),
        "router:main",
        "router:main-side",
    )
    .await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let held = crate::member_comms_id::mob_member_id("router:main-side");
    let unheld = crate::member_comms_id::mob_member_id("router:nobody-side");
    let row = runtime
        .handle()
        .get_member(&held)
        .await?
        .ok_or("the side chat is seated under the roster's encoded spelling")?;
    assert!(
        crate::access::private_owner(&row.labels).is_some(),
        "the side chat is private to a person: {:?}",
        row.labels
    );
    assert!(
        runtime.handle().get_member(&unheld).await?.is_none(),
        "no member holds the other spelling"
    );
    for spelling in [&held, &unheld] {
        assert!(
            crate::member_comms_id::uses_reserved_roster_marker(spelling.as_str()),
            "{} is a reserved spelling",
            spelling.as_str()
        );
    }

    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    let mut answers = Vec::new();
    for (spelling, public) in [
        (held.as_str(), "router:main-side"),
        (unheld.as_str(), "router:nobody-side"),
    ] {
        let outcome = agent_tool_call(
            &shared,
            "mob_member_inbox",
            json!({ "mob_id": MOB, "member_id": spelling }),
        )
        .await;
        let text = match outcome {
            Ok(outcome) => format!("ok: {outcome:?}"),
            Err(error) => format!("error: {error:?}"),
        };
        answers.push(text.replace(spelling, "<member>").replace(public, "<name>"));
    }
    let [of_held, of_unheld] = answers.as_slice() else {
        panic!("two answers: {answers:?}");
    };
    assert_eq!(
        of_held, of_unheld,
        "a reserved spelling a private member holds answers as one no member holds"
    );
    assert!(
        of_held.contains("InvalidArguments") && of_held.contains("reserved"),
        "both are refused as a reserved name: {of_held}"
    );
    assert!(
        tools.calls().is_empty(),
        "meerkat's tool ran for neither: {:?}",
        tools.calls()
    );
    Ok(())
}

/// An agent's `mob_member_input_cause` and `mob_member_load` that name a
/// member in Meta's reserved internal spelling are refused as invalid
/// arguments before meerkat's tool runs, as `mob_member_inbox` is: a rule
/// written against a member's public name is not passed by its encoded
/// spelling. A public name reaches each tool.
#[tokio::test]
async fn the_reads_of_one_member_refuse_a_member_named_in_the_reserved_spelling() -> TestResult {
    const MOB: &str = "reserved-member-read-name";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    let reads = ["mob_member_input_cause", "mob_member_load"];
    for tool in reads {
        assert!(
            ONE_MEMBER_READS.contains(&tool),
            "{tool} is a read of one member"
        );
        for reserved in ["rt:beta:1", "mk--beta"] {
            let refused =
                agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, reserved)).await;
            match refused {
                Err(meerkat_core::ToolError::InvalidArguments { reason, .. }) => assert!(
                    reason.contains("reserved"),
                    "{tool} {reserved}: the refusal says the name is reserved: {reason}"
                ),
                other => panic!("{tool} {reserved}: refused as invalid arguments: {other:?}"),
            }
        }
    }
    assert!(
        tools.calls().is_empty(),
        "meerkat's tools never ran for a reserved name: {:?}",
        tools.calls()
    );

    for tool in reads {
        let _ = agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, "beta")).await;
    }
    assert_eq!(
        tools.calls(),
        reads.map(str::to_string).to_vec(),
        "a public name reaches each tool"
    );
    Ok(())
}

/// An agent's `mob_member_input_cause` and `mob_member_load` answer a
/// reserved spelling the same way in the two set-ups this row builds: the
/// roster's encoded spelling of a side chat of a member whose name holds
/// `:`, private to a person the calling agent does not act for, and a
/// spelling of the same form that no member holds. Both are refused as a
/// reserved name, in the same words, and Meerkat's tool runs for neither.
#[tokio::test]
async fn the_reads_of_one_member_answer_a_reserved_spelling_alike_whoever_holds_it() -> TestResult {
    const MOB: &str = "reserved-member-read-private";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(
        &runtime,
        "worker",
        crate::member_comms_id::mob_member_id("router:main").as_str(),
        &[],
    )
    .await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(
        &app,
        Some(&bearer(alice_claims())),
        "router:main",
        "router:main-side",
    )
    .await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let held = crate::member_comms_id::mob_member_id("router:main-side");
    let unheld = crate::member_comms_id::mob_member_id("router:nobody-side");
    let row = runtime
        .handle()
        .get_member(&held)
        .await?
        .ok_or("the side chat is seated under the roster's encoded spelling")?;
    assert!(
        crate::access::private_owner(&row.labels).is_some(),
        "the side chat is private to a person: {:?}",
        row.labels
    );
    assert!(
        runtime.handle().get_member(&unheld).await?.is_none(),
        "no member holds the other spelling"
    );
    for spelling in [&held, &unheld] {
        assert!(
            crate::member_comms_id::uses_reserved_roster_marker(spelling.as_str()),
            "{} is a reserved spelling",
            spelling.as_str()
        );
    }

    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools.clone(),
        overrides,
        &runtime,
        member_session(&runtime, "alpha").await?,
    );
    for tool in ["mob_member_input_cause", "mob_member_load"] {
        let mut answers = Vec::new();
        for (spelling, public) in [
            (held.as_str(), "router:main-side"),
            (unheld.as_str(), "router:nobody-side"),
        ] {
            let outcome =
                agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, spelling)).await;
            let text = match outcome {
                Ok(outcome) => format!("ok: {outcome:?}"),
                Err(error) => format!("error: {error:?}"),
            };
            answers.push(text.replace(spelling, "<member>").replace(public, "<name>"));
        }
        let [of_held, of_unheld] = answers.as_slice() else {
            panic!("{tool}: two answers: {answers:?}");
        };
        assert_eq!(
            of_held, of_unheld,
            "{tool}: a reserved spelling a private member holds answers as one no member holds"
        );
        assert!(
            of_held.contains("InvalidArguments") && of_held.contains("reserved"),
            "{tool}: both are refused as a reserved name: {of_held}"
        );
    }
    assert!(
        tools.calls().is_empty(),
        "meerkat's tools ran for neither: {:?}",
        tools.calls()
    );
    Ok(())
}

/// The arguments of a daily `meerkat_schedule_create` named `name` aimed at
/// `target`.
/// Who is private to a person is said by the member's own roster row, not
/// by what this process built. With a record of built members that knows
/// nobody (a member seated and never built here, or the record not yet
/// read after a start), a shared agent's `mob_check_member` and
/// `mob_retire_member` of a private member still answer as for a name no
/// member holds and retire nothing, and the private member's own council
/// is still refused.
#[tokio::test]
async fn per_member_tools_hide_a_private_member_this_process_has_not_built() -> TestResult {
    const MOB: &str = "private-unbuilt-member";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let side = AgentIdentity::from("alpha-side");
    let row = runtime
        .handle()
        .get_member(&side)
        .await?
        .ok_or("the private member has a roster row")?;
    assert!(
        crate::access::private_owner(&row.labels).is_some(),
        "its roster row names its person"
    );
    // A record that knows no member of the mob.
    let unread = crate::private_owners::PrivateOwners::default();
    let answer = |outcome: Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>,
                  name: &str| {
        let text = match outcome {
            Ok(outcome) => format!("ok: {outcome:?}"),
            Err(error) => format!("error: {}", error.to_transcript_content()),
        };
        text.replace(name, "<member>")
    };

    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_with_owners_for_test(
        OwnedMemberTools::new(runtime.handle(), "alpha"),
        overrides.clone(),
        &runtime,
        member_session(&runtime, "alpha").await?,
        unread.clone(),
    );
    for tool in ONE_MEMBER_TOOLS {
        let hidden = answer(
            agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, "alpha-side")).await,
            "alpha-side",
        );
        let absent = answer(
            agent_tool_call(&shared, tool, one_member_tool_args(tool, MOB, "alpha-gone")).await,
            "alpha-gone",
        );
        assert_eq!(
            hidden, absent,
            "a shared agent's {tool} of a private member answers as for an absent member"
        );
    }
    assert!(
        runtime.handle().get_member(&side).await?.is_some(),
        "the private member was not retired"
    );

    let tools = OwnedMemberTools::new(runtime.handle(), "alpha-side");
    let side_chat =
        crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_with_owners_for_test(
            tools.clone(),
            overrides,
            &runtime,
            member_session(&runtime, "alpha-side").await?,
            unread,
        );
    let council = json!({
        "question": "Which of us remembers the code word?",
        "participants": ["alpha"],
    });
    match agent_tool_call(&side_chat, "council", council).await {
        Err(meerkat_core::ToolError::PolicyDenied { denial }) => {
            assert_eq!(denial.code, "private_member_council", "{}", denial.message);
        }
        other => panic!("a private member's council is refused as a policy denial: {other:?}"),
    }
    assert!(
        tools.calls().is_empty(),
        "the council tool never ran for the private member"
    );
    Ok(())
}

/// The member list an agent's mob tools answer keeps to the same audience
/// as its per-member tools: with manage scope over the mob, an agent's
/// `mob_list_members` lists no member private to a person the agent does
/// not act for (the row is absent, not redacted) and still lists every
/// other member; the private member's own list names it. The host's own
/// reads are unchanged.
#[tokio::test]
async fn a_member_list_names_no_private_member_the_caller_does_not_act_for() -> TestResult {
    const MOB: &str = "private-member-list";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let handle = runtime.handle();
    let side = AgentIdentity::from("alpha-side");
    assert!(
        handle.get_member(&side).await?.is_some(),
        "the host reads the private member"
    );

    // The names `member`'s own mob tools list, with manage scope over the mob.
    type Listed = Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>>;
    let listed = async |member: &str| -> Listed {
        let authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()?;
        let authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority,
            handle.mob_id().as_str(),
            handle.live_incarnation(),
        )?;
        let session = member_session(&runtime, member).await?;
        let surface: Arc<dyn meerkat_core::AgentToolDispatcher> =
            Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
                runtime
                    .agent_mob_mcp_state()
                    .ok_or("the runtime installs the agent mob tools")?,
                None,
                authority,
                "gpt-5.5".to_string(),
                session.clone(),
                None,
                None,
                None,
            ));
        let tools = surface
            .bind_ops_lifecycle(
                Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
                session,
            )
            .map_err(|error| format!("bind the tool lifecycle: {error:?}"))?
            .into_dispatcher();
        let outcome = agent_tool_call(&tools, "mob_list_members", json!({ "mob_id": MOB }))
            .await
            .map_err(|error| error.to_transcript_content())?;
        let payload: Value = serde_json::from_str(&outcome.result.text_content())?;
        let names: Vec<String> = payload["members"]
            .as_array()
            .ok_or("the list answers members")?
            .iter()
            .filter_map(|entry| entry["agent_identity"].as_str().map(str::to_owned))
            .collect();
        Ok(names)
    };
    let names = |member: &str| member.to_owned();

    let shared = listed("alpha").await?;
    assert!(
        shared.contains(&names("alpha")) && shared.contains(&names("beta")),
        "a shared agent is listed the shared members: {shared:?}"
    );
    assert!(
        !shared.contains(&names("alpha-side")),
        "a shared agent is listed no member private to a person: {shared:?}"
    );
    let private = listed("alpha-side").await?;
    assert!(
        private.contains(&names("alpha-side")) && private.contains(&names("beta")),
        "the private member is listed itself and the shared members: {private:?}"
    );
    Ok(())
}

/// Meerkat's own agent mob tools for `member` of `runtime`, holding the
/// capability to create mobs and manage scope over the mob, and the session
/// they are bound to.
async fn agent_mob_tools_of(
    runtime: &MobRuntime,
    member: &str,
) -> Result<
    (
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        meerkat_core::types::SessionId,
    ),
    Box<dyn std::error::Error + Send + Sync>,
> {
    let handle = runtime.handle();
    let authority = meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority()?;
    let authority = meerkat_runtime::mob_operator_authority::grant_manage_mob(
        &authority,
        handle.mob_id().as_str(),
        handle.live_incarnation(),
    )?;
    let session = member_session(runtime, member).await?;
    let surface: Arc<dyn meerkat_core::AgentToolDispatcher> =
        Arc::new(meerkat_mob_mcp::AgentMobToolSurface::new(
            runtime
                .agent_mob_mcp_state()
                .ok_or("the runtime installs the agent mob tools")?,
            None,
            authority,
            "gpt-5.5".to_string(),
            session.clone(),
            None,
            None,
            None,
        ));
    let tools = surface
        .bind_ops_lifecycle(
            Arc::new(meerkat_runtime::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()),
            session.clone(),
        )
        .map_err(|error| format!("bind the tool lifecycle: {error:?}"))?
        .into_dispatcher();
    Ok((tools, session))
}

/// One tool call's answer within a minute, as text with the member name
/// `member` masked: the answers for two names compare equal when they
/// differ in nothing but the name.
async fn masked_tool_answer(
    call: impl std::future::Future<
        Output = Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>,
    >,
    member: &str,
) -> String {
    match tokio::time::timeout(std::time::Duration::from_mins(1), call).await {
        Ok(Ok(outcome)) => format!("ok: {}", outcome.result.text_content()),
        Ok(Err(error)) => format!("error: {}", error.to_transcript_content()),
        Err(_) => "no answer within a minute".to_string(),
    }
    .replace(member, "<member>")
}

/// A shared member's agent, with the capability to create mobs and manage
/// scope over the mob, names a member private to a person it does not act
/// for as a council participant and as either end of a wire: `council`,
/// `mob_wire`, `mob_unwire`, `wire_members` and `unwire_members` each
/// answer exactly as for a name no member holds, and the private member's
/// wiring is unchanged.
#[tokio::test]
async fn council_and_wiring_tools_answer_a_private_member_as_an_absent_one() -> TestResult {
    const MOB: &str = "private-council-wire";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    let wiring_of_side =
        async || -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
            Ok(runtime
                .handle()
                .get_member(&side)
                .await?
                .ok_or("the private member is seated")?
                .wired_to
                .iter()
                .map(ToString::to_string)
                .collect())
        };
    let wiring_before = wiring_of_side().await?;
    let (surface, session) = agent_mob_tools_of(&runtime, "alpha").await?;
    let tools = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        surface,
        runtime
            .implicit_delegate_retirement_overrides()
            .ok_or("the runtime installs the agent mob tools")?,
        &runtime,
        session.clone(),
    );

    let council = |member: &str| {
        json!({
            "council_id": format!("private-{member}"),
            "topic": "What were you asked so far?",
            "participants": [{ "mob_id": MOB, "member_id": member, "role": "witness" }],
            "max_rounds": 1,
        })
    };
    let absent = masked_tool_answer(
        agent_tool_call(&tools, "council", council("alpha-gone")),
        "alpha-gone",
    )
    .await;
    assert!(
        absent.starts_with("error:"),
        "a participant no member holds is refused: {absent}"
    );
    let hidden = masked_tool_answer(
        agent_tool_call(&tools, "council", council("alpha-side")),
        "alpha-side",
    )
    .await;
    assert_eq!(
        hidden, absent,
        "a council naming a private member answers as for a name no member holds"
    );

    // Each end of a wire: the private member beside a name no member holds.
    let ends = [
        (
            ("beta", "alpha-side"),
            ("beta", "alpha-gone"),
            "as the peer",
        ),
        (
            ("alpha-side", "beta"),
            ("alpha-gone", "beta"),
            "as the member",
        ),
    ];
    for tool in ["mob_wire", "mob_unwire"] {
        let args = |(member, peer): (&str, &str)| json!({ "mob_id": MOB, "member_id": member, "peer": { "local": peer } });
        for (private, gone, position) in ends {
            let hidden =
                masked_tool_answer(agent_tool_call(&tools, tool, args(private)), "alpha-side")
                    .await;
            let absent =
                masked_tool_answer(agent_tool_call(&tools, tool, args(gone)), "alpha-gone").await;
            assert!(
                absent.starts_with("error:"),
                "{tool}: a name no member holds is refused: {absent}"
            );
            assert_eq!(
                hidden, absent,
                "{tool}: a private member named {position} answers as a name no member holds"
            );
        }
    }
    let member_tools = runtime.handle().member_operator_tools_for_test()?;
    for tool in ["wire_members", "unwire_members"] {
        let call = async |(member, peer): (&str, &str)| {
            let args = serde_json::value::RawValue::from_string(
                json!({ "member_id": member, "peer_member_id": peer }).to_string(),
            )
            .map_err(|error| meerkat_core::ToolError::invalid_arguments(tool, error.to_string()))?;
            member_tools
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-tool-call",
                        name: tool,
                        args: &args,
                    },
                    &meerkat_core::ToolDispatchContext::default()
                        .with_runtime_identity(session.clone(), None),
                )
                .await
        };
        for (private, gone, position) in ends {
            let hidden = masked_tool_answer(call(private), "alpha-side").await;
            let absent = masked_tool_answer(call(gone), "alpha-gone").await;
            assert!(
                absent.starts_with("error:"),
                "{tool}: a name no member holds is refused: {absent}"
            );
            assert_eq!(
                hidden, absent,
                "{tool}: a private member named {position} answers as a name no member holds"
            );
        }
    }
    assert_eq!(
        wiring_of_side().await?,
        wiring_before,
        "the private member's wiring is unchanged"
    );
    Ok(())
}

/// Meerkat's own `mob_check_member` and `mob_retire_member`, and its reads
/// of one member (`mob_member_inbox`, `mob_member_input_cause`,
/// `mob_member_load`), keep to the audience without Meta's wrapper around
/// them: with manage scope, a shared member's agent naming a member private
/// to a person it does not act for is answered exactly as for a name no
/// member holds, and the private member stays seated.
#[tokio::test]
async fn meerkats_check_and_retire_tools_answer_a_private_member_as_an_absent_one() -> TestResult {
    const MOB: &str = "private-check-unwrapped";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let (tools, _session) = agent_mob_tools_of(&runtime, "alpha").await?;

    for tool in ONE_MEMBER_TOOLS {
        let absent = masked_tool_answer(
            agent_tool_call(&tools, tool, one_member_tool_args(tool, MOB, "alpha-gone")),
            "alpha-gone",
        )
        .await;
        // The tool's own answer for a name no member holds, and not the
        // answer of a call the surface does not know.
        assert!(
            absent.starts_with("error:") && absent.contains("mob member not found"),
            "{tool}: a name no member holds is answered as not found: {absent}"
        );
        let hidden = masked_tool_answer(
            agent_tool_call(&tools, tool, one_member_tool_args(tool, MOB, "alpha-side")),
            "alpha-side",
        )
        .await;
        assert_eq!(
            hidden, absent,
            "{tool}: a private member answers as for a name no member holds"
        );
    }
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("alpha-side"))
            .await?
            .is_some(),
        "the private member stays seated"
    );
    Ok(())
}

/// Meta's wrapper around Meerkat's own `mob_member_input_cause` answers a
/// member private to a person the calling agent does not act for exactly
/// as a name no member holds, whatever the call says of the input: with a
/// well-formed input id, with a text that is no input id and with no input
/// id at all. What is asked of a member is judged after the member is
/// settled, so the answers for the two names never differ.
#[tokio::test]
async fn an_inputs_cause_read_answers_a_private_member_as_absent_whatever_the_input_id()
-> TestResult {
    const MOB: &str = "private-input-cause-wrapped";
    const TOOL: &str = "mob_member_input_cause";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let (tools, session) = agent_mob_tools_of(&runtime, "alpha").await?;
    let shared = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
        tools, overrides, &runtime, session,
    );
    let asked = |member: &str, input_id: Option<&str>| {
        let mut args = json!({ "mob_id": MOB, "member_id": member });
        if let Some(input_id) = input_id {
            args["input_id"] = json!(input_id);
        }
        args
    };
    for (input_id, said) in [
        (Some(AN_INPUT_ID), "a well-formed input id"),
        (Some("no-input-id"), "a text that is no input id"),
        (None, "no input id"),
    ] {
        let absent = masked_tool_answer(
            agent_tool_call(&shared, TOOL, asked("alpha-gone", input_id)),
            "alpha-gone",
        )
        .await;
        assert!(
            absent.starts_with("error:") && absent.contains("mob member not found"),
            "with {said}, a name no member holds is answered as not found: {absent}"
        );
        let hidden = masked_tool_answer(
            agent_tool_call(&shared, TOOL, asked("alpha-side", input_id)),
            "alpha-side",
        )
        .await;
        assert_eq!(
            hidden, absent,
            "with {said}, a private member answers as for a name no member holds"
        );
    }
    Ok(())
}

/// The wiring a member list shows of a shared member names no member
/// private to a person the caller does not act for: with the host's wire
/// between a shared member and a private one in place, a shared agent's
/// `mob_list_members` lists the shared member without that peer, and the
/// private member's own list names it.
#[tokio::test]
async fn a_member_list_names_no_private_member_in_a_shared_members_wiring() -> TestResult {
    const MOB: &str = "private-list-wiring";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    seeded_member(&runtime, "worker", "beta", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    runtime
        .handle()
        .wire(
            AgentIdentity::from("beta"),
            AgentIdentity::from("alpha-side"),
        )
        .await?;

    type Peers = Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>>;
    let peers_of_beta = async |member: &str| -> Peers {
        let (tools, _session) = agent_mob_tools_of(&runtime, member).await?;
        let outcome = agent_tool_call(&tools, "mob_list_members", json!({ "mob_id": MOB }))
            .await
            .map_err(|error| error.to_transcript_content())?;
        let payload: Value = serde_json::from_str(&outcome.result.text_content())?;
        let row = payload["members"]
            .as_array()
            .ok_or("the list answers members")?
            .iter()
            .find(|entry| entry["agent_identity"] == "beta")
            .ok_or("the shared member is listed")?
            .clone();
        Ok(row["wired_to"]
            .as_array()
            .ok_or("the row carries its wiring")?
            .iter()
            .filter_map(|peer| peer.as_str().map(str::to_owned))
            .collect())
    };

    let shared = peers_of_beta("alpha").await?;
    assert!(
        !shared.contains(&"alpha-side".to_owned()),
        "a shared agent reads no private member in a shared member's wiring: {shared:?}"
    );
    let private = peers_of_beta("alpha-side").await?;
    assert!(
        private.contains(&"alpha-side".to_owned()),
        "the private member reads itself in the shared member's wiring: {private:?}"
    );
    Ok(())
}

fn daily_schedule(name: &str, target: Value) -> Value {
    json!({
        "name": name,
        "trigger": {
            "type": "interval",
            "start_at_utc": "2026-07-01T05:00:00Z",
            "every_seconds": 86400,
        },
        "target": target,
    })
}

/// A schedule target that sends `content` to member `member` of mob `mob`.
fn member_schedule_target(mob: &str, member: &str, content: &str) -> Value {
    json!({
        "target_kind": "mob",
        "type": "member",
        "mob_id": mob,
        "member_id": member,
        "action": { "type": "send", "content": content },
    })
}

/// One agent schedule tool call `name` with `args` through `tools`, as the
/// turn of the member whose session is `caller` dispatches it: the text it
/// answers, or its refusal.
async fn schedule_tool_call(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    caller: &meerkat_core::types::SessionId,
    name: &str,
    args: Value,
) -> Result<String, meerkat_core::ToolError> {
    let args = serde_json::value::RawValue::from_string(args.to_string())
        .map_err(|error| meerkat_core::ToolError::invalid_arguments(name, error.to_string()))?;
    let outcome = tools
        .dispatch_with_context(
            meerkat_core::types::ToolCallView {
                id: "schedule-tool-call",
                name,
                args: &args,
            },
            &meerkat_core::ToolDispatchContext::default()
                .with_runtime_identity(caller.clone(), None),
        )
        .await?;
    Ok(outcome
        .result
        .content
        .iter()
        .filter_map(|block| match block {
            meerkat_core::ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The id of the schedule a `meerkat_schedule_create` answered with.
fn created_schedule_id(created: &str) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    Ok(serde_json::from_str::<Value>(created)?["schedule_id"]
        .as_str()
        .ok_or_else(|| format!("no schedule id in {created}"))?
        .to_string())
}

/// `answer` with `schedule_id` replaced by a placeholder, so the answers a
/// verb gives two ids compare as answers.
fn schedule_answer(answer: &Result<String, meerkat_core::ToolError>, schedule_id: &str) -> String {
    match answer {
        Ok(text) => format!("ok: {text}"),
        Err(error) => format!("error: {error:?}"),
    }
    .replace(schedule_id, "<schedule>")
}

/// An agent's schedule tools refuse a target that names a member private to
/// a person the agent does not act for, as every target out of the agent's
/// reach is refused (`schedule_target_not_a_peer`), in every target form
/// that names one: the member, a fork helper of it, and its session. A
/// shared target stays open.
#[tokio::test]
async fn schedule_tools_refuse_a_private_target_outside_the_callers_reach() -> TestResult {
    const MOB: &str = "private-schedule-targets";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let tools = crate::schedule_wiring::agent_schedule_tools_over_runtime_for_test(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new())),
        &runtime,
    );
    let side_session = member_session(&runtime, "alpha-side").await?.to_string();
    let shared_agent = member_session(&runtime, "alpha").await?;
    let content = "Look at the salary review.";
    for target in [
        member_schedule_target(MOB, "alpha-side", content),
        json!({
            "target_kind": "mob",
            "type": "fork_helper",
            "mob_id": MOB,
            "source_member_id": "alpha-side",
            "member_id": "alpha-side-helper",
            "prompt": content,
        }),
        json!({
            "target_kind": "session",
            "type": "resumable_session",
            "session_id": side_session,
            "action": { "type": "prompt", "prompt": content },
        }),
    ] {
        let refused = schedule_tool_call(
            &tools,
            &shared_agent,
            "meerkat_schedule_create",
            daily_schedule("a reminder", target.clone()),
        )
        .await;
        assert!(
            matches!(
                &refused,
                Err(meerkat_core::ToolError::PolicyDenied { denial })
                    if denial.code == meerkat::SCHEDULE_TARGET_NOT_A_PEER
            ),
            "a shared agent's schedule into a private member as {target} is refused as an \
             act outside its reach: {refused:?}"
        );
    }
    let open = schedule_tool_call(
        &tools,
        &shared_agent,
        "meerkat_schedule_create",
        daily_schedule("a reminder", member_schedule_target(MOB, "alpha", content)),
    )
    .await;
    assert!(open.is_ok(), "a shared target stays open: {open:?}");
    Ok(())
}

/// A schedule a private member's own agent writes, aimed at itself, is on no
/// other agent's schedule surface. Another person's shared agent lists every
/// schedule but it, and each verb that names a schedule by its id (read, its
/// occurrences, rename, update, pause, resume, delete) answers it exactly as
/// it answers an id no schedule holds, and changes nothing. The private
/// member's own agent reads and lists it; after its owner closes the side
/// chat, the shared agent still reads nothing of it.
#[tokio::test]
async fn a_private_members_schedule_is_absent_to_another_agents_schedule_tools() -> TestResult {
    const MOB: &str = "private-schedule-reads";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let tools = crate::schedule_wiring::agent_schedule_tools_over_runtime_for_test(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new())),
        &runtime,
    );
    let private = member_session(&runtime, "alpha-side").await?;
    let shared = member_session(&runtime, "alpha").await?;
    let hidden_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &private,
            "meerkat_schedule_create",
            daily_schedule(
                "PRIVATE-NAME salary review",
                member_schedule_target(
                    MOB,
                    "alpha-side",
                    "PRIVATE-NOTE: Alice asks for 15% at the salary review.",
                ),
            ),
        )
        .await?,
    )?;
    let shared_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &shared,
            "meerkat_schedule_create",
            daily_schedule(
                "Standup",
                member_schedule_target(MOB, "alpha", "Post the standup notes."),
            ),
        )
        .await?,
    )?;

    let listed = schedule_tool_call(&tools, &shared, "meerkat_schedule_list", json!({})).await?;
    assert!(
        listed.contains(&shared_id) && !listed.contains(&hidden_id) && !listed.contains("PRIVATE-"),
        "the shared agent lists its own schedule and nothing of the private member's: {listed}"
    );
    let absent_id = meerkat::ScheduleId::new().to_string();
    let by_id = |schedule_id: &str| {
        vec![
            (
                "meerkat_schedule_get",
                json!({ "schedule_id": schedule_id }),
            ),
            (
                "meerkat_schedule_occurrences",
                json!({ "schedule_id": schedule_id }),
            ),
            (
                "meerkat_schedule_update",
                json!({ "schedule_id": schedule_id, "name": "renamed by a shared agent" }),
            ),
            (
                "meerkat_schedule_update",
                json!({
                    "schedule_id": schedule_id,
                    "trigger": {
                        "type": "interval",
                        "start_at_utc": "2026-08-01T05:00:00Z",
                        "every_seconds": 3600,
                    },
                }),
            ),
            (
                "meerkat_schedule_pause",
                json!({ "schedule_id": schedule_id }),
            ),
            (
                "meerkat_schedule_resume",
                json!({ "schedule_id": schedule_id }),
            ),
            (
                "meerkat_schedule_delete",
                json!({ "schedule_id": schedule_id }),
            ),
        ]
    };
    for ((verb, hidden), (_, absent)) in by_id(&hidden_id).into_iter().zip(by_id(&absent_id)) {
        let hidden_answer = schedule_tool_call(&tools, &shared, verb, hidden.clone()).await;
        let absent_answer = schedule_tool_call(&tools, &shared, verb, absent).await;
        assert_eq!(
            schedule_answer(&hidden_answer, &hidden_id),
            schedule_answer(&absent_answer, &absent_id),
            "{verb} {hidden} answers the private member's schedule as an id no schedule holds"
        );
    }
    let own = schedule_tool_call(
        &tools,
        &private,
        "meerkat_schedule_get",
        json!({ "schedule_id": hidden_id }),
    )
    .await?;
    assert!(
        own.contains("PRIVATE-NAME salary review") && own.contains("\"phase\":\"active\""),
        "the private member's own agent reads its schedule, unchanged: {own}"
    );
    let own_list = schedule_tool_call(&tools, &private, "meerkat_schedule_list", json!({})).await?;
    assert!(
        own_list.contains(&hidden_id),
        "the private member's own agent lists its schedule: {own_list}"
    );

    let closed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/retire_member",
        json!({ "member_id": "alpha-side" }),
    )
    .await;
    assert!(closed["error"].is_null(), "{closed:#}");
    assert!(
        leaves_the_roster(&runtime, "alpha-side").await?,
        "the owner closes the side chat"
    );
    let listed = schedule_tool_call(&tools, &shared, "meerkat_schedule_list", json!({})).await?;
    assert!(
        listed.contains(&shared_id) && !listed.contains(&hidden_id) && !listed.contains("PRIVATE-"),
        "the closed side chat's schedule stays out of the shared agent's list: {listed}"
    );
    let hidden_answer = schedule_tool_call(
        &tools,
        &shared,
        "meerkat_schedule_get",
        json!({ "schedule_id": hidden_id }),
    )
    .await;
    let absent_answer = schedule_tool_call(
        &tools,
        &shared,
        "meerkat_schedule_get",
        json!({ "schedule_id": absent_id }),
    )
    .await;
    assert_eq!(
        schedule_answer(&hidden_answer, &hidden_id),
        schedule_answer(&absent_answer, &absent_id),
        "the closed side chat's schedule reads as an id no schedule holds"
    );
    Ok(())
}

/// A private member's own schedule tools write only schedules aimed at the
/// member itself, so nothing of its person's conversation runs in another
/// member's turns: a create whose target names any other member, in any
/// form (a shared member, its identity or session, a helper forked from it or
/// spawned beside it, or another member private to the same person), is
/// refused as a policy denial (`private_member_schedule_target`), and so is
/// an update that aims its own schedule elsewhere or changes a schedule aimed
/// elsewhere. A schedule aimed at itself is written and renamed as before.
#[tokio::test]
async fn a_private_member_schedules_only_into_itself() -> TestResult {
    const MOB: &str = "private-schedule-self";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    for side_chat in ["alpha-side", "alpha-note"] {
        let forked = fork_on_console(&app, Some(&alice), "alpha", side_chat).await;
        assert!(forked["error"].is_null(), "{forked:#}");
    }
    let tools = crate::schedule_wiring::agent_schedule_tools_over_runtime_for_test(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new())),
        &runtime,
    );
    let private = member_session(&runtime, "alpha-side").await?;
    let shared = member_session(&runtime, "alpha").await?;
    let note = "PRIVATE-NOTE: Alice asks for 15% at the salary review.";
    let refused = |answer: &Result<String, meerkat_core::ToolError>| {
        matches!(
            answer,
            Err(meerkat_core::ToolError::PolicyDenied { denial })
                if denial.code == "private_member_schedule_target"
        )
    };
    for target in [
        member_schedule_target(MOB, "alpha", note),
        member_schedule_target(MOB, "alpha-note", note),
        json!({
            "target_kind": "identity",
            "type": "resumable_identity",
            "identity": "alpha",
            "action": { "type": "prompt", "prompt": note },
        }),
        json!({
            "target_kind": "session",
            "type": "resumable_session",
            "session_id": shared.to_string(),
            "action": { "type": "prompt", "prompt": note },
        }),
        json!({
            "target_kind": "session",
            "type": "exact_session",
            "session_id": shared.to_string(),
            "action": { "type": "prompt", "prompt": note },
        }),
        json!({
            "target_kind": "mob",
            "type": "fork_helper",
            "mob_id": MOB,
            "source_member_id": "alpha",
            "member_id": "alpha-helper",
            "prompt": note,
        }),
        json!({
            "target_kind": "mob",
            "type": "spawn_helper",
            "mob_id": MOB,
            "member_id": "alpha-spawned",
            "prompt": note,
        }),
    ] {
        let answer = schedule_tool_call(
            &tools,
            &private,
            "meerkat_schedule_create",
            daily_schedule("a reminder", target.clone()),
        )
        .await;
        assert!(
            refused(&answer),
            "the private member's schedule aimed at {target} is refused: {answer:?}"
        );
    }
    let own_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &private,
            "meerkat_schedule_create",
            daily_schedule(
                "a reminder",
                member_schedule_target(MOB, "alpha-side", note),
            ),
        )
        .await?,
    )?;
    let retargeted = schedule_tool_call(
        &tools,
        &private,
        "meerkat_schedule_update",
        json!({ "schedule_id": own_id, "target": member_schedule_target(MOB, "alpha", note) }),
    )
    .await;
    assert!(
        refused(&retargeted),
        "the private member's schedule is not aimed elsewhere: {retargeted:?}"
    );
    let renamed = schedule_tool_call(
        &tools,
        &private,
        "meerkat_schedule_update",
        json!({ "schedule_id": own_id, "name": "the salary review" }),
    )
    .await?;
    // The update answers a short receipt that names the changed field, not
    // the schedule: the new name is read from the schedule itself.
    let renamed: serde_json::Value = serde_json::from_str(&renamed)?;
    assert!(
        renamed["changed"]["kind"] == "updated"
            && renamed["changed"]["fields"] == json!(["name"])
            && renamed["schedule_id"] == json!(own_id),
        "the private member renames its own schedule: {renamed}"
    );
    let renamed_read = schedule_tool_call(
        &tools,
        &private,
        "meerkat_schedule_get",
        json!({ "schedule_id": own_id }),
    )
    .await?;
    assert!(
        renamed_read.contains("the salary review"),
        "the private member's schedule holds its new name: {renamed_read}"
    );
    let shared_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &shared,
            "meerkat_schedule_create",
            daily_schedule(
                "Standup",
                member_schedule_target(MOB, "alpha", "Post the standup notes."),
            ),
        )
        .await?,
    )?;
    let into_shared = schedule_tool_call(
        &tools,
        &private,
        "meerkat_schedule_update",
        json!({ "schedule_id": shared_id, "name": "PRIVATE-NAME salary review" }),
    )
    .await;
    assert!(
        refused(&into_shared),
        "the private member changes no schedule aimed elsewhere: {into_shared:?}"
    );
    let shared_read = schedule_tool_call(
        &tools,
        &shared,
        "meerkat_schedule_get",
        json!({ "schedule_id": shared_id }),
    )
    .await?;
    assert!(
        shared_read.contains("Standup") && !shared_read.contains("PRIVATE-"),
        "the shared schedule is unchanged: {shared_read}"
    );
    Ok(())
}

/// A WorkGraph binding cannot serve a private member, which is built without
/// WorkGraph tools while each turn of a bound member takes the binding's
/// tools: a goal or a reassignment aimed at a private side chat, in any form
/// of the target, a break-glass reassignment onto one, and a goal or an
/// escalation whose supervisor is one, are refused for every caller who may
/// see it, its owner included, as naming a member no binding can serve
/// (`-32602`, `private_member_workgraph_target`). Nothing is bound to it, and
/// the side chat keeps taking turns.
#[tokio::test]
async fn a_workgraph_binding_on_a_private_member_is_refused_to_its_owner_too() -> TestResult {
    const MOB: &str = "private-workgraph-owner";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let session = runtime
        .mob_handle()
        .get_member(&side)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or("the side chat has a session")?
        .to_string();
    let turn = |text: &'static str| {
        let runtime = Arc::clone(&runtime);
        let side = side.clone();
        async move {
            runtime
                .mob_handle()
                .member(&side)
                .await
                .map_err(|error| error.to_string())?
                .start_turn(
                    meerkat_core::types::ContentInput::Text(text.to_string()),
                    meerkat_core::types::HandlingMode::Queue,
                    meerkat_mob::MemberTurnOptions::new(),
                    None,
                )
                .await
                .map_err(|error| error.to_string())?
                .wait()
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    };
    assert_eq!(
        turn("A first turn.").await,
        Ok(()),
        "the side chat takes a turn"
    );
    let refused = |answer: &Value| {
        answer["error"]["code"] == json!(-32602)
            && answer["error"]["data"]["kind"] == json!("private_member_workgraph_target")
    };
    let forms = [
        json!({ "kind": "identity", "identity": "alpha-side" }),
        json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "lowered_owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "owner", "owner_key": { "kind": "session", "id": session } }),
        json!({ "kind": "session", "session_id": session }),
    ];
    let shared = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/goal/create",
        json!({
            "title": "Alice's goal for the shared agent",
            "target": { "kind": "identity", "identity": "alpha" },
        }),
    )
    .await;
    assert!(
        shared["error"].is_null(),
        "a shared member takes a goal: {shared:#}"
    );
    let binding_id = shared["result"]["attention"]["binding_id"].clone();
    let revision = shared["result"]["item"]["revision"].clone();
    for target in &forms {
        let created = console_rpc_as(
            &app,
            Some(&alice),
            "meta/workgraph/goal/create",
            json!({ "title": "Alice's goal for their side chat", "target": target }),
        )
        .await;
        assert!(
            refused(&created),
            "the owner's goal aimed at their private side chat as {target} is refused: \
             {created:#}"
        );
        let reassigned = console_rpc_as(
            &app,
            Some(&alice),
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding_id, "expected_revision": revision, "target": target }),
        )
        .await;
        assert!(
            refused(&reassigned),
            "the owner's reassignment onto their private side chat as {target} is refused: \
             {reassigned:#}"
        );
    }
    let supervised = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/goal/create",
        json!({
            "title": "Alice's supervised goal",
            "target": { "kind": "identity", "identity": "nobody-here" },
            "completion_policy": {
                "kind": "supervisor",
                "owner_key": agent_owner_key(MOB, "alpha-side"),
            },
        }),
    )
    .await;
    assert!(
        refused(&supervised),
        "the owner's goal supervised by their private side chat is refused: {supervised:#}"
    );
    let broken = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/attention/break_glass_reassign",
        json!({
            "binding_id": binding_id,
            "expected_revision": revision,
            "reason": "the shared agent is wedged",
            "target": { "kind": "identity", "identity": "alpha-side" },
        }),
    )
    .await;
    assert!(
        refused(&broken),
        "the owner's break-glass reassignment onto their private side chat is refused: \
         {broken:#}"
    );
    let escalated = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/policy/escalate",
        json!({
            "binding_id": binding_id,
            "id": shared["result"]["item"]["id"],
            "expected_revision": revision,
            "completion_policy": {
                "kind": "supervisor",
                "owner_key": agent_owner_key(MOB, "alpha-side"),
            },
        }),
    )
    .await;
    assert!(
        refused(&escalated),
        "the owner's escalation to their private side chat as supervisor is refused: \
         {escalated:#}"
    );
    assert_eq!(
        turn("A second turn.").await,
        Ok(()),
        "the side chat still takes turns"
    );
    let listed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/attention/list",
        json!({}),
    )
    .await;
    assert!(
        listed["error"].is_null()
            && !listed.to_string().contains("agent/alpha-side")
            && !listed.to_string().contains(&session),
        "nothing is bound to the private side chat: {listed:#}"
    );
    Ok(())
}

/// A console caller's access view shows or hides a member by the entry it
/// holds of that member. A WorkGraph request that the method refuses because
/// it names a member private to a person is answered with the unknown
/// member's refusal, value for value, to a console caller the member is
/// hidden from and to one whose view holds no entry of that member (another
/// person and the member's owner alike): a goal, a reassignment, a
/// break-glass reassignment, a supervised goal and an escalation, in every
/// form of the target. The resume, or the pause with a deadline, of a
/// binding whose target is the member is answered to those callers as the
/// same request for a binding id no binding holds. The refusal that names
/// the member is read on the host's own surface, on a console with no access
/// view, and by the owner whose view holds the entry. No request writes
/// anything.
#[tokio::test]
async fn a_workgraph_request_refused_for_a_private_member_reads_the_unknown_members_refusal_where_the_view_does_not_show_it()
-> TestResult {
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-no-entry";
    const ALICE: &str = "alice@example.test";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let entry = runtime
        .mob_handle()
        .get_member(&side)
        .await?
        .ok_or("the side chat is on the roster")?;
    let session = entry
        .bridge_session_id()
        .cloned()
        .ok_or("the side chat has a session")?
        .to_string();
    let owner = crate::access::private_owner(&entry.labels)
        .ok_or("the side chat is private to a person")?
        .to_string();
    let service = runtime
        .workgraph_service()
        .ok_or("the runtime has a WorkGraph service")?;
    let admission = runtime.mob_runtime().workgraph_admission();
    let plane = (service, admission);
    async fn call(
        plane: &(
            meerkat::WorkGraphService,
            Arc<crate::workgraph_admission::WorkGraphAdmission>,
        ),
        surface: WorkgraphSurface<'_>,
        method: &str,
        params: &Value,
    ) -> Result<Value, crate::rpc::JsonRpcError> {
        handle_workgraph_method(Some(&plane.0), &plane.1, surface, method, params).await
    }

    // A view of a controller that holds no entry of the member, and one of
    // a controller that holds its entry.
    let no_entry = AccessController::audience_only();
    let with_entry = AccessController::audience_only();
    with_entry.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha-side".to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: entry.labels.clone(),
    });
    let views = [
        (
            "another person, no entry",
            BOB,
            no_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, no entry",
            ALICE,
            no_entry.view_for_caller(Some(ALICE), Some(&owner)),
        ),
        (
            "another person, the entry held",
            BOB,
            with_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, the entry held",
            ALICE,
            with_entry.view_for_caller(Some(ALICE), Some(&owner)),
        ),
    ];
    assert!(
        !views[0].2.knows_agent("alpha-side")
            && !views[0].2.hides_agent("alpha-side")
            && !views[1].2.knows_agent("alpha-side")
            && views[2].2.knows_agent("alpha-side")
            && views[2].2.hides_agent("alpha-side")
            && views[3].2.knows_agent("alpha-side")
            && !views[3].2.hides_agent("alpha-side"),
        "control: the first two views hold no entry of the member, the third hides it and the \
         fourth shows it"
    );

    let shared = call(
        &plane,
        WorkgraphSurface::HostStdin,
        "meta/workgraph/goal/create",
        &json!({
            "title": "A goal for the shared agent",
            "target": { "kind": "identity", "identity": "alpha" },
        }),
    )
    .await
    .map_err(|error| format!("a shared member takes a goal: {error:?}"))?;
    let binding_id = shared["attention"]["binding_id"].clone();
    let revision = shared["item"]["revision"].clone();
    let supervisor = json!({
        "kind": "supervisor",
        "owner_key": agent_owner_key(MOB, "alpha-side"),
    });
    let mut requests: Vec<(String, &'static str, Value)> = Vec::new();
    for target in [
        json!({ "kind": "identity", "identity": "alpha-side" }),
        json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "lowered_owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        json!({ "kind": "owner", "owner_key": { "kind": "session", "id": session } }),
        json!({ "kind": "session", "session_id": session }),
    ] {
        requests.push((
            format!("a goal aimed at {target}"),
            "meta/workgraph/goal/create",
            json!({ "title": "A goal for the side chat", "target": target }),
        ));
        requests.push((
            format!("a reassignment onto {target}"),
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding_id, "expected_revision": revision, "target": target }),
        ));
        requests.push((
            format!("a break-glass reassignment onto {target}"),
            "meta/workgraph/attention/break_glass_reassign",
            json!({
                "binding_id": binding_id,
                "expected_revision": revision,
                "reason": "the shared agent is wedged",
                "target": target,
            }),
        ));
    }
    requests.push((
        "a goal supervised by the member".to_string(),
        "meta/workgraph/goal/create",
        json!({
            "title": "A supervised goal",
            "target": { "kind": "identity", "identity": "nobody-here" },
            "completion_policy": supervisor,
        }),
    ));
    requests.push((
        "an escalation to the member as supervisor".to_string(),
        "meta/workgraph/policy/escalate",
        json!({
            "binding_id": binding_id,
            "id": shared["item"]["id"],
            "expected_revision": revision,
            "completion_policy": supervisor,
        }),
    ));
    // The WorkGraph itself knows no private member: a binding written to it
    // directly names one, as a store of an earlier release may.
    let stored = plane
        .0
        .create_goal(serde_json::from_value(json!({
            "title": "A goal bound past the host's methods",
            "target": { "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") },
        }))?)
        .await?;
    let stored_binding = serde_json::to_value(&stored.attention.binding_id)?;
    let stored_revision = json!(stored.attention.machine_state.revision);
    // A binding id no binding holds: the stored one's, with its last
    // character changed.
    let mut unknown_binding = stored_binding.as_str().unwrap_or_default().to_string();
    let last = unknown_binding.pop();
    unknown_binding.push(if last == Some('0') { '1' } else { '0' });
    requests.push((
        "the resume of a binding whose target is the member".to_string(),
        "meta/workgraph/attention/resume",
        json!({ "binding_id": stored_binding, "expected_revision": stored_revision }),
    ));
    requests.push((
        "a pause with a deadline of a binding whose target is the member".to_string(),
        "meta/workgraph/attention/pause",
        json!({
            "binding_id": stored_binding,
            "expected_revision": stored_revision,
            "until": "2099-01-01T00:00:00Z",
        }),
    ));

    let names_the_member = |answer: &Result<Value, crate::rpc::JsonRpcError>| {
        answer.as_ref().is_err_and(|error| {
            error.code == -32602
                && error.data.as_ref().is_some_and(|data| {
                    data["kind"] == json!("private_member_workgraph_target")
                        && data["member"] == json!("alpha-side")
                })
        })
    };
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (what, method, params) in &requests {
        let mut answers = Vec::new();
        for (who, subject, view) in &views {
            let answer = call(
                &plane,
                WorkgraphSurface::Console {
                    authenticated_principal: Some(*subject),
                    person: None,
                    access: Some(view),
                },
                method,
                params,
            )
            .await;
            println!("ROW: {what}: {who}: {answer:?}");
            answers.push(answer);
        }
        // A caller whose view holds no entry of the member (another person
        // and the owner alike) and a caller the member is hidden from read
        // the unknown member's refusal, value for value. It carries the
        // words the caller spelled and no other name: the member's name in
        // a target or supervisor key that names it, and the session's id in
        // a target that names a session. A request that names only a
        // binding (the resume, the pause with a deadline) is judged before
        // it is taken, as every write that names a binding is: these
        // callers read what they read for a binding id no binding holds.
        let by_binding = matches!(
            *method,
            "meta/workgraph/attention/resume" | "meta/workgraph/attention/pause"
        );
        let spelled = if params["target"]["kind"] == json!("session")
            || params["target"]["owner_key"]["kind"] == json!("session")
        {
            session.clone()
        } else {
            "alpha-side".to_string()
        };
        let unknown = crate::http_console::unknown_identity_rpc_error(&spelled);
        for index in [0, 1, 2] {
            compared += 1;
            let expected = if by_binding {
                let mut absent = params.clone();
                absent["binding_id"] = json!(unknown_binding);
                let (_, subject, view) = &views[index];
                format!(
                    "{:?}",
                    call(
                        &plane,
                        WorkgraphSurface::Console {
                            authenticated_principal: Some(*subject),
                            person: None,
                            access: Some(view),
                        },
                        method,
                        &absent,
                    )
                    .await
                )
                .replace(unknown_binding.as_str(), "<binding>")
            } else {
                format!("{:?}", Err::<Value, _>(unknown.clone()))
            };
            let read = format!("{:?}", answers[index])
                .replace(stored_binding.as_str().unwrap_or_default(), "<binding>");
            if read != expected || !read.starts_with("Err(") {
                wrong.push(format!(
                    "{what}: {} reads {read} where {expected} is expected",
                    views[index].0
                ));
            }
        }
        // The owner whose view holds the entry, a console with no access
        // view and the host's own surface read the refusal naming the member.
        if !names_the_member(&answers[3]) {
            wrong.push(format!(
                "control, {what}: the owner whose view holds the entry reads {:?}",
                answers[3]
            ));
        }
        let no_view = call(
            &plane,
            WorkgraphSurface::Console {
                authenticated_principal: Some(ALICE),
                person: None,
                access: None,
            },
            method,
            params,
        )
        .await;
        if !names_the_member(&no_view) {
            wrong.push(format!(
                "control, {what}: a console with no access view reads {no_view:?}"
            ));
        }
        if *method != "meta/workgraph/attention/break_glass_reassign" {
            let host = call(&plane, WorkgraphSurface::HostStdin, method, params).await;
            if !names_the_member(&host) {
                wrong.push(format!(
                    "control, {what}: the host's own surface reads {host:?}"
                ));
            }
        }
    }
    println!(
        "ROW: {} requests, {compared} answers compared, {} wrong",
        requests.len(),
        wrong.len()
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let listed = call(
        &plane,
        WorkgraphSurface::HostStdin,
        "meta/workgraph/attention/list",
        &json!({}),
    )
    .await
    .map_err(|error| format!("the host lists attention: {error:?}"))?;
    let naming: Vec<&Value> = listed["attention"]
        .as_array()
        .ok_or("the attention list is a list")?
        .iter()
        .filter(|binding| {
            binding.to_string().contains("agent/alpha-side")
                || binding.to_string().contains(&session)
        })
        .collect();
    assert!(
        naming.len() == 1
            && naming[0]["binding_id"] == stored_binding
            && naming[0]["machine_state"]["revision"] == stored_revision
            && naming[0]["status"]["state"] == json!("active"),
        "no request wrote anything: the one binding that names the member is the one stored \
         directly, as it was stored: {naming:#?}"
    );
    Ok(())
}

/// A WorkGraph read answers a console caller what that caller may see. A
/// caller a member private to a person is hidden from, and one whose view
/// holds no entry of that member (another person and the member's owner
/// alike), reads every list (attention, snapshot, items, ready items,
/// events, facts) without the entries that name the member by its key or by
/// its session, and reads the status of a binding whose target is the
/// member as the status of a binding that does not exist. What names a name
/// no member holds is still read. The owner whose view holds the entry, a
/// console with no access view and the host's own surface read the entries
/// that name the member.
#[tokio::test]
async fn a_workgraph_read_answers_a_console_caller_without_what_names_a_member_their_view_does_not_show()
-> TestResult {
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-reads";
    const ALICE: &str = "alice@example.test";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let entry = runtime
        .mob_handle()
        .get_member(&side)
        .await?
        .ok_or("the side chat is on the roster")?;
    let session = entry
        .bridge_session_id()
        .cloned()
        .ok_or("the side chat has a session")?
        .to_string();
    let owner = crate::access::private_owner(&entry.labels)
        .ok_or("the side chat is private to a person")?
        .to_string();
    let service = runtime
        .workgraph_service()
        .ok_or("the runtime has a WorkGraph service")?;
    let admission = runtime.mob_runtime().workgraph_admission();

    // The WorkGraph itself knows no private member: bindings written to it
    // directly name one by its key and by its session, as a store of an
    // earlier release may. A third names a name no member holds.
    let mut bindings = Vec::new();
    for (title, target) in [
        (
            "The first goal bound past the host's methods",
            json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") }),
        ),
        (
            "The second goal bound past the host's methods",
            json!({ "kind": "session", "session_id": session }),
        ),
        (
            "The third goal bound past the host's methods",
            json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-free") }),
        ),
    ] {
        let goal = serde_json::to_value(
            service
                .create_goal(serde_json::from_value(
                    json!({ "title": title, "target": target }),
                )?)
                .await?,
        )?;
        bindings.push((
            goal["attention"]["binding_id"]
                .as_str()
                .ok_or("a stored goal has a binding id")?
                .to_string(),
            goal["item"]["id"].clone(),
        ));
    }
    // A binding id no binding holds: the first one's, with its last
    // character changed.
    let mut unknown_binding = bindings[0].0.clone();
    let last = unknown_binding.pop();
    unknown_binding.push(if last == Some('0') { '1' } else { '0' });

    let no_entry = AccessController::audience_only();
    let with_entry = AccessController::audience_only();
    with_entry.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha-side".to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: entry.labels.clone(),
    });
    let views = [
        (
            "another person, no entry",
            BOB,
            no_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, no entry",
            ALICE,
            no_entry.view_for_caller(Some(ALICE), Some(&owner)),
        ),
        (
            "another person, the entry held",
            BOB,
            with_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, the entry held",
            ALICE,
            with_entry.view_for_caller(Some(ALICE), Some(&owner)),
        ),
    ];
    assert!(
        !views[0].2.knows_agent("alpha-side")
            && !views[1].2.knows_agent("alpha-side")
            && views[2].2.hides_agent("alpha-side")
            && views[3].2.knows_agent("alpha-side")
            && !views[3].2.hides_agent("alpha-side"),
        "control: the first two views hold no entry of the member, the third hides it and the \
         fourth shows it"
    );

    let lists = [
        "meta/workgraph/attention/list",
        "meta/workgraph/snapshot",
        "meta/workgraph/list",
        "meta/workgraph/ready",
        "meta/workgraph/events",
        "meta/workgraph/facts",
    ];
    // The lists in which the stored bindings stand.
    let holding = [
        "meta/workgraph/attention/list",
        "meta/workgraph/snapshot",
        "meta/workgraph/events",
    ];
    let names_the_member =
        |text: &str| text.contains("agent/alpha-side") || text.contains(session.as_str());
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    let mut callers: Vec<(&str, WorkgraphSurface<'_>, bool)> = views
        .iter()
        .enumerate()
        .map(|(index, (who, subject, view))| {
            (
                *who,
                WorkgraphSurface::Console {
                    authenticated_principal: Some(*subject),
                    person: None,
                    access: Some(view),
                },
                index < 3,
            )
        })
        .collect();
    callers.push((
        "a console with no access view",
        WorkgraphSurface::Console {
            authenticated_principal: Some(ALICE),
            person: None,
            access: None,
        },
        false,
    ));
    callers.push(("the host's own surface", WorkgraphSurface::HostStdin, false));
    for (who, surface, withheld) in callers {
        for method in lists {
            let answer =
                handle_workgraph_method(Some(&service), &admission, surface, method, &json!({}))
                    .await;
            compared += 1;
            let text = match &answer {
                Ok(answer) => answer.to_string(),
                Err(error) => {
                    wrong.push(format!("{method}: {who} reads a refusal: {error:?}"));
                    continue;
                }
            };
            if withheld && names_the_member(&text) {
                wrong.push(format!("{method}: {who} reads what names the member"));
            }
            if holding.contains(&method) {
                if !text.contains("agent/alpha-free") {
                    wrong.push(format!(
                        "control, {method}: {who} does not read the binding onto a name no \
                         member holds"
                    ));
                }
                let names_both = text.contains("agent/alpha-side") && text.contains(&session);
                if !(withheld || names_both) {
                    wrong.push(format!(
                        "control, {method}: {who} does not read both bindings that name the \
                         member"
                    ));
                }
            }
        }
        // The status of a binding whose target is the member, by its key
        // and by its session, beside the status of a binding id no binding
        // holds; and the status of the binding onto a name no member holds.
        let status = async |binding: &str| {
            handle_workgraph_method(
                Some(&service),
                &admission,
                surface,
                "meta/workgraph/goal/status",
                &json!({ "binding_id": binding }),
            )
            .await
        };
        let unknown = format!("{:?}", status(&unknown_binding).await)
            .replace(unknown_binding.as_str(), "<binding>");
        if !unknown.starts_with("Err(") {
            wrong.push(format!(
                "control: {who} reads a binding no binding id holds: {unknown}"
            ));
        }
        for (binding, _) in &bindings[..2] {
            let answer = status(binding).await;
            compared += 1;
            let text = format!("{answer:?}").replace(binding.as_str(), "<binding>");
            if withheld && text != unknown {
                wrong.push(format!(
                    "goal/status: {who} reads {text} where a binding that does not exist reads \
                     {unknown}"
                ));
            }
            if !withheld
                && !answer
                    .as_ref()
                    .is_ok_and(|answer| names_the_member(&answer.to_string()))
            {
                wrong.push(format!(
                    "control, goal/status: {who} does not read the binding that names the \
                     member: {text}"
                ));
            }
        }
        let free = status(&bindings[2].0).await;
        compared += 1;
        if !free
            .as_ref()
            .is_ok_and(|answer| answer.to_string().contains("agent/alpha-free"))
        {
            wrong.push(format!(
                "control, goal/status: {who} does not read the binding onto a name no member \
                 holds: {free:?}"
            ));
        }
        // An item names no member: every caller reads it.
        let item = handle_workgraph_method(
            Some(&service),
            &admission,
            surface,
            "meta/workgraph/get",
            &json!({ "id": bindings[0].1 }),
        )
        .await;
        compared += 1;
        if !item
            .as_ref()
            .is_ok_and(|answer| answer["item"]["id"] == bindings[0].1)
        {
            wrong.push(format!(
                "control, get: {who} does not read the item: {item:?}"
            ));
        }
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    for line in &wrong {
        println!("ROW: {line}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// What the WorkGraph door says of a caller whose audience membership the
/// host could not read is said last, after the caller's access view was
/// applied. The refusal the access view makes, for the status of a binding
/// whose target is a member hidden from the caller, carries it as the
/// refusal of a binding id that names nothing does: the two stay one
/// refusal to that caller. A refusal that carried it only where the
/// WorkGraph itself refused would tell the two apart.
#[tokio::test]
async fn a_refusal_the_access_view_makes_says_of_its_caller_what_every_refusal_says() -> TestResult
{
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-unreadable";

    /// A host's membership source at a time it cannot be read.
    struct CannotBeRead;

    #[async_trait::async_trait]
    impl meerkat::WorkGraphAudienceMembership for CannotBeRead {
        async fn grant_for(
            &self,
            _caller: &meerkat::WorkOwnerKey,
        ) -> Result<meerkat::WorkGraphAudienceGrant, meerkat::WorkGraphError> {
            Err(meerkat::WorkGraphError::Store(
                "the host's membership source is not reachable".to_string(),
            ))
        }
    }

    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let side = AgentIdentity::from("alpha-side");
    runtime.mob_handle().ensure_member_live(&side).await?;
    let service = runtime
        .workgraph_service()
        .ok_or("the runtime has a WorkGraph service")?;
    let admission = runtime.mob_runtime().workgraph_admission();

    // A binding onto the private member, written past the host's methods,
    // and a binding id no binding holds: the first one's, with its last
    // character changed.
    let goal = serde_json::to_value(
        service
            .create_goal(serde_json::from_value(json!({
                "title": "A goal bound past the host's methods",
                "target": { "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") },
            }))?)
            .await?,
    )?;
    let binding = goal["attention"]["binding_id"]
        .as_str()
        .ok_or("a stored goal has a binding id")?
        .to_string();
    let mut unknown_binding = binding.clone();
    let last = unknown_binding.pop();
    unknown_binding.push(if last == Some('0') { '1' } else { '0' });

    // The launch's value with a membership source that answers nobody, and
    // another person than the member's owner: the member is hidden from
    // that person's view.
    let unreadable = service.with_audience_membership(Arc::new(CannotBeRead));
    let view = AccessController::audience_only().view_for_caller(Some(BOB), Some("bob-key"));
    let surface = WorkgraphSurface::Console {
        authenticated_principal: Some(BOB),
        person: None,
        access: Some(&view),
    };
    let status = async |binding: &str| {
        handle_workgraph_method(
            Some(&unreadable),
            &admission,
            surface,
            "meta/workgraph/goal/status",
            &json!({ "binding_id": binding }),
        )
        .await
    };
    let hidden = status(&binding)
        .await
        .expect_err("the status of a binding onto a member hidden from the caller is refused");
    let unknown = status(&unknown_binding)
        .await
        .expect_err("the status of a binding id no binding holds is refused");
    for (which, refusal) in [("hidden", &hidden), ("unknown", &unknown)] {
        assert_eq!(
            refusal
                .data
                .as_ref()
                .and_then(|data| data.get("audience_membership")),
            Some(&json!("unreadable")),
            "the refusal of the {which} binding says that the caller's membership could not \
             be read: {refusal:?}"
        );
    }
    assert_eq!(
        format!("{hidden:?}").replace(binding.as_str(), "<binding>"),
        format!("{unknown:?}").replace(unknown_binding.as_str(), "<binding>"),
        "the two are one refusal to the caller"
    );

    // The control: the same caller on the launch's own value, which says
    // nothing of audiences, is refused the same binding with no word of its
    // membership.
    let service = runtime
        .workgraph_service()
        .ok_or("the runtime has a WorkGraph service")?;
    let plain = handle_workgraph_method(
        Some(&service),
        &admission,
        surface,
        "meta/workgraph/goal/status",
        &json!({ "binding_id": binding }),
    )
    .await
    .expect_err("the status of a binding onto a member hidden from the caller is refused");
    assert!(
        plain
            .data
            .as_ref()
            .is_none_or(|data| data.get("audience_membership").is_none()),
        "a caller whose membership the host never asked for is told nothing of it: {plain:?}"
    );
    Ok(())
}

/// On the console, a member private to a person that is built under a name
/// a binding already names is named by no WorkGraph read of a caller it is
/// hidden from: the lists are read without the binding and its events, and
/// the binding's status is read as a refusal. The binding onto a name no
/// member took is still read, and the member's owner reads the binding that
/// names her member.
#[tokio::test]
async fn a_console_workgraph_read_names_a_member_built_under_a_bound_name_only_to_a_caller_it_is_shown_to()
-> TestResult {
    const MOB: &str = "private-workgraph-bound-name";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let mut goals = Vec::new();
    for (title, name) in [
        ("Bob's first goal", "alpha-side"),
        ("Bob's second goal", "alpha-free"),
    ] {
        let created = console_rpc_as(
            &app,
            Some(&bob),
            "meta/workgraph/goal/create",
            json!({
                "title": title,
                "target": { "kind": "owner", "owner_key": agent_owner_key(MOB, name) },
            }),
        )
        .await;
        assert!(
            created["error"].is_null(),
            "fixture: a goal binds a name no member holds: {created:#}"
        );
        goals.push(created["result"].clone());
    }
    let reads = async |caller: &str| {
        let mut answers = Vec::new();
        for (method, params) in [
            ("meta/workgraph/attention/list", json!({})),
            ("meta/workgraph/snapshot", json!({})),
            ("meta/workgraph/list", json!({})),
            ("meta/workgraph/ready", json!({})),
            ("meta/workgraph/events", json!({})),
            ("meta/workgraph/facts", json!({})),
            (
                "meta/workgraph/get",
                json!({ "id": goals[0]["item"]["id"] }),
            ),
            (
                "meta/workgraph/goal/status",
                json!({ "binding_id": goals[0]["attention"]["binding_id"] }),
            ),
        ] {
            answers.push((
                method,
                console_rpc_as(&app, Some(caller), method, params).await,
            ));
        }
        answers
    };
    let before = reads(&bob).await;
    assert!(
        before.iter().all(|(_, answer)| answer["error"].is_null())
            && before[0].1.to_string().contains("agent/alpha-side"),
        "fixture: before the member is built every read answers, and the attention list names \
         the bound name: {before:#?}"
    );

    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "fixture: {forked:#}");
    runtime
        .mob_handle()
        .ensure_member_live(&AgentIdentity::from("alpha-side"))
        .await?;

    let after = reads(&bob).await;
    let naming: Vec<&str> = after
        .iter()
        .filter(|(_, answer)| answer.to_string().contains("agent/alpha-side"))
        .map(|(method, _)| *method)
        .collect();
    println!(
        "ROW: {} reads, {} name the member: {naming:?}",
        after.len(),
        naming.len()
    );
    assert!(
        naming.is_empty(),
        "the reads of a caller the member is hidden from name it: {naming:?}"
    );
    let status = &after[after.len() - 1].1;
    assert!(
        status["result"].is_null() && !status["error"].is_null(),
        "the status of the binding is read as a refusal: {status:#}"
    );
    for index in [0, 1, 4] {
        assert!(
            after[index].1["error"].is_null()
                && after[index].1.to_string().contains("agent/alpha-free"),
            "control: {} still reads the binding onto the name no member took: {:#}",
            after[index].0,
            after[index].1
        );
    }
    assert!(
        after[6].1["result"]["item"]["id"] == goals[0]["item"]["id"],
        "control: the item, which names no member, is still read: {:#}",
        after[6].1
    );
    let owners = reads(&alice).await;
    assert!(
        owners[0].1.to_string().contains("agent/alpha-side")
            && owners[owners.len() - 1].1["error"].is_null(),
        "control: the member's owner reads the binding that names her member: {owners:#?}"
    );
    Ok(())
}

/// What the WorkGraph audience rows stand on: a mob with a shared member
/// `alpha` and a member `alpha-side` private to a person, the mob's
/// WorkGraph service and admission, and two access controllers: one that
/// holds no entry of the private member and one that holds its entry.
struct WorkgraphAudience {
    _state: tempfile::TempDir,
    _runtime: Arc<crate::UnifiedRuntime>,
    app: Router,
    service: meerkat::WorkGraphService,
    admission: Arc<crate::workgraph_admission::WorkGraphAdmission>,
    /// The private member's session.
    session: String,
    /// The private member's owner key.
    owner: String,
    /// The private member's roster labels.
    labels: std::collections::BTreeMap<String, String>,
    no_entry: AccessController,
    with_entry: AccessController,
}

impl WorkgraphAudience {
    async fn of(mob: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (state, runtime, app) = signed_in_unified_runtime(mob).await?;
        let forked =
            fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
        if !forked["error"].is_null() {
            return Err(format!("fixture: the fork answers {forked:#}").into());
        }
        let side = AgentIdentity::from("alpha-side");
        runtime.mob_handle().ensure_member_live(&side).await?;
        let entry = runtime
            .mob_handle()
            .get_member(&side)
            .await?
            .ok_or("the side chat is on the roster")?;
        let session = entry
            .bridge_session_id()
            .cloned()
            .ok_or("the side chat has a session")?
            .to_string();
        let owner = crate::access::private_owner(&entry.labels)
            .ok_or("the side chat is private to a person")?
            .to_string();
        let service = runtime
            .workgraph_service()
            .ok_or("the runtime has a WorkGraph service")?;
        let admission = runtime.mob_runtime().workgraph_admission();
        let no_entry = AccessController::audience_only();
        let with_entry = AccessController::audience_only();
        with_entry.record_agent_attributes(crate::access::AgentResourceAttributes {
            identity: "alpha-side".to_string(),
            agent_id: None,
            role: Some("worker".to_string()),
            labels: entry.labels.clone(),
        });
        Ok(Self {
            _state: state,
            _runtime: runtime,
            app,
            service,
            admission,
            session,
            owner,
            labels: entry.labels,
            no_entry,
            with_entry,
        })
    }

    /// A goal written to the WorkGraph directly, past the host's methods,
    /// as a store of an earlier release may hold one: its answer.
    async fn stored_goal(
        &self,
        target: Value,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Ok(serde_json::to_value(
            self.service
                .create_goal(serde_json::from_value(json!({
                    "title": "A goal bound past the host's methods",
                    "target": target,
                }))?)
                .await?,
        )?)
    }
}

/// A binding id no binding holds: `binding` with its last character changed.
fn binding_id_no_binding_holds(binding: &str) -> String {
    let mut unknown = binding.to_string();
    let last = unknown.pop();
    unknown.push(if last == Some('0') { '1' } else { '0' });
    unknown
}

/// A WorkGraph read judges an owner key of the session kind as it judges a
/// session target. A binding whose target is such a key for the session of
/// a member private to a person is left out of the lists a caller reads who
/// is not shown the member (a caller whose view hides it, and one whose
/// view holds no entry of it), and its status is read by them as the status
/// of a binding that does not exist. The owner whose view holds the entry
/// and the host's own surface read it. A binding onto a name no member holds
/// is read by every caller.
#[tokio::test]
async fn a_workgraph_read_judges_an_owner_key_of_the_session_kind_as_a_session_target() -> TestResult
{
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-session-key";
    const ALICE: &str = "alice@example.test";
    let fixture = WorkgraphAudience::of(MOB).await?;
    let goal = fixture
        .stored_goal(json!({
            "kind": "owner",
            "owner_key": { "kind": "session", "id": fixture.session },
        }))
        .await?;
    let binding = goal["attention"]["binding_id"]
        .as_str()
        .ok_or("the stored goal has a binding id")?
        .to_string();
    fixture
        .stored_goal(json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-free") }))
        .await?;
    let unknown_binding = binding_id_no_binding_holds(&binding);
    let views = [
        fixture.no_entry.view_for_caller(Some(BOB), Some("bob-key")),
        fixture
            .with_entry
            .view_for_caller(Some(BOB), Some("bob-key")),
        fixture
            .with_entry
            .view_for_caller(Some(ALICE), Some(&fixture.owner)),
    ];
    assert!(
        !views[0].knows_agent("alpha-side")
            && views[1].hides_agent("alpha-side")
            && views[2].knows_agent("alpha-side")
            && !views[2].hides_agent("alpha-side"),
        "control: the first view holds no entry of the member, the second hides it and the \
         third shows it"
    );
    let callers = [
        (
            "another person, no entry",
            WorkgraphSurface::Console {
                authenticated_principal: Some(BOB),
                person: None,
                access: Some(&views[0]),
            },
            true,
        ),
        (
            "another person, the entry held",
            WorkgraphSurface::Console {
                authenticated_principal: Some(BOB),
                person: None,
                access: Some(&views[1]),
            },
            true,
        ),
        (
            "the owner, the entry held",
            WorkgraphSurface::Console {
                authenticated_principal: Some(ALICE),
                person: None,
                access: Some(&views[2]),
            },
            false,
        ),
        ("the host's own surface", WorkgraphSurface::HostStdin, false),
    ];
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (who, surface, withheld) in callers {
        for method in [
            "meta/workgraph/attention/list",
            "meta/workgraph/snapshot",
            "meta/workgraph/events",
        ] {
            let answer = handle_workgraph_method(
                Some(&fixture.service),
                &fixture.admission,
                surface,
                method,
                &json!({}),
            )
            .await;
            compared += 1;
            let text = match &answer {
                Ok(answer) => answer.to_string(),
                Err(error) => {
                    wrong.push(format!("{method}: {who} reads a refusal: {error:?}"));
                    continue;
                }
            };
            if !text.contains("agent/alpha-free") {
                wrong.push(format!(
                    "control, {method}: {who} does not read the binding onto a name no member \
                     holds"
                ));
            }
            if text.contains(fixture.session.as_str()) == withheld {
                wrong.push(format!(
                    "{method}: {who} reads the session's binding: {}",
                    !withheld
                ));
            }
        }
        let status = async |binding: &str| {
            format!(
                "{:?}",
                handle_workgraph_method(
                    Some(&fixture.service),
                    &fixture.admission,
                    surface,
                    "meta/workgraph/goal/status",
                    &json!({ "binding_id": binding }),
                )
                .await
            )
            .replace(binding, "<binding>")
        };
        let unknown = status(&unknown_binding).await;
        let read = status(&binding).await;
        compared += 1;
        if !unknown.starts_with("Err(") {
            wrong.push(format!(
                "control: {who} reads a binding id no binding holds: {unknown}"
            ));
        }
        if (read == unknown) != withheld {
            wrong.push(format!(
                "goal/status: {who} reads {read} where a binding that does not exist reads \
                 {unknown}"
            ));
        }
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    for line in &wrong {
        println!("ROW: {line}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A write that names a binding is judged before it is taken, by the
/// judgment the reads use. For a binding whose target is a member private
/// to a person, a caller who is not shown the member (a caller whose view
/// hides it, and one whose view holds no entry of it: another person and
/// the owner alike) reads, for a pause, a pause with a deadline, a resume,
/// a reassignment, a break-glass reassignment, a close request and an
/// escalation through the binding, the answer the same request gives for a
/// binding id no binding holds; a signed-in person the member is hidden
/// from reads it for a confirmation on the console. Nothing is written:
/// the host's own surface then reads the binding as it was stored.
#[tokio::test]
async fn a_workgraph_write_naming_a_binding_the_callers_reads_withhold_is_answered_as_for_no_binding()
-> TestResult {
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-binding-writes";
    const ALICE: &str = "alice@example.test";
    let fixture = WorkgraphAudience::of(MOB).await?;
    let goal = fixture
        .stored_goal(json!({ "kind": "owner", "owner_key": agent_owner_key(MOB, "alpha-side") }))
        .await?;
    let binding = goal["attention"]["binding_id"]
        .as_str()
        .ok_or("the stored goal has a binding id")?
        .to_string();
    let revision = goal["attention"]["machine_state"]["revision"].clone();
    let unknown_binding = binding_id_no_binding_holds(&binding);
    let requests = |binding: &str| {
        let moved = json!({ "kind": "identity", "identity": "alpha-free" });
        vec![
            (
                "a pause",
                "meta/workgraph/attention/pause",
                json!({ "binding_id": binding, "expected_revision": revision }),
            ),
            (
                "a pause with a deadline",
                "meta/workgraph/attention/pause",
                json!({
                    "binding_id": binding,
                    "expected_revision": revision,
                    "until": "2099-01-01T00:00:00Z",
                }),
            ),
            (
                "a resume",
                "meta/workgraph/attention/resume",
                json!({ "binding_id": binding, "expected_revision": revision }),
            ),
            (
                "a reassignment",
                "meta/workgraph/attention/reassign",
                json!({ "binding_id": binding, "expected_revision": revision, "target": moved }),
            ),
            (
                "a break-glass reassignment",
                "meta/workgraph/attention/break_glass_reassign",
                json!({
                    "binding_id": binding,
                    "expected_revision": revision,
                    "reason": "the member is wedged",
                    "target": moved,
                }),
            ),
            (
                "a close request",
                "meta/workgraph/goal/request_close",
                json!({ "binding_id": binding, "expected_revision": revision }),
            ),
            (
                "an escalation through the binding",
                "meta/workgraph/policy/escalate",
                json!({
                    "binding_id": binding,
                    "id": goal["item"]["id"],
                    "expected_revision": goal["item"]["revision"],
                    "completion_policy": { "kind": "host_confirmed" },
                }),
            ),
        ]
    };
    let views = [
        (
            "another person, no entry",
            BOB,
            fixture.no_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, no entry",
            ALICE,
            fixture
                .no_entry
                .view_for_caller(Some(ALICE), Some(&fixture.owner)),
        ),
        (
            "another person, the entry held",
            BOB,
            fixture
                .with_entry
                .view_for_caller(Some(BOB), Some("bob-key")),
        ),
    ];
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (who, subject, view) in &views {
        let surface = WorkgraphSurface::Console {
            authenticated_principal: Some(*subject),
            person: None,
            access: Some(view),
        };
        for ((what, method, named), (_, _, absent)) in requests(&binding)
            .into_iter()
            .zip(requests(&unknown_binding))
        {
            let mut answers = Vec::new();
            for (params, id) in [(&named, &binding), (&absent, &unknown_binding)] {
                answers.push(
                    format!(
                        "{:?}",
                        handle_workgraph_method(
                            Some(&fixture.service),
                            &fixture.admission,
                            surface,
                            method,
                            params,
                        )
                        .await
                    )
                    .replace(id.as_str(), "<binding>"),
                );
            }
            compared += 1;
            if answers[0] != answers[1] || !answers[1].starts_with("Err(") {
                wrong.push(format!(
                    "{what}: {who} reads {} where a binding id no binding holds reads {}",
                    answers[0], answers[1]
                ));
            }
        }
    }
    // A confirmation, by a signed-in person the member is hidden from, on
    // the console.
    let bob = bearer(bob_claims());
    let mut confirmations = Vec::new();
    for id in [&binding, &unknown_binding] {
        let answer = console_rpc_as(
            &fixture.app,
            Some(&bob),
            "meta/workgraph/goal/confirm",
            json!({ "binding_id": id, "expected_revision": revision }),
        )
        .await;
        confirmations.push(
            answer["error"]
                .to_string()
                .replace(id.as_str(), "<binding>"),
        );
    }
    compared += 1;
    println!(
        "ROW: a confirmation of a binding id no binding holds reads {}",
        confirmations[1]
    );
    if confirmations[0] != confirmations[1] || confirmations[1] == "null" {
        wrong.push(format!(
            "a confirmation: a person the member is hidden from reads {} where a binding id no \
             binding holds reads {}",
            confirmations[0], confirmations[1]
        ));
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    for line in &wrong {
        println!("ROW: {line}");
    }
    // Nothing was written: the binding stands as it was stored.
    let stands = handle_workgraph_method(
        Some(&fixture.service),
        &fixture.admission,
        WorkgraphSurface::HostStdin,
        "meta/workgraph/goal/status",
        &json!({ "binding_id": binding }),
    )
    .await
    .map_err(|error| format!("the host reads the binding: {error:?}"))?;
    if stands["attention"]["machine_state"]["revision"] != revision
        || stands["attention"]["status"]["state"] != json!("active")
        || !stands.to_string().contains("agent/alpha-side")
    {
        wrong.push(format!(
            "a request wrote something: the host reads {}",
            stands["attention"]
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A binding whose target is a member private to a person is still moved
/// off that member by the three callers that are shown it: the host's own
/// surface, an access administrator, and the member's owner. Each reassigns
/// such a binding onto a name no member holds and reads the moved binding.
#[tokio::test]
async fn the_host_an_access_administrator_and_the_owner_move_a_binding_off_a_private_member()
-> TestResult {
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-binding-recovery";
    const ALICE: &str = "alice@example.test";
    const ROOT: &str = "root@example.test";
    let fixture = WorkgraphAudience::of(MOB).await?;
    let administrators = AccessController::new(crate::access::AccessControlConfig {
        enabled: true,
        admins: vec![ROOT.into()],
        ..Default::default()
    })?;
    administrators.record_agent_attributes(crate::access::AgentResourceAttributes {
        identity: "alpha-side".to_string(),
        agent_id: None,
        role: Some("worker".to_string()),
        labels: fixture.labels.clone(),
    });
    let administrator = administrators.view_for_caller(Some(ROOT), Some("root-key"));
    let owner = fixture
        .with_entry
        .view_for_caller(Some(ALICE), Some(&fixture.owner));
    assert!(
        administrator.knows_agent("alpha-side")
            && !administrator.hides_agent("alpha-side")
            && owner.knows_agent("alpha-side")
            && !owner.hides_agent("alpha-side"),
        "control: the administrator's view and the owner's view show the member"
    );
    let callers = [
        ("the host's own surface", WorkgraphSurface::HostStdin),
        (
            "an access administrator",
            WorkgraphSurface::Console {
                authenticated_principal: Some(ROOT),
                person: None,
                access: Some(&administrator),
            },
        ),
        (
            "the member's owner",
            WorkgraphSurface::Console {
                authenticated_principal: Some(ALICE),
                person: None,
                access: Some(&owner),
            },
        ),
    ];
    let mut wrong = Vec::new();
    for (index, (who, surface)) in callers.into_iter().enumerate() {
        // A reassignment needs a binding in the coordinate mode.
        let goal = serde_json::to_value(
            fixture
                .service
                .create_goal(serde_json::from_value(json!({
                    "title": "A goal bound past the host's methods, to be moved",
                    "target": {
                        "kind": "owner",
                        "owner_key": agent_owner_key(MOB, "alpha-side"),
                    },
                    "mode": "coordinate",
                }))?)
                .await?,
        )?;
        let free = format!("alpha-free-{index}");
        let moved = handle_workgraph_method(
            Some(&fixture.service),
            &fixture.admission,
            surface,
            "meta/workgraph/attention/reassign",
            &json!({
                "binding_id": goal["attention"]["binding_id"],
                "expected_revision": goal["attention"]["machine_state"]["revision"],
                "target": { "kind": "identity", "identity": free },
            }),
        )
        .await;
        // The answer holds the binding as it was, superseded, and the
        // binding that took its place.
        let done = moved.as_ref().is_ok_and(|moved| {
            moved["previous"]["status"]["state"] == json!("superseded")
                && moved["attention"]["target"]
                    .to_string()
                    .contains(&format!("agent/{free}"))
        });
        println!("ROW: {who}: moved {done}");
        if !done {
            wrong.push(match &moved {
                Ok(moved) => format!("{who} reads {moved}"),
                Err(error) => format!("{who} reads {error:?}"),
            });
            // The binding still holds the member: no further goal can be
            // stored onto it.
            break;
        }
    }
    println!("ROW: 3 callers, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A write that names an item by its id is judged where it first looks the
/// item up, by the judgment the reads use. For an item that names a member
/// private to a person (here: claimed under that member's key), a caller
/// who is not shown the member reads the item as an id no item holds, and
/// reads, for an update, a claim, a release, a release at a stale
/// revision, a close, a block and an added evidence (a plain one, and the
/// two kinds the service refuses before it looks the item up), the answer
/// the same request gives for an id no item holds. The owner whose view
/// holds the member's entry writes to the item. Nothing else is written:
/// the host's own surface then reads the item as the owner left it.
#[tokio::test]
async fn a_workgraph_write_naming_an_item_the_callers_reads_withhold_is_answered_as_for_no_item()
-> TestResult {
    use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
    const MOB: &str = "private-workgraph-item-writes";
    const ALICE: &str = "alice@example.test";
    let fixture = WorkgraphAudience::of(MOB).await?;
    let host = async |method: &str, params: Value| {
        handle_workgraph_method(
            Some(&fixture.service),
            &fixture.admission,
            WorkgraphSurface::HostStdin,
            method,
            &params,
        )
        .await
        .map_err(|error| format!("the host's {method}: {error:?}"))
    };
    // An item, claimed under the private member's key.
    let created = host("meta/workgraph/create", json!({ "title": "An item" })).await?;
    let id = created["item"]["id"]
        .as_str()
        .ok_or("the created item has an id")?
        .to_string();
    let claimed = host(
        "meta/workgraph/claim",
        json!({
            "id": id,
            "expected_revision": created["item"]["revision"],
            "owner": agent_owner_key(MOB, "alpha-side"),
        }),
    )
    .await?;
    assert!(
        claimed.to_string().contains("agent/alpha-side"),
        "control: the item names the member: {claimed}"
    );
    // The owner, whose view holds the member's entry, writes to the item.
    let owners = fixture
        .with_entry
        .view_for_caller(Some(ALICE), Some(&fixture.owner));
    let added = handle_workgraph_method(
        Some(&fixture.service),
        &fixture.admission,
        WorkgraphSurface::Console {
            authenticated_principal: Some(ALICE),
            person: None,
            access: Some(&owners),
        },
        "meta/workgraph/evidence/add",
        &json!({
            "id": id,
            "expected_revision": claimed["item"]["revision"],
            "evidence": { "kind": "note", "id": "the-owners-note" },
        }),
    )
    .await;
    println!(
        "ROW: the owner adds evidence to the item: {}",
        added.is_ok()
    );
    let added = added.map_err(|error| format!("the owner's write is refused: {error:?}"))?;
    let revision = added["item"]["revision"]
        .as_u64()
        .ok_or("the item has a revision")?;
    let unknown_id = binding_id_no_binding_holds(&id);
    let requests = |id: &str| {
        vec![
            (
                "an update",
                "meta/workgraph/update",
                json!({ "id": id, "expected_revision": revision, "title": "Another title" }),
            ),
            (
                "a claim",
                "meta/workgraph/claim",
                json!({ "id": id, "expected_revision": revision }),
            ),
            (
                "a release",
                "meta/workgraph/release",
                json!({ "id": id, "expected_revision": revision }),
            ),
            (
                "a release at a stale revision",
                "meta/workgraph/release",
                json!({ "id": id, "expected_revision": revision + 7 }),
            ),
            (
                "a block",
                "meta/workgraph/block",
                json!({ "id": id, "expected_revision": revision }),
            ),
            (
                "an added evidence",
                "meta/workgraph/evidence/add",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "evidence": { "kind": "note", "id": "another-note" },
                }),
            ),
            // The two kinds of evidence the service refuses of the request
            // itself, before it looks the item up.
            (
                "an added evidence that carries execution provenance",
                "meta/workgraph/evidence/add",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "evidence": {
                        "kind": "note",
                        "id": "an-execution-note",
                        "execution_binding_id": "execution_1",
                    },
                }),
            ),
            (
                "an added evidence of a completion kind",
                "meta/workgraph/evidence/add",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "evidence": { "kind": "host_confirmation", "id": "a-confirmation" },
                }),
            ),
            (
                "a close",
                "meta/workgraph/close",
                json!({ "id": id, "expected_revision": revision, "status": "cancelled" }),
            ),
        ]
    };
    let views = [
        (
            "another person, no entry",
            BOB,
            fixture.no_entry.view_for_caller(Some(BOB), Some("bob-key")),
        ),
        (
            "the owner, no entry",
            ALICE,
            fixture
                .no_entry
                .view_for_caller(Some(ALICE), Some(&fixture.owner)),
        ),
        (
            "another person, the entry held",
            BOB,
            fixture
                .with_entry
                .view_for_caller(Some(BOB), Some("bob-key")),
        ),
    ];
    let mut wrong = Vec::new();
    let mut compared = 0usize;
    for (who, subject, view) in &views {
        let surface = WorkgraphSurface::Console {
            authenticated_principal: Some(*subject),
            person: None,
            access: Some(view),
        };
        let answer = async |method: &str, params: &Value, spelled: &str| {
            format!(
                "{:?}",
                handle_workgraph_method(
                    Some(&fixture.service),
                    &fixture.admission,
                    surface,
                    method,
                    params,
                )
                .await
            )
            .replace(spelled, "<item>")
        };
        // The rule's condition: the item is read as an id no item holds.
        let read = answer("meta/workgraph/get", &json!({ "id": id }), &id).await;
        let absent = answer(
            "meta/workgraph/get",
            &json!({ "id": unknown_id }),
            &unknown_id,
        )
        .await;
        if read != absent || !absent.starts_with("Err(") {
            wrong.push(format!(
                "control: {who} reads the item as {read} where an id no item holds reads {absent}"
            ));
        }
        for ((what, method, named), (_, _, unheld)) in
            requests(&id).into_iter().zip(requests(&unknown_id))
        {
            let named = answer(method, &named, &id).await;
            let unheld = answer(method, &unheld, &unknown_id).await;
            compared += 1;
            if named != unheld || !unheld.starts_with("Err(") {
                wrong.push(format!(
                    "{what}: {who} reads {named} where an id no item holds reads {unheld}"
                ));
            }
        }
    }
    println!("ROW: {compared} answers compared, {} wrong", wrong.len());
    for line in &wrong {
        println!("ROW: {line}");
    }
    // Nothing else was written: the item stands as the owner left it, its
    // revision and its evidence included.
    let stands = host("meta/workgraph/get", json!({ "id": id })).await?;
    if stands["item"] != added["item"] || !stands.to_string().contains("agent/alpha-side") {
        wrong.push(format!(
            "a request wrote something: the host reads {} where the owner left {}",
            stands["item"], added["item"]
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The warnings a request writes are those of a request naming no member:
/// for every member method, the warning lines the console writes while it
/// answers a request naming a member hidden from its caller equal, name for
/// name, the lines it writes for a name no member holds, and at least one
/// method writes one.
#[tokio::test]
async fn a_request_naming_a_hidden_member_writes_the_warnings_of_one_naming_no_member() -> TestResult
{
    let (_temp_dir, runtime) = runtime("hidden-warns-as-absent").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    runtime.console_schedules().attach(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default())),
        crate::schedule_wiring::ScheduleFiringHostBinding::external_driver(),
    );
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&forking, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );

    let mut differing = Vec::new();
    let mut methods = 0usize;
    let mut writing = 0usize;
    for ((method, hidden), (_, absent)) in member_requests("alpha-side")
        .into_iter()
        .zip(member_requests("alpha-gone"))
    {
        let (_, hidden_log) = crate::test_diagnostics::capture_warnings(console_rpc_as(
            &app,
            Some(&bob),
            method,
            hidden,
        ))
        .await;
        let (_, absent_log) = crate::test_diagnostics::capture_warnings(console_rpc_as(
            &app,
            Some(&bob),
            method,
            absent,
        ))
        .await;
        let hidden_log = hidden_log.replace("alpha-side", "<name>");
        let absent_log = absent_log.replace("alpha-gone", "<name>");
        methods += 1;
        if !absent_log.is_empty() {
            writing += 1;
        }
        let same = hidden_log == absent_log;
        println!("ROW: {method}: {}", if same { "same" } else { "differs" });
        if !same {
            println!("ROW: {method}: hidden {hidden_log}");
            println!("ROW: {method}: absent {absent_log}");
            differing.push(method);
        }
    }
    println!(
        "ROW: {methods} methods, {writing} write a warning for a name no member holds, {} differ: \
         {differing:?}",
        differing.len()
    );
    assert!(
        writing > 0,
        "control: at least one method writes a warning for a name no member holds"
    );
    assert!(
        differing.is_empty(),
        "the warnings written for a hidden member differ from those for a name no member holds: \
         {differing:?}"
    );
    Ok(())
}

/// The same refusal for a private side chat whose name is not its own
/// member id (`team:alpha-side`, seated as `mk--team_calpha-side`): named
/// in the identity form, it is refused to its owner on a goal, on a
/// reassignment and on a break-glass reassignment (`-32602`,
/// `private_member_workgraph_target`). The identity form takes a name: the
/// member's encoded id in it is refused as invalid params on all three.
/// Nothing is bound to the side chat, and the shared member's binding
/// stays where it was.
#[tokio::test]
async fn a_workgraph_binding_on_a_private_side_chat_whose_name_is_not_its_member_id_is_refused()
-> TestResult {
    const MOB: &str = "private-workgraph-owner-member-id";
    const SIDE: &str = "team:alpha-side";
    const SIDE_MEMBER_ID: &str = "mk--team_calpha-side";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", SIDE).await;
    assert!(forked["error"].is_null(), "{forked:#}");
    assert!(
        runtime
            .mob_handle()
            .get_member(&AgentIdentity::from(SIDE_MEMBER_ID))
            .await?
            .is_some(),
        "the side chat is seated under its member id"
    );

    let shared = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/goal/create",
        json!({
            "title": "Alice's goal for the shared agent",
            "target": { "kind": "identity", "identity": "alpha" },
        }),
    )
    .await;
    assert!(
        shared["error"].is_null(),
        "a shared member takes a goal: {shared:#}"
    );
    let binding_id = shared["result"]["attention"]["binding_id"].clone();
    let revision = shared["result"]["item"]["revision"].clone();

    let private_refusal = |answer: &Value| {
        answer["error"]["code"] == json!(-32602)
            && answer["error"]["data"]["kind"] == json!("private_member_workgraph_target")
    };
    let encoded_refusal = |answer: &Value| {
        answer["error"]["code"] == json!(-32602)
            && answer["error"]["data"].is_null()
            && answer["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("reserved encoded roster-id namespace"))
    };
    // The side chat by its name, and by its encoded id.
    for (identity, by_name) in [(SIDE, true), (SIDE_MEMBER_ID, false)] {
        let refused = |answer: &Value| {
            if by_name {
                private_refusal(answer)
            } else {
                encoded_refusal(answer)
            }
        };
        let target = json!({ "kind": "identity", "identity": identity });
        let created = console_rpc_as(
            &app,
            Some(&alice),
            "meta/workgraph/goal/create",
            json!({ "title": "Alice's goal for their side chat", "target": target }),
        )
        .await;
        assert!(
            refused(&created),
            "the owner's goal aimed at their private side chat as {identity} is refused: \
             {created:#}"
        );
        let reassigned = console_rpc_as(
            &app,
            Some(&alice),
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding_id, "expected_revision": revision, "target": target }),
        )
        .await;
        assert!(
            refused(&reassigned),
            "the owner's reassignment onto their private side chat as {identity} is refused: \
             {reassigned:#}"
        );
        let broken = console_rpc_as(
            &app,
            Some(&alice),
            "meta/workgraph/attention/break_glass_reassign",
            json!({
                "binding_id": binding_id,
                "expected_revision": revision,
                "reason": "the shared agent is wedged",
                "target": target,
            }),
        )
        .await;
        assert!(
            refused(&broken),
            "the owner's break-glass reassignment onto their private side chat as {identity} \
             is refused: {broken:#}"
        );
    }

    let listed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/workgraph/attention/list",
        json!({}),
    )
    .await;
    let bound = listed["result"]["attention"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        bound.len(),
        1,
        "only the shared member is bound: {listed:#}"
    );
    assert_eq!(bound[0]["binding_id"], binding_id);
    assert_eq!(bound[0]["target"], shared["result"]["attention"]["target"]);
    Ok(())
}

/// Meerkat's member tools (`member_status`, `retire_member`,
/// `force_cancel_member`, mounted for a member whose profile has mob tools)
/// answer a member private to a person the calling member does not act for
/// exactly as a member the mob does not hold, and change nothing. The
/// owner's own private member reads it as an existing member.
#[tokio::test]
async fn meerkat_member_tools_answer_a_hidden_member_as_an_absent_one() -> TestResult {
    const MOB: &str = "private-member-tools";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let tools = runtime.handle().member_operator_tools_for_test()?;
    let call = |caller: meerkat_core::types::SessionId, tool: &'static str, member: &str| {
        let tools = Arc::clone(&tools);
        let args = json!({ "member_id": member });
        async move {
            let args =
                serde_json::value::RawValue::from_string(args.to_string()).map_err(|error| {
                    meerkat_core::ToolError::invalid_arguments(tool, error.to_string())
                })?;
            tools
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "member-tool-call",
                        name: tool,
                        args: &args,
                    },
                    &meerkat_core::ToolDispatchContext::default()
                        .with_runtime_identity(caller, None),
                )
                .await
        }
    };
    let answer = |outcome: Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>,
                  name: &str| {
        match outcome {
            Ok(outcome) => format!("ok: {outcome:?}"),
            Err(error) => format!("error: {error:?}"),
        }
        .replace(name, "<member>")
    };

    let shared = member_session(&runtime, "alpha").await?;
    for tool in ["member_status", "force_cancel_member", "retire_member"] {
        let hidden = answer(call(shared.clone(), tool, "alpha-side").await, "alpha-side");
        let absent = answer(call(shared.clone(), tool, "alpha-gone").await, "alpha-gone");
        assert_eq!(
            hidden, absent,
            "a shared member's {tool} of a private member answers as for an absent member"
        );
    }
    assert!(
        runtime
            .handle()
            .get_member(&AgentIdentity::from("alpha-side"))
            .await?
            .is_some(),
        "the side chat is still seated"
    );

    let private = member_session(&runtime, "alpha-side").await?;
    let own = answer(
        call(private.clone(), "member_status", "alpha-side").await,
        "alpha-side",
    );
    let absent = answer(
        call(private, "member_status", "alpha-gone").await,
        "alpha-gone",
    );
    assert_ne!(
        own, absent,
        "the owner's own private member reads it as an existing member"
    );
    Ok(())
}

/// A runtime over an injected schedule store (library mode) judges its agent
/// schedule tools with its own mobs and with who its members are private
/// to, as a gateway composition does: the registry the tools are attached
/// with adopts the runtime once its mobs exist. Another agent's tools there
/// list nothing of a private member's schedule, and refuse a target that
/// names the private member.
#[tokio::test]
async fn an_injected_schedule_stores_tools_hide_a_private_members_schedule() -> TestResult {
    const MOB: &str = "private-schedule-library";
    let state = tempfile::tempdir()?;
    let layout = crate::storage_layout::MetaStorageLayout::with_injected_roots(
        state.path().to_path_buf(),
        None,
    );
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(layout.event_log_db())?;
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{MOB}\"\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
         runtime_mode = \"turn_driven\"\nexternal_addressable = true\n\
         [profiles.worker.tools]\ncomms = true\n"
    ))?;
    let store: Arc<dyn meerkat::ScheduleStore> = Arc::new(meerkat::MemoryScheduleStore::new());
    let mut spec = crate::mob_handle_runtime::MobBootstrapSpec::persistent_inner(
        definition,
        storage,
        provenance,
        state.path().to_path_buf(),
        4,
        None,
        false,
        Some(Arc::clone(&store)),
        None,
        None,
        crate::mob_handle_runtime::CapabilityFlags::default(),
        None,
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    let registry = spec
        .schedule_target_registry
        .clone()
        .ok_or("an injected schedule store attaches the agent schedule tools")?;
    let runtime = Box::pin(crate::mob_handle_runtime::MobRuntime::bootstrap(spec)).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&app, Some(&bearer(alice_claims())), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        meerkat::ScheduleService::new(store),
        registry,
    );
    let private = member_session(&runtime, "alpha-side").await?;
    let shared = member_session(&runtime, "alpha").await?;
    let note = "PRIVATE-NOTE: Alice asks for 15% at the salary review.";
    let hidden_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &private,
            "meerkat_schedule_create",
            daily_schedule(
                "PRIVATE-NAME salary review",
                member_schedule_target(MOB, "alpha-side", note),
            ),
        )
        .await?,
    )?;
    let listed = schedule_tool_call(&tools, &shared, "meerkat_schedule_list", json!({})).await?;
    assert!(
        !listed.contains(&hidden_id) && !listed.contains("PRIVATE-"),
        "the shared agent lists nothing of the private member's schedule: {listed}"
    );
    let refused = schedule_tool_call(
        &tools,
        &shared,
        "meerkat_schedule_create",
        daily_schedule(
            "a reminder",
            member_schedule_target(MOB, "alpha-side", note),
        ),
    )
    .await;
    assert!(
        matches!(
            &refused,
            Err(meerkat_core::ToolError::PolicyDenied { denial })
                if denial.code == meerkat::SCHEDULE_TARGET_NOT_A_PEER
        ),
        "the shared agent's schedule into the private member is refused: {refused:?}"
    );
    Ok(())
}

/// A gateway composition's agent schedule tools judge a private member with
/// the runtime's record of who its members are private to, as the
/// composition adopts it (`adopt_schedule_mob_targets`): after the owner
/// closes their side chat, the roster no longer holds it, and its schedule
/// still stays off another agent's list.
#[tokio::test]
async fn a_composed_gateways_schedule_tools_keep_a_closed_side_chats_schedule_hidden() -> TestResult
{
    const MOB: &str = "private-schedule-composed";
    let (_state, runtime, app) = signed_in_unified_runtime(MOB).await?;
    let alice = bearer(alice_claims());
    let forked = fork_on_console(&app, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let registry = crate::schedule_wiring::ScheduleMobTargetRegistry::default();
    crate::gateway_composition::adopt_schedule_mob_targets(&runtime, &service, &registry).await;
    let tools =
        crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(service, registry);
    let private = member_session(runtime.mob_runtime(), "alpha-side").await?;
    let shared = member_session(runtime.mob_runtime(), "alpha").await?;
    let hidden_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &private,
            "meerkat_schedule_create",
            daily_schedule(
                "PRIVATE-NAME salary review",
                member_schedule_target(
                    MOB,
                    "alpha-side",
                    "PRIVATE-NOTE: Alice asks for 15% at the salary review.",
                ),
            ),
        )
        .await?,
    )?;
    let closed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/retire_member",
        json!({ "member_id": "alpha-side" }),
    )
    .await;
    assert!(closed["error"].is_null(), "{closed:#}");
    assert!(
        leaves_the_roster(runtime.mob_runtime(), "alpha-side").await?,
        "the owner closes the side chat"
    );
    let listed = schedule_tool_call(&tools, &shared, "meerkat_schedule_list", json!({})).await?;
    assert!(
        !listed.contains(&hidden_id) && !listed.contains("PRIVATE-"),
        "the closed side chat's schedule stays off the shared agent's list: {listed}"
    );
    Ok(())
}

/// The profile of the members of [`gateway_runtime_hosting_mobs_in`]'s mobs.
const HOSTED_WORKER_PROFILE: &str = r#"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.worker.tools]
comms = true
"#;

/// A console runtime as a gateway composes one over the state directory
/// `state` ([`persistent_gateway_runtime_in`]'s composition), whose host
/// creates a mob beside its launch mob. A launch over an opened store
/// admits its host's create of one, so a row that puts a second mob beside
/// the launch mob makes it as the host, in the place of a member's create.
async fn gateway_runtime_hosting_mobs_in(
    state: &std::path::Path,
    mob_id: &str,
) -> Result<MobRuntime, Box<dyn std::error::Error + Send + Sync>> {
    let layout =
        crate::storage_layout::MetaStorageLayout::with_injected_roots(state.to_path_buf(), None);
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(layout.event_log_db())?;
    let definition = meerkat_mob::MobDefinition::from_toml(&format!(
        "[mob]\nid = \"{mob_id}\"\n{HOSTED_WORKER_PROFILE}"
    ))?;
    let mut spec = crate::MobBootstrapSpec::persistent(
        definition,
        storage,
        provenance,
        state.to_path_buf(),
        4,
    )
    .await
    .map_err(|error| error.to_string())?;
    spec.options.default_llm_client = Some(Arc::new(meerkat_client::TestClient::default()));
    Ok(Box::pin(MobRuntime::bootstrap(spec)).await?)
}

/// The session of the member `member` of the mob `handle` serves.
async fn member_session_in(
    handle: &meerkat_mob::MobHandle,
    member: &str,
) -> Result<meerkat_core::types::SessionId, Box<dyn std::error::Error + Send + Sync>> {
    let identity = AgentIdentity::from(member);
    handle.ensure_member_live(&identity).await?;
    Ok(handle
        .get_member(&identity)
        .await?
        .and_then(|entry| entry.bridge_session_id().cloned())
        .ok_or_else(|| format!("{member} has a session"))?)
}

/// A second mob of `runtime`'s host, with the launch mob's profiles, under
/// the id `mob_id`: its handle.
async fn second_mob(
    runtime: &MobRuntime,
    mob_id: &str,
) -> Result<meerkat_mob::MobHandle, Box<dyn std::error::Error + Send + Sync>> {
    let mobs = runtime
        .agent_mob_mcp_state()
        .ok_or("the runtime hosts the mobs beside its launch mob")?;
    let mut definition = runtime.handle().definition().clone();
    definition.id = meerkat_mob::MobId::from(mob_id);
    let created = mobs.mob_create_definition(definition).await?;
    Ok(mobs.handle_for(&created).await?)
}

/// After a create under a mob's id, a schedule that was aimed at the earlier
/// mob's member private to a person is gone: once the mob's schedules are
/// released and the record of whom its members were private to is forgotten,
/// in that order, the schedule is on no agent's list and it is ended, so it
/// fires nowhere. The name it was aimed at is then held by nobody the
/// private rule knows, which is what the rule reads for a new shared member
/// of that name too.
#[tokio::test]
async fn after_a_release_a_private_members_schedule_is_on_no_list_and_fires_nowhere() -> TestResult
{
    const MOB: &str = "released-private-schedule";
    const OTHER: &str = "released-private-schedule-other";
    let state = tempfile::tempdir()?;
    let runtime = gateway_runtime_hosting_mobs_in(state.path(), MOB).await?;
    let there = second_mob(&runtime, OTHER).await?;
    Box::pin(there.spawn_spec(SpawnMemberSpec::new("worker", "delta"))).await?;
    Box::pin(
        there.spawn_spec(SpawnMemberSpec::new("worker", "gamma").with_labels(
            std::collections::BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                "console-caller:v1:someone".to_string(),
            )]),
        )),
    )
    .await?;
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let registry = crate::schedule_wiring::ScheduleMobTargetRegistry::default();
    registry.adopt_mob_runtime(
        &runtime,
        &crate::member_key::DefaultMob::new(runtime.handle().mob_id().clone()),
    );
    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        service.clone(),
        registry.clone(),
    );
    let gamma = member_session_in(&there, "gamma").await?;
    let delta = member_session_in(&there, "delta").await?;
    let host = meerkat_core::types::SessionId::new();
    let private_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &gamma,
            "meerkat_schedule_create",
            daily_schedule(
                "EARLIER-NAME salary review",
                member_schedule_target(OTHER, "gamma", "EARLIER-NOTE: ask for the review."),
            ),
        )
        .await?,
    )?;
    for (who, session) in [("a shared member of its mob", &delta), ("the host", &host)] {
        let listed =
            schedule_tool_call(&tools, session, "meerkat_schedule_list", json!({})).await?;
        assert!(
            !listed.contains(&private_id) && !listed.contains("EARLIER-"),
            "before the create, {who} lists nothing of the private member's schedule: {listed}"
        );
    }

    // The earlier mob's private member is gone, and a create under the id
    // releases the schedules kept under it. A create leaves the record of
    // whom the mob's members were private to; the row forgets it itself
    // after the release, so that what it shows next does not rest on that
    // record: nothing of the schedule is left to be listed.
    there.retire(AgentIdentity::from("gamma")).await?;
    for _ in 0..50 {
        if there
            .get_member(&AgentIdentity::from("gamma"))
            .await?
            .is_none()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    crate::schedule_wiring::MobAgentSchedules::new(service.clone(), registry.clone())
        .release_mob(&meerkat_mob::MobId::from(OTHER))
        .await
        .map_err(|error| error.to_string())?;
    runtime.private_owners().forget_mob_in_tests(OTHER);

    for (who, session) in [("a shared member of its mob", &delta), ("the host", &host)] {
        let listed =
            schedule_tool_call(&tools, session, "meerkat_schedule_list", json!({})).await?;
        assert!(
            !listed.contains(&private_id) && !listed.contains("EARLIER-"),
            "after the create, {who} lists nothing of the earlier private member's schedule: \
             {listed}"
        );
    }
    let ended = service
        .get(&meerkat::ScheduleId::parse(&private_id)?)
        .await
        .map_err(|error| error.to_string())?;
    assert_eq!(
        ended.phase,
        meerkat::SchedulePhase::Deleted,
        "the earlier private member's schedule is ended, so it fires nowhere"
    );
    Ok(())
}

// Caller label keys Core reserves for runtime facts, on the two member
// creation roads a caller who is not the host reaches: a person's
// `meta/ensure_member` on the console, and an agent's spawn tools. Core's
// rule (`meerkat_core::validate_public_labels`) names the mob discovery
// labels and the `meerkat` namespace, without regard to letter case.

/// One key of each class Core's label rule refuses beyond the keys only
/// Meta writes, and the forms the rule covers beyond the plain keys: another
/// letter case and the bare namespace token.
const CORE_RESERVED_LABEL_KEYS: [&str; 8] = [
    "role",
    "mob_id",
    "meerkat_id",
    "meerkat.runtime_id",
    "Role",
    "MOB_ID",
    "Agent_Identity",
    "meerkat",
];

fn core_reserved_label_refusal(key: &str) -> String {
    format!("metadata label key '{key}' is reserved for Meerkat-owned runtime facts")
}

/// A person's member creation on the console does not carry a label key
/// Core reserves: `meta/ensure_member` answers invalid params with Core's
/// own message, naming the key, and seats nothing.
#[tokio::test]
async fn console_member_creation_refuses_the_label_keys_core_reserves() -> TestResult {
    let (_temp_dir, runtime) = runtime("core-reserved-console-labels").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());

    let mut wrong = Vec::new();
    for (index, key) in CORE_RESERVED_LABEL_KEYS.into_iter().enumerate() {
        let member = format!("eve-{index}");
        let answer = console_rpc_as(
            &app,
            Some(&alice),
            "meta/ensure_member",
            json!({
                "role": "worker",
                "agent_identity": member,
                "labels": { key: "public" },
            }),
        )
        .await;
        let seated = runtime
            .handle()
            .get_member(&AgentIdentity::from(member.as_str()))
            .await?
            .is_some();
        let refused = answer["error"]["code"] == json!(-32602)
            && answer["error"]["message"] == json!(core_reserved_label_refusal(key));
        if !refused || seated {
            wrong.push(format!(
                "label '{key}' on '{member}': seated = {seated}; answered {answer}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "console member creation did not refuse the keys as Core's rule answers:\n{}",
        wrong.join("\n")
    );
    Ok(())
}

/// The by-id verbs of an agent's schedule tools, asked about `schedule_id`.
fn schedule_verbs_by_id(schedule_id: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "meerkat_schedule_get",
            json!({ "schedule_id": schedule_id }),
        ),
        (
            "meerkat_schedule_occurrences",
            json!({ "schedule_id": schedule_id }),
        ),
        (
            "meerkat_schedule_update",
            json!({ "schedule_id": schedule_id, "name": "renamed from another mob" }),
        ),
        (
            "meerkat_schedule_pause",
            json!({ "schedule_id": schedule_id }),
        ),
        (
            "meerkat_schedule_resume",
            json!({ "schedule_id": schedule_id }),
        ),
        (
            "meerkat_schedule_delete",
            json!({ "schedule_id": schedule_id }),
        ),
    ]
}

/// On a host that serves several mobs an agent's schedule tools show its own
/// mob's schedules. A schedule that names another mob is not on its list,
/// and every verb that names it by its id answers it exactly as it answers
/// an id no schedule holds, and changes nothing: in each form a schedule
/// names a mob's member (the member, and a session the member holds). The
/// other mob's own agent lists and reads it, and a caller whose turn no
/// member's session makes sees both mobs' schedules, as before.
#[tokio::test]
async fn an_agents_schedule_tools_show_the_schedules_of_its_own_mob_alone() -> TestResult {
    const MOB: &str = "mob-scoped-schedule-reads";
    const OTHER: &str = "mob-scoped-schedule-reads-other";
    let state = tempfile::tempdir()?;
    let runtime = gateway_runtime_hosting_mobs_in(state.path(), MOB).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let there = second_mob(&runtime, OTHER).await?;
    Box::pin(there.spawn_spec(SpawnMemberSpec::new("worker", "beta"))).await?;
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let tools = crate::schedule_wiring::agent_schedule_tools_over_runtime_for_test(
        service.clone(),
        &runtime,
    );
    let alpha = member_session(&runtime, "alpha").await?;
    let beta = member_session_in(&there, "beta").await?;
    let host = meerkat_core::types::SessionId::new();

    let own_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &alpha,
            "meerkat_schedule_create",
            daily_schedule(
                "Standup of the launch mob",
                member_schedule_target(MOB, "alpha", "Post the standup notes."),
            ),
        )
        .await?,
    )?;
    let other_id = created_schedule_id(
        &schedule_tool_call(
            &tools,
            &beta,
            "meerkat_schedule_create",
            daily_schedule(
                "OTHER-MOB-NAME inventory",
                member_schedule_target(OTHER, "beta", "OTHER-MOB-NOTE: count the stock."),
            ),
        )
        .await?,
    )?;
    // A schedule that names the other mob's member by the session it holds.
    let by_session_id = service
        .create(meerkat::CreateScheduleRequest {
            name: Some("OTHER-MOB-NAME by session".to_owned()),
            description: None,
            trigger: meerkat::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
            },
            target: meerkat::TargetBinding::session(meerkat::SessionTargetBinding::ExactSession {
                session_id: beta.clone(),
                action: meerkat::ScheduledSessionAction::Prompt {
                    prompt: meerkat_core::ContentInput::Text("OTHER-MOB-NOTE: count again.".into()),
                    system_prompt: None,
                    render_metadata: None,
                    skill_refs: Vec::new(),
                    additional_instructions: Vec::new(),
                },
            }),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await?
        .schedule_id
        .to_string();

    let listed = schedule_tool_call(&tools, &alpha, "meerkat_schedule_list", json!({})).await?;
    assert!(
        listed.contains(&own_id)
            && !listed.contains(&other_id)
            && !listed.contains(&by_session_id)
            && !listed.contains("OTHER-MOB-"),
        "the launch mob's agent lists its own mob's schedule and nothing of the other mob's: \
         {listed}"
    );
    let absent_id = meerkat::ScheduleId::new().to_string();
    for hidden_id in [&other_id, &by_session_id] {
        for ((verb, hidden), (_, absent)) in schedule_verbs_by_id(hidden_id)
            .into_iter()
            .zip(schedule_verbs_by_id(&absent_id))
        {
            let hidden_answer = schedule_tool_call(&tools, &alpha, verb, hidden.clone()).await;
            let absent_answer = schedule_tool_call(&tools, &alpha, verb, absent).await;
            assert_eq!(
                schedule_answer(&hidden_answer, hidden_id),
                schedule_answer(&absent_answer, &absent_id),
                "{verb} {hidden} answers another mob's schedule as an id no schedule holds"
            );
        }
    }

    let others = schedule_tool_call(&tools, &beta, "meerkat_schedule_list", json!({})).await?;
    assert!(
        others.contains(&other_id) && others.contains(&by_session_id) && !others.contains(&own_id),
        "the other mob's agent lists its own mob's schedules, unchanged, and not the launch \
         mob's: {others}"
    );
    let read = schedule_tool_call(
        &tools,
        &beta,
        "meerkat_schedule_get",
        json!({ "schedule_id": other_id }),
    )
    .await?;
    assert!(
        read.contains("OTHER-MOB-NAME inventory") && read.contains("\"phase\":\"active\""),
        "the other mob's agent reads its schedule, unchanged by the launch mob's calls: {read}"
    );
    let hosts = schedule_tool_call(&tools, &host, "meerkat_schedule_list", json!({})).await?;
    assert!(
        hosts.contains(&own_id) && hosts.contains(&other_id) && hosts.contains(&by_session_id),
        "a caller whose turn no member's session makes lists every mob's schedules: {hosts}"
    );
    Ok(())
}

/// One schedule in each form a schedule names no mob, made on `service`
/// beside an agent's tools and named `NO-MOB-<form>`: an identity target
/// that gives a name alone, a host runnable that is no announcement source's
/// runner, and a session no roster knows. Their ids. The runner of an
/// announcement source is the host's own: no agent's schedule tools list or
/// read one, whatever it names.
async fn schedules_that_name_no_mob(
    service: &meerkat::ScheduleService,
) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    let prompt = || meerkat::ScheduledSessionAction::Prompt {
        prompt: meerkat_core::ContentInput::Text("NO-MOB-NOTE: check in.".into()),
        system_prompt: None,
        render_metadata: None,
        skill_refs: Vec::new(),
        additional_instructions: Vec::new(),
    };
    let runnable =
        |params: Value| -> Result<meerkat::TargetBinding, Box<dyn std::error::Error + Send + Sync>> {
            Ok(meerkat::TargetBinding::host_runnable(
                meerkat::HostRunnableTargetBinding {
                    runnable: meerkat::HostRunnableName::parse("announcements.collect")
                        .map_err(|error| format!("{error:?}"))?,
                    params: Some(
                        meerkat::HostRunnableParams::try_from(params)
                            .map_err(|error| error.to_string())?,
                    ),
                },
            ))
        };
    let no_labels = std::collections::BTreeMap::new();
    let forms = [
        (
            "NO-MOB-identity",
            meerkat::TargetBinding::identity(meerkat::IdentityTargetBinding::resumable(
                "alpha",
                prompt(),
            )),
            no_labels.clone(),
        ),
        (
            "NO-MOB-runnable",
            runnable(json!({ "report": "weekly" }))?,
            no_labels.clone(),
        ),
        (
            "NO-MOB-session",
            meerkat::TargetBinding::session(meerkat::SessionTargetBinding::ExactSession {
                session_id: meerkat_core::types::SessionId::new(),
                action: prompt(),
            }),
            no_labels,
        ),
    ];
    let mut ids = Vec::new();
    for (name, target, labels) in forms {
        ids.push(
            service
                .create(meerkat::CreateScheduleRequest {
                    name: Some(name.to_owned()),
                    description: None,
                    trigger: meerkat::TriggerSpec::Once {
                        due_at_utc: chrono::Utc::now() + chrono::Duration::days(1),
                    },
                    target,
                    misfire_policy: meerkat::MisfirePolicy::default(),
                    overlap_policy: meerkat::OverlapPolicy::default(),
                    missing_target_policy: meerkat::MissingTargetPolicy::default(),
                    labels,
                    planning_horizon_days: Some(1),
                    planning_horizon_occurrences: Some(1),
                })
                .await?
                .schedule_id
                .to_string(),
        );
    }
    Ok(ids)
}

/// That `caller`'s schedule tools show it none of the schedules `hidden_ids`:
/// its list holds none of them, and every verb that names one by its id
/// answers it exactly as it answers an id no schedule holds.
async fn assert_schedules_absent_to(
    tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
    who: &str,
    caller: &meerkat_core::types::SessionId,
    hidden_ids: &[String],
) -> TestResult {
    let listed = schedule_tool_call(tools, caller, "meerkat_schedule_list", json!({})).await?;
    assert!(
        hidden_ids.iter().all(|id| !listed.contains(id)) && !listed.contains("NO-MOB-"),
        "{who} lists no schedule that names no mob: {listed}"
    );
    let absent_id = meerkat::ScheduleId::new().to_string();
    for hidden_id in hidden_ids {
        for ((verb, hidden), (_, absent)) in schedule_verbs_by_id(hidden_id)
            .into_iter()
            .zip(schedule_verbs_by_id(&absent_id))
        {
            let hidden_answer = schedule_tool_call(tools, caller, verb, hidden.clone()).await;
            let absent_answer = schedule_tool_call(tools, caller, verb, absent).await;
            assert_eq!(
                schedule_answer(&hidden_answer, hidden_id),
                schedule_answer(&absent_answer, &absent_id),
                "{verb} {hidden} answers {who} a schedule that names no mob as an id no \
                 schedule holds"
            );
        }
    }
    Ok(())
}

/// A schedule that names no mob is the default mob's on an agent's schedule
/// tools, in each form such a schedule has (an identity target that gives a
/// name alone, a host runnable that is no announcement source's runner, a
/// session no roster knows). An agent of another mob of the host does
/// not list it, and every verb that names it by its id answers it exactly as
/// it answers an id no schedule holds, and changes nothing. The default
/// mob's agent lists and reads it, unchanged, and so does a caller whose
/// turn no member's session makes.
#[tokio::test]
async fn a_schedule_that_names_no_mob_is_the_default_mobs_on_an_agents_schedule_tools() -> TestResult
{
    const MOB: &str = "no-mob-schedule-reads";
    const OTHER: &str = "no-mob-schedule-reads-other";
    let state = tempfile::tempdir()?;
    let runtime = gateway_runtime_hosting_mobs_in(state.path(), MOB).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let there = second_mob(&runtime, OTHER).await?;
    Box::pin(there.spawn_spec(SpawnMemberSpec::new("worker", "beta"))).await?;
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    let tools = crate::schedule_wiring::agent_schedule_tools_over_runtime_for_test(
        service.clone(),
        &runtime,
    );
    let alpha = member_session(&runtime, "alpha").await?;
    let beta = member_session_in(&there, "beta").await?;
    let host = meerkat_core::types::SessionId::new();
    let no_mob_ids = schedules_that_name_no_mob(&service).await?;

    assert_schedules_absent_to(&tools, "another mob's agent", &beta, &no_mob_ids).await?;

    for (who, session) in [
        ("the default mob's agent", &alpha),
        ("a caller whose turn no member's session makes", &host),
    ] {
        let listed =
            schedule_tool_call(&tools, session, "meerkat_schedule_list", json!({})).await?;
        assert!(
            no_mob_ids.iter().all(|id| listed.contains(id)),
            "{who} lists every schedule that names no mob: {listed}"
        );
    }
    for id in &no_mob_ids {
        let read = schedule_tool_call(
            &tools,
            &alpha,
            "meerkat_schedule_get",
            json!({ "schedule_id": id }),
        )
        .await?;
        assert!(
            read.contains("NO-MOB-") && read.contains("\"phase\":\"active\""),
            "the default mob's agent reads the schedule, unchanged by the other mob's calls: \
             {read}"
        );
    }
    Ok(())
}

/// While an agent's schedule tools do not know the host's default mob, a
/// schedule that names no mob is no mob's: no agent of any mob lists it, and
/// every verb that names it by its id answers each of them exactly as it
/// answers an id no schedule holds. A caller whose turn no member's session
/// makes sees it, as before.
#[tokio::test]
async fn a_schedule_that_names_no_mob_is_on_no_agents_tools_while_the_default_mob_is_not_known()
-> TestResult {
    const MOB: &str = "no-mob-schedule-unknown-default";
    const OTHER: &str = "no-mob-schedule-unknown-default-other";
    let state = tempfile::tempdir()?;
    let runtime = gateway_runtime_hosting_mobs_in(state.path(), MOB).await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let there = second_mob(&runtime, OTHER).await?;
    Box::pin(there.spawn_spec(SpawnMemberSpec::new("worker", "beta"))).await?;
    let service = meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::new()));
    // The registry reads the runtime's mobs and is told no default mob.
    let registry = crate::schedule_wiring::ScheduleMobTargetRegistry::default();
    registry.set_mob_state(runtime.agent_mob_mcp_state());
    let tools = crate::schedule_wiring::agent_schedule_tools_over_registry_for_test(
        service.clone(),
        registry,
    );
    let alpha = member_session(&runtime, "alpha").await?;
    let beta = member_session_in(&there, "beta").await?;
    let host = meerkat_core::types::SessionId::new();
    let no_mob_ids = schedules_that_name_no_mob(&service).await?;

    assert_schedules_absent_to(&tools, "the launch mob's agent", &alpha, &no_mob_ids).await?;
    assert_schedules_absent_to(&tools, "another mob's agent", &beta, &no_mob_ids).await?;

    let hosts = schedule_tool_call(&tools, &host, "meerkat_schedule_list", json!({})).await?;
    assert!(
        no_mob_ids.iter().all(|id| hosts.contains(id)),
        "a caller whose turn no member's session makes lists every schedule that names no \
         mob: {hosts}"
    );
    Ok(())
}

/// The labels only Meta writes, each in another letter case, with the label
/// it differs from.
const META_LABEL_CASE_VARIANTS: [(&str, &str); 4] = [
    ("Side_Chat_Of", "side_chat_of"),
    ("SIDE_CHAT_OF_SESSION", "side_chat_of_session"),
    ("Side_Chat_Creator", "side_chat_creator"),
    ("Console.Private_To", "console.private_to"),
];

fn meta_label_case_variant_refusal(key: &str, reserved: &str) -> String {
    format!(
        "labels.{key} is refused: its key differs only by letter case from the reserved label '{reserved}', which only Meta writes; a caller may not supply it"
    )
}

/// A label key that differs only by letter case from a label only Meta
/// writes is refused on both roads, naming the label it differs from, and
/// nothing is seated: a near miss of a reserved label is refused, not
/// stored. A case variant of `agent_identity` is one of the names Core
/// reserves and gets Core's message.
#[tokio::test]
async fn a_case_variant_of_a_label_only_meta_writes_is_refused_on_both_roads() -> TestResult {
    const MOB: &str = "meta-label-case-variants";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let app = console_json_router_with_state(enforced_console(&runtime, None));
    let alice = bearer(alice_claims());
    let mut wrong = Vec::new();

    // A person, through the console's `meta/ensure_member`.
    let console_cases = META_LABEL_CASE_VARIANTS
        .map(|(key, reserved)| (key, meta_label_case_variant_refusal(key, reserved)))
        .into_iter()
        .chain([(
            "Agent_Identity",
            core_reserved_label_refusal("Agent_Identity"),
        )]);
    for (index, (key, refusal)) in console_cases.enumerate() {
        let member = format!("eve-{index}");
        let answer = console_rpc_as(
            &app,
            Some(&alice),
            "meta/ensure_member",
            json!({
                "role": "worker",
                "agent_identity": member,
                "labels": { key: "alpha" },
            }),
        )
        .await;
        let seated = runtime
            .handle()
            .get_member(&AgentIdentity::from(member.as_str()))
            .await?
            .is_some();
        let refused = answer["error"]["code"] == json!(-32602)
            && answer["error"]["message"] == json!(refusal);
        if !refused || seated {
            wrong.push(format!(
                "console: label '{key}' on '{member}': seated = {seated}; error answered: {}",
                answer["error"]
            ));
        }
    }

    // An agent, through its spawn tools.
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let session = member_session(&runtime, "alpha").await?;
    for (key, reserved) in META_LABEL_CASE_VARIANTS {
        let refusal = meta_label_case_variant_refusal(key, reserved);
        let calls = [
            (
                "mob_spawn_member",
                json!({
                    "mob_id": MOB,
                    "member_id": "eve",
                    "profile": "worker",
                    "labels": { key: "alpha" },
                }),
            ),
            (
                "spawn_many_members",
                json!({
                    "members": [
                        { "member_id": "eve", "profile": "worker", "labels": { key: "alpha" } },
                    ],
                }),
            ),
        ];
        for (tool, args) in calls {
            let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
            let wrapper = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
                tools.clone(),
                overrides.clone(),
                &runtime,
                session.clone(),
            );
            let outcome = tokio::time::timeout(
                std::time::Duration::from_mins(1),
                agent_tool_call(&wrapper, tool, args),
            )
            .await;
            let refused = matches!(
                &outcome,
                Ok(Err(meerkat_core::ToolError::InvalidArguments { name, reason }))
                    if name == tool && *reason == refusal
            );
            if !refused || !tools.calls().is_empty() {
                wrong.push(format!(
                    "agent: {tool} with label '{key}': meerkat's tools that ran = {:?}; answered {}",
                    tools.calls(),
                    match &outcome {
                        Ok(Ok(_)) => "a result".to_string(),
                        Ok(Err(error)) => format!("{error:?}"),
                        Err(_) => "nothing within a minute".to_string(),
                    }
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a label key that differs only by letter case from a reserved one was not refused:\n{}",
        wrong.join("\n")
    );
    Ok(())
}

/// An agent's spawn tools refuse a label key Core reserves, as invalid
/// arguments with Core's own message, naming the key, before meerkat's tool
/// runs: in a spawn's own labels and in those of a `members` entry.
#[tokio::test]
async fn an_agents_spawn_tools_refuse_the_label_keys_core_reserves() -> TestResult {
    const MOB: &str = "core-reserved-agent-labels";
    let state = tempfile::tempdir()?;
    let runtime = persistent_gateway_runtime_in(state.path(), MOB, "", "").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let overrides = runtime
        .implicit_delegate_retirement_overrides()
        .ok_or("the runtime installs the agent mob tools")?;
    let session = member_session(&runtime, "alpha").await?;

    let mut wrong = Vec::new();
    for key in CORE_RESERVED_LABEL_KEYS {
        let calls = [
            (
                "mob_spawn_member",
                json!({
                    "mob_id": MOB,
                    "member_id": "eve",
                    "profile": "worker",
                    "labels": { key: "public" },
                }),
            ),
            (
                "spawn_member",
                json!({
                    "member_id": "eve",
                    "profile": "worker",
                    "labels": { key: "public" },
                }),
            ),
            (
                "spawn_many_members",
                json!({
                    "members": [
                        { "member_id": "eve-plain", "profile": "worker" },
                        { "member_id": "eve", "profile": "worker", "labels": { key: "public" } },
                    ],
                }),
            ),
        ];
        // `delegate` and `fork_off` carry labels the same way.
        let more = [
            (
                "delegate",
                json!({ "task": "Count the herons.", "labels": { key: "public" } }),
            ),
            (
                "fork_off",
                json!({ "task": "Count the herons.", "labels": { key: "public" } }),
            ),
        ];
        for (tool, args) in calls.into_iter().chain(more) {
            let tools = OwnedMemberTools::new(runtime.handle(), "alpha");
            let wrapper = crate::mob_handle_runtime::agent_mob_tool_wrapper_as_member_for_test(
                tools.clone(),
                overrides.clone(),
                &runtime,
                session.clone(),
            );
            let outcome = tokio::time::timeout(
                std::time::Duration::from_mins(1),
                agent_tool_call(&wrapper, tool, args),
            )
            .await;
            let refused = matches!(
                &outcome,
                Ok(Err(meerkat_core::ToolError::InvalidArguments { name, reason }))
                    if name == tool && *reason == core_reserved_label_refusal(key)
            );
            if !refused || !tools.calls().is_empty() {
                wrong.push(format!(
                    "{tool} with label '{key}': meerkat's tools that ran = {:?}; answered {}",
                    tools.calls(),
                    match &outcome {
                        Ok(Ok(_)) => "a result".to_string(),
                        Ok(Err(error)) => format!("{error:?}"),
                        Err(_) => "nothing within a minute".to_string(),
                    }
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "an agent's spawn tools did not refuse the keys as Core's rule answers:\n{}",
        wrong.join("\n")
    );
    Ok(())
}

/// The host's own member creation takes a `role` label, as before: a host
/// labels its own members as it likes beyond the keys only Meta writes (the
/// Rust `spawn`, and the SDK gateway's `meta/ensure_member`, which the
/// host's own process calls). The stricter check is for a caller who is not
/// the host.
#[tokio::test]
async fn the_hosts_own_member_creation_takes_a_role_label() -> TestResult {
    let (_state, runtime, _app) = signed_in_unified_runtime("host-role-labels").await?;
    let labels = BTreeMap::from([
        ("role".to_string(), "team".to_string()),
        ("mob_id".to_string(), "blue".to_string()),
    ]);
    runtime
        .spawn(SpawnMemberSpec::new("worker", AgentIdentity::from("eve")).with_labels(labels))
        .await?;
    assert_eq!(
        roster_labels(&runtime.mob_handle(), "eve")
            .await?
            .get("role"),
        Some(&"team".to_string()),
        "the Rust spawn seats the member with the host's label"
    );

    let request = json!({
        "jsonrpc": "2.0",
        "id": "host-role",
        "method": "meta/ensure_member",
        "params": {
            "role": "worker",
            "agent_identity": "frank",
            "labels": { "role": "team", "meerkat_id": "blue" },
        },
    })
    .to_string();
    let raw = crate::rpc::handle_unified_rpc_json(
        &runtime,
        &request,
        std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await;
    let answer: Value = serde_json::from_str(&raw)?;
    assert!(answer["error"].is_null(), "{answer:#}");
    assert_eq!(
        roster_labels(&runtime.mob_handle(), "frank")
            .await?
            .get("role"),
        Some(&"team".to_string()),
        "the SDK gateway's ensure_member seats the member with the host's label"
    );
    Ok(())
}

/// `meta/input_facts` reads the notice and acknowledgement facts of an input
/// from one of the identity's own sessions, so it needs the per-agent view
/// grant on that identity, exactly as `meta/send_status` does: an unmapped
/// method would be exempt from the access gate and advertised to every
/// caller.
#[test]
fn input_facts_is_gated_by_the_agent_view_grant_on_its_identity() {
    let identity = "personal:alice";
    let params = json!({
        "identity": identity,
        "session_id": "019a0000-0000-7000-8000-000000000000",
        "input_id": "019a0000-0000-7000-8000-000000000001",
    });
    assert_eq!(
        console_rpc_access_requirements("meta/input_facts", &params),
        Some(vec![(
            ACTION_AGENT_VIEW,
            ConsoleRequirementTarget::from(identity)
        )]),
    );
    assert_eq!(
        console_rpc_access_requirements("meta/input_facts", &params),
        console_rpc_access_requirements("meta/send_status", &params),
        "input_facts and send_status must carry identical access requirements"
    );
}

/// A caller a private member is hidden from is answered by
/// `meta/input_facts` exactly as by `meta/send_status` for the same member
/// and the same parameters: the two whole answers are equal with nothing
/// replaced, so the read tells such a caller nothing the status read does
/// not. The member's owner is answered by the read itself: for a session the
/// member never had, with the status read's own refusal.
#[tokio::test]
async fn input_facts_answers_a_hidden_member_as_send_status_does() -> TestResult {
    let (_temp_dir, runtime) = runtime("hidden-input-facts").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let alice = bearer(alice_claims());
    let bob = bearer(bob_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&forking, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );
    let params = json!({
        "identity": "alpha-side",
        "session_id": "01a1b8c0-96e4-71d4-8671-d7a73527e863",
        "input_id": "00000000-0000-4000-8000-000000000001",
    });

    let hidden_status = console_rpc_as(&app, Some(&bob), "meta/send_status", params.clone()).await;
    let hidden_facts = console_rpc_as(&app, Some(&bob), "meta/input_facts", params.clone()).await;
    assert!(
        !hidden_status["error"].is_null(),
        "control: the status read refuses a caller the member is hidden from: {hidden_status:#}"
    );
    assert_eq!(
        hidden_facts.to_string(),
        hidden_status.to_string(),
        "meta/input_facts answers a caller the member is hidden from as meta/send_status does"
    );

    let owners_status =
        console_rpc_as(&app, Some(&alice), "meta/send_status", params.clone()).await;
    let owners_facts = console_rpc_as(&app, Some(&alice), "meta/input_facts", params).await;
    assert_ne!(
        owners_status.to_string(),
        hidden_status.to_string(),
        "control: the status read answers the member's owner for the member: {owners_status:#}"
    );
    assert!(
        !owners_status["error"].is_null(),
        "control: the member never had the session: {owners_status:#}"
    );
    assert_eq!(
        owners_facts["error"], owners_status["error"],
        "meta/input_facts refuses a session the member never had as meta/send_status does: \
         {owners_facts:#}"
    );
    Ok(())
}

/// The console advertises `meta/input_facts` where it advertises
/// `meta/send_status`: with an identity runtime, and not without one.
#[tokio::test]
async fn the_console_advertises_input_facts_where_it_advertises_send_status() -> TestResult {
    let (_temp_dir, runtime) = runtime("advertised-input-facts").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let alice = bearer(alice_claims());
    let without_identities = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&without_identities, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let with_identities = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );
    for (console, app, served) in [
        ("with an identity runtime", &with_identities, true),
        ("without an identity runtime", &without_identities, false),
    ] {
        let capabilities = console_rpc_as(app, Some(&alice), "meta/capabilities", json!({})).await;
        let methods = capabilities["result"]["methods"]
            .as_array()
            .ok_or("the capabilities list the methods")?;
        let advertised = |method: &str| methods.iter().any(|candidate| candidate == method);
        assert_eq!(
            advertised("meta/send_status"),
            served,
            "control: a console {console}: {methods:?}"
        );
        assert_eq!(
            advertised("meta/input_facts"),
            served,
            "a console {console} advertises meta/input_facts as it does meta/send_status: \
             {methods:?}"
        );
    }
    Ok(())
}

/// A console schedule defines a later send, and a later send carries no
/// urgent notice: a schedule created with `"notice": "urgent"` is refused as
/// invalid params, naming the parameter, and no schedule is defined, so the
/// content is never sent later as ordinary work.
#[tokio::test]
async fn a_console_schedule_refuses_a_notice_and_defines_nothing() -> TestResult {
    let (_temp_dir, runtime) = runtime("schedule-refuses-a-notice").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    runtime.console_schedules().attach(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default())),
        crate::schedule_wiring::ScheduleFiringHostBinding::external_driver(),
    );
    let alice = bearer(alice_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&forking, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );

    let refused = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/create",
        json!({
            "identity": "alpha-side",
            "content": "Stop the rollout.",
            "trigger": {
                "type": "interval",
                "start_at_utc": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                "every_seconds": 3600,
            },
            "name": "Urgent later",
            "notice": "urgent",
        }),
    )
    .await;
    assert_eq!(
        refused["error"]["code"],
        json!(-32602),
        "a schedule with a notice is refused: {refused:#}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("notice")),
        "the refusal names the parameter: {refused:#}"
    );
    let listed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/list",
        json!({ "identity": "alpha-side" }),
    )
    .await;
    assert!(listed["error"].is_null(), "{listed:#}");
    assert!(
        !listed.to_string().contains("Urgent later"),
        "the refused schedule is not defined: {listed:#}"
    );
    Ok(())
}

/// A change of a console schedule carries no urgent notice either: an update
/// with `"notice": "urgent"` is refused as invalid params, naming the
/// parameter, and the schedule keeps the content and the name it had. The
/// same update without the parameter changes them.
#[tokio::test]
async fn a_console_schedule_update_refuses_a_notice_and_changes_nothing() -> TestResult {
    let (_temp_dir, runtime) = runtime("schedule-update-refuses-a-notice").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    runtime.console_schedules().attach(
        meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default())),
        crate::schedule_wiring::ScheduleFiringHostBinding::external_driver(),
    );
    let alice = bearer(alice_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&forking, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );
    let created = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/create",
        json!({
            "identity": "alpha-side",
            "content": "Post the morning summary.",
            "trigger": {
                "type": "interval",
                "start_at_utc": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
                "every_seconds": 3600,
            },
            "name": "Morning summary",
        }),
    )
    .await;
    assert!(created["error"].is_null(), "{created:#}");
    let schedule_id = created["result"]["schedule_id"].clone();
    assert!(schedule_id.is_string(), "{created:#}");
    let listed = || async {
        console_rpc_as(
            &app,
            Some(&alice),
            "meta/schedule/list",
            json!({ "identity": "alpha-side" }),
        )
        .await
        .to_string()
    };

    let refused = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/update",
        json!({
            "identity": "alpha-side",
            "schedule_id": schedule_id,
            "content": "Stop the rollout.",
            "name": "Urgent later",
            "notice": "urgent",
        }),
    )
    .await;
    assert_eq!(
        refused["error"]["code"],
        json!(-32602),
        "an update with a notice is refused: {refused:#}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("notice")),
        "the refusal names the parameter: {refused:#}"
    );
    let after_the_refusal = listed().await;
    assert!(
        after_the_refusal.contains("Morning summary")
            && !after_the_refusal.contains("Urgent later"),
        "the schedule is what it was: {after_the_refusal}"
    );

    let changed = console_rpc_as(
        &app,
        Some(&alice),
        "meta/schedule/update",
        json!({
            "identity": "alpha-side",
            "schedule_id": schedule_id,
            "content": "Post the evening summary.",
            "name": "Evening summary",
        }),
    )
    .await;
    assert!(
        changed["error"].is_null(),
        "control: the same update without the parameter is taken: {changed:#}"
    );
    assert!(
        listed().await.contains("Evening summary"),
        "control: the update changed the schedule"
    );
    Ok(())
}

/// A recovery of a Console send takes the send's identity, origin and key
/// and nothing else: a recovery that carries `notice` is refused as invalid
/// params, naming the field, where the same recovery without it is answered
/// by the method (no send of the caller has the key). A recovery therefore
/// never reads a notice mark, and none can be offered to it.
#[tokio::test]
async fn a_console_send_recovery_refuses_a_notice_field() -> TestResult {
    let (_temp_dir, runtime) = runtime("recovery-refuses-a-notice").await?;
    seeded_member(&runtime, "worker", "alpha", &[]).await?;
    let alice = bearer(alice_claims());
    let forking = console_json_router_with_state(enforced_console(&runtime, None));
    let forked = fork_on_console(&forking, Some(&alice), "alpha", "alpha-side").await;
    assert!(forked["error"].is_null(), "{forked:#}");
    let memory_dir = tempfile::tempdir()?;
    let app = console_json_router_with_state(
        fully_composed_console(&runtime, "alpha-side", memory_dir.path()).await?,
    );
    let recovery = json!({
        "identity": "alpha-side",
        "origin": "console",
        "idempotency_key": "never-sent",
    });

    let unmarked = console_rpc_as(
        &app,
        Some(&alice),
        "meta/console/recover_send",
        recovery.clone(),
    )
    .await;
    assert_eq!(
        unmarked["error"]["data"]["kind"],
        json!("send_not_found"),
        "control: the method answers a recovery without the field: {unmarked:#}"
    );
    let mut marked = recovery;
    marked["notice"] = json!("urgent");
    let refused = console_rpc_as(&app, Some(&alice), "meta/console/recover_send", marked).await;
    assert_eq!(
        refused["error"]["code"],
        json!(-32602),
        "a recovery with a notice field is refused: {refused:#}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("notice")),
        "the refusal names the field: {refused:#}"
    );
    Ok(())
}
