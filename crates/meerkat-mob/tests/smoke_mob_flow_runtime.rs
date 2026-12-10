#![cfg(all(feature = "integration-real-tests", not(target_arch = "wasm32")))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
//!
//! Live E2E smoke tests for the public flow runtime surface.
//!
//! These tests drive `MobHandle::run_flow(...)` through real API-backed members
//! and focus on frame-root flows with loops, sibling parallelism, and fanout.
//!
//! Run with:
//!   cargo test -p meerkat-mob --test smoke_mob_flow_runtime \
//!     --features integration-real-tests -- --ignored --nocapture

use indexmap::IndexMap;
use meerkat::{AgentFactory, Config, FactoryAgentBuilder};
use meerkat_core::{HandlingMode, Provider};
use meerkat_mob::definition::{
    BackendConfig, CollectionPolicy, ConditionExpr, DependencyMode, DispatchMode, FlowNodeSpec,
    FlowSpec, FlowStepSpec, FrameSpec, FrameStepSpec, LimitsSpec, OrchestratorConfig,
    RepeatUntilSpec, WiringRules,
};
use meerkat_mob::{
    AdaptiveLayerPhaseView, AdaptiveRunPhaseView, AdaptiveStopReasonView, AgentIdentity, FlowId,
    LoopId, MobBackendKind, MobBuilder, MobControlPrincipal, MobDefinition, MobHandle, MobId,
    MobRun, MobRunStatus, MobRuntimeMode, MobSessionService, MobStorage, MobpackCallableConfig,
    MobpackRunSpec, Profile, ProfileBinding, ProfileName, RuntimeBinding, SpawnMemberSpec, StepId,
    ToolConfig, run_mobpack_callable,
};
use meerkat_session::PersistentSessionService;
use meerkat_store::{JsonlStore, MemoryBlobStore, StoreAdapter};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tempfile::TempDir;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Duration, Instant, sleep};

mod support;
use support::{
    HostFixtureOptions, REAL_COMMS_TEST_LOCK, create_controlling_mob,
    create_controlling_mob_with_definition, reserve_loopback_port, send_peer_text,
    spawn_host_daemon_fixture, spawn_production_external_tcp_target, wait_until,
};

const REMOTE_MOB_LIVE_MODEL: &str = "claude-haiku-4-5-20251001";

fn first_env(vars: &[&str]) -> Option<String> {
    for name in vars {
        if let Ok(value) = std::env::var(name) {
            return Some(value);
        }
    }
    None
}

fn anthropic_api_key() -> Option<String> {
    first_env(&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"])
}

fn remote_mob_live_client_or_skip(test_name: &str) -> Option<Arc<dyn meerkat_client::LlmClient>> {
    let Some(api_key) = anthropic_api_key() else {
        eprintln!("Skipping {test_name}: RKAT_ANTHROPIC_API_KEY/ANTHROPIC_API_KEY is not set");
        return None;
    };
    Some(Arc::new(
        meerkat_client::AnthropicClient::new(api_key)
            .expect("build Anthropic client for remote-mob smoke"),
    ))
}

fn flow_runtime_smoke_concurrency_from_env(value: Option<&str>) -> usize {
    value
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(4)
}

fn flow_runtime_smoke_run_timeout() -> Duration {
    Duration::from_secs(
        std::env::var("MEERKAT_FLOW_RUNTIME_SMOKE_RUN_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(600),
    )
}

fn flow_runtime_smoke_semaphore() -> &'static Arc<Semaphore> {
    static SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEMAPHORE.get_or_init(|| {
        Arc::new(Semaphore::new(flow_runtime_smoke_concurrency_from_env(
            std::env::var("MEERKAT_FLOW_RUNTIME_SMOKE_CONCURRENCY")
                .ok()
                .as_deref(),
        )))
    })
}

async fn acquire_flow_runtime_smoke_permit(test_name: &str) -> OwnedSemaphorePermit {
    let available_before = flow_runtime_smoke_semaphore().available_permits();
    eprintln!(
        "Waiting for flow runtime smoke concurrency permit for {test_name} (available={available_before})"
    );
    let permit = flow_runtime_smoke_semaphore()
        .clone()
        .acquire_owned()
        .await
        .expect("flow runtime smoke semaphore should stay open");
    eprintln!("Acquired flow runtime smoke concurrency permit for {test_name}");
    permit
}

#[test]
fn flow_runtime_smoke_concurrency_defaults_to_bounded_parallelism() {
    assert_eq!(flow_runtime_smoke_concurrency_from_env(None), 4);
    assert_eq!(flow_runtime_smoke_concurrency_from_env(Some("0")), 4);
    assert_eq!(
        flow_runtime_smoke_concurrency_from_env(Some("not-a-number")),
        4
    );
    assert_eq!(flow_runtime_smoke_concurrency_from_env(Some("8")), 8);
}

fn openai_api_key() -> Option<String> {
    first_env(&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"])
}

fn gemini_api_key() -> Option<String> {
    first_env(&["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"])
}

fn default_gemini_flow_smoke_model() -> &'static str {
    meerkat_models::default_model(meerkat_core::Provider::Gemini)
        .expect("Gemini must have a catalog default model")
}

#[test]
fn flow_runtime_smoke_gemini_default_tracks_catalog() {
    assert_eq!(
        default_gemini_flow_smoke_model(),
        meerkat_models::default_model(meerkat_core::Provider::Gemini)
            .expect("Gemini must have a catalog default model")
    );
    assert_eq!(default_gemini_flow_smoke_model(), "gemini-4-neon");
}

#[derive(Clone, Debug)]
struct FlowSmokeModels {
    lead: String,
    worker: String,
    reviewer: String,
    analyst: String,
}

fn explicit_flow_smoke_model() -> Option<String> {
    std::env::var("FLOW_SMOKE_MODEL")
        .or_else(|_| std::env::var("SMOKE_MODEL"))
        .ok()
}

fn has_key_for_model(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    if lower.starts_with("claude-") {
        anthropic_api_key().is_some()
    } else if lower.starts_with("gpt-") || lower.starts_with("chatgpt-") {
        openai_api_key().is_some()
    } else if lower.starts_with("gemini-") {
        gemini_api_key().is_some()
    } else {
        anthropic_api_key().is_some() || openai_api_key().is_some() || gemini_api_key().is_some()
    }
}

fn flow_smoke_models() -> Option<FlowSmokeModels> {
    if let Some(model) = explicit_flow_smoke_model() {
        if has_key_for_model(&model) {
            return Some(FlowSmokeModels {
                lead: model.clone(),
                worker: model.clone(),
                reviewer: model.clone(),
                analyst: model,
            });
        }
        return None;
    }

    match (anthropic_api_key().is_some(), gemini_api_key().is_some()) {
        (true, true) => Some(FlowSmokeModels {
            lead: "claude-haiku-4-5-20251001".to_string(),
            worker: "claude-haiku-4-5-20251001".to_string(),
            reviewer: "claude-haiku-4-5-20251001".to_string(),
            analyst: default_gemini_flow_smoke_model().to_string(),
        }),
        (true, false) => Some(FlowSmokeModels {
            lead: "claude-haiku-4-5-20251001".to_string(),
            worker: "claude-haiku-4-5-20251001".to_string(),
            reviewer: "claude-haiku-4-5-20251001".to_string(),
            analyst: "claude-haiku-4-5-20251001".to_string(),
        }),
        (false, true) => Some(FlowSmokeModels {
            lead: default_gemini_flow_smoke_model().to_string(),
            worker: default_gemini_flow_smoke_model().to_string(),
            reviewer: default_gemini_flow_smoke_model().to_string(),
            analyst: default_gemini_flow_smoke_model().to_string(),
        }),
        (false, false) => None,
    }
}

fn flow_smoke_models_label(models: &FlowSmokeModels) -> String {
    format!(
        "lead={}, worker={}, reviewer={}, analyst={}",
        models.lead, models.worker, models.reviewer, models.analyst
    )
}

#[derive(Clone)]
struct FlowSmokePaths {
    user_config_root: PathBuf,
    runtime_root: PathBuf,
    project_root: PathBuf,
    context_root: PathBuf,
    sessions_root: PathBuf,
    mob_db_path: PathBuf,
}

impl FlowSmokePaths {
    fn new(root: &Path) -> Self {
        Self {
            user_config_root: root.join("user-config"),
            runtime_root: root.join("runtime-root"),
            project_root: root.join("project-root"),
            context_root: root.join("context-root"),
            sessions_root: root.join("sessions-jsonl"),
            mob_db_path: root.join("mob.db"),
        }
    }

    fn materialize_project_context(&self) {
        for root in [&self.project_root, &self.context_root] {
            fs::create_dir_all(root).expect("create flow smoke project/context root");
            fs::write(
                root.join("AGENTS.md"),
                "# Flow Runtime Smoke\n\nUse concise responses for live flow smoke tests.\n",
            )
            .expect("write flow smoke AGENTS.md");
        }
    }
}

fn smoke_factory(paths: &FlowSmokePaths) -> AgentFactory {
    AgentFactory::new(paths.runtime_root.join("factory-store"))
        .user_config_root(paths.user_config_root.clone())
        .runtime_root(paths.runtime_root.clone())
        .project_root(paths.project_root.clone())
        .context_root(paths.context_root.clone())
        .builtins(true)
        .comms(true)
}

fn persistent_service(
    paths: &FlowSmokePaths,
) -> Arc<PersistentSessionService<FactoryAgentBuilder>> {
    paths.materialize_project_context();
    let factory = smoke_factory(paths);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    let store = Arc::new(JsonlStore::new(paths.sessions_root.clone()));
    builder.default_session_store = Some(Arc::new(StoreAdapter::new(store.clone())));

    let store_dyn: Arc<dyn meerkat::SessionStore> = store;
    let runtime_store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::default());
    let blob_store: Arc<dyn meerkat_core::BlobStore> = Arc::new(MemoryBlobStore::default());
    Arc::new(PersistentSessionService::new(
        builder,
        32,
        store_dyn,
        runtime_store,
        blob_store,
    ))
}

fn flow_profile(model: &str, peer_description: &str) -> Profile {
    Profile {
        model_fallback: None,
        model: model.to_string(),
        provider: None,
        self_hosted_server_id: None,
        auth_binding: None,
        image_generation_provider: None,
        auto_compact_threshold: None,
        resume_overrides: Vec::new(),
        skills: vec![],
        tools: ToolConfig {
            comms: true,
            ..Default::default()
        },
        peer_description: peer_description.to_string(),
        external_addressable: true,
        backend: None,
        runtime_mode: MobRuntimeMode::TurnDriven,
        max_inline_peer_notifications: None,
        output_schema: None,
        provider_params: None,
        durable: false,
    }
}

fn json_step(role: &str, message: impl Into<String>) -> FlowStepSpec {
    FlowStepSpec {
        role: ProfileName::from(role),
        message: message.into().into(),
        depends_on: Vec::new(),
        dispatch_mode: DispatchMode::OneToOne,
        collection_policy: CollectionPolicy::Any,
        condition: None,
        timeout_ms: Some(120_000),
        expected_schema_ref: None,
        branch: None,
        depends_on_mode: DependencyMode::All,
        allowed_tools: None,
        blocked_tools: None,
        output_format: Some(meerkat_mob::definition::StepOutputFormat::Json),
        failure_policy: Default::default(),
    }
}

fn exact_json_message(value: Value) -> String {
    format!(
        "You are a deterministic flow smoke-test responder.\n\
Return raw JSON only. No markdown.\n\
Return exactly this JSON object and nothing else:\n{}",
        serde_json::to_string(&value).expect("serialize deterministic JSON value")
    )
}

fn exact_json_step(role: &str, value: Value) -> FlowStepSpec {
    json_step(role, exact_json_message(value))
}

fn remote_mob_overlay_probe_flow(expected: Value) -> FlowSpec {
    let mut step = exact_json_step("worker", expected);
    step.blocked_tools = Some(vec!["send_message".to_string()]);
    FlowSpec::new(
        Some("real provider-backed placed member round trip".to_string()),
        IndexMap::from([(StepId::from("probe"), step)]),
        None,
    )
}

fn remote_mob_constellation_flow() -> FlowSpec {
    let east = exact_json_step(
        "worker",
        serde_json::json!({
            "fragment": "MOON-ANCHOR-17",
            "vector": "east/β→γ",
            "done": true
        }),
    );
    let west = exact_json_step(
        "quiet-worker",
        serde_json::json!({
            "fragment": "TIDE-CIPHER-29",
            "vector": "west/δ→ε",
            "done": true
        }),
    );
    let mut join = json_step(
        "builtins-worker",
        r#"You are the final station in a deterministic remote-mob constellation.
Return raw JSON only. No markdown.
east_fragment={{steps.east.fragment}}
west_fragment={{steps.west.fragment}}
east_vector={{steps.east.vector}}
west_vector={{steps.west.vector}}
Return exactly:
{"constellation":"MOON-ANCHOR-17::TIDE-CIPHER-29","route":"east/β→γ + west/δ→ε => host-b","checksum":46,"done":true}"#,
    );
    join.depends_on = vec![StepId::from("east"), StepId::from("west")];

    FlowSpec::new(
        Some("two remote hosts fan out and a remote joiner folds the constellation".to_string()),
        IndexMap::from([
            (StepId::from("east"), east),
            (StepId::from("west"), west),
            (StepId::from("join"), join),
        ]),
        None,
    )
}

fn install_remote_mob_live_flow(
    definition: &mut MobDefinition,
    flow_id: &str,
    flow: FlowSpec,
    roles: &[&str],
) {
    for role in roles {
        let binding = definition
            .profiles
            .get_mut(&ProfileName::from(*role))
            .unwrap_or_else(|| panic!("remote-mob smoke profile {role} exists"));
        let ProfileBinding::Inline(profile) = binding else {
            panic!("remote-mob smoke profile {role} must be inline");
        };
        profile.model = REMOTE_MOB_LIVE_MODEL.to_string();
        profile.provider = Some(Provider::Anthropic);
    }
    definition.flows.insert(FlowId::from(flow_id), flow);
}

fn exact_json_step_with_condition(
    role: &str,
    value: Value,
    condition: ConditionExpr,
) -> FlowStepSpec {
    let mut step = exact_json_step(role, value);
    step.condition = Some(condition);
    step
}

fn with_branch(mut step: FlowStepSpec, branch: &str) -> FlowStepSpec {
    step.branch = Some(meerkat_mob::BranchId::from(branch));
    step
}

fn condition_eq(path: impl Into<String>, value: Value) -> ConditionExpr {
    ConditionExpr::Eq {
        path: path.into(),
        value,
    }
}

fn condition_not_eq(path: impl Into<String>, value: Value) -> ConditionExpr {
    ConditionExpr::Not {
        expr: Box::new(condition_eq(path, value)),
    }
}

fn frame_step(step_id: &str, depends_on: Vec<&str>) -> FlowNodeSpec {
    FlowNodeSpec::Step(FrameStepSpec {
        step_id: StepId::from(step_id),
        depends_on: depends_on
            .into_iter()
            .map(meerkat_mob::FlowNodeId::from)
            .collect(),
        depends_on_mode: DependencyMode::All,
        branch: None,
        failure_policy: Default::default(),
    })
}

fn repeat_until_node(
    loop_id: &str,
    depends_on: Vec<&str>,
    body: FrameSpec,
    until_path: &str,
    max_iterations: u32,
) -> FlowNodeSpec {
    FlowNodeSpec::RepeatUntil(RepeatUntilSpec {
        loop_id: LoopId::from(loop_id),
        depends_on: depends_on
            .into_iter()
            .map(meerkat_mob::FlowNodeId::from)
            .collect(),
        depends_on_mode: DependencyMode::All,
        body,
        until: ConditionExpr::Eq {
            path: until_path.to_string(),
            value: serde_json::json!(true),
        },
        max_iterations,
        failure_policy: Default::default(),
    })
}

fn repeat_until_node_any(
    loop_id: &str,
    depends_on: Vec<&str>,
    body: FrameSpec,
    until_path: &str,
    max_iterations: u32,
) -> FlowNodeSpec {
    FlowNodeSpec::RepeatUntil(RepeatUntilSpec {
        loop_id: LoopId::from(loop_id),
        depends_on: depends_on
            .into_iter()
            .map(meerkat_mob::FlowNodeId::from)
            .collect(),
        depends_on_mode: DependencyMode::Any,
        body,
        until: ConditionExpr::Eq {
            path: until_path.to_string(),
            value: serde_json::json!(true),
        },
        max_iterations,
        failure_policy: Default::default(),
    })
}

fn insert_two_phase_steps(
    steps: &mut IndexMap<StepId, FlowStepSpec>,
    loop_id: &str,
    first_step_id: &str,
    second_step_id: &str,
    role: &str,
    first_value: Value,
    second_value: Value,
) {
    let first_path = format!("loops.{loop_id}.iterations.0.steps.{first_step_id}.done");
    steps.insert(
        StepId::from(first_step_id),
        exact_json_step_with_condition(
            role,
            first_value,
            condition_not_eq(first_path.clone(), serde_json::json!(false)),
        ),
    );
    steps.insert(StepId::from(second_step_id), {
        let mut step = exact_json_step_with_condition(
            role,
            second_value,
            condition_eq(first_path, serde_json::json!(false)),
        );
        step.depends_on = vec![StepId::from(first_step_id)];
        step
    });
}

fn prompt_prior_toggle_step(
    role: &str,
    prior_expr: &str,
    first_value: Value,
    second_value: Value,
) -> FlowStepSpec {
    let first_json =
        serde_json::to_string(&first_value).expect("serialize first persisted-loop value");
    let second_json =
        serde_json::to_string(&second_value).expect("serialize second persisted-loop value");
    json_step(
        role,
        format!(
            "You are a deterministic loop-body responder.\n\
Return raw JSON only. No markdown.\n\
prior_value={{{{{prior_expr}}}}}\n\
If prior_value is null, return exactly:\n\
{first_json}\n\
Otherwise return exactly:\n\
{second_json}"
        ),
    )
}

fn flow_definition(models: &FlowSmokeModels) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("lead"),
        ProfileBinding::Inline(Box::new(flow_profile(&models.lead, "Lead flow responder"))),
    );
    profiles.insert(
        ProfileName::from("worker"),
        ProfileBinding::Inline(Box::new(flow_profile(
            &models.worker,
            "Worker flow responder",
        ))),
    );
    profiles.insert(
        ProfileName::from("reviewer"),
        ProfileBinding::Inline(Box::new(flow_profile(
            &models.reviewer,
            "Reviewer flow responder",
        ))),
    );
    profiles.insert(
        ProfileName::from("analyst"),
        ProfileBinding::Inline(Box::new(flow_profile(
            &models.analyst,
            "Analyst flow responder",
        ))),
    );

    let mut flows = BTreeMap::new();
    flows.insert(
        FlowId::from("fanout_review_loop"),
        build_fanout_review_loop_flow(),
    );
    flows.insert(
        FlowId::from("dual_loops_join"),
        build_dual_loops_join_flow(),
    );
    flows.insert(
        FlowId::from("branch_then_review_loop"),
        build_branch_then_review_loop_flow(),
    );
    flows.insert(
        FlowId::from("parallel_body_siblings_join"),
        build_parallel_body_siblings_join_flow(),
    );
    flows.insert(
        FlowId::from("nested_outer_inner_loop"),
        build_nested_outer_inner_loop_flow(),
    );
    flows.insert(
        FlowId::from("fanin_after_parallel_loops"),
        build_fanin_after_parallel_loops_flow(),
    );
    flows.insert(
        FlowId::from("conditional_skip_inside_body_loop"),
        build_conditional_skip_inside_body_loop_flow(),
    );
    flows.insert(
        FlowId::from("three_way_branch_loop_audit"),
        build_three_way_branch_loop_audit_flow(),
    );
    flows.insert(
        FlowId::from("sequential_loop_chain"),
        build_sequential_loop_chain_flow(),
    );
    flows.insert(
        FlowId::from("three_sibling_loops_join"),
        build_three_sibling_loops_join_flow(),
    );
    flows.insert(
        FlowId::from("outer_branch_inner_loop"),
        build_outer_branch_inner_loop_flow(),
    );
    flows.insert(FlowId::from("maximal_matrix"), build_maximal_matrix_flow());
    flows.insert(
        FlowId::from("persisted_branch_parallel_review_loop"),
        build_persisted_branch_parallel_review_loop_flow(),
    );
    flows.insert(
        FlowId::from("persisted_dual_loops_fanin"),
        build_persisted_dual_loops_fanin_flow(),
    );
    flows.insert(
        FlowId::from("persisted_sequential_loop_chain"),
        build_persisted_sequential_loop_chain_flow(),
    );
    flows.insert(
        FlowId::from("persisted_three_sibling_loops_join"),
        build_persisted_three_sibling_loops_join_flow(),
    );
    flows.insert(
        FlowId::from("persisted_branch_dual_loops_audit"),
        build_persisted_branch_dual_loops_audit_flow(),
    );

    let mut definition = MobDefinition::explicit(MobId::from("flow-runtime-smoke"));
    definition.orchestrator = Some(OrchestratorConfig {
        profile: ProfileName::from("lead"),
    });
    definition.profiles = profiles;
    definition.wiring = WiringRules::default();
    definition.backend = BackendConfig::default();
    definition.flows = flows;
    definition.limits = Some(LimitsSpec {
        max_flow_duration_ms: Some(300_000),
        max_step_retries: Some(0),
        max_orphaned_turns: Some(8),
        cancel_grace_timeout_ms: Some(1_500),
        max_active_nodes: Some(4),
        max_active_frames: Some(4),
        max_frame_depth: Some(4),
    });
    definition
}

fn adaptive_marquee_policy(model: &str) -> Vec<u8> {
    format!(
        r#"allowed_model_classes = ["{model}"]
allowed_tool_classes = ["comms"]
allowed_skill_classes = []
allowed_auth_bindings = []
allow_inline_profiles = false

[limits]
max_depth = 3
max_total_decisions = 4
max_repair_attempts = 1
max_layer_failures = 1
max_attempts_per_layer = 1
max_members_per_layer = 2
max_total_spawned_members = 4
max_active_members = 2
max_retained_layer_mobs = 1
max_wall_clock_ms = 180000
max_aggregate_tokens = 200000
max_aggregate_tool_calls = 100
"#
    )
    .into_bytes()
}

fn adaptive_marquee_schema_files() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        (
            "schemas/registry.json".to_string(),
            br#"{"adaptive-finding":"schemas/adaptive-finding.schema.json"}"#.to_vec(),
        ),
        (
            "schemas/adaptive-finding.schema.json".to_string(),
            br#"{"type":"object","required":["marker","verdict"],"properties":{"marker":{"type":"string","const":"ADAPTIVE-FLOW-MARQUEE"},"verdict":{"type":"string","const":"layer-ok"}},"additionalProperties":false}"#.to_vec(),
        ),
    ])
}

fn adaptive_layer_run_decision_message() -> String {
    let decision = serde_json::json!({
        "decision": "run_layer",
        "reason": "adaptive flow runtime marquee should provision one child layer",
        "plan": {
            "id": "marquee",
            "objective": "Return raw JSON only. No markdown. Return exactly {\"marker\":\"ADAPTIVE-FLOW-MARQUEE\",\"verdict\":\"layer-ok\"}.",
            "shape": { "kind": "solo" },
            "collector": {
                "profile": "worker",
                "output_schema": { "registry": "adaptive-finding" }
            },
            "activation_params": {}
        }
    });
    format!(
        "Return raw JSON only. No markdown. This is the first adaptive planning turn; \
return exactly this LayerDecision object:\n{}",
        serde_json::to_string_pretty(&decision).expect("serialize adaptive run-layer decision")
    )
}

fn adaptive_finish_decision_message() -> String {
    r#"Return raw JSON only. No markdown.
The previous adaptive layer result is {{params.previous_layer_result}}.
Return exactly:
{
  "decision": "finish",
  "reason": "adaptive flow runtime marquee consumed the prior layer result",
  "result": {
    "result": {
      "marker": "{{params.previous_layer_result.marker}}",
      "verdict": "{{params.previous_layer_result.verdict}}",
      "summary": "adaptive-flow-marquee-ok"
    }
  }
}"#
    .to_string()
}

fn adaptive_planning_step(role: &str, message: impl Into<String>) -> FlowStepSpec {
    let mut step = json_step(role, message);
    // Two required planner turns plus the compiled Solo child's 30-second
    // default must fit inside the adaptive policy's single 180-second budget,
    // leaving 30 seconds for admission, authority, and cleanup mechanics.
    step.timeout_ms = Some(60_000);
    step
}

fn build_adaptive_marquee_control_flow() -> FlowSpec {
    let mut steps = IndexMap::new();

    let mut run_layer = adaptive_planning_step("flowmaster", adaptive_layer_run_decision_message());
    run_layer.condition = Some(condition_eq(
        "params.previous_layer_result",
        serde_json::Value::Null,
    ));
    steps.insert(StepId::from("run_layer"), run_layer);

    let mut finish = adaptive_planning_step("flowmaster", adaptive_finish_decision_message());
    finish.condition = Some(condition_not_eq(
        "params.previous_layer_result",
        serde_json::Value::Null,
    ));
    steps.insert(StepId::from("finish"), finish);

    FlowSpec::new(
        Some("Adaptive flow runtime marquee planner".to_string()),
        steps,
        None,
    )
}

fn adaptive_marquee_definition(models: &FlowSmokeModels) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("flowmaster"),
        ProfileBinding::Inline(Box::new(flow_profile(
            &models.lead,
            "Adaptive FlowMaster planner",
        ))),
    );
    profiles.insert(
        ProfileName::from("worker"),
        ProfileBinding::Inline(Box::new(flow_profile(
            &models.lead,
            "Adaptive layer worker",
        ))),
    );

    let mut flows = BTreeMap::new();
    flows.insert(FlowId::from("plan"), build_adaptive_marquee_control_flow());

    let mut definition = MobDefinition::explicit(MobId::from("adaptive-flow-runtime-marquee"));
    definition.orchestrator = Some(OrchestratorConfig {
        profile: ProfileName::from("flowmaster"),
    });
    definition.profiles = profiles;
    definition.wiring = WiringRules::default();
    definition.backend = BackendConfig::default();
    definition.flows = flows;
    definition.limits = Some(LimitsSpec {
        max_flow_duration_ms: Some(300_000),
        max_step_retries: Some(0),
        max_orphaned_turns: Some(4),
        cancel_grace_timeout_ms: Some(1_500),
        max_active_nodes: Some(2),
        max_active_frames: Some(2),
        max_frame_depth: Some(2),
    });
    definition
}

fn build_fanout_review_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();

    let mut gather = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown and no extra prose.
Topic={{params.topic}}
Return an object with exactly these keys:
- "topic": the exact topic string
- "source": a short label of 1-2 words
- "fact": one short observation about the topic
- "done": true"#,
    );
    gather.dispatch_mode = DispatchMode::FanOut;
    gather.collection_policy = CollectionPolicy::All;
    steps.insert(StepId::from("gather"), gather);

    steps.insert(
        StepId::from("stabilize"),
        json_step(
            "worker",
            r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Gathered inputs={{steps.gather}}
Return exactly:
{"summary":"gather stabilized","done":true}"#,
        ),
    );

    steps.insert(
        StepId::from("parallel_note"),
        json_step(
            "lead",
            r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly:
{"note":"parallel sibling complete","done":true}"#,
        ),
    );

    steps.insert(
        StepId::from("draft"),
        json_step(
            "worker",
            r#"You are a deterministic loop-body responder.
Return raw JSON only. No markdown.
topic={{params.topic}}
prior_review={{loops.review_loop.iterations.0.steps.review.approved}}
If prior_review is null, return exactly:
{"attempt":1,"draft":"first pass","needs_revision":true,"review_approved":false,"review_done":false,"review_summary":"needs one revision"}
Otherwise return exactly:
{"attempt":2,"draft":"revised pass","needs_revision":false,"review_approved":true,"review_done":true,"review_summary":"approved on second pass"}"#,
        ),
    );

    let mut review = json_step(
        "reviewer",
        r#"You are a deterministic review responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"approved": {{steps.draft.review_approved}}, "done": {{steps.draft.review_done}}, "summary": "{{steps.draft.review_summary}}"}"#,
    );
    review.depends_on = vec![StepId::from("draft")];
    steps.insert(StepId::from("review"), review);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
review_summary={{steps.review.summary}}
parallel_note={{steps.parallel_note.note}}
Return exactly:
{"final_message":"approved on second pass with parallel sibling complete","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("parallel_note"), StepId::from("review")];
    steps.insert(StepId::from("finalize"), finalize);

    let review_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("draft-node"),
                frame_step("draft", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("review-node"),
                frame_step("review", vec!["draft-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("gather-node"),
                frame_step("gather", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("stabilize-node"),
                frame_step("stabilize", vec!["gather-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("parallel-note-node"),
                frame_step("parallel_note", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("review-loop-node"),
                repeat_until_node(
                    "review_loop",
                    vec!["stabilize-node", "parallel-note-node"],
                    review_body,
                    "steps.review.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-node"),
                frame_step("finalize", vec!["review-loop-node", "parallel-note-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("fanout + sibling + review loop smoke".to_string()),
        steps,
        Some(root),
    )
}

fn build_dual_loops_join_flow() -> FlowSpec {
    let mut steps = IndexMap::new();

    steps.insert(
        StepId::from("left"),
        json_step(
            "worker",
            r#"You are a deterministic loop-body responder.
Return raw JSON only. No markdown.
prior_done={{loops.left_loop.iterations.0.steps.left.done}}
If prior_done is null, return exactly:
{"done":false,"attempt":1,"path":"left-first"}
Otherwise return exactly:
{"done":true,"attempt":2,"path":"left-second"}"#,
        ),
    );
    steps.insert(
        StepId::from("right"),
        json_step(
            "reviewer",
            r#"You are a deterministic loop-body responder.
Return raw JSON only. No markdown.
prior_done={{loops.right_loop.iterations.0.steps.right.done}}
If prior_done is null, return exactly:
{"done":false,"attempt":1,"path":"right-first"}
Otherwise return exactly:
{"done":true,"attempt":2,"path":"right-second"}"#,
        ),
    );
    let mut join = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
left_path={{steps.left.path}}
right_path={{steps.right.path}}
Return exactly:
{"final_message":"joined left-second and right-second","done":true}"#,
    );
    join.depends_on = vec![StepId::from("left"), StepId::from("right")];
    steps.insert(StepId::from("join"), join);

    let left_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("left-body-node"),
            frame_step("left", vec![]),
        )]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("right-body-node"),
            frame_step("right", vec![]),
        )]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("left-loop-node"),
                repeat_until_node("left_loop", vec![], left_body, "steps.left.done", 3),
            ),
            (
                meerkat_mob::FlowNodeId::from("right-loop-node"),
                repeat_until_node("right_loop", vec![], right_body, "steps.right.done", 3),
            ),
            (
                meerkat_mob::FlowNodeId::from("join-node"),
                frame_step("join", vec!["left-loop-node", "right-loop-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("dual sibling loops with downstream join smoke".to_string()),
        steps,
        Some(root),
    )
}

fn build_branch_then_review_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("critical_route"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"critical","done":true}),
                condition_eq("params.severity", serde_json::json!("critical")),
            ),
            "severity_route",
        ),
    );
    steps.insert(
        StepId::from("minor_route"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"minor","done":true}),
                condition_eq("params.severity", serde_json::json!("minor")),
            ),
            "severity_route",
        ),
    );
    insert_two_phase_steps(
        &mut steps,
        "branch_review_loop",
        "revise_first",
        "revise_second",
        "reviewer",
        serde_json::json!({"done":false,"stage":"revise-first"}),
        serde_json::json!({"done":true,"stage":"revise-second"}),
    );
    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"selected":"{{steps.minor_route.route}}","revision":"{{steps.revise_second.stage}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("minor_route"), StepId::from("revise_second")];
    steps.insert(StepId::from("finalize_branch_loop"), finalize);

    let review_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("revise-first-node"),
                frame_step("revise_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("revise-second-node"),
                frame_step("revise_second", vec!["revise-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("critical-route-node"),
                frame_step("critical_route", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("minor-route-node"),
                frame_step("minor_route", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("branch-review-loop-node"),
                repeat_until_node_any(
                    "branch_review_loop",
                    vec!["critical-route-node", "minor-route-node"],
                    review_body,
                    "steps.revise_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-branch-loop-node"),
                frame_step("finalize_branch_loop", vec!["branch-review-loop-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("branch winner feeding a two-pass review loop".to_string()),
        steps,
        Some(root),
    )
}

fn build_parallel_body_siblings_join_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "parallel_body_loop",
        "left_first",
        "left_second",
        "worker",
        serde_json::json!({"done":false,"left":"L1"}),
        serde_json::json!({"done":true,"left":"L2"}),
    );
    insert_two_phase_steps(
        &mut steps,
        "parallel_body_loop",
        "right_first",
        "right_second",
        "reviewer",
        serde_json::json!({"done":false,"right":"R1"}),
        serde_json::json!({"done":true,"right":"R2"}),
    );

    let mut body_join = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"done":true,"tag":"join-final","left":"{{steps.left_second.left}}","right":"{{steps.right_second.right}}"}"#,
    );
    body_join.depends_on = vec![StepId::from("left_second"), StepId::from("right_second")];
    steps.insert(StepId::from("body_join"), body_join);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"left":"{{steps.left_second.left}}","right":"{{steps.right_second.right}}","join":"{{steps.body_join.tag}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("left_second"),
        StepId::from("right_second"),
        StepId::from("body_join"),
    ];
    steps.insert(StepId::from("finalize_parallel_body"), finalize);

    let body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("left-first-node"),
                frame_step("left_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("right-first-node"),
                frame_step("right_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("left-second-node"),
                frame_step("left_second", vec!["left-first-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("right-second-node"),
                frame_step("right_second", vec!["right-first-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("body-join-node"),
                frame_step("body_join", vec!["left-second-node", "right-second-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("parallel-body-loop-node"),
                repeat_until_node(
                    "parallel_body_loop",
                    vec![],
                    body,
                    "steps.body_join.done",
                    2,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-parallel-body-node"),
                frame_step("finalize_parallel_body", vec!["parallel-body-loop-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("parallel loop-body siblings with per-iteration join".to_string()),
        steps,
        Some(root),
    )
}

fn build_nested_outer_inner_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "inner_loop",
        "inner_first",
        "inner_second",
        "worker",
        serde_json::json!({"done":false,"inner":"inner-1"}),
        serde_json::json!({"done":true,"inner":"inner-2"}),
    );
    insert_two_phase_steps(
        &mut steps,
        "outer_loop",
        "outer_first",
        "outer_second",
        "lead",
        serde_json::json!({"done":false,"outer":"outer-1"}),
        serde_json::json!({"done":true,"outer":"outer-2"}),
    );
    steps
        .get_mut(&StepId::from("outer_first"))
        .expect("outer_first")
        .depends_on
        .push(StepId::from("inner_second"));
    steps
        .get_mut(&StepId::from("outer_second"))
        .expect("outer_second")
        .depends_on
        .push(StepId::from("inner_second"));

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"outer":"{{steps.outer_second.outer}}","inner":"{{steps.inner_second.inner}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("outer_second"), StepId::from("inner_second")];
    steps.insert(StepId::from("finalize_nested_loop"), finalize);

    let inner_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("inner-first-node"),
                frame_step("inner_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("inner-second-node"),
                frame_step("inner_second", vec!["inner-first-node"]),
            ),
        ]),
    };

    let outer_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("inner-loop-node"),
                repeat_until_node(
                    "inner_loop",
                    vec![],
                    inner_body,
                    "steps.inner_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("outer-first-node"),
                frame_step("outer_first", vec!["inner-loop-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("outer-second-node"),
                frame_step("outer_second", vec!["outer-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("outer-loop-node"),
                repeat_until_node(
                    "outer_loop",
                    vec![],
                    outer_body,
                    "steps.outer_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-nested-loop-node"),
                frame_step("finalize_nested_loop", vec!["outer-loop-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("nested outer/inner loop smoke".to_string()),
        steps,
        Some(root),
    )
}

fn build_fanin_after_parallel_loops_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "fanin_left_loop",
        "fanin_left_first",
        "fanin_left_second",
        "worker",
        serde_json::json!({"done":false,"left":"left-1"}),
        serde_json::json!({"done":true,"left":"left-2"}),
    );
    insert_two_phase_steps(
        &mut steps,
        "fanin_right_loop",
        "fanin_right_first",
        "fanin_right_second",
        "reviewer",
        serde_json::json!({"done":false,"right":"right-1"}),
        serde_json::json!({"done":true,"right":"right-2"}),
    );

    let mut audit = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"audit","left":"{{steps.fanin_left_second.left}}","right":"{{steps.fanin_right_second.right}}","done":true}"#,
    );
    audit.dispatch_mode = DispatchMode::FanIn;
    audit.collection_policy = CollectionPolicy::All;
    audit.depends_on = vec![
        StepId::from("fanin_left_second"),
        StepId::from("fanin_right_second"),
    ];
    steps.insert(StepId::from("fanin_audit"), audit);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"{{steps.fanin_audit.0.output.kind}}","left":"{{steps.fanin_audit.0.output.left}}","right":"{{steps.fanin_audit.0.output.right}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("fanin_audit")];
    steps.insert(StepId::from("finalize_fanin"), finalize);

    let left_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("fanin-left-first-node"),
                frame_step("fanin_left_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("fanin-left-second-node"),
                frame_step("fanin_left_second", vec!["fanin-left-first-node"]),
            ),
        ]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("fanin-right-first-node"),
                frame_step("fanin_right_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("fanin-right-second-node"),
                frame_step("fanin_right_second", vec!["fanin-right-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("fanin-left-loop-node"),
                repeat_until_node(
                    "fanin_left_loop",
                    vec![],
                    left_body,
                    "steps.fanin_left_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("fanin-right-loop-node"),
                repeat_until_node(
                    "fanin_right_loop",
                    vec![],
                    right_body,
                    "steps.fanin_right_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("fanin-audit-node"),
                frame_step(
                    "fanin_audit",
                    vec!["fanin-left-loop-node", "fanin-right-loop-node"],
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-fanin-node"),
                frame_step("finalize_fanin", vec!["fanin-audit-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("parallel loops feeding a fan-in aggregate".to_string()),
        steps,
        Some(root),
    )
}

fn build_conditional_skip_inside_body_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "conditional_body_loop",
        "tick_first",
        "tick_second",
        "worker",
        serde_json::json!({"done":false,"phase":"phase-1"}),
        serde_json::json!({"done":true,"phase":"phase-2"}),
    );
    steps.insert(
        StepId::from("optional_path"),
        exact_json_step_with_condition(
            "reviewer",
            serde_json::json!({"done":true,"path":"optional"}),
            condition_eq("params.mode", serde_json::json!("optional")),
        ),
    );
    steps.insert(
        StepId::from("fallback_path"),
        exact_json_step_with_condition(
            "reviewer",
            serde_json::json!({"done":true,"path":"fallback"}),
            condition_eq("params.mode", serde_json::json!("fallback")),
        ),
    );

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"path":"{{steps.fallback_path.path}}","phase":"{{steps.tick_second.phase}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("fallback_path"), StepId::from("tick_second")];
    steps.insert(StepId::from("finalize_conditional_body"), finalize);

    let body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("tick-first-node"),
                frame_step("tick_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("tick-second-node"),
                frame_step("tick_second", vec!["tick-first-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("optional-path-node"),
                frame_step("optional_path", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("fallback-path-node"),
                frame_step("fallback_path", vec![]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("conditional-body-loop-node"),
                repeat_until_node(
                    "conditional_body_loop",
                    vec![],
                    body,
                    "steps.tick_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-conditional-body-node"),
                frame_step(
                    "finalize_conditional_body",
                    vec!["conditional-body-loop-node"],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("conditional skip behavior inside a body loop".to_string()),
        steps,
        Some(root),
    )
}

fn build_three_way_branch_loop_audit_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("alpha_route"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"alpha","done":true}),
                condition_eq("params.route", serde_json::json!("alpha")),
            ),
            "branch_pick",
        ),
    );
    steps.insert(
        StepId::from("beta_route"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"beta","done":true}),
                condition_eq("params.route", serde_json::json!("beta")),
            ),
            "branch_pick",
        ),
    );
    steps.insert(
        StepId::from("gamma_route"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"gamma","done":true}),
                condition_eq("params.route", serde_json::json!("gamma")),
            ),
            "branch_pick",
        ),
    );
    insert_two_phase_steps(
        &mut steps,
        "branch_audit_loop",
        "audit_first",
        "audit_second",
        "reviewer",
        serde_json::json!({"done":false,"phase":"audit-1"}),
        serde_json::json!({"done":true,"phase":"audit-2"}),
    );

    let mut branch_audit = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"branch-audit","route":"{{steps.gamma_route.route}}","phase":"{{steps.audit_second.phase}}","done":true}"#,
    );
    branch_audit.dispatch_mode = DispatchMode::FanOut;
    branch_audit.collection_policy = CollectionPolicy::All;
    branch_audit.depends_on = vec![StepId::from("gamma_route"), StepId::from("audit_second")];
    steps.insert(StepId::from("branch_audit"), branch_audit);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"route":"{{steps.gamma_route.route}}","phase":"{{steps.audit_second.phase}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("branch_audit")];
    steps.insert(StepId::from("finalize_three_way_branch"), finalize);

    let body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("audit-first-node"),
                frame_step("audit_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("audit-second-node"),
                frame_step("audit_second", vec!["audit-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("alpha-route-node"),
                frame_step("alpha_route", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("beta-route-node"),
                frame_step("beta_route", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("gamma-route-node"),
                frame_step("gamma_route", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("branch-audit-loop-node"),
                repeat_until_node_any(
                    "branch_audit_loop",
                    vec!["alpha-route-node", "beta-route-node", "gamma-route-node"],
                    body,
                    "steps.audit_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("branch-audit-node"),
                frame_step("branch_audit", vec!["branch-audit-loop-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-three-way-branch-node"),
                frame_step("finalize_three_way_branch", vec!["branch-audit-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("three-way branch feeding a review loop and analyst audit".to_string()),
        steps,
        Some(root),
    )
}

fn build_sequential_loop_chain_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "chain_left_loop",
        "chain_left_first",
        "chain_left_second",
        "worker",
        serde_json::json!({"done":false,"left":"left-1"}),
        serde_json::json!({"done":true,"left":"left-2"}),
    );
    steps.insert(
        StepId::from("chain_bridge"),
        exact_json_step("lead", serde_json::json!({"bridge":"handoff","done":true})),
    );
    insert_two_phase_steps(
        &mut steps,
        "chain_right_loop",
        "chain_right_first",
        "chain_right_second",
        "reviewer",
        serde_json::json!({"done":false,"right":"right-1"}),
        serde_json::json!({"done":true,"right":"right-2"}),
    );

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"left":"{{steps.chain_left_second.left}}","bridge":"{{steps.chain_bridge.bridge}}","right":"{{steps.chain_right_second.right}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("chain_left_second"),
        StepId::from("chain_bridge"),
        StepId::from("chain_right_second"),
    ];
    steps.insert(StepId::from("finalize_sequential_chain"), finalize);

    let left_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("chain-left-first-node"),
                frame_step("chain_left_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("chain-left-second-node"),
                frame_step("chain_left_second", vec!["chain-left-first-node"]),
            ),
        ]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("chain-right-first-node"),
                frame_step("chain_right_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("chain-right-second-node"),
                frame_step("chain_right_second", vec!["chain-right-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("chain-left-loop-node"),
                repeat_until_node(
                    "chain_left_loop",
                    vec![],
                    left_body,
                    "steps.chain_left_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("chain-bridge-node"),
                frame_step("chain_bridge", vec!["chain-left-loop-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("chain-right-loop-node"),
                repeat_until_node(
                    "chain_right_loop",
                    vec!["chain-bridge-node"],
                    right_body,
                    "steps.chain_right_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-sequential-chain-node"),
                frame_step("finalize_sequential_chain", vec!["chain-right-loop-node"]),
            ),
        ]),
    };

    FlowSpec::new(
        Some("one loop feeding a bridge that feeds a second loop".to_string()),
        steps,
        Some(root),
    )
}

fn build_three_sibling_loops_join_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    insert_two_phase_steps(
        &mut steps,
        "alpha_loop",
        "alpha_first",
        "alpha_second",
        "worker",
        serde_json::json!({"done":false,"alpha":"A1"}),
        serde_json::json!({"done":true,"alpha":"A2"}),
    );
    insert_two_phase_steps(
        &mut steps,
        "beta_loop",
        "beta_first",
        "beta_second",
        "reviewer",
        serde_json::json!({"done":false,"beta":"B1"}),
        serde_json::json!({"done":true,"beta":"B2"}),
    );
    insert_two_phase_steps(
        &mut steps,
        "gamma_loop",
        "gamma_first",
        "gamma_second",
        "lead",
        serde_json::json!({"done":false,"gamma":"G1"}),
        serde_json::json!({"done":true,"gamma":"G2"}),
    );

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"alpha":"{{steps.alpha_second.alpha}}","beta":"{{steps.beta_second.beta}}","gamma":"{{steps.gamma_second.gamma}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("alpha_second"),
        StepId::from("beta_second"),
        StepId::from("gamma_second"),
    ];
    steps.insert(StepId::from("finalize_three_sibling_loops"), finalize);

    let alpha_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("alpha-first-node"),
                frame_step("alpha_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("alpha-second-node"),
                frame_step("alpha_second", vec!["alpha-first-node"]),
            ),
        ]),
    };
    let beta_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("beta-first-node"),
                frame_step("beta_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("beta-second-node"),
                frame_step("beta_second", vec!["beta-first-node"]),
            ),
        ]),
    };
    let gamma_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("gamma-first-node"),
                frame_step("gamma_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("gamma-second-node"),
                frame_step("gamma_second", vec!["gamma-first-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("alpha-loop-node"),
                repeat_until_node(
                    "alpha_loop",
                    vec![],
                    alpha_body,
                    "steps.alpha_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("beta-loop-node"),
                repeat_until_node("beta_loop", vec![], beta_body, "steps.beta_second.done", 3),
            ),
            (
                meerkat_mob::FlowNodeId::from("gamma-loop-node"),
                repeat_until_node(
                    "gamma_loop",
                    vec![],
                    gamma_body,
                    "steps.gamma_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-three-sibling-loops-node"),
                frame_step(
                    "finalize_three_sibling_loops",
                    vec!["alpha-loop-node", "beta-loop-node", "gamma-loop-node"],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("three sibling loops converging in a downstream join".to_string()),
        steps,
        Some(root),
    )
}

fn build_outer_branch_inner_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("route_red"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"red","done":true}),
                condition_eq("params.route", serde_json::json!("red")),
            ),
            "outer_route",
        ),
    );
    steps.insert(
        StepId::from("route_blue"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"blue","done":true}),
                condition_eq("params.route", serde_json::json!("blue")),
            ),
            "outer_route",
        ),
    );
    insert_two_phase_steps(
        &mut steps,
        "branch_inner_loop",
        "branch_inner_first",
        "branch_inner_second",
        "reviewer",
        serde_json::json!({"done":false,"inner":"inner-1"}),
        serde_json::json!({"done":true,"inner":"inner-2"}),
    );
    steps.insert(
        StepId::from("outer_branch_gate"),
        exact_json_step(
            "lead",
            serde_json::json!({"outer":"outer-branch","done":true}),
        ),
    );
    steps
        .get_mut(&StepId::from("outer_branch_gate"))
        .expect("outer_branch_gate")
        .depends_on
        .push(StepId::from("branch_inner_second"));

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"route":"{{steps.route_blue.route}}","outer":"{{steps.outer_branch_gate.outer}}","inner":"{{steps.branch_inner_second.inner}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("route_blue"),
        StepId::from("outer_branch_gate"),
        StepId::from("branch_inner_second"),
    ];
    steps.insert(StepId::from("finalize_outer_branch_inner"), finalize);

    let inner_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("branch-inner-first-node"),
                frame_step("branch_inner_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("branch-inner-second-node"),
                frame_step("branch_inner_second", vec!["branch-inner-first-node"]),
            ),
        ]),
    };
    let outer_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("branch-inner-loop-node"),
                repeat_until_node(
                    "branch_inner_loop",
                    vec![],
                    inner_body,
                    "steps.branch_inner_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("outer-branch-gate-node"),
                frame_step("outer_branch_gate", vec!["branch-inner-loop-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("route-red-node"),
                frame_step("route_red", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("route-blue-node"),
                frame_step("route_blue", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("outer-branch-loop-node"),
                repeat_until_node_any(
                    "outer_branch_loop",
                    vec!["route-red-node", "route-blue-node"],
                    outer_body,
                    "steps.outer_branch_gate.done",
                    2,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-outer-branch-inner-node"),
                frame_step(
                    "finalize_outer_branch_inner",
                    vec!["outer-branch-loop-node"],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("root branch feeding an outer loop that hosts an inner loop".to_string()),
        steps,
        Some(root),
    )
}

fn build_maximal_matrix_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("matrix_primary"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"primary","done":true}),
                condition_eq("params.route", serde_json::json!("primary")),
            ),
            "matrix_route",
        ),
    );
    steps.insert(
        StepId::from("matrix_secondary"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"secondary","done":true}),
                condition_eq("params.route", serde_json::json!("secondary")),
            ),
            "matrix_route",
        ),
    );

    let mut matrix_gather = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"matrix-gather","done":true}"#,
    );
    matrix_gather.dispatch_mode = DispatchMode::FanOut;
    matrix_gather.collection_policy = CollectionPolicy::All;
    steps.insert(StepId::from("matrix_gather"), matrix_gather);

    steps.insert(
        StepId::from("matrix_parallel_note"),
        exact_json_step(
            "lead",
            serde_json::json!({"note":"parallel-note","done":true}),
        ),
    );
    insert_two_phase_steps(
        &mut steps,
        "matrix_inner_loop",
        "matrix_inner_first",
        "matrix_inner_second",
        "reviewer",
        serde_json::json!({"done":false,"inner":"inner-1"}),
        serde_json::json!({"done":true,"inner":"inner-2"}),
    );
    steps.insert(
        StepId::from("matrix_body_side"),
        exact_json_step(
            "worker",
            serde_json::json!({"side":"body-side","done":true}),
        ),
    );

    let mut matrix_body_join = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"join":"body-join","inner":"{{steps.matrix_inner_second.inner}}","side":"{{steps.matrix_body_side.side}}","done":true}"#,
    );
    matrix_body_join.depends_on = vec![
        StepId::from("matrix_inner_second"),
        StepId::from("matrix_body_side"),
    ];
    steps.insert(StepId::from("matrix_body_join"), matrix_body_join);

    let mut matrix_fanin = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"matrix-audit","route":"{{steps.matrix_secondary.route}}","join":"{{steps.matrix_body_join.join}}","done":true}"#,
    );
    matrix_fanin.dispatch_mode = DispatchMode::FanIn;
    matrix_fanin.collection_policy = CollectionPolicy::All;
    matrix_fanin.depends_on = vec![
        StepId::from("matrix_secondary"),
        StepId::from("matrix_body_join"),
    ];
    steps.insert(StepId::from("matrix_fanin"), matrix_fanin);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"route":"{{steps.matrix_secondary.route}}","note":"{{steps.matrix_parallel_note.note}}","join":"{{steps.matrix_body_join.join}}","audit":"{{steps.matrix_fanin.0.output.kind}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("matrix_secondary"),
        StepId::from("matrix_parallel_note"),
        StepId::from("matrix_body_join"),
        StepId::from("matrix_fanin"),
    ];
    steps.insert(StepId::from("finalize_maximal_matrix"), finalize);

    let inner_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("matrix-inner-first-node"),
                frame_step("matrix_inner_first", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-inner-second-node"),
                frame_step("matrix_inner_second", vec!["matrix-inner-first-node"]),
            ),
        ]),
    };
    let outer_body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("matrix-inner-loop-node"),
                repeat_until_node(
                    "matrix_inner_loop",
                    vec![],
                    inner_body,
                    "steps.matrix_inner_second.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-body-side-node"),
                frame_step("matrix_body_side", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-body-join-node"),
                frame_step(
                    "matrix_body_join",
                    vec!["matrix-inner-loop-node", "matrix-body-side-node"],
                ),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("matrix-primary-node"),
                frame_step("matrix_primary", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-secondary-node"),
                frame_step("matrix_secondary", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-gather-node"),
                frame_step("matrix_gather", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-parallel-note-node"),
                frame_step("matrix_parallel_note", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-outer-loop-node"),
                repeat_until_node_any(
                    "matrix_outer_loop",
                    vec!["matrix-primary-node", "matrix-secondary-node"],
                    outer_body,
                    "steps.matrix_body_join.done",
                    2,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("matrix-fanin-node"),
                frame_step(
                    "matrix_fanin",
                    vec![
                        "matrix-secondary-node",
                        "matrix-gather-node",
                        "matrix-outer-loop-node",
                        "matrix-parallel-note-node",
                    ],
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-maximal-matrix-node"),
                frame_step("finalize_maximal_matrix", vec!["matrix-fanin-node"]),
            ),
        ]),
    };

    FlowSpec {
        description: Some(
            "branch + fanout + nested loop + fanin + parallel sibling maximal smoke".to_string(),
        ),
        steps,
        root,
    }
}

fn build_persisted_branch_parallel_review_loop_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("persist_route_high"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"high","done":true}),
                condition_eq("params.route", serde_json::json!("high")),
            ),
            "persist_route_pick",
        ),
    );
    steps.insert(
        StepId::from("persist_route_low"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"low","done":true}),
                condition_eq("params.route", serde_json::json!("low")),
            ),
            "persist_route_pick",
        ),
    );
    steps.insert(
        StepId::from("persist_parallel_note"),
        exact_json_step(
            "lead",
            serde_json::json!({"note":"persist-note","done":true}),
        ),
    );
    steps.insert(
        StepId::from("persist_review"),
        prompt_prior_toggle_step(
            "reviewer",
            "loops.persisted_branch_review_loop.iterations.0.steps.persist_review.done",
            serde_json::json!({"done":false,"attempt":1,"stage":"review-1","approved":false}),
            serde_json::json!({"done":true,"attempt":2,"stage":"review-2","approved":true}),
        ),
    );
    let mut persist_echo = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"echo":"{{steps.persist_review.stage}}","route":"{{steps.persist_route_low.route}}","done":true}"#,
    );
    persist_echo.depends_on = vec![
        StepId::from("persist_review"),
        StepId::from("persist_route_low"),
    ];
    steps.insert(StepId::from("persist_review_echo"), persist_echo);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"route":"{{steps.persist_route_low.route}}","echo":"{{steps.persist_review_echo.echo}}","note":"{{steps.persist_parallel_note.note}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("persist_route_low"),
        StepId::from("persist_review_echo"),
        StepId::from("persist_parallel_note"),
    ];
    steps.insert(StepId::from("finalize_persisted_branch_review"), finalize);

    let body = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-review-node"),
                frame_step("persist_review", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-review-echo-node"),
                frame_step("persist_review_echo", vec!["persist-review-node"]),
            ),
        ]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-route-high-node"),
                frame_step("persist_route_high", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-route-low-node"),
                frame_step("persist_route_low", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-parallel-note-node"),
                frame_step("persist_parallel_note", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-branch-review-loop-node"),
                repeat_until_node_any(
                    "persisted_branch_review_loop",
                    vec!["persist-route-high-node", "persist-route-low-node"],
                    body,
                    "steps.persist_review.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-persisted-branch-review-node"),
                frame_step(
                    "finalize_persisted_branch_review",
                    vec![
                        "persist-branch-review-loop-node",
                        "persist-parallel-note-node",
                    ],
                ),
            ),
        ]),
    };

    FlowSpec {
        description: Some(
            "branch + sibling note + persisted two-iteration review loop".to_string(),
        ),
        steps,
        root,
    }
}

fn build_persisted_dual_loops_fanin_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("persist_left"),
        prompt_prior_toggle_step(
            "worker",
            "loops.persisted_left_loop.iterations.0.steps.persist_left.done",
            serde_json::json!({"done":false,"attempt":1,"left":"left-a"}),
            serde_json::json!({"done":true,"attempt":2,"left":"left-b"}),
        ),
    );
    steps.insert(
        StepId::from("persist_right"),
        prompt_prior_toggle_step(
            "reviewer",
            "loops.persisted_right_loop.iterations.0.steps.persist_right.done",
            serde_json::json!({"done":false,"attempt":1,"right":"right-a"}),
            serde_json::json!({"done":true,"attempt":2,"right":"right-b"}),
        ),
    );
    let mut audit = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"persisted-fanin","left":"{{steps.persist_left.left}}","right":"{{steps.persist_right.right}}","done":true}"#,
    );
    audit.dispatch_mode = DispatchMode::FanIn;
    audit.collection_policy = CollectionPolicy::All;
    audit.depends_on = vec![StepId::from("persist_left"), StepId::from("persist_right")];
    steps.insert(StepId::from("persist_fanin_audit"), audit);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"{{steps.persist_fanin_audit.0.output.kind}}","left":"{{steps.persist_fanin_audit.0.output.left}}","right":"{{steps.persist_fanin_audit.0.output.right}}","done":true}"#,
    );
    finalize.depends_on = vec![StepId::from("persist_fanin_audit")];
    steps.insert(StepId::from("finalize_persisted_dual_fanin"), finalize);

    let left_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-left-body-node"),
            frame_step("persist_left", vec![]),
        )]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-right-body-node"),
            frame_step("persist_right", vec![]),
        )]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-left-loop-node"),
                repeat_until_node(
                    "persisted_left_loop",
                    vec![],
                    left_body,
                    "steps.persist_left.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-right-loop-node"),
                repeat_until_node(
                    "persisted_right_loop",
                    vec![],
                    right_body,
                    "steps.persist_right.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-fanin-audit-node"),
                frame_step(
                    "persist_fanin_audit",
                    vec!["persist-left-loop-node", "persist-right-loop-node"],
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-persisted-dual-fanin-node"),
                frame_step(
                    "finalize_persisted_dual_fanin",
                    vec!["persist-fanin-audit-node"],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("two persisted loops feeding a fan-in aggregate".to_string()),
        steps,
        Some(root),
    )
}

fn build_persisted_sequential_loop_chain_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("persist_chain_left"),
        prompt_prior_toggle_step(
            "worker",
            "loops.persisted_chain_left_loop.iterations.0.steps.persist_chain_left.done",
            serde_json::json!({"done":false,"attempt":1,"left":"left-pass-1"}),
            serde_json::json!({"done":true,"attempt":2,"left":"left-pass-2"}),
        ),
    );
    steps.insert(
        StepId::from("persist_chain_bridge"),
        exact_json_step(
            "lead",
            serde_json::json!({"bridge":"bridge-pass","done":true}),
        ),
    );
    steps.insert(
        StepId::from("persist_chain_right"),
        prompt_prior_toggle_step(
            "reviewer",
            "loops.persisted_chain_right_loop.iterations.0.steps.persist_chain_right.done",
            serde_json::json!({"done":false,"attempt":1,"right":"right-pass-1"}),
            serde_json::json!({"done":true,"attempt":2,"right":"right-pass-2"}),
        ),
    );
    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"left":"{{steps.persist_chain_left.left}}","bridge":"{{steps.persist_chain_bridge.bridge}}","right":"{{steps.persist_chain_right.right}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("persist_chain_left"),
        StepId::from("persist_chain_bridge"),
        StepId::from("persist_chain_right"),
    ];
    steps.insert(StepId::from("finalize_persisted_chain"), finalize);

    let left_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-chain-left-body-node"),
            frame_step("persist_chain_left", vec![]),
        )]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-chain-right-body-node"),
            frame_step("persist_chain_right", vec![]),
        )]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-chain-left-loop-node"),
                repeat_until_node(
                    "persisted_chain_left_loop",
                    vec![],
                    left_body,
                    "steps.persist_chain_left.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-chain-bridge-node"),
                frame_step("persist_chain_bridge", vec!["persist-chain-left-loop-node"]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-chain-right-loop-node"),
                repeat_until_node(
                    "persisted_chain_right_loop",
                    vec!["persist-chain-bridge-node"],
                    right_body,
                    "steps.persist_chain_right.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-persisted-chain-node"),
                frame_step(
                    "finalize_persisted_chain",
                    vec!["persist-chain-right-loop-node"],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("sequential chain of two persisted loops".to_string()),
        steps,
        Some(root),
    )
}

fn build_persisted_three_sibling_loops_join_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("persist_alpha"),
        prompt_prior_toggle_step(
            "worker",
            "loops.persisted_alpha_loop.iterations.0.steps.persist_alpha.done",
            serde_json::json!({"done":false,"attempt":1,"alpha":"alpha-1"}),
            serde_json::json!({"done":true,"attempt":2,"alpha":"alpha-2"}),
        ),
    );
    steps.insert(
        StepId::from("persist_beta"),
        prompt_prior_toggle_step(
            "reviewer",
            "loops.persisted_beta_loop.iterations.0.steps.persist_beta.done",
            serde_json::json!({"done":false,"attempt":1,"beta":"beta-1"}),
            serde_json::json!({"done":true,"attempt":2,"beta":"beta-2"}),
        ),
    );
    steps.insert(
        StepId::from("persist_gamma"),
        prompt_prior_toggle_step(
            "lead",
            "loops.persisted_gamma_loop.iterations.0.steps.persist_gamma.done",
            serde_json::json!({"done":false,"attempt":1,"gamma":"gamma-1"}),
            serde_json::json!({"done":true,"attempt":2,"gamma":"gamma-2"}),
        ),
    );
    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"alpha":"{{steps.persist_alpha.alpha}}","beta":"{{steps.persist_beta.beta}}","gamma":"{{steps.persist_gamma.gamma}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("persist_alpha"),
        StepId::from("persist_beta"),
        StepId::from("persist_gamma"),
    ];
    steps.insert(StepId::from("finalize_persisted_three_loops"), finalize);

    let alpha_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-alpha-body-node"),
            frame_step("persist_alpha", vec![]),
        )]),
    };
    let beta_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-beta-body-node"),
            frame_step("persist_beta", vec![]),
        )]),
    };
    let gamma_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-gamma-body-node"),
            frame_step("persist_gamma", vec![]),
        )]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-alpha-loop-node"),
                repeat_until_node(
                    "persisted_alpha_loop",
                    vec![],
                    alpha_body,
                    "steps.persist_alpha.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-beta-loop-node"),
                repeat_until_node(
                    "persisted_beta_loop",
                    vec![],
                    beta_body,
                    "steps.persist_beta.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-gamma-loop-node"),
                repeat_until_node(
                    "persisted_gamma_loop",
                    vec![],
                    gamma_body,
                    "steps.persist_gamma.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-persisted-three-loops-node"),
                frame_step(
                    "finalize_persisted_three_loops",
                    vec![
                        "persist-alpha-loop-node",
                        "persist-beta-loop-node",
                        "persist-gamma-loop-node",
                    ],
                ),
            ),
        ]),
    };

    FlowSpec::new(
        Some("three sibling persisted loops with downstream join".to_string()),
        steps,
        Some(root),
    )
}

fn build_persisted_branch_dual_loops_audit_flow() -> FlowSpec {
    let mut steps = IndexMap::new();
    steps.insert(
        StepId::from("persist_audit_route_primary"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"primary","done":true}),
                condition_eq("params.route", serde_json::json!("primary")),
            ),
            "persist_audit_route",
        ),
    );
    steps.insert(
        StepId::from("persist_audit_route_secondary"),
        with_branch(
            exact_json_step_with_condition(
                "worker",
                serde_json::json!({"route":"secondary","done":true}),
                condition_eq("params.route", serde_json::json!("secondary")),
            ),
            "persist_audit_route",
        ),
    );
    steps.insert(
        StepId::from("persist_audit_left"),
        prompt_prior_toggle_step(
            "worker",
            "loops.persisted_audit_left_loop.iterations.0.steps.persist_audit_left.done",
            serde_json::json!({"done":false,"attempt":1,"left":"audit-left-1"}),
            serde_json::json!({"done":true,"attempt":2,"left":"audit-left-2"}),
        ),
    );
    steps.insert(
        StepId::from("persist_audit_right"),
        prompt_prior_toggle_step(
            "reviewer",
            "loops.persisted_audit_right_loop.iterations.0.steps.persist_audit_right.done",
            serde_json::json!({"done":false,"attempt":1,"right":"audit-right-1"}),
            serde_json::json!({"done":true,"attempt":2,"right":"audit-right-2"}),
        ),
    );
    let mut audit = json_step(
        "analyst",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"kind":"persist-audit","route":"{{steps.persist_audit_route_secondary.route}}","left":"{{steps.persist_audit_left.left}}","right":"{{steps.persist_audit_right.right}}","done":true}"#,
    );
    audit.dispatch_mode = DispatchMode::FanOut;
    audit.collection_policy = CollectionPolicy::All;
    audit.depends_on = vec![
        StepId::from("persist_audit_route_secondary"),
        StepId::from("persist_audit_left"),
        StepId::from("persist_audit_right"),
    ];
    steps.insert(StepId::from("persist_branch_loop_audit"), audit);

    let mut finalize = json_step(
        "lead",
        r#"You are a deterministic flow smoke-test responder.
Return raw JSON only. No markdown.
Return exactly this JSON object and nothing else:
{"route":"{{steps.persist_audit_route_secondary.route}}","left":"{{steps.persist_audit_left.left}}","right":"{{steps.persist_audit_right.right}}","done":true}"#,
    );
    finalize.depends_on = vec![
        StepId::from("persist_audit_route_secondary"),
        StepId::from("persist_branch_loop_audit"),
    ];
    steps.insert(StepId::from("finalize_persist_branch_dual_audit"), finalize);

    let left_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-audit-left-body-node"),
            frame_step("persist_audit_left", vec![]),
        )]),
    };
    let right_body = FrameSpec {
        nodes: IndexMap::from([(
            meerkat_mob::FlowNodeId::from("persist-audit-right-body-node"),
            frame_step("persist_audit_right", vec![]),
        )]),
    };

    let root = FrameSpec {
        nodes: IndexMap::from([
            (
                meerkat_mob::FlowNodeId::from("persist-audit-route-primary-node"),
                frame_step("persist_audit_route_primary", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-audit-route-secondary-node"),
                frame_step("persist_audit_route_secondary", vec![]),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-audit-left-loop-node"),
                repeat_until_node_any(
                    "persisted_audit_left_loop",
                    vec![
                        "persist-audit-route-primary-node",
                        "persist-audit-route-secondary-node",
                    ],
                    left_body,
                    "steps.persist_audit_left.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-audit-right-loop-node"),
                repeat_until_node_any(
                    "persisted_audit_right_loop",
                    vec![
                        "persist-audit-route-primary-node",
                        "persist-audit-route-secondary-node",
                    ],
                    right_body,
                    "steps.persist_audit_right.done",
                    3,
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("persist-branch-loop-audit-node"),
                frame_step(
                    "persist_branch_loop_audit",
                    vec![
                        "persist-audit-left-loop-node",
                        "persist-audit-right-loop-node",
                    ],
                ),
            ),
            (
                meerkat_mob::FlowNodeId::from("finalize-persist-branch-dual-audit-node"),
                frame_step(
                    "finalize_persist_branch_dual_audit",
                    vec!["persist-branch-loop-audit-node"],
                ),
            ),
        ]),
    };

    FlowSpec {
        description: Some(
            "branch-gated sibling persisted loops feeding an analyst fanout".to_string(),
        ),
        steps,
        root,
    }
}

async fn setup_flow_mob(
    models: &FlowSmokeModels,
) -> (MobHandle, Arc<dyn MobSessionService>, TempDir) {
    let temp = TempDir::new().expect("temp dir");
    let paths = FlowSmokePaths::new(temp.path());

    let session_service = persistent_service(&paths);
    let mob_service: Arc<dyn MobSessionService> = session_service.clone();
    let runtime_adapter = mob_service
        .acquire_runtime_adapter(None)
        .expect("acquire runtime authority")
        .expect("persistent flow smoke service should expose a runtime adapter");
    let storage =
        MobStorage::persistent(&paths.mob_db_path).expect("create persistent mob storage");

    let handle = MobBuilder::new(flow_definition(models), storage)
        .with_session_service(mob_service.clone())
        .with_runtime_adapter(runtime_adapter)
        .create()
        .await
        .expect("create flow smoke mob");

    handle
        .spawn_spec(SpawnMemberSpec::new("lead", AgentIdentity::from("lead-1")))
        .await
        .expect("spawn lead");
    handle
        .spawn_spec(SpawnMemberSpec::new(
            "worker",
            AgentIdentity::from("worker-1"),
        ))
        .await
        .expect("spawn worker");
    handle
        .spawn_spec(SpawnMemberSpec::new(
            "reviewer",
            AgentIdentity::from("reviewer-1"),
        ))
        .await
        .expect("spawn reviewer");
    handle
        .spawn_spec(SpawnMemberSpec::new(
            "analyst",
            AgentIdentity::from("analyst-1"),
        ))
        .await
        .expect("spawn analyst-1");
    handle
        .spawn_spec(SpawnMemberSpec::new(
            "analyst",
            AgentIdentity::from("analyst-2"),
        ))
        .await
        .expect("spawn analyst-2");

    (handle, mob_service, temp)
}

// `ProductionExternalTcpTarget`, `spawn_production_external_tcp_target`, and
// `reserve_loopback_port` moved to the shared fixture module
// `tests/support/mod.rs` (multi-host mobs phase 2, Lane W4) so deterministic
// lanes can compose the production-drain external target too. This file
// consumes the shared fixture; the composition is byte-for-byte the same.

#[cfg(not(target_arch = "wasm32"))]
fn external_tcp_smoke_definition(
    mob_id: MobId,
    bind_address: String,
    advertised_address: String,
) -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        ProfileName::from("lead"),
        ProfileBinding::Inline(Box::new(Profile {
            model_fallback: None,
            model: "claude-haiku-4-5-20251001".to_string(),
            provider: None,
            self_hosted_server_id: None,
            auth_binding: None,
            image_generation_provider: None,
            auto_compact_threshold: None,
            resume_overrides: Vec::new(),
            skills: vec![],
            tools: ToolConfig {
                comms: true,
                mob: true,
                ..ToolConfig::default()
            },
            peer_description: "External TCP smoke target".to_string(),
            external_addressable: true,
            backend: Some(MobBackendKind::External),
            runtime_mode: MobRuntimeMode::TurnDriven,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        })),
    );

    let mut definition = MobDefinition::explicit(mob_id);
    definition.orchestrator = Some(OrchestratorConfig {
        profile: ProfileName::from("lead"),
    });
    definition.profiles = profiles;
    definition.backend = BackendConfig {
        default: MobBackendKind::External,
        external: Some(meerkat_mob::definition::ExternalBackendConfig {
            address_base: "tcp://127.0.0.1".to_string(),
            supervisor_bridge: Some(meerkat_mob::definition::SupervisorBridgeEndpointConfig {
                bind_address: Some(bind_address),
                advertised_address: Some(advertised_address),
            }),
        }),
    };
    definition
}

async fn wait_for_run_terminal(handle: &MobHandle, run_id: &meerkat_mob::RunId) -> MobRun {
    let deadline = Instant::now() + flow_runtime_smoke_run_timeout();
    loop {
        let run = handle
            .flow_status(run_id.clone())
            .await
            .expect("flow_status should succeed")
            .expect("run should exist");
        if meerkat_mob::mob_machine_run_status_is_terminal(&run.run_id, &run.status)
            .expect("MobMachine terminality classifier should accept run status")
        {
            return run;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for flow run {run_id} to finish; last run snapshot: {run:?}"
        );
        sleep(Duration::from_millis(500)).await;
    }
}

fn completed_root_output<'a>(run: &'a MobRun, step_id: &str) -> &'a Value {
    run.root_step_outputs
        .get(&StepId::from(step_id))
        .unwrap_or_else(|| panic!("missing root_step_outputs entry for {step_id}: {run:?}"))
}

fn loop_iterations<'a>(run: &'a MobRun, loop_id: &str) -> &'a Vec<IndexMap<StepId, Value>> {
    run.loop_iteration_outputs
        .get(&LoopId::from(loop_id))
        .unwrap_or_else(|| panic!("missing loop outputs for {loop_id}: {run:?}"))
}

fn count_loop_iterations(run: &MobRun, loop_id: &str) -> usize {
    let loop_instance_ids: BTreeSet<_> = run
        .loops
        .iter()
        .filter(|(_, snapshot)| snapshot.kernel_state.loop_id == loop_id)
        .map(|(instance_id, _)| instance_id.clone())
        .collect();
    assert!(
        !loop_instance_ids.is_empty(),
        "missing loop snapshot for logical loop_id={loop_id}: {run:?}"
    );
    run.loop_iteration_ledger
        .iter()
        .filter(|entry| loop_instance_ids.contains(&entry.loop_instance_id))
        .count()
}

fn count_loop_step_outputs(run: &MobRun, loop_id: &str, step_id: &str) -> usize {
    loop_iterations(run, loop_id)
        .iter()
        .filter(|iteration| iteration.contains_key(&StepId::from(step_id)))
        .count()
}

fn completed_count(run: &MobRun, step_id: &str) -> usize {
    run.step_ledger
        .iter()
        .filter(|entry| {
            entry.step_id == step_id && entry.status == meerkat_mob::StepRunStatus::Completed
        })
        .count()
}

fn skipped_count(run: &MobRun, step_id: &str) -> usize {
    run.step_ledger
        .iter()
        .filter(|entry| {
            entry.step_id == step_id && entry.status == meerkat_mob::StepRunStatus::Skipped
        })
        .count()
}

fn assert_completed_without_failures(run: &MobRun, label: &str) {
    assert_eq!(
        run.status,
        MobRunStatus::Completed,
        "{label} should complete: {run:?}"
    );
    assert!(
        run.failure_ledger.is_empty(),
        "{label} should not record failures: {run:?}"
    );
}

async fn assert_remote_member_materialized(
    controlling: &support::ControllingMob,
    fixture: &support::HostDaemonFixture,
    host_id: &str,
    member: &str,
) {
    let identity = AgentIdentity::from(member);
    let snapshot = controlling
        .handle
        .member_status(&identity)
        .await
        .unwrap_or_else(|error| panic!("member status for {member}: {error}"));
    assert_eq!(
        snapshot.placement.as_deref(),
        Some(host_id),
        "{member} must remain explicitly placed on its remote host"
    );

    let record = fixture
        .host_binding_record(controlling.mob_id.as_ref())
        .await;
    let row = record
        .materialized
        .get(member)
        .unwrap_or_else(|| panic!("owning host must durably materialize {member}: {record:?}"));
    assert!(
        fixture.member_session_exists(&row.session_id).await,
        "owning host must persist {member}'s remote session"
    );

    let remote_session = meerkat_core::SessionId::parse(&row.session_id)
        .unwrap_or_else(|error| panic!("remote session id for {member} parses: {error}"));
    assert!(
        meerkat_core::service::SessionService::read(controlling.service.as_ref(), &remote_session,)
            .await
            .is_err(),
        "the controlling service must not own {member}'s remote session"
    );
}

async fn assert_remote_member_history(
    controlling: &support::ControllingMob,
    host_id: &str,
    member: &str,
    marker: &str,
) {
    let history = controlling
        .handle
        .member_history(
            MobControlPrincipal::Owner,
            AgentIdentity::from(member),
            None,
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("remote history for {member}: {error}"));
    assert_eq!(
        history
            .placement
            .as_ref()
            .map(|placement| placement.as_str()),
        Some(host_id),
        "history for {member} must be served by the owning remote host"
    );
    assert!(
        history.page.message_count >= 2,
        "remote turn for {member} must persist user and assistant messages: {history:?}"
    );
    let rendered = serde_json::to_string(&history.page)
        .unwrap_or_else(|error| panic!("serialize remote history for {member}: {error}"));
    assert!(
        rendered.contains(marker),
        "remote history for {member} must contain marker {marker}: {rendered}"
    );
}

async fn wait_for_remote_mob_smoke_drain(
    controlling: &support::ControllingMob,
    fixtures: &[&support::HostDaemonFixture],
) {
    wait_until("remote turn obligations to drain", || async {
        controlling
            .handle
            .remote_turn_obligations_observation()
            .is_empty()
    })
    .await;

    let mob_id = controlling.mob_id.to_string();
    for fixture in fixtures {
        wait_until("remote host turn-outcome journal to drain", || async {
            fixture.turn_outcome_rows(&mob_id).await.is_empty()
        })
        .await;
    }
}

/// Phase 4 §9/§10.4 — route-install obligations are RETAINED across a
/// member-host partition and drained by the explicit retry verb once the
/// host returns at the same identity/address over its durable truth.
///
/// Deterministic local-resource row (no live providers): real host-daemon
/// composition over real loopback TCP; the partition is a full daemon
/// quiesce with durable truth retained (`HostDaemonFixture::partition`).
/// The deterministic T-W1..T-W4 rows in `cross_host_wiring.rs` remain the
/// regression gate; this row pins the §9 partition observable end to end.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "lane:e2e-system"]
async fn e2e_mob_host_partition_retains_route_install_obligations() {
    const CONVERGE_WAIT: Duration = Duration::from_mins(1);
    async fn wait_for<F, Fut>(what: &str, mut predicate: F)
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        tokio::time::timeout(CONVERGE_WAIT, async {
            loop {
                if predicate().await {
                    return;
                }
                sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
    }

    let _guard = REAL_COMMS_TEST_LOCK.lock().await;
    let fixture = spawn_host_daemon_fixture(
        HostFixtureOptions::named("partition-route-installs-host-b").with_member_build(),
    )
    .await
    .expect("spawn member-build host fixture");
    let controlling = create_controlling_mob("e2e-partition-route-installs").await;
    let report = controlling.bind_fixture(&fixture).await;
    let mob_id = controlling.mob_id.to_string();

    controlling
        .handle
        .spawn_spec(SpawnMemberSpec::new("worker", "a1"))
        .await
        .expect("spawn local a1");
    controlling
        .spawn_placed("worker", "b2", &report.host_id)
        .await
        .expect("b2 materializes on host B");

    // Positive control: a live-host wire converges with no obligations.
    controlling
        .handle
        .wire(AgentIdentity::from("a1"), AgentIdentity::from("b2"))
        .await
        .expect("live-host wire converges");
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    assert!(
        installs.complete && installs.outstanding.is_empty(),
        "no outstanding obligations against the live host: {installs:?}"
    );
    let b2_row = fixture
        .host_binding_record(&mob_id)
        .await
        .materialized
        .get("b2")
        .cloned()
        .expect("b2 materialized row");

    // PARTITION: quiesce the daemon, retaining durable truth + address.
    let partitioned = fixture.partition().await;

    // A cross-host wire during the partition commits the edge (Ok — fail
    // closed, never fail quiet) and RETAINS the install obligation.
    controlling
        .handle
        .spawn_spec(SpawnMemberSpec::new("worker", "a2"))
        .await
        .expect("spawn local a2 while partitioned");
    controlling
        .handle
        .wire(AgentIdentity::from("a2"), AgentIdentity::from("b2"))
        .await
        .expect("wire during the partition commits the edge and records the obligation");
    let installs = controlling
        .handle
        .route_installs()
        .await
        .expect("route installs projection");
    assert!(
        !installs.complete,
        "the partitioned install must stay outstanding: {installs:?}"
    );
    assert!(
        installs
            .outstanding
            .iter()
            .any(|obligation| obligation.edge_a == "a2" && obligation.edge_b == "b2"),
        "the obligation names the (a2, b2) edge: {installs:?}"
    );
    // Membership and the wiring graph are UNCHANGED by the partition.
    let a2_entry = controlling
        .handle
        .get_member(&AgentIdentity::from("a2"))
        .await
        .expect("get a2")
        .expect("a2 present");
    assert!(
        a2_entry.wired_to.contains(&AgentIdentity::from("b2")),
        "the committed edge survives the partition"
    );

    // HEAL: the daemon returns at the same identity/address over its durable
    // truth (boot revival recomposes b2; revived members hold no peer trust
    // rows until the retry re-installs them).
    let fixture = partitioned.restore().await;
    controlling
        .handle
        .drive_route_installs()
        .await
        .expect("drive drains the retained obligation after the partition heals");
    wait_for("route-install obligations to drain", || async {
        let installs = controlling
            .handle
            .route_installs()
            .await
            .expect("route installs projection");
        installs.complete && installs.outstanding.is_empty()
    })
    .await;

    // The healed edge is usable: REAL delivery, receiver-acked.
    let a2_session = controlling
        .member_session_id(&AgentIdentity::from("a2"))
        .await;
    let a2_runtime = controlling.member_comms_runtime(&a2_session).await;
    let b2_runtime = fixture.member_comms_runtime(&b2_row.session_id).await;
    let b2_peer = b2_runtime.peer_id().expect("b2 peer id");
    let a2_peer = a2_runtime.peer_id().expect("a2 peer id");
    wait_for("b2's trust row for a2 to be installed", || async {
        fixture
            .member_trusts_peer(&b2_row.session_id, &a2_peer.to_string())
            .await
    })
    .await;
    let receipt = send_peer_text(&a2_runtime, b2_peer, "post-partition delivery")
        .await
        .expect("a2 -> b2 delivers after the partition heals");
    assert!(
        matches!(
            receipt,
            meerkat_core::SendReceipt::PeerMessageSent {
                delivery: meerkat_core::comms::PeerDeliveryOutcome::Acked
                    | meerkat_core::comms::PeerDeliveryOutcome::VolatileHandedOff,
                ..
            }
        ),
        "post-heal delivery must be receiver-acked, got {receipt:?}"
    );

    fixture.shutdown().await;
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_external_tcp_production_drain_bind_and_turn_smoke() {
    let temp = TempDir::new().expect("temp dir");
    let paths = FlowSmokePaths::new(temp.path());
    let mob_id = MobId::from(format!(
        "external-tcp-production-drain-smoke-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let supervisor_port = reserve_loopback_port();
    let supervisor_advertised_address = format!("tcp://127.0.0.1:{supervisor_port}");
    let definition = external_tcp_smoke_definition(
        mob_id.clone(),
        format!("0.0.0.0:{supervisor_port}"),
        supervisor_advertised_address.clone(),
    );
    let session_service = persistent_service(&paths);
    let mob_service: Arc<dyn MobSessionService> = session_service.clone();
    let runtime_adapter = mob_service
        .acquire_runtime_adapter(None)
        .expect("acquire runtime authority")
        .expect("persistent smoke service should expose a runtime adapter");
    let storage =
        MobStorage::persistent(&paths.mob_db_path).expect("create persistent mob storage");
    // External peer-only members are owned by the MobMachine owner bridge session
    // (the supervisor's ops owner). Production surfaces (RPC router, mob-mcp)
    // establish this authority at mob creation and spawn external members with an
    // explicit owner context; the smoke mob does the same.
    let owner_bridge_session_id = meerkat_core::SessionId::new();
    let handle = MobBuilder::new(definition, storage)
        .with_session_service(mob_service.clone())
        .with_runtime_adapter(runtime_adapter)
        .with_owner_bridge_session_create_authority(owner_bridge_session_id.clone(), false, false)
        .create()
        .await
        .expect("create external TCP smoke mob");

    let target_peer_name = format!("{mob_id}/lead/l-production-tcp");
    let target = spawn_production_external_tcp_target(&target_peer_name).await;
    let target_address = match &target.binding {
        RuntimeBinding::External { address, .. } => address.clone(),
        RuntimeBinding::Session | RuntimeBinding::HostMaterialized { .. } => {
            panic!("target binding must be external")
        }
    };
    assert!(
        target_address.starts_with("tcp://127.0.0.1:"),
        "test must exercise a real TCP external member, got {target_address}"
    );

    let mut spec = SpawnMemberSpec::new("lead", AgentIdentity::from("l-production-tcp"));
    spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
    spec.binding = Some(target.binding.clone());
    // External peer-only members require an explicit machine-minted owner context
    // (plain `spawn_spec` fails closed by design); supply the mob's owner bridge
    // session as the canonical operation owner.
    handle
        .spawn_spec_with_generated_owner_context(spec, owner_bridge_session_id.clone())
        .await
        .expect("BindMember should complete through production target comms_drain");

    // Supervisor trust on a member runtime is PRIVATE (control-plane): it is
    // send-resolvable but intentionally filtered out of the public `peers()`
    // directory. Verify the bind installed it via the full trusted-peers view
    // (the send/admission union), not the public directory.
    let trusted = target.runtime.trusted_peers_shared();
    assert!(
        trusted
            .entries()
            .iter()
            .any(|peer| peer.address.to_string() == supervisor_advertised_address),
        "target runtime must install the advertised supervisor bridge as sendable trust; trusted={:?}",
        trusted.entries()
    );

    handle
        .member(&AgentIdentity::from("l-production-tcp"))
        .await
        .expect("member handle")
        .send(
            "production TCP external turn after bind",
            HandlingMode::Queue,
        )
        .await
        .expect("peer turn should deliver over TCP and return a bridge response");

    assert_eq!(
        target.active_input_count().await,
        1,
        "production target runtime must accept the delivered peer turn"
    );

    target.shutdown().await;
    handle
        .shutdown()
        .await
        .expect("shutdown external TCP smoke mob");
}

/// Turbo S scenario 92: one real provider turn crosses the production
/// supervisor bridge into an explicitly placed member and returns through
/// the remote outcome journal. Its overlay-bearing step also exercises the
/// remote policy-directive path without asking the live model to call a tool.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "lane:e2e-smoke"]
async fn e2e_smoke_s92_remote_mob_live_placed_overlay_roundtrip() {
    const TEST_NAME: &str = "e2e_smoke_s92_remote_mob_live_placed_overlay_roundtrip";
    const FLOW_ID: &str = "remote-overlay-probe";
    const MEMBER: &str = "orbit-worker";
    const MARKER: &str = "REMOTE-ORBIT-92";

    let Some(client) = remote_mob_live_client_or_skip(TEST_NAME) else {
        return;
    };
    let _permit = acquire_flow_runtime_smoke_permit(TEST_NAME).await;
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;

    let fixture = spawn_host_daemon_fixture(HostFixtureOptions {
        resolvable_providers: vec![Provider::Anthropic],
        member_llm_client: Some(client),
        ..HostFixtureOptions::named("turbo-s92-remote-orbit-host").with_member_build()
    })
    .await
    .expect("spawn real-client member host for scenario 92");
    let expected = serde_json::json!({
        "marker": MARKER,
        "route": "controller→signed-tcp→remote-member→journal→controller",
        "oddity": "🦀 carries λ through a keyhole",
        "done": true
    });
    let controlling = create_controlling_mob_with_definition("turbo-s92-remote-orbit", {
        let expected = expected.clone();
        move |definition| {
            install_remote_mob_live_flow(
                definition,
                FLOW_ID,
                remote_mob_overlay_probe_flow(expected),
                &["worker"],
            );
        }
    })
    .await;
    let report = controlling.bind_fixture(&fixture).await;

    controlling
        .spawn_placed("worker", MEMBER, &report.host_id)
        .await
        .expect("scenario 92 worker materializes on its remote host");
    assert_remote_member_materialized(&controlling, &fixture, &report.host_id, MEMBER).await;

    let run_id = controlling
        .handle
        .run_flow(FlowId::from(FLOW_ID), serde_json::json!({}))
        .await
        .expect("scenario 92 remote flow starts");
    let run = wait_for_run_terminal(&controlling.handle, &run_id).await;
    assert_completed_without_failures(&run, "scenario 92 remote overlay round trip");
    assert_eq!(
        completed_root_output(&run, "probe"),
        &expected,
        "the exact structured response must return from the remote member"
    );
    assert_remote_member_history(&controlling, &report.host_id, MEMBER, MARKER).await;
    wait_for_remote_mob_smoke_drain(&controlling, &[&fixture]).await;

    controlling
        .handle
        .shutdown()
        .await
        .expect("shut down scenario 92 controlling mob");
    fixture.shutdown().await;
}

/// Turbo S scenario 93: controller A binds hosts B and C, dispatches two
/// real provider turns in parallel, then sends their structured fragments to
/// a third placed member for a remote join. This is intentionally a little
/// theatrical while keeping every assertion structural and deterministic.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "lane:e2e-smoke"]
async fn e2e_smoke_s93_remote_mob_two_host_constellation_join() {
    const TEST_NAME: &str = "e2e_smoke_s93_remote_mob_two_host_constellation_join";
    const FLOW_ID: &str = "remote-constellation";

    let Some(client) = remote_mob_live_client_or_skip(TEST_NAME) else {
        return;
    };
    let _permit = acquire_flow_runtime_smoke_permit(TEST_NAME).await;
    let _guard = REAL_COMMS_TEST_LOCK.lock().await;

    let host_b = spawn_host_daemon_fixture(HostFixtureOptions {
        resolvable_providers: vec![Provider::Anthropic],
        member_llm_client: Some(Arc::clone(&client)),
        ..HostFixtureOptions::named("turbo-s93-constellation-host-b").with_member_build()
    })
    .await
    .expect("spawn real-client host B for scenario 93");
    let host_c = spawn_host_daemon_fixture(HostFixtureOptions {
        resolvable_providers: vec![Provider::Anthropic],
        member_llm_client: Some(client),
        ..HostFixtureOptions::named("turbo-s93-constellation-host-c").with_member_build()
    })
    .await
    .expect("spawn real-client host C for scenario 93");
    let controlling =
        create_controlling_mob_with_definition("turbo-s93-remote-constellation", |definition| {
            install_remote_mob_live_flow(
                definition,
                FLOW_ID,
                remote_mob_constellation_flow(),
                &["worker", "quiet-worker", "builtins-worker"],
            );
        })
        .await;
    let report_b = controlling.bind_fixture(&host_b).await;
    let report_c = controlling.bind_fixture(&host_c).await;
    assert_ne!(
        report_b.host_id, report_c.host_id,
        "scenario 93 must bind two distinct remote host identities"
    );

    controlling
        .spawn_placed("worker", "east-lantern", &report_b.host_id)
        .await
        .expect("east lantern materializes on host B");
    controlling
        .spawn_placed("quiet-worker", "west-lantern", &report_c.host_id)
        .await
        .expect("west lantern materializes on host C");
    controlling
        .spawn_placed("builtins-worker", "constellation-joiner", &report_b.host_id)
        .await
        .expect("constellation joiner materializes on host B");

    assert_remote_member_materialized(&controlling, &host_b, &report_b.host_id, "east-lantern")
        .await;
    assert_remote_member_materialized(&controlling, &host_c, &report_c.host_id, "west-lantern")
        .await;
    assert_remote_member_materialized(
        &controlling,
        &host_b,
        &report_b.host_id,
        "constellation-joiner",
    )
    .await;

    let run_id = controlling
        .handle
        .run_flow(FlowId::from(FLOW_ID), serde_json::json!({}))
        .await
        .expect("scenario 93 constellation flow starts");
    let run = wait_for_run_terminal(&controlling.handle, &run_id).await;
    assert_completed_without_failures(&run, "scenario 93 remote constellation");
    assert_eq!(
        completed_root_output(&run, "east"),
        &serde_json::json!({
            "fragment": "MOON-ANCHOR-17",
            "vector": "east/β→γ",
            "done": true
        })
    );
    assert_eq!(
        completed_root_output(&run, "west"),
        &serde_json::json!({
            "fragment": "TIDE-CIPHER-29",
            "vector": "west/δ→ε",
            "done": true
        })
    );
    assert_eq!(
        completed_root_output(&run, "join"),
        &serde_json::json!({
            "constellation": "MOON-ANCHOR-17::TIDE-CIPHER-29",
            "route": "east/β→γ + west/δ→ε => host-b",
            "checksum": 46,
            "done": true
        }),
        "the third remote member must join both remote fragments"
    );

    assert_remote_member_history(
        &controlling,
        &report_b.host_id,
        "east-lantern",
        "MOON-ANCHOR-17",
    )
    .await;
    assert_remote_member_history(
        &controlling,
        &report_c.host_id,
        "west-lantern",
        "TIDE-CIPHER-29",
    )
    .await;
    assert_remote_member_history(
        &controlling,
        &report_b.host_id,
        "constellation-joiner",
        "MOON-ANCHOR-17::TIDE-CIPHER-29",
    )
    .await;
    wait_for_remote_mob_smoke_drain(&controlling, &[&host_b, &host_c]).await;

    controlling
        .handle
        .shutdown()
        .await
        .expect("shut down scenario 93 controlling mob");
    host_c.shutdown().await;
    host_b.shutdown().await;
}

fn assert_flow_may_skip(test_name: &str, reason: &str) {
    // Missing prerequisites cannot pass the named shard. Other local tests may skip.
    assert!(
        std::env::var("FLOW_RUNTIME_TEST_NAME").as_deref() != Ok(test_name),
        "{test_name}: {reason}"
    );
}

fn flow_models_for_test(test_name: &str) -> Option<FlowSmokeModels> {
    let models = flow_smoke_models();
    if models.is_none() {
        let reason = "no matching API key for FLOW_SMOKE_MODEL/SMOKE_MODEL or fast default models";
        assert_flow_may_skip(test_name, reason);
        eprintln!("Skipping {test_name}: {reason}");
    }
    models
}

async fn run_smoke_flow_or_skip(test_name: &str, flow_id: &str, params: Value) -> Option<MobRun> {
    let models = flow_models_for_test(test_name)?;

    let _permit = acquire_flow_runtime_smoke_permit(test_name).await;
    eprintln!(
        "Running {test_name} with {}",
        flow_smoke_models_label(&models)
    );
    let (handle, _service, _temp) = setup_flow_mob(&models).await;
    let run_id = handle
        .run_flow(FlowId::from(flow_id), params)
        .await
        .unwrap_or_else(|error| panic!("run {flow_id} flow for {test_name}: {error}"));
    Some(wait_for_run_terminal(&handle, &run_id).await)
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_adaptive_layer_marquee_smoke() {
    let test_name = "e2e_flow_runtime_adaptive_layer_marquee_smoke";
    let _ = tracing_subscriber::fmt()
        .with_env_filter("meerkat_mob::runtime::mobpack_execution=debug")
        .with_test_writer()
        .try_init();
    let Some(models) = flow_models_for_test(test_name) else {
        return;
    };

    let _permit = acquire_flow_runtime_smoke_permit(test_name).await;
    eprintln!(
        "Running {test_name} with {}",
        flow_smoke_models_label(&models)
    );

    let temp = TempDir::new().expect("temp dir");
    let paths = FlowSmokePaths::new(temp.path());
    let session_service = persistent_service(&paths);
    let mob_service: Arc<dyn MobSessionService> = session_service.clone();
    let runtime_adapter = mob_service
        .acquire_runtime_adapter(None)
        .expect("acquire runtime authority")
        .expect("persistent adaptive flow smoke service should expose a runtime adapter");
    let storage =
        MobStorage::persistent(&paths.mob_db_path).expect("create persistent mob storage");
    let definition = adaptive_marquee_definition(&models);
    let handle = MobBuilder::new(definition.clone(), storage)
        .with_session_service(mob_service.clone())
        .with_runtime_adapter(runtime_adapter)
        .create()
        .await
        .expect("create adaptive marquee control mob");

    let spec = MobpackRunSpec::new(
        definition,
        BTreeMap::new(),
        Some(MobpackCallableConfig::new(ProfileName::from("flowmaster"))),
        BTreeMap::from([(
            "adaptive/policies.toml".to_string(),
            adaptive_marquee_policy(&models.lead),
        )]),
        adaptive_marquee_schema_files(),
    );

    let outcome = tokio::time::timeout(
        flow_runtime_smoke_run_timeout(),
        run_mobpack_callable(
            &spec,
            handle.clone(),
            mob_service,
            "Exercise adaptive flow runtime marquee path ADAPTIVE-FLOW-MARQUEE.",
        ),
    )
    .await
    .expect("adaptive marquee callable should finish before smoke timeout")
    .expect("adaptive marquee callable should succeed");

    assert_eq!(
        outcome.final_result,
        Some(serde_json::json!({
            "marker": "ADAPTIVE-FLOW-MARQUEE",
            "verdict": "layer-ok",
            "summary": "adaptive-flow-marquee-ok"
        }))
    );

    let snapshot = handle
        .adaptive_run_snapshot_by_id(&outcome.run_id)
        .await
        .expect("adaptive snapshot should be available for marquee run");
    assert_eq!(snapshot.phase, Some(AdaptiveRunPhaseView::Finished));
    assert_eq!(
        snapshot.stop_reason,
        Some(AdaptiveStopReasonView::FinishDecision)
    );
    assert_eq!(snapshot.total_decisions, 2);
    assert_eq!(snapshot.layers.len(), 1);
    let layer = snapshot
        .layers
        .values()
        .next()
        .expect("marquee run should record one adaptive layer");
    assert_eq!(layer.phase, AdaptiveLayerPhaseView::Completed);
    assert!(
        layer.result_digest.is_some(),
        "marquee adaptive layer should validate and record a result digest: {snapshot:?}"
    );
    assert!(
        layer.child_run_id.is_some(),
        "marquee adaptive layer should record the child flow run id: {snapshot:?}"
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_fanout_parallel_review_loop_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_fanout_parallel_review_loop_smoke",
        "fanout_review_loop",
        serde_json::json!({ "topic": "meerkat runtime dogma" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "fanout review loop flow");

    let gather = completed_root_output(&run, "gather");
    let gather_map = gather
        .as_object()
        .expect("fanout gather output should be an object");
    assert_eq!(
        gather_map.len(),
        2,
        "fanout gather output should contain both analyst targets: {gather:?}"
    );
    for value in gather_map.values() {
        assert_eq!(
            value.get("topic"),
            Some(&serde_json::json!("meerkat runtime dogma")),
            "fanout gather outputs should preserve the topic: {gather:?}"
        );
        assert_eq!(
            value.get("done"),
            Some(&serde_json::json!(true)),
            "fanout gather outputs should carry done=true: {gather:?}"
        );
    }

    let review_iterations = loop_iterations(&run, "review_loop");
    assert_eq!(
        review_iterations.len(),
        2,
        "review loop should take exactly two iterations: {review_iterations:?}"
    );
    assert_eq!(
        review_iterations[0].get(&StepId::from("review")),
        Some(&serde_json::json!({
            "approved": false,
            "done": false,
            "summary": "needs one revision"
        })),
        "first review iteration should request a revision"
    );
    assert_eq!(
        review_iterations[1].get(&StepId::from("review")),
        Some(&serde_json::json!({
            "approved": true,
            "done": true,
            "summary": "approved on second pass"
        })),
        "second review iteration should approve the draft"
    );
    assert_eq!(
        count_loop_iterations(&run, "review_loop"),
        2,
        "loop iteration ledger should record exactly two review iterations"
    );

    let finalize = completed_root_output(&run, "finalize");
    assert_eq!(
        finalize.get("done"),
        Some(&serde_json::json!(true)),
        "finalize output should mark done=true: {finalize:?}"
    );
    let final_message = finalize
        .get("final_message")
        .and_then(Value::as_str)
        .expect("finalize.final_message should be a string");
    assert!(
        final_message.contains("approved on second pass")
            && final_message.contains("parallel sibling complete"),
        "finalize output should reflect downstream access to loop + sibling state: {finalize:?}"
    );

    assert_eq!(
        count_loop_step_outputs(&run, "review_loop", "draft"),
        2,
        "draft loop output should be recorded once per review iteration: {run:?}"
    );
    assert_eq!(
        count_loop_step_outputs(&run, "review_loop", "review"),
        2,
        "review loop output should be recorded once per review iteration: {run:?}"
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_dual_sibling_loops_join_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_dual_sibling_loops_join_smoke",
        "dual_loops_join",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "dual sibling loops flow");

    let left_iterations = loop_iterations(&run, "left_loop");
    let right_iterations = loop_iterations(&run, "right_loop");
    assert_eq!(
        left_iterations.len(),
        2,
        "left loop should take exactly two iterations: {left_iterations:?}"
    );
    assert_eq!(
        right_iterations.len(),
        2,
        "right loop should take exactly two iterations: {right_iterations:?}"
    );
    assert_eq!(
        left_iterations[1].get(&StepId::from("left")),
        Some(&serde_json::json!({
            "done": true,
            "attempt": 2,
            "path": "left-second"
        })),
        "left loop should converge on the second iteration"
    );
    assert_eq!(
        right_iterations[1].get(&StepId::from("right")),
        Some(&serde_json::json!({
            "done": true,
            "attempt": 2,
            "path": "right-second"
        })),
        "right loop should converge on the second iteration"
    );
    assert_eq!(
        count_loop_iterations(&run, "left_loop"),
        2,
        "left loop ledger should record two iterations"
    );
    assert_eq!(
        count_loop_iterations(&run, "right_loop"),
        2,
        "right loop ledger should record two iterations"
    );

    let join = completed_root_output(&run, "join");
    assert_eq!(
        join.get("done"),
        Some(&serde_json::json!(true)),
        "join output should mark done=true: {join:?}"
    );
    assert_eq!(
        join.get("final_message"),
        Some(&serde_json::json!("joined left-second and right-second")),
        "join should see the last iteration output from both sibling loops"
    );
    assert_eq!(
        count_loop_step_outputs(&run, "left_loop", "left"),
        2,
        "left loop output should be recorded once per iteration: {run:?}"
    );
    assert_eq!(
        count_loop_step_outputs(&run, "right_loop", "right"),
        2,
        "right loop output should be recorded once per iteration: {run:?}"
    );
    assert!(
        completed_count(&run, "join") >= 1,
        "step ledger should show the downstream join completing: {run:?}"
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_branch_then_review_loop_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_branch_then_review_loop_smoke",
        "branch_then_review_loop",
        serde_json::json!({ "severity": "minor" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "branch then review loop flow");
    assert_eq!(loop_iterations(&run, "branch_review_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "branch_review_loop"), 1);
    assert!(completed_count(&run, "minor_route") >= 1);
    assert!(skipped_count(&run, "critical_route") >= 1);

    let finalize = completed_root_output(&run, "finalize_branch_loop");
    assert_eq!(finalize.get("selected"), Some(&serde_json::json!("minor")));
    assert_eq!(
        finalize.get("revision"),
        Some(&serde_json::json!("revise-second"))
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_parallel_body_siblings_join_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_parallel_body_siblings_join_smoke",
        "parallel_body_siblings_join",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "parallel body siblings flow");
    let iterations = loop_iterations(&run, "parallel_body_loop");
    assert_eq!(iterations.len(), 1);
    assert_eq!(count_loop_iterations(&run, "parallel_body_loop"), 1);
    assert_eq!(
        iterations[0].get(&StepId::from("body_join")),
        Some(&serde_json::json!({
            "done": true,
            "tag": "join-final",
            "left": "L2",
            "right": "R2"
        }))
    );

    let finalize = completed_root_output(&run, "finalize_parallel_body");
    assert_eq!(finalize.get("left"), Some(&serde_json::json!("L2")));
    assert_eq!(finalize.get("right"), Some(&serde_json::json!("R2")));
    assert_eq!(finalize.get("join"), Some(&serde_json::json!("join-final")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_nested_outer_inner_loop_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_nested_outer_inner_loop_smoke",
        "nested_outer_inner_loop",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "nested outer inner loop flow");
    assert_eq!(loop_iterations(&run, "outer_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "outer_loop"), 1);
    assert_eq!(loop_iterations(&run, "inner_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "inner_loop"), 1);
    assert!(completed_count(&run, "inner_second") >= 1);
    assert!(completed_count(&run, "outer_second") >= 1);

    let finalize = completed_root_output(&run, "finalize_nested_loop");
    assert_eq!(finalize.get("outer"), Some(&serde_json::json!("outer-2")));
    assert_eq!(finalize.get("inner"), Some(&serde_json::json!("inner-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_fanin_after_parallel_loops_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_fanin_after_parallel_loops_smoke",
        "fanin_after_parallel_loops",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "fanin after parallel loops flow");
    assert_eq!(loop_iterations(&run, "fanin_left_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "fanin_left_loop"), 1);
    assert_eq!(loop_iterations(&run, "fanin_right_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "fanin_right_loop"), 1);

    let audit = completed_root_output(&run, "fanin_audit");
    let audit_array = audit
        .as_array()
        .expect("fanin_audit output should be an array");
    assert_eq!(
        audit_array.len(),
        2,
        "fanin should produce two analyst outputs"
    );

    let finalize = completed_root_output(&run, "finalize_fanin");
    assert_eq!(finalize.get("kind"), Some(&serde_json::json!("audit")));
    assert_eq!(finalize.get("left"), Some(&serde_json::json!("left-2")));
    assert_eq!(finalize.get("right"), Some(&serde_json::json!("right-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_conditional_skip_inside_body_loop_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_conditional_skip_inside_body_loop_smoke",
        "conditional_skip_inside_body_loop",
        serde_json::json!({ "mode": "fallback" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "conditional skip inside body loop flow");
    assert_eq!(loop_iterations(&run, "conditional_body_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "conditional_body_loop"), 1);
    assert!(skipped_count(&run, "optional_path") >= 1);
    assert!(completed_count(&run, "fallback_path") >= 1);

    let finalize = completed_root_output(&run, "finalize_conditional_body");
    assert_eq!(finalize.get("path"), Some(&serde_json::json!("fallback")));
    assert_eq!(finalize.get("phase"), Some(&serde_json::json!("phase-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_three_way_branch_loop_audit_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_three_way_branch_loop_audit_smoke",
        "three_way_branch_loop_audit",
        serde_json::json!({ "route": "gamma" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "three-way branch loop flow");
    assert_eq!(loop_iterations(&run, "branch_audit_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "branch_audit_loop"), 1);
    assert!(completed_count(&run, "gamma_route") >= 1);
    assert!(skipped_count(&run, "alpha_route") >= 1);
    assert!(skipped_count(&run, "beta_route") >= 1);

    let branch_audit = completed_root_output(&run, "branch_audit");
    let branch_audit_map = branch_audit
        .as_object()
        .expect("branch_audit output should be a fanout object");
    assert_eq!(branch_audit_map.len(), 2);

    let finalize = completed_root_output(&run, "finalize_three_way_branch");
    assert_eq!(finalize.get("route"), Some(&serde_json::json!("gamma")));
    assert_eq!(finalize.get("phase"), Some(&serde_json::json!("audit-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_sequential_loop_chain_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_sequential_loop_chain_smoke",
        "sequential_loop_chain",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "sequential loop chain flow");
    assert_eq!(loop_iterations(&run, "chain_left_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "chain_left_loop"), 1);
    assert_eq!(loop_iterations(&run, "chain_right_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "chain_right_loop"), 1);
    assert!(completed_count(&run, "chain_bridge") >= 1);

    let finalize = completed_root_output(&run, "finalize_sequential_chain");
    assert_eq!(finalize.get("left"), Some(&serde_json::json!("left-2")));
    assert_eq!(finalize.get("bridge"), Some(&serde_json::json!("handoff")));
    assert_eq!(finalize.get("right"), Some(&serde_json::json!("right-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_three_sibling_loops_join_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_three_sibling_loops_join_smoke",
        "three_sibling_loops_join",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "three sibling loops flow");
    assert_eq!(loop_iterations(&run, "alpha_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "alpha_loop"), 1);
    assert_eq!(loop_iterations(&run, "beta_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "beta_loop"), 1);
    assert_eq!(loop_iterations(&run, "gamma_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "gamma_loop"), 1);

    let finalize = completed_root_output(&run, "finalize_three_sibling_loops");
    assert_eq!(finalize.get("alpha"), Some(&serde_json::json!("A2")));
    assert_eq!(finalize.get("beta"), Some(&serde_json::json!("B2")));
    assert_eq!(finalize.get("gamma"), Some(&serde_json::json!("G2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_outer_branch_inner_loop_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_outer_branch_inner_loop_smoke",
        "outer_branch_inner_loop",
        serde_json::json!({ "route": "blue" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "outer branch inner loop flow");
    assert_eq!(loop_iterations(&run, "outer_branch_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "outer_branch_loop"), 1);
    assert_eq!(loop_iterations(&run, "branch_inner_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "branch_inner_loop"), 1);
    assert!(completed_count(&run, "route_blue") >= 1);
    assert!(skipped_count(&run, "route_red") >= 1);

    let finalize = completed_root_output(&run, "finalize_outer_branch_inner");
    assert_eq!(finalize.get("route"), Some(&serde_json::json!("blue")));
    assert_eq!(
        finalize.get("outer"),
        Some(&serde_json::json!("outer-branch"))
    );
    assert_eq!(finalize.get("inner"), Some(&serde_json::json!("inner-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_maximal_matrix_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_maximal_matrix_smoke",
        "maximal_matrix",
        serde_json::json!({ "route": "secondary" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "maximal matrix flow");
    assert_eq!(loop_iterations(&run, "matrix_outer_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "matrix_outer_loop"), 1);
    assert_eq!(loop_iterations(&run, "matrix_inner_loop").len(), 1);
    assert_eq!(count_loop_iterations(&run, "matrix_inner_loop"), 1);
    assert!(skipped_count(&run, "matrix_primary") >= 1);
    assert!(completed_count(&run, "matrix_parallel_note") >= 1);

    let gather = completed_root_output(&run, "matrix_gather");
    let gather_map = gather
        .as_object()
        .expect("matrix_gather output should be an object");
    assert_eq!(gather_map.len(), 2);

    let fanin = completed_root_output(&run, "matrix_fanin");
    let fanin_array = fanin
        .as_array()
        .expect("matrix_fanin output should be an array");
    assert_eq!(fanin_array.len(), 2);

    let finalize = completed_root_output(&run, "finalize_maximal_matrix");
    assert_eq!(finalize.get("route"), Some(&serde_json::json!("secondary")));
    assert_eq!(
        finalize.get("note"),
        Some(&serde_json::json!("parallel-note"))
    );
    assert_eq!(finalize.get("join"), Some(&serde_json::json!("body-join")));
    assert_eq!(
        finalize.get("audit"),
        Some(&serde_json::json!("matrix-audit"))
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_persisted_branch_parallel_review_loop_smoke() {
    let test_name = "e2e_flow_runtime_persisted_branch_parallel_review_loop_smoke";
    if std::env::var_os("MEERKAT_ENABLE_PERSISTED_BRANCH_PARALLEL_REVIEW_LOOP_SMOKE").is_none() {
        assert_flow_may_skip(
            test_name,
            "MEERKAT_ENABLE_PERSISTED_BRANCH_PARALLEL_REVIEW_LOOP_SMOKE is not set",
        );
        eprintln!(
            "Skipping persisted branch parallel review loop smoke for 0.6: \
             the broader flow runtime smoke suite covers persisted loops and \
             branch/fanin paths, while this stress case can leave a persisted \
             review-echo node running under live-provider timing."
        );
        return;
    }

    let Some(run) = run_smoke_flow_or_skip(
        test_name,
        "persisted_branch_parallel_review_loop",
        serde_json::json!({ "route": "low" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "persisted branch parallel review loop");
    assert_eq!(
        loop_iterations(&run, "persisted_branch_review_loop").len(),
        2
    );
    assert_eq!(
        count_loop_iterations(&run, "persisted_branch_review_loop"),
        2
    );
    assert!(completed_count(&run, "persist_route_low") >= 1);
    assert!(skipped_count(&run, "persist_route_high") >= 1);
    assert!(completed_count(&run, "persist_review") >= 2);
    assert!(completed_count(&run, "persist_review_echo") >= 2);

    let finalize = completed_root_output(&run, "finalize_persisted_branch_review");
    assert_eq!(finalize.get("route"), Some(&serde_json::json!("low")));
    assert_eq!(finalize.get("echo"), Some(&serde_json::json!("review-2")));
    assert_eq!(
        finalize.get("note"),
        Some(&serde_json::json!("persist-note"))
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_persisted_dual_loops_fanin_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_persisted_dual_loops_fanin_smoke",
        "persisted_dual_loops_fanin",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "persisted dual loops fanin");
    assert_eq!(loop_iterations(&run, "persisted_left_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_left_loop"), 2);
    assert_eq!(loop_iterations(&run, "persisted_right_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_right_loop"), 2);

    let audit = completed_root_output(&run, "persist_fanin_audit");
    let audit_array = audit
        .as_array()
        .expect("persist_fanin_audit output should be an array");
    assert_eq!(audit_array.len(), 2);

    let finalize = completed_root_output(&run, "finalize_persisted_dual_fanin");
    assert_eq!(
        finalize.get("kind"),
        Some(&serde_json::json!("persisted-fanin"))
    );
    assert_eq!(finalize.get("left"), Some(&serde_json::json!("left-b")));
    assert_eq!(finalize.get("right"), Some(&serde_json::json!("right-b")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_persisted_sequential_loop_chain_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_persisted_sequential_loop_chain_smoke",
        "persisted_sequential_loop_chain",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "persisted sequential loop chain");
    assert_eq!(loop_iterations(&run, "persisted_chain_left_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_chain_left_loop"), 2);
    assert_eq!(loop_iterations(&run, "persisted_chain_right_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_chain_right_loop"), 2);
    assert!(completed_count(&run, "persist_chain_bridge") >= 1);

    let finalize = completed_root_output(&run, "finalize_persisted_chain");
    assert_eq!(
        finalize.get("left"),
        Some(&serde_json::json!("left-pass-2"))
    );
    assert_eq!(
        finalize.get("bridge"),
        Some(&serde_json::json!("bridge-pass"))
    );
    assert_eq!(
        finalize.get("right"),
        Some(&serde_json::json!("right-pass-2"))
    );
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_persisted_three_sibling_loops_join_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_persisted_three_sibling_loops_join_smoke",
        "persisted_three_sibling_loops_join",
        serde_json::json!({}),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "persisted three sibling loops");
    assert_eq!(loop_iterations(&run, "persisted_alpha_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_alpha_loop"), 2);
    assert_eq!(loop_iterations(&run, "persisted_beta_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_beta_loop"), 2);
    assert_eq!(loop_iterations(&run, "persisted_gamma_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_gamma_loop"), 2);

    let finalize = completed_root_output(&run, "finalize_persisted_three_loops");
    assert_eq!(finalize.get("alpha"), Some(&serde_json::json!("alpha-2")));
    assert_eq!(finalize.get("beta"), Some(&serde_json::json!("beta-2")));
    assert_eq!(finalize.get("gamma"), Some(&serde_json::json!("gamma-2")));
}

#[tokio::test]
#[ignore = "lane:e2e-smoke"]
async fn e2e_flow_runtime_persisted_branch_dual_loops_audit_smoke() {
    let Some(run) = run_smoke_flow_or_skip(
        "e2e_flow_runtime_persisted_branch_dual_loops_audit_smoke",
        "persisted_branch_dual_loops_audit",
        serde_json::json!({ "route": "secondary" }),
    )
    .await
    else {
        return;
    };

    assert_completed_without_failures(&run, "persisted branch dual loops audit");
    assert_eq!(loop_iterations(&run, "persisted_audit_left_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_audit_left_loop"), 2);
    assert_eq!(loop_iterations(&run, "persisted_audit_right_loop").len(), 2);
    assert_eq!(count_loop_iterations(&run, "persisted_audit_right_loop"), 2);
    assert!(completed_count(&run, "persist_audit_route_secondary") >= 1);
    assert!(skipped_count(&run, "persist_audit_route_primary") >= 1);

    let audit = completed_root_output(&run, "persist_branch_loop_audit");
    let audit_map = audit
        .as_object()
        .expect("persist_branch_loop_audit output should be a fanout object");
    assert_eq!(audit_map.len(), 2);

    let finalize = completed_root_output(&run, "finalize_persist_branch_dual_audit");
    assert_eq!(finalize.get("route"), Some(&serde_json::json!("secondary")));
    assert_eq!(
        finalize.get("left"),
        Some(&serde_json::json!("audit-left-2"))
    );
    assert_eq!(
        finalize.get("right"),
        Some(&serde_json::json!("audit-right-2"))
    );
}
