use indexmap::IndexMap;
use meerkat_contracts::wire::{
    MobBackendConfigInput, MobCollectionPolicyInput, MobConditionExprInput, MobDefinitionInput,
    MobDependencyModeInput, MobDispatchModeInput, MobEventRouterConfigInput,
    MobFlowNodeFailurePolicyInput, MobFlowNodeInput, MobFlowSpecInput, MobFlowStepInput,
    MobFrameSpecInput, MobFrameStepInput, MobLimitsSpecInput, MobPolicyModeInput,
    MobProfileBindingInput, MobProfileInput, MobRepeatUntilInput, MobSkillSourceInput,
    MobSpawnPolicyInput, MobStepOutputFormatInput, MobTopologySpecInput, WireMobBackendKind,
    WireMobRuntimeMode,
};
use meerkat_core::types::ContentInput;
use meerkat_mob::{
    BranchId, FlowId, FlowNodeId, LoopId, MobBackendKind, MobDefinition, MobId, MobRuntimeMode,
    Profile, ProfileBinding, ProfileName, StepId, ToolConfig,
    definition::{
        BackendConfig, CollectionPolicy, ConditionExpr, DependencyMode, DispatchMode,
        EventRouterConfig, ExternalBackendConfig, FlowNodeFailurePolicy, FlowNodeSpec,
        FlowSchemaRef, FlowSpec, FlowStepSpec, FrameSpec, FrameStepSpec, LimitsSpec,
        OrchestratorConfig, PolicyMode, RepeatUntilSpec, RoleWiringRule, SkillSource,
        SpawnPolicyConfig, StepOutputFormat, SupervisorBridgeEndpointConfig, SupervisorSpec,
        TopologyRule, TopologySpec, WiringRules,
    },
};
use std::convert::TryFrom;

/// Decode the canonical public mob-create definition into the internal runtime definition.
///
/// The public wire contract owns the accepted shape; this conversion is an
/// explicit mechanical mapping into `meerkat_mob::MobDefinition`.
pub fn decode_public_mob_definition(input: MobDefinitionInput) -> Result<MobDefinition, String> {
    let mut definition = MobDefinition::explicit(MobId::from(input.id));
    definition.orchestrator = input.orchestrator.map(|orchestrator| OrchestratorConfig {
        profile: ProfileName::from(orchestrator.profile),
    });
    definition.profiles = input
        .profiles
        .into_iter()
        .map(|(profile_name, binding)| decode_profile_binding(profile_name, binding))
        .collect::<Result<_, _>>()?;
    // `models` reuses the typed core config owner on both sides of the wire;
    // no re-derivation, just a move.
    definition.models = input.models;
    definition.runtime.model_fallback = input.runtime.model_fallback;
    definition.image_generation_provider = input.image_generation_provider;
    definition.wiring = WiringRules {
        auto_wire_orchestrator: input.wiring.auto_wire_orchestrator,
        role_wiring: input
            .wiring
            .role_wiring
            .into_iter()
            .map(|rule| RoleWiringRule {
                a: ProfileName::from(rule.a),
                b: ProfileName::from(rule.b),
            })
            .collect(),
    };
    definition.skills = input
        .skills
        .into_iter()
        .map(|(name, source)| Ok((name, decode_skill_source(source))))
        .collect::<Result<_, String>>()?;
    definition.backend = decode_backend(input.backend);
    definition.flows = input
        .flows
        .into_iter()
        .map(|(flow_id, flow)| decode_flow_spec(flow_id, flow))
        .collect::<Result<_, _>>()?;
    definition.topology = input.topology.map(decode_topology);
    definition.supervisor = input.supervisor.map(|supervisor| SupervisorSpec {
        role: ProfileName::from(supervisor.role),
        escalation_threshold: supervisor.escalation_threshold,
        escalation_turn_timeout_ms: supervisor.escalation_turn_timeout_ms,
    });
    definition.limits = input.limits.map(decode_limits);
    definition.spawn_policy = input.spawn_policy.map(decode_spawn_policy);
    definition.event_router = input.event_router.map(decode_event_router);
    Ok(definition)
}

fn decode_profile_binding(
    profile_name: String,
    input: MobProfileBindingInput,
) -> Result<(ProfileName, ProfileBinding), String> {
    match input {
        MobProfileBindingInput::RealmRef { realm_profile } => Ok((
            ProfileName::from(profile_name),
            ProfileBinding::RealmRef { realm_profile },
        )),
        MobProfileBindingInput::Inline(profile_input) => {
            let profile = decode_profile(profile_input)?;
            Ok((
                ProfileName::from(profile_name),
                ProfileBinding::Inline(Box::new(profile)),
            ))
        }
    }
}

fn decode_resume_override_field(
    input: meerkat_contracts::WireMobResumeOverrideField,
) -> meerkat_mob::ResumeOverrideField {
    match input {
        meerkat_contracts::WireMobResumeOverrideField::Model => {
            meerkat_mob::ResumeOverrideField::Model
        }
        meerkat_contracts::WireMobResumeOverrideField::Provider => {
            meerkat_mob::ResumeOverrideField::Provider
        }
        meerkat_contracts::WireMobResumeOverrideField::ProviderParams => {
            meerkat_mob::ResumeOverrideField::ProviderParams
        }
        meerkat_contracts::WireMobResumeOverrideField::ReasoningEffort => {
            meerkat_mob::ResumeOverrideField::ReasoningEffort
        }
    }
}

/// Decode the canonical public profile input into the internal profile.
///
/// Host-only fields (`mcp_servers`, `rust_bundles`) have no public input and
/// stay empty. A standalone profile (a realm profile write, a spawn-time
/// profile) cannot opt into tool bundles: the opt-in belongs to an inline
/// profile of a child mob's own definition, so a `tools.bundles` entry is
/// refused. Nor can it hold a council source restriction (`council outside
/// <mob> ...` in `tools.deny`): the council tool reads one from an inline
/// profile of a mob definition only, so a standalone profile that holds it
/// is refused instead of being kept where nothing reads it.
pub fn decode_public_profile(input: MobProfileInput) -> Result<Profile, String> {
    if let Some(bundle) = input.tools.bundles.first() {
        return Err(format!(
            "tools.bundles names tool bundle '{bundle}', but only an inline profile of a child mob's \
             own definition may opt into tool bundles"
        ));
    }
    let profile = decode_profile(input)?;
    if let Some(refusal) = profile.council_source_restriction_refusal("a standalone profile") {
        return Err(refusal);
    }
    Ok(profile)
}

/// The `tools.bundles` opt-in, refused when a name is empty or repeated.
/// Whether each name is offered is decided at the create, which knows what
/// the host offers to it.
fn decode_tool_bundles(bundles: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = std::collections::BTreeSet::new();
    for bundle in &bundles {
        if bundle.trim().is_empty() {
            return Err("tools.bundles names an empty tool bundle".to_string());
        }
        if !seen.insert(bundle.as_str()) {
            return Err(format!("tools.bundles names tool bundle '{bundle}' twice"));
        }
    }
    Ok(bundles)
}

fn decode_profile(input: MobProfileInput) -> Result<Profile, String> {
    let bundles = decode_tool_bundles(input.tools.bundles)?;
    Ok(Profile {
        model_fallback: input.model_fallback,
        model: input.model,
        provider: input.provider,
        self_hosted_server_id: input.self_hosted_server_id,
        // Host-set: the public profile contract names no auth binding, so a
        // caller's profile leaves its members on their realm's binding.
        auth_binding: None,
        image_generation_provider: input.image_generation_provider,
        auto_compact_threshold: input.auto_compact_threshold,
        resume_overrides: input
            .resume_overrides
            .into_iter()
            .map(decode_resume_override_field)
            .collect(),
        skills: input.skills,
        tools: ToolConfig {
            builtins: input.tools.builtins,
            shell: input.tools.shell,
            comms: input.tools.comms,
            memory: input.tools.memory,
            workgraph: input.tools.workgraph,
            mob: input.tools.mob,
            schedule: input.tools.schedule,
            image_generation: input.tools.image_generation,
            web_search: input.tools.web_search,
            read_only: input.tools.read_only,
            deny: input.tools.deny,
            // The public profile input states no discovery choice: that is
            // a host's declaration, and nothing an agent writes sets it.
            discovery: Default::default(),
            mcp: input.tools.mcp,
            mcp_servers: vec![],
            rust_bundles: Vec::new(),
            bundles,
            grant_gated: input.tools.grant_gated.into(),
            placed_work_orders: input.tools.placed_work_orders,
        },
        peer_description: input.peer_description,
        external_addressable: input.external_addressable,
        backend: input.backend.map(decode_backend_kind),
        runtime_mode: decode_runtime_mode(input.runtime_mode),
        max_inline_peer_notifications: input.max_inline_peer_notifications,
        // The wire input already carries a typed, validated OutputSchema; keep
        // its typed MeerkatSchema instead of erasing it back to JSON.
        output_schema: input.output_schema.map(|schema| schema.schema),
        provider_params: input.provider_params.map(Into::into),
        durable: input.durable,
    })
}

fn decode_skill_source(input: MobSkillSourceInput) -> SkillSource {
    match input {
        MobSkillSourceInput::Inline { content } => SkillSource::Inline { content },
        MobSkillSourceInput::Path { path } => SkillSource::Path { path },
    }
}

fn decode_backend(input: MobBackendConfigInput) -> BackendConfig {
    BackendConfig {
        default: decode_backend_kind(input.default),
        external: input.external.map(|external| ExternalBackendConfig {
            address_base: external.address_base,
            supervisor_bridge: external.supervisor_bridge.map(|supervisor_bridge| {
                SupervisorBridgeEndpointConfig {
                    bind_address: supervisor_bridge.bind_address,
                    advertised_address: supervisor_bridge.advertised_address,
                }
            }),
        }),
    }
}

fn decode_backend_kind(input: WireMobBackendKind) -> MobBackendKind {
    match input {
        WireMobBackendKind::Session => MobBackendKind::Session,
        WireMobBackendKind::External => MobBackendKind::External,
    }
}

fn decode_runtime_mode(input: WireMobRuntimeMode) -> MobRuntimeMode {
    match input {
        WireMobRuntimeMode::AutonomousHost => MobRuntimeMode::AutonomousHost,
        WireMobRuntimeMode::TurnDriven => MobRuntimeMode::TurnDriven,
    }
}

fn decode_flow_spec(
    flow_id: String,
    input: MobFlowSpecInput,
) -> Result<(FlowId, FlowSpec), String> {
    Ok((
        FlowId::from(flow_id),
        FlowSpec::new(
            input.description,
            input
                .steps
                .into_iter()
                .map(|(step_id, step)| decode_flow_step(step_id, step))
                .collect::<Result<IndexMap<_, _>, _>>()?,
            input.root.map(decode_frame_spec).transpose()?,
        ),
    ))
}

fn decode_flow_step(
    step_id: String,
    input: MobFlowStepInput,
) -> Result<(StepId, FlowStepSpec), String> {
    Ok((
        StepId::from(step_id),
        FlowStepSpec {
            role: ProfileName::from(input.role),
            message: ContentInput::try_from(input.message)
                .map_err(|error| format!("invalid flow step message: {error}"))?,
            depends_on: input.depends_on.into_iter().map(StepId::from).collect(),
            dispatch_mode: decode_dispatch_mode(input.dispatch_mode),
            collection_policy: decode_collection_policy(input.collection_policy),
            condition: input.condition.map(decode_condition).transpose()?,
            timeout_ms: input.timeout_ms,
            expected_schema_ref: input
                .expected_schema_ref
                .map(|raw| FlowSchemaRef::parse(&raw))
                .transpose()
                .map_err(|error| format!("invalid expected_schema_ref: {error}"))?,
            branch: input.branch.map(BranchId::from),
            depends_on_mode: decode_dependency_mode(input.depends_on_mode),
            allowed_tools: input.allowed_tools,
            blocked_tools: input.blocked_tools,
            failure_policy: decode_failure_policy(input.failure_policy),
            output_format: input.output_format.map(decode_step_output_format),
        },
    ))
}

fn decode_dispatch_mode(input: MobDispatchModeInput) -> DispatchMode {
    match input {
        MobDispatchModeInput::FanOut => DispatchMode::FanOut,
        MobDispatchModeInput::OneToOne => DispatchMode::OneToOne,
        MobDispatchModeInput::FanIn => DispatchMode::FanIn,
    }
}

fn decode_collection_policy(input: MobCollectionPolicyInput) -> CollectionPolicy {
    match input {
        MobCollectionPolicyInput::All => CollectionPolicy::All,
        MobCollectionPolicyInput::Any => CollectionPolicy::Any,
        MobCollectionPolicyInput::Quorum { n } => CollectionPolicy::Quorum { n },
    }
}

fn decode_dependency_mode(input: MobDependencyModeInput) -> DependencyMode {
    match input {
        MobDependencyModeInput::All => DependencyMode::All,
        MobDependencyModeInput::Any => DependencyMode::Any,
    }
}

fn decode_failure_policy(input: MobFlowNodeFailurePolicyInput) -> FlowNodeFailurePolicy {
    match input {
        MobFlowNodeFailurePolicyInput::Escalate => FlowNodeFailurePolicy::Escalate,
        MobFlowNodeFailurePolicyInput::Continue => FlowNodeFailurePolicy::Continue,
    }
}

fn decode_step_output_format(input: MobStepOutputFormatInput) -> StepOutputFormat {
    match input {
        MobStepOutputFormatInput::Json => StepOutputFormat::Json,
        MobStepOutputFormatInput::Text => StepOutputFormat::Text,
    }
}

fn decode_condition(input: MobConditionExprInput) -> Result<ConditionExpr, String> {
    Ok(match input {
        MobConditionExprInput::Eq { path, value } => ConditionExpr::Eq { path, value },
        MobConditionExprInput::In { path, values } => ConditionExpr::In { path, values },
        MobConditionExprInput::Gt { path, value } => ConditionExpr::Gt { path, value },
        MobConditionExprInput::Lt { path, value } => ConditionExpr::Lt { path, value },
        MobConditionExprInput::And { exprs } => ConditionExpr::And {
            exprs: exprs
                .into_iter()
                .map(decode_condition)
                .collect::<Result<Vec<_>, _>>()?,
        },
        MobConditionExprInput::Or { exprs } => ConditionExpr::Or {
            exprs: exprs
                .into_iter()
                .map(decode_condition)
                .collect::<Result<Vec<_>, _>>()?,
        },
        MobConditionExprInput::Not { expr } => ConditionExpr::Not {
            expr: Box::new(decode_condition(*expr)?),
        },
    })
}

fn decode_frame_spec(input: MobFrameSpecInput) -> Result<FrameSpec, String> {
    Ok(FrameSpec {
        nodes: input
            .nodes
            .into_iter()
            .map(|(node_id, node)| decode_flow_node(node_id, node))
            .collect::<Result<IndexMap<_, _>, _>>()?,
    })
}

fn decode_flow_node(
    node_id: String,
    input: MobFlowNodeInput,
) -> Result<(FlowNodeId, FlowNodeSpec), String> {
    Ok((
        FlowNodeId::from(node_id),
        match input {
            MobFlowNodeInput::Step(step) => FlowNodeSpec::Step(decode_frame_step(step)),
            MobFlowNodeInput::RepeatUntil(loop_spec) => {
                FlowNodeSpec::RepeatUntil(decode_repeat_until(loop_spec)?)
            }
        },
    ))
}

fn decode_frame_step(input: MobFrameStepInput) -> FrameStepSpec {
    FrameStepSpec {
        step_id: StepId::from(input.step_id),
        depends_on: input.depends_on.into_iter().map(FlowNodeId::from).collect(),
        depends_on_mode: decode_dependency_mode(input.depends_on_mode),
        branch: input.branch.map(BranchId::from),
        failure_policy: decode_failure_policy(input.failure_policy),
    }
}

fn decode_repeat_until(input: MobRepeatUntilInput) -> Result<RepeatUntilSpec, String> {
    Ok(RepeatUntilSpec {
        loop_id: LoopId::from(input.loop_id),
        depends_on: input.depends_on.into_iter().map(FlowNodeId::from).collect(),
        depends_on_mode: decode_dependency_mode(input.depends_on_mode),
        body: decode_frame_spec(input.body)?,
        until: decode_condition(input.until)?,
        max_iterations: input.max_iterations,
        failure_policy: decode_failure_policy(input.failure_policy),
    })
}

fn decode_topology(input: MobTopologySpecInput) -> TopologySpec {
    TopologySpec {
        mode: match input.mode {
            MobPolicyModeInput::Advisory => PolicyMode::Advisory,
            MobPolicyModeInput::Strict => PolicyMode::Strict,
        },
        rules: input
            .rules
            .into_iter()
            .map(|rule| TopologyRule {
                from_role: ProfileName::from(rule.from_role),
                to_role: ProfileName::from(rule.to_role),
                allowed: rule.allowed,
            })
            .collect(),
    }
}

fn decode_limits(input: MobLimitsSpecInput) -> LimitsSpec {
    LimitsSpec {
        max_flow_duration_ms: input.max_flow_duration_ms,
        max_step_retries: input.max_step_retries,
        max_orphaned_turns: input.max_orphaned_turns,
        cancel_grace_timeout_ms: input.cancel_grace_timeout_ms,
        max_active_nodes: input.max_active_nodes,
        max_active_frames: input.max_active_frames,
        max_frame_depth: input.max_frame_depth,
    }
}

fn decode_spawn_policy(input: MobSpawnPolicyInput) -> SpawnPolicyConfig {
    match input {
        MobSpawnPolicyInput::None => SpawnPolicyConfig::None,
        MobSpawnPolicyInput::Auto { profile_map } => SpawnPolicyConfig::Auto {
            profile_map: profile_map
                .into_iter()
                .map(|(target, profile_name)| (target, ProfileName::from(profile_name)))
                .collect(),
        },
    }
}

fn decode_event_router(input: MobEventRouterConfigInput) -> EventRouterConfig {
    EventRouterConfig {
        buffer_size: input.buffer_size,
        include_patterns: input.include_patterns,
        exclude_patterns: input.exclude_patterns,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_contracts::{
        WireContentInput,
        wire::{
            MobConditionExprInput, MobDispatchModeInput, MobFlowNodeInput, MobFlowSpecInput,
            MobFlowStepInput, MobFrameSpecInput, MobFrameStepInput, MobProfileBindingInput,
            MobProfileInput, MobRepeatUntilInput, MobToolConfigInput,
        },
    };
    use std::collections::BTreeMap;

    #[test]
    fn decode_public_mob_definition_maps_nested_flow_shapes() {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "lead".to_string(),
            MobProfileBindingInput::Inline(MobProfileInput {
                model_fallback: None,
                model: "gpt-5.4".to_string(),
                provider: None,
                self_hosted_server_id: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: vec!["triage".to_string()],
                tools: MobToolConfigInput {
                    comms: true,
                    workgraph: true,
                    mob: true,
                    ..MobToolConfigInput::default()
                },
                peer_description: "lead".to_string(),
                external_addressable: false,
                backend: Some(WireMobBackendKind::External),
                runtime_mode: WireMobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: Some(2),
                output_schema: Some(
                    meerkat_core::OutputSchema::new(serde_json::json!({"type":"object"}))
                        .expect("valid output schema"),
                ),
                provider_params: Some(
                    meerkat_contracts::wire::runtime::WireProviderParamsOverride {
                        reasoning: Some(meerkat_contracts::wire::runtime::WireReasoningMode::Emit),
                        ..Default::default()
                    },
                ),
                durable: false,
            }),
        );

        let mut steps = BTreeMap::new();
        steps.insert(
            "plan".to_string(),
            MobFlowStepInput {
                role: "lead".to_string(),
                message: WireContentInput::Text("Plan work".to_string()),
                depends_on: Vec::new(),
                dispatch_mode: MobDispatchModeInput::OneToOne,
                collection_policy: MobCollectionPolicyInput::All,
                condition: None,
                timeout_ms: Some(5_000),
                expected_schema_ref: Some("#/$defs/plan".to_string()),
                branch: Some("winner".to_string()),
                depends_on_mode: MobDependencyModeInput::All,
                allowed_tools: Some(vec!["comms/send".to_string()]),
                blocked_tools: Some(vec!["mob_create".to_string()]),
                failure_policy: MobFlowNodeFailurePolicyInput::Escalate,
                output_format: Some(MobStepOutputFormatInput::Text),
            },
        );

        let mut nodes = BTreeMap::new();
        nodes.insert(
            "step-1".to_string(),
            MobFlowNodeInput::Step(MobFrameStepInput {
                step_id: "plan".to_string(),
                depends_on: Vec::new(),
                depends_on_mode: MobDependencyModeInput::All,
                branch: Some("winner".to_string()),
                failure_policy: MobFlowNodeFailurePolicyInput::Continue,
            }),
        );
        nodes.insert(
            "loop".to_string(),
            MobFlowNodeInput::RepeatUntil(MobRepeatUntilInput {
                loop_id: "loop-1".to_string(),
                depends_on: vec!["step-1".to_string()],
                depends_on_mode: MobDependencyModeInput::Any,
                body: MobFrameSpecInput {
                    nodes: BTreeMap::from([(
                        "inner".to_string(),
                        MobFlowNodeInput::Step(MobFrameStepInput {
                            step_id: "plan".to_string(),
                            depends_on: Vec::new(),
                            depends_on_mode: MobDependencyModeInput::All,
                            branch: None,
                            failure_policy: MobFlowNodeFailurePolicyInput::Escalate,
                        }),
                    )]),
                },
                until: MobConditionExprInput::Eq {
                    path: "$.done".to_string(),
                    value: serde_json::json!(true),
                },
                max_iterations: 3,
                failure_policy: MobFlowNodeFailurePolicyInput::Escalate,
            }),
        );

        let definition = decode_public_mob_definition(MobDefinitionInput {
            runtime: Default::default(),
            id: "triage".to_string(),
            orchestrator: None,
            profiles,
            models: BTreeMap::new(),
            image_generation_provider: None,
            wiring: Default::default(),
            skills: BTreeMap::new(),
            backend: MobBackendConfigInput::default(),
            flows: BTreeMap::from([(
                "main".to_string(),
                MobFlowSpecInput {
                    description: Some("main flow".to_string()),
                    steps,
                    root: Some(MobFrameSpecInput { nodes }),
                },
            )]),
            topology: None,
            supervisor: None,
            limits: None,
            spawn_policy: None,
            event_router: None,
        })
        .expect("decode typed mob definition");

        let lead = definition
            .profiles
            .get(&ProfileName::from("lead"))
            .expect("lead profile")
            .as_inline()
            .expect("lead profile should be inline");
        assert_eq!(lead.backend, Some(MobBackendKind::External));
        assert_eq!(lead.runtime_mode, MobRuntimeMode::TurnDriven);
        assert!(lead.tools.workgraph);
        assert_eq!(lead.tools.rust_bundles, Vec::<String>::new());

        let flow = definition
            .flows
            .get(&FlowId::from("main"))
            .expect("main flow");
        assert_eq!(flow.description.as_deref(), Some("main flow"));
        assert!(!flow.root.nodes.is_empty());
        let step = flow.steps.get(&StepId::from("plan")).expect("plan step");
        assert_eq!(step.branch, Some(BranchId::from("winner")));
        assert_eq!(step.output_format, Some(StepOutputFormat::Text));
        assert_eq!(step.effective_output_format(), StepOutputFormat::Text);
        assert_eq!(step.failure_policy, FlowNodeFailurePolicy::Escalate);
        let root_node = flow
            .root
            .nodes
            .get(&FlowNodeId::from("step-1"))
            .expect("root step node");
        assert!(
            matches!(
                root_node,
                FlowNodeSpec::Step(root_step)
                    if root_step.failure_policy == FlowNodeFailurePolicy::Continue
            ),
            "an authored advisory frame node must decode as Continue: {root_node:?}"
        );
    }

    fn profile_input(tools: serde_json::Value) -> MobProfileInput {
        serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-6",
            "tools": tools
        }))
        .expect("profile input")
    }

    /// The public profile input carries no tool discovery choice: that is a
    /// host's declaration. A `discovery` key under its tools is refused as
    /// an unknown field, and a decoded profile states no choice.
    #[test]
    fn the_public_profile_input_refuses_a_tool_discovery_choice() {
        for discovery in [
            serde_json::json!({ "mode": "deferred" }),
            serde_json::json!({ "inline": ["orders_lookup"] }),
        ] {
            let error = serde_json::from_value::<MobProfileInput>(serde_json::json!({
                "model": "claude-sonnet-4-6",
                "tools": { "comms": true, "discovery": discovery }
            }))
            .expect_err("a discovery key is no field of the public input");
            assert!(
                error.to_string().contains("unknown field `discovery`"),
                "{error}"
            );
        }
        let decoded = decode_public_profile(profile_input(serde_json::json!({ "comms": true })))
            .expect("decodes");
        assert!(decoded.tools.discovery.is_unset());
    }

    /// A child mob's inline profile carries its opt-in into the definition,
    /// where it persists.
    #[test]
    fn decode_public_mob_definition_keeps_the_bundle_opt_in() {
        let input: MobDefinitionInput = serde_json::from_value(serde_json::json!({
            "id": "opting",
            "profiles": {
                "worker": {
                    "model": "claude-sonnet-4-6",
                    "tools": { "comms": true, "bundles": ["announcements"] }
                }
            }
        }))
        .expect("definition input");
        let definition = decode_public_mob_definition(input).expect("an opt-in decodes");
        let profile = definition
            .profiles
            .get(&ProfileName::from("worker"))
            .and_then(ProfileBinding::as_inline)
            .expect("inline profile");
        assert_eq!(profile.tools.bundles, vec!["announcements".to_string()]);
        assert!(profile.tools.rust_bundles.is_empty());
    }

    /// The opt-in belongs to a child mob's own definition: a realm profile
    /// write or a spawn-time profile cannot carry one.
    #[test]
    fn decode_public_profile_refuses_a_bundle_opt_in() {
        let error = decode_public_profile(profile_input(serde_json::json!({
            "comms": true,
            "bundles": ["announcements"]
        })))
        .expect_err("a standalone profile cannot opt in");
        assert!(
            error.contains("announcements") && error.contains("child mob"),
            "{error}"
        );
    }

    /// An empty or a repeated bundle name is an argument error.
    #[test]
    fn decode_refuses_an_empty_or_repeated_bundle_name() {
        for (bundles, expected) in [
            (serde_json::json!([""]), "empty"),
            (serde_json::json!(["a", "a"]), "twice"),
        ] {
            let input: MobDefinitionInput = serde_json::from_value(serde_json::json!({
                "id": "opting",
                "profiles": {
                    "worker": {
                        "model": "claude-sonnet-4-6",
                        "tools": { "comms": true, "bundles": bundles }
                    }
                }
            }))
            .expect("definition input");
            let error = decode_public_mob_definition(input).expect_err("a malformed opt-in");
            assert!(error.contains(expected), "{error}");
        }
    }

    /// A public profile carries its durable worker flag into the domain
    /// profile; an omitted flag is an ordinary profile.
    #[test]
    fn decode_public_profile_keeps_the_durable_worker_flag() {
        let durable: MobProfileInput = serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-6",
            "tools": { "comms": true },
            "durable": true
        }))
        .expect("durable profile input");
        assert!(decode_public_profile(durable).expect("decodes").durable);
        let ordinary = profile_input(serde_json::json!({ "comms": true }));
        assert!(!decode_public_profile(ordinary).expect("decodes").durable);
    }

    /// A public profile input may state `tools.web_search`, and the decoded
    /// profile keeps the enable it states.
    #[test]
    fn decode_public_profile_keeps_an_enabled_web_search() {
        let input: MobProfileInput = serde_json::from_value(serde_json::json!({
            "model": "claude-sonnet-4-6",
            "tools": { "comms": true, "web_search": true }
        }))
        .expect("a profile input stating web_search is accepted");
        let profile = decode_public_profile(input).expect("decodes");
        let stored = serde_json::to_value(&profile).expect("the profile serializes");
        assert_eq!(
            stored["tools"]["web_search"],
            serde_json::json!(true),
            "the decoded profile states the enable: {}",
            stored["tools"]
        );
    }
}
