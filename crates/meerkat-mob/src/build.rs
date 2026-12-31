//! Profile to AgentBuildConfig compilation.
//!
//! Maps a mob [`Profile`] to an [`AgentBuildConfig`] with the correct
//! flags for keep-alive operation, comms naming, peer metadata, and
//! tool overrides. Bridges to [`CreateSessionRequest`] for session creation.

use crate::definition::{MobDefinition, SkillSource};
use crate::error::MobError;
use crate::ids::{AgentIdentity, MobId, ProfileName};
use crate::profile::Profile;
use meerkat::AgentBuildConfig;
use meerkat::SystemPromptOverride;
use meerkat_core::InheritedToolVisibilityAuthority;
use meerkat_core::PeerMeta;
use meerkat_core::RealmId;
use meerkat_core::Session;
use meerkat_core::SessionLlmIdentity;
use meerkat_core::SessionToolVisibilityState;
use meerkat_core::ToolCategoryOverride;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, MobToolAuthorityContext, ResumeOverrideMask,
};
use meerkat_core::session::SessionMetadata;
use meerkat_core::types::SessionId;
use std::sync::Arc;

fn mob_realm_id(mob_id: &MobId) -> Result<RealmId, MobError> {
    // Shared dot-form realm helper (meerkat-core) — the single owner of the
    // `mob.{id}` realm form. Producer (here) and consumer (mob-mcp ownership
    // routing) derive the realm through the same helper, so the dot/colon
    // divergence that previously broke `persisted_mob_binding` cannot recur.
    meerkat_core::mob_realm_id(mob_id.as_str()).map_err(|e| {
        MobError::WiringError(format!(
            "mob id '{mob_id}' cannot be used as a realm identity: {e}"
        ))
    })
}

fn builtin_skill_key(name: &str) -> meerkat_core::skills::SkillKey {
    meerkat_core::skills::SkillKey::builtin(
        meerkat_core::skills::SkillName::parse(name)
            .expect("mob build preloads only valid builtin skill slugs"),
    )
}

/// Derive the effective `(override_mob, authority)` for a profile.
///
/// `profile.tools.mob` is the policy declaration.
/// The generated MeerkatMachine resolver synthesizes a typed
/// `MobToolAuthorityContext` when the profile says enable and no persisted
/// authority is supplied. This keeps build-time `override_mob` and dispatcher
/// mounting under the same generated authority path.
pub(crate) fn resolve_profile_mob_operator_access(
    profile: &Profile,
    persisted_authority: Option<MobToolAuthorityContext>,
) -> (ToolCategoryOverride, Option<MobToolAuthorityContext>) {
    let enable_mob = ToolCategoryOverride::from_effective(profile.tools.mob);
    meerkat_runtime::mob_operator_authority::resolve_mob_operator_access(
        enable_mob,
        persisted_authority,
    )
}

/// The default spawn grant a `tools.mob` member's build composes over
/// `authority_context`: every profile of the mob, bound to the incarnation
/// the member is built in.
fn default_spawn_grant(
    definition: &MobDefinition,
    mob_id: &crate::ids::MobId,
    mob_incarnation: meerkat_core::service::LiveMobIncarnation,
    authority_context: &MobToolAuthorityContext,
) -> Result<MobToolAuthorityContext, MobError> {
    let profile_names = definition
        .profiles
        .keys()
        .map(|profile| profile.as_str().to_string())
        .collect::<Vec<_>>();
    meerkat_runtime::mob_operator_authority::grant_spawn_profiles_in_mob(
        authority_context,
        mob_id.as_str(),
        mob_incarnation,
        profile_names,
    )
    .map_err(|error| {
        MobError::Internal(format!(
            "generated mob operator authority rejected default spawn profiles: {error}"
        ))
    })
}

/// The mob operator authority the runtime composes for a member of a
/// profile with mob tools, before a host's member build hook runs: what a
/// build with no persisted authority carries (every profile of the mob,
/// bound to `mob_incarnation`). The reads of an identity's current grant
/// that build nothing take it from here, so they and the build never part.
pub(crate) fn default_member_mob_operator_authority(
    definition: &MobDefinition,
    mob_id: &crate::ids::MobId,
    mob_incarnation: meerkat_core::service::LiveMobIncarnation,
) -> Result<Option<MobToolAuthorityContext>, MobError> {
    let (_, authority) = meerkat_runtime::mob_operator_authority::resolve_mob_operator_access(
        ToolCategoryOverride::Enable,
        None,
    );
    authority
        .map(|authority| default_spawn_grant(definition, mob_id, mob_incarnation, &authority))
        .transpose()
}

/// Keys of the standard mob member labels.
///
/// A member's build stamps each of these from the member's own typed
/// [`meerkat_core::MobMemberBinding`], over any application label of the same
/// key, so on a build they only ever name the member being built. The set has
/// one list, Core's [`meerkat_core::STAMPED_MOB_MEMBER_LABEL_KEYS`], and this
/// is that list: [`stamp_standard_mob_member_labels`] writes exactly these
/// keys, each paired with its value by its place in the list
/// ([`standard_mob_member_labels`]), and a fork-derived member inherits every
/// source label except these (see `ForkBuildInheritance`), because they name
/// a member: `mob_id`, `role`, `profile_name`, and `meerkat_id` /
/// `agent_identity`, which an embedder may also use as the member's durable
/// identity (Meta does).
pub(crate) const STANDARD_MOB_MEMBER_LABEL_KEYS: [&str; 5] =
    meerkat_core::STAMPED_MOB_MEMBER_LABEL_KEYS;

/// Whether `key` is one of the [`STANDARD_MOB_MEMBER_LABEL_KEYS`].
pub(crate) fn is_standard_mob_member_label(key: &str) -> bool {
    STANDARD_MOB_MEMBER_LABEL_KEYS.contains(&key)
}

/// The standard mob member labels of `binding`, one per
/// [`STANDARD_MOB_MEMBER_LABEL_KEYS`] entry.
fn standard_mob_member_labels(
    binding: &meerkat_core::MobMemberBinding,
) -> [(&'static str, &str); 5] {
    let [mob_id, role, profile_name, meerkat_id, agent_identity] = STANDARD_MOB_MEMBER_LABEL_KEYS;
    [
        (mob_id, binding.mob_id.as_str()),
        (role, binding.role.as_str()),
        (profile_name, binding.role.as_str()),
        (meerkat_id, binding.member.as_str()),
        (agent_identity, binding.member.as_str()),
    ]
}

fn stamp_standard_mob_member_labels(
    peer_meta: PeerMeta,
    binding: &meerkat_core::MobMemberBinding,
) -> PeerMeta {
    standard_mob_member_labels(binding)
        .into_iter()
        .fold(peer_meta, |peer_meta, (key, value)| {
            peer_meta.with_label(key, value)
        })
}

/// Open profile tool categories for an already-witnessed inherited filter.
///
/// `SpawnTooling::InheritParent` and `SpawnTooling::Minimal` derive the actual
/// child-visible tool set from the parent's ToolScope snapshot. In that mode,
/// the selected mob profile still contributes model/skills/runtime metadata,
/// but its category booleans must not pre-disable tools before the inherited
/// allow-list is applied.
pub(crate) fn open_profile_tool_categories_for_inherited_filter(profile: &mut Profile) {
    profile.tools.builtins = true;
    profile.tools.shell = true;
    profile.tools.comms = true;
    profile.tools.memory = true;
    profile.tools.workgraph = true;
    profile.tools.mob = true;
    profile.tools.schedule = true;
    profile.tools.image_generation = true;
    // `web_search` stays as the profile states it (unset included): the
    // provider's own search is no tool of the inherited allow-list, and an
    // enable here would be an explicit one, which fails a build it cannot
    // serve.
    profile.tools.mcp.clear();
}

/// A spawn's own web search override on a member's build: it wins when it
/// names a choice, and `Inherit` leaves what the member's profile set.
pub(crate) fn apply_spawn_web_search_override(
    config: &mut AgentBuildConfig,
    spawn_override: meerkat_core::ToolCategoryOverride,
) {
    if !matches!(spawn_override, meerkat_core::ToolCategoryOverride::Inherit) {
        config.override_web_search = spawn_override;
    }
}

/// Parameters for building an agent config from a mob profile.
pub struct BuildAgentConfigParams<'a> {
    pub mob_id: &'a MobId,
    pub profile_name: &'a ProfileName,
    pub(crate) agent_identity: &'a AgentIdentity,
    pub profile: &'a Profile,
    pub definition: &'a MobDefinition,
    /// Resolves a realm-ref binding of `profile_name` in `definition`, so the
    /// role's current tool restriction applies (see [`build_agent_config`]).
    pub realm_profile_store: Option<&'a Arc<dyn crate::store::RealmProfileStore>>,
    pub external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
    /// In-process host override for compaction summary production.
    pub compaction_curator_override: Option<Arc<dyn meerkat_core::CompactionCurator>>,
    pub context: Option<serde_json::Value>,
    pub labels: Option<std::collections::BTreeMap<String, String>>,
    pub additional_instructions: Option<Vec<String>>,
    pub shell_env: Option<std::collections::HashMap<String, String>>,
    /// Persisted mob operator authority context (rehydration only).
    ///
    /// `None` means "no persisted authority" — when the profile says enable,
    /// the canonical resolver synthesizes a generated `create_only` shape.
    /// `Some(authority)` carries forward an already-issued capability scope
    /// (typically restored from durable session metadata) and the
    /// resolver preserves it.
    pub mob_tool_authority_context: Option<MobToolAuthorityContext>,
    /// The incarnation of the mob the member is built in, when this process
    /// runs it. The default spawn-profile scope a `tools.mob` profile gets is
    /// bound to it, and the build carries it to a host's member build hook
    /// (`SessionBuildOptions::mob_incarnation`). `None` (a placed member
    /// compiled on its host) grants no default scope and carries none: that
    /// host does not run the mob.
    pub mob_incarnation: Option<meerkat_core::service::LiveMobIncarnation>,
    /// Pre-resolved inherited tool filter from spawn tooling.
    ///
    /// When set, stored in canonical session tool-visibility state so the
    /// runtime-backed core build restores it through the machine owner.
    pub inherited_tool_filter: Option<InheritedToolVisibilityAuthority>,
    /// Per-launch call-level tool access policy from the spawn spec.
    ///
    /// `AllowList`/`DenyList` ride into `AgentBuildConfig.tool_access_policy`
    /// and become the factory's outermost dispatch gate. `Inherit` reaching
    /// this compiler is host/operator authority — agent-facing spawn surfaces
    /// resolve `Inherit` to the parent's persisted effective policy before
    /// the spec reaches the actor — and resolves to unrestricted.
    pub tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    /// Typed system prompt composition for a fresh spawn.
    ///
    /// Resume uses the durable transcript as its sole prompt authority. A
    /// caller that intends new ordered System input must use the session or
    /// mob System-context admission API after rematerialization.
    pub system_prompt_override: Option<crate::runtime::SpawnSystemPromptOverride>,
}

pub struct BuildResumedAgentConfigParams<'a> {
    pub base: BuildAgentConfigParams<'a>,
    pub(crate) expected_session_id: &'a SessionId,
    /// One-request predecessor-role declaration carried by the exact Resume
    /// launch. `None` preserves strict same-role durable identity.
    pub resume_from_role: Option<&'a ProfileName>,
    pub resumed_session: Session,
}

/// Build an [`AgentBuildConfig`] from a mob profile.
///
/// This is the first step in the construction chain:
///   Profile -> `build_agent_config()` -> `to_create_session_request()` -> `SessionService::create_session()`
///
/// Mob-managed sessions are created with `keep_alive=false` by default.
/// Callers override `keep_alive` to `true` for `AutonomousHost` members
/// so the agent loop blocks until interrupted. Lifecycles are managed
/// explicitly by mob runtime commands (`start_turn`, `retire`, etc.).
pub async fn build_agent_config(
    params: BuildAgentConfigParams<'_>,
) -> Result<AgentBuildConfig, MobError> {
    build_agent_config_reading(params, None).await
}

/// [`build_agent_config`] for a member whose local tool sources were
/// composed first: the build carries the tool discovery choice that
/// composition was handed ([`member_tool_discovery`]) and converts no second
/// read of the role for it. The composition and the build then hold one
/// choice, whatever is written to the role's realm profile between the two.
/// The role's current profile is still read here for the mob author's tool
/// restriction, which is the newest the build can see.
///
/// A plain function that returns the build's own future: a handed build is
/// polled at the depth [`build_agent_config`] had before the handing, with
/// no future of its own around it on its site's worker stack.
pub(crate) fn build_agent_config_under<'a>(
    params: BuildAgentConfigParams<'a>,
    tool_discovery: &'a MemberToolDiscovery,
) -> impl Future<Output = Result<AgentBuildConfig, MobError>> + 'a {
    build_agent_config_reading(params, Some(tool_discovery))
}

/// The build of [`build_agent_config`] (`handed` is `None`: the role's
/// current profile states the tool discovery choice) and of
/// [`build_agent_config_under`] (the build carries `handed`). A site inside
/// this crate that builds with no composition before it calls this with
/// `None`, for the same depth.
pub(crate) async fn build_agent_config_reading(
    params: BuildAgentConfigParams<'_>,
    handed: Option<&MemberToolDiscovery>,
) -> Result<AgentBuildConfig, MobError> {
    let BuildAgentConfigParams {
        mob_id,
        profile_name,
        agent_identity,
        profile,
        definition,
        realm_profile_store,
        external_tools,
        compaction_curator_override,
        context,
        labels,
        additional_instructions,
        shell_env,
        mob_tool_authority_context,
        mob_incarnation,
        inherited_tool_filter,
        tool_access_policy,
        system_prompt_override,
    } = params;
    // The mob author's tool restriction is the role's CURRENT definition
    // profile, whatever profile this build runs on: a spawn-time snapshot
    // (`override_profile`, persisted as `effective_profile_override` and
    // reused by restore, explicit resume and revival) can narrow it, never
    // drop it.
    let role_profile = current_role_profile(definition, profile_name, realm_profile_store).await?;

    // A council source restriction is read from the role's inline profile
    // in the definition and from nowhere else: a build refuses one that
    // sits anywhere else, so it is never held where no council reads it.
    crate::council_restriction::refuse_outside_role_definition(
        definition,
        profile_name,
        profile,
        role_profile.as_ref(),
    )?;

    if !profile.tools.comms {
        return Err(MobError::WiringError(format!(
            "profile '{profile_name}' has tools.comms=false; mob meerkats require comms=true. \
             The default is false, so a profile that omits the key counts as false: set \
             `comms = true` under `[profiles.{profile_name}.tools]`. To keep a member from \
             messaging peers, keep comms on and use `read_only = true` or a per-spawn \
             `tool_access_policy` deny list."
        )));
    }

    // Typed durable member identity + transport routing name. The comms name is
    // rendered from the same typed binding via `MemberCommsName::Display`, so
    // the `mob_id/role/member` join has exactly one owner.
    let member_binding = meerkat_core::MobMemberBinding {
        mob_id: mob_id.as_str().to_string(),
        role: profile_name.as_str().to_string(),
        member: agent_identity.as_str().to_string(),
    };
    let comms_name = member_binding
        .comms_name()
        .map_err(|e| {
            MobError::WiringError(format!(
                "mob member identity ({mob_id}/{profile_name}/{agent_identity}) is not a valid comms name: {e}"
            ))
        })?
        .to_string();

    // Peer metadata with labels for discovery.
    // Application labels are applied first, then mob standard labels
    // overwrite on conflict.
    let mut peer_meta = PeerMeta::default().with_description(&profile.peer_description);
    if let Some(app_labels) = labels {
        for (k, v) in app_labels {
            peer_meta = peer_meta.with_label(&k, &v);
        }
    }
    // Mob standard labels overwrite app labels on conflict
    peer_meta = stamp_standard_mob_member_labels(peer_meta, &member_binding);

    let realm_id = mob_realm_id(mob_id)?;

    // Assemble system prompt from profile skills (inline/path-based).
    let system_prompt = assemble_system_prompt(profile, definition).await?;

    let mut config = AgentBuildConfig::new(profile.model.clone());
    config.keep_alive = false;
    config.comms_name = Some(comms_name);
    config.peer_meta = Some(peer_meta);
    config.realm_id = Some(realm_id);
    config.mob_member_binding = Some(member_binding);
    match system_prompt_override {
        Some(crate::runtime::SpawnSystemPromptOverride::Replace(prompt)) => {
            config.system_prompt = SystemPromptOverride::Set(prompt);
        }
        Some(crate::runtime::SpawnSystemPromptOverride::Disable) => {
            config.system_prompt = SystemPromptOverride::Disable;
        }
        None if !system_prompt.is_empty() => {
            config.system_prompt = SystemPromptOverride::Set(system_prompt);
        }
        None => {}
    }

    // The member's preloaded skills are chosen at the end of this build, from
    // the tools it holds (see `MemberToolHolding`).

    // Mob lifecycle notifications are typed at peer ingress. Do not rely on
    // silent_comms_intents string matching for canonical routing.
    config.silent_comms_intents = Vec::new();
    config.max_inline_peer_notifications = profile.max_inline_peer_notifications;

    // Map ToolConfig booleans to typed override intent.
    config.override_builtins =
        meerkat_core::ToolCategoryOverride::from_effective(profile.tools.builtins);
    config.override_shell = meerkat_core::ToolCategoryOverride::from_effective(profile.tools.shell);
    config.override_memory =
        meerkat_core::ToolCategoryOverride::from_effective(profile.tools.memory);
    config.override_workgraph =
        meerkat_core::ToolCategoryOverride::from_effective(profile.tools.workgraph);
    config.override_schedule =
        meerkat_core::ToolCategoryOverride::from_effective(profile.tools.schedule);
    config.override_image_generation =
        meerkat_core::ToolCategoryOverride::from_effective(profile.tools.image_generation);
    // Web search is the one category a profile may leave unset: the build
    // then names no choice, as before the key existed.
    config.override_web_search =
        meerkat_core::ToolCategoryOverride::from_override(profile.tools.web_search);
    let should_grant_default_spawn_profiles =
        profile.tools.mob && mob_tool_authority_context.is_none();
    let (override_mob, mut authority) =
        resolve_profile_mob_operator_access(profile, mob_tool_authority_context);
    if should_grant_default_spawn_profiles
        && let Some(mob_incarnation) = mob_incarnation
        && let Some(authority_context) = authority.take()
    {
        authority = Some(default_spawn_grant(
            definition,
            mob_id,
            mob_incarnation,
            &authority_context,
        )?);
    }
    config.override_mob = override_mob;
    config.mob_tool_authority_context = authority;
    // This runtime's own witness, for a host's member build hook: the hook
    // mints the member's scope for the mob as it runs in every build, fresh,
    // restore or wake, without holding the mob's handle.
    config.mob_incarnation = mob_incarnation;

    // External tools (mob tools, task tools, rust bundles composed externally)
    config.external_tools = external_tools;
    config.compaction_curator_override = compaction_curator_override;

    // Declarative MCP servers ride the durable profile, so revival
    // recomposes them without the lossy in-process spawn overlay.
    config.mcp_servers = profile.tools.mcp_servers.clone();

    // The tool discovery choice is the role's CURRENT definition profile's,
    // whatever profile this build runs on, like the mob author's tool
    // restriction: a member built on a recorded profile, or on the portable
    // form an adopted identity is sealed in, follows its role's table as it
    // stands at every build. Only when the role no longer resolves (not in
    // the definition, or a realm profile that is gone, or a realm-ref
    // binding with no store to read it) does the profile the build runs on
    // state the choice. This build only carries it: what it does is decided
    // where the build's tools are composed. The site that composes the
    // member's local tool sources before this build resolves the choice by
    // the same conversion ([`member_tool_discovery`]) and hands it to this
    // build, which then carries that value: one read of the role serves
    // both, so they hold one choice whatever is written to the role's realm
    // profile between them.
    config.tool_discovery = match handed {
        Some(handed) => handed.as_build().clone(),
        None => MemberToolDiscovery::of(role_profile.as_ref(), profile).0,
    };

    // The member's tool grant gate: its own gate (from the profile this
    // build runs on) joined with its role's current gate, at every build. A
    // family of the member's own gate is mounted, closed by the gate, whatever
    // its switch, so a resume over a session that recorded the family
    // disabled still builds it closed (an explicit category on the build
    // wins over the recorded one); the docs tell authors to leave the switch
    // off, so a binary that drops the gate keeps the family off. The role
    // entries the own gate lacks travel apart: the factory installs each
    // where the build mounts it and never refuses for one. The build always
    // names its gate, the empty gate included, so a member resume installs
    // the gate its profiles define now, never an older recorded one. Web
    // search, whose switch a profile may leave unset, is named here only
    // when the profile states it: unset, the build names no choice (so the
    // session records none) and the factory mounts the gated family closed,
    // as before the key existed.
    let own_gate = profile.tools.grant_gated.clone();
    for family in &own_gate.families {
        let category = match family.as_str() {
            "shell" => &mut config.override_shell,
            "memory" => &mut config.override_memory,
            "workgraph" => &mut config.override_workgraph,
            "schedule" => &mut config.override_schedule,
            "image_generation" => &mut config.override_image_generation,
            "web_search" if profile.tools.web_search.is_some() => &mut config.override_web_search,
            _ => continue,
        };
        *category = meerkat_core::ToolCategoryOverride::Enable;
    }
    let role_entries = role_profile
        .as_ref()
        .map(|role| role.tools.grant_gated.without(&own_gate))
        .unwrap_or_default();
    config.grant_gated_tools_where_mounted = (!role_entries.is_empty()).then_some(role_entries);
    config.grant_gated_tools = Some(own_gate);

    // Opaque application context passed through to the agent build pipeline
    config.app_context = context;
    config.additional_instructions = additional_instructions;
    config.shell_env = shell_env;
    config.provider_params = profile.provider_params.clone();
    config.model_fallback = profile
        .model_fallback
        .clone()
        .or_else(|| definition.runtime.model_fallback.clone());

    // Profile-declared provider identity: the typed provider (parsed
    // fail-closed at profile ingress) and the optional self-hosted server
    // binding flow straight into the build config; the registry rejects a
    // provider that contradicts a catalogued model's owner at build time.
    config.provider = profile.provider;
    config.self_hosted_server_id = profile.self_hosted_server_id.clone();
    // The profile's auth binding names the credentials the member resolves
    // through; a spawn that names its own binding replaces it after this
    // build. `None` leaves the realm's resolution for the provider.
    config.auth_binding = profile.auth_binding.clone();

    // Mob-scoped `[models.<id>]` entries ride the build config into the
    // effective model registry (single owner for provider inference,
    // compaction scaling, capability gates, and timeouts).
    config.custom_models = definition.models.clone();

    // `Auto` image-generation target default: profile-level wins over the
    // mob-level default; absent both, the planner falls back to the
    // session's effective text provider.
    config.image_generation_provider = profile
        .image_generation_provider
        .or(definition.image_generation_provider);

    // Per-profile compaction threshold override (typed non-zero at ingress).
    config.auto_compact_threshold_override = profile.auto_compact_threshold;

    // Declared resume-override intent: list-ed profile fields win over
    // durable session metadata when this member resumes.
    config.resume_override_mask = profile.resume_override_mask();

    // Structured output: the profile carries the typed, already-validated
    // schema (validated once at profile ingress).
    if let Some(schema) = &profile.output_schema {
        config.output_schema = Some(meerkat_core::OutputSchema {
            schema: schema.clone(),
            name: Some(format!("{mob_id}_{profile_name}")),
            strict: true,
            compat: Default::default(),
            format: Default::default(),
        });
    }

    // Inherited tool filter: carry typed visibility state to the
    // factory-backed core build so it restores through the runtime owner.
    if let Some(authority) = inherited_tool_filter {
        config.initial_tool_visibility_state = Some(authority);
    }

    // Call-level tool access policy: `AllowList`/`DenyList` become the
    // factory's outermost dispatch gate. `Inherit` at this seam is
    // host/operator authority (agent-facing spawn surfaces resolve `Inherit`
    // to the parent's persisted effective policy before the spec reaches the
    // actor) and resolves to unrestricted — the factory fails closed on any
    // `Inherit` that would otherwise leak through.
    config.tool_access_policy = match tool_access_policy {
        Some(meerkat_core::ops::ToolAccessPolicy::Inherit) | None => None,
        explicit => explicit,
    };

    // The profile's read-only and deny declarations are the mob author's tool
    // restriction. The factory conjoins it with the per-spawn policy at the
    // execution gate (a spawn narrows, never widens it). The effective policy
    // is persisted for children to inherit; the launch part is also recorded
    // separately, so every build, a resume included, recomputes the declaration
    // from the current profile instead of restoring an old declaration.
    //
    // A snapshot profile (see `current_role_profile` above) is conjoined
    // with the role's current definition profile: its deny entries are added
    // and its read-only flag applies, so a deny the author adds reaches an
    // existing member at its next rebuild. The definition's MCP vocabulary
    // comes along so its deny names stay known.
    let author = role_profile.as_ref().map(|role| &role.tools);
    let restriction = meerkat_core::ops::DeclaredToolRestriction {
        declared_by: format!("profile '{profile_name}'"),
        enabled_families: enabled_tool_families(&profile.tools),
        read_only: profile.tools.read_only || author.is_some_and(|tools| tools.read_only),
        deny: {
            // The tool names of the two deny lists. A council source
            // restriction is no tool name: no vocabulary holds it and no
            // gate matches it, the council tool reads it at each call.
            let mut deny = meerkat_core::ToolNameSet::new();
            for name in crate::council_restriction::tool_names(&profile.tools).chain(
                author
                    .into_iter()
                    .flat_map(crate::council_restriction::tool_names),
            ) {
                deny.insert(meerkat_core::ToolName::new(name.clone()));
            }
            deny
        },
        vocabulary: {
            let mut vocabulary = profile_tool_vocabulary(&profile.tools);
            if let Some(tools) = author {
                for (source, names) in profile_tool_vocabulary(tools) {
                    vocabulary.entry(source).or_default().0.extend(names.0);
                }
            }
            vocabulary
        },
        deferred_mcp_servers: {
            let mut deferred = deferred_mcp_servers(&profile.tools);
            if let Some(tools) = author {
                deferred.extend(deferred_mcp_servers(tools));
            }
            deferred
        },
    };
    config.declared_tool_restriction = (!restriction.is_unrestricted()).then_some(restriction);

    // Mob comms and task/work coordination instructions are delivered as
    // embedded skills via preload_skills. The `skills` feature is required on
    // the meerkat dependency (enforced in Cargo.toml) so the skill engine is
    // always available. Skills are appended as extra_sections in prompt
    // assembly, which survives per-request system_prompt overrides.
    //
    // What a member is preloaded follows the tools it holds after its
    // profile's switches and the allow and deny lists the factory gates on
    // (read below, once the restriction above and the launch policy are
    // set): a member that holds a WorkGraph tool is given the full mob
    // communication text and the WorkGraph workflow; any other member the
    // text without its WorkGraph passages and, when it holds a task tool,
    // the task workflow.
    let (holds_workgraph, holds_tasks) = {
        let holds = MemberToolHolding::of(&config);
        (
            holds.family(profile.tools.workgraph, "workgraph"),
            holds.family(profile.tools.builtins, "tasks"),
        )
    };
    let mut preload_skills = vec![builtin_skill_key(if holds_workgraph {
        "mob-communication"
    } else {
        "mob-communication-core"
    })];
    if holds_workgraph {
        preload_skills.push(builtin_skill_key("workgraph-workflow"));
    } else if holds_tasks {
        preload_skills.push(builtin_skill_key("task-workflow"));
    }
    config.preload_skills = Some(preload_skills);

    Ok(config)
}

/// Which tools of a built-in tool family a member holds, as its build sees
/// them: the names that the access policy the factory gates on (the profile's
/// declared restriction conjoined with the launch policy) and the inherited
/// tool filter, composed as the tool scope composes them
/// ([`meerkat_core::ToolScope::compose`]), leave visible.
///
/// Read-only intent decides per call on each dispatcher's declaration, so it
/// leaves every name visible here. A tool grant gate is not read: a family
/// whose switch is off counts as not held even where the gate mounts it
/// closed for a later grant, and a family whose switch is on counts as held
/// although the gate keeps it closed. Whether the host serves a family at all
/// is decided later, in the factory, and is not seen here.
struct MemberToolHolding {
    visible: meerkat_core::ComposedToolFilter,
}

impl MemberToolHolding {
    fn of(config: &AgentBuildConfig) -> Self {
        let launch = config.tool_access_policy.clone();
        let effective = match &config.declared_tool_restriction {
            Some(restriction) => restriction.conjoin_with_launch_policy(launch),
            None => Ok(launch),
        };
        // A policy that does not compose or resolve fails the member's build
        // in the factory with its own typed error; the preload choice then
        // reads the switches and the inherited filter alone.
        let policy = effective
            .ok()
            .flatten()
            .and_then(|policy| meerkat_core::ToolExecutionPolicy::resolve(policy).ok())
            .map(|policy| policy.static_visibility_filter())
            .unwrap_or_default();
        let inherited = config
            .initial_tool_visibility_state
            .as_ref()
            .map(|authority| authority.filter().clone())
            .unwrap_or_default();
        Self {
            visible: meerkat_core::ToolScope::compose(&[policy, inherited]),
        }
    }

    /// Whether the family's switch is on and at least one name of the
    /// family's own typed name list ([`meerkat::tool_family_switch_names`])
    /// is visible to the member.
    fn family(&self, switch_on: bool, family: &str) -> bool {
        switch_on
            && meerkat::tool_family_switch_names(family)
                .unwrap_or_default()
                .into_iter()
                .any(|name| self.visible.allows(name))
    }
}

/// A member's tool discovery choice as its build takes it: the role's
/// current definition profile's where the role resolves, the choice of the
/// profile the build runs on where it does not (see
/// [`current_role_profile`]).
///
/// Only this module makes one, by the one conversion in
/// [`MemberToolDiscovery::of`]. A site that composes a member's local tool
/// sources resolves it once ([`member_tool_discovery`]), hands it to that
/// composition and then to the member's build
/// ([`build_agent_config_under`]), which carries it: the two hold one
/// choice from one read of the role, and neither can read a profile's
/// sub-table in its place. A build that no composition precedes resolves it
/// itself ([`build_agent_config`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemberToolDiscovery(meerkat_core::ToolDiscovery);

impl MemberToolDiscovery {
    /// The one conversion: `role_profile` is the role's current definition
    /// profile, or `None` when the role no longer resolves; `profile` is the
    /// profile the build runs on.
    fn of(role_profile: Option<&Profile>, profile: &Profile) -> Self {
        Self(
            role_profile
                .map_or(&profile.tools.discovery, |role| &role.tools.discovery)
                .to_build(),
        )
    }

    /// The choice as a build carries it.
    pub(crate) fn as_build(&self) -> &meerkat_core::ToolDiscovery {
        &self.0
    }

    /// The choice of a build on `profile` whose role no longer resolves, for
    /// a test that calls the composition of a member's local tool sources
    /// directly: the test writes the choice it wants into the profile it
    /// passes.
    #[cfg(test)]
    pub(crate) fn of_profile_alone(profile: &Profile) -> Self {
        Self::of(None, profile)
    }
}

/// The tool discovery choice the build of a member of `role` carries when it
/// runs on `profile`, for the site that composes the member's local tool
/// sources before that build. It resolves the role as
/// [`build_agent_config`] does and converts as it does: a role whose current
/// profile asks for the deferred catalog over a recorded profile that
/// states nothing answers deferred, and the reverse answers nothing. The
/// site hands the answer to the composition and then to the build
/// ([`build_agent_config_under`]), so the role is read once for both.
///
/// # Errors
/// As [`current_role_profile`]: a failure to read the role's realm profile
/// fails closed.
pub(crate) async fn member_tool_discovery(
    definition: &MobDefinition,
    role: &ProfileName,
    profile: &Profile,
    realm_profile_store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
) -> Result<MemberToolDiscovery, MobError> {
    let role_profile = current_role_profile(definition, role, realm_profile_store).await?;
    Ok(MemberToolDiscovery::of(role_profile.as_ref(), profile))
}

/// The role's current definition profile, for the mob author's tool
/// restriction. `None` when the role no longer resolves (not in the
/// definition, or a realm profile that is gone, or a realm-ref binding with no
/// store to read it): the profile the build runs on then carries the whole
/// restriction, as before. Any other failure to read the realm profile fails
/// the build closed.
pub(crate) async fn current_role_profile(
    definition: &MobDefinition,
    role: &ProfileName,
    realm_profile_store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
) -> Result<Option<Profile>, MobError> {
    match definition.profiles.get(role) {
        None => Ok(None),
        Some(crate::profile::ProfileBinding::Inline(profile)) => Ok(Some((**profile).clone())),
        Some(crate::profile::ProfileBinding::RealmRef { realm_profile }) => {
            let Some(store) = realm_profile_store else {
                return Ok(None);
            };
            Ok(store
                .get(realm_profile)
                .await
                .map_err(MobError::from)?
                .map(|stored| stored.profile))
        }
    }
}

/// Conjoin the role's current tool restriction (`role`, from
/// [`current_role_profile`]) into a profile's own: the role's deny entries
/// are added, its read-only flag applies and its tool grant gate joins the
/// profile's. A profile compiled for another host (a placed member's
/// portable profile) carries the restriction this way, since that host has
/// no definition to read it from; a gate it carries then refuses the
/// placement, so the role's gate is never dropped.
pub(crate) fn conjoin_role_tool_restriction(
    tools: &mut crate::profile::ToolConfig,
    role: &crate::profile::ToolConfig,
) {
    tools.read_only |= role.read_only;
    for name in &role.deny {
        if !tools.deny.contains(name) {
            tools.deny.push(name.clone());
        }
    }
    tools.grant_gated.extend(&role.grant_gated);
}

/// The tool names a profile's deny list may name beyond the factory's
/// built-in families: the mob operator and agent mob tools (known whether or
/// not this build mounts them) and the exposed names its declared MCP servers
/// map. A name in no vocabulary fails the build.
fn profile_tool_vocabulary(
    tools: &crate::profile::ToolConfig,
) -> std::collections::BTreeMap<meerkat_core::ToolVocabularySource, meerkat_core::ToolNameSet> {
    let mut vocabulary = std::collections::BTreeMap::new();
    vocabulary.insert(
        meerkat_core::ToolVocabularySource::MobOperator,
        crate::runtime::mob_operator_tool_names(),
    );
    vocabulary.insert(
        meerkat_core::ToolVocabularySource::AgentMob,
        crate::runtime::agent_mob_tool_names(),
    );
    for server in &tools.mcp_servers {
        if !server.tool_names.is_empty() {
            vocabulary.insert(
                meerkat_core::ToolVocabularySource::McpServer(server.name.clone()),
                server.tool_names.values().map(String::as_str).collect(),
            );
        }
    }
    vocabulary
}

/// The profile's declared MCP servers that map no tool names: their tools are
/// unknown until they connect, so the factory defers deny names in no
/// vocabulary to the execution gate while any is declared.
fn deferred_mcp_servers(tools: &crate::profile::ToolConfig) -> std::collections::BTreeSet<String> {
    tools
        .mcp_servers
        .iter()
        .filter(|server| server.tool_names.is_empty())
        .map(|server| server.name.clone())
        .collect()
}

/// The tool families a profile enables, in declaration order, for errors that
/// name what a profile's tool declaration could have referred to.
fn enabled_tool_families(tools: &crate::profile::ToolConfig) -> Vec<String> {
    [
        ("builtins", tools.builtins),
        ("shell", tools.shell),
        ("comms", tools.comms),
        ("memory", tools.memory),
        ("workgraph", tools.workgraph),
        ("mob", tools.mob),
        ("schedule", tools.schedule),
        ("image_generation", tools.image_generation),
        ("web_search", tools.web_search == Some(true)),
    ]
    .into_iter()
    .filter(|(_, enabled)| *enabled)
    .map(|(family, _)| family.to_string())
    .collect()
}

/// Build an [`AgentBuildConfig`] for a resumed mob member.
///
/// This admits the current mob/member identity against the durable binding,
/// preserves durable transcript state, and composes current runtime mechanics
/// such as routing, peer discovery, external tool dispatchers, and realm
/// attachment.
pub async fn build_resumed_agent_config(
    params: BuildResumedAgentConfigParams<'_>,
) -> Result<AgentBuildConfig, MobError> {
    build_resumed_agent_config_reading(params, None).await
}

/// [`build_resumed_agent_config`] for a member whose local tool sources
/// were composed first: the build carries the tool discovery choice that
/// composition was handed, as [`build_agent_config_under`] does, and like it
/// returns the build's own future.
pub(crate) fn build_resumed_agent_config_under<'a>(
    params: BuildResumedAgentConfigParams<'a>,
    tool_discovery: &'a MemberToolDiscovery,
) -> impl Future<Output = Result<AgentBuildConfig, MobError>> + 'a {
    build_resumed_agent_config_reading(params, Some(tool_discovery))
}

/// The build of [`build_resumed_agent_config`] (`handed` is `None`) and of
/// [`build_resumed_agent_config_under`] (the build carries `handed`).
pub(crate) async fn build_resumed_agent_config_reading(
    params: BuildResumedAgentConfigParams<'_>,
    handed: Option<&MemberToolDiscovery>,
) -> Result<AgentBuildConfig, MobError> {
    build_resumed_agent_config_for_seat(params, handed, ResumeSeat::default()).await
}

/// The inputs the seat adds to the profile of this particular build. Keep
/// the journal's full reset until the provision has selected its actual
/// session (which can be a persisted successor of the original one).
#[derive(Clone, Copy, Default)]
pub(crate) struct ResumeSeat<'a> {
    pub(crate) model_reset: Option<&'a crate::identity::SelectedModelReset>,
    pub(crate) model_updated: bool,
    pub(crate) auth_binding: Option<&'a meerkat_core::AuthBindingRef>,
}

/// This does not itself declare or admit a migration.
pub(crate) async fn build_resumed_agent_config_for_seat(
    params: BuildResumedAgentConfigParams<'_>,
    handed: Option<&MemberToolDiscovery>,
    seat: ResumeSeat<'_>,
) -> Result<AgentBuildConfig, MobError> {
    let BuildResumedAgentConfigParams {
        base,
        expected_session_id,
        resume_from_role,
        resumed_session,
    } = params;
    let inherited_tool_filter = base.inherited_tool_filter.clone();
    if resumed_session.id() != expected_session_id {
        return Err(MobError::Internal(format!(
            "resume session id mismatch: expected '{}', got '{}'",
            expected_session_id,
            resumed_session.id()
        )));
    }
    let mut config = build_agent_config_reading(base, handed).await?;
    // A rebuild that supplies no application context keeps the context the
    // session's current build ran with. The factory persists every build's
    // context in the session's durable build state, so rebuilding with `None`
    // would erase it: a revived or resumed member would lose its context, and
    // so would every later fork of it (a fork inherits its source's context
    // from that state). An explicit context still wins.
    if config.app_context.is_none() {
        config.app_context = resumed_session
            .try_build_state()
            .map_err(|err| {
                MobError::Internal(format!(
                    "invalid durable build state for resumed mob member: {err}"
                ))
            })?
            .and_then(|state| state.app_context);
    }
    if inherited_tool_filter.is_some() {
        resumed_session.try_tool_visibility_state().map_err(|err| {
            MobError::Internal(format!(
                "invalid canonical tool visibility state for resumed mob member: {err}"
            ))
        })?;
    }
    let metadata = resumed_session
        .session_metadata()
        .ok_or_else(|| MobError::Internal("missing durable session metadata".to_string()))?;
    apply_resumed_session_metadata_for_seat(
        &mut config,
        &metadata,
        resume_from_role,
        expected_session_id,
        seat,
    )?;
    // Rematerialization authors nothing. Prompt configuration can be needed
    // to rebuild the disposable executor, but it is never new durable input.
    // New ordered System content enters through the typed admission API after
    // resume, where it receives its own durable identity and boundary.
    config.system_prompt = SystemPromptOverride::Inherit;
    config.additional_instructions = None;
    config.resume_session = Some(resumed_session);
    // Shell environment is process-local launch authority and must not be
    // replayed into a resumed session.
    config.shell_env = None;
    Ok(config)
}

/// [`apply_resumed_session_metadata_with_role_migration`] without a role
/// migration, for a session that has no id of its own here (a fresh one
/// stands in for it in a refusal).
fn apply_resumed_session_metadata(
    config: &mut AgentBuildConfig,
    metadata: &SessionMetadata,
) -> Result<(), MobError> {
    apply_resumed_session_metadata_with_role_migration(
        config,
        metadata,
        None,
        &meerkat_core::SessionId::new(),
    )
}

fn apply_resumed_session_metadata_with_role_migration(
    config: &mut AgentBuildConfig,
    metadata: &SessionMetadata,
    resume_from_role: Option<&ProfileName>,
    session_id: &meerkat_core::SessionId,
) -> Result<(), MobError> {
    apply_resumed_session_metadata_for_seat(
        config,
        metadata,
        resume_from_role,
        session_id,
        ResumeSeat::default(),
    )
}

/// A selected-model reset may replace the model, not the route. Check an
/// exact model on the *retained* provider. A name, a fallback chain or an
/// unresolvable host-only alias is no proof of compatibility. Both the
/// update and the actual build (after host composition) use this check.
pub(crate) fn selected_model_route_matches(
    metadata: &SessionMetadata,
    model: &str,
    provider: Option<meerkat_core::Provider>,
    server: Option<&str>,
    binding: Option<&meerkat_core::AuthBindingRef>,
) -> bool {
    provider.is_none_or(|declared| declared == metadata.provider)
        && server == metadata.self_hosted_server_id.as_deref()
        && server.is_none()
        && binding == metadata.auth_binding.as_ref()
        && meerkat_models::canonical()
            .capabilities_for(metadata.provider, model)
            .is_some()
}

fn apply_resumed_session_metadata_for_seat(
    config: &mut AgentBuildConfig,
    metadata: &SessionMetadata,
    resume_from_role: Option<&ProfileName>,
    session_id: &meerkat_core::SessionId,
    seat: ResumeSeat<'_>,
) -> Result<(), MobError> {
    let Some(current_comms_name) = config.comms_name.clone() else {
        return Err(MobError::Internal(
            "missing current comms_name for resumed mob member".to_string(),
        ));
    };
    let Some(stored_comms_name) = metadata.comms_name.clone() else {
        return Err(MobError::Internal(
            "missing durable comms_name for resumed mob member".to_string(),
        ));
    };
    if let Some(current_binding) = config.mob_member_binding.as_ref() {
        if !member_binding_proves_comms_name(current_binding, &current_comms_name) {
            return Err(MobError::Internal(format!(
                "current mob member binding '{current_binding:?}' does not match current comms_name '{current_comms_name}'"
            )));
        }
    }
    let role_migrated = admit_resumed_member_identity(
        session_id,
        &current_comms_name,
        &stored_comms_name,
        config.mob_member_binding.as_ref(),
        metadata.mob_member_binding.as_ref(),
        resume_from_role,
    )?;
    // A member's explicit binding takes precedence on all these rebuilds.
    // Compose it here, not as a second assignment after the route check.
    if let Some(binding) = seat.auth_binding {
        config.auth_binding = Some(binding.clone());
    }
    // Composition can have changed since admission. Only the model may
    // differ, and the final binding must still prove this exact member.
    if seat.model_updated {
        if role_migrated
            || metadata.mob_member_binding.is_none()
            || !selected_model_route_matches(
                metadata,
                &config.model,
                config.provider,
                config.self_hosted_server_id.as_deref(),
                config.auth_binding.as_ref(),
            )
        {
            return Err(MobError::IdentityChangeRefused {
                refusal: crate::runtime::IdentityChangeRefusal::Unsupported {
                    feature: "a model edit cannot change the member's route".into(),
                },
            });
        }
        config.resume_override_mask.model = true;
    }
    if role_migrated {
        // An admitted migration of a *different* persisted session is still
        // a migration, but keeps its own ordinary resume mask. Once the
        // original session has been restamped the same-role build above
        // also no longer needs this input.
        if let Some(reset) = seat
            .model_reset
            .filter(|reset| &reset.session_id == session_id)
        {
            if resume_from_role != Some(&reset.from)
                || metadata
                    .mob_member_binding
                    .as_ref()
                    .is_none_or(|binding| binding.role != reset.from.as_str())
                || !selected_model_route_matches(
                    metadata,
                    &config.model,
                    config.provider,
                    config.self_hosted_server_id.as_deref(),
                    config.auth_binding.as_ref(),
                )
            {
                return Err(MobError::IdentityChangeRefused {
                    refusal: crate::runtime::IdentityChangeRefusal::Unsupported {
                        feature:
                            "a selected model cannot migrate to a different or unresolved route"
                                .into(),
                    },
                });
            }
            config.resume_override_mask.model = true;
        }
        if let (Some(declared_predecessor_role), Some((_, requested_role, current_member))) = (
            resume_from_role,
            split_member_comms_name(&current_comms_name),
        ) {
            let member = config
                .mob_member_binding
                .as_ref()
                .map(|binding| binding.member.as_str())
                .unwrap_or(current_member);
            tracing::info!(
                member,
                from_role = declared_predecessor_role.as_str(),
                to_role = requested_role,
                "applied declared member role migration"
            );
        }
    }

    // AgentFactory performs its own generic resume projection after this
    // mob-specific admission. A mob definition owns the current transport
    // routing name and supplementary discovery metadata, while the durable
    // member binding proves whether that definition may resume this session.
    // Fence both freshly derived projections after every successful identity
    // admission so stale durable metadata cannot overwrite a same-role
    // definition edit. Role drift remains fail-closed above and requires an
    // exact one-request migration declaration.
    config.resume_override_mask.comms_name = true;
    config.resume_override_mask.peer_meta = true;

    // Durable metadata restores only the fields the profile did not claim via
    // `resume_overrides` (typed mask, set from the profile in
    // `build_agent_config`). A masked field keeps the freshly-built profile
    // value so a definition edit applies to resumed durable sessions.
    let effective_identity = effective_resumed_session_llm_identity(
        SessionLlmIdentity {
            model: config.model.clone(),
            provider: config.provider.unwrap_or(metadata.provider),
            self_hosted_server_id: config.self_hosted_server_id.clone(),
            provider_params: config.provider_params.clone(),
            auth_binding: config.auth_binding.clone(),
        },
        metadata,
        config.resume_override_mask,
    );
    config.model = effective_identity.model;
    config.provider = Some(effective_identity.provider);
    config.self_hosted_server_id = effective_identity.self_hosted_server_id;
    config.provider_params = effective_identity.provider_params;
    config.auth_binding = effective_identity.auth_binding;
    config.max_tokens = Some(metadata.max_tokens);
    config.override_builtins =
        merge_resumed_tool_category(config.override_builtins, metadata.tooling.builtins);
    config.override_shell =
        merge_resumed_tool_category(config.override_shell, metadata.tooling.shell);
    config.override_memory =
        merge_resumed_tool_category(config.override_memory, metadata.tooling.memory);
    config.override_schedule =
        merge_resumed_tool_category(config.override_schedule, metadata.tooling.schedule);
    config.override_workgraph =
        merge_resumed_tool_category(config.override_workgraph, metadata.tooling.workgraph);
    config.override_image_generation = merge_resumed_tool_category(
        config.override_image_generation,
        metadata.tooling.image_generation,
    );
    config.override_mob = merge_resumed_tool_category(config.override_mob, metadata.tooling.mob);
    config.preload_skills = metadata.tooling.active_skills.clone();
    // keep_alive is NOT restored from metadata — mob runtime owns it
    // (determined by runtime_mode == AutonomousHost). §1: one owner.
    config.comms_name = Some(current_comms_name);
    config.peer_meta = match (metadata.peer_meta.clone(), config.peer_meta.take()) {
        (durable, Some(current)) => {
            let mut merged = durable.unwrap_or_default();
            // The current definition owns description and every label it
            // declares. Durable-only adopter annotations remain compatible
            // across cold resume; key conflicts resolve to current intent.
            // Label deletion does not propagate: absence cannot distinguish
            // an intentional delete from a durable-only adopter annotation.
            // Removing one requires a future typed deletion intent.
            merged.description = current.description;
            merged.labels.extend(current.labels);
            Some(merged)
        }
        (durable, None) => durable,
    };
    if let Some(binding) = config.mob_member_binding.clone() {
        let peer_meta = config.peer_meta.take().unwrap_or_default();
        config.peer_meta = Some(stamp_standard_mob_member_labels(peer_meta, &binding));
    }
    Ok(())
}

fn merge_resumed_tool_category(
    current: meerkat_core::ToolCategoryOverride,
    durable: meerkat_core::ToolCategoryOverride,
) -> meerkat_core::ToolCategoryOverride {
    if matches!(current, meerkat_core::ToolCategoryOverride::Inherit) {
        durable
    } else {
        current
    }
}

/// Resolve the exact LLM identity a mob resume will hand to AgentFactory.
///
/// The portable profile is the candidate and `mask` is its declared
/// `resume_overrides`. The one Core rule every resume merge uses decides it
/// ([`meerkat_core::resolve_resumed_session_llm_identity`]): durable metadata
/// wins for every unmasked field, an explicit current binding keeps
/// precedence, and an omitted binding restores the durable binding only while
/// the provider is unchanged. A profile that moves the member to another
/// provider resolves that provider's route, as a fresh member would. Both the
/// actual resumed build and member-host Tier-2 preflight use this one pure
/// seam.
pub(crate) fn effective_resumed_session_llm_identity(
    candidate: SessionLlmIdentity,
    metadata: &SessionMetadata,
    mask: ResumeOverrideMask,
) -> SessionLlmIdentity {
    meerkat_core::resolve_resumed_session_llm_identity(candidate, &metadata.llm_identity(), &mask)
}

pub(crate) fn resumed_comms_name_matches_current_or_legacy(current: &str, stored: &str) -> bool {
    let Some((current_mob, current_role, current_member)) = split_member_comms_name(current) else {
        return false;
    };
    let Some((stored_mob, stored_role, stored_member)) = split_member_comms_name(stored) else {
        return false;
    };
    current_mob == stored_mob
        && current_role == stored_role
        && resumed_member_segment_matches_current_or_legacy(current_member, stored_member)
}

/// Admit one durable member identity into a resumed build.
///
/// Mob id and member identity never migrate. Role may change only when the
/// exact Resume launch declares the durable predecessor role. The declaration
/// is consumed here and is not copied into session metadata; successful build
/// materialization restamps the current binding through the ordinary factory
/// path.
fn admit_resumed_member_identity(
    session_id: &meerkat_core::SessionId,
    current_comms_name: &str,
    stored_comms_name: &str,
    current_binding: Option<&meerkat_core::MobMemberBinding>,
    stored_binding: Option<&meerkat_core::MobMemberBinding>,
    resume_from_role: Option<&ProfileName>,
) -> Result<bool, MobError> {
    let Some((current_mob, current_role, current_member)) =
        split_member_comms_name(current_comms_name)
    else {
        return Err(MobError::Internal(format!(
            "current mob comms_name '{current_comms_name}' is malformed"
        )));
    };
    let Some((stored_mob, stored_role_from_name, stored_member_from_name)) =
        split_member_comms_name(stored_comms_name)
    else {
        return Err(MobError::Internal(format!(
            "persisted comms_name '{stored_comms_name}' is malformed"
        )));
    };
    let canonical_member = current_binding
        .map(|binding| binding.member.as_str())
        .unwrap_or(current_member);
    let rejection = ResumedIdentityRejection {
        session_id,
        member: canonical_member,
        role: current_role,
        resume_from_role,
    };

    if current_mob != stored_mob {
        return Err(rejection.bound_to_another_member(
            stored_mob,
            stored_binding.map_or(stored_member_from_name, |binding| binding.member.as_str()),
        ));
    }

    if let Some(binding) = current_binding {
        if !member_binding_proves_comms_components(
            binding,
            current_mob,
            current_role,
            current_member,
        ) {
            return Err(MobError::Internal(format!(
                "current mob member binding '{binding:?}' contradicts current comms_name '{current_comms_name}'"
            )));
        }
    }

    let stored_role = if let Some(binding) = stored_binding {
        if !member_binding_proves_comms_components(
            binding,
            stored_mob,
            stored_role_from_name,
            stored_member_from_name,
        ) {
            // The session's own durable records disagree: its binding does not
            // prove the comms name it was created under.
            return Err(rejection.inconsistent_record(format!(
                "persisted mob member binding '{binding:?}' contradicts persisted comms_name '{stored_comms_name}'"
            )));
        }
        if binding.mob_id != current_mob
            || !member_segments_prove_same_identity(canonical_member, &binding.member)
        {
            return Err(rejection.bound_to_another_member(&binding.mob_id, &binding.member));
        }
        binding.role.as_str()
    } else {
        if !member_segments_prove_same_identity(canonical_member, stored_member_from_name) {
            return Err(rejection.bound_to_another_member(stored_mob, stored_member_from_name));
        }
        stored_role_from_name
    };

    if stored_role == current_role {
        return Ok(false);
    }

    let member_id = AgentIdentity::from(canonical_member);
    let requested_role = ProfileName::from(current_role);
    let Some(declared_predecessor_role) = resume_from_role else {
        return Err(MobError::MemberRoleMigrationRequired {
            member_id,
            stored_role: ProfileName::from(stored_role),
            requested_role,
        });
    };
    if declared_predecessor_role.as_str() != stored_role {
        return Err(MobError::MemberRoleMigrationRejected {
            member_id,
            declared_predecessor_role: declared_predecessor_role.clone(),
            requested_role,
            reason: format!("durable predecessor role is '{stored_role}', not the declared role"),
        });
    }
    Ok(true)
}

/// The refusals of a resume whose session does not prove the identity being
/// seated. With a declared role migration each is that migration's typed
/// rejection.
struct ResumedIdentityRejection<'a> {
    session_id: &'a meerkat_core::SessionId,
    member: &'a str,
    role: &'a str,
    resume_from_role: Option<&'a ProfileName>,
}

impl ResumedIdentityRejection<'_> {
    /// The session is durably bound to member `bound_member` of mob
    /// `bound_mob`, not to the member being seated.
    fn bound_to_another_member(&self, bound_mob: &str, bound_member: &str) -> MobError {
        match self.resume_from_role {
            Some(declared_predecessor_role) => MobError::MemberRoleMigrationRejected {
                member_id: AgentIdentity::from(self.member),
                declared_predecessor_role: declared_predecessor_role.clone(),
                requested_role: ProfileName::from(self.role),
                reason: format!(
                    "session '{}' is bound to member '{bound_member}' of mob '{bound_mob}'",
                    self.session_id
                ),
            },
            None => MobError::ResumeSessionBoundToAnotherMember {
                session_id: self.session_id.clone(),
                member_id: AgentIdentity::from(self.member),
                bound_mob_id: MobId::from(bound_mob),
                bound_member_id: AgentIdentity::from(bound_member),
            },
        }
    }

    /// The session's own durable records contradict each other.
    fn inconsistent_record(&self, reason: String) -> MobError {
        match self.resume_from_role {
            Some(declared_predecessor_role) => MobError::MemberRoleMigrationRejected {
                member_id: AgentIdentity::from(self.member),
                declared_predecessor_role: declared_predecessor_role.clone(),
                requested_role: ProfileName::from(self.role),
                reason,
            },
            None => MobError::Internal(reason),
        }
    }
}

fn member_segments_prove_same_identity(left: &str, right: &str) -> bool {
    resumed_member_segment_matches_current_or_legacy(left, right)
        || resumed_member_segment_matches_current_or_legacy(right, left)
}

fn member_binding_proves_comms_name(
    binding: &meerkat_core::MobMemberBinding,
    comms_name: &str,
) -> bool {
    split_member_comms_name(comms_name).is_some_and(|(mob_id, role, member)| {
        member_binding_proves_comms_components(binding, mob_id, role, member)
    })
}

fn member_binding_proves_comms_components(
    binding: &meerkat_core::MobMemberBinding,
    mob_id: &str,
    role: &str,
    member: &str,
) -> bool {
    binding.mob_id == mob_id
        && binding.role == role
        && member_segments_prove_same_identity(&binding.member, member)
}

fn resumed_member_segment_matches_current_or_legacy(current: &str, stored: &str) -> bool {
    if current == stored {
        return true;
    }
    let Some((current_identity, current_is_runtime_alias)) =
        durable_identity_from_member_segment(current)
    else {
        return false;
    };
    let Some((stored_identity, stored_is_runtime_alias)) =
        durable_identity_from_member_segment(stored)
    else {
        return false;
    };
    match (current_is_runtime_alias, stored_is_runtime_alias) {
        (false, false) => current_identity == stored_identity,
        // A stable identity may adopt a legacy alias at any generation, but
        // two persisted runtime observations must name the same exact alias.
        // Otherwise a typed binding from one run could incorrectly certify a
        // comms name from another run merely because both embed the same
        // durable identity.
        (true, true) => decoded_member_segment(current) == decoded_member_segment(stored),
        (true, false) => runtime_alias_identity_matches_stable(&current_identity, &stored_identity),
        (false, true) => runtime_alias_identity_matches_stable(&stored_identity, &current_identity),
    }
}

/// Recover the durable identity proved by one raw or comms-safe member segment.
///
/// Meta previously persisted runtime aliases in typed member bindings. Those
/// aliases carry one exact durable identity plus an incidental generation. The
/// generation is not part of the durable member identity, but it must still be
/// a canonical `u64` before the alias can authorize resume compatibility.
fn durable_identity_from_member_segment(member: &str) -> Option<(String, bool)> {
    let decoded = decoded_member_segment(member)?;

    let durable_identity = if let Some(runtime_alias) = decoded.strip_prefix("rt:") {
        let (identity, generation) = runtime_alias.rsplit_once(':')?;
        if identity.is_empty() || generation.parse::<u64>().is_err() {
            return None;
        }
        return Some((identity.to_string(), true));
    } else {
        decoded.as_str()
    };
    if durable_identity.is_empty() {
        return None;
    }

    Some((durable_identity.to_string(), false))
}

fn decoded_member_segment(member: &str) -> Option<String> {
    if member.starts_with(crate::ids::ENCODED_MEMBER_ID_MARKER) {
        crate::ids::decode_member_id(member)
    } else {
        Some(member.to_string())
    }
}

fn runtime_alias_identity_matches_stable(runtime_identity: &str, stable_identity: &str) -> bool {
    runtime_identity == stable_identity
        || (!stable_identity.contains(':')
            && runtime_identity.strip_prefix("identity:") == Some(stable_identity))
}

fn split_member_comms_name(value: &str) -> Option<(&str, &str, &str)> {
    let mut parts = value.split('/');
    let (Some(mob_id), Some(role), Some(member), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some((mob_id, role, member))
}

/// The role a member session was last built under, read as a resumed
/// build reads it (`admit_resumed_member_identity`): its mob member
/// binding's role, or, for a session that records no binding, the role
/// segment of its comms name. `None` when it records neither.
pub(crate) fn stored_member_role_name(metadata: &SessionMetadata) -> Option<&str> {
    match metadata.mob_member_binding.as_ref() {
        Some(binding) => Some(binding.role.as_str()),
        None => metadata
            .comms_name
            .as_deref()
            .and_then(split_member_comms_name)
            .map(|(_, role, _)| role),
    }
}

pub(crate) fn legacy_raw_alias_comms_name(current: &str) -> Option<String> {
    let (mob_id, role, member) = split_member_comms_name(current)?;
    let legacy_member = crate::ids::decode_member_id(member)?;
    Some(format!("{mob_id}/{role}/{legacy_member}"))
}

/// Apply a member's optional application consequence-policy choice to its
/// build `config`, the one handoff every local spawn and rebuild uses.
///
/// `Some(binding)` is an explicit current host choice (an intentional
/// `Unmanaged` included): the member is built with it, and the override mask
/// keeps it over a resumed session's durable binding. `None` is no choice:
/// `config` keeps its binding, so a fresh member gets the default and a
/// resumed member keeps the binding its durable session records.
pub(crate) fn apply_application_tool_policy_choice(
    config: &mut AgentBuildConfig,
    choice: Option<meerkat_core::ApplicationToolPolicyBinding>,
) {
    if let Some(binding) = choice {
        config.application_tool_policy = binding;
        config.resume_override_mask.application_tool_policy = true;
    }
}

/// Bridge an [`AgentBuildConfig`] to a [`CreateSessionRequest`].
///
/// This is the second step: the config is converted to the service-level
/// request type that `SessionService::create_session()` accepts.
pub fn to_create_session_request(
    config: &AgentBuildConfig,
    prompt: meerkat_core::types::ContentInput,
) -> CreateSessionRequest {
    let build_options = config.to_session_build_options();

    CreateSessionRequest {
        injected_context: Vec::new(),
        model: config.model.clone(),
        prompt,
        system_prompt: config.system_prompt.clone(),
        max_tokens: config.max_tokens,
        event_tx: None,

        // Mob runtime owns lifecycle startup and starts autonomous host loops
        // explicitly after provisioning. Avoid synchronous first-turn execution
        // during create_session so spawn does not block on LLM latency, and do
        // not stage the kickoff prompt here because the runtime will send it
        // explicitly on the first real turn.
        initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: Some(build_options),
        labels: config.peer_meta.as_ref().map(|meta| meta.labels.clone()),
    }
}

/// Assemble the system prompt for a mob meerkat from profile-defined skills.
///
/// Mob comms instructions are loaded separately as an embedded skill via
/// `preload_skills` in `build_agent_config()` — not assembled here.
async fn assemble_system_prompt(
    profile: &Profile,
    definition: &MobDefinition,
) -> Result<String, MobError> {
    let mut sections = Vec::new();

    // Resolve inline skills from the definition
    for skill_ref in &profile.skills {
        if let Some(source) = definition.skills.get(skill_ref) {
            match source {
                SkillSource::Inline { content } => {
                    sections.push(content.clone());
                }
                SkillSource::Path { path } => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let content = tokio::fs::read_to_string(path).await.map_err(|error| {
                            MobError::Internal(format!(
                                "failed to read skill file '{path}' while building system prompt: {error}"
                            ))
                        })?;
                        sections.push(content);
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        let _ = path;
                        meerkat_contracts::capability::BrowserRuntimeProfile
                            .require(
                                meerkat_contracts::capability::RuntimeProfileCapability::RuntimeSkills,
                            )
                            .map_err(meerkat_core::SessionError::CapabilityUnavailable)?;
                    }
                }
            }
        }
    }

    Ok(sections.join("\n\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod member_grant_gate_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use crate::definition::{BackendConfig, MobDefinition, OrchestratorConfig, WiringRules};
    use crate::profile::{ProfileBinding, ToolConfig};
    use async_trait::async_trait;
    use meerkat_client::{LlmClient, LlmEvent, LlmRequest, TestClient};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};

    struct TestCompactionCurator;

    #[async_trait]
    impl meerkat_core::CompactionCurator for TestCompactionCurator {
        async fn curate_summary(
            &self,
            _window: meerkat_core::CompactionWindow<'_>,
        ) -> Result<meerkat_core::CuratedCompactionSummary, meerkat_core::CompactionCuratorError>
        {
            meerkat_core::CuratedCompactionSummary::new("host-curated summary")
        }
    }

    fn assert_same_curator(
        actual: Option<&Arc<dyn meerkat_core::CompactionCurator>>,
        expected: &Arc<dyn meerkat_core::CompactionCurator>,
    ) {
        assert!(
            actual.is_some_and(|actual| Arc::ptr_eq(actual, expected)),
            "the exact host curator Arc must survive the build lowering"
        );
    }

    struct CaptureClient {
        inner: TestClient,
        seen_tools: Mutex<Vec<String>>,
    }

    impl Default for CaptureClient {
        fn default() -> Self {
            Self {
                inner: TestClient::for_provider(meerkat_core::Provider::Anthropic),
                seen_tools: Mutex::default(),
            }
        }
    }

    impl CaptureClient {
        fn tool_names(&self) -> Vec<String> {
            self.seen_tools.lock().expect("capture lock").clone()
        }
    }

    #[async_trait]
    impl LlmClient for CaptureClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<
            Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
        > {
            *self.seen_tools.lock().expect("capture lock") = request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            self.inner.stream(request)
        }

        fn provider(&self) -> meerkat_core::Provider {
            self.inner.provider()
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            self.inner.health_check().await
        }
    }

    fn sample_definition() -> MobDefinition {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            ProfileName::from("lead"),
            ProfileBinding::Inline(Box::new(Profile {
                model_fallback: None,
                model: "claude-opus-4-8".into(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: vec!["leader-skill".into()],
                tools: ToolConfig {
                    builtins: true,
                    shell: true,
                    comms: true,
                    memory: false,
                    workgraph: true,
                    mob: true,
                    schedule: false,
                    image_generation: true,
                    web_search: None,
                    read_only: false,
                    deny: Vec::new(),
                    discovery: Default::default(),
                    mcp: vec![],
                    mcp_servers: vec![],
                    rust_bundles: vec![],
                    bundles: Vec::new(),
                    grant_gated: Default::default(),
                    placed_work_orders: false,
                },
                peer_description: "Orchestrates the mob".into(),
                external_addressable: true,
                backend: None,
                runtime_mode: crate::MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        profiles.insert(
            ProfileName::from("worker"),
            ProfileBinding::Inline(Box::new(Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".into(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: vec![],
                tools: ToolConfig {
                    builtins: true,
                    shell: false,
                    comms: true,
                    memory: false,
                    workgraph: false,
                    mob: false,
                    schedule: false,
                    image_generation: false,
                    web_search: None,
                    read_only: false,
                    deny: Vec::new(),
                    discovery: Default::default(),
                    mcp: vec![],
                    mcp_servers: vec![],
                    rust_bundles: vec![],
                    bundles: Vec::new(),
                    grant_gated: Default::default(),
                    placed_work_orders: false,
                },
                peer_description: "Does work".into(),
                external_addressable: false,
                backend: None,
                runtime_mode: crate::MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );

        let mut skills = BTreeMap::new();
        skills.insert(
            "leader-skill".into(),
            SkillSource::Inline {
                content: "You are the team lead.".into(),
            },
        );

        let mut definition = MobDefinition::explicit("test-mob");
        definition.orchestrator = Some(OrchestratorConfig {
            profile: ProfileName::from("lead"),
        });
        definition.profiles = profiles;
        definition.skills = skills;
        definition
    }

    fn injected_authority() -> Option<MobToolAuthorityContext> {
        let authority =
            meerkat_runtime::mob_operator_authority::create_only_mob_operator_authority().ok()?;
        meerkat_runtime::mob_operator_authority::grant_manage_mob(
            &authority,
            "test-mob",
            crate::tests::fresh_live_incarnation(),
        )
        .ok()
    }

    struct TestVisibilityToolDispatcher {
        tools: Arc<[Arc<meerkat_core::types::ToolDef>]>,
    }

    #[async_trait]
    impl meerkat_core::AgentToolDispatcher for TestVisibilityToolDispatcher {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            call: meerkat_core::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Err(meerkat_core::ToolError::not_found(call.name))
        }
    }

    struct CaptureSnapshotMobFactory {
        captured: Arc<Mutex<Option<meerkat_core::service::MobToolSnapshotContext>>>,
    }

    #[async_trait]
    impl meerkat_core::service::MobToolsFactory for CaptureSnapshotMobFactory {
        async fn build_mob_tools(
            &self,
            args: meerkat_core::service::MobToolsBuildArgs,
        ) -> Result<
            Arc<dyn meerkat_core::AgentToolDispatcher>,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            *self.captured.lock().expect("snapshot capture lock") =
                Some(args.snapshot_context.clone());
            Ok(Arc::new(TestVisibilityToolDispatcher {
                tools: Arc::from(Vec::<Arc<meerkat_core::types::ToolDef>>::new()),
            }))
        }
    }

    async fn parent_composition_authority_for_tools(
        tools: Vec<Arc<meerkat_core::types::ToolDef>>,
    ) -> meerkat_core::service::ParentToolCompositionAuthority {
        let captured = Arc::new(Mutex::new(None));
        let mob_factory = Arc::new(CaptureSnapshotMobFactory {
            captured: Arc::clone(&captured),
        });
        let temp = tempfile::tempdir().expect("temp agent factory dir");
        let factory = meerkat::AgentFactory::new(temp.path().join("sessions"))
            .builtins(false)
            .mob(true)
            .mob_tools_factory(mob_factory.clone());
        let mut build = AgentBuildConfig::new("claude-sonnet-4-5");
        build.provider = Some(meerkat_core::Provider::Anthropic);
        build.llm_client_override = Some(Arc::new(meerkat_client::TestClient::default()));
        build.override_mob = ToolCategoryOverride::Enable;
        build.mob_tool_authority_context = injected_authority();
        build.mob_tools = Some(mob_factory);
        build.tool_dispatcher_override = Some(Arc::new(TestVisibilityToolDispatcher {
            tools: Arc::from(tools),
        }));

        let agent = factory
            .build_agent(build, &meerkat_core::Config::default())
            .await
            .expect("agent build should mint parent tool composition authority");
        let context = captured
            .lock()
            .expect("snapshot capture lock")
            .take()
            .expect("mob factory should capture snapshot context");
        let _agent = Box::leak(Box::new(agent));
        match context {
            meerkat_core::service::MobToolSnapshotContext::ParentOwned(authority) => authority,
            meerkat_core::service::MobToolSnapshotContext::Standalone => {
                panic!("mob factory should receive parent-owned snapshot authority")
            }
        }
    }

    fn test_visibility_tool(
        name: &str,
        with_provenance: bool,
    ) -> Arc<meerkat_core::types::ToolDef> {
        let tool = meerkat_core::types::ToolDef::new(
            name,
            format!("test tool {name}"),
            serde_json::json!({ "type": "object" }),
        );
        Arc::new(if with_provenance {
            tool.with_provenance(meerkat_core::types::ToolProvenance {
                kind: meerkat_core::types::ToolSourceKind::Callback,
                source_id: name.into(),
                artifact: None,
            })
        } else {
            tool
        })
    }

    /// An inherited tool filter over tools of `names`, minted as a parent's
    /// build mints one. The store-owned identity rows give it to a host's
    /// held spawn.
    pub(crate) async fn witnessed_filter(
        filter: meerkat_core::tool_scope::ToolFilter,
        names: &[&str],
    ) -> InheritedToolVisibilityAuthority {
        let authority = parent_composition_authority_for_tools(
            names
                .iter()
                .map(|name| test_visibility_tool(name, true))
                .collect(),
        )
        .await;
        authority
            .authorize_inherited_tool_visibility(filter)
            .expect("test visibility authority should mint from snapshot")
    }

    fn test_workgraph_tools(
        grant: meerkat::WorkGraphNamespaceGrant,
    ) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
        Arc::new(meerkat::WorkGraphToolSurface::new(
            meerkat::WorkGraphService::with_namespace_grant(
                Arc::new(meerkat::MemoryWorkGraphStore::new()),
                grant,
            )
            .expect("test WorkGraph grant must be valid"),
        ))
    }

    fn resumed_session_with_metadata(session_id: SessionId) -> Session {
        let mut resumed_session = Session::with_id(session_id);
        resumed_session
            .set_session_metadata(SessionMetadata {
                model_fallback: None,
                schema_version: meerkat_core::session_metadata_schema_version(),
                model: "claude-opus-4-8".to_string(),
                max_tokens: 2048,
                structured_output_retries: 2,
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                tooling: meerkat_core::session::SessionTooling {
                    builtins: meerkat_core::session::ToolCategoryOverride::Enable,
                    shell: meerkat_core::session::ToolCategoryOverride::Enable,
                    comms: meerkat_core::session::ToolCategoryOverride::Enable,
                    mob: meerkat_core::session::ToolCategoryOverride::Enable,
                    memory: meerkat_core::session::ToolCategoryOverride::Disable,
                    schedule: meerkat_core::session::ToolCategoryOverride::Enable,
                    workgraph: meerkat_core::session::ToolCategoryOverride::Enable,
                    image_generation: meerkat_core::session::ToolCategoryOverride::Enable,
                    web_search: meerkat_core::session::ToolCategoryOverride::Inherit,
                    tool_access_policy: None,
                    spawn_tool_access_policy: None,
                    application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
                    active_skills: None,
                    grant_gated: Default::default(),
                },
                keep_alive: false,
                comms_name: Some("test-mob/lead/lead-1".to_string()),
                peer_meta: None,
                realm_id: None,
                instance_id: None,
                backend: None,
                config_generation: None,
                auth_binding: None,
                mob_member_binding: Some(meerkat_core::MobMemberBinding {
                    mob_id: "test-mob".to_string(),
                    role: "lead".to_string(),
                    member: "lead-1".to_string(),
                }),
            })
            .expect("session metadata");
        resumed_session
    }

    fn session_with_visibility_state_for_test(
        session: Session,
        state: SessionToolVisibilityState,
    ) -> Session {
        let mut raw_session = serde_json::to_value(session).expect("session should serialize");
        raw_session
            .get_mut("metadata")
            .and_then(serde_json::Value::as_object_mut)
            .expect("session metadata should be an object")
            .insert(
                meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY.to_string(),
                serde_json::to_value(state).expect("visibility state should serialize"),
            );
        serde_json::from_value(raw_session).expect("visibility-state session fixture")
    }

    #[tokio::test]
    async fn test_build_agent_config_non_keep_alive() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert!(!config.keep_alive, "keep_alive must be false for mob spawn");
        assert!(config.compaction_curator_override.is_none());
    }

    #[tokio::test]
    async fn compaction_curator_threads_through_fresh_and_resumed_builds_by_arc_identity() {
        let def = sample_definition();
        let profile_name = ProfileName::from("lead");
        let agent_identity = AgentIdentity::from("lead-1");
        let profile = def.profiles[&profile_name].as_inline().unwrap();
        let curator: Arc<dyn meerkat_core::CompactionCurator> = Arc::new(TestCompactionCurator);

        let fresh = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &profile_name,
            agent_identity: &agent_identity,
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: Some(Arc::clone(&curator)),
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            inherited_tool_filter: None,
            tool_access_policy: None,
            system_prompt_override: None,
        })
        .await
        .expect("fresh build");
        assert_same_curator(fresh.compaction_curator_override.as_ref(), &curator);
        let fresh_request = to_create_session_request(&fresh, "fresh".into());
        assert_same_curator(
            fresh_request
                .build
                .as_ref()
                .and_then(|build| build.compaction_curator_override.as_ref()),
            &curator,
        );

        let session_id = SessionId::new();
        let resumed = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &profile_name,
                agent_identity: &agent_identity,
                profile,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: Some(Arc::clone(&curator)),
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                inherited_tool_filter: None,
                tool_access_policy: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session: resumed_session_with_metadata(session_id.clone()),
        })
        .await
        .expect("resumed build");
        assert_same_curator(resumed.compaction_curator_override.as_ref(), &curator);
        let resumed_request = to_create_session_request(&resumed, "resume".into());
        assert_same_curator(
            resumed_request
                .build
                .as_ref()
                .and_then(|build| build.compaction_curator_override.as_ref()),
            &curator,
        );
    }

    /// M2 (d): profile-declared MCP servers are DURABLE build inputs — they
    /// must thread from `ProfileTools.mcp_servers` into
    /// `AgentBuildConfig.mcp_servers` so member revival (which re-resolves
    /// the same profile) recomposes the member's MCP tools instead of losing
    /// them like the in-process-only per-spawn overlay did.
    #[tokio::test]
    async fn test_build_agent_config_threads_profile_mcp_servers() {
        let def = sample_definition();
        let mut profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap()
            .clone();
        profile.tools.mcp_servers = vec![meerkat_core::mcp_config::McpServerConfig::stdio(
            "planner",
            "/bin/echo",
            Vec::<String>::new(),
            std::collections::HashMap::new(),
        )];
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: &profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(config.mcp_servers.len(), 1);
        assert_eq!(config.mcp_servers[0].name, "planner");
    }

    /// `sample_definition` whose role `lead` states `discovery`, and that
    /// role's profile.
    fn definition_with_lead_discovery(
        discovery: crate::profile::ToolDiscoveryConfig,
    ) -> (MobDefinition, Profile) {
        let mut def = sample_definition();
        let lead = def
            .profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead profile is inline");
        lead.tools.discovery = discovery;
        let lead = lead.clone();
        (def, lead)
    }

    fn deferred_with_a_pin() -> crate::profile::ToolDiscoveryConfig {
        crate::profile::ToolDiscoveryConfig {
            mode: Some(meerkat_core::ToolDiscoveryMode::Deferred),
            inline: vec!["orders_lookup".to_string()],
        }
    }

    fn no_choice() -> crate::profile::ToolDiscoveryConfig {
        crate::profile::ToolDiscoveryConfig::default()
    }

    /// The build config of a member of role `lead` of `def` whose build runs
    /// on `profile`.
    async fn lead_build_on(def: &MobDefinition, profile: &Profile) -> AgentBuildConfig {
        lead_build_reading(def, profile, None).await
    }

    /// As [`lead_build_on`], with the realm profile store the build reads.
    async fn lead_build_reading(
        def: &MobDefinition,
        profile: &Profile,
        realm_profile_store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
    ) -> AgentBuildConfig {
        build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: def,
            realm_profile_store,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config")
    }

    /// A role's `tools.discovery` choice is carried by the build of its
    /// member as `tool_discovery`, a resume included, and reaches the build
    /// options the session service is handed. A role without the sub-table
    /// builds its members with the default, which states nothing.
    #[tokio::test]
    async fn the_member_build_carries_its_roles_tool_discovery_choice() {
        let (def, lead) = definition_with_lead_discovery(deferred_with_a_pin());
        let fresh = lead_build_on(&def, &lead).await;
        assert_eq!(fresh.tool_discovery, deferred_with_a_pin().to_build());
        assert!(fresh.tool_discovery.asks_for_deferral());
        assert!(fresh.tool_discovery.inline.contains("orders_lookup"));
        let request = to_create_session_request(&fresh, "Hello mob".to_string().into());
        assert_eq!(
            request.build.expect("build options").tool_discovery,
            fresh.tool_discovery,
            "the choice reaches the session build options"
        );

        let session_id = SessionId::new();
        let resumed = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: &lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session: resumed_session_with_metadata(session_id.clone()),
        })
        .await
        .expect("build_resumed_agent_config");
        assert_eq!(
            resumed.tool_discovery, fresh.tool_discovery,
            "a resume reads the role's table again"
        );

        let (def, lead) = definition_with_lead_discovery(no_choice());
        let unstated = lead_build_on(&def, &lead).await;
        assert!(unstated.tool_discovery.is_unset());
        assert_eq!(
            unstated.tool_discovery,
            meerkat_core::ToolDiscovery::default()
        );
    }

    /// The choice is the role's, as it stands in the definition when the
    /// build runs, whatever profile the build runs on. A member whose record
    /// holds a profile (its spawn carried a profile of its own, or a tool
    /// category override) is built on that record at every later build, and
    /// an adopted identity's member is built on the portable form of its
    /// profile, which carries no choice: both follow their role's current
    /// table. This row: a profile without the sub-table under a role that
    /// states a choice (a record taken before the role stated it, or the
    /// rehydrated portable form of the role's profile).
    #[tokio::test]
    async fn a_build_on_a_profile_that_holds_no_discovery_choice_carries_the_one_its_role_states() {
        let (stating, _) = definition_with_lead_discovery(deferred_with_a_pin());
        let (_, without_choice) = definition_with_lead_discovery(no_choice());
        assert_eq!(
            lead_build_on(&stating, &without_choice)
                .await
                .tool_discovery,
            deferred_with_a_pin().to_build(),
            "a choice the role states reaches a member built on a profile that holds none"
        );
    }

    /// The other direction: a record that holds a choice the role has since
    /// dropped. The member is built with none, which is what makes the key
    /// safe to switch off for a role.
    #[tokio::test]
    async fn a_build_on_a_profile_that_holds_a_discovery_choice_its_role_dropped_carries_none() {
        let (_, with_choice) = definition_with_lead_discovery(deferred_with_a_pin());
        let (unstating, _) = definition_with_lead_discovery(no_choice());
        assert!(
            lead_build_on(&unstating, &with_choice)
                .await
                .tool_discovery
                .is_unset(),
            "a choice the role dropped does not stay with a member built on an older record"
        );
    }

    /// CONTROL. A build whose role no longer resolves (the role is gone from
    /// the definition) takes the choice of the profile it runs on: a member
    /// whose role is gone keeps what its recorded profile says.
    #[tokio::test]
    async fn a_build_whose_role_is_gone_keeps_the_discovery_choice_of_the_profile_it_runs_on() {
        let (mut gone, _) = definition_with_lead_discovery(no_choice());
        gone.profiles.remove(&ProfileName::from("lead"));
        let (_, with_choice) = definition_with_lead_discovery(deferred_with_a_pin());
        let (_, without_choice) = definition_with_lead_discovery(no_choice());
        assert_eq!(
            lead_build_on(&gone, &with_choice).await.tool_discovery,
            deferred_with_a_pin().to_build(),
            "without a role to read, the profile the build runs on states the choice"
        );
        assert!(
            lead_build_on(&gone, &without_choice)
                .await
                .tool_discovery
                .is_unset()
        );
    }

    /// A role bound by reference to a realm profile states its choice in
    /// that realm profile, which the build reads from the realm profile
    /// store. Three cases, each in both directions (a recorded profile that
    /// states nothing under a realm profile that states a choice, and a
    /// recorded profile that states a choice under a realm profile that
    /// states none):
    /// - CONTROL. The realm profile is gone: the build keeps the choice of
    ///   the profile it runs on.
    /// - The realm profile is stored: the build carries the realm profile's
    ///   choice, whatever the profile it runs on holds.
    /// - CONTROL. No store is there to read: the build keeps the choice of
    ///   the profile it runs on.
    ///
    /// The two controls hold for a build that read the profile it runs on
    /// alone; the stored case does not.
    #[tokio::test]
    async fn a_realm_ref_roles_discovery_choice_comes_from_the_realm_profile() {
        let (_, stating) = definition_with_lead_discovery(deferred_with_a_pin());
        let (mut def, unstating) = definition_with_lead_discovery(no_choice());
        def.profiles.insert(
            ProfileName::from("lead"),
            ProfileBinding::RealmRef {
                realm_profile: "team-lead".to_string(),
            },
        );
        // (the realm profile, the profile the build runs on)
        for (realm, recorded) in [(&stating, &unstating), (&unstating, &stating)] {
            let store: Arc<dyn crate::store::RealmProfileStore> =
                Arc::new(crate::store::InMemoryRealmProfileStore::new());
            assert_eq!(
                lead_build_reading(&def, recorded, Some(&store))
                    .await
                    .tool_discovery,
                recorded.tools.discovery.to_build(),
                "a realm profile that is gone leaves the choice of the profile the build runs on"
            );
            store
                .create("team-lead", realm)
                .await
                .expect("store the realm profile");
            assert_eq!(
                lead_build_reading(&def, recorded, Some(&store))
                    .await
                    .tool_discovery,
                realm.tools.discovery.to_build(),
                "the stored realm profile states the choice"
            );
            assert_eq!(
                lead_build_reading(&def, recorded, None)
                    .await
                    .tool_discovery,
                recorded.tools.discovery.to_build(),
                "without a store the profile the build runs on states the choice"
            );
        }
    }

    /// The site that composes a member's local tool sources runs before the
    /// member's build, and is handed the tool discovery choice that build
    /// carries ([`member_tool_discovery`]), never the sub-table of the
    /// profile it composes for. For every pairing of what the role's current
    /// profile states and what the profile the build runs on states, for a
    /// role that is gone, and for a role bound to a stored realm profile:
    /// the choice handed to the composition is the one the build made from
    /// the same inputs carries.
    #[tokio::test]
    async fn the_discovery_choice_handed_to_the_local_composition_is_the_member_builds() {
        let lead = ProfileName::from("lead");
        let (stating, with_choice) = definition_with_lead_discovery(deferred_with_a_pin());
        let (unstating, without_choice) = definition_with_lead_discovery(no_choice());

        // A role whose current profile asks for the deferred catalog, over a
        // recorded profile that states nothing: the local sources are
        // composed under the role's choice.
        let handed = member_tool_discovery(&stating, &lead, &without_choice, None)
            .await
            .expect("the role resolves");
        assert!(handed.as_build().asks_for_deferral());
        assert_eq!(handed.as_build(), &deferred_with_a_pin().to_build());
        assert_eq!(
            handed.as_build(),
            &lead_build_on(&stating, &without_choice)
                .await
                .tool_discovery,
            "the composition and the build hold one choice"
        );

        // The reverse: a recorded profile that holds a choice its role has
        // since dropped. The local sources are composed under none.
        let handed = member_tool_discovery(&unstating, &lead, &with_choice, None)
            .await
            .expect("the role resolves");
        assert!(handed.as_build().is_unset());
        assert_eq!(
            handed.as_build(),
            &lead_build_on(&unstating, &with_choice).await.tool_discovery,
            "the composition and the build hold one choice"
        );

        // A role that is gone: the profile the build runs on states it.
        let (mut gone, _) = definition_with_lead_discovery(no_choice());
        gone.profiles.remove(&lead);
        for profile in [&with_choice, &without_choice] {
            let handed = member_tool_discovery(&gone, &lead, profile, None)
                .await
                .expect("a role that is gone is no failure");
            assert_eq!(handed.as_build(), &profile.tools.discovery.to_build());
            assert_eq!(
                handed.as_build(),
                &lead_build_on(&gone, profile).await.tool_discovery,
                "the composition and the build hold one choice"
            );
        }

        // A role bound to a stored realm profile: the realm profile's.
        let (mut by_reference, _) = definition_with_lead_discovery(no_choice());
        by_reference.profiles.insert(
            lead.clone(),
            ProfileBinding::RealmRef {
                realm_profile: "team-lead".to_string(),
            },
        );
        let store: Arc<dyn crate::store::RealmProfileStore> =
            Arc::new(crate::store::InMemoryRealmProfileStore::new());
        store
            .create("team-lead", &with_choice)
            .await
            .expect("store the realm profile");
        let handed = member_tool_discovery(&by_reference, &lead, &without_choice, Some(&store))
            .await
            .expect("the realm profile is read");
        assert_eq!(handed.as_build(), &deferred_with_a_pin().to_build());
        assert_eq!(
            handed.as_build(),
            &lead_build_reading(&by_reference, &without_choice, Some(&store))
                .await
                .tool_discovery,
            "the composition and the build hold one choice"
        );

        // What a test of the composition writes into the profile it passes
        // is the choice of a build whose role is gone.
        assert_eq!(
            MemberToolDiscovery::of_profile_alone(&with_choice).as_build(),
            &deferred_with_a_pin().to_build()
        );
    }

    /// One read of the role serves the composition of a member's local tool
    /// sources and the member's build. The site resolves the choice, hands
    /// it to the composition and then to the build
    /// ([`build_agent_config_under`]). When the role's realm profile is
    /// rewritten between the two, the build still carries the choice the
    /// composition was made under, in both directions (a choice the rewrite
    /// drops, and a choice it adds). A build that no composition precedes
    /// reads the rewritten profile, and so does the handed build for the
    /// role's deny list, which is read at the build.
    #[tokio::test]
    async fn a_build_carries_the_discovery_choice_its_composition_was_handed_across_a_rewrite() {
        let lead = ProfileName::from("lead");
        let (_, stating) = definition_with_lead_discovery(deferred_with_a_pin());
        let (mut def, unstating) = definition_with_lead_discovery(no_choice());
        def.profiles.insert(
            lead.clone(),
            ProfileBinding::RealmRef {
                realm_profile: "team-lead".to_string(),
            },
        );
        // The profile the build runs on: a record that states nothing.
        let recorded = unstating.clone();
        for (before, after) in [(&stating, &unstating), (&unstating, &stating)] {
            // The rewrite also denies a tool, to show what the build reads.
            let mut after = after.clone();
            after.tools.deny = vec!["task_create".to_string()];
            let store: Arc<dyn crate::store::RealmProfileStore> =
                Arc::new(crate::store::InMemoryRealmProfileStore::new());
            let stored = store
                .create("team-lead", before)
                .await
                .expect("store the realm profile");

            let handed = member_tool_discovery(&def, &lead, &recorded, Some(&store))
                .await
                .expect("the realm profile is read");
            assert_eq!(handed.as_build(), &before.tools.discovery.to_build());

            store
                .update("team-lead", &after, stored.revision)
                .await
                .expect("rewrite the realm profile");

            let built = build_agent_config_under(
                BuildAgentConfigParams {
                    mob_id: &def.id,
                    profile_name: &lead,
                    agent_identity: &AgentIdentity::from("lead-1"),
                    profile: &recorded,
                    definition: &def,
                    realm_profile_store: Some(&store),
                    external_tools: None,
                    compaction_curator_override: None,
                    context: None,
                    labels: None,
                    additional_instructions: None,
                    shell_env: None,
                    mob_tool_authority_context: None,
                    mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                    tool_access_policy: None,
                    inherited_tool_filter: None,
                    system_prompt_override: None,
                },
                &handed,
            )
            .await
            .expect("build_agent_config_under");
            assert_eq!(
                &built.tool_discovery,
                handed.as_build(),
                "the build carries the choice its composition was handed"
            );
            assert!(
                built
                    .declared_tool_restriction
                    .as_ref()
                    .is_some_and(|restriction| denied(restriction).contains("task_create")),
                "the deny list is the rewritten profile's: {:?}",
                built.declared_tool_restriction
            );

            // CONTROL. A build that no composition precedes reads the role
            // itself, and so carries the rewritten profile's choice.
            assert_eq!(
                lead_build_reading(&def, &recorded, Some(&store))
                    .await
                    .tool_discovery,
                after.tools.discovery.to_build(),
                "a build that is handed nothing reads the rewritten profile"
            );
        }
    }

    /// A profile that names an auth binding builds its member through it; a
    /// profile that names none leaves the binding to the realm's resolution
    /// for the provider.
    #[tokio::test]
    async fn test_build_agent_config_threads_profile_auth_binding() {
        let def = sample_definition();
        let profile_name = ProfileName::from("worker");
        let agent_identity = AgentIdentity::from("worker-1");
        let unbound = def.profiles[&profile_name].as_inline().unwrap().clone();
        assert_eq!(unbound.auth_binding, None);
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("tenant_a").expect("realm id"),
            binding: meerkat_core::BindingId::parse("profile_named").expect("binding id"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let mut bound = unbound.clone();
        bound.auth_binding = Some(binding.clone());

        let mut builds = Vec::new();
        for profile in [&unbound, &bound] {
            builds.push(
                build_agent_config(BuildAgentConfigParams {
                    mob_id: &def.id,
                    profile_name: &profile_name,
                    agent_identity: &agent_identity,
                    profile,
                    definition: &def,
                    realm_profile_store: None,
                    external_tools: None,
                    compaction_curator_override: None,
                    context: None,
                    labels: None,
                    additional_instructions: None,
                    shell_env: None,
                    mob_tool_authority_context: None,
                    mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                    tool_access_policy: None,
                    inherited_tool_filter: None,
                    system_prompt_override: None,
                })
                .await
                .expect("build_agent_config"),
            );
        }

        assert_eq!(builds[0].auth_binding, None);
        assert_eq!(builds[1].auth_binding, Some(binding.clone()));
        let request = to_create_session_request(&builds[1], "fresh".into());
        assert_eq!(
            request
                .build
                .as_ref()
                .and_then(|build| build.auth_binding.as_ref()),
            Some(&binding),
            "the session build names the profile's binding"
        );
    }

    /// An operator's own TOML definition keeps the field: a
    /// `[profiles.<name>]` table that names an `auth_binding` parses, and its
    /// member builds on that binding. (A pack's or an application setup's
    /// definition that names one is refused where it is read.)
    #[tokio::test]
    async fn test_an_operator_toml_profile_auth_binding_builds_on_that_binding() {
        let def = crate::definition::MobDefinition::from_toml(
            "[mob]\nid = \"operator\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-5\"\nauth_binding = { realm = \"tenant_a\", binding = \"team_key\" }\n\n[profiles.worker.tools]\ncomms = true\n",
        )
        .expect("an operator definition names a profile binding");
        let profile_name = ProfileName::from("worker");
        let agent_identity = AgentIdentity::from("worker-1");
        let profile = def.profiles[&profile_name]
            .as_inline()
            .expect("inline worker profile");
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("tenant_a").expect("realm id"),
            binding: meerkat_core::BindingId::parse("team_key").expect("binding id"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        assert_eq!(profile.auth_binding.as_ref(), Some(&binding));

        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &profile_name,
            agent_identity: &agent_identity,
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(config.auth_binding, Some(binding));
    }

    /// Spawn-site threading: the spec's `tool_access_policy` must reach
    /// `AgentBuildConfig.tool_access_policy` (the seam the factory gates on).
    #[tokio::test]
    async fn test_build_agent_config_threads_tool_access_policy() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let profile_name = ProfileName::from("lead");
        let agent_identity = AgentIdentity::from("lead-1");
        let params = |policy: Option<meerkat_core::ops::ToolAccessPolicy>| BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &profile_name,
            agent_identity: &agent_identity,
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: policy,
            inherited_tool_filter: None,
            system_prompt_override: None,
        };

        let allow = meerkat_core::ops::ToolAccessPolicy::AllowList(
            ["read_file", "send_message"].into_iter().collect(),
        );
        let config = build_agent_config(params(Some(allow.clone())))
            .await
            .expect("build_agent_config");
        assert_eq!(
            config.tool_access_policy,
            Some(allow),
            "explicit spec policy must ride into AgentBuildConfig"
        );

        let deny = meerkat_core::ops::ToolAccessPolicy::DenyList(["bash"].into_iter().collect());
        let config = build_agent_config(params(Some(deny.clone())))
            .await
            .expect("build_agent_config");
        assert_eq!(config.tool_access_policy, Some(deny));

        // Host/operator authority: `Inherit` reaching this compiler resolves
        // to unrestricted (agent-facing surfaces resolve Inherit to the
        // parent's persisted policy before the spec reaches the actor). An
        // `Inherit` leaking into `AgentBuildConfig` would fail the factory
        // build closed instead.
        let config = build_agent_config(params(Some(meerkat_core::ops::ToolAccessPolicy::Inherit)))
            .await
            .expect("build_agent_config");
        assert_eq!(config.tool_access_policy, None);

        let config = build_agent_config(params(None))
            .await
            .expect("build_agent_config");
        assert_eq!(config.tool_access_policy, None);
    }

    /// A read-only profile is an enforcement declaration, so it is the floor:
    /// the spawn site cannot widen it, and it survives an absent spec policy.
    #[tokio::test]
    async fn test_read_only_profile_forces_read_only_tool_access_policy() {
        let mut def = sample_definition();
        let profile_name = ProfileName::from("lead");
        def.profiles
            .get_mut(&profile_name)
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead profile is inline")
            .tools
            .read_only = true;
        let profile = def.profiles[&profile_name].as_inline().unwrap();
        let agent_identity = AgentIdentity::from("lead-1");
        let params = |policy: Option<meerkat_core::ops::ToolAccessPolicy>| BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &profile_name,
            agent_identity: &agent_identity,
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: policy,
            inherited_tool_filter: None,
            system_prompt_override: None,
        };

        // The declaration travels separately from the spawn-site policy, so
        // the factory can persist the spawn part and recompute the
        // declaration from the current definition on every resume.
        let config = build_agent_config(params(None))
            .await
            .expect("build_agent_config");
        assert_eq!(
            config.tool_access_policy, None,
            "the spawn-site policy must not absorb the profile declaration"
        );
        let restriction = config
            .declared_tool_restriction
            .clone()
            .expect("a read-only profile declares a restriction");
        assert!(restriction.read_only);
        assert!(restriction.deny.is_empty());
        assert_eq!(restriction.declared_by, "profile 'lead'");
        assert_eq!(
            restriction
                .conjoin_with_launch_policy(None)
                .expect("declaration resolves"),
            Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly),
            "a read-only profile must resolve to read-only intent with no spec policy"
        );

        // A narrow spawn request and read-only profile remain a conjunction.
        let narrow =
            meerkat_core::ops::ToolAccessPolicy::AllowList(["only_this"].into_iter().collect());
        let config = build_agent_config(params(Some(narrow.clone())))
            .await
            .expect("build_agent_config");
        assert_eq!(config.tool_access_policy, Some(narrow.clone()));
        let effective = meerkat_core::ToolExecutionPolicy::resolve(
            config
                .declared_tool_restriction
                .expect("declaration present")
                .conjoin_with_launch_policy(config.tool_access_policy)
                .expect("composed policy resolves")
                .expect("composed policy must be present"),
        )
        .expect("composed policy resolves");
        assert!(effective.permits_call("only_this", meerkat_core::ToolMutationClass::ReadOnly));
        assert!(!effective.permits_call("only_this", meerkat_core::ToolMutationClass::Mutating));
        assert!(!effective.permits_call("another", meerkat_core::ToolMutationClass::ReadOnly));

        // Control: the same definition without the declaration keeps the
        // spawn-site policy, so the assertion above is about the declaration.
        let mut open_def = sample_definition();
        open_def
            .profiles
            .get_mut(&profile_name)
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead profile is inline")
            .tools
            .read_only = false;
        let open_profile = open_def.profiles[&profile_name].as_inline().unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &open_def.id,
            profile_name: &profile_name,
            agent_identity: &agent_identity,
            profile: open_profile,
            definition: &open_def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::DenyList(
                Default::default(),
            )),
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(
            config.tool_access_policy,
            Some(meerkat_core::ops::ToolAccessPolicy::DenyList(
                Default::default()
            ))
        );
        assert_eq!(config.declared_tool_restriction, None);
    }

    #[tokio::test]
    async fn test_profile_deny_declares_named_restriction_with_enabled_families() {
        let mut def = sample_definition();
        let profile_name = ProfileName::from("lead");
        {
            let tools = &mut def
                .profiles
                .get_mut(&profile_name)
                .and_then(|binding| binding.as_inline_mut())
                .expect("lead profile is inline")
                .tools;
            tools.read_only = false;
            tools.deny = vec!["task_create".to_string(), "send".to_string()];
        }
        let profile = def.profiles[&profile_name].as_inline().unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &profile_name,
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(config.tool_access_policy, None);
        let restriction = config
            .declared_tool_restriction
            .expect("a deny list declares a restriction");
        assert!(!restriction.read_only);
        assert!(restriction.deny.contains("task_create"));
        assert!(restriction.deny.contains("send"));
        assert_eq!(restriction.deny.len(), 2);
        assert_eq!(
            restriction.enabled_families,
            enabled_tool_families(&profile.tools)
        );
        assert!(!restriction.enabled_families.is_empty());
    }

    /// The restriction a build of role `lead` declares when it runs on
    /// `profile` against `def`.
    async fn restriction_for(
        def: &MobDefinition,
        profile: &Profile,
        store: Option<&Arc<dyn crate::store::RealmProfileStore>>,
    ) -> Option<meerkat_core::ops::DeclaredToolRestriction> {
        build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: def,
            realm_profile_store: store,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config")
        .declared_tool_restriction
    }

    /// `def` with role `lead` denying the mob operator spawn and wire tools,
    /// and the spawn-time snapshot of `lead` taken before that deny existed.
    fn definition_with_added_deny() -> (MobDefinition, Profile) {
        let mut def = sample_definition();
        let lead = def
            .profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead profile is inline");
        lead.tools.read_only = false;
        lead.tools.deny.clear();
        let snapshot = lead.clone();
        lead.tools.deny = vec!["spawn_member".to_string(), "wire_members".to_string()];
        (def, snapshot)
    }

    fn denied(restriction: &meerkat_core::ops::DeclaredToolRestriction) -> BTreeSet<String> {
        restriction
            .deny
            .iter()
            .map(|name| name.as_str().to_string())
            .collect()
    }

    /// The refusal of a build of role `lead` that runs on `profile` against
    /// `def`.
    async fn build_refusal_for(def: &MobDefinition, profile: &Profile) -> String {
        match build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        {
            Ok(_) => panic!("the build is refused"),
            Err(error) => error.to_string(),
        }
    }

    /// `def` with role `lead` holding a council source restriction beside a
    /// tool name, and that profile.
    fn definition_with_council_source_restriction() -> (MobDefinition, Profile) {
        let (mut def, _) = definition_with_added_deny();
        let lead = def
            .profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead profile is inline");
        lead.tools.deny = vec![
            "spawn_member".to_string(),
            "council outside syn-a syn-b".to_string(),
        ];
        let lead = lead.clone();
        (def, lead)
    }

    /// A council source restriction is no tool name: a build of its role
    /// hands the factory the tool names of the deny list only, so no
    /// vocabulary is asked for the entry and no gate is told of it. It
    /// builds on the role's own profile and on a member's recorded profile
    /// that holds no copy of it.
    #[tokio::test]
    async fn a_council_source_restriction_is_no_denied_tool_name() {
        let (def, lead) = definition_with_council_source_restriction();
        let restriction = restriction_for(&def, &lead, None)
            .await
            .expect("the tool name declares a restriction");
        assert_eq!(
            denied(&restriction),
            BTreeSet::from(["spawn_member".to_string()])
        );

        let record = crate::council_restriction::member_record_of(&lead);
        assert_eq!(record.tools.deny, ["spawn_member"]);
        assert_eq!(
            denied(
                &restriction_for(&def, &record, None)
                    .await
                    .expect("restriction")
            ),
            BTreeSet::from(["spawn_member".to_string()])
        );

        let (mut only, mut lead) = definition_with_council_source_restriction();
        lead.tools.deny = vec!["council outside syn-a".to_string()];
        only.profiles.insert(
            ProfileName::from("lead"),
            crate::ProfileBinding::Inline(Box::new(lead.clone())),
        );
        assert_eq!(
            restriction_for(&only, &lead, None).await,
            None,
            "a deny list that holds the restriction alone denies no tool"
        );
    }

    /// A restriction is read from the role's inline profile in the
    /// definition and from nowhere else: a build on a profile that holds one
    /// the role does not declare is refused, never built with an entry no
    /// council reads.
    #[tokio::test]
    async fn a_build_refuses_a_council_source_restriction_the_role_does_not_declare() {
        let (def, lead) = definition_with_council_source_restriction();
        let mut other = lead.clone();
        other.tools.deny = vec!["council outside syn-c".to_string()];
        let refusal = build_refusal_for(&def, &other).await;
        assert!(
            refusal.contains("the profile a member of role 'lead' is built on")
                && refusal.contains("council source restriction")
                && refusal.contains("inline profile of a mob definition"),
            "{refusal}"
        );

        let (plain, _) = definition_with_added_deny();
        let refusal = build_refusal_for(&plain, &lead).await;
        assert!(
            refusal.contains("council source restriction"),
            "a role that declares none refuses a recorded copy: {refusal}"
        );
    }

    /// #0.8.52 deny-on-resume: a build running on a spawn-time snapshot of
    /// the role's profile (restore, explicit resume and revival reuse it)
    /// still declares the deny the author added to the role since.
    #[tokio::test]
    async fn snapshot_profile_build_declares_the_roles_current_deny() {
        let (def, snapshot) = definition_with_added_deny();
        let restriction = restriction_for(&def, &snapshot, None)
            .await
            .expect("the role's deny declares a restriction");
        assert_eq!(
            denied(&restriction),
            BTreeSet::from(["spawn_member".to_string(), "wire_members".to_string()])
        );
        assert!(!restriction.read_only);
    }

    /// The snapshot can narrow the role's restriction, never drop it: its own
    /// deny entries add to the role's, and either read-only flag applies.
    #[tokio::test]
    async fn snapshot_restriction_narrows_the_roles_and_never_drops_it() {
        let (mut def, mut snapshot) = definition_with_added_deny();
        snapshot.tools.deny = vec!["task_create".to_string()];
        let restriction = restriction_for(&def, &snapshot, None)
            .await
            .expect("restriction");
        assert_eq!(
            denied(&restriction),
            BTreeSet::from([
                "spawn_member".to_string(),
                "wire_members".to_string(),
                "task_create".to_string(),
            ])
        );
        assert!(!restriction.read_only);

        def.profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead")
            .tools
            .read_only = true;
        assert!(
            restriction_for(&def, &snapshot, None)
                .await
                .expect("restriction")
                .read_only,
            "the role's read-only applies to the snapshot"
        );
        def.profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead")
            .tools
            .read_only = false;
        snapshot.tools.read_only = true;
        assert!(
            restriction_for(&def, &snapshot, None)
                .await
                .expect("restriction")
                .read_only,
            "the snapshot's own read-only still applies"
        );
    }

    /// A role that no longer resolves in the definition leaves the snapshot's
    /// own restriction, as before.
    #[tokio::test]
    async fn unresolved_role_leaves_the_snapshot_restriction_alone() {
        let (mut def, mut snapshot) = definition_with_added_deny();
        def.profiles.remove(&ProfileName::from("lead"));
        assert_eq!(restriction_for(&def, &snapshot, None).await, None);
        snapshot.tools.deny = vec!["task_create".to_string()];
        assert_eq!(
            denied(
                &restriction_for(&def, &snapshot, None)
                    .await
                    .expect("restriction")
            ),
            BTreeSet::from(["task_create".to_string()])
        );
    }

    /// A realm-ref role reads its current restriction from the realm profile
    /// store; without a store, or once the realm profile is gone, the
    /// snapshot's own restriction applies.
    #[tokio::test]
    async fn realm_ref_role_restriction_comes_from_the_realm_profile() {
        let (mut def, snapshot) = definition_with_added_deny();
        let realm = def
            .profiles
            .get(&ProfileName::from("lead"))
            .and_then(ProfileBinding::as_inline)
            .expect("lead")
            .clone();
        def.profiles.insert(
            ProfileName::from("lead"),
            ProfileBinding::RealmRef {
                realm_profile: "team-lead".to_string(),
            },
        );
        let store: Arc<dyn crate::store::RealmProfileStore> =
            Arc::new(crate::store::InMemoryRealmProfileStore::new());
        assert_eq!(
            restriction_for(&def, &snapshot, Some(&store)).await,
            None,
            "a realm profile that is gone leaves the snapshot alone"
        );
        store
            .create("team-lead", &realm)
            .await
            .expect("store the realm profile");
        assert_eq!(
            denied(
                &restriction_for(&def, &snapshot, Some(&store))
                    .await
                    .expect("the realm profile's deny declares a restriction")
            ),
            BTreeSet::from(["spawn_member".to_string(), "wire_members".to_string()])
        );
        assert_eq!(
            restriction_for(&def, &snapshot, None).await,
            None,
            "without a store the snapshot alone applies"
        );
    }

    /// One declared stdio MCP server exposing `tool` (mapped from `raw_<tool>`).
    fn snapshot_mcp_server_with_tool(
        name: &str,
        tool: &str,
    ) -> Vec<meerkat_core::mcp_config::McpServerConfig> {
        let mut server = meerkat_core::mcp_config::McpServerConfig::stdio(
            name,
            name.to_string(),
            Vec::new(),
            std::collections::HashMap::new(),
        );
        server
            .tool_names
            .insert(format!("raw_{tool}"), tool.to_string());
        vec![server]
    }

    /// A deny name the role reaches through its own declared MCP server stays
    /// known when the snapshot predates that server.
    #[tokio::test]
    async fn roles_mcp_vocabulary_comes_with_its_deny() {
        let (mut def, snapshot) = definition_with_added_deny();
        let lead = def
            .profiles
            .get_mut(&ProfileName::from("lead"))
            .and_then(|binding| binding.as_inline_mut())
            .expect("lead");
        lead.tools.mcp_servers = snapshot_mcp_server_with_tool("calendar", "calendar_delete");
        lead.tools.deny.push("calendar_delete".to_string());
        let restriction = restriction_for(&def, &snapshot, None)
            .await
            .expect("restriction");
        assert!(restriction.deny.contains("calendar_delete"));
        assert!(
            restriction
                .vocabulary
                .get(&meerkat_core::ToolVocabularySource::McpServer(
                    "calendar".to_string()
                ))
                .is_some_and(|names| names.contains("calendar_delete")),
            "{:?}",
            restriction.vocabulary
        );
    }

    #[test]
    fn profile_vocabulary_names_mob_tools_and_declared_mcp_tool_names() {
        let mut tools = crate::profile::ToolConfig::default();
        let mut server = meerkat_core::mcp_config::McpServerConfig::stdio(
            "lookup-server",
            "lookup".to_string(),
            Vec::new(),
            std::collections::HashMap::new(),
        );
        server
            .tool_names
            .insert("raw_lookup".to_string(), "lookup".to_string());
        tools.mcp_servers = vec![
            server,
            meerkat_core::mcp_config::McpServerConfig::stdio(
                "unmapped",
                "unmapped".to_string(),
                Vec::new(),
                std::collections::HashMap::new(),
            ),
        ];
        let vocabulary = profile_tool_vocabulary(&tools);
        // Known whether or not this profile mounts them.
        assert!(vocabulary[&meerkat_core::ToolVocabularySource::AgentMob].contains("mob_create"));
        assert!(
            vocabulary[&meerkat_core::ToolVocabularySource::MobOperator].contains("spawn_member")
        );
        // A declared server's exposed names, never its raw operation names.
        let declared =
            &vocabulary[&meerkat_core::ToolVocabularySource::McpServer("lookup-server".into())];
        assert!(declared.contains("lookup"));
        assert!(!declared.contains("raw_lookup"));
        // A server that maps no names declares none; deny names in no
        // vocabulary are deferred to the gate because of it.
        assert!(
            !vocabulary.contains_key(&meerkat_core::ToolVocabularySource::McpServer(
                "unmapped".into()
            ))
        );
        assert_eq!(
            deferred_mcp_servers(&tools),
            std::collections::BTreeSet::from(["unmapped".to_string()])
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_comms_name() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.comms_name.as_deref(),
            Some("test-mob/lead/lead-1"),
            "comms_name should be mob_id/profile/meerkat_id"
        );
        assert_eq!(
            config.mob_member_binding,
            Some(meerkat_core::MobMemberBinding {
                mob_id: "test-mob".to_string(),
                role: "lead".to_string(),
                member: "lead-1".to_string(),
            }),
            "producer must stamp the typed durable mob member binding"
        );
    }

    #[test]
    fn standard_mob_member_labels_are_exactly_the_owned_key_set() {
        let binding = meerkat_core::MobMemberBinding {
            mob_id: "team".to_string(),
            role: "worker".to_string(),
            member: "w-1".to_string(),
        };
        let stamped = stamp_standard_mob_member_labels(PeerMeta::default(), &binding);
        assert_eq!(
            stamped
                .labels
                .keys()
                .map(String::as_str)
                .collect::<std::collections::BTreeSet<_>>(),
            STANDARD_MOB_MEMBER_LABEL_KEYS
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            "the stamp writes exactly the owned standard key set"
        );
        for key in STANDARD_MOB_MEMBER_LABEL_KEYS {
            assert!(is_standard_mob_member_label(key));
        }
        assert!(!is_standard_mob_member_label("domain"));
        // Each key is paired with its value by its place in Core's list:
        // this is the value each key carries.
        let expected: BTreeMap<String, String> = [
            ("mob_id", "team"),
            ("role", "worker"),
            ("profile_name", "worker"),
            ("meerkat_id", "w-1"),
            ("agent_identity", "w-1"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
        assert_eq!(
            stamped.labels, expected,
            "each standard key carries its own value of the binding"
        );
    }

    /// The keys this crate stamps on a member's build are the keys Core
    /// names as a mob's to state
    /// ([`meerkat_core::STAMPED_MOB_MEMBER_LABEL_KEYS`]): a door that takes
    /// none of a mob's keys asks Core's list, so a key stamped here and not
    /// listed there would be taken at that door.
    #[test]
    fn the_stamped_keys_are_the_keys_core_names_as_a_mobs_to_state() {
        use std::collections::BTreeSet;

        assert_eq!(
            STANDARD_MOB_MEMBER_LABEL_KEYS
                .into_iter()
                .collect::<BTreeSet<_>>(),
            meerkat_core::STAMPED_MOB_MEMBER_LABEL_KEYS
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        for key in STANDARD_MOB_MEMBER_LABEL_KEYS {
            assert!(meerkat_core::is_stamped_mob_member_label_key(key), "{key}");
        }
    }

    #[tokio::test]
    async fn test_build_agent_config_peer_meta_labels() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let meta = config.peer_meta.as_ref().expect("peer_meta should be set");
        assert_eq!(
            meta.labels.get("mob_id").map(String::as_str),
            Some("test-mob")
        );
        assert_eq!(meta.labels.get("role").map(String::as_str), Some("worker"));
        assert_eq!(
            meta.labels.get("meerkat_id").map(String::as_str),
            Some("w-1")
        );
        assert_eq!(
            meta.labels.get("agent_identity").map(String::as_str),
            Some("w-1")
        );
        assert_eq!(meta.description.as_deref(), Some("Does work"));
    }

    #[tokio::test]
    async fn test_build_agent_config_realm_id() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.realm_id.as_ref().map(meerkat_core::RealmId::as_str),
            Some("mob.test-mob"),
            "realm_id should be a canonical mob realm slug"
        );
    }

    /// A `tools.mob` member built with no persisted authority, as the mob's
    /// resume pass builds a restored member, gets the default spawn scope
    /// over every profile of its mob. A host session hook sees that context
    /// on the build request and narrows it without the incarnation witness:
    /// the member then holds only the host's profiles, still bound to the
    /// incarnation it was built for.
    #[tokio::test]
    async fn a_restored_mob_member_default_spawn_scope_narrows_to_the_host_profiles() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        let default_authority = config
            .mob_tool_authority_context
            .as_ref()
            .expect("a tools.mob member gets the default authority");
        let incarnation = default_authority.mob_incarnations()["test-mob"];
        assert!(default_authority.spawn_profile_scope_contains("test-mob", incarnation, "lead"));
        assert!(default_authority.spawn_profile_scope_contains("test-mob", incarnation, "worker"));

        let narrowed = meerkat_runtime::mob_operator_authority::restrict_spawn_profiles_in_mob(
            default_authority,
            "test-mob",
            ["worker"],
        )
        .expect("the host narrows the default scope");
        assert!(narrowed.spawn_profile_scope_contains("test-mob", incarnation, "worker"));
        assert!(!narrowed.spawn_profile_scope_contains("test-mob", incarnation, "lead"));
        assert_eq!(narrowed.mob_incarnations()["test-mob"], incarnation);
        assert_eq!(
            narrowed.can_create_mobs(),
            default_authority.can_create_mobs()
        );
        assert!(!narrowed.can_manage_mob("test-mob", incarnation));
    }

    #[tokio::test]
    async fn test_build_agent_config_tool_overrides() {
        let def = sample_definition();

        // Lead profile has builtins=true, shell=true, memory=false
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(
            config.override_builtins,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_shell,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_memory,
            meerkat_core::ToolCategoryOverride::Disable
        );
        assert_eq!(
            config.override_workgraph,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_image_generation,
            meerkat_core::ToolCategoryOverride::Enable
        );
        // Lead profile declares tools.mob = true; with no persisted authority
        // the canonical resolver synthesizes a generated create-only shape and
        // override_mob is Enable (not Disable as in the pre-canonicalization
        // shadow path).
        assert_eq!(
            config.override_mob,
            meerkat_core::ToolCategoryOverride::Enable
        );
        let authority = config
            .mob_tool_authority_context
            .as_ref()
            .expect("mob profile should receive generated authority");
        // The default spawn-profile scope is bound to the incarnation the
        // build was given, and to no other.
        let incarnation = authority.mob_incarnations()["test-mob"];
        assert!(authority.spawn_profile_scope_contains("test-mob", incarnation, "lead"));
        assert!(authority.spawn_profile_scope_contains("test-mob", incarnation, "worker"));
        assert!(!authority.can_manage_mob("test-mob", incarnation));
        assert!(!authority.spawn_profile_scope_present(
            "test-mob",
            meerkat_core::service::MobIncarnationId::mint()
        ));
        // Worker profile has builtins=true, shell=false, memory=false
        let worker = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile: worker,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(
            config.override_builtins,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_shell,
            meerkat_core::ToolCategoryOverride::Disable
        );
        assert_eq!(
            config.override_memory,
            meerkat_core::ToolCategoryOverride::Disable
        );
        assert_eq!(
            config.override_workgraph,
            meerkat_core::ToolCategoryOverride::Disable
        );
        assert_eq!(
            config.override_image_generation,
            meerkat_core::ToolCategoryOverride::Disable
        );
        assert_eq!(
            config.override_mob,
            meerkat_core::ToolCategoryOverride::Disable
        );
    }

    #[tokio::test]
    async fn profile_workgraph_does_not_displace_builtin_task_tools_in_agent_build() {
        let temp = tempfile::tempdir().unwrap();
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let capture = Arc::new(CaptureClient::default());
        let mut config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        config.llm_client_override = Some(capture.clone());
        let workgraph_grant = meerkat::WorkGraphNamespaceGrant::new("mob.test-mob", "default")
            .expect("test WorkGraph grant must match the mob realm");
        config.workgraph_namespace_grant = Some(workgraph_grant.clone());
        config.workgraph_tools = Some(test_workgraph_tools(workgraph_grant));

        let factory = meerkat::AgentFactory::new(temp.path().join("sessions"))
            .builtins(false)
            .workgraph(false);
        let mut agent = factory
            .build_agent(config, &meerkat_core::Config::default())
            .await
            .expect("build agent from mob profile");
        agent
            .run("inspect tools".to_string().into())
            .await
            .expect("run agent");

        let tool_names = capture.tool_names();
        assert!(
            tool_names.iter().any(|name| name == "task_create"),
            "profile tools.builtins=true must keep builtin task tools visible; saw {tool_names:?}"
        );
        assert!(
            tool_names.iter().any(|name| name == "task_list"),
            "profile tools.builtins=true must keep builtin task list visible; saw {tool_names:?}"
        );
        assert!(
            tool_names.iter().any(|name| name == "workgraph_create"),
            "profile tools.workgraph=true must expose WorkGraph tools; saw {tool_names:?}"
        );
        assert!(
            tool_names.iter().any(|name| name == "workgraph_ready"),
            "profile tools.workgraph=true must expose WorkGraph readiness; saw {tool_names:?}"
        );
    }

    #[tokio::test]
    async fn test_inherited_tooling_opens_profile_category_caps() {
        let def = sample_definition();
        let mut profile = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap()
            .clone();
        profile.tools.mcp = vec!["narrow-mcp-source".to_string()];

        open_profile_tool_categories_for_inherited_filter(&mut profile);
        assert_eq!(
            profile.tools.mcp,
            Vec::<String>::new(),
            "inherited tooling should not keep profile-level MCP source caps"
        );

        let inherited_filter = meerkat_core::tool_scope::ToolFilter::Allow(
            ["bash".to_string(), "mob_spawn_member".to_string()]
                .into_iter()
                .collect(),
        );
        let inherited_authority =
            witnessed_filter(inherited_filter.clone(), &["bash", "mob_spawn_member"]).await;
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-inherit"),
            profile: &profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: Some(inherited_authority),
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.override_builtins,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_shell,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_memory,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_workgraph,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_image_generation,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            config.override_mob,
            meerkat_core::ToolCategoryOverride::Enable
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_routes_inherited_filter_through_canonical_visibility_state() {
        let def = sample_definition();
        let profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let inherited_filter =
            meerkat_core::tool_scope::ToolFilter::Deny(["shell".to_string()].into_iter().collect());
        let inherited_authority = witnessed_filter(inherited_filter.clone(), &["shell"]).await;
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: Some(inherited_authority.clone()),
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert!(
            !config
                .initial_metadata_entries
                .contains_key(meerkat_core::tool_scope::INHERITED_TOOL_FILTER_METADATA_KEY),
            "mob build must not write legacy inherited visibility metadata"
        );
        assert!(
            !config
                .initial_metadata_entries
                .contains_key(meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY),
            "mob build must not write canonical visibility as raw metadata"
        );
        let visibility_state = config
            .initial_tool_visibility_state
            .as_ref()
            .expect("typed visibility handoff should be present");
        assert_eq!(
            visibility_state.filter(),
            &inherited_filter,
            "inherited mob filter should flow through canonical visibility state"
        );
        assert_eq!(
            visibility_state.witnesses(),
            inherited_authority.witnesses(),
            "inherited mob filter witnesses should flow through canonical visibility state"
        );

        // Every mob spawn hands the member's build to the session service as
        // a create request, and the service rebuilds the config from it: the
        // inherited ceiling must survive that round trip, or the member runs
        // uncapped.
        let request = to_create_session_request(
            &config,
            meerkat_core::types::ContentInput::Text(String::new()),
        );
        let (event_tx, _event_rx) = tokio::sync::mpsc::channel(1);
        let rebuilt = meerkat::AgentBuildConfig::from_create_session_request(&request, event_tx);
        assert_eq!(
            rebuilt.initial_tool_visibility_state.as_ref(),
            Some(&inherited_authority),
            "the inherited ceiling survives the session create request"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_rejects_name_only_inherited_filter() {
        let authority =
            parent_composition_authority_for_tools(vec![test_visibility_tool("shell", false)])
                .await;
        let err = authority
            .authorize_inherited_tool_visibility(meerkat_core::tool_scope::ToolFilter::Allow(
                ["shell".to_string()].into_iter().collect(),
            ))
            .expect_err("name-only inherited filter should fail closed");

        assert!(
            err.to_string().contains("shell"),
            "rejection should name the missing inherited filter witness: {err}"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_operator_context_enables_mob_override() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-operator"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: injected_authority(),
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.override_mob,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert!(
            config.mob_tool_authority_context.is_some(),
            "typed injected authority should flow into the build config"
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_uses_profile_intent_for_mob_override() {
        // The profile is the canonical source of mob override intent. On resume
        // with no persisted authority injected, the resolver synthesizes a
        // generated create-only authority — equivalent to a fresh build of the
        // same profile. Old metadata cannot quietly demote the profile's
        // declared intent.
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        assert!(
            lead.tools.mob,
            "fixture must declare profile.tools.mob = true"
        );
        let session_id = SessionId::new();
        let resumed_session = resumed_session_with_metadata(session_id.clone());

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert_eq!(
            config.override_mob,
            meerkat_core::ToolCategoryOverride::Enable,
            "profile.tools.mob = true must yield Enable on resume; the canonical resolver \
             synthesizes a generated create-only authority when none is persisted"
        );
        assert!(
            config.mob_tool_authority_context.is_some(),
            "resolver must synthesize an authority context when profile says enable"
        );
        assert_eq!(
            config.system_prompt,
            SystemPromptOverride::Inherit,
            "a bare resume must not synthesize a profile-derived System message",
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_never_reauthors_resume_prompt_configuration() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let session_id = SessionId::new();
        let resumed_session = resumed_session_with_metadata(session_id.clone());
        let current_prompt = "current Meta-assembled system prompt";
        let additional_instructions = vec![
            "customizer section alpha".to_string(),
            "customizer section beta".to_string(),
        ];
        let app_context = serde_json::json!({
            "deployment": "ops",
            "member": "lead-1",
        });
        let shell_env = std::collections::HashMap::from([(
            "RESUME_SECRET".to_string(),
            "do-not-replay".to_string(),
        )]);

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: Some(app_context.clone()),
                labels: None,
                additional_instructions: Some(additional_instructions.clone()),
                shell_env: Some(shell_env),
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: Some(crate::runtime::SpawnSystemPromptOverride::Replace(
                    current_prompt.to_string(),
                )),
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert_eq!(
            config.system_prompt,
            SystemPromptOverride::Inherit,
            "resume prompt configuration must not become new ordered System input",
        );
        assert!(
            config.additional_instructions.is_none(),
            "resume prompt sections must not be replayed into the transcript",
        );
        assert_eq!(
            config.app_context,
            Some(app_context),
            "resume must preserve current non-prompt app context build metadata",
        );
        assert!(
            config.shell_env.is_none(),
            "resume must not replay process-local shell environment authority",
        );
        assert!(
            config.resume_session.is_some(),
            "the durable session remains the sole transcript authority",
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_does_not_replay_persisted_prompt_configuration() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let session_id = SessionId::new();
        let current_prompt = "current Meta-assembled system prompt";
        let mut resumed_session = resumed_session_with_metadata(session_id.clone());
        resumed_session.append_system_message(current_prompt.to_string());

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: Some(vec!["persisted section".to_string()]),
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: Some(crate::runtime::SpawnSystemPromptOverride::Replace(
                    current_prompt.to_string(),
                )),
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert_eq!(
            config.system_prompt,
            SystemPromptOverride::Inherit,
            "automatic rematerialization must not append persisted member configuration",
        );
        assert!(
            config.additional_instructions.is_none(),
            "automatic rematerialization must not replay persisted prompt sections",
        );
        assert_eq!(
            config
                .resume_session
                .as_ref()
                .expect("resumed session")
                .messages()
                .iter()
                .filter(|message| matches!(message, meerkat_core::Message::System(system) if system.content == current_prompt))
                .count(),
            1,
            "the durable transcript remains the sole prompt authority",
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_prefers_explicit_current_schedule_and_workgraph() {
        let def = sample_definition();
        let mut lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap()
            .clone();
        lead.tools.workgraph = false;
        lead.tools.schedule = false;
        let session_id = SessionId::new();
        let resumed_session = resumed_session_with_metadata(session_id.clone());

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: &lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert_eq!(
            config.override_schedule,
            meerkat_core::ToolCategoryOverride::Disable,
            "an explicit current schedule setting must override creation-time metadata"
        );
        assert_eq!(
            config.override_workgraph,
            meerkat_core::ToolCategoryOverride::Disable,
            "an explicit current WorkGraph setting must override creation-time metadata"
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_merges_inherited_filter_into_existing_visibility_state()
     {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let session_id = SessionId::new();
        let resumed_session = resumed_session_with_metadata(session_id.clone());
        let inherited_filter = meerkat_core::tool_scope::ToolFilter::Deny(
            ["parent_shell".to_string()].into_iter().collect(),
        );
        let inherited_authority =
            witnessed_filter(inherited_filter.clone(), &["parent_shell"]).await;
        let original_state = SessionToolVisibilityState {
            inherited_base_filter: meerkat_core::tool_scope::ToolFilter::Deny(
                ["old_parent".to_string()].into_iter().collect(),
            ),
            active_filter: meerkat_core::tool_scope::ToolFilter::Deny(
                ["active_secret".to_string()].into_iter().collect(),
            ),
            staged_filter: meerkat_core::tool_scope::ToolFilter::Allow(
                ["staged_visible".to_string()].into_iter().collect(),
            ),
            active_requested_deferred_names: BTreeSet::from(["deferred_active".into()]),
            staged_requested_deferred_names: BTreeSet::from(["deferred_staged".into()]),
            active_revision: 7,
            staged_revision: 9,
            requested_witnesses: [(
                "deferred_active".into(),
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: Some(meerkat_core::ToolProvenance {
                        kind: meerkat_core::ToolSourceKind::Callback,
                        source_id: "deferred_active".into(),
                        artifact: None,
                    }),
                },
            )]
            .into_iter()
            .collect(),
            filter_witnesses: [(
                "active_secret".into(),
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: Some(meerkat_core::ToolProvenance {
                        kind: meerkat_core::ToolSourceKind::Callback,
                        source_id: "active_secret".into(),
                        artifact: None,
                    }),
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let resumed_session =
            session_with_visibility_state_for_test(resumed_session, original_state.clone());

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: Some(inherited_authority.clone()),
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert!(
            !config
                .initial_metadata_entries
                .contains_key(meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY),
            "resumed inherited visibility must not use raw metadata handoff"
        );
        let inherited_visibility_state = config
            .initial_tool_visibility_state
            .as_ref()
            .expect("resumed inherited visibility handoff should be present");
        assert_eq!(inherited_visibility_state.filter(), &inherited_filter);
        assert_eq!(
            inherited_visibility_state.witnesses(),
            inherited_authority.witnesses()
        );
        let visibility_state = config
            .resume_session
            .as_ref()
            .expect("resume session")
            .try_tool_visibility_state()
            .expect("parse visibility")
            .expect("visibility state");
        assert_eq!(
            visibility_state.inherited_base_filter,
            original_state.inherited_base_filter
        );
        assert_eq!(visibility_state.active_filter, original_state.active_filter);
        assert_eq!(visibility_state.staged_filter, original_state.staged_filter);
        assert_eq!(
            visibility_state.active_requested_deferred_names,
            original_state.active_requested_deferred_names
        );
        assert_eq!(
            visibility_state.staged_requested_deferred_names,
            original_state.staged_requested_deferred_names
        );
        assert_eq!(
            visibility_state.active_revision,
            original_state.active_revision
        );
        assert_eq!(
            visibility_state.staged_revision,
            original_state.staged_revision
        );
        assert_eq!(
            visibility_state.requested_witnesses,
            original_state.requested_witnesses
        );
        assert_eq!(
            visibility_state.filter_witnesses,
            original_state.filter_witnesses
        );
    }

    #[tokio::test]
    async fn test_build_resumed_agent_config_rejects_malformed_visibility_state_before_merge() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let session_id = SessionId::new();
        let resumed_session = resumed_session_with_metadata(session_id.clone());
        let mut raw_session =
            serde_json::to_value(&resumed_session).expect("session should serialize");
        raw_session["metadata"][meerkat_core::SESSION_TOOL_VISIBILITY_STATE_KEY] =
            serde_json::json!("not-a-visibility-state");
        let resumed_session: Session =
            serde_json::from_value(raw_session).expect("raw malformed session fixture");
        let inherited_authority = witnessed_filter(
            meerkat_core::tool_scope::ToolFilter::Deny(
                ["parent_shell".to_string()].into_iter().collect(),
            ),
            &["parent_shell"],
        )
        .await;

        let err = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: Some(inherited_authority),
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect_err("malformed canonical visibility must fail closed");

        assert!(
            err.to_string()
                .contains("invalid canonical tool visibility state"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_fails_when_comms_disabled() {
        let mut def = sample_definition();
        def.profiles
            .get_mut(&ProfileName::from("worker"))
            .expect("worker profile")
            .as_inline_mut()
            .unwrap()
            .tools
            .comms = false;
        let worker = def
            .profiles
            .get(&ProfileName::from("worker"))
            .expect("worker profile")
            .as_inline()
            .unwrap();

        let result = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile: worker,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await;
        let message = match result {
            Err(MobError::WiringError(message)) => message,
            Err(other) => panic!("tools.comms=false must be a WiringError, got {other:?}"),
            Ok(_) => panic!("tools.comms=false must be rejected at build_agent_config"),
        };
        // The rejection keeps its historical prefix and now carries the remedy:
        // the default is false, so omitting the key is the same as disabling
        // it; the fix is `comms = true`; peer messaging is prevented with
        // `read_only` or a per-spawn `tool_access_policy` deny list, never by
        // disabling comms.
        for needle in [
            "profile 'worker' has tools.comms=false; mob meerkats require comms=true",
            "The default is false, so a profile that omits the key counts as false",
            "set `comms = true` under `[profiles.worker.tools]`",
            "keep comms on and use `read_only = true`",
            "per-spawn `tool_access_policy` deny list",
        ] {
            assert!(
                message.contains(needle),
                "wiring error must carry the remedy {needle:?}: {message}"
            );
        }
    }

    #[tokio::test]
    async fn test_build_agent_config_system_prompt_includes_skills() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let prompt = config
            .system_prompt
            .as_set_prompt()
            .expect("system_prompt set");
        assert!(
            prompt.contains("You are the team lead."),
            "prompt should contain resolved inline skill"
        );
        // Mob comms instructions are delivered via preload_skills (embedded
        // skill), not baked into system_prompt — verified in the separate
        // test_build_agent_config_preloads_mob_communication_skill test.
    }

    #[tokio::test]
    async fn test_build_agent_config_system_prompt_replace_keeps_mob_skill_preload() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: Some(crate::SpawnSystemPromptOverride::Replace(
                "Replacement prompt".to_string(),
            )),
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.system_prompt.as_set_prompt(),
            Some("Replacement prompt"),
            "typed Replace must bypass profile prompt assembly"
        );
        assert!(
            config.preload_skills.as_ref().is_some_and(|skills| skills
                .iter()
                .any(|skill| skill.to_string().contains("mob-communication"))),
            "prompt replacement must not remove required mob runtime skill wiring"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_preloads_mob_communication_skill() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let preload = config
            .preload_skills
            .as_ref()
            .expect("preload_skills should be set");
        assert!(
            preload
                .iter()
                .any(|id| id.skill_name.as_str() == "mob-communication"),
            "preload_skills should include mob-communication"
        );
        assert!(
            preload
                .iter()
                .any(|id| id.skill_name.as_str() == "workgraph-workflow"),
            "WorkGraph-capable profiles should preload WorkGraph operating rules"
        );
    }

    fn preloaded_skill_names(config: &AgentBuildConfig) -> Vec<String> {
        config
            .preload_skills
            .as_ref()
            .expect("preload_skills should be set")
            .iter()
            .map(|key| key.skill_name.as_str().to_string())
            .collect()
    }

    /// The skills preloaded for a member of `profile` (role "lead") spawned
    /// with `launch` as its tool access policy.
    async fn preloads_for(
        profile: &Profile,
        launch: Option<meerkat_core::ops::ToolAccessPolicy>,
    ) -> Vec<String> {
        let def = sample_definition();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: launch,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        preloaded_skill_names(&config)
    }

    fn family_names(family: &str) -> Vec<String> {
        meerkat::tool_family_switch_names(family)
            .expect("a built-in tool family")
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    fn lead_profile_with(workgraph: bool, builtins: bool, deny: Vec<String>) -> Profile {
        let def = sample_definition();
        let mut profile = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap()
            .clone();
        profile.tools.workgraph = workgraph;
        profile.tools.builtins = builtins;
        profile.tools.deny = deny;
        profile
    }

    /// R5: a member whose built-in tools are on but whose every task tool is
    /// denied by name holds no task tool: it is given no task workflow text.
    #[tokio::test]
    async fn test_every_task_tool_denied_preloads_no_task_workflow() {
        let profile = lead_profile_with(false, true, family_names("tasks"));
        assert_eq!(
            preloads_for(&profile, None).await,
            vec!["mob-communication-core".to_string()],
        );
    }

    /// R6: a member whose WorkGraph switch is on but whose every WorkGraph
    /// tool is denied, by its profile or by its spawn's policy, holds no
    /// WorkGraph tool: the core text, and no WorkGraph workflow text.
    #[tokio::test]
    async fn test_every_workgraph_tool_denied_preloads_the_core_text() {
        let denied_by_profile = lead_profile_with(true, false, family_names("workgraph"));
        assert_eq!(
            preloads_for(&denied_by_profile, None).await,
            vec!["mob-communication-core".to_string()],
            "denied by the profile"
        );

        let open = lead_profile_with(true, false, Vec::new());
        let deny_launch = meerkat_core::ops::ToolAccessPolicy::DenyList(
            family_names("workgraph")
                .into_iter()
                .map(meerkat_core::ToolName::new)
                .collect(),
        );
        assert_eq!(
            preloads_for(&open, Some(deny_launch)).await,
            vec!["mob-communication-core".to_string()],
            "denied by the spawn's deny list"
        );

        let allow_launch = meerkat_core::ops::ToolAccessPolicy::AllowList(
            family_names("comms")
                .into_iter()
                .map(meerkat_core::ToolName::new)
                .collect(),
        );
        assert_eq!(
            preloads_for(&open, Some(allow_launch)).await,
            vec!["mob-communication-core".to_string()],
            "left out of the spawn's allow list"
        );

        let with_task_tools = lead_profile_with(true, true, family_names("workgraph"));
        assert_eq!(
            preloads_for(&with_task_tools, None).await,
            vec![
                "mob-communication-core".to_string(),
                "task-workflow".to_string()
            ],
            "WorkGraph denied, task tools held"
        );
    }

    /// A read-only member counts as a holder: read-only intent is decided per
    /// call on each dispatcher's declaration, so a member whose WorkGraph
    /// switch is on and whose profile is read-only is given the WorkGraph
    /// texts. Of the WorkGraph calls it may make those that only read, which
    /// the WorkGraph tools declare read-only; a call that writes is refused
    /// (the row after the next).
    #[tokio::test]
    async fn test_a_read_only_member_is_given_the_workgraph_texts() {
        let mut profile = lead_profile_with(true, false, Vec::new());
        profile.tools.read_only = true;
        assert_eq!(
            preloads_for(&profile, None).await,
            vec![
                "mob-communication".to_string(),
                "workgraph-workflow".to_string()
            ],
        );
    }

    /// The launch form of the row above: a member whose WorkGraph switch is
    /// on and whose spawn carries a read-only tool access policy is given the
    /// WorkGraph texts too.
    #[tokio::test]
    async fn test_a_read_only_launch_policy_member_is_given_the_workgraph_texts() {
        let profile = lead_profile_with(true, false, Vec::new());
        assert_eq!(
            preloads_for(
                &profile,
                Some(meerkat_core::ops::ToolAccessPolicy::ReadOnly)
            )
            .await,
            vec![
                "mob-communication".to_string(),
                "workgraph-workflow".to_string()
            ],
        );
    }

    /// What a read-only policy admits of the WorkGraph tools, by a run: a
    /// call that only reads is taken, because the WorkGraph tools declare it
    /// read-only, and a call that writes is refused with the access refusal
    /// and writes nothing; without the policy the same write is taken.
    #[tokio::test]
    async fn test_a_read_only_policy_admits_a_workgraph_read_and_refuses_a_write() {
        let grant = meerkat::WorkGraphNamespaceGrant::new("mob.test-mob", "default")
            .expect("test WorkGraph grant must match the mob realm");
        let tools = test_workgraph_tools(grant);
        let no_arguments =
            serde_json::value::RawValue::from_string("{}".to_string()).expect("empty arguments");
        let a_title = serde_json::value::RawValue::from_string(
            r#"{"title":"an item a read-only member asks for"}"#.to_string(),
        )
        .expect("create arguments");
        let read = || meerkat_core::ToolCallView {
            id: "call-read",
            name: "workgraph_list",
            args: &no_arguments,
        };
        let write = || meerkat_core::ToolCallView {
            id: "call-write",
            name: "workgraph_create",
            args: &a_title,
        };
        let gated = meerkat_core::ExecutionPolicyGatedDispatcher::new(
            Arc::clone(&tools),
            meerkat_core::ToolExecutionPolicy::resolve(
                meerkat_core::ops::ToolAccessPolicy::ReadOnly,
            )
            .expect("read-only resolves"),
        );
        // How many items the read under the policy lists. The call names
        // no `answer`, as a model's does, and a member's tools then answer a
        // list as `rows`, one short row for each item.
        let listed = || async {
            let answer = meerkat_core::AgentToolDispatcher::dispatch(&gated, read())
                .await
                .expect("a read-only policy admits the WorkGraph read");
            assert!(
                !answer.result.is_error,
                "the read under the policy answers without a tool error: {answer:?}"
            );
            serde_json::from_str::<serde_json::Value>(&answer.result.text_content())
                .expect("the list answers JSON")["rows"]
                .as_array()
                .map(Vec::len)
        };
        assert_eq!(listed().await, Some(0), "nothing is listed yet");

        let refused = meerkat_core::AgentToolDispatcher::dispatch(&gated, write())
            .await
            .expect_err("a read-only policy refuses the WorkGraph write");
        assert_eq!(
            refused,
            meerkat_core::ToolError::access_denied("workgraph_create")
        );
        assert_eq!(listed().await, Some(0), "the refused write wrote nothing");

        let taken = tools
            .dispatch(write())
            .await
            .expect("without a policy the write is taken");
        assert!(
            !taken.result.is_error,
            "without a policy the write answers without a tool error: {taken:?}"
        );
        assert_eq!(
            listed().await,
            Some(1),
            "the write without the policy is listed"
        );
    }

    /// R7: an inherited tool filter is read too: an inherited allow list
    /// without a WorkGraph name gives the core text; with one WorkGraph name
    /// the full text and the WorkGraph workflow.
    #[tokio::test]
    async fn test_an_inherited_filter_decides_what_a_member_holds() {
        let def = sample_definition();
        // A spawn that inherits its parent's tools opens every category
        // first; the inherited filter then decides alone.
        let mut profile = lead_profile_with(true, true, Vec::new());
        open_profile_tool_categories_for_inherited_filter(&mut profile);
        let workgraph = family_names("workgraph");
        let kept = workgraph.first().expect("a WorkGraph tool").clone();
        let task_tool = family_names("tasks").first().expect("a task tool").clone();
        let comms = family_names("comms");
        let comms_tool = comms.first().expect("a comms tool").clone();
        for (allowed, expected) in [
            (
                vec![comms_tool.clone()],
                vec!["mob-communication-core".to_string()],
            ),
            (
                vec![comms_tool.clone(), kept.clone()],
                vec![
                    "mob-communication".to_string(),
                    "workgraph-workflow".to_string(),
                ],
            ),
            (
                vec![comms_tool.clone(), task_tool.clone()],
                vec![
                    "mob-communication-core".to_string(),
                    "task-workflow".to_string(),
                ],
            ),
        ] {
            let names: Vec<&str> = allowed.iter().map(String::as_str).collect();
            let inherited = witnessed_filter(
                meerkat_core::tool_scope::ToolFilter::Allow(allowed.iter().cloned().collect()),
                &names,
            )
            .await;
            let config = build_agent_config(BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: &profile,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: Some(inherited),
                system_prompt_override: None,
            })
            .await
            .expect("build_agent_config");
            assert_eq!(
                preloaded_skill_names(&config),
                expected,
                "an inherited allow list of {allowed:?}"
            );
        }
    }

    /// Controls: a member that still holds one tool of the family keeps the
    /// texts it is given today.
    #[tokio::test]
    async fn test_a_member_holding_one_tool_of_the_family_keeps_its_texts() {
        let mut workgraph = family_names("workgraph");
        let kept = workgraph.pop().expect("a WorkGraph tool");
        let profile = lead_profile_with(true, true, workgraph);
        assert_eq!(
            preloads_for(&profile, None).await,
            vec![
                "mob-communication".to_string(),
                "workgraph-workflow".to_string()
            ],
            "holding {kept}"
        );

        let mut tasks = family_names("tasks");
        let kept = tasks.pop().expect("a task tool");
        let profile = lead_profile_with(false, true, tasks);
        assert_eq!(
            preloads_for(&profile, None).await,
            vec![
                "mob-communication-core".to_string(),
                "task-workflow".to_string()
            ],
            "holding {kept}"
        );

        let profile = lead_profile_with(true, true, vec!["task_create".to_string()]);
        assert_eq!(
            preloads_for(&profile, None).await,
            vec![
                "mob-communication".to_string(),
                "workgraph-workflow".to_string()
            ],
            "a deny outside the family changes nothing"
        );
    }

    /// R1: a member without WorkGraph tools is given the mob communication
    /// text without its WorkGraph passages, and not the full text.
    #[tokio::test]
    async fn test_build_agent_config_without_workgraph_preloads_mob_communication_core() {
        let def = sample_definition();
        for profile_name in ["lead", "worker"] {
            let mut profile = def.profiles[&ProfileName::from(profile_name)]
                .as_inline()
                .unwrap()
                .clone();
            profile.tools.workgraph = false;
            for builtins in [false, true] {
                profile.tools.builtins = builtins;
                let config = build_agent_config(BuildAgentConfigParams {
                    mob_id: &def.id,
                    profile_name: &ProfileName::from(profile_name),
                    agent_identity: &AgentIdentity::from("member-1"),
                    profile: &profile,
                    definition: &def,
                    realm_profile_store: None,
                    external_tools: None,
                    compaction_curator_override: None,
                    context: None,
                    labels: None,
                    additional_instructions: None,
                    shell_env: None,
                    mob_tool_authority_context: None,
                    mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                    tool_access_policy: None,
                    inherited_tool_filter: None,
                    system_prompt_override: None,
                })
                .await
                .expect("build_agent_config");

                let names = preloaded_skill_names(&config);
                assert_eq!(
                    names.first().map(String::as_str),
                    Some("mob-communication-core"),
                    "{profile_name} (builtins {builtins}) without WorkGraph must be \
                     given the core mob communication text first: {names:?}"
                );
                assert!(
                    !names.iter().any(|name| name == "mob-communication"),
                    "{profile_name} (builtins {builtins}) without WorkGraph must not be \
                     given the WorkGraph-naming mob communication text: {names:?}"
                );
            }
        }
    }

    /// R2: a member with WorkGraph tools is given exactly the skill keys it
    /// was given before the core text existed (the full text's file is not
    /// changed, so its rendered section is byte-equal).
    #[tokio::test]
    async fn test_build_agent_config_with_workgraph_keeps_the_full_mob_communication_text() {
        let def = sample_definition();
        let mut lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap()
            .clone();
        lead.tools.workgraph = true;
        for builtins in [false, true] {
            lead.tools.builtins = builtins;
            let config = build_agent_config(BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: &lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            })
            .await
            .expect("build_agent_config");

            assert_eq!(
                preloaded_skill_names(&config),
                vec![
                    "mob-communication".to_string(),
                    "workgraph-workflow".to_string()
                ],
                "a WorkGraph member's preloaded skills must be unchanged (builtins {builtins})"
            );
        }
    }

    /// R3: a resumed member keeps the skill keys it was built with: a member
    /// built before the core text existed keeps the full text's key.
    #[tokio::test]
    async fn test_build_resumed_agent_config_keeps_the_recorded_mob_communication_key() {
        let def = sample_definition();
        let mut lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap()
            .clone();
        lead.tools.workgraph = false;
        let session_id = SessionId::new();
        let mut resumed_session = resumed_session_with_metadata(session_id.clone());
        let mut metadata = resumed_session
            .session_metadata()
            .expect("fixture session metadata");
        let recorded = vec![
            builtin_skill_key("mob-communication"),
            builtin_skill_key("task-workflow"),
        ];
        metadata.tooling.active_skills = Some(recorded.clone());
        resumed_session
            .set_session_metadata(metadata)
            .expect("session metadata");

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &ProfileName::from("lead"),
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: &lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: None,
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        assert_eq!(
            config.preload_skills,
            Some(recorded),
            "a resumed member keeps the skill keys recorded at its build"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_preloads_task_workflow_when_workgraph_absent() {
        let def = sample_definition();
        let worker = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile: worker,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let preload = config
            .preload_skills
            .as_ref()
            .expect("preload_skills should be set");
        assert!(
            preload
                .iter()
                .any(|id| id.skill_name.as_str() == "task-workflow"),
            "builtin-only task-capable profiles should preload local task operating rules"
        );
        assert!(
            !preload
                .iter()
                .any(|id| id.skill_name.as_str() == "workgraph-workflow"),
            "profiles without WorkGraph should not preload WorkGraph operating rules"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_does_not_rely_on_silent_comms_intents_for_mob_lifecycle() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert!(
            config.silent_comms_intents.is_empty(),
            "mob lifecycle routing should no longer depend on silent_comms_intents"
        );
        assert_eq!(config.max_inline_peer_notifications, None);
    }

    #[tokio::test]
    async fn test_build_agent_config_propagates_max_inline_peer_notifications() {
        let mut def = sample_definition();
        let lead_key = ProfileName::from("lead");
        def.profiles
            .get_mut(&lead_key)
            .expect("lead profile")
            .as_inline_mut()
            .unwrap()
            .max_inline_peer_notifications = Some(15);
        let lead = def.profiles[&lead_key].as_inline().unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &lead_key,
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(config.max_inline_peer_notifications, Some(15));
    }

    #[tokio::test]
    async fn test_build_agent_config_model() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(config.model, "claude-opus-4-8");
    }

    #[tokio::test]
    async fn test_to_create_session_request() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let mut labels = BTreeMap::new();
        labels.insert("faction".to_string(), "north".to_string());
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: Some(labels),
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let req = to_create_session_request(&config, "Hello mob".to_string().into());
        assert_eq!(req.model, "claude-opus-4-8");
        assert_eq!(req.prompt.text_content(), "Hello mob");
        assert!(req.system_prompt.is_explicit());
        assert_eq!(
            req.initial_turn,
            meerkat_core::service::InitialTurnPolicy::Defer
        );
        assert_eq!(req.deferred_prompt_policy, DeferredPromptPolicy::Discard);
        {
            let labels = req.labels.as_ref().expect("request labels");
            assert_eq!(labels.get("mob_id").map(String::as_str), Some("test-mob"));
            assert_eq!(labels.get("role").map(String::as_str), Some("lead"));
            assert_eq!(labels.get("meerkat_id").map(String::as_str), Some("lead-1"));
            assert_eq!(
                labels.get("agent_identity").map(String::as_str),
                Some("lead-1")
            );
            assert_eq!(labels.get("faction").map(String::as_str), Some("north"));
        }

        let build = req.build.expect("build options should be set");
        assert_eq!(build.comms_name.as_deref(), Some("test-mob/lead/lead-1"));
        assert!(build.peer_meta.is_some());
        assert_eq!(
            build.realm_id.as_ref().map(meerkat_core::RealmId::as_str),
            Some("mob.test-mob")
        );
        assert_eq!(
            build.mob_member_binding,
            Some(meerkat_core::MobMemberBinding {
                mob_id: "test-mob".to_string(),
                role: "lead".to_string(),
                member: "lead-1".to_string(),
            }),
            "typed durable member binding must flow into SessionBuildOptions"
        );
        assert_eq!(
            build.override_builtins,
            meerkat_core::ToolCategoryOverride::Enable
        );
        assert_eq!(
            build.override_shell,
            meerkat_core::ToolCategoryOverride::Enable
        );
    }

    #[tokio::test]
    async fn test_to_create_session_request_worker() {
        let def = sample_definition();
        let worker = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile: worker,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let req = to_create_session_request(&config, "Start working".to_string().into());
        assert_eq!(req.model, "claude-sonnet-4-5");
        assert_eq!(req.deferred_prompt_policy, DeferredPromptPolicy::Discard);
        let build = req.build.expect("build options");
        assert_eq!(
            build.override_shell,
            meerkat_core::ToolCategoryOverride::Disable
        );
    }

    #[tokio::test]
    async fn test_to_create_session_request_uses_current_resumed_labels() {
        let def = sample_definition();
        let lead_key = ProfileName::from("lead");
        let lead = def.profiles[&lead_key].as_inline().unwrap();
        let session_id = SessionId::new();
        let mut current_labels = BTreeMap::new();
        current_labels.insert("display_name".to_string(), "Current".to_string());
        current_labels.insert("fixture".to_string(), "current".to_string());
        let mut resumed_session = resumed_session_with_metadata(session_id.clone());
        let mut persisted_meta = resumed_session
            .session_metadata()
            .expect("session metadata");
        persisted_meta.peer_meta = Some(
            PeerMeta::default()
                .with_label("mob_id", "test-mob")
                .with_label("role", "lead")
                .with_label("meerkat_id", "lead-1")
                .with_label("display_name", "Previous")
                .with_label("fixture", "stale"),
        );
        resumed_session
            .set_session_metadata(persisted_meta)
            .expect("session metadata");

        let config = build_resumed_agent_config(BuildResumedAgentConfigParams {
            base: BuildAgentConfigParams {
                mob_id: &def.id,
                profile_name: &lead_key,
                agent_identity: &AgentIdentity::from("lead-1"),
                profile: lead,
                definition: &def,
                realm_profile_store: None,
                external_tools: None,
                compaction_curator_override: None,
                context: None,
                labels: Some(current_labels),
                additional_instructions: None,
                shell_env: None,
                mob_tool_authority_context: None,
                mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
                tool_access_policy: None,
                inherited_tool_filter: None,
                system_prompt_override: None,
            },
            expected_session_id: &session_id,
            resume_from_role: None,
            resumed_session,
        })
        .await
        .expect("build_resumed_agent_config");

        let req = to_create_session_request(&config, "Resume mob".to_string().into());
        let labels = req.labels.as_ref().expect("request labels");
        assert_eq!(labels.get("mob_id").map(String::as_str), Some("test-mob"));
        assert_eq!(labels.get("role").map(String::as_str), Some("lead"));
        assert_eq!(labels.get("meerkat_id").map(String::as_str), Some("lead-1"));
        assert_eq!(
            labels.get("agent_identity").map(String::as_str),
            Some("lead-1")
        );
        assert_eq!(
            labels.get("display_name").map(String::as_str),
            Some("Current")
        );
        assert_eq!(labels.get("fixture").map(String::as_str), Some("current"));
    }

    #[tokio::test]
    async fn test_build_agent_config_resolves_path_skills() {
        let mut def = sample_definition();
        let tempdir = tempfile::tempdir().expect("tempdir");
        let skill_path = tempdir.path().join("leader.md");
        fs::write(&skill_path, "Path skill content for leader.").expect("write path skill");

        def.skills.insert(
            "path-skill".into(),
            SkillSource::Path {
                path: skill_path.display().to_string(),
            },
        );
        def.profiles
            .get_mut(&ProfileName::from("lead"))
            .expect("lead profile")
            .as_inline_mut()
            .unwrap()
            .skills
            .push("path-skill".into());
        let lead = def
            .profiles
            .get(&ProfileName::from("lead"))
            .expect("lead profile")
            .as_inline()
            .unwrap();

        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config should resolve path skill");

        let prompt = config.system_prompt.as_set_prompt().expect("system prompt");
        assert!(prompt.contains("Path skill content for leader."));
        assert!(!prompt.contains("[skill from:"));
    }

    #[tokio::test]
    async fn test_build_agent_config_fails_for_missing_path_skill() {
        let mut def = sample_definition();
        let missing_path = std::env::temp_dir()
            .join("meerkat-mob-missing-skill.md")
            .display()
            .to_string();
        def.skills.insert(
            "missing-path-skill".into(),
            SkillSource::Path {
                path: missing_path.clone(),
            },
        );
        def.profiles
            .get_mut(&ProfileName::from("lead"))
            .expect("lead profile")
            .as_inline_mut()
            .unwrap()
            .skills = vec!["missing-path-skill".into()];
        let lead = def
            .profiles
            .get(&ProfileName::from("lead"))
            .expect("lead profile")
            .as_inline()
            .unwrap();

        let err = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect_err("missing path skill should fail");

        match err {
            MobError::Internal(message) => {
                assert!(message.contains("failed to read skill file"));
                assert!(message.contains(&missing_path));
            }
            other => panic!("expected MobError::Internal, got: {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_build_agent_config_passes_app_context() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let ctx = serde_json::json!({"key": "val"});
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: Some(ctx.clone()),
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.app_context,
            Some(ctx),
            "app_context should be passed through to AgentBuildConfig"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_none_context() {
        let def = sample_definition();
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.app_context, None,
            "app_context should be None when no context is provided"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_passes_provider_params() {
        let mut def = sample_definition();
        let lead_key = ProfileName::from("lead");
        def.profiles
            .get_mut(&lead_key)
            .expect("lead profile")
            .as_inline_mut()
            .unwrap()
            .provider_params = Some(
            meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                provider_tag: Some(meerkat_core::lifecycle::run_primitive::ProviderTag::Gemini(
                    meerkat_core::lifecycle::run_primitive::GeminiProviderTag {
                        thinking_budget: Some(4096),
                        top_k: Some(40),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            },
        );

        let lead = def.profiles[&lead_key].as_inline().unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &lead_key,
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(
            config.provider_params,
            Some(
                meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                    provider_tag: Some(
                        meerkat_core::lifecycle::run_primitive::ProviderTag::Gemini(
                            meerkat_core::lifecycle::run_primitive::GeminiProviderTag {
                                thinking_budget: Some(4096),
                                top_k: Some(40),
                                ..Default::default()
                            },
                        )
                    ),
                    ..Default::default()
                }
            ),
            "provider_params should be passed through to AgentBuildConfig"
        );

        let req = to_create_session_request(&config, "hello".to_string().into());
        let build = req.build.expect("build options should be set");
        assert_eq!(
            build.provider_params,
            Some(
                meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
                    provider_tag: Some(
                        meerkat_core::lifecycle::run_primitive::ProviderTag::Gemini(
                            meerkat_core::lifecycle::run_primitive::GeminiProviderTag {
                                thinking_budget: Some(4096),
                                top_k: Some(40),
                                ..Default::default()
                            },
                        )
                    ),
                    ..Default::default()
                }
            ),
            "provider_params should survive into SessionBuildOptions"
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_maps_profile_provider_and_definition_models() {
        let mut def = sample_definition();
        def.runtime.model_fallback = Some(meerkat_core::config::ModelFallbackConfig {
            enabled: Some(true),
            chain: vec![meerkat_core::config::ModelFallbackTarget {
                model: "backup".into(),
                provider: None,
                auth_binding: None,
            }],
            ..Default::default()
        });
        def.models.insert(
            "claude-internal-preview".to_string(),
            meerkat_core::config::CustomModelConfig {
                provider: meerkat_core::Provider::Anthropic,
                display_name: None,
                context_window: Some(500_000),
                max_input_tokens: None,
                max_output_tokens: None,
                vision: None,
                web_search: None,
                call_timeout_secs: None,
            },
        );
        def.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let lead_key = ProfileName::from("lead");
        {
            let lead = def
                .profiles
                .get_mut(&lead_key)
                .expect("lead profile")
                .as_inline_mut()
                .unwrap();
            lead.model = "claude-internal-preview".to_string();
            lead.provider = Some(meerkat_core::Provider::Anthropic);
            lead.self_hosted_server_id = None;
            lead.image_generation_provider = Some(meerkat_core::Provider::Gemini);
            lead.auto_compact_threshold = std::num::NonZeroU64::new(60_000);
            lead.model_fallback = Some(meerkat_core::config::ModelFallbackConfig {
                enabled: Some(false),
                ..Default::default()
            });
            lead.resume_overrides = vec![
                crate::profile::ResumeOverrideField::Model,
                crate::profile::ResumeOverrideField::Provider,
            ];
        }

        let lead = def.profiles[&lead_key].as_inline().unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &lead_key,
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        assert_eq!(config.provider, Some(meerkat_core::Provider::Anthropic));
        assert_eq!(config.model_fallback.as_ref().unwrap().enabled, Some(false));
        assert_eq!(
            config
                .custom_models
                .get("claude-internal-preview")
                .map(|model| model.provider),
            Some(meerkat_core::Provider::Anthropic),
            "definition [models.<id>] entries must ride the build config"
        );
        assert_eq!(
            config.image_generation_provider,
            Some(meerkat_core::Provider::Gemini),
            "profile-level image_generation_provider wins over the mob-level default"
        );
        assert_eq!(
            config.auto_compact_threshold_override,
            std::num::NonZeroU64::new(60_000)
        );
        assert!(config.resume_override_mask.model);
        assert!(config.resume_override_mask.provider);
        assert!(!config.resume_override_mask.provider_params);

        // The seam survives into SessionBuildOptions (deferred materialization).
        let req = to_create_session_request(&config, "hello".to_string().into());
        let build = req.build.expect("build options should be set");
        assert_eq!(build.model_fallback, config.model_fallback);
        let mut rebuilt = meerkat::AgentBuildConfig::new("roundtrip");
        rebuilt.apply_session_build_options(&build);
        assert_eq!(rebuilt.model_fallback, config.model_fallback);
        assert_eq!(build.provider, Some(meerkat_core::Provider::Anthropic));
        assert!(build.custom_models.contains_key("claude-internal-preview"));
        assert_eq!(
            build.image_generation_provider,
            Some(meerkat_core::Provider::Gemini)
        );
        assert_eq!(
            build.auto_compact_threshold_override,
            std::num::NonZeroU64::new(60_000)
        );
        assert!(build.resume_override_mask.model);
    }

    #[tokio::test]
    async fn test_build_agent_config_uses_mob_level_image_provider_default() {
        let mut def = sample_definition();
        def.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        def.runtime.model_fallback = Some(meerkat_core::config::ModelFallbackConfig {
            enabled: Some(false),
            ..Default::default()
        });
        let lead = def.profiles[&ProfileName::from("lead")]
            .as_inline()
            .unwrap();
        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("lead"),
            agent_identity: &AgentIdentity::from("lead-1"),
            profile: lead,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: None,
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");
        assert_eq!(config.model_fallback, def.runtime.model_fallback);
        assert_eq!(
            config.image_generation_provider,
            Some(meerkat_core::Provider::OpenAI),
            "mob-level image_generation_provider applies when the profile is silent"
        );
    }

    #[test]
    fn test_resumed_metadata_respects_profile_resume_overrides() {
        // Profile says model+provider win on resume; metadata carries stale
        // identity. Masked fields keep profile truth, unmasked fields restore
        // durable truth.
        let mut config = AgentBuildConfig::new("claude-opus-4-8");
        config.provider = Some(meerkat_core::Provider::Anthropic);
        config.comms_name = Some("mob.m/lead/lead-1".to_string());
        let fresh_params = meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
            temperature: Some(0.1),
            ..Default::default()
        };
        let stale_params = meerkat_core::lifecycle::run_primitive::ProviderParamsOverride {
            temperature: Some(0.9),
            ..Default::default()
        };
        config.provider_params = Some(fresh_params);
        config.resume_override_mask.model = true;
        config.resume_override_mask.provider = true;
        config.override_builtins = meerkat_core::ToolCategoryOverride::Enable;
        config.override_shell = meerkat_core::ToolCategoryOverride::Disable;
        config.override_memory = meerkat_core::ToolCategoryOverride::Enable;
        config.override_schedule = meerkat_core::ToolCategoryOverride::Enable;
        config.override_workgraph = meerkat_core::ToolCategoryOverride::Enable;
        config.override_image_generation = meerkat_core::ToolCategoryOverride::Enable;
        config.override_mob = meerkat_core::ToolCategoryOverride::Enable;

        // The OpenAI binding the durable session resolved through.
        let durable_auth_binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::global(),
            binding: meerkat_core::BindingId::parse("openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let mut metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.4".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: Some(stale_params.clone()),
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some("mob.m/lead/lead-1".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: Some(durable_auth_binding.clone()),
            mob_member_binding: None,
        };
        metadata.tooling.builtins = meerkat_core::ToolCategoryOverride::Disable;
        metadata.tooling.shell = meerkat_core::ToolCategoryOverride::Enable;
        metadata.tooling.memory = meerkat_core::ToolCategoryOverride::Disable;
        metadata.tooling.schedule = meerkat_core::ToolCategoryOverride::Disable;
        metadata.tooling.workgraph = meerkat_core::ToolCategoryOverride::Disable;
        metadata.tooling.image_generation = meerkat_core::ToolCategoryOverride::Disable;
        metadata.tooling.mob = meerkat_core::ToolCategoryOverride::Disable;

        apply_resumed_session_metadata(&mut config, &metadata).expect("metadata applies");

        assert_eq!(
            config.model, "claude-opus-4-8",
            "masked model keeps the (possibly updated) profile value"
        );
        assert_eq!(
            config.provider,
            Some(meerkat_core::Provider::Anthropic),
            "masked provider keeps the profile value"
        );
        assert_eq!(
            config.provider_params,
            Some(stale_params),
            "unmasked provider_params restore durable truth"
        );
        assert_eq!(
            config.auth_binding, None,
            "the masked provider moved the session from OpenAI to Anthropic, so the OpenAI \
             binding is not restored; the build resolves the Anthropic route"
        );
        assert_eq!(
            (
                config.override_builtins,
                config.override_shell,
                config.override_memory,
                config.override_schedule,
                config.override_workgraph,
                config.override_image_generation,
                config.override_mob,
            ),
            (
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Enable,
            ),
            "explicit current tooling must win over creation-time metadata"
        );

        // Without the mask, durable metadata wins (existing behavior pinned).
        let mut config = AgentBuildConfig::new("claude-opus-4-8");
        config.comms_name = Some("mob.m/lead/lead-1".to_string());
        apply_resumed_session_metadata(&mut config, &metadata).expect("metadata applies");
        assert_eq!(config.model, "gpt-5.4");
        assert_eq!(config.provider, Some(meerkat_core::Provider::OpenAI));
        assert_eq!(
            (
                config.override_builtins,
                config.override_shell,
                config.override_memory,
                config.override_schedule,
                config.override_workgraph,
                config.override_image_generation,
                config.override_mob,
            ),
            (
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Enable,
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Disable,
                meerkat_core::ToolCategoryOverride::Disable,
            ),
            "creation-time metadata must fill inherited current tooling"
        );

        let explicit_auth_binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("updated").unwrap(),
            binding: meerkat_core::BindingId::parse("openai_primary").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let mut explicit = AgentBuildConfig::new("gpt-5.4");
        explicit.comms_name = Some("mob.m/lead/lead-1".to_string());
        explicit.auth_binding = Some(explicit_auth_binding.clone());
        apply_resumed_session_metadata(&mut explicit, &metadata).expect("metadata applies");
        assert_eq!(
            explicit.auth_binding.as_ref(),
            Some(&explicit_auth_binding),
            "an explicit current binding keeps precedence over durable metadata"
        );
    }

    #[test]
    fn test_provider_resume_override_does_not_restore_the_previous_providers_binding() {
        // A profile moved from OpenAI to Anthropic with resume_overrides =
        // ["model", "provider"] resumes a session that persisted the OpenAI
        // realm binding. That binding authenticates OpenAI only: restoring it
        // under the Anthropic provider hands AgentFactory (and the member-host
        // preflight) an identity no binding resolution can build. The stale
        // binding must not be restored, so the build resolves the profile
        // provider's binding in the session's realm, as a fresh member of the
        // same profile would.
        let openai_binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            binding: meerkat_core::BindingId::parse("openai").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.4".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some("mob.m/lead/lead-1".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: Some(openai_binding.clone()),
            mob_member_binding: None,
        };
        let provider_switch = ResumeOverrideMask {
            model: true,
            provider: true,
            ..ResumeOverrideMask::default()
        };

        let mut switched = AgentBuildConfig::new("claude-sonnet-4-6");
        switched.provider = Some(meerkat_core::Provider::Anthropic);
        switched.comms_name = Some("mob.m/lead/lead-1".to_string());
        switched.resume_override_mask = provider_switch;
        apply_resumed_session_metadata(&mut switched, &metadata).expect("metadata applies");
        assert_eq!(
            (switched.model.as_str(), switched.provider),
            ("claude-sonnet-4-6", Some(meerkat_core::Provider::Anthropic)),
            "the masked model and provider keep the profile values"
        );
        assert_eq!(
            switched.auth_binding, None,
            "the OpenAI binding must not be restored under the Anthropic provider"
        );

        // The member-host preflight reads the same seam.
        let preflight = effective_resumed_session_llm_identity(
            SessionLlmIdentity {
                model: "claude-sonnet-4-6".to_string(),
                provider: meerkat_core::Provider::Anthropic,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
            },
            &metadata,
            provider_switch,
        );
        assert_eq!(
            (preflight.provider, preflight.auth_binding),
            (meerkat_core::Provider::Anthropic, None),
            "the preflight identity carries no binding of the previous provider"
        );

        // Same provider under the mask: the durable binding still applies.
        let mut same_provider = AgentBuildConfig::new("gpt-5.5");
        same_provider.provider = Some(meerkat_core::Provider::OpenAI);
        same_provider.comms_name = Some("mob.m/lead/lead-1".to_string());
        same_provider.resume_override_mask = provider_switch;
        apply_resumed_session_metadata(&mut same_provider, &metadata).expect("metadata applies");
        assert_eq!(
            same_provider.auth_binding.as_ref(),
            Some(&openai_binding),
            "a model change on the same provider keeps the durable binding"
        );

        // An explicit current binding keeps precedence across the switch.
        let anthropic_binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("global").unwrap(),
            binding: meerkat_core::BindingId::parse("anthropic").unwrap(),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        let mut explicit = AgentBuildConfig::new("claude-sonnet-4-6");
        explicit.provider = Some(meerkat_core::Provider::Anthropic);
        explicit.comms_name = Some("mob.m/lead/lead-1".to_string());
        explicit.resume_override_mask = provider_switch;
        explicit.auth_binding = Some(anthropic_binding.clone());
        apply_resumed_session_metadata(&mut explicit, &metadata).expect("metadata applies");
        assert_eq!(
            explicit.auth_binding.as_ref(),
            Some(&anthropic_binding),
            "an explicit current binding keeps precedence across a provider switch"
        );
    }

    fn metadata_for_identity(identity: &SessionLlmIdentity) -> SessionMetadata {
        SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: identity.model.clone(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: identity.provider,
            self_hosted_server_id: identity.self_hosted_server_id.clone(),
            provider_params: identity.provider_params.clone(),
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some("mob.m/lead/lead-1".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: identity.auth_binding.clone(),
            mob_member_binding: None,
        }
    }

    /// R11 (mob half). The mob's resume merge, which the resumed build and the
    /// member-host preflight both read, seats the shared table's identity for
    /// every case. The factory merge is checked against the same table.
    #[test]
    fn test_mob_resume_merge_matches_the_shared_identity_table() {
        let mut mismatches = Vec::new();
        for case in meerkat_core::resume_identity_cases::resume_identity_cases() {
            let seated = effective_resumed_session_llm_identity(
                case.candidate.clone(),
                &metadata_for_identity(&case.durable),
                case.mask,
            );
            if seated != case.expected {
                mismatches.push(format!(
                    "{}: seated {seated:?}, expected {:?}",
                    case.name, case.expected
                ));
            }
        }
        assert!(
            mismatches.is_empty(),
            "the mob merge departs from the shared resume identity table:\n{}",
            mismatches.join("\n")
        );
    }

    /// A resumed member build is checked like a new one. A profile edit that
    /// moves the member to another model keeps the member's durable
    /// `reasoning_effort` level through the mob's resume merge, and the
    /// agent factory refuses the build typed when the new model's route does
    /// not accept that level; a level the route accepts builds.
    #[tokio::test]
    async fn test_a_resumed_member_build_keeps_the_durable_level_and_is_checked() {
        use meerkat_core::lifecycle::run_primitive::ProviderParamsOverride;
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let level = |level| {
            Some(ProviderParamsOverride {
                reasoning_effort: Some(level),
                ..Default::default()
            })
        };
        // Durable: a member on a model whose row accepts `max`, at `max`.
        let metadata = metadata_for_identity(&SessionLlmIdentity {
            model: "claude-sonnet-4-6".to_string(),
            provider: meerkat_core::Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: level(EffortLevel::Max),
            auth_binding: None,
        });
        // The profile now names a model whose row accepts `high` at most.
        let mut resumed = AgentBuildConfig::new("claude-opus-4-5");
        resumed.provider = Some(meerkat_core::Provider::Anthropic);
        resumed.comms_name = Some("mob.m/lead/lead-1".to_string());
        resumed.resume_override_mask = ResumeOverrideMask {
            model: true,
            ..ResumeOverrideMask::default()
        };
        apply_resumed_session_metadata(&mut resumed, &metadata).expect("metadata applies");
        assert_eq!(resumed.model, "claude-opus-4-5");
        assert_eq!(
            resumed
                .provider_params
                .as_ref()
                .and_then(|params| params.reasoning_effort),
            Some(EffortLevel::Max),
            "the model change keeps the member's durable level"
        );

        // The agent factory judges the identity the merge seated, against the
        // route of the client it builds with.
        let temp = tempfile::tempdir().expect("temp agent factory dir");
        let factory = meerkat::AgentFactory::new(temp.path().join("sessions")).builtins(false);
        let direct_route =
            meerkat_core::direct_route_observation(meerkat_core::Provider::Anthropic)
                .expect("the family has a direct route");
        let build_with = |params: Option<ProviderParamsOverride>| {
            let mut build = AgentBuildConfig::new(resumed.model.clone());
            build.provider = resumed.provider;
            build.provider_params = params;
            build.llm_client_override = Some(Arc::new(
                TestClient::for_provider(meerkat_core::Provider::Anthropic)
                    .with_reasoning_route(direct_route.clone()),
            ));
            build
        };
        match factory
            .build_agent(
                build_with(resumed.provider_params.clone()),
                &meerkat_core::Config::default(),
            )
            .await
        {
            Err(meerkat::BuildAgentError::ReasoningEffortRefused(refusal)) => {
                assert_eq!(
                    serde_json::to_value(&*refusal).expect("a refusal serializes"),
                    serde_json::json!({
                        "requested": "max", "provider": "anthropic",
                        "model": "claude-opus-4-5",
                        "route": {"backend": "anthropic_api", "api": "messages"},
                        "reason": "unsupported_level",
                        "supported": ["low", "medium", "high"], "facts": "catalog",
                    })
                );
            }
            Err(other) => panic!("expected the typed reasoning effort refusal, got: {other}"),
            Ok(_) => panic!("the resumed member build must be refused"),
        }
        if let Err(error) = factory
            .build_agent(
                build_with(level(EffortLevel::High)),
                &meerkat_core::Config::default(),
            )
            .await
        {
            panic!("a level the new model accepts builds: {error}");
        }
    }

    #[test]
    fn test_resumed_metadata_accepts_legacy_raw_alias_comms_name() {
        let mut config = AgentBuildConfig::new("gpt-5.4");
        config.comms_name = Some("ops/review/mk--rt_creview_csingleton_c0".to_string());

        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.4".to_string(),
            max_tokens: 4096,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some("ops/review/rt:review:singleton:0".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: None,
        };

        apply_resumed_session_metadata(&mut config, &metadata).expect("legacy metadata applies");
        assert_eq!(
            config.comms_name.as_deref(),
            Some("ops/review/mk--rt_creview_csingleton_c0"),
            "resume should rehydrate to the canonical encoded comms name"
        );
    }

    /// A member's WorkGraph owner key is one key by both of its roads. A
    /// host's session resolver reads the member from its session's `mob_id`
    /// and `agent_identity` labels, and that key is what the member's
    /// WorkGraph calls are bound with; the member's waits name the key of
    /// its member binding as their waiter. Both are stamped from the one
    /// binding, so a wake's recipient is judged by the host under the key
    /// its own calls are judged under.
    #[test]
    fn a_members_labels_and_its_binding_name_one_workgraph_owner_key() {
        let binding = meerkat_core::MobMemberBinding {
            mob_id: "crew".to_string(),
            role: "scouting".to_string(),
            member: "scout".to_string(),
        };
        let labels = stamp_standard_mob_member_labels(PeerMeta::default(), &binding).labels;
        let by_its_labels = meerkat::WorkOwnerKey::mob_agent(
            labels.get("mob_id").expect("the mob label"),
            labels
                .get("agent_identity")
                .expect("the member's identity label"),
        )
        .expect("the key its labels resolve to");
        let by_its_binding = meerkat::WorkOwnerKey::mob_agent(&binding.mob_id, &binding.member)
            .expect("the key of its binding");
        assert_eq!(by_its_labels, by_its_binding);
    }

    #[test]
    fn test_resumed_metadata_accepts_exact_identity_runtime_alias() {
        let canonical_binding = meerkat_core::MobMemberBinding {
            mob_id: "example".to_string(),
            role: "identity".to_string(),
            member: "lead-1".to_string(),
        };
        let mut config = AgentBuildConfig::new("gpt-5.5");
        config.comms_name = Some("example/identity/lead-1".to_string());
        config.mob_member_binding = Some(canonical_binding.clone());
        config.peer_meta = Some(PeerMeta::default().with_label("fixture", "current"));

        let legacy_alias = "mk--rt_cidentity_clead-1_c0";
        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.5".to_string(),
            max_tokens: 16_384,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some(format!("example/identity/{legacy_alias}")),
            peer_meta: Some(
                PeerMeta::default()
                    .with_label("fixture", "stale")
                    .with_label("agent_identity", legacy_alias)
                    .with_label("meerkat_id", legacy_alias),
            ),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: "example".to_string(),
                role: "identity".to_string(),
                member: legacy_alias.to_string(),
            }),
        };

        apply_resumed_session_metadata(&mut config, &metadata)
            .expect("exact generation-zero identity runtime alias applies");
        assert_eq!(
            config.comms_name.as_deref(),
            Some("example/identity/lead-1")
        );
        assert_eq!(config.mob_member_binding, Some(canonical_binding.clone()));
        let labels = &config.peer_meta.expect("canonical peer metadata").labels;
        assert_eq!(labels.get("fixture").map(String::as_str), Some("current"));
        assert_eq!(
            labels.get("agent_identity").map(String::as_str),
            Some("lead-1")
        );
        assert_eq!(labels.get("meerkat_id").map(String::as_str), Some("lead-1"));

        // The run-boundary projection may publish the typed canonical binding
        // before replacing the legacy transport alias. Both observations
        // independently prove the same current member and must remain a valid
        // input to the next level-triggered resume.
        let mut partial_projection = metadata;
        partial_projection.mob_member_binding = Some(canonical_binding.clone());
        let mut replay_config = AgentBuildConfig::new("gpt-5.5");
        replay_config.comms_name = Some("example/identity/lead-1".to_string());
        replay_config.mob_member_binding = Some(canonical_binding);
        apply_resumed_session_metadata(&mut replay_config, &partial_projection)
            .expect("canonical binding plus predecessor comms alias remains recoverable");
    }

    #[test]
    fn test_resumed_metadata_accepts_realm_generation_two_runtime_binding() {
        let stable_member = "mk--person_cjane_x2e_doe_x40_example_x2e_com";
        let legacy_runtime_member = "mk--rt_cperson_cjane_x2e_doe_x40_example_x2e_com_c2";
        let canonical_binding = meerkat_core::MobMemberBinding {
            mob_id: "realm-a".to_string(),
            role: "personal".to_string(),
            member: stable_member.to_string(),
        };
        let mut config = AgentBuildConfig::new("gpt-5.5");
        config.comms_name = Some(format!("realm-a/personal/{stable_member}"));
        config.mob_member_binding = Some(canonical_binding.clone());
        config.peer_meta = Some(PeerMeta::default().with_label("fixture", "current"));

        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.5".to_string(),
            max_tokens: 16_384,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some(format!("realm-a/personal/{legacy_runtime_member}")),
            peer_meta: Some(
                PeerMeta::default()
                    .with_label("fixture", "stale")
                    .with_label("agent_identity", legacy_runtime_member)
                    .with_label("meerkat_id", legacy_runtime_member),
            ),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: "realm-a".to_string(),
                role: "personal".to_string(),
                member: legacy_runtime_member.to_string(),
            }),
        };

        apply_resumed_session_metadata(&mut config, &metadata)
            .expect("generation-two runtime binding proves the same durable identity");
        assert_eq!(
            config.comms_name.as_deref(),
            Some("realm-a/personal/mk--person_cjane_x2e_doe_x40_example_x2e_com")
        );
        assert_eq!(config.mob_member_binding, Some(canonical_binding));
        let labels = &config.peer_meta.expect("canonical peer metadata").labels;
        assert_eq!(labels.get("fixture").map(String::as_str), Some("current"));
        assert_eq!(
            labels.get("agent_identity").map(String::as_str),
            Some(stable_member)
        );
        assert_eq!(
            labels.get("meerkat_id").map(String::as_str),
            Some(stable_member)
        );
    }

    #[test]
    fn encoded_stable_identity_accepts_legacy_generation_zero_runtime_binding() {
        for (stable_member, legacy_member) in [
            ("mk--agent_calice", "mk--rt_cagent_calice_c0"),
            ("mk--agent_calice__smith", "mk--rt_cagent_calice__smith_c0"),
            (
                "mk--agent_calice_x2e_smith",
                "mk--rt_cagent_calice_x2e_smith_c0",
            ),
        ] {
            let current = format!("example/identity/{stable_member}");
            let stored = format!("example/identity/{legacy_member}");
            assert!(
                resumed_comms_name_matches_current_or_legacy(&current, &stored),
                "stable encoded member {stable_member} must prove its exact legacy generation-zero binding"
            );
        }
    }

    #[test]
    fn encoded_stable_identity_accepts_legacy_runtime_binding_at_any_generation() {
        let stable_member = "mk--person_cjane_x2e_doe_x40_example_x2e_com";
        for generation in [1_u64, 2, u64::MAX] {
            let legacy_member =
                format!("mk--rt_cperson_cjane_x2e_doe_x40_example_x2e_com_c{generation}");
            assert!(
                resumed_comms_name_matches_current_or_legacy(
                    &format!("realm-a/personal/{stable_member}"),
                    &format!("realm-a/personal/{legacy_member}"),
                ),
                "stable encoded member must prove its legacy generation-{generation} runtime binding"
            );
        }
    }

    #[test]
    fn encoded_stable_identity_rejects_unproven_legacy_runtime_binding() {
        let current = "example/identity/mk--agent_calice";
        for stored in [
            "example/identity/mk--rt_cagent_cbob_c0",
            "example/identity/mk--rt_cagent_cbob_c2",
            "example/identity/mk--rt_cagent_calice_cnot-a-generation",
            "example/identity/mk--rt_cagent_calice_c18446744073709551616",
            "other/identity/mk--rt_cagent_calice_c0",
            "example/worker/mk--rt_cagent_calice_c0",
            "example/identity/mk--agent_calice_x",
        ] {
            assert!(
                !resumed_comms_name_matches_current_or_legacy(current, stored),
                "unproven legacy binding {stored} must fail closed"
            );
        }
    }

    #[test]
    fn test_identity_runtime_alias_rejects_wrong_mob_role_member_or_malformed_generation() {
        let current = "example/identity/lead-1";
        for stored in [
            "example/identity/identity:lead-1",
            "other/identity/mk--rt_cidentity_clead-1_c0",
            "example/worker/mk--rt_cidentity_clead-1_c0",
            "example/identity/mk--rt_cidentity_clead-2_c0",
            "example/identity/mk--rt_cworker_clead-1_c0",
            "example/identity/mk--rt_cidentity_clead-1_c-1",
            "example/identity/mk--rt_cidentity_clead-1_c18446744073709551616",
            "example/identity/mk--rt_cidentity_clead-1_c",
        ] {
            assert!(
                !resumed_comms_name_matches_current_or_legacy(current, stored),
                "unproven legacy alias {stored} must fail closed"
            );
        }
    }

    #[test]
    fn member_segment_normalization_recovers_only_proven_durable_identity() {
        assert_eq!(
            durable_identity_from_member_segment("mk--rt_cdomain_cautomation_c10"),
            Some(("domain:automation".to_string(), true))
        );
        assert_eq!(
            durable_identity_from_member_segment("rt:identity:lead-1:1"),
            Some(("identity:lead-1".to_string(), true))
        );
        assert_eq!(
            durable_identity_from_member_segment("lead-1"),
            Some(("lead-1".to_string(), false))
        );
        assert_eq!(
            durable_identity_from_member_segment("mk--agent_calice_x2e_smith"),
            Some(("agent:alice.smith".to_string(), false))
        );
        assert!(durable_identity_from_member_segment("mk--rt_cagent_calice_c-1").is_none());
        assert!(
            durable_identity_from_member_segment("mk--rt_cagent_calice_c18446744073709551616")
                .is_none()
        );
    }

    #[test]
    fn test_resumed_metadata_rejects_tampered_binding_even_with_valid_comms_alias() {
        let mut config = AgentBuildConfig::new("gpt-5.5");
        config.comms_name = Some("example/identity/lead-1".to_string());
        config.mob_member_binding = Some(meerkat_core::MobMemberBinding {
            mob_id: "example".to_string(),
            role: "identity".to_string(),
            member: "lead-1".to_string(),
        });
        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.5".to_string(),
            max_tokens: 16_384,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling: Default::default(),
            keep_alive: false,
            comms_name: Some("example/identity/mk--rt_cidentity_clead-1_c0".to_string()),
            peer_meta: None,
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: "example".to_string(),
                role: "identity".to_string(),
                member: "mk--rt_cidentity_clead-1_c1".to_string(),
            }),
        };

        let error = apply_resumed_session_metadata(&mut config, &metadata)
            .expect_err("binding and comms alias must identify the same legacy runtime");
        assert!(
            error.to_string().contains("persisted mob member binding"),
            "unexpected refusal: {error}"
        );
    }

    fn role_migration_fixture() -> (AgentBuildConfig, SessionMetadata) {
        let mut config = AgentBuildConfig::new("gpt-5.5");
        config.comms_name = Some("example/automation/mk--rt_cdomain_cautomation_c0".to_string());
        config.mob_member_binding = Some(meerkat_core::MobMemberBinding {
            mob_id: "example".to_string(),
            role: "automation".to_string(),
            member: "domain:automation".to_string(),
        });
        config.override_shell = meerkat_core::ToolCategoryOverride::Enable;

        let tooling = meerkat_core::SessionTooling {
            shell: meerkat_core::ToolCategoryOverride::Disable,
            ..Default::default()
        };
        let metadata = SessionMetadata {
            model_fallback: None,
            schema_version: meerkat_core::SESSION_METADATA_SCHEMA_VERSION,
            model: "gpt-5.5".to_string(),
            max_tokens: 16_384,
            structured_output_retries: 2,
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            tooling,
            keep_alive: false,
            comms_name: Some("example/domain/mk--rt_cdomain_cautomation_c0".to_string()),
            peer_meta: Some(PeerMeta::default().with_label("role", "domain")),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            auth_binding: None,
            mob_member_binding: Some(meerkat_core::MobMemberBinding {
                mob_id: "example".to_string(),
                role: "domain".to_string(),
                member: "domain:automation".to_string(),
            }),
        };
        (config, metadata)
    }

    #[test]
    fn resumed_role_drift_requires_an_explicit_one_request_declaration() {
        let (mut config, metadata) = role_migration_fixture();
        let error = apply_resumed_session_metadata_with_role_migration(
            &mut config,
            &metadata,
            None,
            &SessionId::new(),
        )
        .expect_err("role drift without authority must fail closed");

        assert!(matches!(
            error,
            MobError::MemberRoleMigrationRequired {
                member_id,
                stored_role,
                requested_role,
            } if member_id.as_str() == "domain:automation"
                && stored_role.as_str() == "domain"
                && requested_role.as_str() == "automation"
        ));
    }

    #[test]
    fn resumed_role_migration_rejects_the_wrong_predecessor() {
        let (mut config, metadata) = role_migration_fixture();
        let declared = ProfileName::from("assistant");
        let error = apply_resumed_session_metadata_with_role_migration(
            &mut config,
            &metadata,
            Some(&declared),
            &SessionId::new(),
        )
        .expect_err("a declaration cannot authorize a different predecessor");

        assert!(matches!(
            error,
            MobError::MemberRoleMigrationRejected {
                declared_predecessor_role,
                requested_role,
                ..
            } if declared_predecessor_role.as_str() == "assistant"
                && requested_role.as_str() == "automation"
        ));
    }

    #[test]
    fn exact_role_migration_keeps_current_tooling_and_restamps_current_identity() {
        let (mut config, metadata) = role_migration_fixture();
        let declared = ProfileName::from("domain");
        apply_resumed_session_metadata_with_role_migration(
            &mut config,
            &metadata,
            Some(&declared),
            &SessionId::new(),
        )
        .expect("exact predecessor declaration should authorize the restamp");

        assert!(
            config.resume_override_mask.comms_name && config.resume_override_mask.peer_meta,
            "the generic AgentFactory resume pass must not restore the predecessor role over an admitted restamp"
        );
        assert_eq!(
            config.comms_name.as_deref(),
            Some("example/automation/mk--rt_cdomain_cautomation_c0")
        );
        assert_eq!(
            config.mob_member_binding,
            Some(meerkat_core::MobMemberBinding {
                mob_id: "example".to_string(),
                role: "automation".to_string(),
                member: "domain:automation".to_string(),
            })
        );
        assert_eq!(
            config.override_shell,
            meerkat_core::ToolCategoryOverride::Enable,
            "the current profile's explicit shell enablement must survive resume"
        );
        assert_eq!(
            config
                .peer_meta
                .as_ref()
                .and_then(|meta| meta.labels.get("role"))
                .map(String::as_str),
            Some("automation"),
            "peer metadata must be restamped to the current durable role"
        );
    }

    #[test]
    fn consumed_role_migration_declaration_is_inert_after_the_restamp() {
        let (mut config, mut metadata) = role_migration_fixture();
        metadata.comms_name = config.comms_name.clone();
        metadata.mob_member_binding = config.mob_member_binding.clone();
        metadata.peer_meta = Some(PeerMeta::default().with_label("role", "automation"));

        let expected_comms_name = config.comms_name.clone();
        let expected_binding = config.mob_member_binding.clone();
        let declared = ProfileName::from("domain");
        apply_resumed_session_metadata_with_role_migration(
            &mut config,
            &metadata,
            Some(&declared),
            &SessionId::new(),
        )
        .expect("an already-consumed predecessor declaration must be inert");

        assert_eq!(config.comms_name, expected_comms_name);
        assert_eq!(config.mob_member_binding, expected_binding);
        assert!(
            config.resume_override_mask.comms_name && config.resume_override_mask.peer_meta,
            "current mob routing and discovery projections stay fenced after every admitted resume"
        );
    }

    #[test]
    fn same_role_resume_keeps_current_routing_and_peer_metadata() {
        let (mut config, mut metadata) = role_migration_fixture();
        config.comms_name = Some("example/identity/mk--rt_cidentity_cmember-2_c0".to_string());
        config.mob_member_binding = Some(meerkat_core::MobMemberBinding {
            mob_id: "example".to_string(),
            role: "identity".to_string(),
            member: "member-2".to_string(),
        });
        config.peer_meta = Some(
            PeerMeta::default()
                .with_description("Current member")
                .with_label("display_name", "Current"),
        );

        metadata.comms_name = config.comms_name.clone();
        metadata.mob_member_binding = config.mob_member_binding.clone();
        metadata.peer_meta = Some(
            PeerMeta::default()
                .with_description("Previous member")
                .with_label("display_name", "Previous")
                .with_label("durable_annotation", "retained"),
        );

        apply_resumed_session_metadata_with_role_migration(
            &mut config,
            &metadata,
            None,
            &SessionId::new(),
        )
        .expect("same-role identity admission should succeed");

        assert!(
            config.resume_override_mask.comms_name && config.resume_override_mask.peer_meta,
            "AgentFactory must not restore stale routing or discovery projections"
        );
        let peer_meta = config.peer_meta.expect("current peer metadata");
        assert_eq!(peer_meta.description.as_deref(), Some("Current member"));
        assert_eq!(
            peer_meta.labels.get("display_name").map(String::as_str),
            Some("Current")
        );
        assert_eq!(
            peer_meta
                .labels
                .get("durable_annotation")
                .map(String::as_str),
            Some("retained")
        );
        assert_eq!(
            peer_meta.labels.get("agent_identity").map(String::as_str),
            Some("member-2")
        );
    }

    #[tokio::test]
    async fn test_build_agent_config_app_labels_overwritten_by_mob_labels() {
        let def = sample_definition();
        let worker = def.profiles[&ProfileName::from("worker")]
            .as_inline()
            .unwrap();
        let mut app_labels = std::collections::BTreeMap::new();
        app_labels.insert("faction".to_string(), "north".to_string());
        // Attempt to override mob_id should be overwritten
        app_labels.insert("mob_id".to_string(), "sneaky-override".to_string());

        let config = build_agent_config(BuildAgentConfigParams {
            mob_id: &def.id,
            profile_name: &ProfileName::from("worker"),
            agent_identity: &AgentIdentity::from("w-1"),
            profile: worker,
            definition: &def,
            realm_profile_store: None,
            external_tools: None,
            compaction_curator_override: None,
            context: None,
            labels: Some(app_labels),
            additional_instructions: None,
            shell_env: None,
            mob_tool_authority_context: None,
            mob_incarnation: Some(crate::tests::fresh_live_incarnation()),
            tool_access_policy: None,
            inherited_tool_filter: None,
            system_prompt_override: None,
        })
        .await
        .expect("build_agent_config");

        let meta = config.peer_meta.as_ref().expect("peer_meta should be set");
        // App label should be present
        assert_eq!(
            meta.labels.get("faction").map(String::as_str),
            Some("north"),
            "app labels should be present in peer_meta"
        );
        // Mob standard labels should overwrite the sneaky override
        assert_eq!(
            meta.labels.get("mob_id").map(String::as_str),
            Some("test-mob"),
            "mob standard labels must overwrite app labels on conflict"
        );
        assert_eq!(meta.labels.get("role").map(String::as_str), Some("worker"));
        assert_eq!(
            meta.labels.get("meerkat_id").map(String::as_str),
            Some("w-1")
        );
        assert_eq!(
            meta.labels.get("agent_identity").map(String::as_str),
            Some("w-1")
        );
    }
}
