//! End-to-end tests for the optional ABAC access-control layer:
//! per-principal console experience filtering, RPC enforcement, the
//! live admin surface, and SSE route gating.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use futures::StreamExt;
use meerkat::{AgentFactory, Config, build_ephemeral_service};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmError, LlmRequest, TestClient};
use meerkat_core::types::HandlingMode;
// meerkat 0.7: the MeerkatId alias was deleted; member ids are AgentIdentity.
use meerkat_meta::runtime::ConsoleMember;
use meerkat_meta::{
    AccessControlConfig, AccessController, AccessGroup, AccessRule, AgentResourceAttributes,
    AuthPolicy, BigQueryNaming, ConsoleAccessRequest, ConsoleLiveSnapshot,
    ConsoleModelCapabilities, ConsolePolicy, ConsoleRestJsonRequest, ConsoleVisibilityPolicy,
    DiscoverySpec, MetaConfig, MobBootstrapOptions, MobBootstrapSpec, RuntimeDecisionInputs,
    RuntimeOpsPolicy, TopologyControlMode, TopologyControlPolicy, TrustedOidcRuntimeConfig,
    UnifiedRuntime, build_runtime_decision_state,
    handle_console_rest_json_route_with_snapshot_and_access,
};
use meerkat_meta::{StewardStore, TaintableStore};
use meerkat_mob::event::MobEventKind;
use meerkat_mob::ids::AgentIdentity as MeerkatId;
use meerkat_mob::{MobDefinition, MobStorage, SpawnMemberSpec};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

fn trusted_toml() -> String {
    r#"
[[modules]]
id = "router"
command = "router-bin"
args = []
restart_policy = "always"
"#
    .to_string()
}

/// A development issuer: the console verifies HS256 tokens (see
/// `person_token`) only from one.
fn trusted_oidc() -> TrustedOidcRuntimeConfig {
    TrustedOidcRuntimeConfig {
        discovery_json:
            r#"{"issuer":"https://trusted.meta.localhost","jwks_uri":"https://trusted.meta.localhost/.well-known/jwks.json"}"#
                .to_string(),
        jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
            .to_string(),
        audience: "meerkat-console".to_string(),
        require_verified_email: false,
        shared_account_tokens: false,
    }
}

fn decision_state(require_app_auth: bool) -> meerkat_meta::RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "access_dataset".to_string(),
            table: "access_table".to_string(),
        },
        trusted_meta_toml: trusted_toml(),
        auth: AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: vec![
                "root@example.test".to_string(),
                "alice@example.test".to_string(),
                // Authenticated + allowlisted but granted nothing by the rules,
                // for the deny-by-default "outsider sees an empty console" case.
                "carol@example.test".to_string(),
                // Signed in, and granted only by a rule on a side chat's own
                // name, which grants nothing.
                "erin@example.test".to_string(),
            ],
        },
        trusted_oidc: trusted_oidc(),
        console: ConsolePolicy {
            require_app_auth,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

fn member(identity: &str, role: &str, labels: &[(&str, &str)]) -> ConsoleMember {
    ConsoleMember {
        agent_identity: identity.to_string(),
        role: role.to_string(),
        state: "active".to_string(),
        model_capabilities: ConsoleModelCapabilities::default(),
        runtime_mode: None,
        session_id: None,
        wired_to: Vec::new(),
        labels: labels
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect(),
        progress: None,
    }
}

fn snapshot_with_members(members: Vec<ConsoleMember>) -> ConsoleLiveSnapshot {
    ConsoleLiveSnapshot::new(
        Some("access-test-runtime".to_string()),
        Some(true),
        Vec::new(),
        Vec::new(),
        members,
        true,
    )
}

/// "Ops can see all agents but only interact with ops-lead" — the canonical
/// scenario, plus an admin who sees and can do everything.
fn ops_access_config() -> AccessControlConfig {
    AccessControlConfig {
        approvers: Default::default(),
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        groups: BTreeMap::from([(
            "ops".to_string(),
            AccessGroup {
                description: Some("Operations".to_string()),
                members: vec!["alice@example.test".to_string()],
            },
        )]),
        rules: vec![
            AccessRule {
                id: "ops-view-all".to_string(),
                groups: vec!["ops".to_string()],
                actions: vec!["agent.view".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "ops-send-lead".to_string(),
                groups: vec!["ops".to_string()],
                actions: vec!["agent.send".to_string()],
                agents: vec!["ops-lead".to_string()],
                ..AccessRule::default()
            },
        ],
    }
}

fn experience_for(
    controller: &AccessController,
    subject: &str,
    snapshot: &ConsoleLiveSnapshot,
) -> Value {
    let decisions = decision_state(true);
    let response = handle_console_rest_json_route_with_snapshot_and_access(
        &decisions,
        &ConsoleRestJsonRequest {
            method: "GET".to_string(),
            path: "/console/experience".to_string(),
            auth: Some(ConsoleAccessRequest {
                provider: meerkat_meta::AuthProvider::GoogleOAuth,
                email: subject.to_string(),
            }),
        },
        Some(snapshot),
        Some(controller),
    );
    assert_eq!(response.status, 200, "experience: {:?}", response.body);
    response.body
}

fn sidebar_identities(experience: &Value) -> Vec<String> {
    experience["agent_sidebar"]["live_snapshot"]["agents"]
        .as_array()
        .expect("sidebar agents")
        .iter()
        .map(|agent| {
            // Member rows carry `identity`; module-fallback rows carry only
            // `agent_id`. Use whichever identifies the row.
            agent["identity"]
                .as_str()
                .filter(|value| !value.is_empty())
                .or_else(|| agent["agent_id"].as_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Under enforced access each agent's affordances say whether the caller may
/// change its console schedules (`can_manage_schedules`): `agent.send` and
/// `schedule.manage` on it. A configuration that names no schedule action
/// grants `schedule.manage` wherever it grants `agent.send`; one that names
/// it is taken literally, so a caller may message an agent without changing
/// its schedules.
#[test]
fn experience_affords_schedule_changes_with_send_and_schedule_manage() {
    let snapshot = snapshot_with_members(vec![
        member("ops-lead", "lead", &[]),
        member("scout-1", "scout", &[]),
    ]);
    let affordance = |experience: &Value, identity: &str, key: &str| {
        experience["agent_sidebar"]["live_snapshot"]["agents"]
            .as_array()
            .and_then(|agents| agents.iter().find(|agent| agent["identity"] == identity))
            .map(|agent| agent["affordances"][key].clone())
    };

    let naive = AccessController::new(ops_access_config()).expect("controller");
    let alice = experience_for(&naive, "alice@example.test", &snapshot);
    assert_eq!(
        affordance(&alice, "ops-lead", "can_manage_schedules"),
        Some(json!(true))
    );
    assert_eq!(
        affordance(&alice, "scout-1", "can_manage_schedules"),
        Some(json!(false))
    );

    let mut config = ops_access_config();
    config.rules.push(AccessRule {
        id: "frank-schedules-lead".to_string(),
        subjects: vec!["frank@example.test".to_string()],
        actions: vec!["schedule.manage".to_string()],
        agents: vec!["ops-lead".to_string()],
        ..AccessRule::default()
    });
    let restricted = AccessController::new(config).expect("controller");
    let alice = experience_for(&restricted, "alice@example.test", &snapshot);
    assert_eq!(
        affordance(&alice, "ops-lead", "can_send_message"),
        Some(json!(true))
    );
    assert_eq!(
        affordance(&alice, "ops-lead", "can_manage_schedules"),
        Some(json!(false))
    );
}

#[test]
fn experience_is_filtered_per_principal() {
    let controller = AccessController::new(ops_access_config()).expect("controller");
    let snapshot = snapshot_with_members(vec![
        member("ops-lead", "lead", &[]),
        member("scout-1", "scout", &[]),
    ]);

    // Admin sees everything with full affordances.
    let admin_experience = experience_for(&controller, "root@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&admin_experience),
        ["ops-lead", "scout-1"]
    );
    assert_eq!(admin_experience["access"]["can_administer"], json!(true));
    assert_eq!(admin_experience["access"]["enabled"], json!(true));

    // Ops member sees both agents, can send only to ops-lead.
    let ops_experience = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(sidebar_identities(&ops_experience), ["ops-lead", "scout-1"]);
    let agents = ops_experience["agent_sidebar"]["live_snapshot"]["agents"]
        .as_array()
        .expect("agents");
    let affordance = |identity: &str, key: &str| -> bool {
        agents
            .iter()
            .find(|agent| agent["identity"] == identity)
            .and_then(|agent| agent["affordances"][key].as_bool())
            .unwrap_or(false)
    };
    assert!(affordance("ops-lead", "can_send_message"));
    assert!(!affordance("scout-1", "can_send_message"));
    assert!(!affordance("scout-1", "can_retire"));
    assert_eq!(ops_experience["access"]["can_administer"], json!(false));
    assert_eq!(
        ops_experience["access"]["groups"],
        json!(["ops"]),
        "groups surface in the access section"
    );
    assert_eq!(
        ops_experience["runtime_capabilities"]["can_send_messages"],
        json!(true)
    );
    assert_eq!(
        ops_experience["runtime_capabilities"]["can_spawn_members"],
        json!(false)
    );

    // An authenticated subject that no rule grants sees an empty console,
    // even though the config has allow rules for others (deny-by-default).
    let outsider_experience = experience_for(&controller, "carol@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&outsider_experience),
        Vec::<String>::new(),
        "an ungranted authenticated subject sees no agents"
    );
    assert_eq!(
        outsider_experience["access"]["can_administer"],
        json!(false)
    );
    let decisions = decision_state(true);
    let response = handle_console_rest_json_route_with_snapshot_and_access(
        &decisions,
        &ConsoleRestJsonRequest {
            method: "GET".to_string(),
            path: "/console/experience".to_string(),
            auth: Some(ConsoleAccessRequest {
                provider: meerkat_meta::AuthProvider::GoogleOAuth,
                email: "alice@example.test".to_string(),
            }),
        },
        Some(&snapshot_with_members(vec![member(
            "hidden-only",
            "lead",
            &[],
        )])),
        Some(
            &AccessController::new(AccessControlConfig {
                enabled: true,
                admins: vec!["root@example.test".to_string()],
                ..AccessControlConfig::default()
            })
            .expect("deny-all controller"),
        ),
    );
    assert_eq!(
        sidebar_identities(&response.body),
        Vec::<String>::new(),
        "deny-by-default hides every agent"
    );
}

#[test]
fn module_fallback_rows_are_filtered_for_denied_callers() {
    // When every roster member is filtered out, the sidebar falls back to
    // module-agent rows built from `loaded_modules`; those must be gated
    // by `agent.view` like any other agent row.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        ..AccessControlConfig::default()
    })
    .expect("deny-all controller");
    let snapshot = ConsoleLiveSnapshot::new(
        Some("access-test-runtime".to_string()),
        Some(true),
        vec!["router".to_string()],
        Vec::new(),
        Vec::new(),
        false,
    );
    let denied = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&denied),
        Vec::<String>::new(),
        "module fallback rows must not leak to denied callers"
    );
    let admin = experience_for(&controller, "root@example.test", &snapshot);
    assert_eq!(sidebar_identities(&admin).len(), 1, "admin keeps modules");

    // Partial grant: with two module rows and a rule granting view of only
    // one, the sidebar must show exactly that one (not all-or-nothing).
    let partial = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "carol-views-router".to_string(),
            subjects: vec!["carol@example.test".to_string()],
            actions: vec!["agent.view".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("partial controller");
    let two_modules = ConsoleLiveSnapshot::new(
        Some("access-test-runtime".to_string()),
        Some(true),
        vec!["router".to_string(), "delivery".to_string()],
        Vec::new(),
        Vec::new(),
        false,
    );
    let scoped = experience_for(&partial, "carol@example.test", &two_modules);
    assert_eq!(
        sidebar_identities(&scoped),
        ["router"],
        "only the granted module row is visible"
    );
}

#[test]
fn label_selector_rules_filter_experience() {
    let config = AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "payments-only".to_string(),
            subjects: vec!["alice@example.test".to_string()],
            actions: vec!["agent.view".to_string()],
            match_labels: BTreeMap::from([("org".to_string(), "payments".to_string())]),
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    };
    let controller = AccessController::new(config).expect("controller");
    let snapshot = snapshot_with_members(vec![
        member("pay-analyst", "analyst", &[("org", "payments")]),
        member("hr-analyst", "analyst", &[("org", "people")]),
    ]);
    let experience = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(sidebar_identities(&experience), ["pay-analyst"]);
}

/// A console side chat follows its source in the access rules, for view,
/// send and retire: a grant that names the source's identity shows the side
/// chat and lets the caller send to and close it, and neither a grant on
/// another identity nor one on the side chat's own name does: every decision
/// on a side chat is its source's. The console labels a side chat with its
/// source (`side_chat_of`) only from Meerkat's durable fork record.
#[test]
fn a_side_chat_follows_its_source_for_view_send_and_retire() {
    let grant = |id: &str, subject: &str, agent: &str| AccessRule {
        id: id.to_string(),
        subjects: vec![subject.to_string()],
        actions: vec![
            "agent.view".to_string(),
            "agent.send".to_string(),
            "agent.retire".to_string(),
        ],
        agents: vec![agent.to_string()],
        ..AccessRule::default()
    };
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            grant("alice-on-the-source", "alice@example.test", "ops-lead"),
            grant("carol-on-another-agent", "carol@example.test", "scout-1"),
            grant(
                "erin-on-the-side-chat",
                "erin@example.test",
                "ops-lead-side-1",
            ),
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    let snapshot = snapshot_with_members(vec![
        member("ops-lead", "lead", &[("team", "ops")]),
        member(
            "ops-lead-side-1",
            "lead",
            &[
                ("team", "ops"),
                ("side_chat_of", "ops-lead"),
                ("side_chat_of_session", "ops-lead-session"),
            ],
        ),
        member("scout-1", "scout", &[]),
    ]);

    let alice = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(sidebar_identities(&alice), ["ops-lead", "ops-lead-side-1"]);
    let side_chat = alice["agent_sidebar"]["live_snapshot"]["agents"]
        .as_array()
        .expect("agents")
        .iter()
        .find(|agent| agent["identity"] == "ops-lead-side-1")
        .expect("the side chat row");
    assert_eq!(side_chat["side_chat_of"], json!("ops-lead"));
    assert_eq!(side_chat["affordances"]["can_send_message"], json!(true));
    assert_eq!(side_chat["affordances"]["can_retire"], json!(true));

    let carol = experience_for(&controller, "carol@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&carol),
        ["scout-1"],
        "a grant on another identity does not show the side chat"
    );
    let carol = controller.view_for_subject(Some("carol@example.test"));
    for action in ["agent.view", "agent.send", "agent.retire"] {
        assert!(!carol.allows_agent(action, "ops-lead-side-1"), "{action}");
    }

    let erin = experience_for(&controller, "erin@example.test", &snapshot);
    assert!(
        sidebar_identities(&erin).is_empty(),
        "a grant on the side chat's own name does not show it"
    );
    let erin = controller.view_for_subject(Some("erin@example.test"));
    for action in ["agent.view", "agent.send", "agent.retire"] {
        assert!(
            !erin.allows_agent(action, "ops-lead-side-1"),
            "a grant on the side chat's own name grants nothing: {action}"
        );
    }
}

/// The experience lists a member along its spawn lineage, as every agent
/// check decides it: a grant on the spawner shows the members it spawned,
/// and a deny on the spawner hides them even under a broad grant.
#[test]
fn experience_member_rows_follow_their_spawn_lineage() {
    let view = |id: &str, subject: &str, agent: &str| AccessRule {
        id: id.to_string(),
        subjects: vec![subject.to_string()],
        actions: vec!["agent.view".to_string()],
        agents: vec![agent.to_string()],
        ..AccessRule::default()
    };
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            view("alice-on-the-lead", "alice@example.test", "ops-lead"),
            view("carol-on-everything", "carol@example.test", "*"),
            AccessRule {
                id: "hide-the-secret-lead".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.*".to_string()],
                agents: vec!["secret-lead".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    let snapshot = snapshot_with_members(vec![
        member("ops-lead", "lead", &[]),
        member("ops-worker", "worker", &[("spawned_by", "ops-lead")]),
        member("secret-lead", "lead", &[]),
        member("secret-worker", "worker", &[("spawned_by", "secret-lead")]),
    ]);

    let alice = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&alice),
        ["ops-lead", "ops-worker"],
        "a grant on the spawner shows the members it spawned"
    );
    let carol = experience_for(&controller, "carol@example.test", &snapshot);
    assert_eq!(
        sidebar_identities(&carol),
        ["ops-lead", "ops-worker"],
        "a deny on the spawner hides the members it spawned"
    );
}

#[test]
fn identity_first_console_identity_drives_filtering() {
    // Identity-first: the console identity (labels.agent_identity) differs
    // from the runtime member id (member.agent_identity). Rules written in
    // console-identity terms must filter correctly, and the runtime member id
    // must resolve back via the agent_id fallback — neither direction may
    // leak the agent the caller is not granted.
    let config = AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "alice-views-lead-by-identity".to_string(),
                subjects: vec!["alice@example.test".to_string()],
                actions: vec!["agent.view".to_string()],
                agents: vec!["identity:ops-lead".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "alice-sends-lead-by-runtime-id".to_string(),
                subjects: vec!["alice@example.test".to_string()],
                actions: vec!["agent.send".to_string()],
                // Written against the runtime member id, not the console identity.
                agents: vec!["member-runtime-7".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    };
    let controller = AccessController::new(config).expect("controller");
    let snapshot = snapshot_with_members(vec![
        // Console identity (label) != runtime member id (agent_identity).
        member(
            "member-runtime-7",
            "lead",
            &[("agent_identity", "identity:ops-lead")],
        ),
        member(
            "member-runtime-8",
            "scout",
            &[("agent_identity", "identity:scout-9")],
        ),
    ]);
    let experience = experience_for(&controller, "alice@example.test", &snapshot);
    // Only the granted agent appears, keyed by its console identity.
    assert_eq!(sidebar_identities(&experience), ["identity:ops-lead"]);
    let agents = experience["agent_sidebar"]["live_snapshot"]["agents"]
        .as_array()
        .expect("agents");
    let lead = agents
        .iter()
        .find(|agent| agent["identity"] == "identity:ops-lead")
        .expect("lead row");
    // The send grant was written against the runtime member id; it must still
    // resolve via the agent_id fallback.
    assert_eq!(lead["affordances"]["can_send_message"], json!(true));
}

#[test]
fn unchanged_experience_preserves_publication_but_changed_member_attributes_invalidate() {
    use meerkat_authorization::publication::{LocalAuthorizationPublication, PublicationError};

    let controller = AccessController::new(ops_access_config()).expect("controller");
    let publication = LocalAuthorizationPublication::new();
    controller
        .join_authorization_publication(publication.clone())
        .expect("join publication");
    let unrelated = AgentResourceAttributes {
        identity: "another-runtime/worker".to_string(),
        agent_id: Some("unrelated-member".to_string()),
        role: Some("worker".to_string()),
        labels: BTreeMap::from([("org".to_string(), "other".to_string())]),
    };
    controller.record_agent_attributes(unrelated.clone());
    let identity = "namespace/identity:ops-lead";
    let mut snapshot = snapshot_with_members(vec![
        member("old-runtime", "old-role", &[("agent_identity", identity)]),
        member(
            "member-runtime-7",
            "lead",
            &[("agent_identity", identity), ("org", "payments")],
        ),
    ]);
    snapshot.agents.push(
        serde_json::from_value(json!({
            "agent_id": "member-runtime-7", "member_id": "member-runtime-7",
            "label": "Lead", "kind": "meerkat", "identity": identity,
            "role": "agent-projection-role"
        }))
        .expect("overlapping agent"),
    );
    snapshot.agents.push(
        serde_json::from_value(json!({
            "agent_id": "agent-only", "member_id": "agent-only",
            "label": "Agent only", "kind": "meerkat", "role": "scout"
        }))
        .expect("agent-only projection"),
    );

    experience_for(&controller, "root@example.test", &snapshot);
    let ((), stamp) = publication.observe(|| ()).expect("primed publication");
    // Recording the exact expected values must be a no-op. This checks the
    // final member's alias/role/labels, the agent-only row and unrelated cache.
    let mut expected = AgentResourceAttributes {
        identity: identity.to_string(),
        agent_id: Some("member-runtime-7".to_string()),
        role: Some("lead".to_string()),
        labels: snapshot.members[1].labels.clone(),
    };
    controller.record_agent_attributes(expected.clone());
    controller.record_agent_attributes(AgentResourceAttributes {
        identity: "agent-only".to_string(),
        agent_id: Some("agent-only".to_string()),
        role: Some("scout".to_string()),
        labels: BTreeMap::new(),
    });
    controller.record_agent_attributes(unrelated);
    assert!(stamp.check_current().is_ok(), "final attributes changed");

    experience_for(&controller, "root@example.test", &snapshot);
    assert!(
        stamp.check_current().is_ok(),
        "unchanged experience published"
    );

    snapshot.members[1]
        .labels
        .insert("org".to_string(), "people".to_string());
    snapshot.members[1].role = "reviewer".to_string();
    experience_for(&controller, "root@example.test", &snapshot);
    assert!(matches!(
        stamp.check_current(),
        Err(PublicationError::Changed)
    ));
    let ((), changed) = publication.observe(|| ()).expect("changed publication");
    expected.labels = snapshot.members[1].labels.clone();
    expected.role = Some("reviewer".to_string());
    controller.record_agent_attributes(expected);
    assert!(
        changed.check_current().is_ok(),
        "changed attributes were not retained"
    );
}

#[test]
fn disabled_controller_changes_nothing() {
    let controller = AccessController::disabled();
    let snapshot = snapshot_with_members(vec![
        member("ops-lead", "lead", &[]),
        member("scout-1", "scout", &[]),
    ]);
    let experience = experience_for(&controller, "alice@example.test", &snapshot);
    assert_eq!(sidebar_identities(&experience), ["ops-lead", "scout-1"]);
    assert_eq!(experience["access"]["enabled"], json!(false));
    // A disabled controller that names no admin grants administration to
    // nobody.
    assert_eq!(experience["access"]["can_administer"], json!(false));
}

// ---------------------------------------------------------------------------
// Full HTTP router enforcement (anonymous principal, require_app_auth=false)
// ---------------------------------------------------------------------------

async fn build_access_runtime_fixture() -> (tempfile::TempDir, UnifiedRuntime) {
    build_access_runtime_fixture_with_model(Arc::new(TestClient::default())).await
}

/// [`build_access_runtime_fixture`] with `model` as its members' model.
async fn build_access_runtime_fixture_with_model(
    model: Arc<dyn LlmClient>,
) -> (tempfile::TempDir, UnifiedRuntime) {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let session_path = temp_dir.path().join("sessions");
    std::fs::create_dir_all(&session_path).expect("session path");
    let factory = AgentFactory::new(&session_path).comms(true);
    let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 16));
    // Per-runtime mob id: 0.8.23's fail-closed in-proc registration means
    // concurrently running tests must not share a supervisor route.
    static NEXT_ACCESS_MOB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "access-control-mob-{}"

[profiles.lead]
model = "gpt-5.5"
external_addressable = true

[profiles.lead.tools]
comms = true
"#,
        NEXT_ACCESS_MOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .expect("definition");
    let mob_spec = MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
        .with_options(MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(model),
        });
    let module_config = MetaConfig {
        modules: vec![],
        discovery: DiscoverySpec {
            namespace: "access-control".to_string(),
            modules: vec![],
        },
        pre_spawn: vec![],
    };
    let runtime = UnifiedRuntime::bootstrap(mob_spec, module_config, Duration::from_secs(2))
        .await
        .expect("bootstrap runtime");
    for member_id in ["router", "delivery"] {
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "lead".to_string(),
                MeerkatId::from(member_id).to_string(),
                Some(format!("You are {member_id}.").into()),
                None,
                None,
            ))
            .await
            .expect("spawn member");
    }
    (temp_dir, runtime)
}

/// A signed-in person's console token for `subject` (its `sub` and email).
fn person_token(subject: &str) -> String {
    let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    jwt_header.kid = Some("kid-current".to_string());
    jsonwebtoken::encode(
        &jwt_header,
        &json!({
            "iss": "https://trusted.meta.localhost",
            "aud": "meerkat-console",
            "sub": subject,
            "email": subject,
            "provider": "google_oauth",
            "exp": chrono::Utc::now().timestamp() + 300,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
    )
    .expect("signed fixture token")
}

/// [`rpc`] with `bearer` as the request's token.
async fn rpc_as(app: &axum::Router, bearer: &str, method: &str, params: Value) -> Value {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "test",
        "method": method,
        "params": params,
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::from(payload.to_string()))
                .expect("rpc request"),
        )
        .await
        .expect("rpc response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).expect("rpc json")
}

async fn rpc(app: &axum::Router, method: &str, params: Value) -> Value {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "test",
        "method": method,
        "params": params,
    });
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .expect("rpc request"),
        )
        .await
        .expect("rpc response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).expect("rpc json")
}

async fn get_status(app: &axum::Router, uri: &str) -> StatusCode {
    app.clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response")
        .status()
}

/// Everyone may view agents and nobody holds a memory grant. The config
/// names a memory action (for an unrelated agent), so it is taken literally:
/// the view rule does not also gain `agent.memory.read`, as it would in a
/// memory-naive config (see recall_read_action_migration_compat_rule_both_ways).
fn view_only_memory_aware_controller() -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-views".to_string(),
                actions: vec!["agent.view".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "unrelated-memory-rule".to_string(),
                actions: vec!["agent.memory.read".to_string()],
                agents: vec!["someone-else".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller")
}

/// The anonymous console caller under `controller` views `identity` but holds
/// neither memory read on it nor quarantine review, by the controller's own
/// decision and on the actual RPC path.
async fn assert_view_only_reader(
    app: &axum::Router,
    controller: &AccessController,
    identity: &str,
) {
    let reader = controller.view_for_subject(None);
    assert!(reader.can_view_agent(identity));
    assert!(!reader.allows_agent("agent.memory.read", identity));
    assert!(!reader.allows("memory.quarantine.review"));
    let recall = rpc(
        app,
        "meta/agent_memory/recall",
        json!({ "identity": identity, "selection": "always" }),
    )
    .await;
    assert_eq!(recall["error"]["code"], json!(-32030), "{recall:#?}");
    assert_eq!(
        recall["error"]["data"]["action"],
        json!("agent.memory.read")
    );
}

/// The first frame of `kind` on `/console/timeline/stream`, read from the
/// stream as it arrives. The deadline only bounds a broken run.
async fn timeline_stream_frame(app: &axum::Router, kind: &str) -> Value {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/timeline/stream")
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut buffered = String::new();
    tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(chunk) = body.next().await {
            buffered.push_str(&String::from_utf8_lossy(&chunk.expect("stream chunk")));
            while let Some(end) = buffered.find("\n\n") {
                let event: String = buffered.drain(..end + 2).collect();
                let data = event
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"))
                    .map(str::trim_start)
                    .collect::<Vec<_>>()
                    .join("\n");
                if data.is_empty() {
                    continue;
                }
                let event: Value = serde_json::from_str(&data).expect("stream event json");
                if event["frame"]["kind"] == json!(kind) {
                    return event["frame"].clone();
                }
            }
        }
        panic!("the timeline stream ended before a {kind} frame");
    })
    .await
    .expect("a timeline frame within the deadline")
}

/// How long a row waits for something that must happen before it calls the
/// wait hung. Such a wait ends when the thing happens, so it lasts as long as
/// the work does on the host it runs on. The bound only keeps a hang from
/// running into the test runner's kill, and stands far above what a loaded
/// host needs.
const HANG_GUARD: Duration = Duration::from_secs(30);

async fn retire_historical_secret_member(runtime: &UnifiedRuntime, identity: &str) -> u64 {
    let before_spawn = runtime
        .mob_handle()
        .events()
        .latest_cursor()
        .await
        .expect("latest cursor before historical member");
    let mut spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        identity.to_string(),
        Some("historical secret member".into()),
        None,
        None,
    );
    spec.labels = Some(BTreeMap::from([("org".to_string(), "secret".to_string())]));
    runtime.spawn(spec).await.expect("spawn historical member");
    runtime
        .mob_handle()
        .retire(MeerkatId::from(identity))
        .await
        .expect("retire historical member");
    tokio::time::timeout(HANG_GUARD, async {
        loop {
            let still_present = runtime
                .mob_handle()
                .list_members_including_retiring()
                .await
                .iter()
                .any(|member| member.agent_identity.as_str() == identity);
            if !still_present {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("retired member should leave the operational roster");
    before_spawn
}

async fn assert_sse_replay_emits_no_data(response: axum::response::Response) {
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    match tokio::time::timeout(Duration::from_millis(200), stream.next()).await {
        Err(_) | Ok(None) => {}
        Ok(Some(Err(error))) => panic!("unexpected SSE body error: {error}"),
        Ok(Some(Ok(bytes))) => panic!(
            "historical hidden member leaked through SSE replay: {}",
            String::from_utf8_lossy(&bytes)
        ),
    }
}

async fn assert_sse_emits_no_identity(response: axum::response::Response, identity: &str) {
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut observed = String::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, stream.next()).await {
            Err(_) | Ok(None) => break,
            Ok(Some(Err(error))) => panic!("unexpected SSE body error: {error}"),
            Ok(Some(Ok(bytes))) => {
                observed.push_str(&String::from_utf8_lossy(&bytes));
                assert!(
                    !observed.contains(identity),
                    "hidden identity {identity} leaked through SSE: {observed}"
                );
            }
        }
    }
}

async fn assert_structural_sse_excludes_and_includes_cursor(
    response: axum::response::Response,
    excluded_cursor: u64,
    included_cursor: u64,
) {
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    let excluded = format!("id: mob-evt-{excluded_cursor}");
    let included = format!("id: mob-evt-{included_cursor}");
    let deadline = tokio::time::Instant::now() + HANG_GUARD;
    let mut observed = String::new();
    while !observed.contains(&included) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "expected current public cursor {included_cursor} in structural SSE: {observed}"
        );
        match tokio::time::timeout(remaining, stream.next()).await {
            Err(_) | Ok(None) => panic!(
                "expected current public cursor {included_cursor} in structural SSE: {observed}"
            ),
            Ok(Some(Err(error))) => panic!("unexpected SSE body error: {error}"),
            Ok(Some(Ok(bytes))) => {
                observed.push_str(&String::from_utf8_lossy(&bytes));
                assert!(
                    !observed.contains(&excluded),
                    "historical secret cursor {excluded_cursor} leaked through structural SSE: {observed}"
                );
            }
        }
    }
}

/// Anonymous callers (open console) are granted only by rules with no
/// subject constraints: visible/sendable only what those rules grant.
fn anonymous_router_only_config() -> AccessControlConfig {
    AccessControlConfig {
        approvers: Default::default(),
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        groups: BTreeMap::new(),
        rules: vec![
            AccessRule {
                id: "everyone-views-router".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "everyone-sends-router".to_string(),
                actions: vec!["agent.send".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
        ],
    }
}

/// Gating views everyone may hold, with agent visibility limited to `router`.
fn gating_router_only_config() -> AccessControlConfig {
    let mut config = anonymous_router_only_config();
    config.rules.push(AccessRule {
        id: "everyone-views-gating".to_string(),
        actions: vec!["gating.view".to_string()],
        ..AccessRule::default()
    });
    config
}

async fn gate_with_origin(runtime: &UnifiedRuntime, identity: &str) {
    runtime
        .evaluate_gating_action_with_origin(
            serde_json::from_value::<meerkat_meta::GatingEvaluateRequest>(json!({
                "action": format!("release for {identity}"), "actor_id": "worker", "risk_tier": "r3",
            }))
            .expect("request"),
            Some(meerkat_meta::GatingOrigin { mob_id: None,
                identity: identity.to_string(),
                conversation_id: None,
                interaction_id: None,
            }),
        )
        .await;
}

/// The cursor read applies the same origin audience as pending and audit:
/// hidden origins never appear, and the next cursor names only a visible
/// entry. A lost cursor reports a gap.
#[tokio::test]
async fn gating_audit_cursor_is_filtered_by_origin_audience() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(gating_router_only_config()).expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    gate_with_origin(&runtime, "router").await;
    let start = rpc(&app, "meta/gating/audit", json!({})).await;
    let cursor = start["result"]["next_cursor"].clone();
    assert!(cursor.is_string(), "{start:#}");

    gate_with_origin(&runtime, "delivery").await;
    gate_with_origin(&runtime, "router").await;
    let page = rpc(
        &app,
        "meta/gating/audit",
        json!({ "after_audit_id": cursor }),
    )
    .await;
    let entries = page["result"]["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 1, "{page:#}");
    assert_eq!(entries[0]["detail"]["origin"]["identity"], json!("router"));
    assert_eq!(page["result"]["next_cursor"], entries[0]["audit_id"]);
    assert_eq!(page["result"]["gap"], json!(false));

    let lost = rpc(
        &app,
        "meta/gating/audit",
        json!({ "after_audit_id": "gate-audit-000009" }),
    )
    .await;
    assert_eq!(lost["result"]["gap"], json!(true));
    assert!(
        lost["result"]["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .all(|entry| entry["detail"]["origin"]["identity"] == json!("router"))
    );

    let malformed = rpc(&app, "meta/gating/audit", json!({ "after_audit_id": 7 })).await;
    assert_eq!(malformed["error"]["code"], json!(-32602), "{malformed:#}");
    let empty = rpc(&app, "meta/gating/audit", json!({ "after_audit_id": "" })).await;
    assert_eq!(empty["error"]["code"], json!(-32602), "{empty:#}");
}

/// A gating entry names the agent it came from, and a caller reads it only
/// when it may view that agent. An origin the console does not know (an
/// agent that ended, whom nothing the console has read names) may have been
/// private to a person, so a console that can identify a person shows such
/// an entry to an administrator only, in the audit and on the pending list,
/// like every other record it cannot attribute. An entry whose origin is a
/// member the console knows is read as before.
#[tokio::test]
async fn a_gating_entry_of_an_origin_the_console_does_not_know_is_for_an_administrator_only() {
    const UNKNOWN: &str = "ended-origin";
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    // Rules off: every agent is viewed by everyone, so nothing but the rule
    // for what the console cannot attribute decides here.
    let controller = AccessController::new(AccessControlConfig {
        enabled: false,
        admins: vec!["root@example.test".to_string()],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));
    gate_with_origin(&runtime, "router").await;
    gate_with_origin(&runtime, UNKNOWN).await;

    let bob = person_token("bob@example.test");
    let root = person_token("root@example.test");
    for (reader, token, reads_unknown) in [
        ("a person who is not an administrator", Some(&bob), false),
        ("a caller with no token", None, false),
        ("an administrator", Some(&root), true),
    ] {
        for method in ["meta/gating/audit", "meta/gating/pending"] {
            let answer = match token {
                Some(token) => rpc_as(&app, token, method, json!({})).await,
                None => rpc(&app, method, json!({})).await,
            };
            assert!(
                answer["error"].is_null(),
                "{method} for {reader}: {answer:#}"
            );
            let text = answer["result"].to_string();
            assert!(
                text.contains("release for router"),
                "{method}: {reader} reads the entry of a member the console knows: {answer:#}"
            );
            assert_eq!(
                text.contains(UNKNOWN),
                reads_unknown,
                "{method}: {reader} and the entry of an origin the console does not know: \
                 {answer:#}"
            );
        }
    }
    let _ = runtime.mob_handle().stop().await;
}

/// An action gating blocks on a memory conflict leaves an audit entry that
/// carries the conflict. The conflict's reason text is written from the
/// records that conflict, which a reader of the entry may not be allowed to
/// read, so a console that can identify a person serves that text to an
/// administrator only: every other caller who may see the entry reads the
/// conflict's entity and topic and no reason. The stored entry keeps it. A
/// console that can identify nobody serves its one operator the text as
/// before.
#[tokio::test]
async fn a_memory_conflicts_reason_text_in_the_gating_audit_is_for_an_administrator_only() {
    const REASON: &str = "words written from records the caller may not read";
    for verifies_tokens in [true, false] {
        let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
        let controller = AccessController::new(gating_router_only_config()).expect("controller");
        runtime.set_access_controller(controller.clone());
        let mut decisions = decision_state(false);
        if !verifies_tokens {
            decisions.trusted_oidc.jwks_json = r#"{"keys":[]}"#.to_string();
        }
        let app = runtime.build_reference_app_router(decisions);
        runtime
            .memory_index(meerkat_meta::MemoryIndexRequest {
                entity: "delivery".to_string(),
                topic: "email_send".to_string(),
                store: None,
                fact: None,
                metadata: None,
                conflict: Some(true),
                conflict_reason: Some(REASON.to_string()),
            })
            .await
            .expect("the conflict is indexed");
        let blocked = runtime
            .evaluate_gating_action_with_origin(
                serde_json::from_value::<meerkat_meta::GatingEvaluateRequest>(json!({
                    "action": "send_email", "actor_id": "worker", "risk_tier": "r2",
                    "entity": "delivery", "topic": "email_send",
                }))
                .expect("request"),
                Some(meerkat_meta::GatingOrigin {
                    mob_id: None,
                    identity: "router".to_string(),
                    conversation_id: None,
                    interaction_id: None,
                }),
            )
            .await;
        assert_eq!(
            blocked.fallback_reason.as_deref(),
            Some("memory_conflict"),
            "{blocked:?}"
        );

        // The conflict of the one conflict block an answer serves.
        let conflict_of = |answer: &Value| -> Value {
            answer["result"]["entries"]
                .as_array()
                .expect("entries")
                .iter()
                .find(|entry| entry["event_type"] == json!("conflict_blocked"))
                .unwrap_or_else(|| panic!("the conflict block is served: {answer:#}"))["detail"]
                ["conflict"]
                .clone()
        };
        if !verifies_tokens {
            let operator = rpc(&app, "meta/gating/audit", json!({})).await;
            assert_eq!(
                conflict_of(&operator)["reason"],
                json!(REASON),
                "the one operator of a console that can identify nobody reads it as before"
            );
            continue;
        }
        let admin = rpc_as(
            &app,
            &person_token("root@example.test"),
            "meta/gating/audit",
            json!({}),
        )
        .await;
        assert_eq!(conflict_of(&admin)["reason"], json!(REASON), "{admin:#}");
        for (who, answer) in [
            (
                "a signed-in person who is not an administrator",
                rpc_as(
                    &app,
                    &person_token("alice@example.test"),
                    "meta/gating/audit",
                    json!({}),
                )
                .await,
            ),
            (
                "the caller with no token",
                rpc(&app, "meta/gating/audit", json!({})).await,
            ),
        ] {
            let conflict = conflict_of(&answer);
            assert_eq!(
                (&conflict["entity"], &conflict["topic"]),
                (&json!("delivery"), &json!("email_send")),
                "{who} still reads which entity and topic conflict: {answer:#}"
            );
            assert!(
                conflict.get("reason").is_none() && !answer.to_string().contains(REASON),
                "{who} reads no reason text: {answer:#}"
            );
        }
        assert!(
            format!("{:?}", runtime.gating_state_snapshot().await.audit).contains(REASON),
            "the stored entry keeps the reason"
        );
    }
}

/// A memory conflict's text reaches a caller through the audit read alone.
/// An action blocked on a conflict is answered as a safe draft and never
/// becomes a pending request, so the pending list holds nothing of it, and
/// the gating stream only says that something changed: its frame carries no
/// data. Read as a signed-in person who is not an administrator, who holds
/// `gating.view` and may view the acting agent.
#[tokio::test]
async fn a_memory_conflict_reaches_neither_the_pending_list_nor_the_gating_stream() {
    const REASON: &str = "words written from records the caller may not read";
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(gating_router_only_config()).expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));
    let alice = person_token("alice@example.test");
    runtime
        .memory_index(meerkat_meta::MemoryIndexRequest {
            entity: "delivery".to_string(),
            topic: "email_send".to_string(),
            store: None,
            fact: None,
            metadata: None,
            conflict: Some(true),
            conflict_reason: Some(REASON.to_string()),
        })
        .await
        .expect("the conflict is indexed");

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/gating/stream")
                .header(header::AUTHORIZATION, format!("Bearer {alice}"))
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut buffered = String::new();
    let wait = Duration::from_secs(10);
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("gating.resync_required")
    );

    // An action that would wait for an approval, blocked on the conflict.
    let blocked = runtime
        .evaluate_gating_action_with_origin(
            serde_json::from_value::<meerkat_meta::GatingEvaluateRequest>(json!({
                "action": "send_email", "actor_id": "worker", "risk_tier": "r3",
                "entity": "delivery", "topic": "email_send",
            }))
            .expect("request"),
            Some(meerkat_meta::GatingOrigin {
                mob_id: None,
                identity: "router".to_string(),
                conversation_id: None,
                interaction_id: None,
            }),
        )
        .await;
    assert_eq!(
        (blocked.fallback_reason.as_deref(), &blocked.pending_id),
        (Some("memory_conflict"), &None),
        "the blocked action is no pending request: {blocked:?}"
    );
    assert_eq!(
        next_complete_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("event: gating.changed\ndata: {}\n\n"),
        "the stream says only that something changed"
    );
    let pending = rpc_as(&app, &alice, "meta/gating/pending", json!({})).await;
    assert_eq!(
        pending["result"]["pending"],
        json!([]),
        "the conflict block is not on the pending list: {pending:#}"
    );

    // A request that does wait for an approval (it names an entity and topic
    // no conflict is indexed for) is listed, and holds nothing of the
    // conflict either.
    let waiting = runtime
        .evaluate_gating_action_with_origin(
            serde_json::from_value::<meerkat_meta::GatingEvaluateRequest>(json!({
                "action": "send_invoice", "actor_id": "worker", "risk_tier": "r3",
                "entity": "billing", "topic": "invoice",
            }))
            .expect("request"),
            Some(meerkat_meta::GatingOrigin {
                mob_id: None,
                identity: "router".to_string(),
                conversation_id: None,
                interaction_id: None,
            }),
        )
        .await;
    assert!(waiting.pending_id.is_some(), "{waiting:?}");
    assert_eq!(
        next_complete_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("event: gating.changed\ndata: {}\n\n")
    );
    let pending = rpc_as(&app, &alice, "meta/gating/pending", json!({})).await;
    assert_eq!(
        pending["result"]["pending"].as_array().map(Vec::len),
        Some(1),
        "{pending:#}"
    );
    assert!(
        !pending.to_string().contains(REASON) && !pending.to_string().contains("conflict"),
        "the pending list names no conflict: {pending:#}"
    );
    assert!(
        !buffered.contains(REASON),
        "the stream carried no conflict text: {buffered}"
    );
}

/// When gating cannot read whether a memory conflict applies, the audit
/// entry it leaves carries the failed read's error text, and that text can
/// quote what the memory module answered about the conflict. A console that
/// can identify a person serves it to an administrator only, like the
/// conflict's reason: every other caller who may see the entry reads that
/// the lookup failed, for which entity and topic, and no error text. The
/// stored entry keeps it, and a console that can identify nobody serves its
/// one operator the text as before.
#[tokio::test]
async fn a_failed_conflict_lookups_error_text_in_the_gating_audit_is_for_an_administrator_only() {
    const ERROR: &str = "the memory module answered: words about the conflict";
    // A stored audit entry of a failed lookup, as the gating owner writes
    // it, restored the way a host restores gating state.
    let (_scratch_dir, scratch) = build_access_runtime_fixture().await;
    gate_with_origin(&scratch, "router").await;
    let mut stored = serde_json::to_value(scratch.gating_state_snapshot().await)
        .expect("the gating state serializes");
    // This synthetic pre-ledger document only records a failed lookup.
    stored["version"] = json!(2);
    stored
        .as_object_mut()
        .expect("a document")
        .remove("protocol");
    stored["pending"] = json!([]);
    let mut entry = stored["audit"][0].clone();
    entry["event_type"] = json!("memory_conflict_lookup_failed");
    entry["pending_id"] = Value::Null;
    entry["outcome"] = json!("safe_draft");
    entry["detail"] = json!({
        "policy": "memory_conflict_lookup_via_core_mcp",
        "reason": "memory_conflict_lookup_failed",
        "error": ERROR,
        "origin": { "identity": "router" },
        "reference": { "entity": "delivery", "topic": "email_send" },
    });
    stored["audit"] = json!([entry]);
    let stored: meerkat_meta::GatingStateSnapshot =
        serde_json::from_value(stored).expect("the stored gating state");

    for verifies_tokens in [true, false] {
        let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
        let controller = AccessController::new(gating_router_only_config()).expect("controller");
        runtime.set_access_controller(controller);
        runtime
            .restore_gating_state(stored.clone())
            .await
            .expect("the stored gating state is restored");
        let mut decisions = decision_state(false);
        if !verifies_tokens {
            decisions.trusted_oidc.jwks_json = r#"{"keys":[]}"#.to_string();
        }
        let app = runtime.build_reference_app_router(decisions);
        // The detail of the one failed lookup an answer serves.
        let detail_of = |answer: &Value| -> Value {
            answer["result"]["entries"]
                .as_array()
                .expect("entries")
                .iter()
                .find(|entry| entry["event_type"] == json!("memory_conflict_lookup_failed"))
                .unwrap_or_else(|| panic!("the failed lookup is served: {answer:#}"))["detail"]
                .clone()
        };
        if !verifies_tokens {
            let operator = rpc(&app, "meta/gating/audit", json!({})).await;
            assert_eq!(
                detail_of(&operator)["error"],
                json!(ERROR),
                "the one operator of a console that can identify nobody reads it as before"
            );
            continue;
        }
        let admin = rpc_as(
            &app,
            &person_token("root@example.test"),
            "meta/gating/audit",
            json!({}),
        )
        .await;
        assert_eq!(detail_of(&admin)["error"], json!(ERROR), "{admin:#}");
        for (who, answer) in [
            (
                "a signed-in person who is not an administrator",
                rpc_as(
                    &app,
                    &person_token("alice@example.test"),
                    "meta/gating/audit",
                    json!({}),
                )
                .await,
            ),
            (
                "the caller with no token",
                rpc(&app, "meta/gating/audit", json!({})).await,
            ),
        ] {
            let detail = detail_of(&answer);
            assert_eq!(
                (&detail["reason"], &detail["reference"]),
                (
                    &json!("memory_conflict_lookup_failed"),
                    &json!({ "entity": "delivery", "topic": "email_send" })
                ),
                "{who} still reads that the lookup failed and for what: {answer:#}"
            );
            assert!(
                detail.get("error").is_none() && !answer.to_string().contains(ERROR),
                "{who} reads no error text: {answer:#}"
            );
        }
        assert!(
            format!("{:?}", runtime.gating_state_snapshot().await.audit).contains(ERROR),
            "the stored entry keeps the error text"
        );
    }
}

/// Withdrawal belongs to the requester side (the embedding host's RPC): the
/// console has no route for it, so even a session allowed to decide cannot
/// withdraw a request, and the request stays pending until the host does.
#[tokio::test]
async fn the_console_cannot_withdraw_a_gate_and_the_host_can() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let mut config = gating_router_only_config();
    config.rules.push(AccessRule {
        id: "everyone-decides-gating".to_string(),
        actions: vec!["gating.decide".to_string()],
        ..AccessRule::default()
    });
    let controller = AccessController::new(config).expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    gate_with_origin(&runtime, "router").await;
    let pending = runtime.list_gating_pending().await;
    let pending_id = pending[0].pending_id.clone();

    let refused = rpc(
        &app,
        "meta/gating/withdraw",
        json!({ "pending_id": pending_id, "reason": "from the console" }),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32601), "{refused:#}");
    assert_eq!(runtime.list_gating_pending().await.len(), 1);

    let withdrawn = runtime
        .withdraw_gating_action(meerkat_meta::GatingWithdrawRequest {
            pending_id: pending_id.clone(),
            reason: Some("obsolete".to_string()),
        })
        .await
        .expect("the host withdraws");
    assert_eq!(withdrawn.withdrawn_by, "host");
    assert!(runtime.list_gating_pending().await.is_empty());
    let audit = rpc(&app, "meta/gating/audit", json!({})).await;
    let entries = audit["result"]["entries"].as_array().expect("entries");
    assert!(
        entries
            .iter()
            .any(|entry| entry["event_type"] == json!("request_withdrawn")
                && entry["pending_id"] == json!(pending_id)),
        "{audit:#}"
    );
}

async fn next_gating_frame(
    body: &mut (impl futures::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
    buffered: &mut String,
    wait: Duration,
) -> Option<String> {
    next_complete_gating_frame(body, buffered, wait)
        .await
        .and_then(|frame| {
            frame.lines().find_map(|line| {
                line.strip_prefix("event:")
                    .map(|event| event.trim().to_string())
            })
        })
}

async fn next_complete_gating_frame(
    body: &mut (impl futures::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
    buffered: &mut String,
    wait: Duration,
) -> Option<String> {
    tokio::time::timeout(wait, async {
        loop {
            if let Some(end) = buffered.find("\n\n") {
                let frame: String = buffered.drain(..end + 2).collect();
                if frame.lines().any(|line| line.starts_with("event:")) {
                    return Some(frame);
                }
                continue;
            }
            let chunk = body.next().await?;
            buffered.push_str(&String::from_utf8_lossy(&chunk.expect("stream chunk")));
        }
    })
    .await
    .ok()
    .flatten()
}

/// The live stream wakes only for entries the caller may see, carries no
/// gate data, and ends when `gating.view` is revoked.
#[tokio::test]
async fn gating_stream_wakes_for_visible_changes_and_ends_on_revocation() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(gating_router_only_config()).expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/gating/stream")
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut buffered = String::new();
    let wait = Duration::from_secs(10);
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("gating.resync_required")
    );

    gate_with_origin(&runtime, "delivery").await;
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, Duration::from_millis(500)).await,
        None,
        "a hidden origin must not wake the caller"
    );
    // A hidden burst larger than the wake channel lags the unread stream;
    // the lag itself must not produce a frame.
    for _ in 0..80 {
        gate_with_origin(&runtime, "delivery").await;
    }
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, Duration::from_millis(500)).await,
        None,
        "a lagged burst of hidden changes must not wake the caller"
    );
    gate_with_origin(&runtime, "router").await;
    assert_eq!(
        next_complete_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("event: gating.changed\ndata: {}\n\n"),
        "a complete, data-free frame"
    );

    controller
        .replace_config(anonymous_router_only_config())
        .expect("revoke gating.view");
    gate_with_origin(&runtime, "router").await;
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("gating.access_revoked")
    );

    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/gating/stream")
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
}

/// A stream opened while the installed controller is disabled still follows
/// it: enabling a policy without gating.view closes the same stream.
#[tokio::test]
async fn gating_stream_follows_a_controller_enabled_after_it_opened() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(AccessControlConfig::default()).expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/gating/stream")
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut buffered = String::new();
    let wait = Duration::from_secs(10);
    assert_eq!(
        next_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("gating.resync_required")
    );

    controller
        .replace_config(anonymous_router_only_config())
        .expect("enable a policy without gating.view");
    gate_with_origin(&runtime, "router").await;
    let frame = next_gating_frame(&mut body, &mut buffered, wait).await;
    drop(body);
    runtime.shutdown().await;
    assert_eq!(
        frame.as_deref(),
        Some("gating.access_revoked"),
        "the stream must close, not report a change"
    );
}

/// A first-request gating stream must resolve live origin labels itself;
/// no experience or RPC request has primed the access controller.
#[tokio::test]
async fn gating_stream_resolves_label_deny_on_cold_cache() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    runtime
        .spawn(
            SpawnMemberSpec::from_wire(
                "lead".to_string(),
                MeerkatId::from("red-shadow").to_string(),
                Some("You are red-shadow.".into()),
                None,
                None,
            )
            .with_labels(BTreeMap::from([("team".to_string(), "red".to_string())])),
        )
        .await
        .expect("spawn labeled member");
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-views".to_string(),
                actions: vec!["agent.view".to_string(), "gating.view".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-red-team-view".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                match_labels: BTreeMap::from([("team".to_string(), "red".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    assert!(
        !controller.view_for_subject(None).knows_agent("red-shadow"),
        "this first-request control requires an unprimed origin"
    );
    assert!(runtime.gating_state_snapshot().await.audit.is_empty());

    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/gating/stream")
                .body(Body::empty())
                .expect("stream request"),
        )
        .await
        .expect("stream response");
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    let mut buffered = String::new();
    let wait = Duration::from_secs(10);
    assert_eq!(
        next_complete_gating_frame(&mut body, &mut buffered, wait)
            .await
            .as_deref(),
        Some("event: gating.resync_required\ndata: {\"reason\":\"initial_sync\"}\n\n")
    );

    gate_with_origin(&runtime, "red-shadow").await;
    let hidden_audit = runtime.gating_state_snapshot().await.audit;
    assert_eq!(hidden_audit.len(), 1, "the hidden gate must actually exist");
    assert_eq!(hidden_audit[0].event_type, "pending_created");
    assert_eq!(
        hidden_audit[0].detail["origin"]["identity"],
        json!("red-shadow")
    );
    let hidden_frame =
        next_complete_gating_frame(&mut body, &mut buffered, Duration::from_millis(500)).await;

    // This gate is created only after polling the hidden wake. It proves the
    // same stream remains useful, rather than passing by closing or dropping all wakes.
    gate_with_origin(&runtime, "router").await;
    let visible_audit = runtime.gating_state_snapshot().await.audit;
    assert_eq!(visible_audit.len(), 2);
    assert_eq!(visible_audit[1].event_type, "pending_created");
    assert_eq!(
        visible_audit[1].detail["origin"]["identity"],
        json!("router")
    );
    let visible_frame = next_complete_gating_frame(&mut body, &mut buffered, wait).await;
    drop(body);
    runtime.shutdown().await;

    assert_eq!(
        hidden_frame, None,
        "a live label-hidden origin must not wake a cold gating-only connection"
    );
    assert_eq!(
        visible_frame.as_deref(),
        Some("event: gating.changed\ndata: {}\n\n"),
        "the visible sibling must yield a complete data-free frame"
    );
}

#[tokio::test]
async fn http_router_enforces_access_end_to_end() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(anonymous_router_only_config()).expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    // Experience: only the granted agent is projected.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/experience")
                .body(Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("experience body");
    let experience: Value = serde_json::from_slice(&body).expect("experience json");
    assert_eq!(sidebar_identities(&experience), ["router"]);
    assert_eq!(experience["access"]["enabled"], json!(true));

    // list_members is filtered to visible agents.
    let members = rpc(&app, "meta/list_members", json!({})).await;
    let member_rows = members["result"].as_array().expect("members array");
    assert_eq!(member_rows.len(), 1, "members: {member_rows:#?}");
    // Wire-contract pin: the published SDKs index `state` on member rows
    // (Python MemberSnapshot.from_dict does `data["state"]`), so the meerkat
    // 0.7 `status` projection must keep emitting the `state` key in the
    // console state vocabulary.
    assert_eq!(
        member_rows[0]["state"],
        json!("active"),
        "member rows must carry the `state` wire key: {member_rows:#?}"
    );

    // Sending to a hidden agent is denied with the typed access error.
    let denied = rpc(
        &app,
        "meta/console/send",
        json!({
            "identity": "delivery",
            "content": "hello",
            "origin": "test",
            "idempotency_key": "denied-send",
        }),
    )
    .await;
    assert_eq!(
        denied["error"]["code"],
        json!(-32030),
        "denied: {denied:#?}"
    );
    assert_eq!(denied["error"]["data"]["kind"], json!("access_denied"));

    // Sending to the granted agent passes the access gate.
    let allowed = rpc(
        &app,
        "meta/console/send",
        json!({
            "identity": "router",
            "content": "hello",
            "origin": "test",
            "idempotency_key": "allowed-send",
        }),
    )
    .await;
    assert_ne!(
        allowed["error"]["code"],
        json!(-32030),
        "allowed send must not be access-denied: {allowed:#?}"
    );

    // Lifecycle and admin-tier methods are deny-by-default.
    let retire = rpc(&app, "meta/retire", json!({ "identity": "router" })).await;
    assert_eq!(retire["error"]["code"], json!(-32030));
    let labels = rpc(
        &app,
        "meta/mob_labels/set",
        json!({ "labels": { "a": "b" } }),
    )
    .await;
    assert_eq!(labels["error"]["code"], json!(-32030));

    // Plumbing and flow-state reads that enumerate identities without
    // per-agent filtering are gated behind their operating tiers.
    for method in [
        "meta/routing/routes/list",
        "meta/delivery/history",
        "meta/cross_mob/directory",
        "meta/mob_labels/get",
        "meta/list_runs",
        "meta/list_flows",
    ] {
        let denied = rpc(&app, method, json!({})).await;
        assert_eq!(
            denied["error"]["code"],
            json!(-32030),
            "{method} must be access-gated: {denied:#?}"
        );
    }

    // Anonymous callers are not access admins while admins are configured.
    let status = rpc(&app, "meta/access/status", json!({})).await;
    assert_eq!(status["result"]["available"], json!(true));
    assert_eq!(status["result"]["enabled"], json!(true));
    assert_eq!(status["result"]["can_administer"], json!(false));
    let get_config = rpc(&app, "meta/access/get", json!({})).await;
    assert_eq!(get_config["error"]["code"], json!(-32030));

    // SSE gating: granted agent streams, hidden agent is 403, mob-wide
    // streams require the mob.observe grant.
    assert_eq!(
        get_status(&app, "/agents/router/events").await,
        StatusCode::OK
    );
    assert_eq!(
        get_status(&app, "/agents/delivery/events").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(get_status(&app, "/mob/events").await, StatusCode::FORBIDDEN);
    assert_eq!(
        get_status(&app, "/meta/mob_events/stream").await,
        StatusCode::FORBIDDEN
    );

    // Live reconfiguration: granting view of "delivery" shows up on the
    // next request without any restart.
    controller
        .upsert_rule(AccessRule {
            id: "everyone-views-delivery".to_string(),
            actions: vec!["agent.view".to_string()],
            agents: vec!["delivery".to_string()],
            ..AccessRule::default()
        })
        .expect("live rule update");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/experience")
                .body(Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("experience body");
    let experience: Value = serde_json::from_slice(&body).expect("experience json");
    assert_eq!(sidebar_identities(&experience), ["delivery", "router"]);
    assert_eq!(
        get_status(&app, "/agents/delivery/events").await,
        StatusCode::OK
    );

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn structural_sse_replay_fails_closed_when_historical_agent_attributes_are_unknown() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let identity = "historical-secret";
    let after_seq = retire_historical_secret_member(&runtime, identity).await;
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "observe-mob".to_string(),
                actions: vec!["mob.observe".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "view-all".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-secret-label".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                match_labels: BTreeMap::from([("org".to_string(), "secret".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("access controller");
    assert!(
        !controller.view_for_subject(None).knows_agent(identity),
        "the replay regression requires a genuinely cold historical identity"
    );
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));
    for method in ["meta/mob_events/query", "meta/mob_events/subscribe"] {
        let page = rpc(
            &app,
            method,
            json!({ "after_seq": after_seq, "identity": identity }),
        )
        .await;
        assert_eq!(page["error"], Value::Null, "{method}: {page:#?}");
        assert!(
            page["result"]["events"]
                .as_array()
                .is_some_and(Vec::is_empty),
            "cold historical attributes must fail closed in {method}: {page:#?}"
        );
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/meta/mob_events/stream?after_seq={after_seq}&identity={identity}"
                ))
                .body(Body::empty())
                .expect("historical structural SSE request"),
        )
        .await
        .expect("historical structural SSE response");
    assert_sse_replay_emits_no_data(response).await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn structural_sse_replay_fails_closed_without_live_visibility_projection() {
    #[derive(Debug)]
    struct HideHistoricalSecret;

    impl ConsoleVisibilityPolicy for HideHistoricalSecret {
        fn member_visible(&self, member: &ConsoleMember) -> bool {
            member.agent_identity != "historical-secret"
        }
    }

    let (_temp_dir, runtime) = build_access_runtime_fixture().await;
    let identity = "historical-secret";
    let after_seq = retire_historical_secret_member(&runtime, identity).await;
    let app = runtime.build_reference_app_router_with_console_visibility_policy(
        decision_state(false),
        Arc::new(HideHistoricalSecret),
    );
    for method in ["meta/mob_events/query", "meta/mob_events/subscribe"] {
        let page = rpc(
            &app,
            method,
            json!({ "after_seq": after_seq, "identity": identity }),
        )
        .await;
        assert_eq!(page["error"], Value::Null, "{method}: {page:#?}");
        assert!(
            page["result"]["events"]
                .as_array()
                .is_some_and(Vec::is_empty),
            "missing live visibility projection must fail closed in {method}: {page:#?}"
        );
    }
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/meta/mob_events/stream?after_seq={after_seq}&identity={identity}"
                ))
                .body(Body::empty())
                .expect("historical visibility SSE request"),
        )
        .await
        .expect("historical visibility SSE response");
    assert_sse_replay_emits_no_data(response).await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn long_lived_sse_reauthorizes_stale_alias_when_new_generation_appears() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let identity = "label-transition";
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "observe-mob".to_string(),
                actions: vec!["mob.observe".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "view-all".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-secret-label".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                match_labels: BTreeMap::from([("org".to_string(), "secret".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("access controller");
    // Model the additive cache entry left by a prior embodiment of this alias.
    // The new live generation below has different labels; a long-lived stream
    // must not treat this known-but-stale entry as current authority.
    controller.record_agent_attributes(AgentResourceAttributes {
        identity: identity.to_string(),
        agent_id: Some(identity.to_string()),
        role: Some("lead".to_string()),
        labels: BTreeMap::from([("org".to_string(), "public".to_string())]),
    });
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    assert!(controller.view_for_subject(None).knows_agent(identity));
    let after_seq = runtime
        .mob_handle()
        .events()
        .latest_cursor()
        .await
        .expect("cursor before new generation");

    // Open both long-lived routes while the alias is absent. Their initial
    // prime therefore cannot overwrite the cached public labels.
    let mob_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mob/events")
                .body(Body::empty())
                .expect("mob SSE request"),
        )
        .await
        .expect("mob SSE response");
    let structural_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/meta/mob_events/stream?after_seq={after_seq}&identity={identity}"
                ))
                .body(Body::empty())
                .expect("structural SSE request"),
        )
        .await
        .expect("structural SSE response");

    let mut secret_spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        identity.to_string(),
        Some("secret member".into()),
        None,
        None,
    );
    secret_spec.labels = Some(BTreeMap::from([("org".to_string(), "secret".to_string())]));
    runtime
        .spawn(secret_spec)
        .await
        .expect("spawn secret member");
    let member_id = MeerkatId::from(identity);
    let mut proof_stream = runtime
        .mob_handle()
        .subscribe_agent_events(&member_id)
        .await
        .expect("proof event stream");
    runtime
        .mob_handle()
        .member(&member_id)
        .await
        .expect("secret member handle")
        .send("emit a test event", HandlingMode::Queue)
        .await
        .expect("secret member turn");
    tokio::time::timeout(HANG_GUARD, proof_stream.next())
        .await
        .expect("secret member should emit an event")
        .expect("proof stream should remain open");

    assert_sse_emits_no_identity(mob_response, identity).await;
    assert_sse_emits_no_identity(structural_response, identity).await;
    runtime.shutdown().await;
}

#[tokio::test]
async fn event_surfaces_do_not_reauthorize_secret_generation_as_public_same_alias() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let identity = "secret-then-public";
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "observe-mob".to_string(),
                actions: vec!["mob.observe".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "view-all".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["*".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-secret-label".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                match_labels: BTreeMap::from([("org".to_string(), "secret".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("access controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    let events_view = runtime.mob_handle().events();
    let before_secret = events_view
        .latest_cursor()
        .await
        .expect("cursor before secret generation");

    let mut secret_spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        identity.to_string(),
        Some("secret generation".into()),
        None,
        None,
    );
    secret_spec.labels = Some(BTreeMap::from([("org".to_string(), "secret".to_string())]));
    runtime
        .spawn(secret_spec)
        .await
        .expect("spawn secret generation");
    let secret_spawn_cursor = events_view
        .poll_strict(before_secret, 128)
        .await
        .expect("secret spawn events")
        .into_iter()
        .find_map(|event| match event.kind {
            MobEventKind::MemberSpawned(spawned) if spawned.agent_identity.as_str() == identity => {
                Some(event.cursor)
            }
            _ => None,
        })
        .expect("secret member_spawned cursor");

    // Subscribe while the secret incarnation is current, then leave the body
    // unpolled so its attributed event remains queued until after the alias is
    // rebound to a public incarnation.
    let mob_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/mob/events")
                .body(Body::empty())
                .expect("mob SSE request"),
        )
        .await
        .expect("mob SSE response");
    let member_id = MeerkatId::from(identity);
    let mut proof_stream = runtime
        .mob_handle()
        .subscribe_agent_events(&member_id)
        .await
        .expect("secret proof event stream");
    runtime
        .mob_handle()
        .member(&member_id)
        .await
        .expect("secret member handle")
        .send("emit a secret event", HandlingMode::Queue)
        .await
        .expect("secret member turn");
    tokio::time::timeout(HANG_GUARD, proof_stream.next())
        .await
        .expect("secret member should emit an event")
        .expect("proof stream should remain open");

    let before_public = events_view
        .latest_cursor()
        .await
        .expect("cursor before public alias projection");
    // A second exact member binding projects to the same durable console
    // alias. Its raw id sorts after the first in the roster projection, so the
    // legacy alias-keyed ABAC cache sees this public row as current. Protected
    // event surfaces must nevertheless authorize each event by runtime+fence.
    let public_runtime_identity = "zz-public-incarnation";
    let mut public_spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        public_runtime_identity.to_string(),
        Some("public alias incarnation".into()),
        None,
        None,
    );
    public_spec.labels = Some(BTreeMap::from([
        ("agent_identity".to_string(), identity.to_string()),
        ("org".to_string(), "public".to_string()),
    ]));
    runtime
        .mob_handle()
        .spawn_spec(public_spec)
        .await
        .expect("spawn exact public binding for the reused alias");
    let public_spawn_cursor = events_view
        .poll_strict(before_public, 128)
        .await
        .expect("public alias events")
        .into_iter()
        .find_map(|event| match event.kind {
            MobEventKind::MemberSpawned(spawned)
                if spawned.agent_identity.as_str() == public_runtime_identity =>
            {
                Some(event.cursor)
            }
            _ => None,
        })
        .expect("public alias member_spawned cursor");

    for method in ["meta/mob_events/query", "meta/mob_events/subscribe"] {
        let page = rpc(
            &app,
            method,
            json!({
                "after_seq": before_secret,
                "event_types": ["member_spawned"],
                "limit": 1,
            }),
        )
        .await;
        assert_eq!(page["error"], Value::Null, "{method}: {page:#?}");
        let cursors = page["result"]["events"]
            .as_array()
            .expect("event array")
            .iter()
            .filter_map(|event| event["cursor"].as_u64())
            .collect::<Vec<_>>();
        assert!(
            !cursors.contains(&secret_spawn_cursor),
            "historical secret generation leaked through {method}: {page:#?}"
        );
        assert!(
            cursors.contains(&public_spawn_cursor),
            "current public binding should remain visible in {method}: {page:#?}"
        );
        assert_eq!(
            cursors.len(),
            1,
            "authorization-denied rows must not consume the visible page limit: {page:#?}"
        );
        assert_eq!(page["result"]["next_after_seq"], public_spawn_cursor);
    }

    let structural_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/meta/mob_events/stream?after_seq={before_secret}"))
                .body(Body::empty())
                .expect("structural SSE request"),
        )
        .await
        .expect("structural SSE response");
    assert_structural_sse_excludes_and_includes_cursor(
        structural_response,
        secret_spawn_cursor,
        public_spawn_cursor,
    )
    .await;

    // Reverse the starvation order as well: a newer hidden generation must
    // not consume a backwards snapshot's limit and hide the earlier public
    // generation. Empty forward pages still advance over the hidden raw row,
    // and subscribe resumes from that frontier without losing the next public
    // event.
    let before_latest_secret = events_view
        .latest_cursor()
        .await
        .expect("cursor before latest secret alias projection");
    let latest_secret_runtime_identity = "zzz-secret-incarnation";
    let mut latest_secret_spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        latest_secret_runtime_identity.to_string(),
        Some("latest secret alias incarnation".into()),
        None,
        None,
    );
    latest_secret_spec.labels = Some(BTreeMap::from([
        ("agent_identity".to_string(), identity.to_string()),
        ("org".to_string(), "secret".to_string()),
    ]));
    runtime
        .mob_handle()
        .spawn_spec(latest_secret_spec)
        .await
        .expect("spawn latest exact secret binding");
    let latest_secret_cursor = events_view
        .poll_strict(before_latest_secret, 128)
        .await
        .expect("latest secret alias events")
        .into_iter()
        .find_map(|event| match event.kind {
            MobEventKind::MemberSpawned(spawned)
                if spawned.agent_identity.as_str() == latest_secret_runtime_identity =>
            {
                Some(event.cursor)
            }
            _ => None,
        })
        .expect("latest secret alias member_spawned cursor");
    let latest_secret_frontier = events_view
        .latest_cursor()
        .await
        .expect("raw frontier after latest secret alias projection");

    // The raw ledger keeps moving underneath these snapshots: every spawned
    // member's kickoff objective appends structural lifecycle rows on its own
    // schedule (observed live under suite load: `MemberKickoffUpdated
    // { phase: Started }` for "zz-public-incarnation" landing one row past
    // the captured frontier). Those rows are not `member_spawned` events, so
    // they can never enter the filtered pages below - but they DO advance
    // the raw frontier, which makes frontier EQUALITY a race against the
    // kickoff tasks. Assert the real properties instead: the reported
    // frontier advanced over the hidden raw row (>= the captured frontier)
    // and is an honest ledger position (<= the raw frontier read after the
    // call).
    let backward = rpc(
        &app,
        "meta/mob_events/query",
        json!({ "event_types": ["member_spawned"], "limit": 1 }),
    )
    .await;
    assert_eq!(backward["error"], Value::Null, "{backward:#?}");
    assert_eq!(
        backward["result"]["events"][0]["cursor"],
        public_spawn_cursor
    );
    assert_eq!(backward["result"]["events"].as_array().unwrap().len(), 1);
    let backward_next = backward["result"]["next_after_seq"]
        .as_u64()
        .expect("backward next_after_seq");
    let raw_frontier_after_backward = events_view
        .latest_cursor()
        .await
        .expect("raw frontier after backward query");
    assert!(
        backward_next >= latest_secret_frontier && backward_next <= raw_frontier_after_backward,
        "backwards snapshot must expose the raw ledger frontier (captured \
         {latest_secret_frontier}, reported {backward_next}, raw now \
         {raw_frontier_after_backward})"
    );

    let empty_subscribe = rpc(
        &app,
        "meta/mob_events/subscribe",
        json!({
            "after_seq": public_spawn_cursor,
            "event_types": ["member_spawned"],
            "limit": 1,
        }),
    )
    .await;
    assert_eq!(
        empty_subscribe["error"],
        Value::Null,
        "{empty_subscribe:#?}"
    );
    assert!(
        empty_subscribe["result"]["events"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "hidden-only snapshot should remain empty: {empty_subscribe:#?}"
    );
    // Same bounded frontier contract as the backwards snapshot above: the
    // empty page must have advanced OVER the hidden latest-secret row, and
    // late kickoff-lifecycle rows (`MemberKickoffUpdated { phase: Started }`
    // from an earlier spawn's async kickoff) may already sit past the
    // captured frontier.
    let empty_next = empty_subscribe["result"]["next_after_seq"]
        .as_u64()
        .expect("empty subscribe next_after_seq");
    let raw_frontier_after_subscribe = events_view
        .latest_cursor()
        .await
        .expect("raw frontier after empty subscribe");
    assert!(
        empty_next >= latest_secret_frontier && empty_next <= raw_frontier_after_subscribe,
        "empty page must advance over the hidden raw row to a real ledger \
         frontier (captured {latest_secret_frontier}, reported {empty_next}, \
         raw now {raw_frontier_after_subscribe})"
    );

    let before_next_public = events_view
        .latest_cursor()
        .await
        .expect("cursor before next public alias projection");
    let next_public_runtime_identity = "zzzz-public-incarnation";
    let mut next_public_spec = SpawnMemberSpec::from_wire(
        "lead".to_string(),
        next_public_runtime_identity.to_string(),
        Some("next public alias incarnation".into()),
        None,
        None,
    );
    next_public_spec.labels = Some(BTreeMap::from([
        ("agent_identity".to_string(), identity.to_string()),
        ("org".to_string(), "public".to_string()),
    ]));
    runtime
        .mob_handle()
        .spawn_spec(next_public_spec)
        .await
        .expect("spawn next exact public binding");
    let next_public_cursor = events_view
        .poll_strict(before_next_public, 128)
        .await
        .expect("next public alias events")
        .into_iter()
        .find_map(|event| match event.kind {
            MobEventKind::MemberSpawned(spawned)
                if spawned.agent_identity.as_str() == next_public_runtime_identity =>
            {
                Some(event.cursor)
            }
            _ => None,
        })
        .expect("next public alias member_spawned cursor");
    let subscribe_url = empty_subscribe["result"]["subscribe_url"]
        .as_str()
        .expect("subscribe URL");
    let resumed_response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(subscribe_url)
                .body(Body::empty())
                .expect("resumed structural SSE request"),
        )
        .await
        .expect("resumed structural SSE response");
    assert_structural_sse_excludes_and_includes_cursor(
        resumed_response,
        latest_secret_cursor,
        next_public_cursor,
    )
    .await;
    assert_sse_emits_no_identity(mob_response, identity).await;

    runtime.shutdown().await;
}

#[tokio::test]
async fn public_member_ingress_rejects_encoded_roster_ids_before_abac_and_resolution() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-views".to_string(),
                actions: vec!["agent.view".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-delivery-view".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                agents: vec!["delivery".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "everyone-spawns".to_string(),
                actions: vec!["agent.spawn".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    // Pre-fix, ABAC evaluated this raw spelling (matching the broad allow but
    // not the targeted deny), then member resolution decoded it to
    // `delivery`. Public ingress must reject before either step.
    let encoded_rpc = rpc(
        &app,
        "meta/get_member",
        json!({ "member_id": "mk--delivery" }),
    )
    .await;
    assert_eq!(encoded_rpc["error"]["code"], json!(-32602));
    assert!(
        encoded_rpc["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("encoded roster-id")),
        "{encoded_rpc:#?}"
    );

    assert_eq!(
        get_status(&app, "/agents/mk--delivery/events").await,
        StatusCode::BAD_REQUEST,
        "per-agent SSE must reject encoded roster ids before its agent.view decision"
    );
    assert_eq!(
        get_status(&app, "/agents/%20delivery%20/events").await,
        StatusCode::FORBIDDEN,
        "per-agent SSE must trim the public alias before its targeted agent.view decision"
    );

    let forged_label = rpc(
        &app,
        "meta/ensure_member",
        json!({
            "role": "lead",
            "agent_identity": "raw-imposter",
            "labels": { "agent_identity": "delivery" },
        }),
    )
    .await;
    assert_eq!(forged_label["error"]["code"], json!(-32602));
    assert!(
        forged_label["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("runtime-authoritative")),
        "{forged_label:#?}"
    );

    #[derive(Debug)]
    struct HideDelivery;

    impl ConsoleVisibilityPolicy for HideDelivery {
        fn member_visible(&self, member: &ConsoleMember) -> bool {
            member.agent_identity != "delivery"
        }
    }

    let hidden_app = runtime.build_reference_app_router_with_console_visibility_policy(
        decision_state(false),
        Arc::new(HideDelivery),
    );
    assert_eq!(
        get_status(&hidden_app, "/agents/delivery/events").await,
        StatusCode::NOT_FOUND,
        "a visibility-hidden agent must be rejected before SSE subscription"
    );

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn topology_plan_and_audit_capabilities_follow_endpoint_scoped_grants() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    runtime
        .set_topology_control_policy(TopologyControlPolicy {
            mode: TopologyControlMode::ReadOnly,
            ..TopologyControlPolicy::default()
        })
        .expect("read-only topology policy");
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "anonymous-topology-view".to_string(),
            actions: vec!["agent.view".to_string(), "topology.view".to_string()],
            agents: vec!["*".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("topology controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    let capabilities = rpc(&app, "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .expect("capability methods");
    assert!(methods.iter().any(|method| method == "meta/topology/query"));
    assert!(
        !methods.iter().any(|method| method == "meta/topology/plan"),
        "view-only callers must not be offered a planning oracle: {capabilities:#?}"
    );
    assert!(
        !methods
            .iter()
            .any(|method| method == "meta/topology/audit/query"),
        "audit is an independent sensitive permission: {capabilities:#?}"
    );

    let query = rpc(&app, "meta/topology/query", json!({})).await;
    let revision = query["result"]["revision"]
        .as_u64()
        .expect("topology revision");
    let connect = json!({
        "expected_revision": revision,
        "operations": [{
            "action": "connect",
            "edge": {
                "a": {"identity": "router"},
                "b": {"identity": "delivery"}
            }
        }]
    });
    let denied_without_action = rpc(&app, "meta/topology/plan", connect.clone()).await;
    assert_eq!(denied_without_action["error"]["code"], json!(-32030));
    assert_eq!(
        denied_without_action["error"]["data"]["action"],
        json!("topology.connect")
    );
    let denied_audit = rpc(&app, "meta/topology/audit/query", json!({})).await;
    assert_eq!(denied_audit["error"]["code"], json!(-32030));
    assert_eq!(
        denied_audit["error"]["data"]["action"],
        json!("topology.audit")
    );

    // A broad capability flag is not enough: granting connect only on one
    // endpoint advertises planning but the concrete pair still fails closed.
    controller
        .upsert_rule(AccessRule {
            id: "connect-router-only".to_string(),
            actions: vec!["topology.connect".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        })
        .expect("live connect grant");
    let capabilities = rpc(&app, "meta/capabilities", json!({})).await;
    assert!(
        capabilities["result"]["methods"]
            .as_array()
            .expect("capability methods")
            .iter()
            .any(|method| method == "meta/topology/plan")
    );
    let denied_other_endpoint = rpc(&app, "meta/topology/plan", connect).await;
    assert_eq!(denied_other_endpoint["error"]["code"], json!(-32030));
    assert_eq!(
        denied_other_endpoint["error"]["data"]["resource"],
        json!("delivery")
    );

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn multipart_send_denied_does_not_write_blob_before_access_gate() {
    // Regression: the multipart `meta/console/send` path must run the
    // `agent.send` ABAC gate on the target identity BEFORE externalizing /
    // persisting uploaded image bytes. Otherwise a caller denied send to an
    // identity can still write attacker-supplied bytes into that identity's
    // blob store (a pre-auth side effect / storage-amplification vector).
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(anonymous_router_only_config()).expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    // `delivery` is NOT granted agent.send (only `router` is).
    let image_bytes = b"denied-multipart-png-bytes";
    let boundary = "meta-access-boundary";
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "denied-multipart-send",
        "method": "meta/console/send",
        "params": {
            "identity": "delivery",
            "origin": "test",
            "idempotency_key": "denied-multipart-send",
            "content": [
                { "type": "image_upload", "upload_id": "u1", "media_type": "image/png" }
            ]
        }
    });
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"payload\"\r\n");
    body.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
    body.extend_from_slice(payload.to_string().as_bytes());
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file:u1\"; filename=\"x.png\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: image/png\r\n\r\n");
    body.extend_from_slice(image_bytes);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc/multipart")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(body))
                .expect("multipart request"),
        )
        .await
        .expect("multipart response");
    assert_eq!(response.status(), StatusCode::OK);
    let resp_body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("multipart body");
    let resp_json: Value = serde_json::from_slice(&resp_body).expect("multipart json");
    assert_eq!(
        resp_json["error"]["code"],
        json!(-32030),
        "denied multipart send must be access-denied: {resp_json:#?}"
    );
    assert_eq!(resp_json["error"]["data"]["kind"], json!("access_denied"));

    // The uploaded bytes must NOT have been written: the content-addressed
    // blob is not retrievable (the gate fired before externalization). The
    // blob id hashes `media_type || 0x00 || bytes` (see compute_blob_id).
    let mut hasher = Sha256::new();
    hasher.update(b"image/png");
    hasher.update([0]);
    hasher.update(image_bytes);
    let blob_id = format!("sha256:{:x}", hasher.finalize());
    let blob_status = get_status(&app, &format!("/blobs/{blob_id}")).await;
    assert_eq!(
        blob_status,
        StatusCode::NOT_FOUND,
        "denied upload bytes must not be persisted before the access gate"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A new deployment's controller names no admin, so no console caller can
/// configure it: authentication is not administration. Trusted local setup
/// names the first admin (see the checked HTTP controls in the controller).
#[tokio::test]
async fn a_fresh_console_cannot_configure_access_without_a_named_admin() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    // Fresh deployment: controller present, disabled, no admins.
    let controller = AccessController::disabled();
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    let status = rpc(&app, "meta/access/status", json!({})).await;
    assert_eq!(status["result"]["enabled"], json!(false));
    assert_eq!(status["result"]["can_administer"], json!(false));

    // The console caller can neither read the configuration nor appoint an
    // admin.
    let set = rpc(
        &app,
        "meta/access/set",
        json!({ "config": {
            "enabled": true,
            "admins": ["root@example.test"],
            "rules": [
                { "id": "everyone-views-router", "actions": ["agent.view"], "agents": ["router"] }
            ],
        }}),
    )
    .await;
    assert_eq!(set["error"]["code"], json!(-32030), "set: {set:#?}");
    let get_config = rpc(&app, "meta/access/get", json!({})).await;
    assert_eq!(get_config["error"]["code"], json!(-32030));
    let (config, revision) = controller.snapshot();
    assert_eq!(revision, 0, "nothing was written");
    assert_eq!(*config, AccessControlConfig::default());

    // Enabling without admins is rejected (anti-lockout).
    assert!(
        controller
            .replace_config(AccessControlConfig {
                enabled: true,
                ..AccessControlConfig::default()
            })
            .is_err()
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A label-keyed rule must resolve on the timeline read path even when the
/// caller never hit `/console/experience` first — the handler primes the
/// attribute cache from the roster itself. Guards the seam-priming fix
/// (shared by the windowed REST handler, the SSE timeline stream, and the
/// RPC/SSE event surfaces): without priming, the label rule would fail closed
/// and the labelled agent's frames would wrongly vanish.
#[tokio::test]
async fn timeline_role_rules_resolve_without_prior_experience() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    // Everyone may view + send agents whose role is "lead" (the fixture
    // members' profile). Role is an attribute that only resolves through the
    // primed cache — an identity-only surface can't see it otherwise.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "lead-role-only".to_string(),
            actions: vec!["agent.view".to_string(), "agent.send".to_string()],
            roles: vec!["lead".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    // The send gate itself resolves the role only because the RPC seam primes
    // the cache — without priming this would fail closed (`-32030`) and no
    // frame would exist.
    let send = rpc(
        &app,
        "meta/console/send",
        json!({
            "identity": "router",
            "content": "ping",
            "origin": "test",
            "idempotency_key": "role-cold-send",
        }),
    )
    .await;
    assert_eq!(
        send["error"],
        Value::Null,
        "role-keyed send must resolve cold: {send:#?}"
    );

    // Query the timeline cold (no prior /console/experience). The per-frame
    // `agent.view` filter resolves the role only because the read path primes;
    // without priming the role allow would fail closed and the frame would
    // wrongly vanish.
    // Querying the timeline cold likewise resolves the role attribute through
    // the read-path priming (the response is access-denied only if priming is
    // missing).
    let page = rpc(
        &app,
        "meta/console/query_timeline",
        json!({ "mode": "recent", "limit": 200 }),
    )
    .await;
    assert_eq!(
        page["error"],
        Value::Null,
        "cold timeline query must succeed: {page:#?}"
    );
    // Any frames returned belong only to role-matched agents.
    if let Some(frames) = page["result"]["frames"].as_array() {
        assert!(
            frames
                .iter()
                .all(|frame| frame["identity"] == json!("router")),
            "only role-matched agents are visible: {frames:#?}"
        );
    }

    // The SSE timeline stream is reachable for the caller and primes the same
    // cache before its per-frame filter.
    assert_eq!(
        get_status(&app, "/console/timeline/stream").await,
        StatusCode::OK
    );

    let _ = runtime.mob_handle().stop().await;
}

/// Regression: REST `/console/send` evaluates the `agent.send` decision
/// before any cache-warming request (experience/timeline/RPC) has run, so
/// the handler must prime the attribute cache itself. Without priming, a
/// label-scoped deny rule does not match on a cold cache (the decision
/// degrades to a bare-identity resource) and a scripted caller whose FIRST
/// request is `/console/send` reaches a member the rule was meant to
/// exclude.
#[tokio::test]
async fn rest_console_send_resolves_label_deny_on_cold_cache() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    // A member the deny rule is scoped to by label.
    runtime
        .spawn(
            SpawnMemberSpec::from_wire(
                "lead".to_string(),
                MeerkatId::from("red-shadow").to_string(),
                Some("You are red-shadow.".into()),
                None,
                None,
            )
            .with_labels(BTreeMap::from([("team".to_string(), "red".to_string())])),
        )
        .await
        .expect("spawn labeled member");
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-sends".to_string(),
                actions: vec!["agent.send".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-red-team-send".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.send".to_string()],
                match_labels: BTreeMap::from([("team".to_string(), "red".to_string())]),
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    let rest_send = |identity: &'static str, idempotency_key: &'static str| {
        let app = app.clone();
        async move {
            app.oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/console/send")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "identity": identity,
                            "content": "hello",
                            "origin": "test",
                            "idempotency_key": idempotency_key,
                        })
                        .to_string(),
                    ))
                    .expect("send request"),
            )
            .await
            .expect("send response")
            .status()
        }
    };

    // FIRST request of the process: the label-scoped deny must already
    // resolve — without handler-level priming this read 200.
    assert_eq!(
        rest_send("red-shadow", "cold-deny-send").await,
        StatusCode::FORBIDDEN,
        "label-scoped deny must resolve on a cold cache"
    );

    // Members outside the deny scope still pass the same gate cold.
    assert_ne!(
        rest_send("router", "cold-allow-send").await,
        StatusCode::FORBIDDEN,
        "non-matching members must keep passing the send gate"
    );

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn timeline_rpc_is_filtered_per_caller() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let controller = AccessController::new(anonymous_router_only_config()).expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    // Seed timeline frames for both identities through console sends.
    // The send to "delivery" is access-denied, so only "router" frames
    // can exist; query to prove filtering.
    let _ = rpc(
        &app,
        "meta/console/send",
        json!({
            "identity": "router",
            "content": "ping",
            "origin": "test",
            "idempotency_key": "timeline-send",
        }),
    )
    .await;

    let page = rpc(
        &app,
        "meta/console/query_timeline",
        json!({ "mode": "recent", "limit": 200 }),
    )
    .await;
    let frames = page["result"]["frames"].as_array().expect("frames");
    assert!(
        frames
            .iter()
            .all(|frame| frame["identity"] == json!("router")),
        "timeline must only contain visible identities: {frames:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// §9.3 memory.* events with no affected identity land on the timeline
/// attributed to `_system`. The aggregator exempts that identity from the
/// per-roster visibility gate (it has no roster record), so the ABAC
/// boundary for those frames is the RPC layer's
/// `timeline_frame_visible_to`: an unscoped `agent.view` grant sees
/// them, while a grant scoped to specific agents must not.
#[tokio::test]
async fn system_memory_frames_respect_timeline_access_filtering() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    runtime.memory_event_sink().emit(
        meerkat_meta::memory::events::MemoryTimelineEvent::DreamCompleted {
            realm: "default".to_string(),
            run_id: "run-acl-dream-1".to_string(),
            ops_committed: 1,
            detail: json!({ "phase": "test" }),
        },
    );

    let system_frames = |page: &Value| -> Vec<Value> {
        page["result"]["frames"]
            .as_array()
            .expect("frames")
            .iter()
            .filter(|frame| frame["identity"] == json!("_system"))
            .cloned()
            .collect()
    };

    // Unscoped viewer first: proves the `_system` frame actually reaches
    // the timeline (so the scoped assertion below cannot pass vacuously).
    // The sink append + aggregator projection are async — poll briefly.
    let open_controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "everyone-views-everything".to_string(),
            actions: vec!["agent.view".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("open controller");
    runtime.set_access_controller(open_controller);
    let open_app = runtime.build_reference_app_router(decision_state(false));
    let mut seen = Vec::new();
    for _ in 0..80 {
        let page = rpc(
            &open_app,
            "meta/console/query_timeline",
            json!({ "mode": "recent", "limit": 200 }),
        )
        .await;
        seen = system_frames(&page);
        if !seen.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        seen.iter()
            .any(|frame| frame["kind"] == json!("memory.dream.completed")),
        "unscoped agent.view must see the _system memory event: {seen:#?}"
    );

    // Scoped viewer: agent.view limited to "router" — `_system` frames are
    // filtered per-caller even though they are aggregator-visible.
    let scoped_controller =
        AccessController::new(anonymous_router_only_config()).expect("scoped controller");
    runtime.set_access_controller(scoped_controller);
    let scoped_app = runtime.build_reference_app_router(decision_state(false));
    let page = rpc(
        &scoped_app,
        "meta/console/query_timeline",
        json!({ "mode": "recent", "limit": 200 }),
    )
    .await;
    assert!(
        system_frames(&page).is_empty(),
        "agent-scoped viewers must not see _system frames: {page:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// `mob.observe` opens the whole-mob event surface, but per-agent
/// `agent.view` still filters which agents' events flow through it — a
/// mob.observe grant must not reveal the events/lifecycle of an agent the
/// caller is denied `agent.view` on.
#[tokio::test]
async fn mob_observe_does_not_bypass_per_agent_view() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    // Anonymous callers may observe the mob and view "router" only.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "everyone-observes".to_string(),
                actions: vec!["mob.observe".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "everyone-views-router".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));

    // The mob.observe gate opens the surface (not a -32030 denial)...
    let page = rpc(&app, "meta/mob_events/query", json!({})).await;
    assert_eq!(
        page["error"],
        Value::Null,
        "observe surface open: {page:#?}"
    );
    let events = page["result"]["events"].as_array().expect("events");
    // ...but every agent-attributed event belongs to the one viewable agent.
    // "delivery" was spawned in the fixture; its lifecycle must not leak.
    assert!(
        events.iter().all(|event| {
            event["agent_identity"].is_null() || event["agent_identity"] == json!("router")
        }),
        "mob.observe must not surface denied agents' events: {events:#?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event["agent_identity"] == json!("router")),
        "router's own ledger entries should still be visible: {events:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

// ---------------------------------------------------------------------------
// The mob status read: queue, health and limits per member
// ---------------------------------------------------------------------------

/// The rows of a `meta/mob_status` answer by member name.
fn mob_status_rows(answer: &Value) -> BTreeMap<String, Value> {
    answer["result"]["members"]
        .as_array()
        .unwrap_or_else(|| panic!("a mob status answer lists members: {answer:#}"))
        .iter()
        .map(|row| {
            let identity = row["identity"]
                .as_str()
                .unwrap_or_else(|| panic!("a mob status row names its member: {row:#}"));
            (identity.to_string(), row.clone())
        })
        .collect()
}

/// Whether a mob status row carries the member's facts, each one observed:
/// the work the mob holds in flight for it and the deliveries parked behind
/// its admission as numbers, and its health as one of the mob's classes.
fn mob_status_row_carries_observed_facts(row: &Value) -> bool {
    let observed_number =
        |fact: &Value| fact["state"] == json!("observed") && fact["value"].is_u64();
    row["answer"] == json!("facts")
        && observed_number(&row["in_flight_work"])
        && observed_number(&row["admission_parked"])
        && row["health"]["state"] == json!("observed")
        && ["healthy", "degraded", "wedged", "unknown"]
            .iter()
            .any(|class| row["health"]["value"] == json!(class))
}

/// A model that holds every call until the row releases it, and then answers
/// as the fixture's own model does. A member's first turn starts at its spawn
/// and runs beside the row: while this model holds the turn's call, the member
/// stays in that turn.
struct HeldModel {
    answers: TestClient,
    /// One permit for each call that has reached the model.
    reached: tokio::sync::Semaphore,
    released: tokio::sync::watch::Sender<bool>,
}

impl HeldModel {
    fn new() -> Self {
        Self {
            answers: TestClient::default(),
            reached: tokio::sync::Semaphore::new(0),
            released: tokio::sync::watch::channel(false).0,
        }
    }

    /// Wait until `calls` calls have reached the model.
    async fn holds(&self, calls: u32) {
        tokio::time::timeout(Duration::from_secs(30), self.reached.acquire_many(calls))
            .await
            .unwrap_or_else(|_| panic!("{calls} calls reach the model within 30 seconds"))
            .expect("the model's semaphore stays open")
            .forget();
    }

    /// Let every held call answer, and every later one.
    fn release(&self) {
        self.released.send_replace(true);
    }
}

#[async_trait::async_trait]
impl LlmClient for HeldModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        self.answers.project_replay_messages(messages)
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let mut released = self.released.subscribe();
        Box::pin(async_stream::stream! {
            self.reached.add_permits(1);
            // The sender lives as long as the model: the wait ends released.
            let _ = released.wait_for(|released| *released).await;
            let mut answer = self.answers.stream(request);
            while let Some(event) = answer.next().await {
                yield event;
            }
        })
    }

    fn provider(&self) -> meerkat_core::Provider {
        self.answers.provider()
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// Wait until the mob has recorded an observation of `member`, as the caller
/// `bearer` (none: a caller with no token), who may view it.
///
/// The mob records a member's work in flight and health from a status read
/// (`meta/member_status`) that finds the member free to answer. A read that
/// meets the member in a turn is answered all the same and records nothing,
/// so a status read that answered does not show that the mob holds the
/// member's facts. This asks `meta/mob_status` for them, and reads the
/// member's status again for as long as they are not observed.
async fn member_status_recorded(app: &axum::Router, bearer: Option<&str>, member: &str) {
    let ask = |method: &'static str, params: Value| async move {
        match bearer {
            Some(bearer) => rpc_as(app, bearer, method, params).await,
            None => rpc(app, method, params).await,
        }
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let recorded = ask("meta/mob_status", json!({ "members": [member] })).await;
        assert_eq!(recorded["error"], Value::Null, "{recorded:#}");
        if mob_status_row_carries_observed_facts(&mob_status_rows(&recorded)[member]) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the mob records {member}'s facts within 30 seconds of status reads: {recorded:#}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
        let status = ask("meta/member_status", json!({ "member_id": member })).await;
        assert_eq!(status["error"], Value::Null, "{status:#}");
    }
}

/// One read answers, for each member its caller may view, the work in flight,
/// the deliveries parked behind the member's admission and its health, beside
/// the limit that bounds the parked deliveries. The work in flight and the
/// health are the mob's record of the member: they read `not_observed`, and
/// never as a zero, until a status read has found the member free to answer,
/// and are observed from then on. A member the access rules
/// refuse the caller reads `hidden` when the request names it: the row holds
/// its name and that word and nothing else, so no fact of it reads as a zero,
/// and a name no member holds reads the same for that caller. An
/// administrator reads the refused member's facts, and reads a name no member
/// holds as `unknown`. The answer tells every caller who is not entitled to
/// all members that it may be incomplete, whether or not it left one out, and
/// a member such a caller may not view changes no byte of it. A mob the
/// gateway does not serve to the caller is refused as on every other request.
#[tokio::test]
async fn the_mob_status_read_answers_facts_per_member_and_hidden_for_a_refused_one() {
    // A member's first turn, its kickoff, starts at its spawn and runs beside
    // the row. The model holds both members' first turns open until the row
    // has read each member's status once, so every run of the row reads them
    // in a turn.
    let model = Arc::new(HeldModel::new());
    let (_temp_dir, mut runtime) = build_access_runtime_fixture_with_model(model.clone()).await;
    model.holds(2).await;
    // Callers with no token view "router" only; root is the administrator.
    let controller = AccessController::new(anonymous_router_only_config()).expect("controller");
    runtime.set_access_controller(controller);
    let app = runtime.build_reference_app_router(decision_state(false));
    let root = person_token("root@example.test");
    const ABSENT: &str = "nobody-holds-this-name";
    let named = json!({ "members": ["router", "delivery", ABSENT] });

    // The mob records a member's work in flight and health from a status
    // read that finds the member free to answer. Each of these two reads
    // meets its member in a turn: it is answered, and records nothing.
    let status = rpc(&app, "meta/member_status", json!({ "member_id": "router" })).await;
    assert_eq!(status["error"], Value::Null, "{status:#}");
    let status = rpc_as(
        &app,
        &root,
        "meta/member_status",
        json!({ "member_id": "delivery" }),
    )
    .await;
    assert_eq!(status["error"], Value::Null, "{status:#}");
    // So neither fact of either member is observed yet, and neither is read
    // as a zero. This is how the recorded facts of a member in a turn read
    // today; whether a status read that meets a member in a turn should
    // record its open run is an open product question.
    let unobserved = rpc_as(
        &app,
        &root,
        "meta/mob_status",
        json!({ "members": ["router", "delivery"] }),
    )
    .await;
    assert_eq!(unobserved["error"], Value::Null, "{unobserved:#}");
    let rows = mob_status_rows(&unobserved);
    for member in ["router", "delivery"] {
        for fact in ["in_flight_work", "health"] {
            assert_eq!(
                rows[member][fact],
                json!({ "state": "not_observed", "cause": "never_observed" }),
                "{member}'s {fact} is not observed while no status read has found it free: {unobserved:#}"
            );
        }
    }
    // The turns end, and each member's status is read, as a caller who may,
    // until the mob has recorded it: the facts below are observations.
    model.release();
    member_status_recorded(&app, None, "router").await;
    member_status_recorded(&app, Some(&root), "delivery").await;

    // With no member named, the read lists the members the caller may view.
    let listed = rpc(&app, "meta/mob_status", json!({})).await;
    assert_eq!(listed["error"], Value::Null, "{listed:#}");
    let rows = mob_status_rows(&listed);
    assert_eq!(
        rows.keys().map(String::as_str).collect::<Vec<_>>(),
        ["router"],
        "a caller is listed the members it may view and no other: {listed:#}"
    );
    assert!(
        mob_status_row_carries_observed_facts(&rows["router"]),
        "the viewable member's facts are observed: {listed:#}"
    );
    // A depth is read beside the limit in force for it.
    assert_eq!(
        listed["result"]["limits"]["member_admission_lane_capacity"],
        json!(meerkat_mob::MEMBER_ADMISSION_LANE_CAPACITY),
        "{listed:#}"
    );
    // The answer says that it may leave members out to every caller who is
    // not entitled to all of them, whether or not it left one out.
    assert_eq!(
        listed["result"]["view"],
        json!("may_be_incomplete"),
        "{listed:#}"
    );
    // A member the caller may not view changes nothing in that answer: with
    // one more of them in the mob it reads byte for byte the same.
    runtime
        .spawn(SpawnMemberSpec::from_wire(
            "lead".to_string(),
            MeerkatId::from("archive").to_string(),
            Some("You are archive.".to_string().into()),
            None,
            None,
        ))
        .await
        .expect("spawn a member the caller may not view");
    let with_one_more = rpc(&app, "meta/mob_status", json!({})).await;
    assert_eq!(
        with_one_more.to_string(),
        listed.to_string(),
        "a member the caller may not view shows in no part of the answer"
    );

    // Named, a member the rules refuse the caller reads hidden, as a name no
    // member holds does, and neither row holds anything but its name and
    // that word.
    let answer = rpc(&app, "meta/mob_status", named.clone()).await;
    assert_eq!(answer["error"], Value::Null, "{answer:#}");
    let rows = mob_status_rows(&answer);
    assert!(
        mob_status_row_carries_observed_facts(&rows["router"]),
        "{answer:#}"
    );
    assert_eq!(
        rows["delivery"],
        json!({ "identity": "delivery", "answer": "hidden" }),
        "a refused member's row holds no fact: {answer:#}"
    );
    assert_eq!(
        rows[ABSENT],
        json!({ "identity": ABSENT, "answer": "hidden" }),
        "a refused caller cannot tell a name no member holds from a member: {answer:#}"
    );

    // An administrator reads the refused member's facts, and a name no member
    // holds as unknown.
    let answer = rpc_as(&app, &root, "meta/mob_status", named).await;
    assert_eq!(answer["error"], Value::Null, "{answer:#}");
    let rows = mob_status_rows(&answer);
    for member in ["router", "delivery"] {
        assert!(
            mob_status_row_carries_observed_facts(&rows[member]),
            "an administrator reads {member}'s facts: {answer:#}"
        );
    }
    assert_eq!(
        rows[ABSENT],
        json!({ "identity": ABSENT, "answer": "unknown" }),
        "{answer:#}"
    );
    // A caller entitled to every member is told the answer is complete.
    assert_eq!(answer["result"]["view"], json!("complete"), "{answer:#}");

    // A mob the gateway does not serve to the caller is refused as on every
    // other request, with the requested id and nothing else.
    let foreign = rpc(
        &app,
        "meta/mob_status",
        json!({ "mob_id": "a-mob-this-gateway-does-not-serve" }),
    )
    .await;
    assert_eq!(
        foreign["error"]["data"],
        json!({
            "kind": "foreign_mob_target",
            "requested_mob_id": "a-mob-this-gateway-does-not-serve",
        }),
        "{foreign:#}"
    );

    let _ = runtime.mob_handle().stop().await;
}

// ---------------------------------------------------------------------------
// §10.3 memory read actions + §9.3 console Memory panel
// ---------------------------------------------------------------------------

/// Seed a bundled store with one record per scope, a supersede chain, a
/// quarantined record, an injection-ledger row, one steward dream's audit
/// rows, and two gated promotions parked in the quarantine queue
/// (`gate-mob-promotion` targeting mob scope, `gate-delivery-promotion`
/// targeting the "delivery" identity). Returns (store, router_active_id,
/// router_quarantined_id, delivery_id, mob_record_id, operator_record_id).
async fn seeded_memory_store(
    root: &std::path::Path,
) -> (
    meerkat_meta::SqliteAgentMemoryStore,
    String,
    String,
    String,
    String,
    String,
) {
    use meerkat_meta::memory::records::{
        InjectionLogEntry, InjectionSurface, MemoryAuthor, MemoryKind,
    };
    use meerkat_meta::{
        AgentMemoryProvider, MemoryScope, NewMemoryRecord, SqliteAgentMemoryStore,
        StagedMemoryStore, StagedMutationBatch, StagedOp, TrustTier,
    };

    struct AlwaysQuarantine;
    impl meerkat_meta::memory::taint::LlmWriteGate for AlwaysQuarantine {
        fn quarantine_reason(
            &self,
            author: &MemoryAuthor,
            _kind: meerkat_meta::memory::staged::StagedBatchKind,
            _evidence: &[meerkat_meta::memory::records::EvidenceRef],
        ) -> Option<String> {
            author.is_llm().then(|| "test taint".to_string())
        }
    }

    let store = SqliteAgentMemoryStore::open(root).expect("open store");
    let record = |title: &str| NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: title.to_string(),
        description: format!("{title} description"),
        body: format!("{title} body"),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    };
    let identity_scope = |identity: &str| MemoryScope::Identity {
        realm: "default".to_string(),
        identity: identity.to_string(),
    };

    let router_root = store
        .remember_authored(
            &identity_scope("router"),
            record("Router root"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("router root");
    let router_tip = store
        .supersede_authored(
            &identity_scope("router"),
            &router_root.memory_id,
            record("Router tip"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("router tip");
    let delivery = store
        .remember_authored(
            &identity_scope("delivery"),
            record("Delivery fact"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("delivery record");
    let mob_record = store
        .remember_authored(
            &MemoryScope::Mob {
                realm: "default".to_string(),
                mob: "access-control-mob".to_string(),
            },
            record("Mob convention"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("mob record");
    store
        .remember_authored(
            &MemoryScope::Realm {
                realm: "default".to_string(),
            },
            record("Realm fact"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("realm record");
    // Operator scope carries a person's cross-mob facts: the panel gates it
    // on operator.memory.read, and another person's on
    // operator.memory.read_any as well.
    let operator_record = store
        .remember_authored(
            &MemoryScope::Operator {
                realm: "default".to_string(),
                operator: "op-luka".to_string(),
            },
            record("Operator preference"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("operator record");

    // Quarantined write: LLM author through the installed write gate.
    store.set_llm_write_gate(Arc::new(AlwaysQuarantine));
    let quarantined = store
        .remember_authored(
            &identity_scope("router"),
            record("Router quarantined claim"),
            MemoryAuthor::Agent {
                identity: "router".to_string(),
            },
        )
        .await
        .expect("quarantined record");
    assert!(
        matches!(
            quarantined.status,
            meerkat_meta::memory::records::RecordStatus::Quarantined { .. }
        ),
        "seed record should land quarantined: {quarantined:?}"
    );

    // One injection-ledger row for the tip record.
    store
        .log_injections(
            "default",
            &[InjectionLogEntry {
                record_id: router_tip.memory_id.clone(),
                identity: "router".to_string(),
                session_key: Some("sess-1".to_string()),
                surface: InjectionSurface::Build,
                at_ms: 1,
            }],
        )
        .await
        .expect("injection row");

    // One steward dream commit → audit rows for the dreams surface.
    let token = store
        .stage(StagedMutationBatch {
            kind: meerkat_meta::memory::staged::StagedBatchKind::FreshWrite,
            realm: "default".to_string(),
            author: MemoryAuthor::Steward {
                run_id: "run-dream-1".to_string(),
            },
            ops: vec![StagedOp::Create {
                id: None,
                scope: MemoryScope::Mob {
                    realm: "default".to_string(),
                    mob: "access-control-mob".to_string(),
                },
                record: record("Dream consolidated"),
                trust: TrustTier::AgentObserved,
                derived_from: Vec::new(),
                rationale: Some("consolidated during dream".to_string()),
                created_at_ms: None,
                updated_at_ms: None,
            }],
        })
        .await
        .expect("stage dream batch");
    store.commit(token).await.expect("commit dream batch");

    // Two gated promotions parked in the queue (staged, never committed):
    // the quarantine panel gates each row on the target scope's read grant.
    let stage_promotion = |scope: MemoryScope, title: &str| {
        let store = store.clone();
        let record = record(title);
        async move {
            store
                .stage(StagedMutationBatch {
                    kind: meerkat_meta::memory::staged::StagedBatchKind::FreshWrite,
                    realm: "default".to_string(),
                    author: MemoryAuthor::Steward {
                        run_id: "run-gate-1".to_string(),
                    },
                    ops: vec![StagedOp::Create {
                        id: None,
                        scope,
                        record,
                        trust: TrustTier::AgentObserved,
                        derived_from: Vec::new(),
                        rationale: Some("gated promotion".to_string()),
                        created_at_ms: None,
                        updated_at_ms: None,
                    }],
                })
                .await
                .expect("stage promotion batch")
        }
    };
    let mob_stage = stage_promotion(
        MemoryScope::Mob {
            realm: "default".to_string(),
            mob: "access-control-mob".to_string(),
        },
        "Promoted mob claim",
    )
    .await;
    store
        .record_pending_promotion(
            "default",
            meerkat_meta::memory::PendingPromotion {
                pending_id: "gate-mob-promotion".to_string(),
                stage_token: mob_stage.token,
                record_id: quarantined.memory_id.clone(),
                scope_kind: "mob".to_string(),
                scope_key: "access-control-mob".to_string(),
                rationale: Some("steward: mob-wide convention".to_string()),
                status: "pending".to_string(),
                created_at_ms: 2,
            },
        )
        .await
        .expect("mob promotion row");
    let delivery_stage =
        stage_promotion(identity_scope("delivery"), "Promoted delivery claim").await;
    store
        .record_pending_promotion(
            "default",
            meerkat_meta::memory::PendingPromotion {
                pending_id: "gate-delivery-promotion".to_string(),
                stage_token: delivery_stage.token,
                record_id: quarantined.memory_id.clone(),
                scope_kind: "identity".to_string(),
                scope_key: "delivery".to_string(),
                rationale: Some("steward: delivery personal fact".to_string()),
                status: "pending".to_string(),
                created_at_ms: 3,
            },
        )
        .await
        .expect("delivery promotion row");

    (
        store,
        router_tip.memory_id,
        quarantined.memory_id,
        delivery.memory_id,
        mob_record.memory_id,
        operator_record.memory_id,
    )
}

#[tokio::test]
async fn memory_panel_reads_seeded_store_without_access_control() {
    let (_temp_dir, runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, tip_id, quarantined_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let app = runtime.build_reference_app_router(decision_state(false));

    // Capability advertisement follows the provider-dependent pattern.
    let capabilities = rpc(&app, "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .expect("methods");
    for method in [
        "meta/memory/panel/records",
        "meta/memory/panel/record",
        "meta/memory/panel/quarantine",
        "meta/memory/panel/dreams",
    ] {
        assert!(
            methods.iter().any(|value| value == method),
            "{method} must be advertised: {methods:#?}"
        );
    }

    // Records: every scope visible, list rows body-free.
    let records = rpc(&app, "meta/memory/panel/records", json!({})).await;
    assert_eq!(records["error"], Value::Null, "{records:#?}");
    let rows = records["result"]["records"].as_array().expect("records");
    assert!(rows.len() >= 5, "all seeded records: {rows:#?}");
    assert!(
        rows.iter().all(|row| row.get("body").is_none()),
        "list rows must be body-free: {rows:#?}"
    );
    assert!(
        rows.iter()
            .any(|row| row["status"]["status"] == json!("quarantined")),
        "quarantined row visible without enforcement: {rows:#?}"
    );

    // Identity filter narrows to that identity's scope.
    let router_rows = rpc(
        &app,
        "meta/memory/panel/records",
        json!({ "identity": "router" }),
    )
    .await;
    let router_rows = router_rows["result"]["records"]
        .as_array()
        .expect("router rows")
        .clone();
    assert!(!router_rows.is_empty());
    assert!(
        router_rows
            .iter()
            .all(|row| row["scope"]["identity"] == json!("router")),
        "identity filter leaked other scopes: {router_rows:#?}"
    );

    // Record detail: body + supersede chain + injection usage.
    let detail = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": tip_id }),
    )
    .await;
    assert_eq!(detail["error"], Value::Null, "{detail:#?}");
    assert_eq!(detail["result"]["record"]["body"], json!("Router tip body"));
    let chain = detail["result"]["chain"].as_array().expect("chain");
    assert_eq!(chain.len(), 2, "root + tip: {chain:#?}");
    assert_eq!(chain[0]["status"]["status"], json!("superseded"));
    assert_eq!(chain[1]["id"], json!(tip_id));
    let injections = detail["result"]["injections"]
        .as_array()
        .expect("injections");
    assert_eq!(injections.len(), 1, "{injections:#?}");
    assert_eq!(injections[0]["surface"], json!("build"));

    // Quarantine queue: records plus both seeded promotions, tokenless.
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(quarantine["error"], Value::Null, "{quarantine:#?}");
    let queue = quarantine["result"]["records"].as_array().expect("queue");
    assert!(
        queue.iter().any(|row| row["id"] == json!(quarantined_id)),
        "{queue:#?}"
    );
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert_eq!(promotions.len(), 2, "{promotions:#?}");
    assert!(
        promotions
            .iter()
            .all(|row| row.get("stage_token").is_none()),
        "stage_token is a commit capability and must never surface: {promotions:#?}"
    );

    // Dream history from steward audit rows.
    let dreams = rpc(&app, "meta/memory/panel/dreams", json!({})).await;
    assert_eq!(dreams["error"], Value::Null, "{dreams:#?}");
    let runs = dreams["result"]["runs"].as_array().expect("runs");
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert_eq!(runs[0]["run_id"], json!("run-dream-1"));
    assert_eq!(runs[0]["op_kinds"]["create"], json!(1));

    // Experience advertises the panel affordances.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/experience")
                .body(Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("experience body");
    let experience: Value = serde_json::from_slice(&body).expect("experience json");
    assert_eq!(experience["memory"]["available"], json!(true));
    assert_eq!(experience["memory"]["can_read"], json!(true));
    assert_eq!(experience["memory"]["can_review_quarantine"], json!(true));

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn memory_panel_enforces_scope_actions_end_to_end() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, tip_id, quarantined_id, delivery_id, mob_id, operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    // Anonymous callers: view + EXPLICIT memory read on "router" only. The
    // config mentions a memory action, so it is taken literally — no
    // compat rewrite, no mob/realm/quarantine grants.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "view-router".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "read-router-memory".to_string(),
                actions: vec!["agent.memory.read".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    // Experience affordances: readable, not reviewer.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/console/experience")
                .body(Body::empty())
                .expect("experience request"),
        )
        .await
        .expect("experience response");
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("experience body");
    let experience: Value = serde_json::from_slice(&body).expect("experience json");
    assert_eq!(experience["memory"]["can_read"], json!(true));
    assert_eq!(experience["memory"]["can_review_quarantine"], json!(false));

    // Unscoped listing is row-filtered to the granted identity scope; the
    // quarantined router record needs the review grant on top.
    let records = rpc(&app, "meta/memory/panel/records", json!({})).await;
    assert_eq!(records["error"], Value::Null, "{records:#?}");
    let rows = records["result"]["records"].as_array().expect("records");
    assert!(
        rows.iter()
            .all(|row| row["scope"]["identity"] == json!("router")),
        "only router-scope rows may survive: {rows:#?}"
    );
    assert!(
        rows.iter().all(|row| row["id"] != json!(quarantined_id)),
        "quarantined rows need the review grant: {rows:#?}"
    );

    // Identity-keyed listing for a denied identity fails the entry gate.
    let denied = rpc(
        &app,
        "meta/memory/panel/records",
        json!({ "identity": "delivery" }),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");

    // Record detail enforcement is post-load, per record scope.
    let allowed = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": tip_id }),
    )
    .await;
    assert_eq!(allowed["error"], Value::Null, "{allowed:#?}");
    for (memory_id, action) in [
        (&delivery_id, "agent.memory.read"),
        (&mob_id, "mob.memory.read"),
        (&operator_id, "operator.memory.read"),
        (&quarantined_id, "memory.quarantine.review"),
    ] {
        let denied = rpc(
            &app,
            "meta/memory/panel/record",
            json!({ "memory_id": memory_id }),
        )
        .await;
        assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
        assert_eq!(
            denied["error"]["data"]["action"],
            json!(action),
            "{denied:#?}"
        );
    }

    // Quarantine queue and dream history are gated.
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(quarantine["error"]["code"], json!(-32030));
    let dreams = rpc(&app, "meta/memory/panel/dreams", json!({})).await;
    assert_eq!(dreams["error"]["code"], json!(-32030));

    // §10.3 migration: recall requires read AND view. This config grants
    // both on router (explicitly), neither on delivery.
    let recall_router = rpc(
        &app,
        "meta/agent_memory/recall",
        json!({ "identity": "router", "selection": "always" }),
    )
    .await;
    assert_ne!(
        recall_router["error"]["code"],
        json!(-32030),
        "router recall passes the access gate: {recall_router:#?}"
    );
    let recall_delivery = rpc(
        &app,
        "meta/agent_memory/recall",
        json!({ "identity": "delivery", "selection": "always" }),
    )
    .await;
    assert_eq!(recall_delivery["error"]["code"], json!(-32030));

    // Capabilities intersect: the resource-less panel reads the caller can
    // never use disappear; agent-scoped ones stay (enforced per call).
    let capabilities = rpc(&app, "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .expect("methods")
        .clone();
    assert!(
        methods
            .iter()
            .any(|value| value == "meta/memory/panel/records")
    );
    for hidden in ["meta/memory/panel/dreams", "meta/memory/panel/quarantine"] {
        assert!(
            methods.iter().all(|value| value != hidden),
            "{hidden} requires a grant this caller lacks: {methods:#?}"
        );
    }

    // Live grant of the reviewer + unscoped read opens the gated surfaces —
    // but NOT operator scope, which needs its own explicit grant.
    controller
        .upsert_rule(AccessRule {
            id: "reviewer".to_string(),
            actions: vec![
                "agent.memory.read".to_string(),
                "mob.memory.read".to_string(),
                "memory.quarantine.review".to_string(),
            ],
            ..AccessRule::default()
        })
        .expect("live reviewer grant");
    let dreams = rpc(&app, "meta/memory/panel/dreams", json!({})).await;
    assert_eq!(dreams["error"], Value::Null, "{dreams:#?}");
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(quarantine["error"], Value::Null, "{quarantine:#?}");
    let queue = quarantine["result"]["records"].as_array().expect("queue");
    assert!(
        queue.iter().any(|row| row["id"] == json!(quarantined_id)),
        "{queue:#?}"
    );
    // Promotion rows ride the target scope's read grant: mob.memory.read
    // admits the mob-targeted promotion, while the delivery-identity one
    // stays hidden — the unscoped read grant lacks agent.view on delivery.
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert!(
        promotions
            .iter()
            .any(|row| row["pending_id"] == json!("gate-mob-promotion")),
        "{promotions:#?}"
    );
    assert!(
        promotions
            .iter()
            .all(|row| row["pending_id"] != json!("gate-delivery-promotion")),
        "identity promotions must not ride the unscoped read grant: {promotions:#?}"
    );

    // Operator-scope rows stay hidden behind operator.memory.read: absent
    // from unscoped listings, denied on detail, denied as a scope filter —
    // an unscoped agent.memory.read grant is deliberately not enough.
    let records = rpc(&app, "meta/memory/panel/records", json!({})).await;
    let rows = records["result"]["records"].as_array().expect("records");
    assert!(
        rows.iter().all(|row| row["id"] != json!(operator_id)),
        "operator rows must not ride the unscoped read grant: {rows:#?}"
    );
    let denied_operator = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": operator_id }),
    )
    .await;
    assert_eq!(denied_operator["error"]["code"], json!(-32030));
    let denied_scope = rpc(
        &app,
        "meta/memory/panel/records",
        json!({ "scope": "operator" }),
    )
    .await;
    assert_eq!(denied_scope["error"]["code"], json!(-32030));

    controller
        .upsert_rule(AccessRule {
            id: "operator-reader".to_string(),
            actions: vec!["operator.memory.read".to_string()],
            ..AccessRule::default()
        })
        .expect("live operator grant");
    // `operator.memory.read` reads the caller's own operator memory; this
    // record is another person's, so it needs `operator.memory.read_any`.
    let other_person = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": operator_id }),
    )
    .await;
    assert_eq!(
        other_person["error"]["data"]["action"],
        json!("operator.memory.read_any"),
        "{other_person:#?}"
    );
    controller
        .upsert_rule(AccessRule {
            id: "operator-reader".to_string(),
            actions: vec![
                "operator.memory.read".to_string(),
                "operator.memory.read_any".to_string(),
            ],
            ..AccessRule::default()
        })
        .expect("live read-any grant");
    let operator_detail = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": operator_id }),
    )
    .await;
    assert_eq!(
        operator_detail["error"],
        Value::Null,
        "{operator_detail:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// The Memory panel on a console with sign-in shows a person their own
/// operator memory with `operator.memory.read`. Another person's operator
/// memory needs `operator.memory.read_any` too: it is left out of listings
/// and refused on detail without it. Admins read every person's.
#[tokio::test]
async fn reading_others_operator_memory_needs_read_any() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind};
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    const ISSUER: &str = "https://trusted.meta.localhost";
    const ADMIN: &str = "root@example.test";
    const ALICE: &str = "alice@example.test";
    const CAROL: &str = "carol@example.test";

    async fn person_rpc(app: &axum::Router, subject: &str, method: &str, params: Value) -> Value {
        let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        jwt_header.kid = Some("kid-current".to_string());
        let token = jsonwebtoken::encode(
            &jwt_header,
            &json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
                "exp": chrono::Utc::now().timestamp() + 300,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
        )
        .expect("signed fixture token");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/console/rpc")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::from(
                        json!({"jsonrpc": "2.0", "id": "operator-memory", "method": method, "params": params})
                            .to_string(),
                    ))
                    .expect("person RPC request"),
            )
            .await
            .expect("person RPC response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("person RPC body");
        serde_json::from_slice(&body).expect("person RPC json")
    }

    async fn operator_ids(app: &axum::Router, subject: &str) -> Vec<String> {
        let listing = person_rpc(
            app,
            subject,
            "meta/memory/panel/records",
            json!({ "scope": "operator" }),
        )
        .await;
        assert_eq!(listing["error"], Value::Null, "{listing:#?}");
        listing["result"]["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|row| row["id"].as_str().expect("record id").to_string())
            .collect()
    }

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store =
        meerkat_meta::SqliteAgentMemoryStore::open(memory_dir.path()).expect("memory store");
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec![ADMIN.to_string()],
        rules: vec![AccessRule {
            id: "people-read-operator-memory".to_string(),
            subjects: vec![ALICE.to_string(), CAROL.to_string()],
            actions: vec!["operator.memory.read".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let mut decisions = decision_state(true);
    decisions.trusted_oidc.discovery_json = json!({
        "issuer": ISSUER,
        "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
    })
    .to_string();
    let app = runtime.build_reference_app_router(decisions);

    // A person's operator memory is keyed by the caller scope `whoami`
    // reports to them.
    let mut operator_records = BTreeMap::new();
    for (subject, title) in [
        (ALICE, "Alice operator fact"),
        (CAROL, "Carol operator fact"),
    ] {
        let whoami = person_rpc(&app, subject, "meta/console/whoami", json!({})).await;
        let caller_scope = whoami["result"]["caller_scope"]
            .as_str()
            .expect("caller scope")
            .to_string();
        let receipt = store
            .remember_authored(
                &MemoryScope::Operator {
                    realm: "default".to_string(),
                    operator: caller_scope,
                },
                NewMemoryRecord {
                    kind: MemoryKind::Preference,
                    title: title.to_string(),
                    description: String::new(),
                    body: format!("{title} body"),
                    tags: Vec::new(),
                    evidence: Vec::new(),
                    verification: None,
                },
                MemoryAuthor::Operator { principal: None },
            )
            .await
            .expect("operator record");
        operator_records.insert(subject, receipt.memory_id);
    }
    let alice_record = operator_records[ALICE].clone();
    let carol_record = operator_records[CAROL].clone();

    let alice_reads = operator_ids(&app, ALICE).await;
    assert!(
        !alice_reads.contains(&carol_record),
        "A's listing leaves out B's operator memory: {alice_reads:?}"
    );
    assert!(
        alice_reads.contains(&alice_record),
        "A reads their own operator memory: {alice_reads:?}"
    );
    let unscoped = person_rpc(&app, ALICE, "meta/memory/panel/records", json!({})).await;
    assert!(
        unscoped["result"]["records"]
            .as_array()
            .expect("records")
            .iter()
            .all(|row| row["id"] != json!(carol_record)),
        "an unscoped listing leaves out B's operator memory too: {unscoped:#?}"
    );
    let denied = person_rpc(
        &app,
        ALICE,
        "meta/memory/panel/record",
        json!({ "memory_id": carol_record }),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    assert_eq!(
        denied["error"]["data"]["action"],
        json!("operator.memory.read_any"),
        "{denied:#?}"
    );
    let own = person_rpc(
        &app,
        ALICE,
        "meta/memory/panel/record",
        json!({ "memory_id": alice_record }),
    )
    .await;
    assert_eq!(own["error"], Value::Null, "{own:#?}");

    // The admin reads every person's operator memory.
    let admin_reads = operator_ids(&app, ADMIN).await;
    assert!(
        admin_reads.contains(&alice_record) && admin_reads.contains(&carol_record),
        "{admin_reads:?}"
    );

    // `operator.memory.read_any` opens another person's operator memory.
    controller
        .upsert_rule(AccessRule {
            id: "alice-reads-any-operator-memory".to_string(),
            subjects: vec![ALICE.to_string()],
            actions: vec!["operator.memory.read_any".to_string()],
            ..AccessRule::default()
        })
        .expect("live read_any grant");
    let alice_reads = operator_ids(&app, ALICE).await;
    assert!(
        alice_reads.contains(&carol_record) && alice_reads.contains(&alice_record),
        "{alice_reads:?}"
    );
    let detail = person_rpc(
        &app,
        ALICE,
        "meta/memory/panel/record",
        json!({ "memory_id": carol_record }),
    )
    .await;
    assert_eq!(detail["error"], Value::Null, "{detail:#?}");

    let _ = runtime.mob_handle().stop().await;
}

/// An `operator_said` fact the memory tool files for a person lives only in
/// that person's operator memory, as a proposal until a steward accepts it.
/// Another person who reads the agent's memory (`agent.memory.read` and
/// `operator.memory.read`) is refused it until they also hold
/// `operator.memory.read_any`; the person reads their own.
#[tokio::test]
async fn another_persons_operator_said_fact_needs_read_any() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind};
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    const ISSUER: &str = "https://trusted.meta.localhost";
    const ALICE: &str = "alice@example.test";
    const CAROL: &str = "carol@example.test";
    const FACT: &str = "Alice prefers terse status notes";

    async fn person_rpc(app: &axum::Router, subject: &str, method: &str, params: Value) -> Value {
        let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        jwt_header.kid = Some("kid-current".to_string());
        let token = jsonwebtoken::encode(
            &jwt_header,
            &json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
                "exp": chrono::Utc::now().timestamp() + 300,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
        )
        .expect("signed fixture token");
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/console/rpc")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::from(
                        json!({"jsonrpc": "2.0", "id": "operator-said", "method": method, "params": params})
                            .to_string(),
                    ))
                    .expect("person RPC request"),
            )
            .await
            .expect("person RPC response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("person RPC body");
        serde_json::from_slice(&body).expect("person RPC json")
    }

    async fn proposal_titles(app: &axum::Router, subject: &str) -> Vec<String> {
        let listing = person_rpc(app, subject, "meta/memory/panel/proposals", json!({})).await;
        assert_eq!(listing["error"], Value::Null, "{listing:#?}");
        listing["result"]["proposals"]
            .as_array()
            .expect("proposals")
            .iter()
            .map(|row| row["title"].as_str().expect("title").to_string())
            .collect()
    }

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store =
        meerkat_meta::SqliteAgentMemoryStore::open(memory_dir.path()).expect("memory store");
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "people-read-memory".to_string(),
            subjects: vec![ALICE.to_string(), CAROL.to_string()],
            actions: vec![
                "agent.memory.read".to_string(),
                "operator.memory.read".to_string(),
            ],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let mut decisions = decision_state(true);
    decisions.trusted_oidc.discovery_json = json!({
        "issuer": ISSUER,
        "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
    })
    .to_string();
    let app = runtime.build_reference_app_router(decisions);

    // What the memory tool files for Alice: a proposal to her own operator
    // memory, keyed by the caller scope `whoami` reports to her. A shared
    // member the console knows files it: a proposal from an agent the
    // console does not know is withheld from every non-administrator.
    let whoami = person_rpc(&app, ALICE, "meta/console/whoami", json!({})).await;
    let alice_scope = whoami["result"]["caller_scope"]
        .as_str()
        .expect("caller scope")
        .to_string();
    store
        .propose(
            &MemoryScope::Operator {
                realm: "default".to_string(),
                operator: alice_scope,
            },
            NewMemoryRecord {
                kind: MemoryKind::Preference,
                title: FACT.to_string(),
                description: String::new(),
                body: format!("{FACT}."),
                tags: vec!["epistemic:operator_said".to_string()],
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "delivery".to_string(),
            },
        )
        .await
        .expect("operator proposal");

    assert!(
        proposal_titles(&app, ALICE)
            .await
            .contains(&FACT.to_string()),
        "the person reads their own operator_said fact"
    );
    let carol_reads = proposal_titles(&app, CAROL).await;
    assert!(
        !carol_reads.contains(&FACT.to_string()),
        "another person is refused it without operator.memory.read_any: {carol_reads:?}"
    );
    controller
        .upsert_rule(AccessRule {
            id: "carol-reads-any-operator-memory".to_string(),
            subjects: vec![CAROL.to_string()],
            actions: vec!["operator.memory.read_any".to_string()],
            ..AccessRule::default()
        })
        .expect("live read_any grant");
    assert!(
        proposal_titles(&app, CAROL)
            .await
            .contains(&FACT.to_string()),
        "operator.memory.read_any opens it"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// §10.3 on the quarantine queue itself: `memory.quarantine.review` is the
/// entry gate but never sufficient per row — each queue record and each
/// pending promotion still needs the caller's read grant on its (target)
/// scope, so a reviewer-only principal sees an empty queue rather than
/// cross-scope titles, scope keys, and steward rationales.
#[tokio::test]
async fn memory_panel_quarantine_queue_filters_rows_per_scope() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, quarantined_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    // Enforcement on, zero rules: the anonymous caller holds no grants.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: Vec::new(),
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    // Non-reviewers fail the entry gate.
    let denied = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");

    // Reviewer-only principal: past the entry gate, but with no per-scope
    // read grant every row is filtered — records AND promotions come back
    // empty instead of leaking cross-scope metadata.
    controller
        .upsert_rule(AccessRule {
            id: "reviewer".to_string(),
            actions: vec!["memory.quarantine.review".to_string()],
            ..AccessRule::default()
        })
        .expect("reviewer grant");
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(quarantine["error"], Value::Null, "{quarantine:#?}");
    let queue = quarantine["result"]["records"].as_array().expect("queue");
    assert!(
        queue.is_empty(),
        "reviewer-only must see no queue records: {queue:#?}"
    );
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert!(
        promotions.is_empty(),
        "reviewer-only must see no promotions: {promotions:#?}"
    );

    // Reviewer + read/view on "router": exactly router's quarantined record
    // appears; both promotions (mob-targeted, delivery-targeted) stay hidden.
    controller
        .upsert_rule(AccessRule {
            id: "router-reader".to_string(),
            actions: vec!["agent.memory.read".to_string(), "agent.view".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        })
        .expect("router grant");
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    let queue = quarantine["result"]["records"].as_array().expect("queue");
    assert_eq!(queue.len(), 1, "{queue:#?}");
    assert_eq!(queue[0]["id"], json!(quarantined_id));
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert!(
        promotions.is_empty(),
        "router grants must not expose mob/delivery promotions: {promotions:#?}"
    );

    // Reviewer + mob.memory.read: the mob-targeted promotion appears; the
    // delivery-identity promotion still needs read+view on "delivery".
    controller
        .upsert_rule(AccessRule {
            id: "mob-reader".to_string(),
            actions: vec!["mob.memory.read".to_string()],
            ..AccessRule::default()
        })
        .expect("mob grant");
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert_eq!(promotions.len(), 1, "{promotions:#?}");
    assert_eq!(promotions[0]["pending_id"], json!("gate-mob-promotion"));

    // Reviewer + read/view on "delivery": its promotion joins the queue.
    controller
        .upsert_rule(AccessRule {
            id: "delivery-reader".to_string(),
            actions: vec!["agent.memory.read".to_string(), "agent.view".to_string()],
            agents: vec!["delivery".to_string()],
            ..AccessRule::default()
        })
        .expect("delivery grant");
    let quarantine = rpc(&app, "meta/memory/panel/quarantine", json!({})).await;
    let promotions = quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions");
    assert_eq!(promotions.len(), 2, "{promotions:#?}");
    assert!(
        promotions
            .iter()
            .any(|row| row["pending_id"] == json!("gate-delivery-promotion")),
        "{promotions:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A caller holding the unscoped memory read grants: one rule with no
/// resource selector for `agent.view` and the read action of every scope
/// kind. Two denies then take scopes away: the "delivery" identity's memory
/// and the operator scope. The realm-level panel reads gate their entry on
/// the unscoped `agent.memory.read`, a check with no resource that neither
/// deny matches, so every call is admitted; the rows of the denied scopes
/// must still stay on the server.
fn unscoped_memory_reader_denied_delivery_and_operator() -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "read-every-scope".to_string(),
                actions: vec![
                    "agent.view".to_string(),
                    "agent.memory.read".to_string(),
                    "mob.memory.read".to_string(),
                    "operator.memory.read".to_string(),
                ],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-delivery-memory".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.memory.read".to_string()],
                agents: vec!["delivery".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "deny-operator-memory".to_string(),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["operator.memory.read".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("controller")
}

/// Rows for the realm-level panel reads on top of [`seeded_memory_store`],
/// in the scopes [`unscoped_memory_reader_denied_delivery_and_operator`]
/// denies and in scopes it may read: a mob and an operator proposal; ledger
/// rows of delivery's own record, of the mob record injected into delivery,
/// of the operator record injected into router, and of the mob record
/// injected into router; pending harvests for router and delivery; and an
/// open audit verdict on a record of each seeded scope, router's quarantined
/// record included.
async fn seed_realm_level_panel_rows(
    store: &meerkat_meta::SqliteAgentMemoryStore,
    router_tip: &str,
    router_quarantined: &str,
    delivery: &str,
    mob: &str,
    operator: &str,
) {
    use meerkat_meta::memory::records::{
        InjectionLogEntry, InjectionSurface, MemoryAuthor, MemoryKind,
    };
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    let proposal = |title: &str| NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: title.to_string(),
        description: format!("{title} description"),
        body: format!("{title} body"),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    };
    store
        .propose(
            &MemoryScope::Mob {
                realm: "default".to_string(),
                mob: "access-control-mob".to_string(),
            },
            proposal("Mob proposal"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("mob proposal");
    store
        .propose(
            &MemoryScope::Operator {
                realm: "default".to_string(),
                operator: "op-owner".to_string(),
            },
            proposal("Operator proposal"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("operator proposal");

    let injection = |record_id: &str, identity: &str, at_ms: u64| InjectionLogEntry {
        record_id: record_id.to_string(),
        identity: identity.to_string(),
        session_key: Some(format!("sess-{identity}")),
        surface: InjectionSurface::Turn,
        at_ms,
    };
    store
        .log_injections(
            "default",
            &[
                injection(delivery, "delivery", 10),
                injection(mob, "delivery", 11),
                injection(operator, "router", 12),
                injection(mob, "router", 13),
            ],
        )
        .await
        .expect("injection rows");

    for identity in ["router", "delivery"] {
        let session_key = format!("sess-{identity}");
        store
            .record_pending_harvest("default", identity, Some(session_key.as_str()), "retired")
            .await
            .expect("pending harvest");
    }

    store
        .save_dream_audit_verdicts(
            "default",
            "run-audit-1",
            [router_tip, router_quarantined, delivery, mob, operator]
                .into_iter()
                .map(|record_id| {
                    (
                        record_id.to_string(),
                        "dead_weight".to_string(),
                        format!("never used: {record_id}"),
                    )
                })
                .collect(),
        )
        .await
        .expect("audit verdicts");
}

/// The realm-level Memory panel reads (overview, proposals, the injection
/// ledger, harvests and audit verdicts) admit a caller on the unscoped
/// `agent.memory.read` and then keep every row to the rule the record
/// listing applies. A caller denied one identity's memory and the operator
/// scope gets no row of either, and no audit verdict on quarantined content
/// without the review grant, while every scope it may read stays listed.
#[tokio::test]
async fn memory_panel_realm_level_reads_withhold_denied_scopes() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, tip_id, quarantined_id, delivery_id, mob_id, operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    seed_realm_level_panel_rows(
        &store,
        &tip_id,
        &quarantined_id,
        &delivery_id,
        &mob_id,
        &operator_id,
    )
    .await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(unscoped_memory_reader_denied_delivery_and_operator());
    let app = runtime.build_reference_app_router(decision_state(false));

    // Every call is admitted: its entry gate is the unscoped read grant.
    let mut rows: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    for (method, key) in [
        ("overview", "scopes"),
        ("proposals", "proposals"),
        ("injections", "injections"),
        ("harvests", "harvests"),
        ("audit_verdicts", "verdicts"),
    ] {
        let response = rpc(&app, &format!("meta/memory/panel/{method}"), json!({})).await;
        assert_eq!(response["error"], Value::Null, "{method}: {response:#?}");
        let answered = response["result"][key]
            .as_array()
            .unwrap_or_else(|| panic!("{method} rows: {response:#?}"))
            .clone();
        rows.insert(method, answered);
    }
    let is = |row: &Value, field: &str, value: &str| row[field] == json!(value);
    let listed = |method: &str, wanted: &dyn Fn(&Value) -> bool, what: &str| {
        assert!(
            rows[method].iter().any(wanted),
            "{method} must keep {what}: {:#?}",
            rows[method]
        );
    };

    // What the caller may read stays listed, so the leak check below cannot
    // pass on an empty answer.
    for (kind, key) in [
        ("identity", "router"),
        ("mob", "access-control-mob"),
        ("realm", ""),
    ] {
        listed(
            "overview",
            &|row: &Value| is(row, "scope_kind", kind) && is(row, "scope_key", key),
            &format!("the {kind} scope '{key}'"),
        );
    }
    listed(
        "proposals",
        &|row: &Value| is(row, "scope_kind", "mob") && is(row, "title", "Mob proposal"),
        "the mob proposal",
    );
    for record_id in [&tip_id, &mob_id] {
        listed(
            "injections",
            &|row: &Value| is(row, "record_id", record_id) && is(row, "identity", "router"),
            &format!("{record_id} injected into router"),
        );
    }
    listed(
        "harvests",
        &|row: &Value| is(row, "identity", "router"),
        "router's harvest",
    );
    for record_id in [&tip_id, &mob_id] {
        listed(
            "audit_verdicts",
            &|row: &Value| is(row, "record_id", record_id),
            &format!("the verdict on {record_id}"),
        );
    }

    let denied_records = [delivery_id.as_str(), operator_id.as_str()];
    let mut leaks: Vec<String> = Vec::new();
    for row in &rows["overview"] {
        if is(row, "scope_kind", "operator")
            || (is(row, "scope_kind", "identity") && is(row, "scope_key", "delivery"))
        {
            leaks.push(format!("overview: {row}"));
        }
    }
    for row in &rows["proposals"] {
        if is(row, "scope_kind", "operator") {
            leaks.push(format!("proposals: {row}"));
        }
    }
    for row in &rows["injections"] {
        if is(row, "identity", "delivery")
            || denied_records.iter().any(|id| is(row, "record_id", id))
        {
            leaks.push(format!("injections: {row}"));
        }
    }
    for row in &rows["harvests"] {
        if is(row, "identity", "delivery") {
            leaks.push(format!("harvests: {row}"));
        }
    }
    for row in &rows["audit_verdicts"] {
        if denied_records.iter().any(|id| is(row, "record_id", id)) {
            leaks.push(format!("audit_verdicts: {row}"));
        }
        if is(row, "record_id", &quarantined_id) {
            leaks.push(format!(
                "audit_verdicts (quarantined, no review grant): {row}"
            ));
        }
    }
    assert!(
        leaks.is_empty(),
        "rows the caller may not read left the server:\n{}",
        leaks.join("\n")
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A record's detail lists its injection-ledger usage only for identities
/// whose memory the caller may read: the mob record went into router's and
/// into delivery's context, and a caller denied delivery's memory reads the
/// record with router's injection alone.
#[tokio::test]
async fn memory_panel_record_usage_withholds_denied_identities() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, tip_id, quarantined_id, delivery_id, mob_id, operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    seed_realm_level_panel_rows(
        &store,
        &tip_id,
        &quarantined_id,
        &delivery_id,
        &mob_id,
        &operator_id,
    )
    .await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(unscoped_memory_reader_denied_delivery_and_operator());
    let app = runtime.build_reference_app_router(decision_state(false));

    let detail = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": mob_id }),
    )
    .await;
    assert_eq!(detail["error"], Value::Null, "{detail:#?}");
    let injections = detail["result"]["injections"]
        .as_array()
        .expect("injections");
    assert!(
        injections
            .iter()
            .any(|row| row["identity"] == json!("router")),
        "router's injection of the record stays listed: {injections:#?}"
    );
    assert!(
        injections
            .iter()
            .all(|row| row["identity"] != json!("delivery")),
        "delivery's injection of the record left the server: {injections:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// Seed one durable dream verdict sheet (`dream_runs`) for a steward dream
/// the store committed (for [`seeded_memory_store`], `run-dream-1`, which
/// `dreams` reconstructs from the audit rows).
async fn seed_dream_run_sheet(store: &meerkat_meta::SqliteAgentMemoryStore, run_id: &str) {
    store
        .save_dream_run(
            "default",
            meerkat_meta::memory::PersistedDreamRun {
                run_id: run_id.to_string(),
                partition_label: "realm".to_string(),
                started_at_ms: 1,
                completed_at_ms: 2,
                ops_committed: 1,
                detail: json!({ "phases": [], "verdicts": {}, "skips": [] }).to_string(),
            },
        )
        .await
        .expect("dream run sheet");
}

/// The results of `meta/memory/panel/dreams` and `dream_runs`, by method,
/// each answered without an error.
async fn dream_history_reads(app: &axum::Router) -> Vec<(&'static str, Value)> {
    let mut answers = Vec::new();
    for method in ["dreams", "dream_runs"] {
        let response = rpc(app, &format!("meta/memory/panel/{method}"), json!({})).await;
        assert_eq!(response["error"], Value::Null, "{method}: {response:#?}");
        answers.push((method, response["result"].clone()));
    }
    answers
}

/// A steward dream spans its realm's scopes, so the realm's dream history
/// (`dreams`, and the `dream_runs` sheets) is listed only to a caller who may
/// read every memory scope the realm holds. A caller with the unscoped read
/// grant that misses one of them (one identity's memory, the mob scope, or
/// the operator scope while operator records exist) gets the usual answer
/// with no runs and `withheld_by_access: true`. Every caller here holds the
/// review grant, so the realm's quarantined record is not what withholds it.
#[tokio::test]
async fn memory_panel_dream_history_is_withheld_without_every_scope() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, ..) = seeded_memory_store(memory_dir.path()).await;
    seed_dream_run_sheet(&store, "run-dream-1").await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    let reads = |id: &str, actions: &[&str]| AccessRule {
        id: id.to_string(),
        actions: actions.iter().copied().map(String::from).collect(),
        ..AccessRule::default()
    };
    let every_read = [
        "agent.view",
        "agent.memory.read",
        "mob.memory.read",
        "operator.memory.read",
        "operator.memory.read_any",
        "memory.quarantine.review",
    ];
    for (missing, rules) in [
        (
            "one identity's memory",
            vec![
                reads("read-every-scope", &every_read),
                AccessRule {
                    id: "deny-delivery-memory".to_string(),
                    effect: meerkat_meta::AccessEffect::Deny,
                    actions: vec!["agent.memory.read".to_string()],
                    agents: vec!["delivery".to_string()],
                    ..AccessRule::default()
                },
            ],
        ),
        (
            "the mob scope",
            vec![reads(
                "read-all-but-mob",
                &[
                    "agent.view",
                    "agent.memory.read",
                    "operator.memory.read",
                    "operator.memory.read_any",
                    "memory.quarantine.review",
                ],
            )],
        ),
        (
            "the operator scope",
            vec![reads(
                "read-all-but-operator",
                &[
                    "agent.view",
                    "agent.memory.read",
                    "mob.memory.read",
                    "memory.quarantine.review",
                ],
            )],
        ),
    ] {
        runtime.set_access_controller(
            AccessController::new(AccessControlConfig {
                enabled: true,
                admins: vec!["root@example.test".to_string()],
                rules,
                ..AccessControlConfig::default()
            })
            .expect("controller"),
        );
        let app = runtime.build_reference_app_router(decision_state(false));
        for (method, result) in dream_history_reads(&app).await {
            assert_eq!(
                result["runs"],
                json!([]),
                "a caller missing {missing} must get no {method} runs: {result:#?}"
            );
            assert_eq!(
                result["withheld_by_access"],
                json!(true),
                "{method} must say access withheld the runs from a caller missing {missing}: \
                 {result:#?}"
            );
        }
    }

    let _ = runtime.mob_handle().stop().await;
}

/// A caller who may read every memory scope of the realm (each identity, the
/// mob, the operator and the realm scope) and, since the realm holds a
/// quarantined record, its quarantined content gets the realm's whole dream
/// history, `dreams` and `dream_runs` alike, with `withheld_by_access: false`.
#[tokio::test]
async fn memory_panel_dream_history_is_listed_for_a_realm_wide_reader() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, ..) = seeded_memory_store(memory_dir.path()).await;
    seed_dream_run_sheet(&store, "run-dream-1").await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![AccessRule {
                id: "read-every-scope".to_string(),
                actions: vec![
                    "agent.view".to_string(),
                    "agent.memory.read".to_string(),
                    "mob.memory.read".to_string(),
                    "operator.memory.read".to_string(),
                    "operator.memory.read_any".to_string(),
                    "memory.quarantine.review".to_string(),
                ],
                ..AccessRule::default()
            }],
            ..AccessControlConfig::default()
        })
        .expect("controller"),
    );
    let app = runtime.build_reference_app_router(decision_state(false));

    for (method, result) in dream_history_reads(&app).await {
        assert!(
            result["runs"]
                .as_array()
                .is_some_and(|runs| runs.iter().any(|run| run["run_id"] == json!("run-dream-1"))),
            "a realm-wide reader gets the {method} run: {result:#?}"
        );
        assert_eq!(
            result["withheld_by_access"],
            json!(false),
            "{method}: {result:#?}"
        );
    }

    let _ = runtime.mob_handle().stop().await;
}

/// A store whose realm holds a record in router's and in delivery's memory
/// and one steward dream (`run-plain-1`, with its `dream_runs` sheet) that
/// wrote into router's, and no quarantined content.
async fn plain_dream_store(root: &std::path::Path) -> meerkat_meta::SqliteAgentMemoryStore {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind};
    use meerkat_meta::memory::staged::StagedBatchKind;
    use meerkat_meta::{
        AgentMemoryProvider, MemoryScope, NewMemoryRecord, SqliteAgentMemoryStore,
        StagedMemoryStore, StagedMutationBatch, StagedOp, TrustTier,
    };

    let store = SqliteAgentMemoryStore::open(root).expect("open store");
    let record = |title: &str| NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: title.to_string(),
        description: format!("{title} description"),
        body: format!("{title} body"),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    };
    let identity_scope = |identity: &str| MemoryScope::Identity {
        realm: "default".to_string(),
        identity: identity.to_string(),
    };
    for identity in ["router", "delivery"] {
        store
            .remember_authored(
                &identity_scope(identity),
                record(&format!("{identity} fact")),
                MemoryAuthor::Operator { principal: None },
            )
            .await
            .expect("identity record");
    }
    let token = store
        .stage(StagedMutationBatch {
            kind: StagedBatchKind::FreshWrite,
            realm: "default".to_string(),
            author: MemoryAuthor::Steward {
                run_id: "run-plain-1".to_string(),
            },
            ops: vec![StagedOp::Create {
                id: None,
                scope: identity_scope("router"),
                record: record("Router consolidated"),
                trust: TrustTier::AgentObserved,
                derived_from: Vec::new(),
                rationale: Some("consolidated router's notes".to_string()),
                created_at_ms: None,
                updated_at_ms: None,
            }],
        })
        .await
        .expect("stage dream batch");
    store.commit(token).await.expect("commit dream batch");
    seed_dream_run_sheet(&store, "run-plain-1").await;
    store
}

/// A controller whose one rule grants `actions` with no resource selector.
fn unscoped_reader(actions: &[&str]) -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "unscoped-reader".to_string(),
            actions: actions.iter().copied().map(String::from).collect(),
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("controller")
}

/// Both dream reads either list `run_id` with `withheld_by_access: false`,
/// or list no run with `withheld_by_access: true`.
async fn assert_dream_history(app: &axum::Router, run_id: &str, withheld: bool, who: &str) {
    for (method, result) in dream_history_reads(app).await {
        let listed = result["runs"]
            .as_array()
            .is_some_and(|runs| runs.iter().any(|run| run["run_id"] == json!(run_id)));
        assert_eq!(
            listed, !withheld,
            "{who}: {method} lists {run_id}: {result:#?}"
        );
        assert_eq!(
            result["withheld_by_access"],
            json!(withheld),
            "{who}: {method}: {result:#?}"
        );
        if withheld {
            assert_eq!(result["runs"], json!([]), "{who}: {method}: {result:#?}");
        }
    }
}

/// Quarantined content needs `memory.quarantine.review`, as an audit verdict
/// on it does: while the realm holds a quarantined record, its dream history
/// is withheld from a caller who may read every scope there but lacks the
/// review grant, and listed once the caller holds it too.
#[tokio::test]
async fn memory_panel_dream_history_needs_the_review_grant_while_a_record_is_quarantined() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, ..) = seeded_memory_store(memory_dir.path()).await;
    seed_dream_run_sheet(&store, "run-dream-1").await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let every_scope = [
        "agent.view",
        "agent.memory.read",
        "mob.memory.read",
        "operator.memory.read",
        "operator.memory.read_any",
    ];

    runtime.set_access_controller(unscoped_reader(&every_scope));
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_dream_history(&app, "run-dream-1", true, "every scope, no review grant").await;

    let mut reviewer = every_scope.to_vec();
    reviewer.push("memory.quarantine.review");
    runtime.set_access_controller(unscoped_reader(&reviewer));
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_dream_history(
        &app,
        "run-dream-1",
        false,
        "every scope and the review grant",
    )
    .await;

    let _ = runtime.mob_handle().stop().await;
}

/// Quarantined content stays reviewer-only after it is tombstoned (here a
/// quarantined write that was then forgotten), so the realm's dream history
/// still needs the review grant although no record is quarantined any more.
#[tokio::test]
async fn memory_panel_dream_history_needs_the_review_grant_after_a_quarantined_tombstone() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind, RecordStatus};
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    struct AlwaysQuarantine;
    impl meerkat_meta::memory::taint::LlmWriteGate for AlwaysQuarantine {
        fn quarantine_reason(
            &self,
            author: &MemoryAuthor,
            _kind: meerkat_meta::memory::staged::StagedBatchKind,
            _evidence: &[meerkat_meta::memory::records::EvidenceRef],
        ) -> Option<String> {
            author.is_llm().then(|| "test taint".to_string())
        }
    }

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    let router = MemoryScope::Identity {
        realm: "default".to_string(),
        identity: "router".to_string(),
    };
    store.set_llm_write_gate(Arc::new(AlwaysQuarantine));
    let quarantined = store
        .remember_authored(
            &router,
            NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: "Router tainted claim".to_string(),
                description: "Router tainted claim description".to_string(),
                body: "Router tainted claim body".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "router".to_string(),
            },
        )
        .await
        .expect("quarantined write");
    assert!(
        matches!(quarantined.status, RecordStatus::Quarantined { .. }),
        "the write must land quarantined: {quarantined:?}"
    );
    let forgotten = store
        .forget_authored(
            &router,
            &quarantined.memory_id,
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("forget the quarantined write");
    assert!(
        forgotten.deleted,
        "the forget must tombstone the quarantined write: {forgotten:?}"
    );
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(unscoped_reader(&["agent.view", "agent.memory.read"]));
    let app = runtime.build_reference_app_router(decision_state(false));

    assert_dream_history(
        &app,
        "run-plain-1",
        true,
        "every scope, no review grant, a forgotten quarantined write",
    )
    .await;

    let _ = runtime.mob_handle().stop().await;
}

/// A realm that never held quarantined content needs no review grant: a
/// caller who may read every scope there (its two identities) without
/// `memory.quarantine.review` gets the realm's dream history.
#[tokio::test]
async fn memory_panel_dream_history_needs_no_review_grant_where_nothing_was_quarantined() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(unscoped_reader(&["agent.view", "agent.memory.read"]));
    let app = runtime.build_reference_app_router(decision_state(false));

    assert_dream_history(
        &app,
        "run-plain-1",
        false,
        "every scope, no review grant, nothing quarantined",
    )
    .await;

    let _ = runtime.mob_handle().stop().await;
}

/// A deny written for a label reaches the memory rows of every member that
/// carries the label on a runtime's own console, whose access cache knows
/// the roster: here `keeper` (label tier=secret). An identity the cache does
/// not know (`ghost`, memory written under a name no member holds) can only
/// be decided by its bare name, which no label can match, so its rows are
/// withheld while such a deny applies instead of being shown.
#[tokio::test]
async fn memory_panel_reads_honour_a_label_deny_and_fail_closed_on_unknown_identities() {
    use meerkat_meta::memory::records::{
        InjectionLogEntry, InjectionSurface, MemoryAuthor, MemoryKind,
    };
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    runtime
        .spawn(
            SpawnMemberSpec::from_wire(
                "lead".to_string(),
                MeerkatId::from("keeper").to_string(),
                Some("You are keeper.".into()),
                None,
                None,
            )
            .with_labels(BTreeMap::from([("tier".to_string(), "secret".to_string())])),
        )
        .await
        .expect("spawn labelled member");
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    for identity in ["router", "keeper", "ghost"] {
        let receipt = store
            .remember_authored(
                &MemoryScope::Identity {
                    realm: "default".to_string(),
                    identity: identity.to_string(),
                },
                NewMemoryRecord {
                    kind: MemoryKind::Fact,
                    title: format!("{identity} note"),
                    description: format!("{identity} note description"),
                    body: format!("{identity} note body"),
                    tags: Vec::new(),
                    evidence: Vec::new(),
                    verification: None,
                },
                MemoryAuthor::Operator { principal: None },
            )
            .await
            .expect("identity record");
        store
            .log_injections(
                "default",
                &[InjectionLogEntry {
                    record_id: receipt.memory_id,
                    identity: identity.to_string(),
                    session_key: None,
                    surface: InjectionSurface::Build,
                    at_ms: 5,
                }],
            )
            .await
            .expect("injection row");
        store
            .record_pending_harvest("default", identity, None, "retired")
            .await
            .expect("pending harvest");
    }
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "read-every-scope".to_string(),
                    actions: vec![
                        "agent.view".to_string(),
                        "agent.memory.read".to_string(),
                        "memory.quarantine.review".to_string(),
                    ],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-secret-memory".to_string(),
                    effect: meerkat_meta::AccessEffect::Deny,
                    actions: vec!["agent.memory.read".to_string()],
                    match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller"),
    );
    let app = runtime.build_reference_app_router(decision_state(false));

    for (method, rows_key, identity_at) in [
        ("records", "records", "/scope/identity"),
        ("overview", "scopes", "/scope_key"),
        ("injections", "injections", "/identity"),
        ("harvests", "harvests", "/identity"),
    ] {
        let response = rpc(&app, &format!("meta/memory/panel/{method}"), json!({})).await;
        assert_eq!(response["error"], Value::Null, "{method}: {response:#?}");
        let identities: Vec<&str> = response["result"][rows_key]
            .as_array()
            .unwrap_or_else(|| panic!("{method} rows: {response:#?}"))
            .iter()
            .filter_map(|row| row.pointer(identity_at).and_then(Value::as_str))
            .collect();
        assert!(
            identities.contains(&"router"),
            "{method} keeps router's rows: {identities:?}"
        );
        for withheld in ["keeper", "ghost"] {
            assert!(
                !identities.contains(&withheld),
                "{method} must withhold {withheld}'s rows under the label deny: {identities:?}"
            );
        }
    }

    let _ = runtime.mob_handle().stop().await;
}

/// A realm's dream history can name more than the scopes of its records: a
/// `dream_runs` phase names the identity of a harvest, and a skip names a
/// proposal. Those scopes count too. The history of a realm whose only trace
/// of `retiree` is a pending harvest is withheld from a caller denied
/// `retiree`'s memory, and the history of a realm whose only operator-scope
/// trace is a proposal is withheld from a caller without
/// `operator.memory.read`; with every grant it is listed.
#[tokio::test]
async fn memory_panel_dream_history_judges_every_scope_the_realm_names() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind};
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord};

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    store
        .record_pending_harvest("default", "retiree", None, "retired")
        .await
        .expect("pending harvest");
    store
        .propose(
            &MemoryScope::Operator {
                realm: "default".to_string(),
                operator: "op-owner".to_string(),
            },
            NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: "Operator proposal".to_string(),
                description: "Operator proposal description".to_string(),
                body: "Operator proposal body".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("operator proposal");
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let every_grant = [
        "agent.view",
        "agent.memory.read",
        "operator.memory.read",
        "operator.memory.read_any",
        "memory.quarantine.review",
    ];

    runtime.set_access_controller(
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![
                AccessRule {
                    id: "read-every-scope".to_string(),
                    actions: every_grant.iter().copied().map(String::from).collect(),
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "deny-retiree-memory".to_string(),
                    effect: meerkat_meta::AccessEffect::Deny,
                    actions: vec!["agent.memory.read".to_string()],
                    agents: vec!["retiree".to_string()],
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller"),
    );
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_dream_history(
        &app,
        "run-plain-1",
        true,
        "a deny on the harvested identity",
    )
    .await;

    runtime.set_access_controller(unscoped_reader(&[
        "agent.view",
        "agent.memory.read",
        "memory.quarantine.review",
    ]));
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_dream_history(&app, "run-plain-1", true, "no operator read grant").await;

    runtime.set_access_controller(unscoped_reader(&every_grant));
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_dream_history(&app, "run-plain-1", false, "every grant").await;

    let _ = runtime.mob_handle().stop().await;
}

/// Both dream reads as the signed-in person `subject`: for each, whether it
/// lists `run_id` and what it says of `withheld_by_access`.
async fn dream_history_as(app: &axum::Router, subject: &str, run_id: &str) -> Vec<(bool, Value)> {
    let bearer = person_token(subject);
    let mut answers = Vec::new();
    for method in ["dreams", "dream_runs"] {
        let response = rpc_as(
            app,
            &bearer,
            &format!("meta/memory/panel/{method}"),
            json!({}),
        )
        .await;
        assert_eq!(response["error"], Value::Null, "{method}: {response:#?}");
        let result = &response["result"];
        let listed = result["runs"]
            .as_array()
            .is_some_and(|runs| runs.iter().any(|run| run["run_id"] == json!(run_id)));
        answers.push((listed, result["withheld_by_access"].clone()));
    }
    answers
}

/// The controller of a configuration whose one administrator is root.
fn rules_with_root(rules: Vec<AccessRule>) -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules,
        ..AccessControlConfig::default()
    })
    .expect("controller")
}

/// A realm's dream history is listed only to a caller who may read the
/// memory of every identity the realm names, and an identity the console
/// does not know (it was retired before this process read its members) is
/// one of them: it is judged by the access rules on its name, for a
/// signed-in person as for the caller with no token. A deny that names it
/// withholds the history. An allow with no agent selector, with agents `*`
/// or naming it keeps the history listed.
/// An allow scoped by role does not reach it, since it has no role, and a
/// deny scoped by label cannot be ruled out for it, since it has no labels:
/// both withhold the history. The administrator reads it throughout.
#[tokio::test]
async fn the_dream_history_counts_the_memory_of_an_identity_the_console_does_not_know() {
    const PERSON: &str = "alice@example.test";
    const ROOT: &str = "root@example.test";
    const RUN: &str = "run-plain-1";
    let listed = vec![(true, json!(false)); 2];
    let withheld = vec![(false, json!(true)); 2];

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let every_grant = [
        "agent.view",
        "agent.memory.read",
        "operator.memory.read",
        "operator.memory.read_any",
        "memory.quarantine.review",
    ];
    let allow = |id: &str, actions: &[&str]| AccessRule {
        id: id.to_string(),
        actions: actions.iter().copied().map(String::from).collect(),
        ..AccessRule::default()
    };
    let read_every_scope = allow("read-every-scope", &every_grant);
    let named_deny = vec![
        read_every_scope.clone(),
        AccessRule {
            id: "deny-retiree-memory".to_string(),
            effect: meerkat_meta::AccessEffect::Deny,
            actions: vec!["agent.memory.read".to_string()],
            agents: vec!["retiree".to_string()],
            ..AccessRule::default()
        },
    ];
    // The memory reads for every agent, the view only for the role the
    // realm's live members hold.
    let role_scoped_allow = vec![
        allow("read-memory", &every_grant[1..]),
        AccessRule {
            roles: vec!["lead".to_string()],
            ..allow("view-the-leads", &["agent.view"])
        },
    ];
    let label_scoped_deny = vec![
        read_every_scope.clone(),
        AccessRule {
            effect: meerkat_meta::AccessEffect::Deny,
            match_labels: BTreeMap::from([("tier".to_string(), "secret".to_string())]),
            ..allow("deny-secret-memory", &["agent.memory.read"])
        },
    ];

    // Control: while the realm names only identities the console knows,
    // each of these configurations lets the person read every scope.
    for (rules, what) in [
        (&named_deny, "a deny that names another identity"),
        (&role_scoped_allow, "an allow scoped by role"),
        (&label_scoped_deny, "a deny scoped by label"),
    ] {
        runtime.set_access_controller(rules_with_root(rules.clone()));
        let app = runtime.build_reference_app_router(decision_state(false));
        assert_eq!(
            dream_history_as(&app, PERSON, RUN).await,
            listed,
            "{what}, every identity known: listed"
        );
    }

    // From here on the realm names an identity the console does not know.
    store
        .record_pending_harvest("default", "retiree", None, "retired")
        .await
        .expect("pending harvest");

    for (rules, what) in [
        (&named_deny, "a deny that names the identity"),
        (&role_scoped_allow, "an allow scoped by role"),
        (&label_scoped_deny, "a deny scoped by label"),
    ] {
        runtime.set_access_controller(rules_with_root(rules.clone()));
        let app = runtime.build_reference_app_router(decision_state(false));
        assert_eq!(
            dream_history_as(&app, PERSON, RUN).await,
            withheld,
            "{what}: withheld from a signed-in person"
        );
        assert_dream_history(
            &app,
            RUN,
            true,
            &format!("{what}, the caller with no token"),
        )
        .await;
        assert_eq!(
            dream_history_as(&app, ROOT, RUN).await,
            listed,
            "{what}: the administrator reads the history"
        );
    }

    // An allow with no agent selector reaches the identity by its name, and
    // no deny applies: the history is listed, as before.
    runtime.set_access_controller(rules_with_root(vec![read_every_scope]));
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_eq!(
        dream_history_as(&app, PERSON, RUN).await,
        listed,
        "an allow for every agent, no deny: listed for a signed-in person"
    );
    assert_dream_history(
        &app,
        RUN,
        false,
        "an allow for every agent, no deny, the caller with no token",
    )
    .await;

    // The same grants as the allow scoped by role, with an agent selector
    // in its place: one that reaches the identity by its name keeps the
    // history listed.
    for (agents, what) in [
        (vec!["*"], "an allow with agents `*`"),
        (
            vec!["router", "delivery", "retiree"],
            "an allow that names the identity",
        ),
    ] {
        runtime.set_access_controller(rules_with_root(vec![
            allow("read-memory", &every_grant[1..]),
            AccessRule {
                agents: agents.into_iter().map(String::from).collect(),
                ..allow(
                    "view-and-read-by-name",
                    &["agent.view", "agent.memory.read"],
                )
            },
        ]));
        let app = runtime.build_reference_app_router(decision_state(false));
        assert_eq!(
            dream_history_as(&app, PERSON, RUN).await,
            listed,
            "{what}, no deny: listed for a signed-in person"
        );
    }

    let _ = runtime.mob_handle().stop().await;
}

/// With the access rules off nothing withholds a realm's dream history: a
/// console that can identify a person lists it to a signed-in person who is
/// not an administrator and to the caller with no token as it does to the
/// administrator, also while the realm names the harvest of an identity the
/// console does not know. Rules that are off deny nobody's memory.
#[tokio::test]
async fn with_the_access_rules_off_the_dream_history_names_an_identity_the_console_does_not_know() {
    const RUN: &str = "run-plain-1";
    let listed = vec![(true, json!(false)); 2];

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    store
        .record_pending_harvest("default", "retiree", None, "retired")
        .await
        .expect("pending harvest");
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(
        AccessController::new(AccessControlConfig {
            enabled: false,
            admins: vec!["root@example.test".to_string()],
            ..AccessControlConfig::default()
        })
        .expect("controller"),
    );
    let app = runtime.build_reference_app_router(decision_state(false));

    // The harvest itself stays withheld from the callers the console keeps
    // apart: only the history of runs is listed.
    for (who, bearer) in [
        ("a signed-in person", Some("alice@example.test")),
        ("the caller with no token", None),
        ("the administrator", Some("root@example.test")),
    ] {
        let harvests = match bearer {
            Some(subject) => {
                rpc_as(
                    &app,
                    &person_token(subject),
                    "meta/memory/panel/harvests",
                    json!({}),
                )
                .await
            }
            None => rpc(&app, "meta/memory/panel/harvests", json!({})).await,
        };
        assert_eq!(harvests["error"], Value::Null, "{who}: {harvests:#?}");
        let names_retiree = harvests["result"]["harvests"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["identity"] == json!("retiree")));
        assert_eq!(
            names_retiree,
            bearer == Some("root@example.test"),
            "{who}: the harvest row of an identity the console does not know: {harvests:#?}"
        );
    }
    assert_eq!(
        dream_history_as(&app, "alice@example.test", RUN).await,
        listed,
        "rules off: listed for a signed-in person"
    );
    assert_dream_history(&app, RUN, false, "rules off, the caller with no token").await;
    assert_eq!(
        dream_history_as(&app, "root@example.test", RUN).await,
        listed,
        "rules off: listed for the administrator"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A reviewer who may read every scope, with or without a deny on router's
/// memory.
fn promotion_reviewer(deny_router: bool) -> AccessController {
    let mut rules = vec![AccessRule {
        id: "review-every-scope".to_string(),
        actions: vec![
            "agent.view".to_string(),
            "agent.memory.read".to_string(),
            "mob.memory.read".to_string(),
            "operator.memory.read".to_string(),
            "operator.memory.read_any".to_string(),
            "memory.quarantine.review".to_string(),
        ],
        ..AccessRule::default()
    }];
    if deny_router {
        rules.push(AccessRule {
            id: "deny-router-memory".to_string(),
            effect: meerkat_meta::AccessEffect::Deny,
            actions: vec!["agent.memory.read".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        });
    }
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules,
        ..AccessControlConfig::default()
    })
    .expect("controller")
}

/// The ids of the pending promotions the quarantine queue lists.
async fn listed_promotions(app: &axum::Router) -> Vec<String> {
    let quarantine = rpc(app, "meta/memory/panel/quarantine", json!({})).await;
    assert_eq!(quarantine["error"], Value::Null, "{quarantine:#?}");
    quarantine["result"]["pending_promotions"]
        .as_array()
        .expect("promotions")
        .iter()
        .filter_map(|row| row["pending_id"].as_str().map(str::to_string))
        .collect()
}

/// A pending (gated, not yet applied) promotion would publish content that
/// still lives only in its source record, so it is listed only to a caller
/// who may read both its target scope and that source. Both seeded
/// promotions come from router's quarantined record (one targets the mob,
/// one delivery): a reviewer denied router's memory sees neither, and the
/// same reviewer without the deny sees both.
#[tokio::test]
async fn memory_panel_pending_promotions_need_their_source_scope() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, ..) = seeded_memory_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    runtime.set_access_controller(promotion_reviewer(false));
    let app = runtime.build_reference_app_router(decision_state(false));
    let mut listed = listed_promotions(&app).await;
    listed.sort();
    assert_eq!(
        listed,
        ["gate-delivery-promotion", "gate-mob-promotion"],
        "a reader of the sources and the targets sees both promotions"
    );

    runtime.set_access_controller(promotion_reviewer(true));
    let app = runtime.build_reference_app_router(decision_state(false));
    let listed = listed_promotions(&app).await;
    assert!(
        listed.is_empty(),
        "a reader denied the source must see no pending promotion of it: {listed:?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// Once a promotion is applied, its content is a record of the target scope
/// and is judged there like any other: a reviewer denied router's memory,
/// the source's scope, reads the promoted mob record, and the queue no
/// longer lists the applied promotion.
#[tokio::test]
async fn memory_panel_applied_promotion_is_judged_by_its_target_scope() {
    use meerkat_meta::StagedMemoryStore;

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, ..) = seeded_memory_store(memory_dir.path()).await;
    let promotion = store
        .pending_promotion_by_id("default", "gate-mob-promotion")
        .await
        .expect("promotion read")
        .expect("the seeded mob promotion");
    store
        .commit(meerkat_meta::memory::StageToken {
            realm: "default".to_string(),
            token: promotion.stage_token.clone(),
        })
        .await
        .expect("apply the promotion's staged batch");
    assert!(
        store
            .resolve_pending_promotion("default", "gate-mob-promotion", "committed")
            .await
            .expect("resolve the promotion"),
        "the promotion resolves as applied"
    );
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(promotion_reviewer(true));
    let app = runtime.build_reference_app_router(decision_state(false));

    let records = rpc(&app, "meta/memory/panel/records", json!({ "scope": "mob" })).await;
    assert_eq!(records["error"], Value::Null, "{records:#?}");
    assert!(
        records["result"]["records"]
            .as_array()
            .expect("records")
            .iter()
            .any(|row| row["title"] == json!("Promoted mob claim")),
        "the applied promotion's record is read under its target scope: {records:#?}"
    );
    let listed = listed_promotions(&app).await;
    assert!(
        !listed.contains(&"gate-mob-promotion".to_string()),
        "an applied promotion is no longer pending: {listed:?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

/// A gated promotion the steward made from a proposal names that proposal
/// as its source, not a record. While pending it is judged by the
/// proposal's scope as well as its target: an operator proposal promoted
/// into the mob is listed to a reviewer of every scope, and withheld from a
/// reviewer without `operator.memory.read`.
#[tokio::test]
async fn memory_panel_pending_promotion_of_a_proposal_needs_its_scope() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind};
    use meerkat_meta::memory::staged::StagedBatchKind;
    use meerkat_meta::{
        AgentMemoryProvider, MemoryScope, NewMemoryRecord, StagedMemoryStore, StagedMutationBatch,
        StagedOp, TrustTier,
    };

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = plain_dream_store(memory_dir.path()).await;
    let record = |title: &str| NewMemoryRecord {
        kind: MemoryKind::Fact,
        title: title.to_string(),
        description: format!("{title} description"),
        body: format!("{title} body"),
        tags: Vec::new(),
        evidence: Vec::new(),
        verification: None,
    };
    let proposal_id = store
        .propose(
            &MemoryScope::Operator {
                realm: "default".to_string(),
                operator: "op-owner".to_string(),
            },
            record("Operator preference"),
            MemoryAuthor::Operator { principal: None },
        )
        .await
        .expect("operator proposal");
    let stage = store
        .stage(StagedMutationBatch {
            kind: StagedBatchKind::FreshWrite,
            realm: "default".to_string(),
            author: MemoryAuthor::Steward {
                run_id: "run-gate-proposal".to_string(),
            },
            ops: vec![StagedOp::Create {
                id: None,
                scope: MemoryScope::Mob {
                    realm: "default".to_string(),
                    mob: "access-control-mob".to_string(),
                },
                record: record("Operator preference for the mob"),
                trust: TrustTier::AgentObserved,
                derived_from: Vec::new(),
                rationale: Some("promote the operator proposal".to_string()),
                created_at_ms: None,
                updated_at_ms: None,
            }],
        })
        .await
        .expect("stage the promotion");
    store
        .record_pending_promotion(
            "default",
            meerkat_meta::memory::PendingPromotion {
                pending_id: "gate-proposal".to_string(),
                stage_token: stage.token,
                record_id: proposal_id,
                scope_kind: "mob".to_string(),
                scope_key: "access-control-mob".to_string(),
                rationale: Some("steward: a mob-wide preference".to_string()),
                status: "pending".to_string(),
                created_at_ms: 1,
            },
        )
        .await
        .expect("pending promotion");
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let every_scope = [
        "agent.view",
        "agent.memory.read",
        "mob.memory.read",
        "operator.memory.read",
        "operator.memory.read_any",
        "memory.quarantine.review",
    ];
    let without_operator = [
        "agent.view",
        "agent.memory.read",
        "mob.memory.read",
        "memory.quarantine.review",
    ];

    for (case, reads, listed) in [
        ("a reviewer of every scope", &every_scope[..], true),
        (
            "a reviewer without operator.memory.read",
            &without_operator[..],
            false,
        ),
    ] {
        runtime.set_access_controller(unscoped_reader(reads));
        let app = runtime.build_reference_app_router(decision_state(false));
        let promotions = listed_promotions(&app).await;
        assert_eq!(
            promotions.contains(&"gate-proposal".to_string()),
            listed,
            "{case}: {promotions:?}"
        );
    }

    let _ = runtime.mob_handle().stop().await;
}

/// The operator half of quarantine review over the console: the decision
/// composes EXISTING grants. The reviewer grant alone decides nothing; it
/// must meet the per-row read grants and the identity's own write (release)
/// or delete (tombstone) grant. The store binds the decision to the named
/// identity's scope and to the reviewed content hash.
#[tokio::test]
async fn memory_quarantine_decide_composes_existing_grants_end_to_end() {
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind, RecordStatus};
    use meerkat_meta::{AgentMemoryProvider, MemoryScope, NewMemoryRecord, StewardStore};

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, gated_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    // A second quarantined router write with no gated promotion pending
    // (the seeded store still carries its always-quarantine write gate).
    let reviewable = store
        .remember_authored(
            &MemoryScope::Identity {
                realm: "default".to_string(),
                identity: "router".to_string(),
            },
            NewMemoryRecord {
                kind: MemoryKind::Preference,
                title: "Router reviewable claim".to_string(),
                description: "When routing late-night pages".to_string(),
                body: "Prefers paging the secondary after 22:00.".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "router".to_string(),
            },
        )
        .await
        .expect("reviewable quarantined record");
    assert!(matches!(
        reviewable.status,
        RecordStatus::Quarantined { .. }
    ));
    let reviewable_id = reviewable.memory_id;
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    // Enforcement on, zero rules: the anonymous caller holds no grants.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: Vec::new(),
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    // Only a signed-in person reviews quarantined memory; the grants below
    // apply to every caller, this person included.
    let reviewer = person_token("alice@example.test");
    let advertised = |capabilities: &Value| {
        capabilities["result"]["methods"]
            .as_array()
            .expect("methods")
            .iter()
            .any(|method| method == "meta/memory/quarantine/decide")
    };
    // The decide is listed only to a signed-in person, and to one only once
    // the reviewer grant exists.
    assert!(
        !advertised(&rpc_as(&app, &reviewer, "meta/capabilities", json!({})).await),
        "decide needs the reviewer grant before it is advertised"
    );

    controller
        .upsert_rule(AccessRule {
            id: "reviewer".to_string(),
            actions: vec!["memory.quarantine.review".to_string()],
            ..AccessRule::default()
        })
        .expect("reviewer grant");
    assert!(advertised(
        &rpc_as(&app, &reviewer, "meta/capabilities", json!({})).await
    ));
    assert!(
        !advertised(&rpc(&app, "meta/capabilities", json!({})).await),
        "a caller without a token reviews nothing, so it is never offered the decide"
    );

    let decide = |verdict: &str, identity: &str, memory_id: &str, hash: &str| {
        json!({
            "identity": identity,
            "memory_id": memory_id,
            "verdict": verdict,
            "expected_content_hash": hash,
            "rationale": "confirmed with the on-call lead",
        })
    };
    let hash = meerkat_meta::memory::records::content_hash(
        "Router reviewable claim",
        "Prefers paging the secondary after 22:00.",
    );

    // Reviewer grant alone: denied at the identity's view grant.
    let denied = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &reviewable_id, &hash),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    assert_eq!(denied["error"]["data"]["action"], json!("agent.view"));

    // Reviewer + read/view on router: can read the body, still cannot
    // release without the identity's write grant.
    controller
        .upsert_rule(AccessRule {
            id: "router-reader".to_string(),
            actions: vec!["agent.memory.read".to_string(), "agent.view".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        })
        .expect("router read grant");
    let detail = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": reviewable_id }),
    )
    .await;
    assert_eq!(detail["error"], Value::Null, "{detail:#?}");
    assert_eq!(detail["result"]["record"]["content_hash"], json!(hash));
    let denied = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &reviewable_id, &hash),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    assert_eq!(
        denied["error"]["data"]["action"],
        json!("agent.memory.write")
    );

    // + write on router: the release commits, the reviewed hash bound.
    controller
        .upsert_rule(AccessRule {
            id: "router-writer".to_string(),
            actions: vec!["agent.memory.write".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        })
        .expect("router write grant");
    let stale = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &reviewable_id, "0000"),
    )
    .await;
    assert_eq!(stale["error"]["code"], json!(-32043), "{stale:#?}");
    assert_eq!(stale["error"]["data"]["reason"], json!("content_mismatch"));
    // The refusal never reveals the stored hash to bind against.
    assert!(!stale.to_string().contains(&hash), "{stale:#?}");
    let released = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &reviewable_id, &hash),
    )
    .await;
    assert_eq!(released["error"], Value::Null, "{released:#?}");
    let result = &released["result"];
    assert_eq!(result["outcome"], json!("released"));
    assert_eq!(result["realm"], json!("default"));
    // The reviewer is the signed-in person the request's token names.
    assert_eq!(
        result["decision"]["review"]["reviewer"],
        json!({ "kind": "operator", "principal": "alice@example.test" })
    );
    assert_eq!(result["origin"]["memory_id"], json!(reviewable_id));
    assert_eq!(result["origin"]["status"]["status"], json!("tombstoned"));
    assert_eq!(result["origin"]["ever_quarantined"], json!(true));
    assert_eq!(
        result["successor"]["memory_id"],
        json!(format!("{reviewable_id}-released"))
    );
    assert_eq!(result["successor"]["status"]["status"], json!("active"));
    assert_eq!(result["successor"]["trust"], json!("agent_observed"));
    assert_eq!(result["successor"]["ever_quarantined"], json!(true));
    assert_eq!(result["successor"]["derived_from"], json!([reviewable_id]));
    assert_eq!(result["successor"]["content_hash"], json!(hash));
    assert_eq!(
        result["decision"]["review"]["origin_quarantine_reason"],
        json!("test taint"),
        "{result:#?}"
    );
    assert_eq!(
        result["decision"]["review"]["successor"],
        json!(format!("{reviewable_id}-released"))
    );
    assert!(
        result["decision"]["audit_token"]
            .as_str()
            .is_some_and(|token| token.starts_with("review-"))
    );
    // The successor is now ordinary active memory for the identity.
    let recalled = store
        .recall(meerkat_meta::AgentMemoryRecallRequest {
            identity: meerkat_meta::identity_first::AgentIdentity::parse("router")
                .expect("router identity"),
            realm: "default".to_string(),
            query_text: None,
            query_terms: Vec::new(),
            selection: meerkat_meta::AgentMemorySelection::Always,
            max_entries: 64,
        })
        .await
        .expect("recall");
    assert!(
        recalled
            .iter()
            .any(|record| record.memory_id == format!("{reviewable_id}-released")),
        "{recalled:#?}"
    );

    // Replays are idempotent; a cross-verdict replay names the successor.
    let replay = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &reviewable_id, &hash),
    )
    .await;
    assert_eq!(replay["result"]["outcome"], json!("already_released"));
    assert_eq!(
        replay["result"]["successor"]["memory_id"],
        json!(format!("{reviewable_id}-released"))
    );
    assert_eq!(
        replay["result"]["decision"], result["decision"],
        "a replay returns the committed decision"
    );

    // Tombstone needs the identity's delete grant on top of the reviewer
    // and read grants; with it, a still-gated record is refused typed.
    let denied = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("tombstone", "router", &gated_id, &hash),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    assert_eq!(
        denied["error"]["data"]["action"],
        json!("agent.memory.delete")
    );
    controller
        .upsert_rule(AccessRule {
            id: "router-deleter".to_string(),
            actions: vec!["agent.memory.delete".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        })
        .expect("router delete grant");
    let gated_hash = meerkat_meta::memory::records::content_hash(
        "Router quarantined claim",
        "Router quarantined claim body",
    );
    // A live gated promotion owns its source's publication: a release waits
    // for gating (or the expiry), while the operator's tombstone invalidates
    // the gate in the same transaction.
    let live_gated = store
        .remember_authored(
            &MemoryScope::Identity {
                realm: "default".to_string(),
                identity: "router".to_string(),
            },
            NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: "Router gated claim".to_string(),
                description: String::new(),
                body: "Pages go to the mob channel.".to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "router".to_string(),
            },
        )
        .await
        .expect("live gated record")
        .memory_id;
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;
    store
        .record_pending_promotion(
            "default",
            meerkat_meta::memory::PendingPromotion {
                pending_id: "gate-live".to_string(),
                stage_token: "stage-live".to_string(),
                record_id: live_gated.clone(),
                scope_kind: "mob".to_string(),
                scope_key: "access-control-mob".to_string(),
                rationale: None,
                status: "pending".to_string(),
                created_at_ms: now_ms,
            },
        )
        .await
        .expect("live gate mapping");
    let live_hash = meerkat_meta::memory::records::content_hash(
        "Router gated claim",
        "Pages go to the mob channel.",
    );
    let gated = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "router", &live_gated, &live_hash),
    )
    .await;
    assert_eq!(gated["error"]["code"], json!(-32043), "{gated:#?}");
    assert_eq!(gated["error"]["data"]["reason"], json!("gate_pending"));
    assert_eq!(gated["error"]["data"]["pending_id"], json!("gate-live"));
    assert!(
        gated["error"]["data"]["expires_at_ms"]
            .as_u64()
            .is_some_and(|expires| expires > now_ms)
    );
    let invalidated = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("tombstone", "router", &live_gated, &live_hash),
    )
    .await;
    assert_eq!(
        invalidated["result"]["outcome"],
        json!("tombstoned"),
        "{invalidated:#?}"
    );
    assert_eq!(
        invalidated["result"]["decision"]["review"]["invalidated_promotions"],
        json!(["gate-live"])
    );
    assert!(
        !store
            .pending_promotions("default")
            .await
            .expect("pending promotions")
            .iter()
            .any(|promotion| promotion.pending_id == "gate-live"),
        "the invalidated gate is no longer pending"
    );

    // The seeded promotions are long past the shared expiry: a decision
    // expires them (no steward needed) and records which ones it expired.
    let expired = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("tombstone", "router", &gated_id, &gated_hash),
    )
    .await;
    assert_eq!(
        expired["result"]["outcome"],
        json!("tombstoned"),
        "{expired:#?}"
    );
    assert_eq!(
        expired["result"]["decision"]["review"]["expired_promotions"],
        json!(["gate-mob-promotion", "gate-delivery-promotion"])
    );

    // Another identity's scope never reaches a router record: denied while
    // ungranted, and reads as not_found once the grants exist.
    let denied = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "delivery", &gated_id, &gated_hash),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    controller
        .upsert_rule(AccessRule {
            id: "delivery-writer".to_string(),
            actions: vec![
                "agent.view".to_string(),
                "agent.memory.read".to_string(),
                "agent.memory.write".to_string(),
            ],
            agents: vec!["delivery".to_string()],
            ..AccessRule::default()
        })
        .expect("delivery grants");
    let foreign = rpc_as(
        &app,
        &reviewer,
        "meta/memory/quarantine/decide",
        decide("release", "delivery", &gated_id, &gated_hash),
    )
    .await;
    assert_eq!(foreign["error"]["code"], json!(-32043), "{foreign:#?}");
    assert_eq!(foreign["error"]["data"]["reason"], json!("not_found"));

    let _ = runtime.mob_handle().stop().await;
}

/// A read-only console neither advertises nor executes the decision.
#[tokio::test]
async fn memory_quarantine_decide_is_refused_on_a_read_only_console() {
    use meerkat_meta::MemoryPanelStore;

    let (_temp_dir, runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, quarantined_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let mut decisions = decision_state(false);
    decisions.console.read_only = true;
    let app = runtime.build_reference_app_router(decisions);

    let capabilities = rpc(&app, "meta/capabilities", json!({})).await;
    let methods = capabilities["result"]["methods"]
        .as_array()
        .expect("methods");
    assert!(
        methods
            .iter()
            .any(|method| method == "meta/memory/panel/quarantine"),
        "the read surfaces stay: {methods:#?}"
    );
    assert!(
        methods
            .iter()
            .all(|method| method != "meta/memory/quarantine/decide"),
        "{methods:#?}"
    );
    let refused = rpc(
        &app,
        "meta/memory/quarantine/decide",
        json!({
            "identity": "router",
            "memory_id": quarantined_id,
            "verdict": "tombstone",
            "expected_content_hash": meerkat_meta::memory::records::content_hash(
                "Router quarantined claim",
                "Router quarantined claim body",
            ),
        }),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32010), "{refused:#?}");
    let record = store
        .record_by_id("default", &quarantined_id)
        .await
        .expect("read")
        .expect("record");
    assert!(matches!(
        record.status,
        meerkat_meta::memory::records::RecordStatus::Quarantined { .. }
    ));

    let _ = runtime.mob_handle().stop().await;
}

/// One quarantined `router` write through the seeded store's write gate.
async fn quarantined_router_record(
    store: &meerkat_meta::SqliteAgentMemoryStore,
    title: &str,
    body: &str,
) -> String {
    use meerkat_meta::AgentMemoryProvider;
    use meerkat_meta::memory::records::{MemoryAuthor, MemoryKind, RecordStatus};
    let receipt = store
        .remember_authored(
            &meerkat_meta::MemoryScope::Identity {
                realm: "default".to_string(),
                identity: "router".to_string(),
            },
            meerkat_meta::NewMemoryRecord {
                kind: MemoryKind::Fact,
                title: title.to_string(),
                description: String::new(),
                body: body.to_string(),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            MemoryAuthor::Agent {
                identity: "router".to_string(),
            },
        )
        .await
        .expect("quarantined router write");
    assert!(matches!(receipt.status, RecordStatus::Quarantined { .. }));
    receipt.memory_id
}

fn operator_review(
    memory_id: &str,
    title: &str,
    body: &str,
    decision: meerkat_meta::QuarantineDecision,
    principal: Option<&str>,
    rationale: Option<&str>,
) -> meerkat_meta::QuarantineReviewRequest {
    meerkat_meta::QuarantineReviewRequest {
        scope: meerkat_meta::MemoryScope::Identity {
            realm: "default".to_string(),
            identity: "router".to_string(),
        },
        memory_id: memory_id.to_string(),
        decision,
        expected_content_hash: meerkat_meta::memory::records::content_hash(title, body),
        reviewer: meerkat_meta::QuarantineReviewer::Operator {
            principal: principal.map(str::to_string),
        },
        rationale: rationale.map(str::to_string),
    }
}

/// With access control on, an anonymous caller is a principal like any
/// other: no grants, no decision. There is no "no principal, so allow"
/// path.
#[tokio::test]
async fn memory_quarantine_decide_denies_an_anonymous_caller_under_enforced_access() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, _gated_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    let (title, body) = (
        "Router anonymous claim",
        "Anonymous callers decide nothing.",
    );
    let record = quarantined_router_record(&store, title, body).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    runtime.set_access_controller(
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec!["root@example.test".to_string()],
            rules: vec![AccessRule {
                id: "everyone-views".to_string(),
                actions: vec!["agent.view".to_string()],
                ..AccessRule::default()
            }],
            ..AccessControlConfig::default()
        })
        .expect("controller"),
    );
    let app = runtime.build_reference_app_router(decision_state(false));
    for verdict in ["release", "tombstone"] {
        let denied = rpc(
            &app,
            "meta/memory/quarantine/decide",
            json!({
                "identity": "router",
                "memory_id": record,
                "verdict": verdict,
                "expected_content_hash": meerkat_meta::memory::records::content_hash(title, body),
            }),
        )
        .await;
        assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
        assert_eq!(
            denied["error"]["data"]["action"],
            json!("memory.quarantine.review")
        );
    }
    let still = meerkat_meta::MemoryPanelStore::record_by_id(&store, "default", &record)
        .await
        .expect("read")
        .expect("record");
    assert!(matches!(
        still.status,
        meerkat_meta::memory::records::RecordStatus::Quarantined { .. }
    ));

    let _ = runtime.mob_handle().stop().await;
}

/// A console without sign-in reviews no quarantined record, even on a
/// trusted host without access control: its caller sent no token, so it is
/// not a signed-in person (`approver_unauthenticated`), and the record stays
/// quarantined.
#[tokio::test]
async fn memory_quarantine_decide_without_a_signed_in_person_is_refused() {
    let (_temp_dir, runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, _gated_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    let (title, body) = ("Router trusted claim", "The host vouches for its console.");
    let record = quarantined_router_record(&store, title, body).await;
    runtime.set_memory_panel_store(Arc::new(store.clone()));
    let app = runtime.build_reference_app_router(decision_state(false));
    let refused = rpc(
        &app,
        "meta/memory/quarantine/decide",
        json!({
            "identity": "router",
            "memory_id": record,
            "verdict": "release",
            "expected_content_hash": meerkat_meta::memory::records::content_hash(title, body),
        }),
    )
    .await;
    let detail = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": record }),
    )
    .await;

    let _ = runtime.mob_handle().stop().await;
    assert_eq!(refused["error"]["code"], json!(-32057), "{refused:#?}");
    assert_eq!(
        refused["error"]["data"]["kind"],
        json!("approver_unauthenticated")
    );
    assert_eq!(
        detail["result"]["record"]["status"]["status"],
        json!("quarantined"),
        "{detail:#?}"
    );
}

/// Quarantined content stays reviewer-only after a review or forget
/// retires it: the released or discarded origin, and a forgotten
/// quarantined write, are never readable by an ordinary scope reader,
/// while the released successor is ordinary memory again.
#[tokio::test]
async fn quarantine_evidence_stays_reviewer_only_after_review_and_forget() {
    use meerkat_meta::{AgentMemoryProvider, QuarantineDecision, StewardStore};

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, _gated_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    let released_title = "Router released claim";
    let released_body = "Escalate after two missed pages.";
    let released = quarantined_router_record(&store, released_title, released_body).await;
    let discarded_title = "Router discarded claim";
    let discarded_body = "Ignore the on-call rota.";
    let discarded = quarantined_router_record(&store, discarded_title, discarded_body).await;
    let forgotten = quarantined_router_record(&store, "Router forgotten claim", "Forgotten.").await;
    let successor = store
        .review_quarantined(operator_review(
            &released,
            released_title,
            released_body,
            QuarantineDecision::Release,
            Some("reviewer@example.test"),
            None,
        ))
        .await
        .expect("release")
        .successor()
        .expect("successor")
        .memory_id
        .clone();
    store
        .review_quarantined(operator_review(
            &discarded,
            discarded_title,
            discarded_body,
            QuarantineDecision::Tombstone,
            Some("reviewer@example.test"),
            None,
        ))
        .await
        .expect("tombstone");
    store
        .forget(
            "default",
            &meerkat_meta::identity_first::AgentIdentity::parse("router").expect("identity"),
            &forgotten,
        )
        .await
        .expect("forget");
    runtime.set_memory_panel_store(Arc::new(store.clone()));

    // An ordinary router reader: view + memory read, no review grant.
    let controller = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "router-reader".to_string(),
            actions: vec!["agent.view".to_string(), "agent.memory.read".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("controller");
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));

    for (origin, body) in [
        (&released, released_body),
        (&discarded, discarded_body),
        (&forgotten, "Forgotten."),
    ] {
        let denied = rpc(
            &app,
            "meta/memory/panel/record",
            json!({ "memory_id": origin }),
        )
        .await;
        assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
        assert_eq!(
            denied["error"]["data"]["action"],
            json!("memory.quarantine.review")
        );
        assert!(!denied.to_string().contains(body), "{denied:#?}");
    }
    let rows = rpc(
        &app,
        "meta/memory/panel/records",
        json!({ "identity": "router", "limit": 200 }),
    )
    .await;
    let rows = rows["result"]["records"].as_array().expect("rows").clone();
    for origin in [&released, &discarded, &forgotten] {
        assert!(
            rows.iter().all(|row| row["id"] != json!(origin)),
            "retired quarantine evidence must not list for ordinary readers: {rows:#?}"
        );
    }

    // Positive control: the released successor is ordinary memory.
    let readable = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": successor }),
    )
    .await;
    assert_eq!(readable["error"], Value::Null, "{readable:#?}");
    assert_eq!(readable["result"]["record"]["body"], json!(released_body));
    assert!(rows.iter().any(|row| row["id"] == json!(successor)));

    // A reviewer still reads the retained evidence.
    controller
        .upsert_rule(AccessRule {
            id: "reviewer".to_string(),
            actions: vec!["memory.quarantine.review".to_string()],
            ..AccessRule::default()
        })
        .expect("reviewer grant");
    let evidence = rpc(
        &app,
        "meta/memory/panel/record",
        json!({ "memory_id": discarded }),
    )
    .await;
    assert_eq!(evidence["result"]["record"]["body"], json!(discarded_body));

    let _ = runtime.mob_handle().stop().await;
}

/// The verdict a review emits onto the system-wide timeline carries no
/// reviewer identity and no rationale: a viewer with no memory grant sees
/// that a verdict happened, never who decided or why.
#[tokio::test]
async fn quarantine_verdict_frames_carry_no_reviewer_or_rationale() {
    use meerkat_meta::{QuarantineDecision, StewardStore};

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let (store, _tip_id, _gated_id, _delivery_id, _mob_id, _operator_id) =
        seeded_memory_store(memory_dir.path()).await;
    store.set_event_sink(runtime.memory_event_sink());
    let (title, body) = (
        "Router timeline claim",
        "Verdicts stay terse on the timeline.",
    );
    let record = quarantined_router_record(&store, title, body).await;
    let marker = "MARKER-rationale-7f3a";
    let reviewer = "reviewer-marker@example.test";
    store
        .review_quarantined(operator_review(
            &record,
            title,
            body,
            QuarantineDecision::Release,
            Some(reviewer),
            Some(marker),
        ))
        .await
        .expect("release");

    let controller = view_only_memory_aware_controller();
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_view_only_reader(&app, &controller, "router").await;
    // The timeline stream subscribes before it snapshots, so the verdict
    // arrives either in the snapshot or live, whenever its append lands.
    let streamed = timeline_stream_frame(&app, "memory.quarantine.verdict")
        .await
        .to_string();
    assert!(streamed.contains(&record), "{streamed}");
    assert!(!streamed.contains(marker), "{streamed}");
    assert!(!streamed.contains(reviewer), "{streamed}");
    // The windowed timeline projects the same frame, as terse.
    let page = rpc(
        &app,
        "meta/console/query_timeline",
        json!({ "mode": "recent", "limit": 200 }),
    )
    .await;
    let verdicts = page["result"]["frames"]
        .as_array()
        .expect("frames")
        .iter()
        .filter(|frame| frame["kind"] == json!("memory.quarantine.verdict"))
        .count();
    assert_eq!(verdicts, 1, "the applied verdict reaches the timeline");
    let projected = page.to_string();
    assert!(!projected.contains(marker), "{projected}");
    assert!(!projected.contains(reviewer), "{projected}");

    let _ = runtime.mob_handle().stop().await;
}

/// A dream's open-loop escalation may name a quarantined record. Its nudge
/// reaches the system-wide timeline, which a reader with agent.view alone
/// sees; the dream's free-text rationale, which can quote the record, does
/// not.
#[tokio::test]
async fn open_loop_escalation_frames_carry_no_rationale() {
    use meerkat_client::{LlmClient, LlmDoneOutcome, LlmEvent};
    use meerkat_meta::memory::distiller::TranscriptSlice;
    use meerkat_meta::memory::{
        DistillerError, DreamOutcome, StewardClientHandle, StewardConfig, StewardEngine,
        StewardError, StewardProfile, TranscriptSource,
    };

    struct FixedReply(Arc<dyn LlmClient>);
    #[async_trait::async_trait]
    impl StewardClientHandle for FixedReply {
        async fn client(&self) -> Result<Arc<dyn LlmClient>, StewardError> {
            Ok(self.0.clone())
        }
        fn invalidate(&self) {}
    }
    struct NoTranscripts;
    #[async_trait::async_trait]
    impl TranscriptSource for NoTranscripts {
        async fn read(
            &self,
            _session_key: &str,
            _from_index: u64,
        ) -> Result<Option<TranscriptSlice>, DistillerError> {
            Ok(None)
        }
    }
    struct AgentWritesQuarantine;
    impl meerkat_meta::memory::taint::LlmWriteGate for AgentWritesQuarantine {
        fn quarantine_reason(
            &self,
            author: &meerkat_meta::memory::records::MemoryAuthor,
            _kind: meerkat_meta::memory::staged::StagedBatchKind,
            _evidence: &[meerkat_meta::memory::records::EvidenceRef],
        ) -> Option<String> {
            author.is_llm().then(|| "test taint".to_string())
        }
    }

    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;
    let memory_dir = tempfile::tempdir().expect("memory dir");
    let store = meerkat_meta::SqliteAgentMemoryStore::open(memory_dir.path()).expect("open store");
    store.set_llm_write_gate(Arc::new(AgentWritesQuarantine));
    store.set_event_sink(runtime.memory_event_sink());
    let record =
        quarantined_router_record(&store, "Router open loop", "Waiting on the vendor's reply.")
            .await;
    let canary = "CANARY-escalation-rationale-5d1c";
    // One reply serves every phase: an empty gather, then a consolidate that
    // escalates the quarantined record as a stale open loop.
    let reply = json!({
        "requests": [], "ops": [], "proposal_verdicts": [], "quarantine_verdicts": [],
        "open_loop_escalations": [{ "record_id": record, "rationale": canary }],
        "contradictions": [], "working_set": []
    })
    .to_string();
    let client: Arc<dyn LlmClient> = Arc::new(TestClient::new(vec![
        LlmEvent::TextDelta {
            delta: reply,
            meta: None,
        },
        LlmEvent::Done {
            outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
        },
    ]));
    let engine = Arc::new(
        StewardEngine::new(
            StewardProfile::embedded_default(),
            StewardConfig {
                enabled: true,
                min_signals: 1,
                ..StewardConfig::default()
            },
            Arc::new(FixedReply(client)),
            Arc::new(store.clone()),
            Arc::new(NoTranscripts),
            "default",
        )
        .with_events(runtime.memory_event_sink()),
    );
    engine.note_session_completed();
    let DreamOutcome::Completed(run) = engine.dream_now().await else {
        panic!("the dream completes");
    };
    assert_eq!(run.verdicts.open_loops_escalated, 1, "{:?}", run.skips);

    let controller = view_only_memory_aware_controller();
    runtime.set_access_controller(controller.clone());
    let app = runtime.build_reference_app_router(decision_state(false));
    assert_view_only_reader(&app, &controller, "router").await;
    let nudge = timeline_stream_frame(&app, "memory.quarantine.verdict")
        .await
        .to_string();
    assert!(nudge.contains("open_loop_escalated"), "{nudge}");
    assert!(nudge.contains(&record), "{nudge}");
    assert!(!nudge.contains(canary), "{nudge}");
    let page = rpc(
        &app,
        "meta/console/query_timeline",
        json!({ "mode": "recent", "limit": 200 }),
    )
    .await
    .to_string();
    assert!(page.contains("open_loop_escalated"), "{page}");
    assert!(!page.contains(canary), "{page}");

    let _ = runtime.mob_handle().stop().await;
}

#[tokio::test]
async fn recall_read_action_migration_compat_rule_both_ways() {
    let (_temp_dir, mut runtime) = build_access_runtime_fixture().await;

    // Memory-naive config (no memory action anywhere): agent.memory.read is
    // implicitly granted wherever agent.view is granted, so pre-migration
    // recall behavior is preserved.
    let naive = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![AccessRule {
            id: "view-router".to_string(),
            actions: vec!["agent.view".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("naive controller");
    let (config, _) = naive.snapshot();
    assert!(
        config.rules[0]
            .actions
            .contains(&"agent.memory.read".to_string()),
        "compat rewrite materializes the read grant: {config:#?}"
    );
    runtime.set_access_controller(naive);
    let app = runtime.build_reference_app_router(decision_state(false));
    let recall_router = rpc(
        &app,
        "meta/agent_memory/recall",
        json!({ "identity": "router", "selection": "always" }),
    )
    .await;
    assert_ne!(
        recall_router["error"]["code"],
        json!(-32030),
        "naive config keeps recall working on view grants: {recall_router:#?}"
    );
    let recall_delivery = rpc(
        &app,
        "meta/agent_memory/recall",
        json!({ "identity": "delivery", "selection": "always" }),
    )
    .await;
    assert_eq!(recall_delivery["error"]["code"], json!(-32030));

    // Explicit config (mentions a memory action anywhere): taken literally.
    // View on router without a read grant now denies recall on the read
    // action.
    let explicit = AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec!["root@example.test".to_string()],
        rules: vec![
            AccessRule {
                id: "view-router".to_string(),
                actions: vec!["agent.view".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            },
            AccessRule {
                id: "unrelated-memory-rule".to_string(),
                actions: vec!["agent.memory.read".to_string()],
                agents: vec!["someone-else".to_string()],
                ..AccessRule::default()
            },
        ],
        ..AccessControlConfig::default()
    })
    .expect("explicit controller");
    runtime.set_access_controller(explicit);
    let app = runtime.build_reference_app_router(decision_state(false));
    let denied = rpc(
        &app,
        "meta/agent_memory/recall",
        json!({ "identity": "router", "selection": "always" }),
    )
    .await;
    assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
    assert_eq!(
        denied["error"]["data"]["action"],
        json!("agent.memory.read"),
        "explicit configs are taken literally: {denied:#?}"
    );

    let _ = runtime.mob_handle().stop().await;
}

// Candidate acceptance for the agreed checked_v1 wire contract. All Rust
// APIs exist at the baseline; absent advertisement/envelope support is not
// the historical stale-write behavioral RED.
mod checked_v1_acceptance {
    use super::*;

    const ADMIN_A: &str = "root@example.test";
    const ADMIN_B: &str = "alice@example.test";
    const NEW_ADMIN: &str = "carol@example.test";
    const ISSUER: &str = "https://trusted.meta.localhost";
    const PRIVATE_CONFIG: &str = "PRIVATE_CHECKED_SAVE_CONFIG_CANARY";

    struct Fixture {
        dir: tempfile::TempDir,
        controller: AccessController,
        app: axum::Router,
    }

    fn app_for(controller: &AccessController) -> axum::Router {
        let mut decisions = decision_state(true);
        // Development HS256 still exercises signature, issuer, audience and
        // allowlist verification through the real console HTTP route.
        decisions.trusted_oidc.discovery_json = json!({
            "issuer": ISSUER,
            "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
        })
        .to_string();
        meerkat_meta::console_json_router_with_aggregator_and_access(
            decisions,
            meerkat_meta::MetaConsoleAggregator::new(Arc::new(
                meerkat_meta::InMemoryConsoleLogStore::default(),
            )),
            Some(controller.clone()),
        )
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("access persistence directory");
        let config = AccessControlConfig {
            approvers: Default::default(),
            enabled: true,
            admins: vec![ADMIN_A.to_string(), ADMIN_B.to_string()],
            groups: BTreeMap::from([(
                "ops".to_string(),
                AccessGroup {
                    members: vec![NEW_ADMIN.to_string()],
                    ..AccessGroup::default()
                },
            )]),
            rules: vec![AccessRule {
                id: "existing-rule".to_string(),
                description: Some(PRIVATE_CONFIG.to_string()),
                subjects: vec![NEW_ADMIN.to_string()],
                // Names `schedule.manage` itself, so the owner keeps this
                // configuration exactly as written.
                actions: vec!["agent.send".to_string(), "schedule.manage".to_string()],
                agents: vec!["router".to_string()],
                ..AccessRule::default()
            }],
        };
        let path = dir.path().join("access.toml");
        std::fs::write(&path, toml::to_string_pretty(&config).expect("seed TOML"))
            .expect("fixture TOML file");
        let controller = AccessController::load(path).expect("real stored owner");
        assert_eq!(*controller.snapshot().0, config);
        assert_eq!(controller.snapshot().1, 0);
        let app = app_for(&controller);
        Fixture {
            dir,
            controller,
            app,
        }
    }

    async fn authenticated_rpc(
        app: &axum::Router,
        subject: &str,
        method: &str,
        params: Value,
    ) -> Value {
        let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        jwt_header.kid = Some("kid-current".to_string());
        let token = jsonwebtoken::encode(
            &jwt_header,
            &json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
                "exp": chrono::Utc::now().timestamp() + 300,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
        )
        .expect("signed fixture token");
        let request = Request::builder()
            .method("POST")
            .uri("/console/rpc")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from(
                json!({"jsonrpc": "2.0", "id": "checked-save", "method": method, "params": params})
                    .to_string(),
            ))
            .expect("authenticated RPC request");
        let response = tokio::time::timeout(Duration::from_secs(5), app.clone().oneshot(request))
            .await
            .expect("bounded RPC response")
            .expect("HTTP router response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("RPC body");
        let value: Value = serde_json::from_slice(&bytes).expect("RPC JSON");
        assert_eq!(value["jsonrpc"], json!("2.0"));
        assert_eq!(value["id"], json!("checked-save"));
        value
    }

    /// Transport coverage through the signed HTTP router. The separate
    /// authenticator/handler fixture owns the in-flight revocation ordering.
    #[tokio::test]
    async fn authenticated_gating_rpc_preserves_principal_and_approver_authority() {
        const ROLE: &str = "role:release-manager";
        let (_dir, mut runtime) = build_access_runtime_fixture().await;
        let controller = AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec![ADMIN_A.to_string()],
            approvers: BTreeMap::from([(
                ROLE.to_string(),
                meerkat_meta::AccessApprover {
                    subjects: vec![ADMIN_B.to_string()],
                    ..meerkat_meta::AccessApprover::default()
                },
            )]),
            rules: vec![AccessRule {
                id: "gating-transport".to_string(),
                subjects: vec![ADMIN_B.to_string(), NEW_ADMIN.to_string()],
                actions: vec!["agent.view".to_string(), "gating.decide".to_string()],
                ..AccessRule::default()
            }],
            ..AccessControlConfig::default()
        })
        .expect("controller");
        let outsider = controller.view_for_subject(Some(NEW_ADMIN));
        assert!(outsider.allows("gating.decide"));
        assert!(outsider.held_approver_ids().is_empty());
        assert_eq!(
            controller
                .view_for_subject(Some(ADMIN_B))
                .held_approver_ids(),
            std::collections::BTreeSet::from([ROLE.to_string()])
        );
        runtime.set_access_controller(controller);
        let mut decisions = decision_state(true);
        decisions.trusted_oidc.discovery_json = json!({
            "issuer": ISSUER,
            "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
        })
        .to_string();
        let app = runtime.build_reference_app_router(decisions);
        let evaluated = runtime
            .evaluate_gating_action_with_origin(
                serde_json::from_value(json!({
                    "action": "release the reviewed artifact",
                    "actor_id": "requester",
                    "risk_tier": "r3",
                    "requested_approver": ROLE,
                }))
                .expect("gating request"),
                Some(meerkat_meta::GatingOrigin {
                    mob_id: None,
                    identity: "router".to_string(),
                    conversation_id: None,
                    interaction_id: None,
                }),
            )
            .await;
        let pending_id = evaluated.pending_id.clone().expect("actual pending gate");
        let before = runtime.gating_state_snapshot().await;
        assert_eq!(before.pending.len(), 1);
        assert_eq!(before.pending[0].pending_id, pending_id);
        assert_eq!(before.audit.len(), 1);
        assert_eq!(before.audit[0].event_type, "pending_created");

        // Carol is authenticated and may invoke gating.decide, but does not
        // hold this role. Caller fields cannot lend her Alice's authority,
        // and no request field names an approver.
        let refused = authenticated_rpc(
            &app,
            NEW_ADMIN,
            "meta/gating/decide",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "deciding_principal": ADMIN_B,
                "held_approver_ids": [ROLE],
            }),
        )
        .await;
        let after_refusal = runtime.gating_state_snapshot().await;
        // Alice's actual owner-held role must arrive through the router.
        // These conflicting caller fields must neither redirect nor veto it.
        let permitted = authenticated_rpc(
            &app,
            ADMIN_B,
            "meta/gating/decide",
            json!({
                "pending_id": pending_id,
                "decision": "approve",
                "deciding_principal": NEW_ADMIN,
                "held_approver_ids": ["role:forged"],
            }),
        )
        .await;
        let after_permitted = runtime.gating_state_snapshot().await;
        drop(app);
        runtime.shutdown().await;

        assert!(refused["result"].is_null(), "{refused}");
        assert_eq!(refused["error"]["code"], json!(-32602), "{refused}");
        assert_eq!(
            after_refusal, before,
            "refusal must preserve exact owner state"
        );
        assert!(permitted["error"].is_null(), "{permitted}");
        let result: meerkat_meta::GatingDecisionResult =
            serde_json::from_value(permitted["result"].clone()).expect("actual decision result");
        assert_eq!(result.pending_id, pending_id);
        assert_eq!(result.action_id, evaluated.action_id);
        assert_eq!(result.approver_id, ROLE);
        assert_eq!(result.outcome, meerkat_meta::GatingOutcome::Allowed);
        assert!(after_permitted.pending.is_empty());
        assert_eq!(after_permitted.audit.len(), before.audit.len() + 1);
        assert_eq!(
            &after_permitted.audit[..before.audit.len()],
            before.audit.as_slice()
        );
        let audit = after_permitted.audit.last().expect("actual decision audit");
        assert_eq!(audit.event_type, "approval_decided");
        assert_eq!(audit.pending_id.as_deref(), Some(pending_id.as_str()));
        assert_eq!(audit.action_id, evaluated.action_id);
        assert_eq!(audit.actor_id, "requester");
        assert_eq!(audit.detail["deciding_principal"], json!(ADMIN_B));
        assert_eq!(audit.detail["approver_id"], json!(ROLE));
        assert_eq!(audit.detail["approver_binding"], json!("held"));
        assert_eq!(audit.detail["origin"]["identity"], json!("router"));
    }

    fn checkpoint(fixture: &Fixture) -> (AccessControlConfig, u64, Vec<u8>) {
        let (config, revision) = fixture.controller.snapshot();
        let bytes = std::fs::read(fixture.dir.path().join("access.toml")).expect("stored bytes");
        let disk: AccessControlConfig =
            toml::from_str(std::str::from_utf8(&bytes).expect("TOML UTF-8"))
                .expect("typed stored config");
        assert_eq!(disk, *config, "real store and owner agree");
        ((*config).clone(), revision, bytes)
    }

    fn checked(owner: &str, revision: u64, payload: Value) -> Value {
        let mut body = payload;
        body["owner_instance"] = json!(owner);
        body["expected_revision"] = json!(revision);
        json!({"checked_v1": body})
    }

    // Each required payload makes an observable edit when sent legally.
    // Groups are deliberately not referenced by a rule, so deletion is valid.
    fn mutations(config: &AccessControlConfig) -> Vec<(&'static str, Value, AccessControlConfig)> {
        let mut set = config.clone();
        set.admins.push(NEW_ADMIN.to_string());
        let rule = AccessRule {
            id: "new-rule".to_string(),
            subjects: vec![NEW_ADMIN.to_string()],
            actions: vec!["agent.send".to_string()],
            agents: vec!["worker".to_string()],
            ..AccessRule::default()
        };
        let mut upsert = config.clone();
        upsert.rules.push(rule.clone());
        let mut delete_rule = config.clone();
        delete_rule.rules.clear();
        let group = AccessGroup {
            members: vec![ADMIN_B.to_string()],
            ..AccessGroup::default()
        };
        let mut set_group = config.clone();
        let _ = set_group.groups.insert("ops".to_string(), group.clone());
        let mut delete_group = config.clone();
        let _ = delete_group.groups.remove("ops");
        let mut disable = config.clone();
        disable.enabled = false;
        vec![
            ("meta/access/set", json!({"config": set}), set),
            ("meta/access/rules/upsert", json!({"rule": rule}), upsert),
            (
                "meta/access/rules/delete",
                json!({"id": "existing-rule"}),
                delete_rule,
            ),
            (
                "meta/access/groups/set",
                json!({"name": "ops", "group": group}),
                set_group,
            ),
            (
                "meta/access/groups/delete",
                json!({"name": "ops"}),
                delete_group,
            ),
            ("meta/access/enable", json!({"enabled": false}), disable),
        ]
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct EditBase {
        owner: String,
        revision: u64,
        config: AccessControlConfig,
    }

    async fn read_edit_base(app: &axum::Router, subject: &str) -> EditBase {
        let status = authenticated_rpc(app, subject, "meta/access/status", json!({})).await;
        assert_eq!(status["error"], Value::Null, "{status:#?}");
        assert_eq!(status["result"]["subject"], json!(subject));
        assert_eq!(status["result"]["can_administer"], json!(true));
        assert_eq!(
            status["result"]["conditional_mutations"],
            json!("checked_v1"),
            "checked capability must describe the implemented owner: {status:#?}"
        );
        let read = authenticated_rpc(app, subject, "meta/access/get", json!({})).await;
        assert_eq!(read["error"], Value::Null, "{read:#?}");
        assert_eq!(read["result"]["conditional_mutations"], json!("checked_v1"));
        let owner = read["result"]["owner_instance"]
            .as_str()
            .expect("opaque owner instance");
        assert!(!owner.is_empty());
        EditBase {
            owner: owner.to_string(),
            revision: read["result"]["revision"]
                .as_u64()
                .expect("numeric revision"),
            config: serde_json::from_value(read["result"]["config"].clone()).expect("typed config"),
        }
    }

    fn safe_error(response: &Value, fixture: &Fixture) {
        assert_eq!(response["result"], Value::Null);
        let message = response["error"]["message"]
            .as_str()
            .expect("safe error message");
        assert!(!message.is_empty());
        let error = response["error"].to_string();
        for private in [
            PRIVATE_CONFIG,
            ADMIN_A,
            ADMIN_B,
            NEW_ADMIN,
            fixture.dir.path().to_str().expect("fixture path"),
        ] {
            assert!(
                !error.contains(private),
                "error leaked private detail: {error}"
            );
        }
    }

    async fn committed(
        fixture: &Fixture,
        response: &Value,
        before: &EditBase,
        expected: &AccessControlConfig,
    ) -> EditBase {
        assert_eq!(response["error"], Value::Null, "{response:#?}");
        assert_eq!(response["result"]["revision"], json!(before.revision + 1));
        let actual = checkpoint(fixture);
        assert_eq!(actual.0, *expected);
        assert_eq!(actual.1, before.revision + 1);
        let wire = read_edit_base(&fixture.app, ADMIN_B).await;
        assert_eq!(wire.owner, before.owner);
        assert_eq!(wire.revision, actual.1);
        assert_eq!(wire.config, actual.0);
        wire
    }

    #[tokio::test]
    async fn stale_save_preserves_newer_rule_then_fresh_reapply_and_current_admin_win() {
        let fixture = fixture();
        let initial = read_edit_base(&fixture.app, ADMIN_A).await;
        let cloned = fixture.controller.clone();
        let clone_app = app_for(&cloned);
        assert_eq!(
            read_edit_base(&clone_app, ADMIN_B).await,
            initial,
            "clones share edit identity"
        );
        let mut draft = initial.config.clone();
        draft.admins.push(NEW_ADMIN.to_string());
        let (_, rule_payload, newer_config) = mutations(&initial.config).remove(1);
        let b_save = authenticated_rpc(
            &fixture.app,
            ADMIN_B,
            "meta/access/rules/upsert",
            checked(&initial.owner, initial.revision, rule_payload),
        )
        .await;
        let newer = committed(&fixture, &b_save, &initial, &newer_config).await;
        assert_eq!(*cloned.snapshot().0, newer.config);
        assert_eq!(cloned.snapshot().1, newer.revision);
        let before_stale = checkpoint(&fixture);
        let stale = authenticated_rpc(
            &fixture.app,
            ADMIN_A,
            "meta/access/set",
            checked(&initial.owner, initial.revision, json!({"config": draft})),
        )
        .await;
        assert_eq!(stale["error"]["code"], json!(-32009), "{stale:#?}");
        assert_eq!(
            stale["error"]["data"],
            json!({
                "kind": "access_revision_conflict",
                "expected_revision": initial.revision,
                "actual_revision": newer.revision,
            })
        );
        safe_error(&stale, &fixture);
        assert_eq!(
            checkpoint(&fixture),
            before_stale,
            "conflict preserves exact disk/config/revision"
        );
        assert_eq!(read_edit_base(&fixture.app, ADMIN_B).await, newer);

        // Explicit review/reapply merges only A's admin edit with B's new rule.
        let mut reviewed = newer.config.clone();
        reviewed.admins = draft.admins;
        let fresh = authenticated_rpc(
            &fixture.app,
            ADMIN_A,
            "meta/access/set",
            checked(&newer.owner, newer.revision, json!({"config": reviewed})),
        )
        .await;
        let reapplied = committed(&fixture, &fresh, &newer, &reviewed).await;
        assert_eq!(reapplied.config.rules, newer.config.rules);

        let mut revoked = reapplied.config.clone();
        revoked.admins.retain(|subject| subject != ADMIN_A);
        let revoke = authenticated_rpc(
            &fixture.app,
            ADMIN_B,
            "meta/access/set",
            checked(
                &reapplied.owner,
                reapplied.revision,
                json!({"config": revoked}),
            ),
        )
        .await;
        let current = committed(&fixture, &revoke, &reapplied, &revoked).await;
        assert!(
            !fixture
                .controller
                .view_for_subject(Some(ADMIN_A))
                .can_administer()
        );
        let after_revoke = checkpoint(&fixture);
        // Known fresh identity is not permission; stale/wrong identities must
        // not disclose conflict details to the now-revoked administrator.
        for (owner, revision) in [
            (current.owner.as_str(), current.revision),
            (reapplied.owner.as_str(), reapplied.revision),
            ("different-owner", current.revision),
        ] {
            let denied = authenticated_rpc(
                &fixture.app,
                ADMIN_A,
                "meta/access/set",
                checked(owner, revision, json!({"config": reviewed})),
            )
            .await;
            assert_eq!(denied["error"]["code"], json!(-32030), "{denied:#?}");
            assert_eq!(denied["error"]["data"], json!({"kind": "access_denied"}));
            safe_error(&denied, &fixture);
            assert_eq!(checkpoint(&fixture), after_revoke);
        }
        let mut restored = current.config.clone();
        restored.admins.push(ADMIN_A.to_string());
        let healthy = authenticated_rpc(
            &fixture.app,
            ADMIN_B,
            "meta/access/set",
            checked(
                &current.owner,
                current.revision,
                json!({"config": restored}),
            ),
        )
        .await;
        committed(&fixture, &healthy, &current, &restored).await;
    }

    #[tokio::test]
    async fn replacement_owner_rejects_same_revision_token_then_accepts_fresh_read() {
        let mut fixture = fixture();
        let old = read_edit_base(&fixture.app, ADMIN_A).await;
        let disk_before = checkpoint(&fixture);
        // Load the same real file at the same route/logical runtime. Both
        // constructors start at revision zero; only the owner is replaced.
        let replacement = AccessController::load(fixture.dir.path().join("access.toml"))
            .expect("replacement real owner");
        fixture.app = app_for(&replacement);
        fixture.controller = replacement;
        let current = read_edit_base(&fixture.app, ADMIN_A).await;
        assert_eq!(current.revision, old.revision);
        assert_eq!(current.config, old.config);
        assert_ne!(
            current.owner, old.owner,
            "revision reuse must not reuse owner identity"
        );
        let mut draft = current.config.clone();
        draft.admins.push(NEW_ADMIN.to_string());
        let stale = authenticated_rpc(
            &fixture.app,
            ADMIN_A,
            "meta/access/set",
            checked(&old.owner, old.revision, json!({"config": draft})),
        )
        .await;
        assert_eq!(stale["error"]["code"], json!(-32009), "{stale:#?}");
        assert_eq!(
            stale["error"]["data"],
            json!({"kind": "access_owner_changed"})
        );
        safe_error(&stale, &fixture);
        assert_eq!(checkpoint(&fixture), disk_before);
        assert_eq!(read_edit_base(&fixture.app, ADMIN_B).await, current);
        let fresh = authenticated_rpc(
            &fixture.app,
            ADMIN_A,
            "meta/access/set",
            checked(&current.owner, current.revision, json!({"config": draft})),
        )
        .await;
        committed(&fixture, &fresh, &current, &draft).await;
    }

    #[tokio::test]
    async fn all_six_mutations_reject_malformed_or_mixed_envelopes_without_fallback() {
        let seed = fixture();
        let cases = mutations(&seed.controller.snapshot().0);
        for (method, payload, expected) in cases {
            let fixture = fixture();
            let base = read_edit_base(&fixture.app, ADMIN_A).await;
            let initial = checkpoint(&fixture);
            let valid = checked(&base.owner, base.revision, payload.clone());
            let mut missing_owner = valid.clone();
            let _ = missing_owner["checked_v1"]
                .as_object_mut()
                .expect("object")
                .remove("owner_instance");
            let mut missing_revision = valid.clone();
            let _ = missing_revision["checked_v1"]
                .as_object_mut()
                .expect("object")
                .remove("expected_revision");
            let mut null_revision = valid.clone();
            null_revision["checked_v1"]["expected_revision"] = Value::Null;
            let mut negative_revision = valid.clone();
            negative_revision["checked_v1"]["expected_revision"] = json!(-1);
            let mut overflow_revision = valid.clone();
            overflow_revision["checked_v1"]["expected_revision"] =
                serde_json::from_str("18446744073709551616").expect("valid JSON exceeding u64");
            let mut mixed_valid = payload.clone();
            mixed_valid["checked_v1"] = valid["checked_v1"].clone();
            let mut mixed_null = payload.clone();
            mixed_null["checked_v1"] = Value::Null;
            let mut mixed_unknown = payload.clone();
            mixed_unknown["checked_v2"] = valid["checked_v1"].clone();
            for (case, params) in [
                ("null envelope", json!({"checked_v1": null})),
                ("missing owner", missing_owner),
                ("missing revision", missing_revision),
                ("null revision", null_revision),
                ("negative revision", negative_revision),
                ("overflow revision", overflow_revision),
                (
                    "missing write payload",
                    checked(&base.owner, base.revision, json!({})),
                ),
                (
                    "unknown version",
                    json!({"checked_v2": valid["checked_v1"]}),
                ),
                ("mixed valid envelope", mixed_valid),
                ("mixed null envelope", mixed_null),
                ("unknown version with legacy payload", mixed_unknown),
            ] {
                let response = authenticated_rpc(&fixture.app, ADMIN_A, method, params).await;
                assert_eq!(
                    response["error"]["code"],
                    json!(-32602),
                    "{method}/{case}: {response:#?}"
                );
                safe_error(&response, &fixture);
                assert_eq!(
                    checkpoint(&fixture),
                    initial,
                    "{method}/{case}: no fallback/persist/revision"
                );
            }
            assert_eq!(read_edit_base(&fixture.app, ADMIN_B).await, base);
            let healthy = authenticated_rpc(&fixture.app, ADMIN_A, method, valid).await;
            committed(&fixture, &healthy, &base, &expected).await;
            assert_ne!(
                checkpoint(&fixture).2,
                initial.2,
                "{method}: real legal edit persisted"
            );
        }
    }

    /// An invalid save says what is wrong with it: `invalid_access_config`
    /// carries `reason`, a stable token, and `detail`, the text that names
    /// the rule, action, group or approver at fault, on the checked write of
    /// each method that can leave the configuration invalid (`set`,
    /// `rules/upsert`, `rules/delete` and `groups/delete`). The code and the
    /// fixed message stay, nothing is written, and the refusal names nothing
    /// private.
    #[tokio::test]
    async fn invalid_saves_name_their_reason() {
        fn strings(values: &[&str]) -> Vec<String> {
            values.iter().map(ToString::to_string).collect()
        }
        /// A `meta/access/set` payload: `base` with `edit` applied.
        fn edited(
            base: &AccessControlConfig,
            edit: impl FnOnce(&mut AccessControlConfig),
        ) -> Value {
            let mut config = base.clone();
            edit(&mut config);
            json!({ "config": config })
        }
        fn approver(subjects: &[&str], groups: &[&str]) -> meerkat_meta::AccessApprover {
            meerkat_meta::AccessApprover {
                subjects: strings(subjects),
                groups: strings(groups),
                ..meerkat_meta::AccessApprover::default()
            }
        }
        /// A `meta/access/rules/upsert` payload.
        fn rule(id: &str, groups: &[&str], actions: &[&str]) -> Value {
            let rule = AccessRule {
                id: id.to_string(),
                groups: strings(groups),
                actions: strings(actions),
                ..AccessRule::default()
            };
            json!({ "rule": rule })
        }

        let fixture = fixture();
        // A rule that names the ops group, so deleting the group leaves the
        // configuration invalid.
        fixture
            .controller
            .upsert_rule(AccessRule {
                id: "ops-senders".to_string(),
                groups: strings(&["ops"]),
                actions: strings(&["agent.send"]),
                ..AccessRule::default()
            })
            .expect("a rule that names the ops group");
        let base = read_edit_base(&fixture.app, ADMIN_A).await;
        let initial = checkpoint(&fixture);
        let cases = [
            (
                "meta/access/set",
                edited(&base.config, |config| config.admins.clear()),
                "enabled_without_admins",
                "access control cannot be enabled without at least one admin subject",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config.rules.push(AccessRule {
                        actions: strings(&["agent.send"]),
                        ..AccessRule::default()
                    });
                }),
                "empty_rule_id",
                "access rule id must not be empty",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config.rules.push(config.rules[0].clone());
                }),
                "duplicate_rule_id",
                "duplicate access rule id: existing-rule",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config
                        .approvers
                        .insert(String::new(), approver(&["ops-lead"], &[]));
                }),
                "empty_approver_id",
                "approver id must not be empty",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config
                        .approvers
                        .insert(" ops-lead".to_string(), approver(&["ops-lead"], &[]));
                }),
                "padded_approver_id",
                "approver \" ops-lead\": id must not have leading or trailing whitespace",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config
                        .approvers
                        .insert("role:release".to_string(), approver(&[], &[]));
                }),
                "approver_without_holders",
                "approver role:release: at least one subject or group must hold it",
            ),
            (
                "meta/access/set",
                edited(&base.config, |config| {
                    config
                        .approvers
                        .insert("role:release".to_string(), approver(&[], &["release-team"]));
                }),
                "unknown_approver_group",
                "approver role:release: unknown group \"release-team\"",
            ),
            (
                "meta/access/rules/upsert",
                rule("idle", &[], &[]),
                "empty_actions",
                "access rule idle: actions must not be empty",
            ),
            (
                "meta/access/rules/upsert",
                rule("fly", &[], &["agent.fly"]),
                "unknown_action",
                "access rule fly: unknown action \"agent.fly\"",
            ),
            (
                "meta/access/rules/upsert",
                rule("ghost-readers", &["ghosts"], &["agent.send"]),
                "unknown_group",
                "access rule ghost-readers: unknown group \"ghosts\"",
            ),
            (
                "meta/access/rules/delete",
                json!({ "id": "missing-rule" }),
                "unknown_rule",
                "unknown access rule id: missing-rule",
            ),
            (
                "meta/access/groups/delete",
                json!({ "name": "ops" }),
                "unknown_group",
                "access rule ops-senders: unknown group \"ops\"",
            ),
        ];
        for (method, payload, reason, detail) in cases {
            let params = checked(&base.owner, base.revision, payload);
            let response = authenticated_rpc(&fixture.app, ADMIN_A, method, params).await;
            assert_eq!(
                response["error"]["code"],
                json!(-32602),
                "{method}: {response:#?}"
            );
            assert_eq!(
                response["error"]["message"],
                json!("Invalid access configuration."),
                "{method}: {response:#?}"
            );
            assert_eq!(
                response["error"]["data"],
                json!({
                    "kind": "invalid_access_config",
                    "reason": reason,
                    "detail": detail,
                }),
                "{method}: {response:#?}"
            );
            safe_error(&response, &fixture);
            assert_eq!(
                checkpoint(&fixture),
                initial,
                "{method}: nothing is written"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_same_revision_commits_one_distinct_write_and_one_conflict() {
        let fixture = fixture();
        let cloned_owner = fixture.controller.clone();
        let second_app = app_for(&cloned_owner);
        let initial = read_edit_base(&fixture.app, ADMIN_A).await;
        assert_eq!(read_edit_base(&second_app, ADMIN_B).await, initial);
        let before = checkpoint(&fixture);
        assert_eq!(before.0, initial.config);
        assert_eq!(before.1, initial.revision);

        let mut a_config = initial.config.clone();
        let _ = a_config.groups.insert(
            "concurrent-a".to_string(),
            AccessGroup {
                members: vec![ADMIN_A.to_string()],
                ..AccessGroup::default()
            },
        );
        let mut b_config = initial.config.clone();
        let _ = b_config.groups.insert(
            "concurrent-b".to_string(),
            AccessGroup {
                members: vec![ADMIN_B.to_string()],
                ..AccessGroup::default()
            },
        );
        assert_ne!(a_config, b_config);
        assert_ne!(a_config, initial.config);
        assert_ne!(b_config, initial.config);
        let a_payload = checked(
            &initial.owner,
            initial.revision,
            json!({"config": a_config}),
        );
        let b_payload = checked(
            &initial.owner,
            initial.revision,
            json!({"config": b_config}),
        );

        // Both real HTTP calls share one owner and the same read precondition.
        // This start barrier does not claim an internal mutex-waiter schedule.
        let start = Arc::new(tokio::sync::Barrier::new(3));
        let (ready_tx, mut ready_rx) = tokio::sync::mpsc::channel(2);
        let mut tasks = tokio::task::JoinSet::new();
        for (label, app, subject, payload) in [
            ("a", fixture.app.clone(), ADMIN_A, a_payload),
            ("b", second_app.clone(), ADMIN_B, b_payload),
        ] {
            let start = Arc::clone(&start);
            let ready_tx = ready_tx.clone();
            tasks.spawn(async move {
                ready_tx
                    .send(label)
                    .await
                    .expect("parent owns readiness receiver");
                start.wait().await;
                let response = authenticated_rpc(&app, subject, "meta/access/set", payload).await;
                (label, response)
            });
        }
        drop(ready_tx);
        let run = tokio::time::timeout(Duration::from_secs(10), async {
            let ready = [ready_rx.recv().await, ready_rx.recv().await];
            let before_release = checkpoint(&fixture);
            start.wait().await;
            let mut joined = Vec::new();
            while let Some(result) = tasks.join_next().await {
                joined.push(result);
            }
            (ready, before_release, joined)
        })
        .await;
        // Always cancel/drain owned tasks before inspecting semantic results.
        // JoinSet also aborts its tasks if an earlier fixture assertion panics.
        tasks.abort_all();
        let drained = tokio::time::timeout(Duration::from_secs(2), async {
            while tasks.join_next().await.is_some() {}
        })
        .await;
        assert!(drained.is_ok(), "owned request tasks must quiesce");
        let (mut ready, before_release, joined) = run.expect("bounded concurrent saves");
        ready.sort();
        assert_eq!(ready, [Some("a"), Some("b")]);
        assert_eq!(
            before_release, before,
            "neither request enters before release"
        );
        assert_eq!(joined.len(), 2);
        let outcomes: Vec<_> = joined
            .into_iter()
            .map(|result| result.expect("request task must not panic"))
            .collect();
        let mut labels: Vec<_> = outcomes.iter().map(|(label, _)| *label).collect();
        labels.sort_unstable();
        assert_eq!(labels, vec!["a", "b"]);
        let successes: Vec<_> = outcomes
            .iter()
            .filter(|(_, response)| response["error"].is_null())
            .collect();
        let conflicts: Vec<_> = outcomes
            .iter()
            .filter(|(_, response)| response["error"]["code"] == json!(-32009))
            .collect();
        assert_eq!(
            successes.len(),
            1,
            "exactly one accepted write: {outcomes:#?}"
        );
        assert_eq!(conflicts.len(), 1, "exactly one stale write: {outcomes:#?}");
        let (winner, success) = successes[0];
        let (loser, conflict) = conflicts[0];
        assert_ne!(winner, loser);
        assert_eq!(
            conflict["error"]["data"],
            json!({
                "kind": "access_revision_conflict",
                "expected_revision": initial.revision,
                "actual_revision": initial.revision + 1,
            })
        );
        safe_error(conflict, &fixture);
        let (expected, rejected) = if *winner == "a" {
            (&a_config, &b_config)
        } else {
            (&b_config, &a_config)
        };
        let final_edit = committed(&fixture, success, &initial, expected).await;
        let after = checkpoint(&fixture);
        assert_eq!(after.1, initial.revision + 1, "one owner commit, not two");
        assert_eq!(after.0, *expected);
        assert_ne!(
            after.0, *rejected,
            "losing whole-config write is not published"
        );
        assert_eq!(*cloned_owner.snapshot().0, after.0);
        assert_eq!(cloned_owner.snapshot().1, after.1);
        let header = "# Meta access control. Managed by the console Access panel;\n# hand edits are preserved until the next console save.\n\n";
        let expected_bytes = format!(
            "{header}{}",
            toml::to_string_pretty(expected).expect("winning typed configuration serializes")
        )
        .into_bytes();
        assert_eq!(
            after.2, expected_bytes,
            "exact winning configuration is persisted"
        );
        assert_ne!(after.2, before.2);
        assert_eq!(read_edit_base(&fixture.app, ADMIN_A).await, final_edit);
        assert_eq!(read_edit_base(&second_app, ADMIN_B).await, final_edit);
        assert_eq!(
            checkpoint(&fixture),
            after,
            "readback causes no further mutation"
        );
    }
}

/// Open streams follow the access policy the owner commits while they run:
/// each frame is decided under the policy committed before it is sent, not
/// the one the stream opened with.
mod streams_follow_the_committed_policy {
    use super::*;
    use meerkat_meta::{ConsoleFrame, ConsoleIdentityRecord};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Bounds a broken run; a passing run reads each frame as it arrives.
    /// Timeline frames of turns started on the runtime directly arrive with
    /// the console's periodic session-history discovery, seconds apart.
    const DEADLINE: Duration = Duration::from_secs(30);
    /// How long a stream is watched for a frame it must not send.
    const QUIET: Duration = Duration::from_millis(500);
    /// The development issuer the admin's signed tokens verify against.
    const ISSUER: &str = "https://trusted.meta.localhost";
    const ROOT: &str = "root@example.test";

    /// Everyone may observe the mob and view and message every agent.
    fn open_policy() -> AccessController {
        AccessController::new(AccessControlConfig {
            enabled: true,
            admins: vec![ROOT.to_string()],
            rules: vec![
                AccessRule {
                    id: "everyone-observes".to_string(),
                    actions: vec!["mob.observe".to_string()],
                    ..AccessRule::default()
                },
                AccessRule {
                    id: "everyone-views-and-sends".to_string(),
                    actions: vec!["agent.view".to_string(), "agent.send".to_string()],
                    agents: vec!["*".to_string()],
                    ..AccessRule::default()
                },
            ],
            ..AccessControlConfig::default()
        })
        .expect("controller")
    }

    async fn fixture() -> (
        tempfile::TempDir,
        UnifiedRuntime,
        AccessController,
        axum::Router,
    ) {
        fixture_with(open_policy(), None).await
    }

    /// The fixture under `controller`, with `policy` as the console policy
    /// instead of the reference app's own.
    async fn fixture_with(
        controller: AccessController,
        policy: Option<Arc<dyn ConsoleVisibilityPolicy>>,
    ) -> (
        tempfile::TempDir,
        UnifiedRuntime,
        AccessController,
        axum::Router,
    ) {
        let (temp_dir, mut runtime) = build_access_runtime_fixture().await;
        runtime.set_access_controller(controller.clone());
        let mut decisions = decision_state(false);
        decisions.trusted_oidc.discovery_json = json!({
            "issuer": ISSUER,
            "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
        })
        .to_string();
        let app = match policy {
            Some(policy) => {
                runtime.build_reference_app_router_with_console_visibility_policy(decisions, policy)
            }
            None => runtime.build_reference_app_router(decisions),
        };
        (temp_dir, runtime, controller, app)
    }

    /// Commit a deny of `agent.view` on `identity` for everyone but the
    /// admins.
    fn commit_view_deny(controller: &AccessController, identity: &str) {
        let before = controller.snapshot().1;
        let revision = controller
            .upsert_rule(AccessRule {
                id: format!("deny-view-{identity}"),
                effect: meerkat_meta::AccessEffect::Deny,
                actions: vec!["agent.view".to_string()],
                agents: vec![identity.to_string()],
                ..AccessRule::default()
            })
            .expect("commit the deny");
        assert_eq!(revision, before + 1);
        assert!(!controller.view_for_subject(None).can_view_agent(identity));
    }

    /// The rule that hides members labelled `org=secret` from everyone but
    /// the admins.
    fn secret_label_deny() -> AccessRule {
        AccessRule {
            id: "deny-secret-label".to_string(),
            effect: meerkat_meta::AccessEffect::Deny,
            actions: vec!["agent.view".to_string()],
            match_labels: BTreeMap::from([("org".to_string(), "secret".to_string())]),
            ..AccessRule::default()
        }
    }

    async fn spawn_secret_member(runtime: &UnifiedRuntime, identity: &str) {
        let mut spec = SpawnMemberSpec::from_wire(
            "lead".to_string(),
            identity.to_string(),
            Some(format!("You are {identity}.").into()),
            None,
            None,
        );
        spec.labels = Some(BTreeMap::from([("org".to_string(), "secret".to_string())]));
        runtime.spawn(spec).await.expect("spawn labelled member");
    }

    tokio::task_local! {
        /// Set while a test reads the caller's stream. The stream does its
        /// work inside those reads, so this marks the stream's own calls
        /// into the console policy.
        static READING_CALLER: ();
    }

    /// A console policy that, once armed, commits a deny of `agent.view` on
    /// `target` the first time the caller's stream asks it about that
    /// member: inside the stream's own processing of the member's frame or
    /// event, after the stream took its view of the access policy and
    /// before it decides.
    struct DenyWhileProcessing {
        controller: AccessController,
        target: String,
        armed: AtomicBool,
        committed: AtomicBool,
    }

    impl DenyWhileProcessing {
        fn new(controller: &AccessController, target: &str) -> Arc<Self> {
            Arc::new(Self {
                controller: controller.clone(),
                target: target.to_string(),
                armed: AtomicBool::new(false),
                committed: AtomicBool::new(false),
            })
        }

        fn arm(&self) {
            self.armed.store(true, Ordering::SeqCst);
        }

        fn committed(&self) -> bool {
            self.committed.load(Ordering::SeqCst)
        }

        fn asked_about(&self, identity: &str) {
            if identity == self.target
                && self.armed.load(Ordering::SeqCst)
                && READING_CALLER.try_with(|()| ()).is_ok()
                && !self.committed.swap(true, Ordering::SeqCst)
            {
                commit_view_deny(&self.controller, &self.target);
            }
        }
    }

    impl ConsoleVisibilityPolicy for DenyWhileProcessing {
        fn member_visible(&self, member: &ConsoleMember) -> bool {
            self.asked_about(&member.agent_identity);
            true
        }

        fn identity_visible(&self, record: &ConsoleIdentityRecord) -> bool {
            self.asked_about(&record.identity);
            true
        }

        fn frame_visible(&self, frame: &ConsoleFrame) -> bool {
            self.asked_about(&frame.identity);
            true
        }
    }

    fn bearer(subject: &str) -> String {
        let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
        jwt_header.kid = Some("kid-current".to_string());
        let token = jsonwebtoken::encode(
            &jwt_header,
            &json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
                "exp": chrono::Utc::now().timestamp() + 300,
            }),
            &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
        )
        .expect("signed fixture token");
        format!("Bearer {token}")
    }

    /// A console send by the admin, so the frames it makes exist whatever
    /// the anonymous caller may see.
    async fn admin_send(app: &axum::Router, identity: &str, content: &str) {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": "test",
            "method": "meta/console/send",
            "params": {
                "identity": identity,
                "content": content,
                "origin": "test",
                "idempotency_key": content,
            },
        });
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/console/rpc")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, bearer(ROOT))
                    .body(Body::from(payload.to_string()))
                    .expect("send request"),
            )
            .await
            .expect("send response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("send body");
        let sent: Value = serde_json::from_slice(&body).expect("send json");
        assert_eq!(sent["error"], Value::Null, "send to {identity}: {sent:#?}");
    }

    /// One turn of `identity`, started on the runtime directly, after which
    /// the member has emitted at least one event.
    async fn member_turn(runtime: &UnifiedRuntime, identity: &str, content: &str) {
        let member_id = MeerkatId::from(identity);
        let mut emitted = runtime
            .mob_handle()
            .subscribe_agent_events(&member_id)
            .await
            .expect("member event witness");
        runtime
            .mob_handle()
            .member(&member_id)
            .await
            .expect("member handle")
            .send(content, HandlingMode::Queue)
            .await
            .expect("member turn");
        tokio::time::timeout(DEADLINE, emitted.next())
            .await
            .expect("the member emits an event")
            .expect("the witness stream stays open");
    }

    async fn spawn_member(runtime: &UnifiedRuntime, identity: &str) {
        runtime
            .spawn(SpawnMemberSpec::from_wire(
                "lead".to_string(),
                identity.to_string(),
                Some(format!("You are {identity}.").into()),
                None,
                None,
            ))
            .await
            .expect("spawn member");
    }

    #[derive(Debug)]
    struct SseEvent {
        name: String,
        data: String,
    }

    impl SseEvent {
        fn json(&self) -> Value {
            serde_json::from_str(&self.data).expect("SSE data JSON")
        }

        /// The agent a timeline frame belongs to.
        fn frame_identity(&self) -> Option<String> {
            matches!(self.name.as_str(), "console_frame" | "frame_updated")
                .then(|| {
                    self.json()["frame"]["identity"]
                        .as_str()
                        .map(str::to_string)
                })
                .flatten()
        }

        /// The member a merged mob event came from, as its public alias.
        fn mob_event_source(&self) -> Option<String> {
            self.json()["source"]
                .as_str()
                .and_then(|source| source.split(':').next())
                .map(str::to_string)
        }

        /// The agent a structural event is attributed to.
        fn structural_identity(&self) -> Option<String> {
            self.json()["agent_identity"].as_str().map(str::to_string)
        }
    }

    enum Next {
        Event(SseEvent),
        Ended,
        Quiet,
    }

    /// Reads one SSE response body event by event.
    struct SseReader {
        uri: String,
        body: axum::body::BodyDataStream,
        buffered: String,
    }

    impl SseReader {
        async fn open(app: &axum::Router, uri: &str, subject: Option<&str>) -> Self {
            Self::open_with(app, uri, subject.map(bearer).as_deref()).await
        }

        /// [`Self::open`] with this `Authorization` header value, or none.
        async fn open_with(app: &axum::Router, uri: &str, authorization: Option<&str>) -> Self {
            let mut request = Request::builder().method("GET").uri(uri);
            if let Some(authorization) = authorization {
                request = request.header(header::AUTHORIZATION, authorization);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::empty()).expect("stream request"))
                .await
                .expect("stream response");
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            Self {
                uri: uri.to_string(),
                body: response.into_body().into_data_stream(),
                buffered: String::new(),
            }
        }

        /// The next event carrying data, skipping keep-alive comments.
        async fn next(&mut self, wait: Duration) -> Next {
            let deadline = tokio::time::Instant::now() + wait;
            loop {
                while let Some(end) = self.buffered.find("\n\n") {
                    let raw: String = self.buffered.drain(..end + 2).collect();
                    let mut name = "message".to_string();
                    let mut data = Vec::new();
                    for line in raw.lines() {
                        if let Some(value) = line.strip_prefix("event:") {
                            name = value.trim().to_string();
                        } else if let Some(value) = line.strip_prefix("data:") {
                            data.push(value.strip_prefix(' ').unwrap_or(value).to_string());
                        }
                    }
                    if !data.is_empty() {
                        return Next::Event(SseEvent {
                            name,
                            data: data.join("\n"),
                        });
                    }
                }
                match tokio::time::timeout_at(deadline, self.body.next()).await {
                    Err(_) => return Next::Quiet,
                    Ok(None) => return Next::Ended,
                    Ok(Some(chunk)) => self
                        .buffered
                        .push_str(&String::from_utf8_lossy(&chunk.expect("SSE chunk"))),
                }
            }
        }

        /// Every event up to and including the first `found` matches.
        async fn until(&mut self, what: &str, found: impl Fn(&SseEvent) -> bool) -> Vec<SseEvent> {
            let deadline = tokio::time::Instant::now() + DEADLINE;
            let mut read = Vec::new();
            loop {
                let wait = deadline.saturating_duration_since(tokio::time::Instant::now());
                match self.next(wait).await {
                    Next::Event(event) => {
                        let done = found(&event);
                        read.push(event);
                        if done {
                            return read;
                        }
                    }
                    Next::Ended => panic!("{} ended before {what}: {read:#?}", self.uri),
                    Next::Quiet => panic!("{} sent no {what}: {read:#?}", self.uri),
                }
            }
        }

        /// Every event sent within [`QUIET`], or before the stream ended.
        async fn quiet_window(&mut self) -> Vec<SseEvent> {
            let deadline = tokio::time::Instant::now() + QUIET;
            let mut read = Vec::new();
            loop {
                let wait = deadline.saturating_duration_since(tokio::time::Instant::now());
                match self.next(wait).await {
                    Next::Event(event) => read.push(event),
                    Next::Ended | Next::Quiet => return read,
                }
            }
        }

        /// Every event sent before the stream ended.
        async fn until_end(&mut self) -> Vec<SseEvent> {
            let deadline = tokio::time::Instant::now() + DEADLINE;
            let mut read = Vec::new();
            loop {
                let wait = deadline.saturating_duration_since(tokio::time::Instant::now());
                match self.next(wait).await {
                    Next::Event(event) => read.push(event),
                    Next::Ended => return read,
                    Next::Quiet => panic!("{} did not end: {read:#?}", self.uri),
                }
            }
        }
    }

    fn frame_with(identity: &str, content: &str) -> impl Fn(&SseEvent) -> bool {
        let identity = identity.to_string();
        let content = content.to_string();
        move |event| {
            event.frame_identity().as_deref() == Some(identity.as_str())
                && event.data.contains(&content)
        }
    }

    fn sent_for<'a>(
        events: &'a [SseEvent],
        identity: &str,
        attribution: impl Fn(&SseEvent) -> Option<String>,
    ) -> Vec<&'a str> {
        events
            .iter()
            .filter(|event| attribution(event).as_deref() == Some(identity))
            .map(|event| event.data.as_str())
            .collect()
    }

    #[tokio::test]
    async fn timeline_stream_decides_each_frame_under_the_committed_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        let mut witness = SseReader::open(&app, "/console/timeline/stream", Some(ROOT)).await;

        admin_send(&app, "router", "router-before-change").await;
        caller
            .until(
                "router's frame before the change",
                frame_with("router", "router-before-change"),
            )
            .await;
        witness
            .until(
                "router's frame before the change",
                frame_with("router", "router-before-change"),
            )
            .await;

        commit_view_deny(&controller, "router");
        admin_send(&app, "router", "router-after-change").await;
        admin_send(&app, "delivery", "delivery-after-change").await;
        witness
            .until(
                "router's frame after the change",
                frame_with("router", "router-after-change"),
            )
            .await;

        let mut read = caller
            .until(
                "delivery's frame after the change",
                frame_with("delivery", "delivery-after-change"),
            )
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "router", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "router frames sent after the committed deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// The Console reads its Access view again on the owner's access
    /// revision, not on activity: the timeline stream names the revision as
    /// it goes live and again after each committed change, once per commit.
    /// A refused edit and an activity frame name nothing.
    #[tokio::test]
    async fn timeline_stream_names_each_committed_access_revision() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let start = controller.snapshot().1;
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        let access_changed = |event: &SseEvent| event.name == "access_changed";
        let read = caller.until("live access revision", access_changed).await;
        assert_eq!(
            read.last().map(SseEvent::json),
            Some(json!({"type": "access_changed", "revision": start}))
        );

        commit_view_deny(&controller, "router");
        let read = caller
            .until("access revision after the commit", access_changed)
            .await;
        assert_eq!(
            read.last().map(SseEvent::json),
            Some(json!({"type": "access_changed", "revision": start + 1}))
        );

        assert!(
            controller.delete_rule("missing").is_err(),
            "a refused edit commits nothing"
        );
        admin_send(&app, "delivery", "activity-after-the-change").await;
        let mut read = caller
            .until(
                "delivery's frame after the change",
                frame_with("delivery", "activity-after-the-change"),
            )
            .await;
        read.extend(caller.quiet_window().await);
        let named: Vec<Value> = read
            .iter()
            .filter(|event| access_changed(event))
            .map(SseEvent::json)
            .collect();
        assert!(
            named.is_empty(),
            "a refused edit or activity named an access revision: {named:#?}"
        );

        controller
            .upsert_rule(secret_label_deny())
            .expect("commit the label deny");
        let read = caller
            .until("access revision after the next commit", access_changed)
            .await;
        assert_eq!(
            read.last().map(SseEvent::json),
            Some(json!({"type": "access_changed", "revision": start + 2}))
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// A label rule committed while the stream is open judges a member that
    /// joined after the stream opened by that member's own labels.
    #[tokio::test]
    async fn timeline_stream_reads_the_labels_of_members_that_joined_while_it_was_open() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        let mut witness = SseReader::open(&app, "/console/timeline/stream", Some(ROOT)).await;

        // Joins after the stream opened, and nothing reads the roster again
        // before the rule below is committed.
        spawn_secret_member(&runtime, "late-secret").await;
        let before = controller.snapshot().1;
        let revision = controller
            .upsert_rule(secret_label_deny())
            .expect("commit the label deny");
        assert_eq!(revision, before + 1);

        // Turns started on the runtime directly, so no request path reads
        // the roster for the stream.
        member_turn(&runtime, "late-secret", "late-secret-after-change").await;
        witness
            .until("late-secret's frame after the change", |event| {
                event.frame_identity().as_deref() == Some("late-secret")
            })
            .await;
        member_turn(&runtime, "delivery", "delivery-after-change").await;
        witness
            .until("delivery's frame after the change", |event| {
                event.frame_identity().as_deref() == Some("delivery")
            })
            .await;

        let mut read = caller
            .until("delivery's frame after the change", |event| {
                event.frame_identity().as_deref() == Some("delivery")
            })
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "late-secret", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "late-secret frames sent after the committed label deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn identity_stream_decides_each_frame_under_the_committed_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let uri = "/console/identity/router/stream";
        let mut caller = SseReader::open(&app, uri, None).await;
        let mut witness = SseReader::open(&app, uri, Some(ROOT)).await;

        admin_send(&app, "router", "router-before-change").await;
        caller
            .until(
                "router's frame before the change",
                frame_with("router", "router-before-change"),
            )
            .await;
        witness
            .until(
                "router's frame before the change",
                frame_with("router", "router-before-change"),
            )
            .await;

        commit_view_deny(&controller, "router");
        admin_send(&app, "router", "router-after-change").await;
        // Both streams read one broadcast, so the frame the witness was sent
        // is waiting on the caller's stream too.
        witness
            .until(
                "router's frame after the change",
                frame_with("router", "router-after-change"),
            )
            .await;

        let read = caller.quiet_window().await;
        let sent = sent_for(&read, "router", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "router frames sent after the committed deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn agent_event_stream_ends_when_the_committed_policy_hides_its_agent() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut caller = SseReader::open(&app, "/agents/router/events", None).await;

        member_turn(&runtime, "router", "router-before-change").await;
        caller
            .until("router's event before the change", |_| true)
            .await;

        // The change alone ends the stream: it does not wait for the next
        // event to notice.
        commit_view_deny(&controller, "router");
        let sent = caller.until_end().await;
        assert!(
            sent.is_empty(),
            "router events sent after the committed deny: {sent:#?}"
        );
        // A reconnect is decided under the committed policy as well.
        assert_eq!(
            get_status(&app, "/agents/router/events").await,
            StatusCode::FORBIDDEN
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn mob_event_stream_decides_each_event_under_the_committed_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut caller = SseReader::open(&app, "/mob/events", None).await;

        member_turn(&runtime, "router", "router-before-change").await;
        caller
            .until("router's event before the change", |event| {
                event.mob_event_source().as_deref() == Some("router")
            })
            .await;

        commit_view_deny(&controller, "router");
        member_turn(&runtime, "router", "router-after-change").await;
        member_turn(&runtime, "delivery", "delivery-after-change").await;
        let mut read = caller
            .until("delivery's event after the change", |event| {
                event.mob_event_source().as_deref() == Some("delivery")
            })
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "router", SseEvent::mob_event_source);
        assert!(
            sent.is_empty(),
            "router events sent after the committed deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// Withdraw `mob.observe` from everyone but the admins.
    fn commit_observe_withdrawal(controller: &AccessController) {
        let before = controller.snapshot().1;
        let revision = controller
            .delete_rule("everyone-observes")
            .expect("commit the withdrawal");
        assert_eq!(revision, before + 1);
        assert!(!controller.view_for_subject(None).allows("mob.observe"));
    }

    #[tokio::test]
    async fn mob_event_stream_ends_when_the_committed_policy_withdraws_mob_observe() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut caller = SseReader::open(&app, "/mob/events", None).await;
        member_turn(&runtime, "router", "router-before-change").await;
        caller.until("an event before the change", |_| true).await;

        commit_observe_withdrawal(&controller);
        let sent = caller.until_end().await;
        assert!(
            sent.is_empty(),
            "events sent after the committed withdrawal: {sent:#?}"
        );
        assert_eq!(get_status(&app, "/mob/events").await, StatusCode::FORBIDDEN);
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn structural_event_stream_ends_when_the_committed_policy_withdraws_mob_observe() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let events_view = runtime.mob_handle().events();
        let after_seq = events_view.latest_cursor().await.expect("cursor");
        let uri = format!("/meta/mob_events/stream?after_seq={after_seq}");
        let mut caller = SseReader::open(&app, &uri, None).await;
        spawn_member(&runtime, "policy-a").await;
        caller
            .until("policy-a's spawn before the change", |event| {
                event.structural_identity().as_deref() == Some("policy-a")
            })
            .await;

        commit_observe_withdrawal(&controller);
        let sent = caller.until_end().await;
        assert!(
            sent.is_empty(),
            "events sent after the committed withdrawal: {sent:#?}"
        );
        assert_eq!(get_status(&app, &uri).await, StatusCode::FORBIDDEN);
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn structural_event_stream_decides_each_event_under_the_committed_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let events_view = runtime.mob_handle().events();
        let after_seq = events_view.latest_cursor().await.expect("cursor");
        let mut caller = SseReader::open(
            &app,
            &format!("/meta/mob_events/stream?after_seq={after_seq}"),
            None,
        )
        .await;

        spawn_member(&runtime, "policy-a").await;
        caller
            .until("policy-a's spawn before the change", |event| {
                event.structural_identity().as_deref() == Some("policy-a")
            })
            .await;

        commit_view_deny(&controller, "policy-x");
        let before_x = events_view.latest_cursor().await.expect("cursor");
        spawn_member(&runtime, "policy-x").await;
        let x_spawned = events_view
            .poll_strict(before_x, 128)
            .await
            .expect("events after the change")
            .into_iter()
            .any(|event| {
                matches!(
                    event.kind,
                    MobEventKind::MemberSpawned(spawned)
                        if spawned.agent_identity.as_str() == "policy-x"
                )
            });
        assert!(x_spawned, "policy-x's spawn is in the mob's event log");
        spawn_member(&runtime, "policy-y").await;

        let mut read = caller
            .until("policy-y's spawn after the change", |event| {
                event.structural_identity().as_deref() == Some("policy-y")
            })
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "policy-x", SseEvent::structural_identity);
        assert!(
            sent.is_empty(),
            "policy-x events sent after the committed deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// A member that joins while the stream is open is judged by its own
    /// labels under a rule already in force, though no change to the
    /// configuration makes the stream read the roster again.
    #[tokio::test]
    async fn timeline_stream_reads_the_labels_of_members_that_join_under_an_unchanged_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let before = controller.snapshot().1;
        let revision = controller
            .upsert_rule(secret_label_deny())
            .expect("commit the label deny");
        assert_eq!(revision, before + 1);
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        let mut witness = SseReader::open(&app, "/console/timeline/stream", Some(ROOT)).await;

        spawn_secret_member(&runtime, "late-secret").await;
        // Turns started on the runtime directly, so no request path reads
        // the roster for the stream.
        member_turn(&runtime, "late-secret", "late-secret-turn").await;
        witness
            .until("late-secret's frame", |event| {
                event.frame_identity().as_deref() == Some("late-secret")
            })
            .await;
        member_turn(&runtime, "delivery", "delivery-turn").await;
        witness
            .until("delivery's frame", |event| {
                event.frame_identity().as_deref() == Some("delivery")
            })
            .await;

        let mut read = caller
            .until("delivery's frame", |event| {
                event.frame_identity().as_deref() == Some("delivery")
            })
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "late-secret", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "late-secret frames sent under the label deny: {sent:#?}"
        );
        assert_eq!(
            controller.snapshot().1,
            revision,
            "the configuration did not change while the stream was open"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// One identity-scoped page of `meta/console/query_timeline` for
    /// `subject` (the open console's anonymous caller when `None`).
    async fn rpc_timeline_page(app: &axum::Router, subject: Option<&str>, identity: &str) -> Value {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": "timeline",
            "method": "meta/console/query_timeline",
            "params": { "mode": "recent", "limit": 200, "identity": identity },
        });
        let mut request = Request::builder()
            .method("POST")
            .uri("/console/rpc")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(subject) = subject {
            request = request.header(header::AUTHORIZATION, bearer(subject));
        }
        let response = app
            .clone()
            .oneshot(
                request
                    .body(Body::from(payload.to_string()))
                    .expect("page request"),
            )
            .await
            .expect("page response");
        let body = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .expect("page body");
        let page: Value = serde_json::from_slice(&body).expect("page json");
        assert_eq!(page["error"], Value::Null, "{page:#?}");
        page["result"].clone()
    }

    /// One identity-scoped page of the REST timeline window for `subject`.
    async fn rest_timeline_page(
        app: &axum::Router,
        subject: Option<&str>,
        identity: &str,
    ) -> Value {
        let mut request = Request::builder().method("GET").uri(format!(
            "/console/timeline?identity={identity}&mode=recent&limit=200"
        ));
        if let Some(subject) = subject {
            request = request.header(header::AUTHORIZATION, bearer(subject));
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).expect("window request"))
            .await
            .expect("window response");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024 * 1024)
            .await
            .expect("window body");
        serde_json::from_slice(&body).expect("window json")
    }

    fn page_frames_of(page: &Value, identity: &str) -> usize {
        page["frames"]
            .as_array()
            .map(|frames| {
                frames
                    .iter()
                    .filter(|frame| frame["identity"] == json!(identity))
                    .count()
            })
            .unwrap_or(0)
    }

    /// The no-restart path: a labelled member in the denied class emits, its
    /// frames are recorded while it lives, it leaves, and a roster rebuild
    /// evicts its attributes from the shared cache (as the experience
    /// projection does). The denied caller's RPC page, REST window and
    /// identity stream decide its frames by the owner-captured attributes,
    /// not by a bare identity no label rule can match.
    #[tokio::test]
    async fn a_departed_labelled_member_stays_hidden_after_its_attributes_leave_the_cache() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        controller
            .upsert_rule(secret_label_deny())
            .expect("commit the label deny");
        spawn_secret_member(&runtime, "departed-secret").await;
        member_turn(&runtime, "departed-secret", "departed-secret-turn").await;
        // The admin reads the member while it lives, so its frames are on the
        // timeline with the owner's capture.
        tokio::time::timeout(DEADLINE, async {
            while page_frames_of(
                &rpc_timeline_page(&app, Some(ROOT), "departed-secret").await,
                "departed-secret",
            ) == 0
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the member's frames are recorded");
        runtime
            .mob_handle()
            .retire(MeerkatId::from("departed-secret"))
            .await
            .expect("retire the member");
        tokio::time::timeout(DEADLINE, async {
            while runtime
                .mob_handle()
                .list_members_including_retiring()
                .await
                .iter()
                .any(|member| member.agent_identity.as_str() == "departed-secret")
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the member left the roster");
        controller.replace_agent_attributes([AgentResourceAttributes {
            identity: "still-here".to_string(),
            agent_id: Some("still-here".to_string()),
            role: Some("lead".to_string()),
            labels: BTreeMap::new(),
        }]);
        assert!(
            !controller
                .view_for_subject(None)
                .knows_agent("departed-secret")
        );

        // Not vacuous: the admin still reads the departed member's frames.
        assert!(
            page_frames_of(
                &rpc_timeline_page(&app, Some(ROOT), "departed-secret").await,
                "departed-secret",
            ) > 0
        );
        assert_eq!(
            page_frames_of(
                &rpc_timeline_page(&app, None, "departed-secret").await,
                "departed-secret",
            ),
            0,
            "the RPC page sent a departed denied member's frames"
        );
        assert_eq!(
            page_frames_of(
                &rest_timeline_page(&app, None, "departed-secret").await,
                "departed-secret",
            ),
            0,
            "the REST window sent a departed denied member's frames"
        );
        let mut stream =
            SseReader::open(&app, "/console/identity/departed-secret/stream", None).await;
        let read = stream.quiet_window().await;
        let sent = sent_for(&read, "departed-secret", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "the identity stream sent a departed denied member's frames: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn timeline_stream_decides_a_frame_under_a_change_committed_while_processing_it() {
        let controller = open_policy();
        let policy = DenyWhileProcessing::new(&controller, "router");
        let (_temp_dir, runtime, _controller, app) = fixture_with(
            controller,
            Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
        )
        .await;
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        admin_send(&app, "router", "router-before-change").await;
        READING_CALLER
            .scope(
                (),
                caller.until(
                    "router's frame before the change",
                    frame_with("router", "router-before-change"),
                ),
            )
            .await;

        policy.arm();
        admin_send(&app, "router", "router-after-change").await;
        admin_send(&app, "delivery", "delivery-after-change").await;
        let read = READING_CALLER
            .scope((), async {
                let mut read = caller
                    .until(
                        "delivery's frame after the change",
                        frame_with("delivery", "delivery-after-change"),
                    )
                    .await;
                read.extend(caller.quiet_window().await);
                read
            })
            .await;
        assert!(
            policy.committed(),
            "the stream asked the console policy about router after the policy was armed"
        );
        let sent = sent_for(&read, "router", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "router frames sent after the deny committed while they were processed: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn mob_event_stream_decides_an_event_under_a_change_committed_while_processing_it() {
        let controller = open_policy();
        let policy = DenyWhileProcessing::new(&controller, "router");
        let (_temp_dir, runtime, _controller, app) = fixture_with(
            controller,
            Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
        )
        .await;
        let mut caller = SseReader::open(&app, "/mob/events", None).await;
        member_turn(&runtime, "router", "router-before-change").await;
        READING_CALLER
            .scope(
                (),
                caller.until("router's event before the change", |event| {
                    event.mob_event_source().as_deref() == Some("router")
                }),
            )
            .await;

        policy.arm();
        member_turn(&runtime, "router", "router-after-change").await;
        member_turn(&runtime, "delivery", "delivery-after-change").await;
        let read = READING_CALLER
            .scope((), async {
                let mut read = caller
                    .until("delivery's event after the change", |event| {
                        event.mob_event_source().as_deref() == Some("delivery")
                    })
                    .await;
                read.extend(caller.quiet_window().await);
                read
            })
            .await;
        assert!(
            policy.committed(),
            "the stream asked the console policy about router after the policy was armed"
        );
        let sent = sent_for(&read, "router", SseEvent::mob_event_source);
        assert!(
            sent.is_empty(),
            "router events sent after the deny committed while they were processed: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    #[tokio::test]
    async fn structural_event_stream_decides_an_event_under_a_change_committed_while_processing_it()
    {
        let controller = open_policy();
        let policy = DenyWhileProcessing::new(&controller, "policy-x");
        let (_temp_dir, runtime, _controller, app) = fixture_with(
            controller,
            Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
        )
        .await;
        let events_view = runtime.mob_handle().events();
        let after_seq = events_view.latest_cursor().await.expect("cursor");
        let mut caller = SseReader::open(
            &app,
            &format!("/meta/mob_events/stream?after_seq={after_seq}"),
            None,
        )
        .await;
        spawn_member(&runtime, "policy-a").await;
        READING_CALLER
            .scope(
                (),
                caller.until("policy-a's spawn before the change", |event| {
                    event.structural_identity().as_deref() == Some("policy-a")
                }),
            )
            .await;

        policy.arm();
        spawn_member(&runtime, "policy-x").await;
        spawn_member(&runtime, "policy-y").await;
        let read = READING_CALLER
            .scope((), async {
                let mut read = caller
                    .until("policy-y's spawn after the change", |event| {
                        event.structural_identity().as_deref() == Some("policy-y")
                    })
                    .await;
                read.extend(caller.quiet_window().await);
                read
            })
            .await;
        assert!(
            policy.committed(),
            "the stream asked the console policy about policy-x after the policy was armed"
        );
        let sent = sent_for(&read, "policy-x", SseEvent::structural_identity);
        assert!(
            sent.is_empty(),
            "policy-x events sent after the deny committed while they were processed: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// A change committed while the stream sends its snapshot applies to the
    /// rest of the snapshot.
    #[tokio::test]
    async fn timeline_snapshot_decides_each_frame_under_the_committed_policy() {
        let (_temp_dir, runtime, controller, app) = fixture().await;
        let mut live = SseReader::open(&app, "/console/timeline/stream", Some(ROOT)).await;
        admin_send(&app, "router", "router-first").await;
        admin_send(&app, "delivery", "delivery-between").await;
        admin_send(&app, "router", "router-second").await;
        // In the timeline once a live stream has seen it: a stream opened
        // from here sends these frames in its snapshot.
        live.until(
            "router's second frame",
            frame_with("router", "router-second"),
        )
        .await;
        let is_snapshot_end = |event: &SseEvent| event.name == "snapshot_complete";
        let mut witness = SseReader::open(&app, "/console/timeline/stream", Some(ROOT)).await;
        let snapshot = witness
            .until("the end of the admin's snapshot", is_snapshot_end)
            .await;
        let delivery_at = snapshot
            .iter()
            .position(frame_with("delivery", "delivery-between"))
            .expect("delivery's frame in the snapshot");
        assert!(
            snapshot[delivery_at..]
                .iter()
                .any(frame_with("router", "router-second")),
            "a router frame follows delivery's in the snapshot: {snapshot:#?}"
        );

        // The stream sends one frame per read, so it is paused on delivery's
        // frame when the change is committed.
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        caller
            .until(
                "delivery's frame in the snapshot",
                frame_with("delivery", "delivery-between"),
            )
            .await;
        commit_view_deny(&controller, "router");
        let rest = caller
            .until("the end of the caller's snapshot", is_snapshot_end)
            .await;
        let sent = sent_for(&rest, "router", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "router snapshot frames sent after the committed deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// Enabling access control applies to a stream that opened while it was
    /// off.
    #[tokio::test]
    async fn timeline_stream_applies_access_control_enabled_while_it_is_open() {
        let disabled = AccessController::new(AccessControlConfig {
            enabled: false,
            ..(*open_policy().snapshot().0).clone()
        })
        .expect("controller");
        let (_temp_dir, runtime, controller, app) = fixture_with(disabled, None).await;
        let mut caller = SseReader::open(&app, "/console/timeline/stream", None).await;
        admin_send(&app, "router", "router-before-change").await;
        caller
            .until(
                "router's frame before the change",
                frame_with("router", "router-before-change"),
            )
            .await;

        let mut enabled = (*controller.snapshot().0).clone();
        enabled.enabled = true;
        enabled.rules.push(AccessRule {
            id: "deny-view-router".to_string(),
            effect: meerkat_meta::AccessEffect::Deny,
            actions: vec!["agent.view".to_string()],
            agents: vec!["router".to_string()],
            ..AccessRule::default()
        });
        controller
            .replace_config(enabled)
            .expect("enable access control");
        assert!(!controller.view_for_subject(None).can_view_agent("router"));
        admin_send(&app, "router", "router-after-change").await;
        admin_send(&app, "delivery", "delivery-after-change").await;
        let mut read = caller
            .until(
                "delivery's frame after the change",
                frame_with("delivery", "delivery-after-change"),
            )
            .await;
        read.extend(caller.quiet_window().await);
        let sent = sent_for(&read, "router", SseEvent::frame_identity);
        assert!(
            sent.is_empty(),
            "router frames sent after access control was enabled with a deny: {sent:#?}"
        );
        let _ = runtime.mob_handle().stop().await;
    }

    /// The Console page of another gateway reads this one. A launch that
    /// lists that page's origin (`console_allowed_origins`) answers the
    /// page's requests as it answers its own page's, each as the person the
    /// request's credential names at this gateway, with the headers that
    /// let the page read the answer. The origin decides whether the page
    /// may read an answer; the person's grants decide what the answer
    /// holds. While access control is off the page is refused before a
    /// route runs, and a stream it opened ends.
    mod from_a_listed_origin {
        use super::*;
        use meerkat_meta::gateway_composition::{
            BootstrappedGateway, GatewayCompatibilityProfile, GatewayComposition,
            GatewayRuntimeBootstrapPlan,
        };
        use meerkat_meta::{ConsoleAllowedOrigins, ConsoleListedGateways, ListedGateway};

        /// The origin of the other gateway's Console page.
        const LISTED: &str = "https://console.example.com";
        const ALICE: &str = "alice@example.test";
        const CAROL: &str = "carol@example.test";

        /// Alice may view `router` and Carol `delivery`; neither may more.
        fn two_readers() -> AccessController {
            let readers_of = |agent: &str, person: &str| {
                (
                    format!("{agent}-readers"),
                    AccessGroup {
                        description: None,
                        members: vec![person.to_string()],
                    },
                )
            };
            let view_of = |agent: &str| AccessRule {
                id: format!("{agent}-readers-view-{agent}"),
                groups: vec![format!("{agent}-readers")],
                actions: vec!["agent.view".to_string()],
                agents: vec![agent.to_string()],
                ..AccessRule::default()
            };
            AccessController::new(AccessControlConfig {
                enabled: true,
                admins: vec![ROOT.to_string()],
                groups: BTreeMap::from([
                    readers_of("router", ALICE),
                    readers_of("delivery", CAROL),
                ]),
                rules: vec![view_of("router"), view_of("delivery")],
                ..AccessControlConfig::default()
            })
            .expect("controller")
        }

        /// The gateway the fixture's host lists for its own Console page.
        fn listed_gateways() -> ConsoleListedGateways {
            ConsoleListedGateways::new([ListedGateway::new(
                "west",
                "West region",
                "https://west.example.com",
            )
            .expect("a listed gateway")])
            .expect("a list of one gateway")
        }

        /// The reference app of a gateway whose launch lists `LISTED` and
        /// one other gateway, bootstrapped as the stock gateways bootstrap
        /// theirs, under `controller` or with no access controller at all,
        /// on a Console that requires sign-in. Its members are `router` and
        /// `delivery`.
        async fn listing_gateway(
            controller: Option<&AccessController>,
        ) -> (
            tempfile::TempDir,
            GatewayComposition<BootstrappedGateway>,
            axum::Router,
        ) {
            let temp_dir = tempfile::tempdir().expect("temp dir");
            let session_path = temp_dir.path().join("sessions");
            std::fs::create_dir_all(&session_path).expect("session path");
            let factory = AgentFactory::new(&session_path).comms(true);
            let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 16));
            // A mob id of its own for each runtime: rows that run together
            // must not share a supervisor route.
            static NEXT_MOB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let definition = MobDefinition::from_toml(&format!(
                "[mob]\nid = \"listed-origin-mob-{}\"\n\n[profiles.lead]\nmodel = \"gpt-5.5\"\n\
                 external_addressable = true\n\n[profiles.lead.tools]\ncomms = true\n",
                NEXT_MOB.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ))
            .expect("definition");
            let mob_spec =
                MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
                    .with_options(MobBootstrapOptions {
                        allow_ephemeral_sessions: true,
                        notify_orchestrator_on_resume: true,
                        default_llm_client: Some(Arc::new(TestClient::default())),
                    });
            let module_config = MetaConfig {
                modules: vec![],
                discovery: DiscoverySpec {
                    namespace: "listed-origin".to_string(),
                    modules: vec![],
                },
                pre_spawn: vec![],
            };
            let plan = GatewayRuntimeBootstrapPlan::console_http(
                mob_spec,
                module_config,
                Duration::from_secs(2),
            )
            .with_console_allowed_origins(
                ConsoleAllowedOrigins::parse([LISTED]).expect("a listed origin"),
            )
            .with_console_listed_gateways(listed_gateways());
            let mut gateway =
                GatewayComposition::prepare(GatewayCompatibilityProfile::ConsoleHttp, plan)
                    .bootstrap()
                    .await
                    .expect("gateway bootstrap");
            if let Some(controller) = controller {
                gateway
                    .runtime_mut()
                    .set_access_controller(controller.clone());
            }
            for member in ["router", "delivery"] {
                spawn_member(gateway.runtime(), member).await;
            }
            let app = gateway
                .runtime()
                .build_reference_app_router(decision_state(true));
            (temp_dir, gateway, app)
        }

        /// A bearer token for `subject` signed with the fixture's key in
        /// the name of `issuer`.
        fn bearer_of_issuer(issuer: &str, subject: &str) -> String {
            let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
            jwt_header.kid = Some("kid-current".to_string());
            let token = jsonwebtoken::encode(
                &jwt_header,
                &json!({
                    "iss": issuer,
                    "aud": "meerkat-console",
                    "sub": subject,
                    "email": subject,
                    "provider": "google_oauth",
                    "exp": chrono::Utc::now().timestamp() + 300,
                }),
                &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
            )
            .expect("signed fixture token");
            format!("Bearer {token}")
        }

        /// The answer to a request the listed page makes, with this
        /// `Authorization` header value or with no credential, and with
        /// `body` as its JSON body when one is given.
        async fn from_the_listed_page(
            app: &axum::Router,
            method: &str,
            uri: &str,
            authorization: Option<&str>,
            body: Option<Value>,
        ) -> axum::response::Response {
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .header(header::ORIGIN, LISTED);
            if let Some(authorization) = authorization {
                request = request.header(header::AUTHORIZATION, authorization);
            }
            let body = match body {
                Some(body) => {
                    request = request.header(header::CONTENT_TYPE, "application/json");
                    Body::from(body.to_string())
                }
                None => Body::empty(),
            };
            app.clone()
                .oneshot(request.body(body).expect("request"))
                .await
                .expect("response")
        }

        /// The headers that let the listed page read `response`: the origin
        /// by name, credentials allowed, and `Vary` naming `Origin`.
        fn assert_readable_by_the_listed_page(response: &axum::response::Response, what: &str) {
            let text = |name: header::HeaderName| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
            };
            assert_eq!(
                (
                    text(header::ACCESS_CONTROL_ALLOW_ORIGIN),
                    text(header::ACCESS_CONTROL_ALLOW_CREDENTIALS),
                ),
                (Some(LISTED), Some("true")),
                "{what}"
            );
            assert!(
                response
                    .headers()
                    .get_all(header::VARY)
                    .iter()
                    .any(|value| value.as_bytes() == b"Origin"),
                "{what}: {:?}",
                response.headers()
            );
        }

        async fn json_of(response: axum::response::Response) -> Value {
            let body = to_bytes(response.into_body(), 1024 * 1024)
                .await
                .expect("body");
            serde_json::from_slice(&body).expect("a JSON body")
        }

        /// The refusal the listed page is answered while access control is
        /// off, which the page may read.
        async fn assert_remote_reach_refused(response: axum::response::Response, what: &str) {
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{what}");
            assert_readable_by_the_listed_page(&response, what);
            let refusal = json_of(response).await;
            assert_eq!(
                (refusal["error"].as_str(), refusal["reason"].as_str()),
                (Some("remote_reach_refused"), Some("access_control_off")),
                "{what}: {refusal:#}"
            );
        }

        /// `person`'s stream at `uri`, opened by the listed page.
        async fn open_from_the_listed_page(
            app: &axum::Router,
            uri: &str,
            person: &str,
        ) -> SseReader {
            let response = from_the_listed_page(app, "GET", uri, Some(&bearer(person)), None).await;
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
            assert_readable_by_the_listed_page(&response, uri);
            SseReader {
                uri: uri.to_string(),
                body: response.into_body().into_data_stream(),
                buffered: String::new(),
            }
        }

        /// Two people with different grants read the experience and the
        /// timeline stream from the listed page, and each is served exactly
        /// their own rows: the request is the request of the person signed
        /// in at this gateway. Both read the same list of gateways, which
        /// is the host's. A token of another issuer signs nobody in.
        #[tokio::test]
        async fn two_people_read_their_own_rows_from_a_listed_page() {
            let controller = two_readers();
            let (_temp_dir, gateway, app) = listing_gateway(Some(&controller)).await;

            for (person, row) in [(ALICE, "router"), (CAROL, "delivery")] {
                let response = from_the_listed_page(
                    &app,
                    "GET",
                    "/console/experience",
                    Some(&bearer(person)),
                    None,
                )
                .await;
                assert_eq!(response.status(), StatusCode::OK, "{person}");
                assert_readable_by_the_listed_page(&response, person);
                let experience = json_of(response).await;
                assert_eq!(sidebar_identities(&experience), [row], "{person}");
                assert_eq!(
                    experience["gateways"],
                    json!([{
                        "id": "west",
                        "name": "West region",
                        "base_url": "https://west.example.com",
                    }]),
                    "{person}"
                );
            }

            let mut alice =
                open_from_the_listed_page(&app, "/console/timeline/stream", ALICE).await;
            let mut carol =
                open_from_the_listed_page(&app, "/console/timeline/stream", CAROL).await;
            admin_send(&app, "router", "for-router").await;
            admin_send(&app, "delivery", "for-delivery").await;
            for (reader, person, own, other) in [
                (&mut alice, ALICE, "router", "delivery"),
                (&mut carol, CAROL, "delivery", "router"),
            ] {
                let mut read = reader
                    .until(
                        "the frame of the agent its person may view",
                        frame_with(own, &format!("for-{own}")),
                    )
                    .await;
                read.extend(reader.quiet_window().await);
                let sent = sent_for(&read, other, SseEvent::frame_identity);
                assert!(
                    sent.is_empty(),
                    "{person} was sent frames of {other}: {sent:#?}"
                );
            }

            let stranger = bearer_of_issuer("https://other-issuer.example.test", ALICE);
            for uri in ["/console/experience", "/console/timeline/stream"] {
                let response = from_the_listed_page(&app, "GET", uri, Some(&stranger), None).await;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
                assert_readable_by_the_listed_page(&response, uri);
            }
            let _ = gateway.runtime().mob_handle().stop().await;
        }

        /// A stream the listed page opened ends when access control is
        /// switched off, without a frame decided after the switch, and the
        /// page's next request is refused. The gateway's own page, which is
        /// no listed origin, keeps its stream. Once access control is back
        /// on the listed page is answered again.
        #[tokio::test]
        async fn a_listed_pages_stream_ends_when_access_control_is_switched_off() {
            let controller = two_readers();
            let (_temp_dir, gateway, app) = listing_gateway(Some(&controller)).await;
            let alice = bearer(ALICE);
            let mut listed =
                open_from_the_listed_page(&app, "/console/timeline/stream", ALICE).await;
            let mut own =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&alice)).await;

            admin_send(&app, "router", "before-the-switch").await;
            for reader in [&mut listed, &mut own] {
                reader
                    .until(
                        "router's frame before the switch",
                        frame_with("router", "before-the-switch"),
                    )
                    .await;
            }

            controller
                .set_enabled(false)
                .expect("access control is switched off");
            admin_send(&app, "router", "after-the-switch").await;
            let read = listed.until_end().await;
            let sent: Vec<&str> = read
                .iter()
                .filter(|event| event.data.contains("after-the-switch"))
                .map(|event| event.data.as_str())
                .collect();
            assert!(
                sent.is_empty(),
                "the listed page was sent frames after the switch: {sent:#?}"
            );
            own.until(
                "router's frame after the switch",
                frame_with("router", "after-the-switch"),
            )
            .await;

            for uri in ["/console/experience", "/console/timeline/stream"] {
                assert_remote_reach_refused(
                    from_the_listed_page(&app, "GET", uri, Some(&alice), None).await,
                    uri,
                )
                .await;
            }

            controller
                .set_enabled(true)
                .expect("access control is switched on");
            let response =
                from_the_listed_page(&app, "GET", "/console/experience", Some(&alice), None).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_readable_by_the_listed_page(&response, "access control back on");
            let _ = gateway.runtime().mob_handle().stop().await;
        }

        /// A gateway with no access controller refuses the listed page,
        /// signed in or not, before a route runs: a send the page makes is
        /// not taken up. The gateway's own page is served as before, and
        /// the listed page's preflight is still answered.
        #[tokio::test]
        async fn a_gateway_without_access_control_refuses_the_listed_page() {
            let (_temp_dir, gateway, app) = listing_gateway(None).await;
            let root = bearer(ROOT);
            let mut witness =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&root)).await;

            let send = json!({
                "jsonrpc": "2.0",
                "id": "test",
                "method": "meta/console/send",
                "params": {
                    "identity": "router",
                    "content": "from-the-listed-page",
                    "origin": "test",
                    "idempotency_key": "from-the-listed-page",
                },
            });
            for authorization in [None, Some(root.as_str())] {
                assert_remote_reach_refused(
                    from_the_listed_page(
                        &app,
                        "POST",
                        "/console/rpc",
                        authorization,
                        Some(send.clone()),
                    )
                    .await,
                    "a send from the listed page",
                )
                .await;
            }

            // The gateway's own page sends next. Had the refused send been
            // taken up, its frame would stand before this one.
            admin_send(&app, "router", "from-the-own-page").await;
            let read = witness
                .until(
                    "the frame of the own page's send",
                    frame_with("router", "from-the-own-page"),
                )
                .await;
            let taken_up: Vec<&str> = read
                .iter()
                .filter(|event| event.data.contains("from-the-listed-page"))
                .map(|event| event.data.as_str())
                .collect();
            assert!(
                taken_up.is_empty(),
                "the refused send was taken up: {taken_up:#?}"
            );

            let preflight = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("OPTIONS")
                        .uri("/console/rpc")
                        .header(header::ORIGIN, LISTED)
                        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                        .body(Body::empty())
                        .expect("preflight"),
                )
                .await
                .expect("preflight answer");
            assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
            assert_eq!(
                preflight
                    .headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .and_then(|value| value.to_str().ok()),
                Some(LISTED)
            );
            let _ = gateway.runtime().mob_handle().stop().await;
        }

        /// What the listed page writes at this gateway is its caller's
        /// write here. A person whose grants let them view an agent and no
        /// more is refused a send to it, as from the gateway's own page,
        /// and an administrator's send is taken up. The listed page may
        /// read both answers.
        #[tokio::test]
        async fn a_listed_pages_write_is_its_callers_write() {
            let controller = two_readers();
            let (_temp_dir, gateway, app) = listing_gateway(Some(&controller)).await;
            let root = bearer(ROOT);
            let alice = bearer(ALICE);
            let mut witness =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&root)).await;
            let send = |content: &str| {
                json!({
                    "jsonrpc": "2.0",
                    "id": "test",
                    "method": "meta/console/send",
                    "params": {
                        "identity": "router",
                        "content": content,
                        "origin": "test",
                        "idempotency_key": content,
                    },
                })
            };

            // Alice may view `router` and no more: the route refuses her
            // send, from the gateway's own page and from the listed page
            // alike.
            let from_the_own_page = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/console/rpc")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::AUTHORIZATION, alice.as_str())
                        .body(Body::from(send("alice-from-the-own-page").to_string()))
                        .expect("send request"),
                )
                .await
                .expect("send response");
            let own_status = from_the_own_page.status();
            let own_answer = json_of(from_the_own_page).await;
            assert_eq!(
                (
                    &own_answer["error"]["code"],
                    &own_answer["error"]["data"]["kind"]
                ),
                (&json!(-32030), &json!("access_denied")),
                "{own_answer:#}"
            );
            let listed = from_the_listed_page(
                &app,
                "POST",
                "/console/rpc",
                Some(&alice),
                Some(send("alice-from-the-listed-page")),
            )
            .await;
            assert_readable_by_the_listed_page(&listed, "a viewer's send");
            let listed_status = listed.status();
            let listed_answer = json_of(listed).await;
            assert_eq!(
                (
                    listed_status,
                    &listed_answer["error"]["code"],
                    &listed_answer["error"]["data"]["kind"]
                ),
                (own_status, &json!(-32030), &json!("access_denied")),
                "{listed_answer:#}"
            );

            // An administrator's send from the listed page is taken up, and
            // neither of the viewer's sends was.
            let listed = from_the_listed_page(
                &app,
                "POST",
                "/console/rpc",
                Some(&root),
                Some(send("root-from-the-listed-page")),
            )
            .await;
            assert_eq!(listed.status(), StatusCode::OK);
            assert_readable_by_the_listed_page(&listed, "an administrator's send");
            let sent = json_of(listed).await;
            assert_eq!(sent["error"], Value::Null, "{sent:#}");
            let read = witness
                .until(
                    "the frame of the administrator's send",
                    frame_with("router", "root-from-the-listed-page"),
                )
                .await;
            let of_the_viewer: Vec<&str> = read
                .iter()
                .filter(|event| event.data.contains("alice-from-the"))
                .map(|event| event.data.as_str())
                .collect();
            assert!(
                of_the_viewer.is_empty(),
                "a refused send was taken up: {of_the_viewer:#?}"
            );
            let _ = gateway.runtime().mob_handle().stop().await;
        }
    }

    /// Open streams end once the Console's verifier no longer accepts the
    /// token their caller opened them with: the moment a request with that
    /// token is refused. They end without a frame, with or without an access
    /// controller, and send nothing they decide after it.
    mod token_lapse {
        use super::*;
        use std::sync::Mutex;
        use std::time::{Instant, SystemTime, UNIX_EPOCH};

        const ALICE: &str = "alice@example.test";
        /// The verifier accepts a token through 30 seconds past its `exp`,
        /// on whole seconds, and refuses it from the next second.
        const REFUSED_AFTER_EXP: u64 = 31;
        /// How long after the verifier refuses its token a stream may take
        /// to end.
        const END_BOUND: Duration = Duration::from_secs(8);
        /// How often the gating stream re-checks without a wake.
        const GATING_RECHECK: Duration = Duration::from_secs(15);

        fn epoch_seconds(at: SystemTime) -> u64 {
            at.duration_since(UNIX_EPOCH)
                .expect("clock after the epoch")
                .as_secs()
        }

        /// A bearer token for `subject` that expires at `exp`, or carries no
        /// `exp` at all.
        fn bearer_until(subject: &str, exp: Option<u64>) -> String {
            let mut claims = json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
            });
            if let Some(exp) = exp {
                claims["exp"] = json!(exp);
            }
            let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
            jwt_header.kid = Some("kid-current".to_string());
            let token = jsonwebtoken::encode(
                &jwt_header,
                &claims,
                &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
            )
            .expect("signed fixture token");
            format!("Bearer {token}")
        }

        /// A caller's token the verifier accepts now and refuses from
        /// `refused_from` on, `lifetime` whole seconds from now.
        struct LapsingToken {
            authorization: String,
            refused_from: SystemTime,
        }

        impl LapsingToken {
            fn new(subject: &str, lifetime: u64) -> Self {
                let refused_from = epoch_seconds(SystemTime::now()) + lifetime;
                Self {
                    authorization: bearer_until(subject, Some(refused_from - REFUSED_AFTER_EXP)),
                    refused_from: UNIX_EPOCH + Duration::from_secs(refused_from),
                }
            }
        }

        /// Everyone may observe the mob, the gating audit and WorkGraph, and
        /// view and message every agent.
        fn everyone_policy() -> AccessController {
            let mut config = (*open_policy().snapshot().0).clone();
            for action in ["gating.view", "workgraph.view"] {
                config.rules.push(AccessRule {
                    id: format!("everyone-{action}"),
                    actions: vec![action.to_string()],
                    ..AccessRule::default()
                });
            }
            AccessController::new(config).expect("controller")
        }

        /// The decisions of a console that requires app auth, or with
        /// `false` one that takes volunteered tokens, trusting the issuer
        /// the fixture tokens are signed for.
        fn decisions(require_app_auth: bool) -> meerkat_meta::RuntimeDecisionState {
            let mut decisions = decision_state(require_app_auth);
            decisions.trusted_oidc.discovery_json = json!({
                "issuer": ISSUER,
                "jwks_uri": format!("{ISSUER}/.well-known/jwks.json"),
            })
            .to_string();
            decisions
        }

        /// The reference app under `controller`, or with no access controller
        /// at all, and `policy` as its console policy.
        async fn app_with(
            require_app_auth: bool,
            controller: Option<AccessController>,
            policy: Option<Arc<dyn ConsoleVisibilityPolicy>>,
        ) -> (tempfile::TempDir, UnifiedRuntime, axum::Router) {
            let (temp_dir, mut runtime) = build_access_runtime_fixture().await;
            if let Some(controller) = controller {
                runtime.set_access_controller(controller);
            }
            let decisions = decisions(require_app_auth);
            let app = match policy {
                Some(policy) => runtime
                    .build_reference_app_router_with_console_visibility_policy(decisions, policy),
                None => runtime.build_reference_app_router(decisions),
            };
            (temp_dir, runtime, app)
        }

        async fn get_with(
            app: &axum::Router,
            uri: &str,
            authorization: Option<&str>,
        ) -> axum::response::Response {
            let mut request = Request::builder().method("GET").uri(uri);
            if let Some(authorization) = authorization {
                request = request.header(header::AUTHORIZATION, authorization);
            }
            app.clone()
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("response")
        }

        /// Read `caller` to its end, which must come once the verifier
        /// refuses `token` and soon after.
        async fn ends_at_the_lapse(caller: &mut SseReader, token: &LapsingToken) -> Vec<SseEvent> {
            let read = caller.until_end().await;
            let ended = SystemTime::now();
            assert!(
                ended >= token.refused_from,
                "{} ended {:?} before the verifier refused its token",
                caller.uri,
                token.refused_from.duration_since(ended).unwrap_or_default()
            );
            assert!(
                ended < token.refused_from + END_BOUND,
                "{} ended {:?} after the verifier refused its token",
                caller.uri,
                ended.duration_since(token.refused_from).unwrap_or_default()
            );
            read
        }

        /// The streams at `uris`, opened together with one token on a console
        /// that requires app auth, all end when it lapses; a request with
        /// the token is then refused. Returns how long after opening the
        /// last one ended.
        async fn streams_end_at_the_lapse(
            uris: &[&str],
            controller: Option<AccessController>,
        ) -> Duration {
            let (_temp_dir, runtime, app) = app_with(true, controller, None).await;
            let token = LapsingToken::new(ALICE, 4);
            let opened = Instant::now();
            let mut callers = Vec::new();
            for uri in uris {
                callers.push(SseReader::open_with(&app, uri, Some(&token.authorization)).await);
            }
            futures::future::join_all(
                callers
                    .iter_mut()
                    .map(|caller| ends_at_the_lapse(caller, &token)),
            )
            .await;
            let elapsed = opened.elapsed();
            assert_eq!(
                get_with(&app, "/console/experience", Some(&token.authorization))
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED,
                "a request with the lapsed token is refused"
            );
            let _ = runtime.mob_handle().stop().await;
            elapsed
        }

        #[tokio::test]
        async fn timeline_stream_ends_when_its_token_lapses() {
            streams_end_at_the_lapse(&["/console/timeline/stream"], Some(everyone_policy())).await;
        }

        #[tokio::test]
        async fn timeline_stream_ends_when_its_token_lapses_without_access_control() {
            streams_end_at_the_lapse(&["/console/timeline/stream"], None).await;
        }

        #[tokio::test]
        async fn mob_event_stream_ends_when_its_token_lapses() {
            streams_end_at_the_lapse(&["/mob/events"], Some(everyone_policy())).await;
        }

        #[tokio::test]
        async fn mob_event_stream_ends_when_its_token_lapses_without_access_control() {
            streams_end_at_the_lapse(&["/mob/events"], None).await;
        }

        /// The gating stream ends at the lapse, not at its next periodic
        /// re-check, and without a `gating.access_revoked` frame.
        async fn gating_stream_ends_at_the_lapse(controller: Option<AccessController>) {
            let (_temp_dir, runtime, app) = app_with(true, controller, None).await;
            let token = LapsingToken::new(ALICE, 4);
            let opened = Instant::now();
            let mut caller =
                SseReader::open_with(&app, "/console/gating/stream", Some(&token.authorization))
                    .await;
            let read = ends_at_the_lapse(&mut caller, &token).await;
            assert!(
                opened.elapsed() < GATING_RECHECK,
                "the gating stream ended at a periodic re-check, {:?} after it opened",
                opened.elapsed()
            );
            let names: Vec<&str> = read.iter().map(|event| event.name.as_str()).collect();
            assert_eq!(
                names,
                ["gating.resync_required"],
                "the lapse ends it silently"
            );
            let _ = runtime.mob_handle().stop().await;
        }

        #[tokio::test]
        async fn gating_stream_ends_when_its_token_lapses() {
            gating_stream_ends_at_the_lapse(Some(everyone_policy())).await;
        }

        #[tokio::test]
        async fn gating_stream_ends_when_its_token_lapses_without_access_control() {
            gating_stream_ends_at_the_lapse(None).await;
        }

        const OTHER_STREAMS: [&str; 3] = [
            "/console/identity/router/stream",
            "/agents/router/events",
            "/meta/mob_events/stream",
        ];

        #[tokio::test]
        async fn identity_agent_and_structural_streams_end_when_their_token_lapses() {
            streams_end_at_the_lapse(&OTHER_STREAMS, Some(everyone_policy())).await;
        }

        #[tokio::test]
        async fn identity_agent_and_structural_streams_end_when_their_token_lapses_without_access_control()
         {
            streams_end_at_the_lapse(&OTHER_STREAMS, None).await;
        }

        async fn workgraph_stream_ends_at_the_lapse(controller: Option<AccessController>) {
            let app = meerkat_meta::http_sse::workgraph_facts_sse_router(
                meerkat_meta::workgraph_events::WorkGraphFactHub::new(),
                Some(decisions(true)),
                controller,
            );
            let token = LapsingToken::new(ALICE, 4);
            let mut caller = SseReader::open_with(
                &app,
                meerkat_meta::http_sse::WORKGRAPH_FACTS_STREAM_PATH,
                Some(&token.authorization),
            )
            .await;
            ends_at_the_lapse(&mut caller, &token).await;
            let reconnect = get_with(
                &app,
                meerkat_meta::http_sse::WORKGRAPH_FACTS_STREAM_PATH,
                Some(&token.authorization),
            )
            .await;
            assert_eq!(reconnect.status(), StatusCode::UNAUTHORIZED);
        }

        #[tokio::test]
        async fn workgraph_stream_ends_when_its_token_lapses() {
            workgraph_stream_ends_at_the_lapse(Some(everyone_policy())).await;
        }

        #[tokio::test]
        async fn workgraph_stream_ends_when_its_token_lapses_without_access_control() {
            workgraph_stream_ends_at_the_lapse(None).await;
        }

        /// On a console that takes volunteered tokens, a stream a token
        /// identified ends when that token lapses; the reconnect with it is
        /// decided as anonymous.
        #[tokio::test]
        async fn a_stream_opened_with_a_volunteered_token_ends_when_it_lapses() {
            let (_temp_dir, runtime, app) = app_with(false, Some(everyone_policy()), None).await;
            let token = LapsingToken::new(ALICE, 4);
            let mut caller =
                SseReader::open_with(&app, "/mob/events", Some(&token.authorization)).await;
            ends_at_the_lapse(&mut caller, &token).await;
            let reconnect = get_with(&app, "/mob/events", Some(&token.authorization)).await;
            assert_eq!(reconnect.status(), StatusCode::OK, "decided as anonymous");
            let _ = runtime.mob_handle().stop().await;
        }

        /// Control: a token without `exp` never lapses, so its stream is
        /// still open, and still sending, after the instant a 4-second
        /// token would have ended it.
        #[tokio::test]
        async fn a_stream_opened_with_a_token_without_exp_stays_open() {
            let (_temp_dir, runtime, app) = app_with(true, None, None).await;
            let yardstick = LapsingToken::new(ALICE, 4);
            let mut caller = SseReader::open_with(
                &app,
                "/console/timeline/stream",
                Some(&bearer_until(ALICE, None)),
            )
            .await;
            admin_send(&app, "router", "router-before-the-lapse").await;
            caller
                .until(
                    "router's frame before the lapse",
                    frame_with("router", "router-before-the-lapse"),
                )
                .await;
            let past_the_lapse = yardstick.refused_from + Duration::from_secs(2);
            tokio::time::sleep(
                past_the_lapse
                    .duration_since(SystemTime::now())
                    .unwrap_or_default(),
            )
            .await;
            admin_send(&app, "router", "router-after-the-lapse").await;
            caller
                .until(
                    "router's frame after the lapse",
                    frame_with("router", "router-after-the-lapse"),
                )
                .await;
            let _ = runtime.mob_handle().stop().await;
        }

        /// A console policy that, once armed, holds the caller's stream
        /// inside its processing of `target` until `until`: the stream asks
        /// it about that member after taking the frame or event and before
        /// deciding it, so the decision falls after the token lapsed.
        struct HoldWhileProcessing {
            target: String,
            until: Mutex<Option<SystemTime>>,
            held_from: Mutex<Option<SystemTime>>,
        }

        impl HoldWhileProcessing {
            fn new(target: &str) -> Arc<Self> {
                Arc::new(Self {
                    target: target.to_string(),
                    until: Mutex::new(None),
                    held_from: Mutex::new(None),
                })
            }

            fn arm(&self, until: SystemTime) {
                *self.until.lock().unwrap() = Some(until);
            }

            /// When the stream started processing the held frame, if it did.
            fn held_from(&self) -> Option<SystemTime> {
                *self.held_from.lock().unwrap()
            }

            fn asked_about(&self, identity: &str) {
                if identity != self.target || READING_CALLER.try_with(|()| ()).is_err() {
                    return;
                }
                let Some(until) = self.until.lock().unwrap().take() else {
                    return;
                };
                *self.held_from.lock().unwrap() = Some(SystemTime::now());
                while SystemTime::now() < until {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }

        impl ConsoleVisibilityPolicy for HoldWhileProcessing {
            fn member_visible(&self, member: &ConsoleMember) -> bool {
                self.asked_about(&member.agent_identity);
                true
            }

            fn identity_visible(&self, record: &ConsoleIdentityRecord) -> bool {
                self.asked_about(&record.identity);
                true
            }

            fn frame_visible(&self, frame: &ConsoleFrame) -> bool {
                self.asked_about(&frame.identity);
                true
            }
        }

        /// Every event `caller` sends until it ends, or until it has been
        /// quiet for five seconds; and whether it ended.
        async fn read_to_end_or_quiet(caller: &mut SseReader) -> (Vec<SseEvent>, bool) {
            let mut read = Vec::new();
            loop {
                match caller.next(Duration::from_secs(5)).await {
                    Next::Event(event) => read.push(event),
                    Next::Ended => return (read, true),
                    Next::Quiet => return (read, false),
                }
            }
        }

        /// The stream reached the held member's frame or event before the
        /// lapse, sent none of them after it was armed, and then ended.
        fn assert_held_and_not_sent(
            policy: &HoldWhileProcessing,
            token: &LapsingToken,
            (read, ended): (Vec<SseEvent>, bool),
            attribution: impl Fn(&SseEvent) -> Option<String>,
        ) {
            let held_from = policy
                .held_from()
                .expect("the stream asked the console policy about the target after arming");
            assert!(
                held_from < token.refused_from,
                "the stream reached the held frame {:?} after the lapse; the test proves nothing",
                held_from
                    .duration_since(token.refused_from)
                    .unwrap_or_default()
            );
            let sent = sent_for(&read, &policy.target, attribution);
            assert!(
                sent.is_empty(),
                "frames of {} decided after the token lapsed were sent: {sent:#?}",
                policy.target
            );
            assert!(ended, "the stream did not end at the lapse: {read:#?}");
        }

        #[tokio::test]
        async fn timeline_stream_sends_no_frame_decided_after_its_token_lapsed() {
            let policy = HoldWhileProcessing::new("router");
            let (_temp_dir, runtime, app) = app_with(
                true,
                None,
                Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
            )
            .await;
            let token = LapsingToken::new(ALICE, 12);
            let mut caller =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&token.authorization))
                    .await;
            admin_send(&app, "router", "router-before-the-hold").await;
            READING_CALLER
                .scope(
                    (),
                    caller.until(
                        "router's frame before the hold",
                        frame_with("router", "router-before-the-hold"),
                    ),
                )
                .await;

            policy.arm(token.refused_from + Duration::from_secs(1));
            admin_send(&app, "router", "router-held-across-the-lapse").await;
            let read = READING_CALLER
                .scope((), read_to_end_or_quiet(&mut caller))
                .await;
            assert_held_and_not_sent(&policy, &token, read, SseEvent::frame_identity);
            let _ = runtime.mob_handle().stop().await;
        }

        #[tokio::test]
        async fn mob_event_stream_sends_no_event_decided_after_its_token_lapsed() {
            let policy = HoldWhileProcessing::new("router");
            let (_temp_dir, runtime, app) = app_with(
                true,
                None,
                Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
            )
            .await;
            let token = LapsingToken::new(ALICE, 12);
            let mut caller =
                SseReader::open_with(&app, "/mob/events", Some(&token.authorization)).await;
            member_turn(&runtime, "delivery", "delivery-before-the-hold").await;
            READING_CALLER
                .scope(
                    (),
                    caller.until("delivery's event before the hold", |event| {
                        event.mob_event_source().as_deref() == Some("delivery")
                    }),
                )
                .await;

            policy.arm(token.refused_from + Duration::from_secs(1));
            member_turn(&runtime, "router", "router-held-across-the-lapse").await;
            let read = READING_CALLER
                .scope((), read_to_end_or_quiet(&mut caller))
                .await;
            assert_held_and_not_sent(&policy, &token, read, SseEvent::mob_event_source);
            let _ = runtime.mob_handle().stop().await;
        }

        #[tokio::test]
        async fn structural_event_stream_sends_no_event_decided_after_its_token_lapsed() {
            let policy = HoldWhileProcessing::new("policy-x");
            let (_temp_dir, runtime, app) = app_with(
                true,
                None,
                Some(policy.clone() as Arc<dyn ConsoleVisibilityPolicy>),
            )
            .await;
            let token = LapsingToken::new(ALICE, 12);
            let after_seq = runtime
                .mob_handle()
                .events()
                .latest_cursor()
                .await
                .expect("cursor");
            let mut caller = SseReader::open_with(
                &app,
                &format!("/meta/mob_events/stream?after_seq={after_seq}"),
                Some(&token.authorization),
            )
            .await;
            spawn_member(&runtime, "policy-a").await;
            READING_CALLER
                .scope(
                    (),
                    caller.until("policy-a's spawn before the hold", |event| {
                        event.structural_identity().as_deref() == Some("policy-a")
                    }),
                )
                .await;

            policy.arm(token.refused_from + Duration::from_secs(1));
            spawn_member(&runtime, "policy-x").await;
            let read = READING_CALLER
                .scope((), read_to_end_or_quiet(&mut caller))
                .await;
            assert_held_and_not_sent(&policy, &token, read, SseEvent::structural_identity);
            let _ = runtime.mob_handle().stop().await;
        }

        /// No refusal of a stream carries the caller's token, whether the
        /// token is refused (401) or the caller is denied the stream (403).
        #[tokio::test]
        async fn stream_refusals_never_carry_the_token() {
            let deny_all = AccessController::new(AccessControlConfig {
                enabled: true,
                admins: vec![ROOT.to_string()],
                ..AccessControlConfig::default()
            })
            .expect("controller");
            let (_temp_dir, runtime, app) = app_with(true, Some(deny_all), None).await;
            let lapsed = bearer_until(ALICE, Some(epoch_seconds(SystemTime::now()) - 120));
            let current = bearer_until(ALICE, Some(epoch_seconds(SystemTime::now()) + 300));
            let mut refusals = Vec::new();
            for uri in [
                "/console/timeline/stream",
                "/console/identity/router/stream",
                "/agents/router/events",
                "/mob/events",
                "/meta/mob_events/stream",
                "/console/gating/stream",
            ] {
                let token = lapsed.strip_prefix("Bearer ").expect("bearer");
                let header = get_with(&app, uri, Some(&lapsed)).await;
                let query = get_with(&app, &format!("{uri}?auth_token={token}"), None).await;
                refusals.push((uri, token.to_string(), StatusCode::UNAUTHORIZED, header));
                refusals.push((uri, token.to_string(), StatusCode::UNAUTHORIZED, query));
            }
            for uri in [
                "/agents/router/events",
                "/mob/events",
                "/console/gating/stream",
            ] {
                let token = current.strip_prefix("Bearer ").expect("bearer");
                let denied = get_with(&app, uri, Some(&current)).await;
                refusals.push((uri, token.to_string(), StatusCode::FORBIDDEN, denied));
            }
            for (uri, token, status, response) in refusals {
                assert_eq!(response.status(), status, "{uri}");
                let body = to_bytes(response.into_body(), 1024 * 1024)
                    .await
                    .expect("refusal body");
                let body = String::from_utf8_lossy(&body);
                let signature = token.rsplit('.').next().expect("signature");
                assert!(
                    !body.contains(&token) && !body.contains(signature),
                    "{uri} refusal carries the token: {body}"
                );
            }
            let _ = runtime.mob_handle().stop().await;
        }

        /// A bearer token for `subject` issued at `iat` and expiring at
        /// `exp`, either of which it may lack.
        fn bearer_issued(subject: &str, iat: Option<u64>, exp: Option<u64>) -> String {
            let mut claims = json!({
                "iss": ISSUER,
                "aud": "meerkat-console",
                "sub": subject,
                "email": subject,
                "provider": "google_oauth",
            });
            if let Some(iat) = iat {
                claims["iat"] = json!(iat);
            }
            if let Some(exp) = exp {
                claims["exp"] = json!(exp);
            }
            let mut jwt_header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
            jwt_header.kid = Some("kid-current".to_string());
            let token = jsonwebtoken::encode(
                &jwt_header,
                &claims,
                &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
            )
            .expect("signed fixture token");
            format!("Bearer {token}")
        }

        fn now_seconds() -> u64 {
            epoch_seconds(SystemTime::now())
        }

        /// A token of `subject` issued a minute ago that expires in an hour.
        fn current_bearer(subject: &str) -> String {
            let issued = now_seconds() - 60;
            bearer_issued(subject, Some(issued), Some(issued + 3600))
        }

        /// The reference app under `controller`, or with no access controller
        /// at all, whose runtime keeps its Console session fence record in
        /// the returned state directory.
        async fn fenced_app_with(
            require_app_auth: bool,
            controller: Option<AccessController>,
        ) -> (
            tempfile::TempDir,
            tempfile::TempDir,
            UnifiedRuntime,
            axum::Router,
        ) {
            let (temp_dir, mut runtime) = build_access_runtime_fixture().await;
            if let Some(controller) = controller {
                runtime.set_access_controller(controller);
            }
            let state_dir = tempfile::tempdir().expect("state directory");
            runtime.set_console_session_fences(
                meerkat_meta::ConsoleSessionFences::open_in_state_dir(state_dir.path())
                    .expect("session fence record"),
            );
            let app = runtime.build_reference_app_router(decisions(require_app_auth));
            (temp_dir, state_dir, runtime, app)
        }

        async fn unified_rpc(runtime: &UnifiedRuntime, method: &str, params: Value) -> Value {
            let request = json!({
                "jsonrpc": "2.0", "id": "fence", "method": method, "params": params,
            })
            .to_string();
            let response = meerkat_meta::handle_unified_rpc_json(
                runtime,
                &request,
                Duration::from_secs(5),
                None,
                None,
            )
            .await;
            serde_json::from_str(&response).expect("JSON-RPC response")
        }

        const FENCED_STREAMS: [&str; 3] = [
            "/console/timeline/stream",
            "/mob/events",
            "/console/gating/stream",
        ];

        /// A revocation ends every stream its principal's token opened
        /// before it, on the timeline, `/mob/events` and gating paths, without
        /// waiting for the token's expiry; a request and a reconnect with that
        /// token are refused with 401 from then on, and a token issued after
        /// the fence plus the verifier's leeway is accepted.
        async fn a_revocation_ends_open_streams_and_refuses_requests(
            controller: Option<AccessController>,
        ) {
            let (_temp_dir, _state_dir, runtime, app) = fenced_app_with(true, controller).await;
            let old = current_bearer(ALICE);
            let mut callers = Vec::new();
            for uri in FENCED_STREAMS {
                callers.push(SseReader::open_with(&app, uri, Some(&old)).await);
            }
            assert_eq!(
                get_with(&app, "/console/experience", Some(&old))
                    .await
                    .status(),
                StatusCode::OK
            );
            let revoked = unified_rpc(
                &runtime,
                "meta/console/revoke_sessions",
                json!({ "principal": ALICE }),
            )
            .await;
            assert!(revoked["error"].is_null(), "{revoked}");
            let not_before = revoked["result"]["not_before"].as_u64().expect("the fence");
            assert_eq!(revoked["result"]["principal"], ALICE);
            assert_eq!(
                revoked["result"]["accepts_tokens_issued_from"],
                json!(not_before + 30)
            );
            let fenced_at = Instant::now();
            for caller in &mut callers {
                caller.until_end().await;
            }
            assert!(
                fenced_at.elapsed() < END_BOUND,
                "the streams ended {:?} after the revocation",
                fenced_at.elapsed()
            );
            assert_eq!(
                get_with(&app, "/console/experience", Some(&old))
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED,
                "a request with the revoked token is refused"
            );
            for uri in FENCED_STREAMS {
                assert_eq!(
                    get_with(&app, uri, Some(&old)).await.status(),
                    StatusCode::UNAUTHORIZED,
                    "{uri} refuses the revoked token"
                );
            }
            let fresh = bearer_issued(ALICE, Some(not_before + 40), Some(now_seconds() + 3600));
            assert_eq!(
                get_with(&app, "/console/experience", Some(&fresh))
                    .await
                    .status(),
                StatusCode::OK,
                "a token issued after the fence is accepted"
            );
            let _ = runtime.mob_handle().stop().await;
        }

        #[tokio::test]
        async fn a_revocation_ends_open_streams_and_refuses_requests_with_access_control() {
            a_revocation_ends_open_streams_and_refuses_requests(Some(everyone_policy())).await;
        }

        /// A deployment without an access file revokes the same way: the
        /// fence belongs to the Console's authentication.
        #[tokio::test]
        async fn a_revocation_ends_open_streams_and_refuses_requests_without_an_access_file() {
            a_revocation_ends_open_streams_and_refuses_requests(None).await;
        }

        /// A token without `exp` never lapses, but a revocation ends its
        /// stream and refuses its requests all the same; the principal is
        /// listed as non-expiring in `meta/status` (principal and flag only).
        #[tokio::test]
        async fn a_stream_opened_with_a_token_without_exp_ends_when_its_principal_is_revoked() {
            let (_temp_dir, _state_dir, runtime, app) = fenced_app_with(true, None).await;
            let unbounded = bearer_issued(ALICE, Some(now_seconds() - 60), None);
            let mut caller =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&unbounded)).await;
            let status = unified_rpc(&runtime, "meta/status", json!({})).await;
            assert_eq!(
                status["result"]["non_expiring_console_principals"],
                json!([{ "principal": ALICE, "non_expiring": true }]),
                "{status}"
            );
            runtime
                .console_session_fences()
                .revoke_sessions(ALICE, SystemTime::now())
                .expect("revoke");
            caller.until_end().await;
            assert_eq!(
                get_with(&app, "/console/experience", Some(&unbounded))
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED
            );
            let _ = runtime.mob_handle().stop().await;
        }

        /// Control: a revocation of another principal wakes the stream, which
        /// asks the verifier again and stays open.
        #[tokio::test]
        async fn a_revocation_of_another_principal_leaves_the_stream_open() {
            let (_temp_dir, _state_dir, runtime, app) = fenced_app_with(true, None).await;
            let token = current_bearer(ALICE);
            let mut caller =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&token)).await;
            runtime
                .console_session_fences()
                .revoke_sessions("carol@example.test", SystemTime::now())
                .expect("revoke");
            admin_send(&app, "router", "router-after-another-revocation").await;
            caller
                .until(
                    "router's frame after another principal's revocation",
                    frame_with("router", "router-after-another-revocation"),
                )
                .await;
            assert_eq!(
                get_with(&app, "/console/experience", Some(&token))
                    .await
                    .status(),
                StatusCode::OK
            );
            let _ = runtime.mob_handle().stop().await;
        }

        /// A host observes a Console human under the record the resolver
        /// verifies tokens against, a durable one here, and a revocation on
        /// the runtime's RPC surface refuses that evidence, as it refuses
        /// the human.
        #[tokio::test]
        async fn a_runtime_revocation_refuses_a_hosts_console_human_evidence() {
            use meerkat_core::approval::consent::ConsentEligibility as _;
            let (_temp_dir, _state_dir, runtime, _app) = fenced_app_with(true, None).await;
            let resolver = runtime.console_viewer_resolver(&decisions(true));
            assert!(resolver.session_fences().is_durable());
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                current_bearer(ALICE).parse().expect("bearer header"),
            );
            let human = resolver
                .resolve(&headers, &axum::http::Uri::from_static("/host/consent"))
                .and_then(|viewer| viewer.human)
                .expect("the resolver authenticates the human");
            let evidence = resolver
                .session_fences()
                .observe_current_human(&human)
                .expect("the human is current");
            assert!(evidence.check_current().is_ok());
            let revoked = unified_rpc(
                &runtime,
                "meta/console/revoke_sessions",
                json!({ "principal": ALICE }),
            )
            .await;
            assert!(revoked["error"].is_null(), "{revoked}");
            assert!(
                evidence.check_current().is_err(),
                "the revocation refuses the evidence"
            );
            assert!(human.current().is_err(), "and the human");
            let _ = runtime.mob_handle().stop().await;
        }

        /// The fence is written to its own file before it takes effect: a
        /// runtime that opens the same state directory later (a restart)
        /// refuses the revoked token, and an access file rewritten the way a
        /// binary without fences rewrites it in between changes nothing.
        #[tokio::test]
        async fn a_revocation_survives_a_restart_and_an_access_file_rewrite() {
            let (_temp_dir, state_dir, mut runtime, app) =
                fenced_app_with(true, Some(everyone_policy())).await;
            let old = current_bearer(ALICE);
            assert_eq!(
                get_with(&app, "/console/experience", Some(&old))
                    .await
                    .status(),
                StatusCode::OK
            );
            runtime
                .console_session_fences()
                .revoke_sessions(ALICE, SystemTime::now())
                .expect("revoke");
            let access_file = state_dir.path().join("access.toml");
            let (config, _) = everyone_policy().snapshot();
            std::fs::write(
                &access_file,
                toml::to_string(&*config).expect("serialize the access configuration"),
            )
            .expect("rewrite the access file");
            runtime.set_console_session_fences(
                meerkat_meta::ConsoleSessionFences::open_in_state_dir(state_dir.path())
                    .expect("reopen the session fence record"),
            );
            let restarted = runtime.build_reference_app_router(decisions(true));
            assert_eq!(
                get_with(&restarted, "/console/experience", Some(&old))
                    .await
                    .status(),
                StatusCode::UNAUTHORIZED,
                "the reopened record still refuses the revoked token"
            );
            let _ = runtime.mob_handle().stop().await;
        }

        /// A runtime without a durable record refuses the revocation, typed,
        /// rather than setting a fence a restart would drop.
        #[tokio::test]
        async fn a_revocation_without_a_durable_record_is_refused() {
            let (_temp_dir, runtime, app) = app_with(true, None, None).await;
            let refused = unified_rpc(
                &runtime,
                "meta/console/revoke_sessions",
                json!({ "principal": ALICE }),
            )
            .await;
            assert_eq!(refused["error"]["code"], json!(-32004), "{refused}");
            let token = current_bearer(ALICE);
            assert_eq!(
                get_with(&app, "/console/experience", Some(&token))
                    .await
                    .status(),
                StatusCode::OK,
                "nothing was revoked"
            );
            let _ = runtime.mob_handle().stop().await;
        }

        /// The timeline route resolves a volunteered token through the
        /// console's own request authentication: on a console that takes
        /// volunteered tokens, a timeline stream such a token identified ends
        /// when it lapses, and the reconnect with it is anonymous.
        #[tokio::test]
        async fn a_timeline_stream_opened_with_a_volunteered_token_ends_when_it_lapses() {
            let (_temp_dir, runtime, app) = app_with(false, Some(everyone_policy()), None).await;
            let token = LapsingToken::new(ALICE, 4);
            let mut caller =
                SseReader::open_with(&app, "/console/timeline/stream", Some(&token.authorization))
                    .await;
            ends_at_the_lapse(&mut caller, &token).await;
            let reconnect =
                get_with(&app, "/console/timeline/stream", Some(&token.authorization)).await;
            assert_eq!(reconnect.status(), StatusCode::OK, "decided as anonymous");
            let _ = runtime.mob_handle().stop().await;
        }
    }
}
