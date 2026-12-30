//! Controlling-host portable member-spec compiler (multi-host mobs phase 3,
//! design-spec-compiler-dispatch §3.2).
//!
//! Pure and actor-state-free: identical inputs compile to an identical
//! [`PortableMemberSpec`] and canonical digest. Consumed by `enqueue_spawn`,
//! `spawn_from_policy_inline`, and revival re-materialization. The member
//! host re-runs `build_agent_config` over the DECODED spec — every field row
//! below states its `build_agent_config` twin so "one compiler, one owner"
//! stays checkable.
//!
//! House rules: typed errors only (no silent fallbacks); residual `Inherit`
//! (prompt or policy) is a typed compile failure, never a resolve-to-
//! unrestricted mapping (DEC-P3F-3); secret-bearing value maps are
//! fail-closed rejects, never stripped (R5/A10).

use std::collections::BTreeMap;

use meerkat_contracts::wire::portable_member_spec_digest;
use meerkat_contracts::wire::supervisor_bridge::WireOpaqueJson;
use meerkat_contracts::wire::{
    PortableDefinitionExtract, PortableMemberSpec, PortableSkillSource, PortableSpawnOverlay,
    PortableSystemPrompt, WireMobToolAuthorityContext, WireNonPortableResourceKind,
    WireResolvedToolAccessPolicy, WireSpawnContinuityIntent, WireToolAccessConstraint,
};

use crate::definition::{MobDefinition, SkillSource};
use crate::error::MobError;
use crate::identity::{
    DesiredExecution, DesiredMemberMaterial, DesiredMemberOverlay, DesiredProfileSource,
    IdentityProfileMemberDeclaration,
};
use crate::ids::{AgentIdentity, MobId, ProfileName};
use crate::portable_profile::{project_portable_profile, wire_runtime_mode};
use crate::profile::{Profile, ToolConfig};

pub(crate) fn apply_tool_category_overrides(
    profile: &mut Profile,
    overrides: meerkat_core::ToolCategoryOverrides,
) {
    apply_tool_category_overrides_to_tools(&mut profile.tools, overrides);
}

/// The one rule that switches the tool families of a tool configuration by
/// category overrides: each family's override where there is one, its own
/// switch otherwise, and a disabled family out of the configuration's own
/// grant gate. A spawn's category overrides and a store-owned identity's
/// tool overrides ([`crate::identity::IdentityToolOverrides`]) both apply
/// through it, and so does the public read of what a build of such an
/// identity runs on.
pub(crate) fn apply_tool_category_overrides_to_tools(
    tools: &mut ToolConfig,
    overrides: meerkat_core::ToolCategoryOverrides,
) {
    tools.builtins = overrides.builtins.resolve(tools.builtins);
    tools.shell = overrides.shell.resolve(tools.shell);
    tools.comms = overrides.comms.resolve(tools.comms);
    tools.mob = overrides.mob.resolve(tools.mob);
    tools.memory = overrides.memory.resolve(tools.memory);
    tools.schedule = overrides.schedule.resolve(tools.schedule);
    tools.workgraph = overrides.workgraph.resolve(tools.workgraph);
    tools.image_generation = overrides.image_generation.resolve(tools.image_generation);
    // Web search may be unset on a profile: a spawn's choice replaces the
    // profile's, and `Inherit` keeps it, unset included. The resolved value
    // rides the member's stored profile override, so the spawn's choice
    // holds at every later build of the member. (A placed member's choice
    // rides its spec's overlay instead: its resolver keeps the profile's
    // own value.)
    tools.web_search = overrides.web_search.to_override().or(tools.web_search);
    // A spawn that disables a category also drops its families from the
    // member's own grant gate: an explicit disable still means no such
    // tools, where the gate would mount a gated family closed.
    drop_disabled_families(&mut tools.grant_gated, overrides);
}

/// Take out of `gate` the built-in tool families whose category `overrides`
/// disables: an explicit disable means no such tools, where a gate would
/// mount a gated family closed.
pub(crate) fn drop_disabled_families(
    gate: &mut meerkat_core::tool_grant::GrantGatedTools,
    overrides: meerkat_core::ToolCategoryOverrides,
) {
    let disabled = |category: meerkat_core::ToolCategoryOverride| {
        matches!(category, meerkat_core::ToolCategoryOverride::Disable)
    };
    gate.families.retain(|family| {
        let category = match family.as_str() {
            "shell" => overrides.shell,
            "comms" => overrides.comms,
            "memory" => overrides.memory,
            "schedule" => overrides.schedule,
            "workgraph" => overrides.workgraph,
            "image_generation" => overrides.image_generation,
            "web_search" => overrides.web_search,
            "tasks" | "utility" => overrides.builtins,
            _ => return true,
        };
        !disabled(category)
    });
}

/// R3 case-3 base-prompt seam (ADJ-2): resolves the CONTROLLING host's
/// assembled base system prompt (config/AGENTS.md chain) for remote spawns
/// whose profile carries no skills and no per-spawn prompt override.
///
/// Implemented by the facade over the `AgentFactory` prompt chain and
/// injected at `MobBuilder::with_spawn_base_prompt_source`. ABSENT on a
/// case-3 remote spawn ⇒ typed compile failure — never a silent `Inherit`
/// (which would diverge remote members from local semantics invisibly).
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
pub trait SpawnBasePromptSource: Send + Sync {
    /// Resolve the controlling host's base system prompt text. An EMPTY
    /// resolved base is a truthful answer (compiles to `Disable`); a
    /// resolution fault must be a typed error.
    async fn resolve_base_system_prompt(&self) -> Result<String, MobError>;
}

/// A static, pre-resolved base prompt (explicit injection; also the test
/// seam). The facade implementation resolves the factory chain instead.
pub struct StaticSpawnBasePromptSource(pub String);

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl SpawnBasePromptSource for StaticSpawnBasePromptSource {
    async fn resolve_base_system_prompt(&self) -> Result<String, MobError> {
        Ok(self.0.clone())
    }
}

/// ADJ-2 facade-chain implementation: resolves the controlling host's base
/// system prompt through the ONE meerkat prompt-assembly precedence chain
/// (`system_prompt_file` → config inline → AGENTS.md → default) — exactly
/// what the factory's `Inherit` resolution produces for a local skill-less
/// member, minus the per-session appended sections (skill inventory, tool
/// instructions), which are session facts, not base-prompt facts.
///
/// Lives in meerkat-mob (which depends on the facade) because the facade
/// cannot name this crate's trait; composition surfaces (CLI, embedders)
/// construct it with the SAME config + context root their factory uses.
#[cfg(not(target_arch = "wasm32"))]
pub struct FactoryChainSpawnBasePromptSource {
    config: std::sync::Arc<meerkat::Config>,
    context_root: Option<std::path::PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FactoryChainSpawnBasePromptSource {
    pub fn new(
        config: std::sync::Arc<meerkat::Config>,
        context_root: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            config,
            context_root,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait::async_trait]
impl SpawnBasePromptSource for FactoryChainSpawnBasePromptSource {
    async fn resolve_base_system_prompt(&self) -> Result<String, MobError> {
        meerkat::assemble_system_prompt(
            &self.config,
            &meerkat::SystemPromptOverride::Inherit,
            self.context_root.as_deref(),
            &[],
            "",
        )
        .await
        .map_err(|error| {
            MobError::WiringError(format!(
                "controlling-host base system prompt resolution failed: {error}"
            ))
        })
    }
}

/// Inputs to [`compile_portable_member_spec`] — the same resolved material
/// `build_agent_config` would receive, plus the overlay inputs straight from
/// the spawn-spec destructure.
pub(crate) struct CompileMemberSpecParams<'a> {
    pub mob_id: &'a MobId,
    /// The incarnation of the controlling mob the operator authority minted
    /// for a `tools.mob` member is bound to.
    pub mob_incarnation: meerkat_core::service::LiveMobIncarnation,
    pub profile_name: &'a ProfileName,
    pub agent_identity: &'a AgentIdentity,
    /// AFTER override/realm/inherited-open resolution.
    pub profile: &'a Profile,
    pub definition: &'a MobDefinition,
    pub context: Option<&'a serde_json::Value>,
    pub labels: Option<&'a BTreeMap<String, String>>,
    pub additional_instructions: Option<&'a Vec<String>>,
    pub system_prompt_override: Option<&'a super::handle::SpawnSystemPromptOverride>,
    pub tool_access_policy: Option<&'a meerkat_core::ops::ToolAccessPolicy>,
    pub tool_category_overrides: meerkat_core::ToolCategoryOverrides,
    pub application_tool_policy: &'a meerkat_core::ApplicationToolPolicyBinding,
    pub auth_binding: Option<&'a meerkat_core::AuthBindingRef>,
    pub budget_limits: Option<&'a meerkat_core::BudgetLimits>,
    /// The SELECTED runtime mode (spec-or-profile resolution).
    pub runtime_mode: crate::MobRuntimeMode,
    pub continuity_intent: &'a super::handle::SpawnContinuityIntent,
    /// R3 case-3 seam (ADJ-2). `None` ⇒ case-3 remote spawns fail typed.
    pub base_prompt: Option<&'a dyn SpawnBasePromptSource>,
    /// Non-portable resolve-to-disabled record. v1: always empty — the
    /// inherited-filter case is hard-denied at the ladder (ADJ-6), so the
    /// projection field stays a typed always-empty record.
    pub non_portable_disabled: Vec<WireNonPortableResourceKind>,
    /// The spawn request's operator authority ceiling. `None` compiles the
    /// default operator authority exactly as before ceilings existed.
    pub operator_authority_ceiling: Option<&'a super::MemberOperatorAuthorityCeiling>,
    /// The controlling host gives this placed member the work order tools:
    /// its builder names the member's role profile for them
    /// (`MobBuilder::with_placed_member_work_order_tools`), or the role's
    /// profile sets its `placed_work_orders` key. `false` compiles the spec
    /// exactly as before the tools existed.
    pub work_orders: bool,
}

/// Inputs for compiling the sole durable, authority-free member material.
///
/// `resolved_profile` is present only when the declaration names a canonical
/// definition/realm profile. A declaration carrying `profile_override`
/// already supplies the exact portable profile and therefore must not also
/// carry a second mutable profile copy.
pub(crate) struct CompileDesiredMemberMaterialParams<'a> {
    pub agent_identity: &'a AgentIdentity,
    pub declaration: &'a IdentityProfileMemberDeclaration,
    pub resolved_profile: Option<&'a Profile>,
    pub definition: &'a MobDefinition,
    pub base_prompt: Option<&'a dyn SpawnBasePromptSource>,
    pub non_portable_disabled: Vec<WireNonPortableResourceKind>,
}

/// Canonical wire ordering for an unordered tool-name set: the digest-covered
/// spec must hash identically for identical policies.
fn sorted_tool_names(names: &meerkat_core::types::ToolNameSet) -> Vec<String> {
    let mut sorted: Vec<String> = names.iter().map(|name| name.as_str().to_string()).collect();
    sorted.sort();
    sorted
}

/// Compile the exact authority-free desired material sealed by identity
/// intent. This function never receives a mob id, continuity target, operator
/// authority, callback dispatcher, or secret value.
pub(crate) async fn compile_desired_member_material(
    params: CompileDesiredMemberMaterialParams<'_>,
) -> Result<DesiredMemberMaterial, MobError> {
    let CompileDesiredMemberMaterialParams {
        agent_identity,
        declaration,
        resolved_profile,
        definition,
        base_prompt,
        non_portable_disabled,
    } = params;

    declaration.validate().map_err(|error| {
        MobError::WiringError(format!(
            "identity declaration for '{agent_identity}' is invalid: {error}"
        ))
    })?;

    let declared_runtime_mode =
        if matches!(declaration.execution, DesiredExecution::External { .. }) {
            Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven)
        } else {
            declaration.runtime_mode
        };
    let (mut portable_profile, profile_source) = match (
        &declaration.profile_override,
        resolved_profile,
    ) {
        (Some(portable), None) => {
            let mut portable = portable.clone();
            // A profile override is sealed with no council source
            // restriction: one that repeats its role's is left out (the
            // council tool reads the role's definition profile), one the
            // role does not declare is refused, never dropped.
            crate::council_restriction::seal_override_deny(
                definition,
                &declaration.profile_name,
                &mut portable.tools.deny,
            )?;
            if let Some(model) = &declaration.model_override {
                portable.model.clone_from(model);
            }
            if let Some(external_addressable) = declaration.external_addressable_override {
                portable.external_addressable = external_addressable;
            }
            (portable, DesiredProfileSource::Override)
        }
        (None, Some(profile)) => {
            let mut profile = profile.clone();
            // An identity's material carries no tool grant gate (its
            // portable form refuses one). A member built from it is built
            // from its role's definition, so its build takes the role's
            // current gate as its own at every build (`profile_source`). A
            // placement, which would drop the gate, refused a gated profile
            // before this compile.
            profile.tools.grant_gated = meerkat_core::tool_grant::GrantGatedTools::default();
            // Nor a council source restriction: the council tool reads it
            // from the role's definition profile at each council, so the
            // sealed material holds no copy that could outlive it.
            crate::council_restriction::leave_out_of_member_record(&mut profile);
            if let Some(model) = &declaration.model_override {
                profile.model.clone_from(model);
            }
            if let Some(external_addressable) = declaration.external_addressable_override {
                profile.external_addressable = external_addressable;
            }
            let runtime_mode = declared_runtime_mode
                .map(domain_runtime_mode)
                .unwrap_or(profile.runtime_mode);
            let portable = project_portable_profile(
                &profile,
                runtime_mode,
                &definition.models,
                agent_identity.as_str(),
                declaration.profile_name.as_str(),
                non_portable_disabled,
            )
            .map_err(MobError::WiringError)?;
            (portable, DesiredProfileSource::Definition)
        }
        (Some(_), Some(_)) => {
            return Err(MobError::Internal(format!(
                "identity declaration compiler received both portable and resolved profiles for '{agent_identity}'"
            )));
        }
        (None, None) => {
            return Err(MobError::Internal(format!(
                "identity declaration compiler received no resolved profile for '{agent_identity}'"
            )));
        }
    };

    if portable_profile.model_fallback.is_none() {
        portable_profile.model_fallback = definition.runtime.model_fallback.clone();
    }
    let runtime_mode = declared_runtime_mode.unwrap_or(portable_profile.runtime_mode);
    portable_profile.runtime_mode = runtime_mode;
    let skills = compile_inline_skills(
        definition,
        &portable_profile.skills,
        &declaration.profile_name,
    )
    .await?;
    let system_prompt = resolve_portable_system_prompt(
        agent_identity,
        &declaration.profile_name,
        &portable_profile.skills,
        &skills,
        declaration.system_prompt_override.as_ref(),
        base_prompt,
    )
    .await?;

    let mut profile_names = definition
        .profiles
        .keys()
        .map(|profile| profile.as_str().to_string())
        .collect::<Vec<_>>();
    if profile_names
        .binary_search_by(|name| name.as_str().cmp(declaration.profile_name.as_str()))
        .is_err()
    {
        profile_names.push(declaration.profile_name.as_str().to_string());
        profile_names.sort();
    }
    let mut required_local_callback_tools = declaration.required_local_callback_tools.clone();
    required_local_callback_tools.sort_by(|left, right| left.name.cmp(&right.name));
    let material = DesiredMemberMaterial {
        profile_name: declaration.profile_name.clone(),
        profile: portable_profile,
        profile_source,
        definition_extract: PortableDefinitionExtract {
            models: definition.models.clone(),
            image_generation_provider: definition.image_generation_provider,
            skills,
            profile_names,
        },
        overlay: DesiredMemberOverlay {
            context: declaration.context.clone(),
            labels: declaration.labels.clone(),
            additional_instructions: declaration.additional_instructions.clone(),
            system_prompt: Some(system_prompt),
            tool_access_policy: declaration.tool_access_policy.clone(),
            tool_category_overrides: meerkat_core::ToolCategoryOverrides::default(),
            application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
            auth_binding: declaration.auth_binding.clone(),
            budget_limits: declaration.budget_limits.clone(),
            runtime_mode,
        },
        required_env_keys: declaration.required_env_keys.clone(),
        required_local_callback_tools,
        execution: declaration.execution.clone(),
    };
    material.validate().map_err(|error| {
        MobError::WiringError(format!(
            "compiled identity material for '{agent_identity}' is invalid: {error}"
        ))
    })?;
    Ok(material)
}

/// Lower one already sealed authority-free desired member into the existing
/// local resume mechanic. This path never recompiles caller material and
/// never carries the one-shot initial delivery; the identity reconciler owns
/// that effect separately by stable `InputId`.
pub(crate) fn spawn_spec_from_desired_member(
    identity: &AgentIdentity,
    session: &crate::identity::DesiredSessionTarget,
    member: &crate::identity::DesiredMemberSpec,
) -> Result<super::handle::SpawnMemberSpec, MobError> {
    use meerkat_contracts::wire::{PortableSystemPrompt, WireResolvedToolAccessPolicy};

    member.validate().map_err(|error| {
        MobError::WiringError(format!(
            "sealed desired member for '{identity}' is invalid: {error}"
        ))
    })?;
    let material = &member.material;
    let mut profile = crate::portable_profile::rehydrate_portable_profile(&material.profile)
        .map_err(|error| {
            MobError::WiringError(format!(
                "sealed desired profile for '{identity}' cannot be materialized: {error}"
            ))
        })?;
    apply_tool_category_overrides(&mut profile, material.overlay.tool_category_overrides);
    let mut spec =
        super::handle::SpawnMemberSpec::new(material.profile_name.clone(), identity.clone());
    spec.initial_message = None;
    spec.launch_mode = crate::launch::MemberLaunchMode::Resume {
        bridge_session_id: session.session_id.clone(),
        resume_from_role: None,
    };
    spec.runtime_mode = Some(domain_runtime_mode(material.overlay.runtime_mode));
    spec.context = material
        .overlay
        .context
        .as_ref()
        .map(|value| value.to_value())
        .transpose()
        .map_err(|error| {
            MobError::WiringError(format!(
                "sealed desired context for '{identity}' is malformed: {error}"
            ))
        })?;
    spec.labels = material.overlay.labels.clone();
    spec.additional_instructions = material.overlay.additional_instructions.clone();
    spec.tool_access_policy =
        material
            .overlay
            .tool_access_policy
            .as_ref()
            .map(|policy| match policy {
                WireResolvedToolAccessPolicy::AllowList(names) => {
                    meerkat_core::ops::ToolAccessPolicy::AllowList(names.iter().cloned().collect())
                }
                WireResolvedToolAccessPolicy::DenyList(names) => {
                    meerkat_core::ops::ToolAccessPolicy::DenyList(names.iter().cloned().collect())
                }
                WireResolvedToolAccessPolicy::ReadOnly => {
                    meerkat_core::ops::ToolAccessPolicy::ReadOnly
                }
                WireResolvedToolAccessPolicy::Constraints(constraints) => {
                    meerkat_core::ops::ToolAccessPolicy::Constraints(
                        constraints.iter().map(domain_tool_constraint).collect(),
                    )
                }
            });
    spec.tool_category_overrides.web_search = material.overlay.tool_category_overrides.web_search;
    // Validated desired material is a selected policy value (an intentional
    // Unmanaged included), never an absent choice.
    spec.application_tool_policy = Some(material.overlay.application_tool_policy.clone());
    spec.auth_binding = material.overlay.auth_binding.clone().map(Into::into);
    spec.budget_limits = material.overlay.budget_limits.clone();
    spec.system_prompt_override =
        material
            .overlay
            .system_prompt
            .as_ref()
            .map(|prompt| match prompt {
                PortableSystemPrompt::Set { text } => {
                    super::handle::SpawnSystemPromptOverride::Replace(text.clone())
                }
                PortableSystemPrompt::Disable => super::handle::SpawnSystemPromptOverride::Disable,
            });
    spec.override_profile = Some(profile);
    spec.continuity_intent = super::handle::SpawnContinuityIntent::DurableIdentity {
        continuity_key: identity.as_str().to_string(),
    };
    match &material.execution {
        DesiredExecution::ControllingSession => {
            spec.binding = Some(crate::RuntimeBinding::Session);
        }
        DesiredExecution::PlacedSession { .. } => {
            return Err(MobError::WiringError(format!(
                "identity '{identity}' placed-session recovery is not available in the local convergence slice"
            )));
        }
        DesiredExecution::AnyBoundHostSession => {
            return Err(MobError::WiringError(format!(
                "identity '{identity}' requires a fresh bound-host observation before materialization"
            )));
        }
        DesiredExecution::External { .. } => {
            return Err(MobError::WiringError(format!(
                "identity '{identity}' requires fresh external ceremony/trust before materialization"
            )));
        }
    }
    Ok(spec)
}

fn domain_runtime_mode(mode: meerkat_contracts::wire::WireMobRuntimeMode) -> crate::MobRuntimeMode {
    match mode {
        meerkat_contracts::wire::WireMobRuntimeMode::AutonomousHost => {
            crate::MobRuntimeMode::AutonomousHost
        }
        meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven => {
            crate::MobRuntimeMode::TurnDriven
        }
    }
}

async fn compile_inline_skills(
    definition: &MobDefinition,
    skill_names: &[String],
    profile_name: &ProfileName,
) -> Result<BTreeMap<String, PortableSkillSource>, MobError> {
    let mut skills = BTreeMap::new();
    for skill_name in skill_names {
        let source = definition.skills.get(skill_name).ok_or_else(|| {
            MobError::WiringError(format!(
                "profile '{profile_name}' references skill '{skill_name}' that is not defined in the mob definition"
            ))
        })?;
        let inline = match source {
            SkillSource::Inline { content } => PortableSkillSource::Inline {
                content: content.clone(),
            },
            SkillSource::Path { path } => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let content = tokio::fs::read_to_string(path).await.map_err(|error| {
                        MobError::WiringError(format!(
                            "failed to read skill file '{path}' for skill '{skill_name}' while compiling portable member material: {error}"
                        ))
                    })?;
                    PortableSkillSource::Inline { content }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    return Err(MobError::WiringError(format!(
                        "file-based skill path '{path}' cannot be compiled into portable member material on wasm32"
                    )));
                }
            }
        };
        skills.insert(skill_name.clone(), inline);
    }
    Ok(skills)
}

async fn resolve_portable_system_prompt(
    agent_identity: &AgentIdentity,
    profile_name: &ProfileName,
    skill_names: &[String],
    skills: &BTreeMap<String, PortableSkillSource>,
    override_value: Option<&PortableSystemPrompt>,
    base_prompt: Option<&dyn SpawnBasePromptSource>,
) -> Result<PortableSystemPrompt, MobError> {
    if let Some(override_value) = override_value {
        return Ok(override_value.clone());
    }
    let assembled = assemble_inline_skill_prompt(skill_names, skills);
    if !assembled.is_empty() {
        return Ok(PortableSystemPrompt::Set { text: assembled });
    }
    let Some(base_prompt) = base_prompt else {
        return Err(MobError::WiringError(format!(
            "member material for '{agent_identity}' needs the controlling host's base system prompt (profile '{profile_name}' has no skills and no prompt override) but no SpawnBasePromptSource is wired; inject one via MobBuilder::with_spawn_base_prompt_source (never a silent Inherit)"
        )));
    };
    let base = base_prompt.resolve_base_system_prompt().await?;
    if base.is_empty() {
        Ok(PortableSystemPrompt::Disable)
    } else {
        Ok(PortableSystemPrompt::Set { text: base })
    }
}

fn resolved_tool_access_policy(
    policy: Option<&meerkat_core::ops::ToolAccessPolicy>,
    agent_identity: &AgentIdentity,
) -> Result<Option<WireResolvedToolAccessPolicy>, MobError> {
    match policy {
        None => Ok(None),
        Some(meerkat_core::ops::ToolAccessPolicy::AllowList(names)) => Ok(Some(
            WireResolvedToolAccessPolicy::AllowList(sorted_tool_names(names)),
        )),
        Some(meerkat_core::ops::ToolAccessPolicy::DenyList(names)) => Ok(Some(
            WireResolvedToolAccessPolicy::DenyList(sorted_tool_names(names)),
        )),
        Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly) => {
            Ok(Some(WireResolvedToolAccessPolicy::ReadOnly))
        }
        Some(meerkat_core::ops::ToolAccessPolicy::Constraints(constraints)) => {
            if constraints.is_empty() {
                return Err(MobError::WiringError(format!(
                    "tool access constraints for member '{agent_identity}' must not be empty"
                )));
            }
            Ok(Some(WireResolvedToolAccessPolicy::Constraints(
                constraints.iter().map(wire_tool_constraint).collect(),
            )))
        }
        Some(meerkat_core::ops::ToolAccessPolicy::Inherit) => Err(MobError::WiringError(format!(
            "tool access policy for member '{agent_identity}' is still Inherit at material compile; callers must resolve it before the actor seals desired material"
        ))),
    }
}

fn wire_tool_constraint(
    constraint: &meerkat_core::ops::ToolAccessConstraint,
) -> WireToolAccessConstraint {
    match constraint {
        meerkat_core::ops::ToolAccessConstraint::AllowNames(names) => {
            WireToolAccessConstraint::AllowNames(sorted_tool_names(names))
        }
        meerkat_core::ops::ToolAccessConstraint::DenyNames(names) => {
            WireToolAccessConstraint::DenyNames(sorted_tool_names(names))
        }
        meerkat_core::ops::ToolAccessConstraint::ReadOnly => WireToolAccessConstraint::ReadOnly,
    }
}

fn domain_tool_constraint(
    constraint: &WireToolAccessConstraint,
) -> meerkat_core::ops::ToolAccessConstraint {
    match constraint {
        WireToolAccessConstraint::AllowNames(names) => {
            meerkat_core::ops::ToolAccessConstraint::AllowNames(names.iter().cloned().collect())
        }
        WireToolAccessConstraint::DenyNames(names) => {
            meerkat_core::ops::ToolAccessConstraint::DenyNames(names.iter().cloned().collect())
        }
        WireToolAccessConstraint::ReadOnly => meerkat_core::ops::ToolAccessConstraint::ReadOnly,
    }
}

/// Output of the compiler: the digest-covered spec, its canonical digest
/// (computed EXACTLY ONCE, here — every later appearance is the machine's
/// copy or the wire echo, never a shell recompute), and the minted operator
/// authority when `profile.tools.mob`.
#[derive(Debug)]
pub(crate) struct CompiledMemberSpec {
    pub spec: PortableMemberSpec,
    pub digest: String,
    /// Minted iff `profile.tools.mob`; durably recorded before dispatch
    /// (ADJ-15 — write-site lives with the spawn ladder open, same
    /// transition witness as the spec's authority context).
    pub operator_authority: Option<meerkat_core::service::MobToolAuthorityContext>,
}

pub(crate) async fn compile_portable_member_spec(
    params: CompileMemberSpecParams<'_>,
) -> Result<CompiledMemberSpec, MobError> {
    let CompileMemberSpecParams {
        mob_id,
        mob_incarnation,
        profile_name,
        agent_identity,
        profile,
        definition,
        context,
        labels,
        additional_instructions,
        system_prompt_override,
        tool_access_policy,
        tool_category_overrides,
        application_tool_policy,
        auth_binding,
        budget_limits,
        runtime_mode,
        continuity_intent,
        base_prompt,
        non_portable_disabled,
        operator_authority_ceiling,
        work_orders,
    } = params;

    // A ceiling whose narrowing could not hold is refused before anything is
    // compiled, whatever the profile's mob tools setting.
    if let Some(ceiling) = operator_authority_ceiling {
        ceiling
            .check()
            .map_err(|reason| MobError::OperatorAuthorityCeilingRefused {
                agent_identity: agent_identity.clone(),
                reason,
            })?;
    }
    // A member whose tool grant gate (its own, or its role's, which the
    // placed profile carries) names anything is not placed: its grants live
    // in this host's runtime store, which a member built on another host
    // never reads, so the gate is never dropped silently.
    if !profile.tools.grant_gated.is_empty() {
        return Err(MobError::WiringError(format!(
            "member '{agent_identity}' has a tool grant gate (its own or its role's), so it \
             cannot be placed on another host"
        )));
    }

    let system_prompt_override =
        system_prompt_override.map(|override_value| match override_value {
            super::handle::SpawnSystemPromptOverride::Replace(prompt) => {
                PortableSystemPrompt::Set {
                    text: prompt.clone(),
                }
            }
            super::handle::SpawnSystemPromptOverride::Disable => PortableSystemPrompt::Disable,
        });
    let tool_access_policy = resolved_tool_access_policy(tool_access_policy, agent_identity)?;
    let declaration = IdentityProfileMemberDeclaration {
        profile_name: profile_name.clone(),
        profile_override: None,
        model_override: None,
        external_addressable_override: None,
        context: context.map(WireOpaqueJson::from_value),
        labels: labels.cloned(),
        additional_instructions: additional_instructions.cloned(),
        system_prompt_override,
        tool_access_policy,
        auth_binding: auth_binding.cloned().map(Into::into),
        budget_limits: budget_limits.cloned(),
        runtime_mode: Some(wire_runtime_mode(runtime_mode)),
        required_env_keys: Vec::new(),
        required_local_callback_tools: Vec::new(),
        execution: DesiredExecution::ControllingSession,
    };
    let mut material = compile_desired_member_material(CompileDesiredMemberMaterialParams {
        agent_identity,
        declaration: &declaration,
        resolved_profile: Some(profile),
        definition,
        base_prompt,
        non_portable_disabled,
    })
    .await?;
    material.overlay.tool_category_overrides = tool_category_overrides;
    material.overlay.application_tool_policy = application_tool_policy.clone();

    // Operator authority: mint via the build.rs:249-273 path, then PROJECT
    // to the wire (visibility composition only; dispatch authority is
    // re-resolved controlling-side from the durable record, R6).
    let operator_authority = if profile.tools.mob {
        let (_override_mob, authority) =
            crate::build::resolve_profile_mob_operator_access(profile, None);
        match authority {
            Some(authority_context) => {
                let profile_names = definition
                    .profiles
                    .keys()
                    .map(|profile| profile.as_str().to_string())
                    .collect::<Vec<_>>();
                let authority_context =
                    meerkat_runtime::mob_operator_authority::grant_spawn_profiles_in_mob(
                        &authority_context,
                        mob_id.as_str(),
                        mob_incarnation,
                        profile_names,
                    )
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "generated mob operator authority rejected default spawn profiles for remote spawn of '{agent_identity}': {error}"
                        ))
                    })?;
                // A placed member's ONLY channel to its mob is the upcall
                // lane; the phase exit gate (plan §17 T-19: upcall
                // `list_members` / `retire_member` complete) requires the
                // re-minted authority to carry manage scope of the CURRENT
                // mob, so the durable record's facts include it, unless the
                // spawn request's ceiling drops it.
                Some(match operator_authority_ceiling {
                    None => meerkat_runtime::mob_operator_authority::grant_manage_mob(
                        &authority_context,
                        mob_id.as_str(),
                        mob_incarnation,
                    )
                    .map_err(|error| {
                        MobError::Internal(format!(
                            "generated mob operator authority rejected current-mob manage scope for remote spawn of '{agent_identity}': {error}"
                        ))
                    })?,
                    Some(ceiling) => ceiling
                        .apply(&authority_context, mob_id.as_str(), mob_incarnation)
                        .map_err(|error| {
                            MobError::Internal(format!(
                                "generated mob operator authority rejected the operator authority ceiling for remote spawn of '{agent_identity}': {error}"
                            ))
                        })?,
                })
            }
            None => None,
        }
    } else {
        None
    };
    let mob_tool_authority_context = operator_authority
        .as_ref()
        .map(project_mob_tool_authority_context)
        .transpose()?;
    let DesiredMemberMaterial {
        profile: portable_profile,
        definition_extract,
        overlay,
        required_env_keys,
        ..
    } = material;
    let DesiredMemberOverlay {
        context,
        labels,
        additional_instructions,
        system_prompt,
        tool_access_policy,
        tool_category_overrides,
        application_tool_policy,
        auth_binding,
        budget_limits,
        runtime_mode,
    } = overlay;

    let system_prompt = system_prompt.ok_or_else(|| {
        MobError::Internal(format!(
            "fresh portable member spec for '{agent_identity}' cannot inherit an existing session transcript"
        ))
    })?;
    let spec = PortableMemberSpec {
        mob_id: mob_id.as_str().to_string(),
        profile_name: profile_name.as_str().to_string(),
        agent_identity: agent_identity.as_str().to_string(),
        profile: portable_profile,
        definition_extract,
        overlay: PortableSpawnOverlay {
            context,
            labels,
            additional_instructions,
            system_prompt,
            tool_access_policy,
            tool_category_overrides,
            application_tool_policy: application_tool_policy.clone(),
            mob_tool_authority_context,
            work_orders,
            auth_binding,
            budget_limits,
            runtime_mode,
            continuity_intent: wire_continuity_intent(continuity_intent),
        },
        required_env_keys,
    };

    let digest = portable_member_spec_digest(&spec).map_err(|error| {
        MobError::Internal(format!(
            "portable member spec for '{agent_identity}' failed canonical digest computation: {error}"
        ))
    })?;

    Ok(CompiledMemberSpec {
        spec,
        digest,
        operator_authority,
    })
}

/// Prompt assembly over the ALREADY-INLINED skill map — byte-identical to
/// `build::assemble_system_prompt` output for the same profile (the member
/// host re-derives it from `definition_extract.skills`).
fn assemble_inline_skill_prompt(
    skill_names: &[String],
    skills: &BTreeMap<String, PortableSkillSource>,
) -> String {
    let mut sections = Vec::new();
    for skill_name in skill_names {
        if let Some(PortableSkillSource::Inline { content }) = skills.get(skill_name) {
            sections.push(content.as_str());
        }
    }
    sections.join("\n\n")
}

/// Project the sealed domain authority context onto the wire mirror through
/// its documented serde lane. The seal never serializes; the projection
/// cannot mint authority (portable_spec.rs doc contract).
pub(crate) fn project_mob_tool_authority_context(
    authority: &meerkat_core::service::MobToolAuthorityContext,
) -> Result<WireMobToolAuthorityContext, MobError> {
    let value = serde_json::to_value(authority).map_err(|error| {
        MobError::Internal(format!(
            "mob tool authority context failed wire projection encode: {error}"
        ))
    })?;
    serde_json::from_value(value).map_err(|error| {
        MobError::Internal(format!(
            "mob tool authority context failed wire projection decode: {error}"
        ))
    })
}

fn wire_continuity_intent(
    intent: &super::handle::SpawnContinuityIntent,
) -> WireSpawnContinuityIntent {
    match intent {
        super::handle::SpawnContinuityIntent::Ephemeral => WireSpawnContinuityIntent::Ephemeral,
        super::handle::SpawnContinuityIntent::DurableIdentity { continuity_key } => {
            WireSpawnContinuityIntent::DurableIdentity {
                continuity_key: continuity_key.clone(),
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::profile::ToolConfig;

    fn worker_profile() -> Profile {
        Profile {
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
                ..ToolConfig::default()
            },
            peer_description: "compiler unit worker".to_string(),
            external_addressable: true,
            backend: None,
            runtime_mode: crate::MobRuntimeMode::TurnDriven,
            max_inline_peer_notifications: None,
            output_schema: None,
            provider_params: None,
            durable: false,
        }
    }

    fn definition() -> MobDefinition {
        MobDefinition::explicit(MobId::from("compiler-unit"))
    }

    fn params<'a>(
        mob_id: &'a MobId,
        profile_name: &'a ProfileName,
        identity: &'a AgentIdentity,
        profile: &'a Profile,
        definition: &'a MobDefinition,
        base: Option<&'a dyn SpawnBasePromptSource>,
        continuity: &'a super::super::handle::SpawnContinuityIntent,
    ) -> CompileMemberSpecParams<'a> {
        CompileMemberSpecParams {
            mob_id,
            mob_incarnation: crate::tests::fresh_live_incarnation(),
            profile_name,
            agent_identity: identity,
            profile,
            definition,
            context: None,
            labels: None,
            additional_instructions: None,
            system_prompt_override: None,
            tool_access_policy: None,
            tool_category_overrides: meerkat_core::ToolCategoryOverrides::default(),
            application_tool_policy: &meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
            auth_binding: None,
            budget_limits: None,
            runtime_mode: crate::MobRuntimeMode::TurnDriven,
            continuity_intent: continuity,
            base_prompt: base,
            non_portable_disabled: Vec::new(),
            operator_authority_ceiling: None,
            work_orders: false,
        }
    }

    /// U1: compile determinism + digest recompute agreement.
    #[tokio::test]
    async fn compile_is_deterministic_and_digest_recomputes() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let profile = worker_profile();
        let definition = definition();
        let base = StaticSpawnBasePromptSource("base prompt".to_string());
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let first = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        ))
        .await
        .expect("compile");
        let second = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        ))
        .await
        .expect("compile twice");
        assert_eq!(first.spec, second.spec);
        assert_eq!(first.digest, second.digest);
        assert_eq!(
            first.digest,
            portable_member_spec_digest(&first.spec).expect("recompute"),
        );
    }

    /// The material an identity seals from its role's definition profile
    /// holds no council source restriction: the council tool reads it from
    /// the role's current definition profile at each council, so the sealed
    /// copy carries the profile's tool names only, and no plain `council`
    /// deny in its place (the member stays in its mob).
    #[tokio::test]
    async fn sealed_desired_material_holds_no_council_source_restriction() {
        let identity = AgentIdentity::from("worker-a");
        let mut profile = worker_profile();
        profile.tools.deny = vec![
            "shell".to_string(),
            "council outside syn-a syn-b".to_string(),
        ];
        let definition = definition();
        let declaration = IdentityProfileMemberDeclaration {
            profile_name: ProfileName::from("worker"),
            profile_override: None,
            model_override: None,
            external_addressable_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            system_prompt_override: Some(PortableSystemPrompt::Disable),
            tool_access_policy: None,
            auth_binding: None,
            budget_limits: None,
            runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
            required_env_keys: Vec::new(),
            required_local_callback_tools: Vec::new(),
            execution: DesiredExecution::ControllingSession,
        };
        let material = compile_desired_member_material(CompileDesiredMemberMaterialParams {
            agent_identity: &identity,
            declaration: &declaration,
            resolved_profile: Some(&profile),
            definition: &definition,
            base_prompt: None,
            non_portable_disabled: Vec::new(),
        })
        .await
        .expect("the material seals");
        material.validate().expect("sealed material round-trips");
        assert_eq!(material.profile.tools.deny, ["shell"]);
    }

    /// A profile override is sealed without a council source restriction
    /// too: one that repeats the role's is left out, and one the role does
    /// not declare is refused, never dropped.
    #[tokio::test]
    async fn a_sealed_profile_override_holds_no_council_source_restriction() {
        let identity = AgentIdentity::from("worker-a");
        let restriction = "council outside syn-a syn-b".to_string();
        let mut role = worker_profile();
        role.tools.deny = vec![restriction.clone()];
        let mut definition = definition();
        definition.profiles.insert(
            ProfileName::from("worker"),
            crate::ProfileBinding::Inline(Box::new(role)),
        );
        let portable = project_portable_profile(
            &worker_profile(),
            worker_profile().runtime_mode,
            &definition.models,
            identity.as_str(),
            "worker",
            Vec::new(),
        )
        .expect("the override projects");
        let seal = |deny: Vec<String>, definition: &MobDefinition| {
            let mut portable = portable.clone();
            portable.tools.deny = deny;
            let declaration = IdentityProfileMemberDeclaration {
                profile_name: ProfileName::from("worker"),
                profile_override: Some(portable),
                model_override: None,
                external_addressable_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                system_prompt_override: Some(PortableSystemPrompt::Disable),
                tool_access_policy: None,
                auth_binding: None,
                budget_limits: None,
                runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
                required_env_keys: Vec::new(),
                required_local_callback_tools: Vec::new(),
                execution: DesiredExecution::ControllingSession,
            };
            let identity = identity.clone();
            let definition = definition.clone();
            async move {
                compile_desired_member_material(CompileDesiredMemberMaterialParams {
                    agent_identity: &identity,
                    declaration: &declaration,
                    resolved_profile: None,
                    definition: &definition,
                    base_prompt: None,
                    non_portable_disabled: Vec::new(),
                })
                .await
            }
        };

        let repeated = seal(vec!["shell".to_string(), restriction.clone()], &definition)
            .await
            .expect("an override that repeats its role's restriction seals");
        assert_eq!(repeated.profile.tools.deny, ["shell"]);

        let refused = seal(vec!["council outside syn-c".to_string()], &definition)
            .await
            .expect_err("an override with a restriction its role does not declare is refused")
            .to_string();
        assert!(
            refused.contains("the profile override of a member of role 'worker'")
                && refused.contains("council source restriction"),
            "{refused}"
        );
    }

    /// An exact MCP access ceiling survives the real desired-material seal
    /// and the recovery compiler: the selected operations stay callable, an
    /// extra raw operation stays refused, and the ceiling is digest-covered.
    #[tokio::test]
    async fn sealed_desired_member_keeps_exact_mcp_access_through_recovery() {
        let identity = AgentIdentity::from("worker-a");
        let mut server = meerkat_core::mcp_config::McpServerConfig::streamable_http(
            "docs",
            "https://mcp.example.invalid/mcp",
            std::collections::HashMap::new(),
        );
        server.tool_names =
            std::collections::BTreeMap::from([("read".to_string(), "docs_read".to_string())]);
        server.access = Some(meerkat_core::McpServerAccess::allowing(["read", "list"]));
        let mut profile = worker_profile();
        profile.tools.mcp_servers = vec![server.clone()];
        let definition = definition();
        let declaration = IdentityProfileMemberDeclaration {
            profile_name: ProfileName::from("worker"),
            profile_override: None,
            model_override: None,
            external_addressable_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            system_prompt_override: Some(PortableSystemPrompt::Disable),
            tool_access_policy: None,
            auth_binding: None,
            budget_limits: None,
            runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
            required_env_keys: Vec::new(),
            required_local_callback_tools: Vec::new(),
            execution: DesiredExecution::ControllingSession,
        };
        let material = compile_desired_member_material(CompileDesiredMemberMaterialParams {
            agent_identity: &identity,
            declaration: &declaration,
            resolved_profile: Some(&profile),
            definition: &definition,
            base_prompt: None,
            non_portable_disabled: Vec::new(),
        })
        .await
        .expect("a valid ceiling seals");
        material.validate().expect("sealed material round-trips");

        let session_id = meerkat_core::SessionId::new();
        let session = crate::identity::DesiredSessionTarget {
            session_id: session_id.clone(),
            lineage_id: meerkat_core::SessionLineageId::for_session(&session_id),
            lineage_generation: meerkat_core::SessionGeneration::INITIAL,
            authority_policy: crate::identity::DesiredSessionAuthorityPolicy::CreateIfAbsent,
        };
        let intent_for = |material| crate::identity::IdentityIntent::Present {
            identity: identity.clone(),
            session: session.clone(),
            member: Box::new(crate::identity::DesiredMemberSpec {
                material,
                initial_delivery: None,
            }),
            wiring_custody: crate::identity::IdentityWiringCustody::IdentityOwned,
            owned_wiring: Default::default(),
        };
        let mut widened = material.clone();
        match widened.profile.tools.mcp_servers.get_mut("docs") {
            Some(meerkat_contracts::wire::PortableMcpDecl::Http { access, .. }) => {
                *access = Some(meerkat_core::McpServerAccess::allowing([
                    "read", "list", "write",
                ]));
            }
            other => panic!("expected the sealed HTTP declaration, got {other:?}"),
        }
        assert_ne!(
            intent_for(material.clone()).digest().unwrap(),
            intent_for(widened).digest().unwrap(),
            "the access ceiling is covered by the intent digest"
        );

        let member = crate::identity::DesiredMemberSpec {
            material,
            initial_delivery: None,
        };
        let recovered = spawn_spec_from_desired_member(&identity, &session, &member)
            .expect("the sealed member recovers");
        let recovered_profile = recovered.override_profile.expect("recovered profile");
        let recovered_server = recovered_profile
            .tools
            .mcp_servers
            .iter()
            .find(|candidate| candidate.name == "docs")
            .expect("recovered MCP server");
        assert_eq!(recovered_server, &server);
        assert!(recovered_server.permits_operation("read"));
        assert!(recovered_server.permits_operation("list"));
        assert!(
            !recovered_server.permits_operation("write"),
            "an extra raw operation stays refused after recovery"
        );
    }

    #[tokio::test]
    async fn desired_material_compiler_seals_overrides_and_canonical_callback_tools() {
        let identity = AgentIdentity::from("worker-a");
        let profile = worker_profile();
        let mut definition = definition();
        definition.runtime.model_fallback = Some(meerkat_core::config::ModelFallbackConfig {
            enabled: Some(false),
            ..Default::default()
        });
        let declaration = IdentityProfileMemberDeclaration {
            profile_name: ProfileName::from("worker"),
            profile_override: None,
            model_override: Some("claude-opus-4-8".to_string()),
            external_addressable_override: Some(false),
            context: None,
            labels: None,
            additional_instructions: None,
            system_prompt_override: Some(PortableSystemPrompt::Disable),
            tool_access_policy: None,
            auth_binding: None,
            budget_limits: None,
            runtime_mode: Some(meerkat_contracts::wire::WireMobRuntimeMode::TurnDriven),
            required_env_keys: Vec::new(),
            required_local_callback_tools: vec![
                crate::identity::DesiredLocalCallbackTool::new(
                    "zeta",
                    "Tool zeta",
                    serde_json::json!({}),
                )
                .unwrap(),
                crate::identity::DesiredLocalCallbackTool::new(
                    "alpha",
                    "Tool alpha",
                    serde_json::json!({}),
                )
                .unwrap(),
            ],
            execution: DesiredExecution::ControllingSession,
        };
        let material = compile_desired_member_material(CompileDesiredMemberMaterialParams {
            agent_identity: &identity,
            declaration: &declaration,
            resolved_profile: Some(&profile),
            definition: &definition,
            base_prompt: None,
            non_portable_disabled: Vec::new(),
        })
        .await
        .expect("compile desired material");

        assert_eq!(material.profile.model, "claude-opus-4-8");
        assert_eq!(
            material.profile.model_fallback,
            definition.runtime.model_fallback
        );
        let mut portable = material.profile.clone();
        portable.model_fallback = None;
        let portable_declaration = IdentityProfileMemberDeclaration {
            profile_override: Some(portable),
            ..declaration.clone()
        };
        let portable_material =
            compile_desired_member_material(CompileDesiredMemberMaterialParams {
                agent_identity: &identity,
                declaration: &portable_declaration,
                resolved_profile: None,
                definition: &definition,
                base_prompt: None,
                non_portable_disabled: Vec::new(),
            })
            .await
            .unwrap();
        assert_eq!(
            portable_material.profile.model_fallback,
            definition.runtime.model_fallback
        );
        assert!(!material.profile.external_addressable);
        assert_eq!(
            material
                .required_local_callback_tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            vec!["alpha", "zeta"]
        );
        material.validate().expect("sealed material is canonical");

        let session_id = meerkat_core::SessionId::new();
        let session = crate::identity::DesiredSessionTarget {
            session_id: session_id.clone(),
            lineage_id: meerkat_core::SessionLineageId::for_session(&session_id),
            lineage_generation: meerkat_core::SessionGeneration::INITIAL,
            authority_policy: crate::identity::DesiredSessionAuthorityPolicy::CreateIfAbsent,
        };
        let intent_for = |material| crate::identity::IdentityIntent::Present {
            identity: identity.clone(),
            session: session.clone(),
            member: Box::new(crate::identity::DesiredMemberSpec {
                material,
                initial_delivery: None,
            }),
            wiring_custody: crate::identity::IdentityWiringCustody::IdentityOwned,
            owned_wiring: Default::default(),
        };
        let original_digest = intent_for(material.clone()).digest().unwrap();
        let mut changed = material.clone();
        changed.required_local_callback_tools[0]
            .description
            .push_str(" changed");
        changed.validate().unwrap();
        assert_ne!(original_digest, intent_for(changed).digest().unwrap());

        let intent = intent_for(material);
        let mut record = crate::identity::IdentityIntentRecord {
            schema_version: crate::identity::IDENTITY_INTENT_SCHEMA_VERSION,
            mob_id: MobId::from("compiler-unit"),
            intent_revision: 4,
            declaration_scope: None,
            declaration_revision: None,
            tombstone_generation: None,
            initial_delivery_generation_highwater: 0,
            retirement_plan: crate::identity::IdentityRetirementPlan::Targets {
                session: session.clone(),
                execution: DesiredExecution::ControllingSession,
                incident_wiring: Default::default(),
            },
            convergence_directive: None,
            intent_digest: intent.digest().unwrap(),
            authority_digest: String::new(),
            intent,
        };
        record.authority_digest = record.canonical_authority_digest().unwrap();
        record.validate().unwrap();
        let current_declaration = match &record.intent {
            crate::identity::IdentityIntent::Present { member, .. } => {
                member.material.member_tool_declaration()
            }
            crate::identity::IdentityIntent::Absent { .. } => unreachable!(),
        };
        let mut declaration = current_declaration;
        declaration.category_overrides.shell = meerkat_core::ToolCategoryOverride::Enable;
        let request = crate::identity::ApplyMemberToolDeclaration {
            mob_id: record.mob_id.clone(),
            agent_identity: identity.clone(),
            request_id: crate::identity::MemberToolMutationId::new("enable-shell").unwrap(),
            expected_intent_revision: 4,
            declaration,
            convergence: crate::identity::IdentityConvergenceMode::Drain { max_wait_ms: 1_000 },
        };
        let (outcome, next) =
            crate::identity::prepare_member_tool_intent_mutation(&record, &request, 100).unwrap();
        assert_eq!(
            outcome,
            crate::identity::MemberToolCommitOutcome::Committed {
                desired_revision: 5
            }
        );
        let next = next.unwrap();
        assert_eq!(next.intent_revision, 5);
        assert_eq!(
            next.convergence_directive
                .as_ref()
                .unwrap()
                .drain_deadline_ms,
            Some(1_100)
        );

        let (desired_session, desired_member) = match &next.intent {
            crate::identity::IdentityIntent::Present {
                session, member, ..
            } => (session, member.as_ref()),
            crate::identity::IdentityIntent::Absent { .. } => unreachable!(),
        };
        let replacement = spawn_spec_from_desired_member(
            &request.agent_identity,
            desired_session,
            desired_member,
        )
        .expect("policy replacement compiles from sealed desired material");
        assert!(
            matches!(
                replacement.launch_mode,
                crate::launch::MemberLaunchMode::Resume {
                    resume_from_role: None,
                    ..
                }
            ),
            "policy rematerialization must not consume a boot-scoped role-migration declaration"
        );

        let unchanged_declaration = desired_member.material.member_tool_declaration();
        let unchanged_request = crate::identity::ApplyMemberToolDeclaration {
            mob_id: next.mob_id.clone(),
            agent_identity: request.agent_identity.clone(),
            request_id: crate::identity::MemberToolMutationId::new("enable-shell-noop").unwrap(),
            expected_intent_revision: 5,
            declaration: unchanged_declaration.clone(),
            convergence: crate::identity::IdentityConvergenceMode::Drain { max_wait_ms: 1_000 },
        };
        let (unchanged, unchanged_candidate) =
            crate::identity::prepare_member_tool_intent_mutation(&next, &unchanged_request, 200)
                .unwrap();
        assert_eq!(
            unchanged,
            crate::identity::MemberToolCommitOutcome::NoChange {
                desired_revision: 5
            }
        );
        assert!(unchanged_candidate.is_none());

        let stale_request = crate::identity::ApplyMemberToolDeclaration {
            mob_id: next.mob_id.clone(),
            agent_identity: request.agent_identity.clone(),
            request_id: crate::identity::MemberToolMutationId::new("enable-shell-stale").unwrap(),
            expected_intent_revision: 4,
            declaration: unchanged_declaration,
            convergence: crate::identity::IdentityConvergenceMode::CancelActive,
        };
        let (stale, stale_candidate) =
            crate::identity::prepare_member_tool_intent_mutation(&next, &stale_request, 200)
                .unwrap();
        assert_eq!(
            stale,
            crate::identity::MemberToolCommitOutcome::RevisionConflict {
                expected: 4,
                actual: 5,
            }
        );
        assert!(stale_candidate.is_none());

        let resolve = crate::identity::ResolveIdentityConvergenceBlock {
            mob_id: next.mob_id.clone(),
            agent_identity: identity,
            request_id: crate::identity::IdentityConvergenceResolutionId::new("cancel-drain")
                .unwrap(),
            expected_desired_revision: 5,
            observed_active_revision: 4,
            convergence: crate::identity::IdentityConvergenceMode::CancelActive,
        };
        let (resolution, resolved) =
            crate::identity::prepare_identity_convergence_resolution(&next, &resolve, 4, 200)
                .unwrap();
        assert_eq!(
            resolution,
            crate::identity::IdentityConvergenceResolutionOutcome::Resolved {
                desired_revision: 5,
                active_revision: 4,
            }
        );
        let resolved = resolved.unwrap();
        assert_eq!(resolved.intent_revision, 5);
        assert_eq!(
            resolved.convergence_directive.unwrap().mode,
            crate::identity::IdentityConvergenceMode::CancelActive
        );
    }

    /// U3(iii): base source absent on a case-3 spawn is a typed failure.
    #[tokio::test]
    async fn case_three_without_base_source_fails_typed() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let profile = worker_profile();
        let definition = definition();
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let error = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            None,
            &continuity,
        ))
        .await
        .expect_err("case-3 without a base source must fail typed");
        assert!(matches!(error, MobError::WiringError(_)), "got {error:?}");
    }

    /// U3(iv): empty resolved base compiles Disable; non-empty compiles Set.
    #[tokio::test]
    async fn base_prompt_resolution_maps_to_set_or_disable() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let profile = worker_profile();
        let definition = definition();
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let empty = StaticSpawnBasePromptSource(String::new());
        let compiled = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&empty),
            &continuity,
        ))
        .await
        .expect("compile");
        assert!(matches!(
            compiled.spec.overlay.system_prompt,
            PortableSystemPrompt::Disable
        ));
        let non_empty = StaticSpawnBasePromptSource("You are a helpful mob member.".to_string());
        let compiled = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&non_empty),
            &continuity,
        ))
        .await
        .expect("compile");
        assert!(matches!(
            compiled.spec.overlay.system_prompt,
            PortableSystemPrompt::Set { .. }
        ));
    }

    /// U4: residual Inherit at compile is a typed error (never the
    /// build.rs Inherit→None fold).
    #[tokio::test]
    async fn residual_inherit_policy_fails_typed() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let profile = worker_profile();
        let definition = definition();
        let base = StaticSpawnBasePromptSource("base".to_string());
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let mut p = params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        );
        let inherit = meerkat_core::ops::ToolAccessPolicy::Inherit;
        p.tool_access_policy = Some(&inherit);
        let error = compile_portable_member_spec(p)
            .await
            .expect_err("Inherit at spec-mint must fail typed");
        assert!(matches!(error, MobError::WiringError(_)), "got {error:?}");
    }

    /// U5: provider pinning — profile.provider wins; unknown model with no
    /// provider fails typed at compile.
    #[tokio::test]
    async fn unresolvable_provider_fails_at_compile() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let mut profile = worker_profile();
        profile.model = "totally-unknown-model-xyz".to_string();
        let definition = definition();
        let base = StaticSpawnBasePromptSource("base".to_string());
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let error = compile_portable_member_spec(params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        ))
        .await
        .expect_err("unknown model with no provider must fail at compile");
        assert!(matches!(error, MobError::WiringError(_)), "got {error:?}");
    }

    /// U6 (budget single carrier, ADJ-1 / T-U2): the budget lands in
    /// `overlay.budget_limits` and nowhere else in the serialized spec.
    #[tokio::test]
    async fn budget_lands_in_overlay_only() {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let profile = worker_profile();
        let definition = definition();
        let base = StaticSpawnBasePromptSource("base".to_string());
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let limits = meerkat_core::BudgetLimits {
            max_tokens: None,
            max_duration: None,
            max_turn_duration: None,
            max_tool_calls: Some(3),
        };
        let mut p = params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        );
        p.budget_limits = Some(&limits);
        let compiled = compile_portable_member_spec(p).await.expect("compile");
        assert_eq!(compiled.spec.overlay.budget_limits.as_ref(), Some(&limits));
        let rendered = serde_json::to_value(&compiled.spec)
            .expect("spec serializes")
            .to_string();
        assert_eq!(rendered.matches("budget").count(), 1);
    }

    /// A `tools.mob` worker in a mob that defines `lead` and `worker`.
    fn operator_fixture() -> (Profile, MobDefinition) {
        let mut profile = worker_profile();
        profile.tools.mob = true;
        let mut definition = definition();
        for name in ["lead", "worker"] {
            definition.profiles.insert(
                ProfileName::from(name),
                crate::ProfileBinding::Inline(Box::new(profile.clone())),
            );
        }
        (profile, definition)
    }

    async fn compile_operator_facts(
        ceiling: Option<&super::super::MemberOperatorAuthorityCeiling>,
    ) -> Result<WireMobToolAuthorityContext, MobError> {
        let mob_id = MobId::from("compiler-unit");
        let profile_name = ProfileName::from("worker");
        let identity = AgentIdentity::from("b2");
        let (profile, definition) = operator_fixture();
        let base = StaticSpawnBasePromptSource("base".to_string());
        let continuity = super::super::handle::SpawnContinuityIntent::Ephemeral;
        let mut p = params(
            &mob_id,
            &profile_name,
            &identity,
            &profile,
            &definition,
            Some(&base),
            &continuity,
        );
        p.operator_authority_ceiling = ceiling;
        let compiled = compile_portable_member_spec(p).await?;
        let mut facts = compiled
            .spec
            .overlay
            .mob_tool_authority_context
            .expect("a tools.mob member records operator facts");
        // Minted per compile.
        facts.principal_token = String::new();
        Ok(facts)
    }

    /// No ceiling compiles the default facts (manage scope over the mob,
    /// spawn scope over every profile, create and mutate), and an explicit
    /// ceiling that lowers nothing compiles the very same facts.
    #[tokio::test]
    async fn compile_without_a_ceiling_records_the_default_operator_facts() {
        let facts = compile_operator_facts(None).await.expect("compile");
        assert!(facts.can_create_mobs);
        assert!(facts.can_mutate_profiles);
        assert_eq!(
            facts.managed_mob_scope,
            std::collections::BTreeSet::from(["compiler-unit".to_string()])
        );
        assert_eq!(
            facts.spawn_profile_scope,
            BTreeMap::from([(
                "compiler-unit".to_string(),
                std::collections::BTreeSet::from(["lead".to_string(), "worker".to_string()]),
            )])
        );
        let unrestricted = super::super::MemberOperatorAuthorityCeiling::unrestricted();
        assert_eq!(
            compile_operator_facts(Some(&unrestricted))
                .await
                .expect("compile"),
            facts
        );
    }

    /// A ceiling lowers the recorded facts: no manage scope, only its spawn
    /// profiles, and no create authority when it drops create.
    #[tokio::test]
    async fn compile_lowers_the_operator_facts_to_the_ceiling() {
        let ceiling = super::super::MemberOperatorAuthorityCeiling::unrestricted()
            .without_manage()
            .without_create()
            .with_spawn_profiles(["worker", "not-a-profile"]);
        let facts = compile_operator_facts(Some(&ceiling))
            .await
            .expect("compile");
        assert!(!facts.can_create_mobs);
        assert!(facts.can_mutate_profiles);
        assert!(facts.managed_mob_scope.is_empty());
        assert_eq!(
            facts.spawn_profile_scope,
            BTreeMap::from([(
                "compiler-unit".to_string(),
                std::collections::BTreeSet::from(["worker".to_string()]),
            )]),
            "only the ceiling's profiles the mob defines are kept"
        );
    }

    /// Narrowed spawn profiles together with manage scope cannot hold, so the
    /// compile refuses them, typed.
    #[tokio::test]
    async fn compile_refuses_spawn_profiles_with_manage_typed() {
        let ceiling = super::super::MemberOperatorAuthorityCeiling::unrestricted()
            .with_spawn_profiles(["worker"]);
        let error = compile_operator_facts(Some(&ceiling))
            .await
            .expect_err("spawn profiles with manage scope must be refused");
        assert!(
            matches!(
                error,
                MobError::OperatorAuthorityCeilingRefused {
                    reason: crate::error::OperatorAuthorityCeilingRefusal::SpawnProfilesWithManage,
                    ..
                }
            ),
            "got {error:?}"
        );
    }
}
