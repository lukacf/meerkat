//! Configuration for Meerkat
//!
//! Supports layered configuration: defaults → file → env (secrets only) → CLI

use crate::connection::RealmConfigSection;
use crate::mcp_config::McpServerConfig;
use crate::model_profile::catalog::ModelTier;
use crate::{
    budget::BudgetLimits,
    hooks::{HookCapability, HookExecutionMode, HookId, HookModelOperationScope, HookPoint},
    retry::RetryPolicy,
    types::{OutputSchema, SecurityMode},
};
use schemars::JsonSchema;
use serde::de::Deserializer;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

/// Default active session admission capacity for RPC/CLI runtime surfaces.
pub const DEFAULT_MAX_SESSIONS: usize = 100_000;

/// Complete configuration for Meerkat
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub agent: AgentConfig,
    pub storage: StorageConfig,
    pub budget: BudgetConfig,
    pub retry: RetryConfig,
    pub tools: ToolsConfig,
    // New schema fields for interface consolidation.
    pub models: ModelDefaults,
    /// Top-level per-turn output-token limit.
    ///
    /// `None` means "inherit / use the template default"; an explicit value
    /// (including one equal to the template default) is an override that wins
    /// over an inherited parent realm value. The operative runtime value is
    /// resolved at point-of-use via [`Config::resolved_max_tokens`] — keeping
    /// the field optional is what lets realm inheritance distinguish "unset"
    /// from "explicitly set to the default" (presence, not a `!= default`
    /// heuristic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    pub shell: ShellDefaults,
    pub store: StoreConfig,
    pub comms: CommsRuntimeConfig,
    /// `rkat mob host` daemon composition knobs (multi-host mobs §21.3).
    pub mob_host: MobHostConfig,
    pub compaction: CompactionRuntimeConfig,
    pub limits: LimitsConfig,
    pub rest: RestServerConfig,
    pub hooks: HooksConfig,
    pub skills: crate::skills_config::SkillsConfig,
    pub self_hosted: SelfHostedConfig,
    pub provider_tools: ProviderToolsConfig,
    pub model_fallback: ModelFallbackConfig,
    pub presentation: PresentationConfig,
    /// Governance of the realm's native composition: the stock governed
    /// host's review rules and reviewer. `None` when the document states no
    /// section, so the realm inherits its parent's; a present section, even
    /// an empty one, replaces the inherited one as a whole, and is written
    /// back as present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub governance: Option<crate::GovernanceConfig>,
    /// OS process confinement of the processes launched for agents
    /// (`[confinement]`). The host administers it in the document itself,
    /// and across the documents a composition folds a requirement only holds
    /// or is added ([`crate::ConfinementConfig::fold_less_trusted`]). Skipped
    /// when it states nothing, so a document without it keeps its bytes.
    #[serde(default, skip_serializing_if = "crate::ConfinementConfig::is_empty")]
    pub confinement: crate::ConfinementConfig,
    /// Realm-scoped connection sets (backend profiles, auth profiles,
    /// bindings). TOML keys use the singular `[realm.<id>.*]` namespace
    /// even though the Rust field is plural-adjacent — `#[serde(rename)]`
    /// bridges the two.
    #[serde(rename = "realm", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub realm: BTreeMap<String, RealmConfigSection>,
}

impl Default for Config {
    fn default() -> Self {
        let agent = AgentConfig::default();
        Self {
            agent,
            storage: StorageConfig::default(),
            budget: BudgetConfig::default(),
            retry: RetryConfig::default(),
            tools: ToolsConfig::default(),
            models: ModelDefaults::default(),
            // `None` = use the template/resolved default at point-of-use. Do
            // NOT materialize the template value here: a concrete default would
            // make realm inheritance unable to tell "unset" from "explicitly set
            // to the default". See [`Config::resolved_max_tokens`].
            max_tokens: None,
            shell: ShellDefaults::default(),
            store: StoreConfig::default(),
            comms: CommsRuntimeConfig::default(),
            mob_host: MobHostConfig::default(),
            compaction: CompactionRuntimeConfig::default(),
            limits: LimitsConfig::default(),
            rest: RestServerConfig::default(),
            hooks: HooksConfig::default(),
            skills: crate::skills_config::SkillsConfig::default(),
            self_hosted: SelfHostedConfig::default(),
            provider_tools: ProviderToolsConfig::default(),
            model_fallback: ModelFallbackConfig::default(),
            presentation: PresentationConfig::default(),
            governance: None,
            confinement: crate::ConfinementConfig::default(),
            realm: BTreeMap::new(),
        }
    }
}

impl Config {
    /// Active/staged session admission capacity for runtime surfaces.
    pub fn max_sessions(&self) -> usize {
        self.limits.max_sessions.unwrap_or(DEFAULT_MAX_SESSIONS)
    }

    /// Build the effective model registry for this config snapshot and an
    /// explicitly injected model catalog (canonically
    /// `meerkat_models::canonical()`).
    pub fn model_registry(
        &self,
        catalog: crate::model_profile::ModelCatalog,
    ) -> Result<crate::ModelRegistry, ConfigError> {
        crate::ModelRegistry::from_config(self, catalog)
    }

    /// Return the config template as TOML.
    pub fn template_toml() -> &'static str {
        CONFIG_TEMPLATE_TOML
    }

    /// Parse the config template into a Config value.
    pub fn template() -> Result<Self, ConfigError> {
        toml::from_str(CONFIG_TEMPLATE_TOML).map_err(ConfigError::from)
    }

    /// Parse one persisted config document (a realm or user `config.toml`).
    ///
    /// This is the load boundary for documents written by earlier releases:
    /// shapes that were valid defaults then are normalized here and reported
    /// as typed [`ConfigWarning`]s instead of failing every later
    /// [`Config::validate`]. Writes do not pass through this and stay strict.
    pub fn from_persisted_toml(content: &str) -> Result<(Self, Vec<ConfigWarning>), ConfigError> {
        Ok(PersistedConfigDocument::parse(content)?.into_loaded())
    }

    /// Apply the persisted-document load normalization in place; see
    /// [`Config::from_persisted_toml`].
    pub fn normalize_persisted(&mut self) -> Vec<ConfigWarning> {
        self.model_fallback
            .normalize_persisted()
            .into_iter()
            .chain(self.agent.normalize_persisted())
            .collect()
    }
}

// File-system dependent methods — not available on wasm32.
#[cfg(not(target_arch = "wasm32"))]
impl Config {
    /// Load configuration from all sources with proper layering
    /// Order: defaults → project config OR global config → env vars (secrets only)
    /// → CLI (CLI applied separately)
    pub async fn load() -> Result<Self, ConfigError> {
        let cwd = std::env::current_dir()?;
        let home = dirs::home_dir();
        Self::load_from_with_env(&cwd, home.as_deref(), |key| std::env::var(key).ok()).await
    }

    /// Load config like [`Config::load`], but with explicit start directory, home directory,
    /// and environment variable provider.
    ///
    /// This exists primarily to make tests deterministic without mutating the process-wide
    /// environment (which is unsafe in multi-threaded programs on Unix).
    #[doc(hidden)]
    pub async fn load_from_with_env<F>(
        start_dir: &std::path::Path,
        home_dir: Option<&std::path::Path>,
        env: F,
    ) -> Result<Self, ConfigError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let mut config = Self::default();

        // 1. Load project config (if exists). Local config replaces global.
        if let Some(path) = Self::find_project_config_from(start_dir).await {
            config.merge_file(&path).await?;
        } else if let Some(path) = home_dir.map(|home| home.join(".rkat/config.toml"))
            && tokio::fs::try_exists(&path).await.unwrap_or(false)
        {
            config.merge_file(&path).await?;
        }

        // 2. Apply environment variable overrides (secrets only)
        config.apply_env_overrides_from(env)?;

        Ok(config)
    }

    /// Load config like [`Config::load`], but with explicit start directory and home directory.
    #[doc(hidden)]
    pub async fn load_from(
        start_dir: &std::path::Path,
        home_dir: Option<&std::path::Path>,
    ) -> Result<Self, ConfigError> {
        Self::load_from_with_env(start_dir, home_dir, |key| std::env::var(key).ok()).await
    }

    /// Load only hook configuration with explicit global -> project layering.
    ///
    /// This preserves existing config precedence for non-hook fields while allowing
    /// deterministic hook registration ordering across scopes.
    pub async fn load_layered_hooks() -> Result<HooksConfig, ConfigError> {
        let cwd = std::env::current_dir()?;
        let home = dirs::home_dir();
        Self::load_layered_hooks_from(&cwd, home.as_deref()).await
    }

    /// Load only hook configuration with explicit global -> project layering.
    pub async fn load_layered_hooks_from(
        start_dir: &std::path::Path,
        home_dir: Option<&std::path::Path>,
    ) -> Result<HooksConfig, ConfigError> {
        let mut hooks = HooksConfig::default();

        if let Some(global_path) = home_dir.map(|home| home.join(".rkat/config.toml"))
            && tokio::fs::try_exists(&global_path).await.unwrap_or(false)
        {
            let content = tokio::fs::read_to_string(&global_path).await?;
            let (cfg, _) = Config::from_persisted_toml(&content)?;
            hooks.append_entries_from(&cfg.hooks);
        }

        if let Some(project_path) = Self::find_project_config_from(start_dir).await
            && tokio::fs::try_exists(&project_path).await.unwrap_or(false)
        {
            let content = tokio::fs::read_to_string(&project_path).await?;
            let (cfg, _) = Config::from_persisted_toml(&content)?;
            hooks.append_entries_from(&cfg.hooks);
        }

        Ok(hooks)
    }
}

impl Config {
    /// Convert config limits into runtime budget limits.
    pub fn budget_limits(&self) -> BudgetLimits {
        self.limits.to_budget_limits()
    }

    /// Get global config path (~/.rkat/config.toml)
    #[cfg(not(target_arch = "wasm32"))]
    pub fn global_config_path() -> Option<PathBuf> {
        dirs::home_dir().map(|h| h.join(".rkat/config.toml"))
    }

    /// Find project config by walking up directories (.rkat/config.toml)
    ///
    /// Only returns a path if both `.rkat/` directory AND `config.toml` exist.
    /// This allows `.rkat/` to be created for session storage without requiring
    /// a config file.
    #[cfg(not(target_arch = "wasm32"))]
    async fn find_project_config_from(start_dir: &std::path::Path) -> Option<PathBuf> {
        let mut current = start_dir.to_path_buf();
        loop {
            let marker_dir = current.join(".rkat");
            let config_path = marker_dir.join("config.toml");

            // Only treat as project config if config.toml actually exists
            let config_exists = tokio::fs::try_exists(&config_path).await.unwrap_or(false);
            if config_exists {
                return Some(config_path);
            }

            if !current.pop() {
                return None;
            }
        }
    }

    /// Merge configuration from a TOML file
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn merge_file(&mut self, path: &PathBuf) -> Result<(), ConfigError> {
        let content = tokio::fs::read_to_string(path).await?;
        self.merge_toml_str(&content)
    }

    /// Merge configuration from a TOML string.
    ///
    /// The layer is a persisted document: legacy shapes are normalized as in
    /// [`Config::from_persisted_toml`] and their warnings are logged. Use
    /// [`Config::merge_toml_str_with_warnings`] to report them to an operator.
    pub fn merge_toml_str(&mut self, content: &str) -> Result<(), ConfigError> {
        for warning in self.merge_toml_str_with_warnings(content)? {
            tracing::warn!(%warning, "normalized persisted config layer");
        }
        Ok(())
    }

    /// Like [`Config::merge_toml_str`], returning the typed load warnings of
    /// the merged layer instead of logging them.
    pub fn merge_toml_str_with_warnings(
        &mut self,
        content: &str,
    ) -> Result<Vec<ConfigWarning>, ConfigError> {
        let (file_config, warnings) = Config::from_persisted_toml(content)?;
        let tools_layer = file_config.tools.clone();
        let retry_layer = file_config.retry.clone();
        let self_hosted_layer = file_config.self_hosted.clone();
        let provider_tools_layer = file_config.provider_tools.clone();
        let skills_layer = file_config.skills.clone();
        // Merge (file values override defaults)
        self.merge(file_config);
        let parsed: toml::Value = toml::from_str(content).map_err(ConfigError::from)?;
        self.merge_tools_from_toml_presence(&parsed, &tools_layer);
        self.merge_retry_from_toml_presence(&parsed, &retry_layer);
        self.merge_self_hosted_from_toml_presence(&parsed, &self_hosted_layer);
        self.merge_provider_tools_from_toml_presence(&parsed, &provider_tools_layer);
        self.merge_skills_from_toml_presence(&parsed, &skills_layer);
        self.merge_agent_from_toml_presence(&parsed);
        Ok(warnings)
    }

    /// Merge another config into this one.
    ///
    /// Merge semantics are field-specific:
    /// - Scalar/option fields: last non-default wins.
    /// - Structured sections (`provider`, `providers`, `store`, `comms`, `compaction`, etc.):
    ///   whole-section replace when incoming value is non-default, except
    ///   `mob_host`, whose optional startup facts inherit field by field,
    ///   and `compaction.near_notice`, which is inherited on its own: an
    ///   incoming section that states it wins, and one that does not leaves
    ///   it as it was.
    /// - Hook entries: append/extend.
    ///
    /// JSON merge-patch semantics are handled separately by `ConfigStore::patch`.
    fn merge(&mut self, other: Config) {
        // Agent config
        if other.agent.system_prompt.is_some() {
            self.agent.system_prompt = other.agent.system_prompt;
        }
        if other.agent.tool_instructions.is_some() {
            self.agent.tool_instructions = other.agent.tool_instructions;
        }
        if other.agent.model != AgentConfig::default().model {
            self.agent.model = other.agent.model;
        }
        if other.agent.max_tokens_per_turn.is_some() {
            self.agent.max_tokens_per_turn = other.agent.max_tokens_per_turn;
        }
        if other.agent.max_turns.is_some() {
            self.agent.max_turns = other.agent.max_turns;
        }
        if other.agent.extraction_prompt.is_some() {
            self.agent.extraction_prompt = other.agent.extraction_prompt;
        }
        if other.agent.budget_warning_threshold != AgentConfig::default().budget_warning_threshold {
            self.agent.budget_warning_threshold = other.agent.budget_warning_threshold;
        }

        // Storage config
        if other.storage.hosting.is_some() {
            self.storage.hosting = other.storage.hosting;
        }
        #[allow(deprecated)]
        if other.storage.directory.is_some() {
            tracing::warn!(
                "config key `storage.directory` is deprecated and ignored; \
                 realm state roots are resolved by the storage layout"
            );
            self.storage.directory = other.storage.directory;
        }

        // Budget config
        if other.budget.max_tokens.is_some() {
            self.budget.max_tokens = other.budget.max_tokens;
        }
        if other.budget.max_duration.is_some() {
            self.budget.max_duration = other.budget.max_duration;
        }
        if other.budget.max_tool_calls.is_some() {
            self.budget.max_tool_calls = other.budget.max_tool_calls;
        }
        self.merge_retry(&other.retry);
        self.merge_tools(&other.tools);

        // New schema fields (replace if non-default)
        // Per-provider union, child-wins: a child overriding its anthropic
        // default still inherits the parent's openai default. Custom model
        // registry entries union by id (child overrides the same id).
        let default_models = ModelDefaults::default();
        if other.models.anthropic != default_models.anthropic {
            self.models.anthropic = other.models.anthropic;
        }
        if other.models.openai != default_models.openai {
            self.models.openai = other.models.openai;
        }
        if other.models.gemini != default_models.gemini {
            self.models.gemini = other.models.gemini;
        }
        for (id, entry) in other.models.custom {
            self.models.custom.insert(id, entry);
        }
        if other.max_tokens.is_some() {
            self.max_tokens = other.max_tokens;
        }
        if other.shell != ShellDefaults::default() {
            self.shell = other.shell;
        }
        if other.store != StoreConfig::default() {
            self.store = other.store;
        }
        if other.comms != CommsRuntimeConfig::default() {
            self.comms = other.comms;
        }
        // A child realm commonly tightens one host-process bound while the
        // parent owns the stable listen/advertise endpoint. Replacing this
        // whole block would silently remove D1 ingress from the effective
        // composition, so optional mob-host facts merge field by field.
        if other.mob_host.realm.is_some() {
            self.mob_host.realm = other.mob_host.realm;
        }
        if other.mob_host.listen_tcp.is_some() {
            self.mob_host.listen_tcp = other.mob_host.listen_tcp;
        }
        if other.mob_host.advertise_tcp.is_some() {
            self.mob_host.advertise_tcp = other.mob_host.advertise_tcp;
        }
        if other.mob_host.live_ws.is_some() {
            self.mob_host.live_ws = other.mob_host.live_ws;
        }
        if other.mob_host.live_ws_advertise.is_some() {
            self.mob_host.live_ws_advertise = other.mob_host.live_ws_advertise;
        }
        if other.mob_host.identity_dir.is_some() {
            self.mob_host.identity_dir = other.mob_host.identity_dir;
        }
        if other.mob_host.descriptor_out.is_some() {
            self.mob_host.descriptor_out = other.mob_host.descriptor_out;
        }
        if other.mob_host.max_connections.is_some() {
            self.mob_host.max_connections = other.mob_host.max_connections;
        }
        if other.mob_host.read_deadline_ms.is_some() {
            self.mob_host.read_deadline_ms = other.mob_host.read_deadline_ms;
        }
        if other.mob_host.pairing_rate.is_some() {
            self.mob_host.pairing_rate = other.mob_host.pairing_rate;
        }
        if other.mob_host.live_buffer_events.is_some() {
            self.mob_host.live_buffer_events = other.mob_host.live_buffer_events;
        }
        if other.mob_host.pairing_password.is_some() {
            self.mob_host.pairing_password = other.mob_host.pairing_password;
        }
        // The section's keys replace as a whole, as before, and the
        // near-compaction switch is inherited on its own: a layer that
        // states it wins, a layer that does not keeps the choice made below
        // it, whatever else either says in the section. So tuning another
        // key does not hand the notice back to a host that switched it off,
        // and stating the switch alone resets no other key.
        let near_notice = other.compaction.near_notice_over(&self.compaction);
        let incoming = CompactionRuntimeConfig {
            near_notice: None,
            ..other.compaction
        };
        if incoming != CompactionRuntimeConfig::default() {
            self.compaction = incoming;
        }
        self.compaction.near_notice = near_notice;
        // Per-field child-wins so a child tightens one limit while inheriting
        // the rest of the caps.
        if other.limits.budget.is_some() {
            self.limits.budget = other.limits.budget;
        }
        if other.limits.max_sessions.is_some() {
            self.limits.max_sessions = other.limits.max_sessions;
        }
        if other.limits.max_duration.is_some() {
            self.limits.max_duration = other.limits.max_duration;
        }
        if other.limits.max_turn_duration.is_some() {
            self.limits.max_turn_duration = other.limits.max_turn_duration;
        }
        if other.limits.max_tool_calls.is_some() {
            self.limits.max_tool_calls = other.limits.max_tool_calls;
        }
        if other.rest != RestServerConfig::default() {
            self.rest = other.rest;
        }
        if other.hooks != HooksConfig::default() {
            let default_hooks = HooksConfig::default();
            if other.hooks.default_timeout_ms != default_hooks.default_timeout_ms {
                self.hooks.default_timeout_ms = other.hooks.default_timeout_ms;
            }
            if other.hooks.payload_max_bytes != default_hooks.payload_max_bytes {
                self.hooks.payload_max_bytes = other.hooks.payload_max_bytes;
            }
            if other.hooks.background_max_concurrency != default_hooks.background_max_concurrency {
                self.hooks.background_max_concurrency = other.hooks.background_max_concurrency;
            }
            self.hooks.entries.extend(other.hooks.entries);
        }
        if other.model_fallback != ModelFallbackConfig::default() {
            self.model_fallback = other.model_fallback;
        }
        // A present section, even an empty one, replaces the inherited one
        // as a whole; an absent one inherits it.
        if other.governance.is_some() {
            self.governance = other.governance;
        }
        // `other` is the less trusted layer: it can add confinement, never
        // weaken or replace a requirement this layer already holds.
        self.confinement.fold_less_trusted(&other.confinement);

        // Skills: scalar toggles and health policy are child-wins when
        // non-default. Identity-governance records are an append-only overlay:
        // preserve root-first composition so a child cannot replace inherited
        // lineage, remaps, or aliases with a second authority. Repositories
        // append parent-first, with a child shadowing the same canonical source
        // UUID rather than a merely same-named source. Display names are
        // presentation and may legitimately collide. No removal of inherited
        // sources. Skill resource declarations are an append-only overlay as
        // well: a layer adds to what the layers below it declare, and none
        // is removed. A declaration equal to one already held (the same
        // key, or the same plugin root, document and skills) is kept once;
        // two declarations of one document for different skills both stay,
        // and the skill source joins them.
        let default_skills = crate::skills_config::SkillsConfig::default();
        if other.skills.enabled != default_skills.enabled {
            self.skills.enabled = other.skills.enabled;
        }
        if other.skills.max_injection_bytes != default_skills.max_injection_bytes {
            self.skills.max_injection_bytes = other.skills.max_injection_bytes;
        }
        if other.skills.inventory_threshold != default_skills.inventory_threshold {
            self.skills.inventory_threshold = other.skills.inventory_threshold;
        }
        if other.skills.health_thresholds != default_skills.health_thresholds {
            self.skills.health_thresholds = other.skills.health_thresholds;
        }
        self.skills
            .identity
            .lineage
            .extend(other.skills.identity.lineage);
        self.skills
            .identity
            .remaps
            .extend(other.skills.identity.remaps);
        self.skills
            .identity
            .aliases
            .extend(other.skills.identity.aliases);
        for repo in other.skills.repositories {
            if let Some(existing) = self
                .skills
                .repositories
                .iter_mut()
                .find(|existing| existing.source_uuid == repo.source_uuid)
            {
                *existing = repo;
            } else {
                self.skills.repositories.push(repo);
            }
        }
        for key in other.skills.resources.skills {
            if !self.skills.resources.skills.contains(&key) {
                self.skills.resources.skills.push(key);
            }
        }
        for document in other.skills.resources.shared_documents {
            if !self.skills.resources.shared_documents.contains(&document) {
                self.skills.resources.shared_documents.push(document);
            }
        }

        // Realm sections: OUTER-KEY union, child-wins. A child's `[realm.X]`
        // entry overrides/adds at the realm-id level; the backend/auth/binding
        // sub-maps are NEVER merged across realms, so each section stays intact
        // and the chain walk resolves a binding only within its owning realm
        // (MF-11, preserves the no-inherit-for-backend/auth invariant).
        for (realm_id, section) in other.realm {
            self.realm.insert(realm_id, section);
        }
    }

    fn merge_retry(&mut self, other: &RetryConfig) {
        let defaults = RetryConfig::default();
        if other.max_retries != defaults.max_retries {
            self.retry.max_retries = other.max_retries;
        }
        if other.initial_delay != defaults.initial_delay {
            self.retry.initial_delay = other.initial_delay;
        }
        if other.max_delay != defaults.max_delay {
            self.retry.max_delay = other.max_delay;
        }
        if other.multiplier != defaults.multiplier {
            self.retry.multiplier = other.multiplier;
        }
        if other.call_timeout_override != defaults.call_timeout_override {
            self.retry.call_timeout_override = other.call_timeout_override.clone();
        }
        if other.stream_inactivity_timeout_override != defaults.stream_inactivity_timeout_override {
            self.retry.stream_inactivity_timeout_override =
                other.stream_inactivity_timeout_override.clone();
        }
    }

    fn merge_tools(&mut self, other: &ToolsConfig) {
        let defaults = ToolsConfig::default();
        // Union by server name, child-wins; never remove inherited servers
        // (an empty child list keeps the parent's set — emptiness != removal,
        // no tombstones).
        for server in &other.mcp_servers {
            if let Some(existing) = self
                .tools
                .mcp_servers
                .iter_mut()
                .find(|existing| existing.name == server.name)
            {
                existing.clone_from(server);
            } else {
                self.tools.mcp_servers.push(server.clone());
            }
        }
        if other.default_timeout != defaults.default_timeout {
            self.tools.default_timeout = other.default_timeout;
        }
        if other.tool_timeouts != defaults.tool_timeouts {
            self.tools.tool_timeouts.clone_from(&other.tool_timeouts);
        }
        if other.max_concurrent != defaults.max_concurrent {
            self.tools.max_concurrent = other.max_concurrent;
        }
        if other.builtins_enabled != defaults.builtins_enabled {
            self.tools.builtins_enabled = other.builtins_enabled;
        }
        if other.shell_enabled != defaults.shell_enabled {
            self.tools.shell_enabled = other.shell_enabled;
        }
        if other.comms_enabled != defaults.comms_enabled {
            self.tools.comms_enabled = other.comms_enabled;
        }
        if other.mob_enabled != defaults.mob_enabled {
            self.tools.mob_enabled = other.mob_enabled;
        }
        if other.schedule_enabled != defaults.schedule_enabled {
            self.tools.schedule_enabled = other.schedule_enabled;
        }
        if other.workgraph_enabled != defaults.workgraph_enabled {
            self.tools.workgraph_enabled = other.workgraph_enabled;
        }
        if other.agent_schedules_may_create_sessions != defaults.agent_schedules_may_create_sessions
        {
            self.tools.agent_schedules_may_create_sessions =
                other.agent_schedules_may_create_sessions;
        }
    }

    /// `[agent] budget_warning_threshold` by presence: an explicit value wins
    /// even when it equals the template default, which the value merge
    /// cannot tell from an omitted key. A value outside its range loaded as
    /// the default with a warning and is ignored, so the inherited threshold
    /// stays.
    fn merge_agent_from_toml_presence(&mut self, parsed: &toml::Value) {
        if let Some(threshold) = parsed
            .get("agent")
            .and_then(|agent| agent.get("budget_warning_threshold"))
            .and_then(|threshold| threshold.clone().try_into::<f32>().ok())
            .filter(|threshold| AgentConfig::budget_warning_threshold_applies(*threshold))
        {
            self.agent.budget_warning_threshold = threshold;
        }
    }

    fn merge_tools_from_toml_presence(&mut self, parsed: &toml::Value, layer: &ToolsConfig) {
        let Some(tools) = parsed.get("tools").and_then(toml::Value::as_table) else {
            return;
        };
        // NOTE: `mcp_servers` is deliberately NOT presence-replaced here. It is a
        // union-by-name collection (no tombstones) handled by `merge_tools`
        // (the value-merge); replacing it with only the current layer's servers
        // would drop inherited parent-realm servers when this helper runs on the
        // realm-composition path. The union is presence-correct on its own — a
        // child realm ADDS/overrides servers and can never shed an inherited one.
        if tools.contains_key("default_timeout") {
            self.tools.default_timeout = layer.default_timeout;
        }
        if tools.contains_key("tool_timeouts") {
            self.tools.tool_timeouts.clone_from(&layer.tool_timeouts);
        }
        if tools.contains_key("max_concurrent") {
            self.tools.max_concurrent = layer.max_concurrent;
        }
        if tools.contains_key("builtins_enabled") {
            self.tools.builtins_enabled = layer.builtins_enabled;
        }
        if tools.contains_key("shell_enabled") {
            self.tools.shell_enabled = layer.shell_enabled;
        }
        if tools.contains_key("comms_enabled") {
            self.tools.comms_enabled = layer.comms_enabled;
        }
        if tools.contains_key("mob_enabled") {
            self.tools.mob_enabled = layer.mob_enabled;
        }
        if tools.contains_key("schedule_enabled") {
            self.tools.schedule_enabled = layer.schedule_enabled;
        }
        if tools.contains_key("workgraph_enabled") {
            self.tools.workgraph_enabled = layer.workgraph_enabled;
        }
        if tools.contains_key("agent_schedules_may_create_sessions") {
            self.tools.agent_schedules_may_create_sessions =
                layer.agent_schedules_may_create_sessions;
        }
    }

    fn merge_retry_from_toml_presence(&mut self, parsed: &toml::Value, layer: &RetryConfig) {
        let Some(retry) = parsed.get("retry").and_then(toml::Value::as_table) else {
            return;
        };
        if retry.contains_key("max_retries") {
            self.retry.max_retries = layer.max_retries;
        }
        if retry.contains_key("initial_delay") {
            self.retry.initial_delay = layer.initial_delay;
        }
        if retry.contains_key("max_delay") {
            self.retry.max_delay = layer.max_delay;
        }
        if retry.contains_key("multiplier") {
            self.retry.multiplier = layer.multiplier;
        }
        if retry.contains_key("call_timeout") {
            self.retry.call_timeout_override = layer.call_timeout_override.clone();
        }
        if retry.contains_key("stream_inactivity_timeout") {
            self.retry.stream_inactivity_timeout_override =
                layer.stream_inactivity_timeout_override.clone();
        }
    }

    fn merge_provider_tools_from_toml_presence(
        &mut self,
        parsed: &toml::Value,
        layer: &ProviderToolsConfig,
    ) {
        let Some(pt) = parsed.get("provider_tools").and_then(toml::Value::as_table) else {
            return;
        };
        if let Some(anthropic) = pt.get("anthropic").and_then(toml::Value::as_table)
            && anthropic.contains_key("web_search")
        {
            self.provider_tools.anthropic.web_search = layer.anthropic.web_search;
        }
        if let Some(openai) = pt.get("openai").and_then(toml::Value::as_table)
            && openai.contains_key("web_search")
        {
            self.provider_tools.openai.web_search = layer.openai.web_search;
        }
        if let Some(gemini) = pt.get("gemini").and_then(toml::Value::as_table)
            && gemini.contains_key("google_search")
        {
            self.provider_tools.gemini.google_search = layer.gemini.google_search;
        }
    }

    fn merge_self_hosted_from_toml_presence(
        &mut self,
        parsed: &toml::Value,
        layer: &SelfHostedConfig,
    ) {
        let Some(self_hosted) = parsed.get("self_hosted").and_then(toml::Value::as_table) else {
            return;
        };

        // Presence-based: a layer adopts `default_model` only when it declares
        // one, otherwise the inherited explicit default is preserved (it is the
        // typed self-hosted default owner, not a re-derived key-order artifact).
        if self_hosted.contains_key("default_model") {
            self.self_hosted.default_model = layer.default_model.clone();
        }

        if let Some(servers) = self_hosted.get("servers").and_then(toml::Value::as_table) {
            if servers.is_empty() {
                self.self_hosted.servers.clear();
                self.self_hosted.models.clear();
            } else {
                let mut merged_servers = self.self_hosted.servers.clone();
                for (server_id, server_value) in servers {
                    let Some(server_table) = server_value.as_table() else {
                        continue;
                    };
                    let mut merged = self
                        .self_hosted
                        .servers
                        .get(server_id)
                        .cloned()
                        .unwrap_or_default();
                    let Some(server_layer) = layer.servers.get(server_id) else {
                        continue;
                    };
                    if server_table.contains_key("transport") {
                        merged.transport = server_layer.transport;
                    }
                    if server_table.contains_key("base_url") {
                        merged.base_url = server_layer.base_url.clone();
                    }
                    if server_table.contains_key("api_style") {
                        merged.api_style = server_layer.api_style;
                    }
                    merged_servers.insert(server_id.clone(), merged);
                }
                self.self_hosted.servers = merged_servers;
            }
        }

        if let Some(models) = self_hosted.get("models").and_then(toml::Value::as_table) {
            if models.is_empty() {
                self.self_hosted.models.clear();
            } else {
                let mut merged_models = self.self_hosted.models.clone();
                for (model_id, model_value) in models {
                    let Some(model_table) = model_value.as_table() else {
                        continue;
                    };
                    let mut merged = self
                        .self_hosted
                        .models
                        .get(model_id)
                        .cloned()
                        .unwrap_or_default();
                    let Some(model_layer) = layer.models.get(model_id) else {
                        continue;
                    };
                    if model_table.contains_key("server") {
                        merged.server = model_layer.server.clone();
                    }
                    if model_table.contains_key("remote_model") {
                        merged.remote_model = model_layer.remote_model.clone();
                    }
                    if model_table.contains_key("display_name") {
                        merged.display_name = model_layer.display_name.clone();
                    }
                    if model_table.contains_key("family") {
                        merged.family = model_layer.family.clone();
                    }
                    if model_table.contains_key("tier") {
                        merged.tier = model_layer.tier;
                    }
                    if model_table.contains_key("context_window") {
                        merged.context_window = model_layer.context_window;
                    }
                    if model_table.contains_key("max_input_tokens") {
                        merged.max_input_tokens = model_layer.max_input_tokens;
                    }
                    if model_table.contains_key("max_output_tokens") {
                        merged.max_output_tokens = model_layer.max_output_tokens;
                    }
                    if model_table.contains_key("vision") {
                        merged.vision = model_layer.vision;
                    }
                    if model_table.contains_key("image_tool_results") {
                        merged.image_tool_results = model_layer.image_tool_results;
                    }
                    if model_table.contains_key("inline_video") {
                        merged.inline_video = model_layer.inline_video;
                    }
                    if model_table.contains_key("supports_temperature") {
                        merged.supports_temperature = model_layer.supports_temperature;
                    }
                    if model_table.contains_key("supports_thinking") {
                        merged.supports_thinking = model_layer.supports_thinking;
                    }
                    if model_table.contains_key("supports_reasoning") {
                        merged.supports_reasoning = model_layer.supports_reasoning;
                    }
                    if model_table.contains_key("supports_web_search") {
                        merged.supports_web_search = model_layer.supports_web_search;
                    }
                    if model_table.contains_key("call_timeout_secs") {
                        merged.call_timeout_secs = model_layer.call_timeout_secs;
                    }
                    if model_table.contains_key("stream_inactivity_timeout_secs") {
                        merged.stream_inactivity_timeout_secs =
                            model_layer.stream_inactivity_timeout_secs;
                    }
                    if model_table.contains_key("reasoning_effort_levels") {
                        merged.reasoning_effort_levels =
                            model_layer.reasoning_effort_levels.clone();
                    }
                    merged_models.insert(model_id.clone(), merged);
                }
                self.self_hosted.models = merged_models;
            }
        }
    }

    fn merge_skills_from_toml_presence(
        &mut self,
        parsed: &toml::Value,
        layer: &crate::skills_config::SkillsConfig,
    ) {
        let Some(skills) = parsed.get("skills").and_then(toml::Value::as_table) else {
            return;
        };
        // Presence-based policy: a child realm wins even when it sets a scalar
        // or the health-threshold bundle back to its struct default (e.g.
        // re-enabling `skills.enabled` that a parent disabled). The `!= default`
        // value-merge in `Config::merge` cannot see a value-equals-default
        // override; the explicit raw key can.
        if skills.contains_key("enabled") {
            self.skills.enabled = layer.enabled;
        }
        if skills.contains_key("max_injection_bytes") {
            self.skills.max_injection_bytes = layer.max_injection_bytes;
        }
        if skills.contains_key("inventory_threshold") {
            self.skills.inventory_threshold = layer.inventory_threshold;
        }
        if skills.contains_key("health_thresholds") {
            self.skills.health_thresholds = layer.health_thresholds;
        }
    }

    /// Apply environment variable overrides
    pub fn apply_env_overrides(&mut self) -> Result<(), ConfigError> {
        self.apply_env_overrides_from(|key| std::env::var(key).ok())
    }

    /// Apply environment variable overrides (secrets only) using an explicit env provider.
    ///
    /// This exists primarily to make tests deterministic without mutating the process-wide
    /// environment (which is unsafe in multi-threaded programs on Unix).
    #[doc(hidden)]
    pub fn apply_env_overrides_from<F>(&mut self, _env: F) -> Result<(), ConfigError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        // Plan §6.9 deleted the legacy `config.provider = ProviderConfig::X
        // { api_key }` path. Env-var-based credentials are now read at
        // resolve time through `ResolverEnvironment::env_lookup` applied
        // to `CredentialSourceSpec::Env` inside the provider runtime
        // registry — there is no longer a mutable in-memory field on
        // `Config` that env vars write into. This method is retained as
        // a no-op so callers compile through 0.6.0; it will be deleted
        // once surfaces drop the apply_env_overrides call entirely.
        Ok(())
    }

    /// Apply CLI argument overrides.
    ///
    /// - Explicit CLI flags override scalar runtime knobs. The budget flags
    ///   override the enforced `[limits]` dimensions read by
    ///   [`Config::budget_limits`], never the legacy `[budget]` table, which
    ///   no runtime enforces.
    /// - `override_config` applies RFC 7396 JSON merge-patch semantics.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn apply_cli_overrides(&mut self, cli: CliOverrides) {
        if let Some(model) = cli.model {
            self.agent.model = model;
        }
        if let Some(tokens) = cli.max_tokens {
            self.limits.budget = Some(tokens);
        }
        if let Some(duration) = cli.max_duration {
            self.limits.max_duration = Some(duration);
        }
        if let Some(calls) = cli.max_tool_calls {
            self.limits.max_tool_calls = Some(calls);
        }
        // Apply JSON merge patch override if present
        if let Some(delta) = cli.override_config {
            let mut value = serde_json::to_value(&self).unwrap_or_default();
            crate::config_store::merge_patch(&mut value, delta.0);
            if let Ok(updated) = serde_json::from_value(value) {
                *self = updated;
            }
        }
        // The operator's `--confinement*` flags replace every document's
        // `[confinement]` for every launch kind of this process.
        if let Some(selection) = cli.confinement {
            self.confinement = crate::ConfinementConfig::for_all(selection);
        }
    }
}

impl Config {
    /// Refuse a realm-level `[agent] provider_params` table.
    ///
    /// [`AgentConfig::provider_params`] is the per-session carrier that
    /// `AgentBuilder::provider_params` fills from a build's typed override. No
    /// build path reads it off the realm `Config`, and `Config::merge` does
    /// not carry it between layers, so a realm document that sets it would
    /// parse fail-closed and then be silently ignored - the exact trap for an
    /// operator hunting for a fleet-wide Anthropic cache policy. Until a realm
    /// default is wired end to end, this is a typed configuration error that
    /// names the carrier that does reach the request. Crate-private: it is an
    /// ingress check on the three config load paths, not a host API.
    pub(crate) fn reject_unwired_agent_provider_params(&self) -> Result<(), ConfigError> {
        if self.agent.provider_params.serializes_empty() {
            return Ok(());
        }
        Err(ConfigError::Validation(
            "[agent] provider_params is not applied to any session: realm config carries no \
             provider-params default. Set provider_params on the mob profile, the create-session \
             request, or AgentBuildConfig instead, nesting provider knobs under provider_tag \
             (for example provider_params = { provider_tag = { provider = \"anthropic\", \
             cache_control = \"disabled\" } })"
                .to_string(),
        ))
    }

    /// Return only caller-configured per-turn output limits.
    ///
    /// Embedded template defaults are intentionally excluded: factories use
    /// this presence witness to distinguish an explicit pin from an unset
    /// value that should be resolved against the active model's capabilities.
    pub fn configured_max_tokens(&self) -> Option<u32> {
        self.max_tokens
            .or(self.agent.max_tokens_per_turn)
            .filter(|value| *value > 0)
    }

    /// Resolve the operative top-level per-turn output-token limit.
    ///
    /// Precedence: explicit `max_tokens` → embedded template `max_tokens` →
    /// the agent's [`AgentConfig::resolved_max_tokens_per_turn`]. Keeping the
    /// field `Option` (rather than materializing a default) is what lets realm
    /// inheritance distinguish an unset child (inherit the parent) from a child
    /// that explicitly pins the default (override the parent).
    pub fn resolved_max_tokens(&self) -> u32 {
        self.max_tokens
            .or_else(|| template_defaults().max_tokens)
            .filter(|value| *value > 0)
            .unwrap_or_else(|| self.agent.resolved_max_tokens_per_turn())
    }

    /// [`validate`](Self::validate) for a config about to replace the
    /// document whose own `tools.mcp_servers` are `persisted_servers`, plus
    /// the checks that apply to writes only. Realm MCP servers are literal:
    /// a new or changed `tools.mcp_servers` entry holding an environment
    /// reference (`${`) is refused with
    /// [`ConfigError::RealmMcpServerEnvReference`]. An entry is unchanged
    /// only when `persisted_servers` holds the same whole typed definition
    /// (name included), so a renamed or copied entry is new. An unchanged
    /// legacy entry does not block the write; resolving the MCP set still
    /// refuses it. Loading does not run this check.
    pub fn validate_for_write(
        &self,
        catalog: crate::model_profile::ModelCatalog,
        persisted_servers: &[crate::mcp_config::McpServerConfig],
    ) -> Result<(), ConfigError> {
        self.validate(catalog)?;
        crate::mcp_config::reject_new_realm_server_env_references(
            &self.tools.mcp_servers,
            persisted_servers,
        )?;
        Ok(())
    }

    /// Validate configuration invariants.
    ///
    /// Called after loading and after persisting. Checks:
    /// - No `"*"` wildcards in allowlists
    /// - Every concrete provider key is present and non-empty
    /// - Resolved defaults are valid
    /// - The effective model registry (custom + self-hosted entries merged
    ///   over the injected catalog) constructs without conflicts
    pub fn validate(&self, catalog: crate::model_profile::ModelCatalog) -> Result<(), ConfigError> {
        self.reject_unwired_agent_provider_params()?;
        // An unsupported mandatory hook topology is rejected before the
        // configuration activates, never discovered as a run failure.
        crate::hooks::validate_hook_activation(&self.hooks.entries)
            .map_err(|error| ConfigError::Validation(error.to_string()))?;
        self.model_fallback.validate()?;
        if let Some(governance) = &self.governance {
            governance.validate()?;
        }
        self.rest.validate()?;
        if self.max_tokens == Some(0) {
            return Err(ConfigError::Validation(
                "max_tokens must be greater than 0 when set".to_string(),
            ));
        }
        if self.agent.max_tokens_per_turn == Some(0) {
            return Err(ConfigError::Validation(
                "agent.max_tokens_per_turn must be greater than 0 when set".to_string(),
            ));
        }
        if self.budget.max_tokens == Some(0) {
            return Err(ConfigError::Validation(
                "budget.max_tokens must be greater than 0 when set".to_string(),
            ));
        }
        if self.limits.budget == Some(0) {
            return Err(ConfigError::Validation(
                "limits.budget must be greater than 0 when set".to_string(),
            ));
        }
        if self.limits.max_sessions == Some(0) {
            return Err(ConfigError::Validation(
                "limits.max_sessions must be greater than 0 when set".to_string(),
            ));
        }
        // A zero turn ceiling would terminalize every turn before its first
        // LLM call. That is a configuration mistake, not a way to express "no
        // turns allowed", so it fails closed at load rather than producing a
        // fleet of instantly-dead turns.
        if self.limits.max_turn_duration == Some(Duration::ZERO) {
            return Err(ConfigError::Validation(
                "limits.max_turn_duration must be greater than 0 when set".to_string(),
            ));
        }
        // A zero stream-inactivity window would stall every model call before
        // its first event. `"disabled"` is the way to turn the watchdog off.
        // A short nonzero window still loads (configs that set one load
        // today); see `RetryConfig::stream_inactivity_timeout_override`.
        if matches!(
            self.retry.stream_inactivity_timeout_override,
            CallTimeoutOverride::Value(window) if window.is_zero()
        ) {
            return Err(ConfigError::Validation(
                "retry.stream_inactivity_timeout must be greater than 0 when set; use \"disabled\" \
                 to turn the stream-inactivity watchdog off"
                    .to_string(),
            ));
        }
        if self.compaction.auto_compact_threshold == 0 {
            return Err(ConfigError::Validation(
                "compaction.auto_compact_threshold must be greater than 0".to_string(),
            ));
        }
        if self.compaction.max_request_bytes == Some(0) {
            return Err(ConfigError::Validation(
                "compaction.max_request_bytes must be greater than 0 when set".to_string(),
            ));
        }
        if self.compaction.recent_turn_budget == 0 {
            return Err(ConfigError::Validation(
                "compaction.recent_turn_budget must be greater than 0".to_string(),
            ));
        }
        if self.compaction.max_summary_tokens == 0 {
            return Err(ConfigError::Validation(
                "compaction.max_summary_tokens must be greater than 0".to_string(),
            ));
        }
        if self.compaction.min_turns_between_compactions == 0 {
            return Err(ConfigError::Validation(
                "compaction.min_turns_between_compactions must be greater than 0".to_string(),
            ));
        }
        if self.compaction.history_retained_rewrites == 0 {
            return Err(ConfigError::Validation(
                "compaction.history_retained_rewrites must be greater than 0".to_string(),
            ));
        }

        // Plan §6.9 deleted the per-provider config enum block, so
        // there is no longer a nominal conflict between the legacy
        // inline api_key/base_url fields and the shared
        // `config.providers.{base_urls,api_keys}` maps. Those maps stay
        // (scheduled for deletion in §6.10) and are consumed directly.

        crate::model_registry::ModelRegistry::from_config(self, catalog)?;

        Ok(())
    }
}

/// CLI argument overrides
#[derive(Debug, Clone, Default)]
pub struct CliOverrides {
    pub model: Option<String>,
    /// Agent-lifetime token budget; overrides `limits.budget`.
    pub max_tokens: Option<u64>,
    /// Agent-lifetime wall-clock ceiling; overrides `limits.max_duration`.
    pub max_duration: Option<Duration>,
    /// Agent-lifetime tool-call ceiling; overrides `limits.max_tool_calls`.
    pub max_tool_calls: Option<usize>,
    /// Arbitrary configuration overrides via JSON merge patch
    pub override_config: Option<ConfigDelta>,
    /// The operator's process confinement selection (`--confinement*`
    /// flags); replaces `[confinement]` for every launch kind.
    pub confinement: Option<crate::LaunchConfinement>,
}

/// Canonical default for the structured-output validation retry budget.
///
/// This is the single owner of the default value. Surfaces (RPC/REST/MCP) and
/// build options carry `Option<u32>` intent (`None` = inherit) and resolve
/// against this owner at the `AgentFactory` seam — they must not define their
/// own default constant.
pub fn default_structured_output_retries() -> u32 {
    2
}

/// Default maximum number of agent-loop turns before a forced stop.
///
/// Canonical owner of the turn-cap default: the agent loop reads this when
/// [`AgentConfig::max_turns`] is `None` rather than inventing a literal at the
/// run-loop seam.
pub const DEFAULT_MAX_TURNS: u32 = 100;

/// Final fallback for the per-turn output-token limit when neither the config
/// nor the embedded template provides one. Materialized at point-of-use only;
/// the config fields stay `Option` so realm inheritance keeps presence
/// semantics (see [`Config::max_tokens`] / [`AgentConfig::max_tokens_per_turn`]).
pub const DEFAULT_MAX_TOKENS_PER_TURN: u32 = 16384;

/// Agent behavior configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// System prompt to prepend
    pub system_prompt: Option<String>,
    /// Path to system prompt file (alternative to inline system_prompt)
    pub system_prompt_file: Option<PathBuf>,
    /// Optional tool usage instructions appended to system prompt
    pub tool_instructions: Option<String>,
    /// Model identifier (provider-specific)
    pub model: String,
    /// Maximum tokens to generate per turn.
    ///
    /// `None` means "inherit / use the template default"; an explicit value is
    /// an override that wins over an inherited parent realm value. Resolve the
    /// operative value via [`AgentConfig::resolved_max_tokens_per_turn`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_per_turn: Option<u32>,
    /// Temperature for sampling
    pub temperature: Option<f32>,
    /// Fraction of each budget limit (tokens, tool calls, time) at which the
    /// agent emits one early `BudgetWarning`, before the limit is reached.
    /// Takes effect in `(0, 1]`; `1.0` keeps only the warning at the limit.
    /// A persisted value outside that range loads as the default, with
    /// [`ConfigWarning::OutOfRangeBudgetWarningThreshold`].
    pub budget_warning_threshold: f32,
    /// Maximum turns before forced stop
    pub max_turns: Option<u32>,
    /// Typed provider parameter carrier (explicit overrides + build-derived
    /// provider-native tool defaults).
    ///
    /// Parsed FAIL-CLOSED at config ingress: a malformed or unknown-keyed
    /// provider-params shape is rejected when the config is read, never
    /// deferred to the first LLM call. The explicit `params` half is
    /// persisted; `tool_defaults` is `#[serde(skip)]` inside the carrier and
    /// re-derived on every build (including resume) from
    /// `Config.provider_tools` + `ModelProfile.supports_web_search`, so config
    /// changes (e.g. disabling web search) take effect immediately on resumed
    /// sessions. The per-turn effective params come from the carrier's typed
    /// field-wise merge ([`ProviderParamsCarrier::effective_params`]).
    ///
    /// On the realm [`Config`] (`[agent]` in `.rkat/config.toml`) this field
    /// has no consumer, so a realm document that sets it is refused at ingress
    /// by the crate-private `Config::reject_unwired_agent_provider_params`
    /// instead of being silently ignored; per-profile / per-request
    /// `provider_params` is the
    /// carrier that reaches the request.
    ///
    /// [`ProviderParamsCarrier::effective_params`]: crate::lifecycle::run_primitive::ProviderParamsCarrier::effective_params
    #[serde(
        default,
        skip_serializing_if = "crate::lifecycle::run_primitive::ProviderParamsCarrier::serializes_empty"
    )]
    pub provider_params: crate::lifecycle::run_primitive::ProviderParamsCarrier,
    /// Build-derived narrow-only provider-native tool policy.
    #[serde(skip)]
    pub provider_native_tools: crate::ProviderNativeToolPolicy,
    /// Output schema for structured output extraction.
    ///
    /// A per-build setting: the factory takes it from the build's
    /// `output_schema`, never from a realm config, so `[agent] output_schema`
    /// in a realm document applies to no session and loads with
    /// [`ConfigWarning::UnappliedAgentOutputSchema`].
    ///
    /// When set, every request shows the model the schema, and a final reply
    /// that already validates becomes the structured output. Otherwise the
    /// agent performs an extraction turn after completing the agentic work,
    /// forcing the LLM to output validated JSON. The main response text
    /// remains the committed agentic output; structured output is populated on
    /// success, extraction error details on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<OutputSchema>,
    /// Maximum retries for structured output validation failures.
    #[serde(default = "default_structured_output_retries")]
    pub structured_output_retries: u32,
    /// Custom prompt for the structured output extraction turn.
    ///
    /// When `output_schema` is set, this prompt is sent as a user message
    /// after the agentic loop to elicit schema-valid JSON. Defaults to a
    /// built-in prompt if `None`. A realm's `[agent] extraction_prompt` sets
    /// it for every agent the factory builds from that config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_prompt: Option<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        let defaults = template_defaults();
        let agent = defaults.agent.as_ref();
        Self {
            system_prompt: None,
            system_prompt_file: None,
            tool_instructions: None,
            model: agent.and_then(|cfg| cfg.model.clone()).unwrap_or_default(),
            provider_native_tools: crate::ProviderNativeToolPolicy::Inherit,
            // `None` = inherit / resolve the template default at point-of-use
            // (see [`AgentConfig::resolved_max_tokens_per_turn`]); never
            // materialize a concrete default into the field (presence semantics).
            max_tokens_per_turn: None,
            temperature: None,
            budget_warning_threshold: agent
                .and_then(|cfg| cfg.budget_warning_threshold)
                .unwrap_or_default(),
            max_turns: None,
            provider_params: crate::lifecycle::run_primitive::ProviderParamsCarrier::default(),
            output_schema: None,
            structured_output_retries: default_structured_output_retries(),
            extraction_prompt: None,
        }
    }
}

impl AgentConfig {
    /// Resolve the operative per-turn output-token limit.
    ///
    /// Precedence: explicit field → embedded template → [`DEFAULT_MAX_TOKENS_PER_TURN`].
    /// A `Some(0)` is rejected by [`Config::validate`], so it never reaches here.
    pub fn resolved_max_tokens_per_turn(&self) -> u32 {
        self.max_tokens_per_turn
            .or_else(|| {
                template_defaults()
                    .agent
                    .as_ref()
                    .and_then(|cfg| cfg.max_tokens_per_turn)
            })
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_MAX_TOKENS_PER_TURN)
    }

    /// Whether a `budget_warning_threshold` takes effect: one in `(0, 1]`.
    fn budget_warning_threshold_applies(threshold: f32) -> bool {
        threshold > 0.0 && threshold <= 1.0
    }

    /// Load normalization for `[agent]`: a `budget_warning_threshold` outside
    /// `(0, 1]` loads as the default. Releases through 0.9.0 never read the
    /// key, so documents they wrote may hold any value.
    fn normalize_persisted(&mut self) -> Option<ConfigWarning> {
        if Self::budget_warning_threshold_applies(self.budget_warning_threshold) {
            return None;
        }
        self.budget_warning_threshold = Self::default().budget_warning_threshold;
        Some(ConfigWarning::OutOfRangeBudgetWarningThreshold)
    }
}

/// Presentation defaults for surface-owned renderings.
// Default is all-empty: empty per-provider defaults mean "inherit from the
// injected model catalog". Core owns no provider data, so it cannot (and
// must not) pre-populate these; surfaces resolve empty entries through the
// catalog's per-provider defaults and global default at build time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct PresentationConfig {
    pub html: HtmlPresentationConfig,
}

/// Defaults for CLI HTML output mode.
///
/// This config controls template selection only. It does not enable HTML output
/// for ordinary runs; surfaces must request the HTML presentation explicitly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HtmlPresentationConfig {
    pub default_template: String,
    pub templates: BTreeMap<String, HtmlTemplateConfig>,
}

impl Default for HtmlPresentationConfig {
    fn default() -> Self {
        Self {
            default_template: "polished".to_string(),
            templates: BTreeMap::new(),
        }
    }
}

/// User-defined HTML output template.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct HtmlTemplateConfig {
    pub path: Option<PathBuf>,
    pub body: Option<String>,
}

/// Model defaults by provider, plus user-defined custom model registry
/// entries (`[models.<id>]` tables).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ModelDefaults {
    pub anthropic: String,
    pub openai: String,
    pub gemini: String,
    /// User-defined model registry entries keyed by model id.
    ///
    /// TOML form: `[models.<id>]` tables alongside the per-provider default
    /// strings. Each entry is merged into the effective [`crate::ModelRegistry`]
    /// by `ModelRegistry::from_config`, the single owner that feeds provider
    /// inference, compaction scaling, capability gates, and call timeouts.
    #[serde(flatten)]
    pub custom: BTreeMap<String, CustomModelConfig>,
}

/// User-defined model registry entry (`[models.<id>]` in `config.toml` or a
/// mob definition).
///
/// Declares an uncatalogued model that an API provider serves so a single
/// definition feeds provider inference, compaction scaling, capability gates,
/// and call timeouts through the effective [`crate::ModelRegistry`].
///
/// Capability flags are conservative when omitted: an undeclared capability is
/// treated as absent rather than guessed from the model name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CustomModelConfig {
    /// Typed provider that serves this model. Parsed fail-closed at config
    /// ingress: unknown provider names reject the entry.
    pub provider: crate::Provider,
    /// Human-readable display name. Defaults to the model id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Model context window in tokens (drives compaction scaling).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Separate input-token ceiling, independent of the shared context window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u32>,
    /// Maximum output tokens per call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// Whether the model accepts image input. Conservative default: false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    /// Whether the model supports provider-native web search tools.
    /// Conservative default: false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_search: Option<bool>,
    /// Default call timeout in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_timeout_secs: Option<u64>,
}

/// Default shell program
pub const DEFAULT_SHELL_PROGRAM: &str = "nu";
/// Default shell timeout in seconds
pub const DEFAULT_SHELL_TIMEOUT_SECS: u64 = 30;
/// Default shell security mode
pub const DEFAULT_SHELL_SECURITY_MODE: SecurityMode = SecurityMode::Unrestricted;
/// Default per-stream cap, in characters, on shell output returned to the
/// model: about 10K tokens of code or log text. Output beyond it keeps its
/// head and tail with an omission marker in the middle.
pub const DEFAULT_SHELL_MAX_OUTPUT_CHARS: usize = 40_000;

/// Shell defaults configured at the config layer.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(default)]
pub struct ShellDefaults {
    pub program: String,
    pub timeout_secs: u64,
    /// Security mode: unrestricted, allow_list, deny_list
    pub security_mode: SecurityMode,
    /// Patterns for allow/deny lists (glob format)
    pub security_patterns: Vec<String>,
    /// Cap, in characters, on shell stdout returned to the model by
    /// foreground calls and background jobs (stderr gets half). Longer output
    /// keeps its head and tail with an omission marker between them.
    pub max_output_chars: usize,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ShellDefaultsSeed {
    program: Option<String>,
    timeout_secs: Option<u64>,
    max_output_chars: Option<usize>,
    security_mode: Option<SecurityMode>,
    security_patterns: Option<Vec<String>>,
    #[serde(alias = "allowlist")]
    allowlist: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for ShellDefaults {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let seed = ShellDefaultsSeed::deserialize(deserializer)?;
        let mut defaults = ShellDefaults::default();

        if let Some(program) = seed.program {
            defaults.program = program;
        }
        if let Some(timeout_secs) = seed.timeout_secs {
            defaults.timeout_secs = timeout_secs;
        }
        if let Some(max_output_chars) = seed.max_output_chars {
            defaults.max_output_chars = max_output_chars;
        }
        if let Some(security_mode) = seed.security_mode {
            defaults.security_mode = security_mode;
        }
        if let Some(security_patterns) = seed.security_patterns.or(seed.allowlist.clone()) {
            defaults.security_patterns = security_patterns;
        }

        if seed.security_mode.is_none() && seed.allowlist.is_some() {
            defaults.security_mode = SecurityMode::AllowList;
        }

        Ok(defaults)
    }
}

impl Default for ShellDefaults {
    fn default() -> Self {
        let defaults = template_defaults();
        let shell = defaults.shell.as_ref();
        Self {
            program: shell
                .and_then(|cfg| cfg.program.clone())
                .unwrap_or_else(|| DEFAULT_SHELL_PROGRAM.to_string()),
            timeout_secs: shell
                .and_then(|cfg| cfg.timeout_secs)
                .unwrap_or(DEFAULT_SHELL_TIMEOUT_SECS),
            security_mode: shell
                .and_then(|cfg| cfg.security_mode)
                .unwrap_or(DEFAULT_SHELL_SECURITY_MODE),
            security_patterns: shell
                .and_then(|cfg| cfg.security_patterns.clone())
                .unwrap_or_default(),
            max_output_chars: shell
                .and_then(|cfg| cfg.max_output_chars)
                .unwrap_or(DEFAULT_SHELL_MAX_OUTPUT_CHARS),
        }
    }
}

const CONFIG_TEMPLATE_TOML: &str = include_str!("config_template.toml");

#[derive(Debug, Deserialize)]
struct TemplateAgentDefaults {
    model: Option<String>,
    max_tokens_per_turn: Option<u32>,
    budget_warning_threshold: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct TemplateShellDefaults {
    program: Option<String>,
    timeout_secs: Option<u64>,
    security_mode: Option<SecurityMode>,
    security_patterns: Option<Vec<String>>,
    max_output_chars: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct TemplateDefaults {
    agent: Option<TemplateAgentDefaults>,
    shell: Option<TemplateShellDefaults>,
    max_tokens: Option<u32>,
}

impl TemplateDefaults {
    fn empty() -> Self {
        Self {
            agent: None,
            shell: None,
            max_tokens: None,
        }
    }
}

fn template_defaults() -> &'static TemplateDefaults {
    static DEFAULTS: OnceLock<TemplateDefaults> = OnceLock::new();
    DEFAULTS.get_or_init(|| {
        toml::from_str(CONFIG_TEMPLATE_TOML).unwrap_or_else(|e| {
            // This is an embedded resource, so it really shouldn't fail in production
            // but we avoid panic! to satisfy lint policies.
            tracing::error!("Invalid config template defaults: {}", e);
            TemplateDefaults::empty()
        })
    })
}

/// Paths for session and task persistence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct StoreConfig {
    pub sessions_path: Option<PathBuf>,
    pub tasks_path: Option<PathBuf>,
    /// Directory for the realm-scoped session database (server surfaces).
    pub database_dir: Option<PathBuf>,
}

// Plan §6.10 deleted `ProviderSettings` entirely. Per-provider api keys
// and base URLs now live exclusively in `[realm.<id>]` config blocks
// (programmatically constructed via `RealmConfigSection::from_inline_api_keys`
// for surfaces that receive credentials at bootstrap).

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum SelfHostedTransport {
    #[default]
    #[serde(alias = "openai_compatible")]
    OpenAiCompatible,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum SelfHostedApiStyle {
    Responses,
    #[default]
    ChatCompletions,
}

/// Self-hosted server connection target.
///
/// Carries connection/transport facts only. Credentials have exactly one
/// owner: the realm auth profile selected via `auth_binding` or a realm
/// default binding. The legacy `bearer_token` / `bearer_token_env` fields are
/// gone and `deny_unknown_fields` rejects them (and any other unknown key) at
/// config parse with a typed [`ConfigError::Parse`] instead of silently
/// tolerating dead credential material in config files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SelfHostedServerConfig {
    pub transport: SelfHostedTransport,
    pub base_url: String,
    pub api_style: SelfHostedApiStyle,
}

impl Default for SelfHostedServerConfig {
    fn default() -> Self {
        Self {
            transport: SelfHostedTransport::OpenAiCompatible,
            base_url: String::new(),
            api_style: SelfHostedApiStyle::ChatCompletions,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(default)]
pub struct SelfHostedModelConfig {
    pub server: String,
    pub remote_model: String,
    pub display_name: String,
    pub family: String,
    pub tier: ModelTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Separate input-token ceiling, independent of the shared context window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    pub vision: bool,
    pub image_tool_results: bool,
    pub inline_video: bool,
    pub supports_temperature: bool,
    pub supports_thinking: bool,
    pub supports_reasoning: bool,
    /// Whether the model supports provider-native web search tools.
    #[serde(default)]
    pub supports_web_search: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_timeout_secs: Option<u64>,
    /// This model's stream-inactivity watchdog window in seconds: how long
    /// its stream may stay silent (a long prefill, for example) before the
    /// call is aborted as stalled. Omitted keeps the global window; an
    /// explicit `[retry] stream_inactivity_timeout` still wins. Config
    /// validation refuses a window below
    /// [`crate::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT`] (60 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_inactivity_timeout_secs: Option<u64>,
    /// The reasoning effort levels the operator declares this model accepts
    /// (for example `["low", "medium", "high"]`), for the provider-neutral
    /// `reasoning_effort` option: a self-hosted server publishes no list of
    /// its own, so the operator's declaration is the only statement of the
    /// levels. Omitted declares none. An empty list declares that the model
    /// takes no effort level. Declaring levels requires
    /// `supports_reasoning = true`; config validation refuses a declaration
    /// without it. The effective model registry holds each declared level
    /// once, from `none` to `max`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort_levels: Option<Vec<crate::model_profile::capabilities::EffortLevel>>,
}

impl SelfHostedModelConfig {
    /// The declared reasoning effort levels as the effective model registry
    /// holds them: each level once, from `none` to `max`. A declaration on a
    /// model that does not declare `supports_reasoning` is refused, an empty
    /// one included: the operator stated levels for a model the same entry
    /// says takes no reasoning control.
    pub(crate) fn declared_reasoning_effort_levels(
        &self,
        model_id: &str,
    ) -> Result<Option<Vec<crate::model_profile::capabilities::EffortLevel>>, ConfigError> {
        let Some(levels) = self.reasoning_effort_levels.as_ref() else {
            return Ok(None);
        };
        if !self.supports_reasoning {
            return Err(ConfigError::Validation(format!(
                "self_hosted.models.{model_id}.reasoning_effort_levels is declared, but the \
                 model does not declare supports_reasoning = true; reasoning effort levels can \
                 be declared only for a model that supports reasoning"
            )));
        }
        let levels: std::collections::BTreeSet<_> = levels.iter().copied().collect();
        Ok(Some(levels.into_iter().collect()))
    }
}

impl Default for SelfHostedModelConfig {
    fn default() -> Self {
        Self {
            server: String::new(),
            remote_model: String::new(),
            display_name: String::new(),
            family: String::new(),
            tier: ModelTier::Supported,
            context_window: None,
            max_input_tokens: None,
            max_output_tokens: None,
            vision: false,
            image_tool_results: false,
            inline_video: false,
            supports_temperature: true,
            supports_thinking: false,
            supports_reasoning: false,
            supports_web_search: false,
            call_timeout_secs: None,
            stream_inactivity_timeout_secs: None,
            reasoning_effort_levels: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default, JsonSchema)]
#[serde(default)]
pub struct SelfHostedConfig {
    pub servers: BTreeMap<String, SelfHostedServerConfig>,
    pub models: BTreeMap<String, SelfHostedModelConfig>,
    /// The model id (key into [`Self::models`]) that is the canonical
    /// self-hosted default.
    ///
    /// The config owns its own default — it is a declared choice, never a
    /// `BTreeMap` key-order artifact. When more than one model is configured
    /// this MUST be set (and reference a configured model), otherwise the
    /// registry fails closed. With exactly one configured model the default is
    /// unambiguous and may be omitted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

// ---------------------------------------------------------------------------
// Provider-native tool defaults
// ---------------------------------------------------------------------------

/// Per-provider defaults for provider-native tools (web search, etc.).
///
/// These defaults are resolved at factory build time and injected as the
/// non-persisted `tool_defaults` half of `AgentConfig.provider_params`
/// (a typed `ProviderTag`). The `enabled` flags
/// here control whether the factory injects tool config for models whose
/// `ModelProfile.supports_web_search` is `true`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ProviderToolsConfig {
    pub anthropic: AnthropicProviderToolsConfig,
    pub openai: OpenAiProviderToolsConfig,
    pub gemini: GeminiProviderToolsConfig,
}

/// Ordered model failover policy used when a turn reaches a recoverable LLM
/// failure boundary.
///
/// Fallback is off unless explicitly enabled with a nonempty chain. A present
/// table replaces the inherited policy as a whole; a chain never enables it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ModelFallbackConfig {
    /// Absent is disabled. Presence preserves explicit false across inheritance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Ordered operator-provided backup targets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub chain: Vec<ModelFallbackTarget>,
    pub policy: ModelFallbackPolicy,
}

impl ModelFallbackConfig {
    pub fn is_enabled(&self) -> bool {
        self.enabled == Some(true)
    }

    /// Load-boundary normalization for a persisted document.
    ///
    /// Through 0.8.36 the config template wrote `enabled = true` with no
    /// chain, meaning "use the catalog default chain". 0.8.37 removed that
    /// chain, so such a table is loaded as NO fallback policy (`enabled`
    /// unset), with a typed warning. That keeps 0.8.36 inheritance: the
    /// table then equalled the default and was a no-op under
    /// `Config::merge`, so a child realm inherited its parent's policy.
    /// The effective policy is the parent's explicit one, or off if there is
    /// none; fallback never uses anything but explicit chain entries.
    /// Only persisted-document loads call this; writes keep
    /// [`Self::validate`]'s strict rejection.
    pub fn normalize_persisted(&mut self) -> Option<ConfigWarning> {
        if self.has_legacy_default_shape() {
            self.enabled = None;
            return Some(ConfigWarning::LegacyModelFallbackDefault);
        }
        None
    }

    /// `enabled = true` with an empty chain: the pre-0.8.37 template default.
    fn has_legacy_default_shape(&self) -> bool {
        self.is_enabled() && self.chain.is_empty()
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.has_legacy_default_shape() {
            return Err(ConfigError::Validation(
                "model_fallback.enabled = true requires a nonempty explicit chain".into(),
            ));
        }
        if self
            .chain
            .iter()
            .any(|target| target.model.trim().is_empty())
        {
            return Err(ConfigError::Validation(
                "model_fallback.chain target model must not be empty".into(),
            ));
        }
        if !self.policy.min_context_headroom.is_finite()
            || !(0.0..1.0).contains(&self.policy.min_context_headroom)
        {
            return Err(ConfigError::Validation(
                "model_fallback.policy.min_context_headroom must be finite and in [0, 1)".into(),
            ));
        }
        if self.policy.trigger_after_attempts == 0 {
            return Err(ConfigError::Validation(
                "model_fallback.policy.trigger_after_attempts must be greater than zero".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct ModelFallbackPolicy {
    pub cross_provider: bool,
    pub min_context_headroom: f64,
    pub require_tool_parity: bool,
    pub trigger_after_attempts: u32,
    pub triggers: Vec<ModelFallbackTrigger>,
}

impl Default for ModelFallbackPolicy {
    fn default() -> Self {
        Self {
            cross_provider: false,
            min_context_headroom: 0.10,
            require_tool_parity: true,
            trigger_after_attempts: 3,
            triggers: vec![
                ModelFallbackTrigger::ProviderUnavailable,
                ModelFallbackTrigger::Capacity,
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelFallbackTrigger {
    Capacity,
    ProviderUnavailable,
    Transport,
    EmptyOutput,
}

/// One configured model fallback target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelFallbackTarget {
    /// Model id, resolved through the effective [`crate::ModelRegistry`].
    pub model: String,
    /// Optional typed provider override. When omitted, registry ownership of
    /// `model` supplies the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::Provider>,
    /// Optional realm-scoped auth binding for this target. When omitted, the
    /// provider's default binding is resolved by the existing provider-runtime
    /// registry.
    ///
    /// `AuthBindingRef` only derives `JsonSchema` under the `schema` feature
    /// (its slug newtypes gate the same way), while this struct's derive is
    /// unconditional; without the schema-off skip, `--no-default-features`
    /// fails to compile. The emitted schema (feature on) is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(not(feature = "schema"), schemars(skip))]
    pub auth_binding: Option<crate::AuthBindingRef>,
}

/// Anthropic provider-native tool defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AnthropicProviderToolsConfig {
    /// Enable web search for Anthropic models that support it.
    pub web_search: bool,
}

impl Default for AnthropicProviderToolsConfig {
    fn default() -> Self {
        Self { web_search: true }
    }
}

/// OpenAI provider-native tool defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OpenAiProviderToolsConfig {
    /// Enable web search for OpenAI models that support it.
    pub web_search: bool,
}

impl Default for OpenAiProviderToolsConfig {
    fn default() -> Self {
        Self { web_search: true }
    }
}

/// Gemini provider-native tool defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GeminiProviderToolsConfig {
    /// Enable Google Search for Gemini models that support it.
    pub google_search: bool,
}

impl Default for GeminiProviderToolsConfig {
    fn default() -> Self {
        Self {
            google_search: true,
        }
    }
}

/// Runtime limits configured at the config layer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct LimitsConfig {
    pub budget: Option<u64>,
    /// Active session admission capacity. Persisted history does not consume
    /// this limit. RPC observes runtime config updates dynamically; REST/MCP
    /// process-local services apply changes on service restart.
    pub max_sessions: Option<usize>,
    /// Agent-lifetime wall-clock ceiling. Measured from agent construction
    /// (session creation, for service-backed surfaces), not per turn.
    #[serde(with = "optional_duration_serde")]
    pub max_duration: Option<Duration>,
    /// Aggregate wall-clock ceiling for a single turn, re-armed at every run
    /// entry.
    ///
    /// Unset by default: turns stay unbounded in aggregate unless a
    /// deployment declares a ceiling. Every segment of a turn carries its own
    /// timeout regardless; this is the only bound on their sum.
    ///
    /// Skipped when unset so an existing realm config document keeps its
    /// exact bytes rather than gaining a null key on the next rewrite.
    #[serde(
        default,
        with = "optional_duration_serde",
        skip_serializing_if = "Option::is_none"
    )]
    pub max_turn_duration: Option<Duration>,
    /// Agent-lifetime tool-call ceiling, the configuration twin of
    /// [`BudgetLimits::max_tool_calls`]. Counted from agent construction like
    /// `budget`, not per turn.
    ///
    /// Skipped when unset so an existing realm config document keeps its
    /// exact bytes rather than gaining a null key on the next rewrite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_calls: Option<usize>,
}

impl LimitsConfig {
    pub fn to_budget_limits(&self) -> BudgetLimits {
        BudgetLimits {
            max_tokens: self.budget,
            max_duration: self.max_duration,
            max_turn_duration: self.max_turn_duration,
            max_tool_calls: self.max_tool_calls,
        }
    }
}

/// REST server configuration sourced from config.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RestServerConfig {
    pub host: String,
    pub port: u16,
    /// The origins of the browser pages the server answers. Each entry is
    /// one origin as a browser sends it: a scheme, a host and an optional
    /// port (`https://app.example.com`, `http://localhost:5173`). Empty, the
    /// default: the server answers no page. A request that carries no
    /// `Origin` header is not a page's request and is served whatever this
    /// lists. The server reads the list when it starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_origins: Vec<String>,
    /// The host names the server answers for besides `localhost` and
    /// address literals: the names it is reached under, such as the public
    /// name a reverse proxy forwards (`api.example.com`) or a container or
    /// service name. Whatever address the server is bound to, it refuses a
    /// request whose `Host` names anything else. Entries are names: no
    /// scheme, port, path or wildcard. The server reads the list when it
    /// starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub served_hosts: Vec<String>,
}

impl Default for RestServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 8080,
            allowed_origins: Vec::new(),
            served_hosts: Vec::new(),
        }
    }
}

impl RestServerConfig {
    /// Refuse an `allowed_origins` entry that is not one origin, and a
    /// `served_hosts` entry that is not one host name. A wildcard and `null`
    /// are not origins: no entry allows every page, and no entry allows a
    /// page that has no origin of its own. No entry serves every host name.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if let Some(entry) = self.served_hosts.iter().find(|entry| !is_host_name(entry)) {
            return Err(ConfigError::Validation(format!(
                "rest.served_hosts: `{entry}` is not a host name; list each name the server is \
                 reached under without a scheme, a port or a path, such as `api.example.com` \
                 (a wildcard cannot be listed)"
            )));
        }
        if let Some(entry) = self
            .allowed_origins
            .iter()
            .find(|entry| !is_serialized_origin(entry))
        {
            return Err(ConfigError::Validation(format!(
                "rest.allowed_origins: `{entry}` is not an origin; list each origin as a scheme, \
                 a host and an optional port, such as `https://app.example.com` (`*` and `null` \
                 cannot be listed)"
            )));
        }
        Ok(())
    }
}

/// Whether `entry` is one host name: a DNS name or an address literal, with
/// no scheme, port, path or wildcard.
fn is_host_name(entry: &str) -> bool {
    entry.parse::<std::net::IpAddr>().is_ok()
        || (!entry.is_empty()
            && entry
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')))
}

/// Whether `entry` is one origin as a browser serializes it: a scheme,
/// `://`, a host, an optional `:port`, and nothing else.
fn is_serialized_origin(entry: &str) -> bool {
    let Some((scheme, authority)) = entry.split_once("://") else {
        return false;
    };
    let scheme_is_valid = scheme.starts_with(|first: char| first.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let (host, port, host_is_valid) = if let Some(bracketed) = authority.strip_prefix('[') {
        // An IPv6 literal.
        let Some((host, after)) = bracketed.split_once(']') else {
            return false;
        };
        let port = match after.strip_prefix(':') {
            Some(port) => Some(port),
            None if after.is_empty() => None,
            None => return false,
        };
        let host_is_valid = host
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, ':' | '.'));
        (host, port, host_is_valid)
    } else {
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        let host_is_valid = host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'));
        (host, port, host_is_valid)
    };
    scheme_is_valid
        && !host.is_empty()
        && host_is_valid
        && port.is_none_or(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
}

/// Authentication mode for comms listeners.
///
/// `Open` (default) accepts plain JSON messages over TCP/UDS — no cryptographic
/// verification. Suitable for local agent-to-agent communication where the OS
/// provides process isolation. Non-loopback binding with `Open` auth is a hard
/// error unless explicitly overridden.
///
/// `Ed25519` requires signed CBOR envelopes and a trusted peers list. Use for
/// multi-machine or untrusted network communication.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CommsAuthMode {
    #[default]
    #[serde(rename = "none")]
    Open,
    Ed25519,
}

/// Source identifier for plain (unauthenticated) events.
///
/// Used for diagnostics and prompt formatting — tells the agent where
/// an external event originated from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlainEventSource {
    Tcp,
    Uds,
    Stdin,
    Webhook,
    Rpc,
}

impl std::fmt::Display for PlainEventSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Tcp => write!(f, "tcp"),
            Self::Uds => write!(f, "uds"),
            Self::Stdin => write!(f, "stdin"),
            Self::Webhook => write!(f, "webhook"),
            Self::Rpc => write!(f, "rpc"),
        }
    }
}

/// Runtime comms configuration (portable across interfaces).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CommsRuntimeConfig {
    pub mode: CommsRuntimeMode,
    /// Address for agent-to-agent (signed) listener.
    pub address: Option<String>,
    /// Peer address advertised to other signed-comms participants.
    pub advertise_address: Option<String>,
    pub auth: CommsAuthMode,
    /// Whether inter-agent peer traffic requires cryptographic validation.
    ///
    /// - `true`: messages require signatures and trusted-sender checks.
    /// - `false`: signatures are not verified and outgoing peer envelopes are
    ///   sent without signing.
    pub require_peer_auth: bool,
    /// Address for the plain-text external event listener.
    /// Only active when `auth = "none"`. Accepts newline-delimited JSON or text.
    pub event_address: Option<String>,
    /// Runtime-only enrollment password for initial comms pairing.
    ///
    /// This is deliberately skipped by serde so CLI/env/file overrides do not
    /// persist a bootstrap secret into realm config or session metadata.
    #[serde(skip)]
    pub pairing_password: Option<String>,
}

impl Default for CommsRuntimeConfig {
    fn default() -> Self {
        Self {
            mode: CommsRuntimeMode::Inproc,
            address: None,
            advertise_address: None,
            auth: CommsAuthMode::default(),
            require_peer_auth: true,
            event_address: None,
            pairing_password: None,
        }
    }
}

/// `[mob_host]` — host-process ingress composition (multi-host mobs §21.3).
///
/// The TCP listener is shared by the dedicated member-host role and by a
/// controlling process that must accept reverse lanes for its local members.
/// CLI flags override file values. A member-host daemon's full posture
/// reconstructs from this block plus the realm-local
/// `runtime_mob_host_bindings` rows — nothing identity/binding-shaped lives
/// in process memory only.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct MobHostConfig {
    /// Explicit realm for the daemon. Absent = workspace-derived (R2).
    /// `--isolated` is a typed startup reject for the daemon, never a
    /// silently-generated throwaway realm.
    pub realm: Option<String>,
    /// Host acceptor TCP bind address (`host:port`).
    pub listen_tcp: Option<String>,
    /// Address advertised in the host binding descriptor. REQUIRED for
    /// non-loopback binds — never derived from a wildcard bind.
    pub advertise_tcp: Option<String>,
    /// Live WebSocket bind address; presence declares live-capable intent.
    pub live_ws: Option<String>,
    /// Advertised ws/wss absolute base URL. REQUIRED with `live_ws` (DL6);
    /// never derived from `scheme://local_addr` on a multi-host daemon.
    pub live_ws_advertise: Option<String>,
    /// Host Ed25519 identity directory (created 0700; key file 0600).
    /// Default: `<state_root>/host-identity`.
    pub identity_dir: Option<PathBuf>,
    /// Where the host binding descriptor is written (0600).
    /// Default: `./host-binding.json`.
    pub descriptor_out: Option<PathBuf>,
    /// Acceptor concurrent-connection cap (§21.2 pre-auth bounds).
    pub max_connections: Option<usize>,
    /// Acceptor pre-auth read deadline in milliseconds (§21.2).
    pub read_deadline_ms: Option<u64>,
    /// Pairing attempts per minute per source IP (§21.2).
    pub pairing_rate: Option<u32>,
    /// Per-session ephemeral member-event ring size (§21.2). Used when the
    /// host realm has no durable event projection; overrun remains the typed
    /// `StaleCursor` degradation declared at bind.
    pub live_buffer_events: Option<usize>,
    /// Runtime-only pairing secret for the host acceptor pairing branch.
    ///
    /// Deliberately skipped by serde (the `[comms].pairing_password`
    /// precedent) so a bootstrap secret is never persisted into realm
    /// config or session metadata.
    #[serde(skip)]
    pub pairing_password: Option<String>,
}

impl std::fmt::Debug for MobHostConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobHostConfig")
            .field("realm", &self.realm)
            .field("listen_tcp", &self.listen_tcp)
            .field("advertise_tcp", &self.advertise_tcp)
            .field("live_ws", &self.live_ws)
            .field("live_ws_advertise", &self.live_ws_advertise)
            .field("identity_dir", &self.identity_dir)
            .field("descriptor_out", &self.descriptor_out)
            .field("max_connections", &self.max_connections)
            .field("read_deadline_ms", &self.read_deadline_ms)
            .field("pairing_rate", &self.pairing_rate)
            .field("live_buffer_events", &self.live_buffer_events)
            .field(
                "pairing_password",
                &self.pairing_password.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Runtime compaction configuration (portable across interfaces).
///
/// This config is serialized/deserialized in realm config and mapped to
/// `meerkat_core::CompactionConfig` when wiring the session compactor.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionRuntimeConfig {
    /// Trigger compaction when input tokens for a turn reach this threshold.
    pub auto_compact_threshold: u64,
    /// Whether `auto_compact_threshold` was explicitly present in config.
    ///
    /// This preserves the difference between inheriting Meerkat's default
    /// threshold and deliberately pinning that same numeric value.
    pub auto_compact_threshold_explicit: bool,
    /// Provider request-size cap in bytes arming the byte-aware compaction
    /// trigger; absent means the factory fills the catalog's approximate
    /// per-provider cap. Providers enforce request size in BYTES, and the
    /// token trigger alone missed the 2026-07-29 request_too_large incident.
    pub max_request_bytes: Option<u64>,
    /// Number of recent complete turns to retain after compaction.
    pub recent_turn_budget: usize,
    /// Maximum tokens for the compaction summary response.
    pub max_summary_tokens: u32,
    /// Minimum session-scoped pre-LLM boundaries between compactions.
    pub min_turns_between_compactions: u32,
    /// How many recent transcript rewrites keep their bodies in the session
    /// document. Older rewrites are retired after each compaction: their
    /// commits and digests stay, their bodies (the pre-compaction history)
    /// go, so the document stays bounded however long the session runs.
    /// Fork, rewind and restore targets older than the window are refused.
    pub history_retained_rewrites: usize,
    /// Whether a session is told that a compaction is near (the document
    /// key `near_notice`, a boolean). `None` is a document that states
    /// nothing: the session is told. `Some(false)` is a host that asks for
    /// the handover itself: no notice is given, while the handover tool
    /// stays mounted and a recorded handover is carried through a
    /// compaction as before. `Some(true)` states the default, which a
    /// child realm needs to say over a parent that switched the notice
    /// off. Read it with [`Self::tells_near_compaction`].
    ///
    /// This key is inherited by itself; the section's other keys are
    /// replaced together ([`Self::near_notice_over`]). A child realm that
    /// states it wins, and one that does not keeps its parent's choice,
    /// whatever else either states in the section. A child that states only
    /// this key keeps its parent's other keys.
    ///
    /// The agent factory reads the key when it builds a session's agent, so
    /// a session built before a write keeps the choice it was built with
    /// until it is built again.
    pub near_notice: Option<bool>,
}

impl CompactionRuntimeConfig {
    /// Whether a session built from this configuration is told that a
    /// compaction is near: the stated [`Self::near_notice`], or the default
    /// (told) where the document states nothing.
    #[must_use]
    pub fn tells_near_compaction(&self) -> bool {
        self.near_notice.unwrap_or(true)
    }

    /// The near-compaction switch of this section layered over `below`'s:
    /// the one this section states, or else `below`'s. Every layering of
    /// the section composes the switch with this, so a layer that tunes
    /// other keys does not undo a choice made below it.
    #[must_use]
    pub fn near_notice_over(&self, below: &Self) -> Option<bool> {
        self.near_notice.or(below.near_notice)
    }
}

impl Default for CompactionRuntimeConfig {
    fn default() -> Self {
        Self {
            auto_compact_threshold: 100_000,
            auto_compact_threshold_explicit: false,
            max_request_bytes: None,
            recent_turn_budget: 4,
            max_summary_tokens: 4096,
            min_turns_between_compactions: 3,
            history_retained_rewrites: crate::TranscriptHistoryRetention::DEFAULT_RETAINED_REWRITES,
            near_notice: None,
        }
    }
}

impl Serialize for CompactionRuntimeConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let defaults = Self::default();
        let include_threshold = self.auto_compact_threshold_explicit
            || self.auto_compact_threshold != defaults.auto_compact_threshold;
        let mut len = 3;
        if include_threshold {
            len += 1;
        }
        if self.max_request_bytes.is_some() {
            len += 1;
        }
        let include_retention =
            self.history_retained_rewrites != defaults.history_retained_rewrites;
        if include_retention {
            len += 1;
        }
        // A stated switch is written back, the default included: the
        // statement is what a later read and a child realm go by.
        if self.near_notice.is_some() {
            len += 1;
        }

        let mut state = serializer.serialize_struct("CompactionRuntimeConfig", len)?;
        if include_threshold {
            state.serialize_field("auto_compact_threshold", &self.auto_compact_threshold)?;
        }
        if let Some(max_request_bytes) = self.max_request_bytes {
            state.serialize_field("max_request_bytes", &max_request_bytes)?;
        }
        state.serialize_field("recent_turn_budget", &self.recent_turn_budget)?;
        state.serialize_field("max_summary_tokens", &self.max_summary_tokens)?;
        state.serialize_field(
            "min_turns_between_compactions",
            &self.min_turns_between_compactions,
        )?;
        if include_retention {
            state.serialize_field("history_retained_rewrites", &self.history_retained_rewrites)?;
        }
        if let Some(near_notice) = self.near_notice {
            state.serialize_field("near_notice", &near_notice)?;
        }
        state.end()
    }
}

impl<'de> Deserialize<'de> for CompactionRuntimeConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Seed {
            auto_compact_threshold: Option<u64>,
            max_request_bytes: Option<u64>,
            recent_turn_budget: Option<usize>,
            max_summary_tokens: Option<u32>,
            min_turns_between_compactions: Option<u32>,
            history_retained_rewrites: Option<usize>,
            near_notice: Option<bool>,
        }

        let seed = Seed::deserialize(deserializer)?;
        let defaults = Self::default();
        Ok(Self {
            auto_compact_threshold: seed
                .auto_compact_threshold
                .unwrap_or(defaults.auto_compact_threshold),
            auto_compact_threshold_explicit: seed.auto_compact_threshold.is_some(),
            max_request_bytes: seed.max_request_bytes,
            recent_turn_budget: seed
                .recent_turn_budget
                .unwrap_or(defaults.recent_turn_budget),
            max_summary_tokens: seed
                .max_summary_tokens
                .unwrap_or(defaults.max_summary_tokens),
            min_turns_between_compactions: seed
                .min_turns_between_compactions
                .unwrap_or(defaults.min_turns_between_compactions),
            history_retained_rewrites: seed
                .history_retained_rewrites
                .unwrap_or(defaults.history_retained_rewrites),
            near_notice: seed.near_notice,
        })
    }
}

/// The compactor's own configuration. The near-compaction switch
/// ([`CompactionRuntimeConfig::near_notice`]) is not part of it: whether a
/// session is told is the agent's (`AgentBuilder::compaction_near_notice`),
/// and how close a compaction is stays the compactor's measure.
impl From<CompactionRuntimeConfig> for crate::CompactionConfig {
    fn from(value: CompactionRuntimeConfig) -> Self {
        Self {
            auto_compact_threshold: value.auto_compact_threshold,
            max_request_bytes: value.max_request_bytes,
            recent_turn_budget: value.recent_turn_budget,
            max_summary_tokens: value.max_summary_tokens,
            min_turns_between_compactions: value.min_turns_between_compactions,
            history_retained_rewrites: value.history_retained_rewrites,
        }
    }
}

/// Transport mode for comms runtime.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CommsRuntimeMode {
    #[default]
    Inproc,
    Tcp,
    Uds,
}

// Plan §6.9 deleted the `ProviderConfig` enum entirely. Per-provider
// credentials now live in:
//   - env vars (ANTHROPIC_API_KEY / OPENAI_API_KEY / GEMINI_API_KEY,
//     RKAT_*-prefixed overrides) — the default path, consumed through
//     `RealmConnectionSet::synthesize_env_default(provider)`.
//   - `[realm.<id>]` blocks in TOML — explicit realm/binding declarations,
//     consumed through `ProviderRuntimeRegistry::resolve`.
//
// The legacy `config.provider = ProviderConfig::{Anthropic,OpenAI,Gemini}`
// block and the legacy shared settings maps are
// removed in the same 0.6.0 cutover (plan §6.10).

/// How sessions on a realm are hosted across processes (#1813).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HostingMode {
    /// Compatible with every store; does not require cross-process hosting
    /// support. Stores with OS-locked claims still enforce one host per
    /// session.
    #[default]
    SingleProcess,
    /// Several processes may serve the realm at once. Each session is hosted
    /// by exactly one of them, enforced by OS-locked hosting claims, and
    /// deliveries route to the hosting process. Startup refuses, typed, when
    /// the store cannot provide trusted cross-process hosting.
    Multiprocess,
}

/// Storage configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StorageConfig {
    /// `[storage] hosting`: the realm's hosting mode. Absent means
    /// [`HostingMode::SingleProcess`]. Layered like every realm option: a
    /// child realm's value, including an explicit `single_process`,
    /// overrides its parent's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosting: Option<HostingMode>,
    /// Directory for file-based storage.
    #[deprecated(
        since = "0.8.4",
        note = "no surface consumes this; realm state roots are resolved by \
                meerkat_core::StorageLayout. Slated for removal."
    )]
    pub directory: Option<PathBuf>,
}

impl StorageConfig {
    /// The effective hosting mode.
    pub fn hosting_mode(&self) -> HostingMode {
        self.hosting.unwrap_or_default()
    }
}

/// Budget configuration
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BudgetConfig {
    /// Maximum tokens to consume
    pub max_tokens: Option<u64>,
    /// Maximum duration
    #[serde(with = "optional_duration_serde")]
    pub max_duration: Option<Duration>,
    /// Maximum tool calls
    pub max_tool_calls: Option<usize>,
}

/// Tri-state override for per-call LLM timeout policy.
///
/// This type exists because `Option<Duration>` cannot distinguish between
/// "inherit lower-layer/profile default" and "explicitly disable timeout."
/// Build and config seams use this type; the resolved effective policy on
/// `RetryPolicy` collapses to `Option<Duration>`.
///
/// TOML representation:
/// - omitted key => `Inherit`
/// - `call_timeout = "disabled"` => `Disabled`
/// - `call_timeout = "45s"` => `Value(45s)`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallTimeoutOverride {
    /// Inherit the lower-layer or profile-derived default.
    #[default]
    Inherit,
    /// Explicitly disable call timeout (no timeout applied regardless of profile).
    Disabled,
    /// Explicitly set the call timeout to this duration.
    Value(Duration),
}

impl Serialize for CallTimeoutOverride {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            // Inherit is the default; serialized as absence (skip_serializing_if handles this)
            Self::Inherit => serializer.serialize_none(),
            Self::Disabled => serializer.serialize_str("disabled"),
            Self::Value(d) => {
                let s = humantime_serde::re::humantime::format_duration(*d).to_string();
                serializer.serialize_str(&s)
            }
        }
    }
}

impl<'de> Deserialize<'de> for CallTimeoutOverride {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        if s == "disabled" {
            return Ok(Self::Disabled);
        }
        let d: Duration = s
            .parse::<humantime_serde::re::humantime::Duration>()
            .map(|ht| *ht)
            .map_err(serde::de::Error::custom)?;
        Ok(Self::Value(d))
    }
}

impl CallTimeoutOverride {
    /// Returns `true` when this override is `Inherit` (the default / absent state).
    pub fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }
}

/// Typed per-request system-prompt policy.
///
/// **Dogma §10:** inherit, set, and disable are three distinct facts that an
/// overloaded `Option<String>` cannot express — `None` collapses "inherit
/// config/AGENTS/default" together with "no opinion", and there is no way to
/// say "suppress every prompt source". This mirrors the `Inherit`/`Set`/`Clear`
/// shape of `TurnMetadataOverride` and the `Inherit`/`Disabled`/`Value` shape
/// of [`CallTimeoutOverride`].
///
/// This is the canonical type at create-time boundaries that carry the
/// decision: the wire `CreateSessionRequest`/`CoreCreateParams.system_prompt`
/// field and `AgentBuildConfig.system_prompt`. The decision materializes one
/// ordinary ordered System event and is not persisted as thread
/// configuration. Its serde implementation below is the wire representation:
///
/// - absent / `null` ⇔ `Inherit` (lossless with the retired `Option<String>`
///   `None` shape)
/// - JSON/TOML string ⇔ `Set` (lossless with the retired `Some(prompt)` shape)
/// - `{"action": "disable"}` ⇔ `Disable`
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SystemPromptOverride {
    /// No per-request opinion: fall through to the config-file override, the
    /// config inline override, then the default prompt + AGENTS.md files.
    #[default]
    Inherit,
    /// Explicit per-request prompt. Wins outright, skipping the config and
    /// AGENTS.md sources (dispatcher/tool/extra sections are still appended).
    Set(String),
    /// Explicitly suppress *every* prompt source: no config override, no
    /// AGENTS.md, no default prompt. Only the appended sections
    /// (extra/config-tool/dispatcher) remain.
    Disable,
}

impl SystemPromptOverride {
    /// Returns `true` when this override is `Inherit` (the default / absent
    /// state). Used by `skip_serializing_if` at field sites.
    #[must_use]
    pub fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }

    /// Whether this override carries an explicit per-request decision (either a
    /// `Set` prompt or an explicit `Disable`). Used to decide whether the
    /// prompt must be (re)assembled even for a resumed session.
    #[must_use]
    pub fn is_explicit(&self) -> bool {
        !matches!(self, Self::Inherit)
    }

    /// The explicit per-request prompt text, if any (`Set` only).
    #[must_use]
    pub fn as_set_prompt(&self) -> Option<&str> {
        match self {
            Self::Set(prompt) => Some(prompt.as_str()),
            Self::Inherit | Self::Disable => None,
        }
    }
}

const SYSTEM_PROMPT_OVERRIDE_DISABLE_ACTION: &str = "disable";

impl Serialize for SystemPromptOverride {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            // Inherit is the default; field sites pair this with
            // `skip_serializing_if = "SystemPromptOverride::is_inherit"` so it
            // is normally omitted entirely.
            Self::Inherit => serializer.serialize_none(),
            Self::Set(prompt) => serializer.serialize_str(prompt),
            Self::Disable => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("action", SYSTEM_PROMPT_OVERRIDE_DISABLE_ACTION)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for SystemPromptOverride {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SystemPromptOverrideVisitor;

        impl<'de> serde::de::Visitor<'de> for SystemPromptOverrideVisitor {
            type Value = SystemPromptOverride;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(
                    "a system prompt string, null (inherit), or {\"action\": \"disable\"}",
                )
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(SystemPromptOverride::Set(value.to_owned()))
            }

            fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(SystemPromptOverride::Set(value))
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(SystemPromptOverride::Inherit)
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(SystemPromptOverride::Inherit)
            }

            fn visit_some<D2: Deserializer<'de>>(
                self,
                deserializer: D2,
            ) -> Result<Self::Value, D2::Error> {
                deserializer.deserialize_any(SystemPromptOverrideVisitor)
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut action: Option<String> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "action" => {
                            if action.is_some() {
                                return Err(serde::de::Error::duplicate_field("action"));
                            }
                            action = Some(map.next_value()?);
                        }
                        other => {
                            return Err(serde::de::Error::unknown_field(other, &["action"]));
                        }
                    }
                }
                let action = action.ok_or_else(|| serde::de::Error::missing_field("action"))?;
                if action == SYSTEM_PROMPT_OVERRIDE_DISABLE_ACTION {
                    Ok(SystemPromptOverride::Disable)
                } else {
                    Err(serde::de::Error::custom(format!(
                        "unknown system_prompt override action '{action}' (expected \"disable\")"
                    )))
                }
            }
        }

        deserializer.deserialize_any(SystemPromptOverrideVisitor)
    }
}

impl JsonSchema for SystemPromptOverride {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SystemPromptOverride".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "Per-request system-prompt policy: omit/null to inherit, a string to set an explicit prompt, or {\"action\": \"disable\"} to suppress every prompt source.",
            "anyOf": [
                { "type": "null", "description": "Inherit the configured/default prompt sources." },
                { "type": "string", "description": "Explicit per-request system prompt." },
                {
                    "type": "object",
                    "properties": { "action": { "const": "disable" } },
                    "required": ["action"],
                    "additionalProperties": false,
                    "description": "Suppress every prompt source."
                }
            ]
        })
    }
}

/// Retry configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryConfig {
    /// Maximum number of retry attempts
    pub max_retries: u32,
    /// Initial delay before first retry (supports humantime format: "500ms", "1s")
    #[serde(with = "humantime_serde")]
    pub initial_delay: Duration,
    /// Maximum delay between retries (supports humantime format: "30s", "1m")
    #[serde(with = "humantime_serde")]
    pub max_delay: Duration,
    /// Multiplier for exponential backoff
    pub multiplier: f64,
    /// Tri-state call-timeout override for per-LLM-call timeout policy.
    ///
    /// - `Inherit` (default / omitted): defer to profile-derived or build-override default
    /// - `Disabled`: explicitly disable call timeout
    /// - `Value(duration)`: explicitly set call timeout
    #[serde(
        default,
        rename = "call_timeout",
        skip_serializing_if = "CallTimeoutOverride::is_inherit"
    )]
    pub call_timeout_override: CallTimeoutOverride,
    /// Tri-state override for the per-provider-stream inactivity watchdog.
    ///
    /// - `Inherit` (default / omitted): the current model's own window when
    ///   its profile declares one (a catalog row, or a self-hosted model's
    ///   `stream_inactivity_timeout_secs`), else the built-in default window
    ///   ([`crate::retry::DEFAULT_STREAM_INACTIVITY_TIMEOUT`], 300s). The
    ///   watchdog is ON by default because a silent provider stream otherwise
    ///   hangs the turn forever
    /// - `Disabled` (`stream_inactivity_timeout = "disabled"`): no watchdog,
    ///   whatever the model declares
    /// - `Value(duration)` (`stream_inactivity_timeout = "120s"`): explicit
    ///   window for every model. [`Config::validate`] refuses a zero window;
    ///   a nonzero one is used as given. A window under
    ///   [`crate::MIN_MODEL_STREAM_INACTIVITY_TIMEOUT`] can abort and retry a
    ///   stream whose answer already arrived: the watchdog keeps running while
    ///   a provider adapter waits for a trailer after the model's final event
    #[serde(
        default,
        rename = "stream_inactivity_timeout",
        skip_serializing_if = "CallTimeoutOverride::is_inherit"
    )]
    pub stream_inactivity_timeout_override: CallTimeoutOverride,
}

impl Default for RetryConfig {
    fn default() -> Self {
        let policy = RetryPolicy::default();
        Self {
            max_retries: policy.max_retries,
            initial_delay: policy.initial_delay,
            max_delay: policy.max_delay,
            multiplier: policy.multiplier,
            call_timeout_override: CallTimeoutOverride::default(),
            stream_inactivity_timeout_override: CallTimeoutOverride::default(),
        }
    }
}

impl From<RetryConfig> for RetryPolicy {
    fn from(config: RetryConfig) -> Self {
        // Resolve explicit config override into effective call_timeout.
        // `Inherit` means None here — the agent loop resolves profile defaults later.
        let call_timeout = match config.call_timeout_override {
            CallTimeoutOverride::Inherit => None,
            CallTimeoutOverride::Disabled => None,
            CallTimeoutOverride::Value(d) => Some(d),
        };
        // Unlike call_timeout, `Inherit` resolves to the built-in ON default
        // here: a policy has no model to ask. The agent loop consults the
        // current model's profile window first while the composition seam's
        // override inherits (`AgentBuilder::with_stream_inactivity_timeout_override`).
        let stream_inactivity_timeout = match config.stream_inactivity_timeout_override {
            CallTimeoutOverride::Inherit => Some(crate::retry::DEFAULT_STREAM_INACTIVITY_TIMEOUT),
            CallTimeoutOverride::Disabled => None,
            CallTimeoutOverride::Value(d) => Some(d),
        };
        RetryPolicy {
            max_retries: config.max_retries,
            initial_delay: config.initial_delay,
            max_delay: config.max_delay,
            multiplier: config.multiplier,
            call_timeout,
            stream_inactivity_timeout,
        }
    }
}

/// Tools configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    /// MCP server configurations
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    /// Default timeout for tool execution (supports humantime format: "30s", "1m")
    #[serde(with = "humantime_serde")]
    pub default_timeout: Duration,
    /// Per-tool timeout overrides, keyed by tool name. Each value is a
    /// humantime string (`"840s"`, `"14m"`, `"1h 2m"`) or serde's
    /// `{ secs, nanos }` table for a `Duration`; a string that is not a
    /// duration fails the config load, naming its key.
    ///
    /// Always written as the `{ secs, nanos }` table, the only form 0.9.9,
    /// 0.9.8 and earlier read, so a config this release writes stays
    /// readable by them after a rollback.
    #[serde(default, deserialize_with = "tool_timeouts_serde::deserialize")]
    pub tool_timeouts: HashMap<String, Duration>,
    /// Maximum concurrent tool executions
    pub max_concurrent: usize,
    /// Builtin tools enabled
    pub builtins_enabled: bool,
    /// Shell tools enabled
    pub shell_enabled: bool,
    /// Comms tools enabled
    pub comms_enabled: bool,
    /// Mob (multi-agent orchestration) tools enabled
    pub mob_enabled: bool,
    /// Scheduler tools enabled
    pub schedule_enabled: bool,
    /// WorkGraph tools enabled
    pub workgraph_enabled: bool,
    /// Whether an agent's schedule may create a session or a helper when it
    /// fires, or send into another session.
    ///
    /// A schedule whose target is a session created on demand has the host
    /// build a fresh session at the fire, as the host builds a session by
    /// default and not as the writer's was built. Off (the default), only
    /// the host writes such a schedule, and an agent whose own session is
    /// built as the host builds one by default and whose tools nothing
    /// narrows. The same holds for a schedule that sends into a session
    /// other than the writer's own, written by an agent that is no mob
    /// member. A schedule that spawns or forks a helper is written, when
    /// off, only by the host and by an agent that holds the mob tools. On,
    /// every agent that holds the schedule tools may write all three. Read
    /// when the host composes its schedule tools; written only when on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub agent_schedules_may_create_sessions: bool,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            mcp_servers: Vec::new(),
            default_timeout: Duration::from_mins(10),
            tool_timeouts: HashMap::new(),
            max_concurrent: 10,
            builtins_enabled: false,
            shell_enabled: false,
            comms_enabled: false,
            mob_enabled: false,
            schedule_enabled: true,
            workgraph_enabled: false,
            agent_schedules_may_create_sessions: false,
        }
    }
}

/// Hook configuration root.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default)]
pub struct HooksConfig {
    /// Default timeout for one hook invocation.
    pub default_timeout_ms: u64,
    /// Max serialized invocation payload size.
    pub payload_max_bytes: usize,
    /// Max number of background hook tasks allowed to run concurrently.
    pub background_max_concurrency: usize,
    /// Ordered hook registrations.
    #[serde(default)]
    pub entries: Vec<HookEntryConfig>,
}

impl HooksConfig {
    pub fn append_entries_from(&mut self, other: &HooksConfig) {
        self.entries.extend(other.entries.clone());
    }
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self {
            default_timeout_ms: 5_000,
            payload_max_bytes: 128 * 1024,
            background_max_concurrency: 32,
            entries: Vec::new(),
        }
    }
}

/// Run-scoped hook overrides.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Default)]
#[serde(default)]
pub struct HookRunOverrides {
    /// Additional hooks appended after layered config entries.
    #[serde(default)]
    pub entries: Vec<HookEntryConfig>,
    /// Hook ids disabled for this run.
    #[serde(default)]
    pub disable: Vec<HookId>,
}

/// The workspace's [`HookRunOverrides`] fixture document: it disables
/// `global_observer` and adds a foreground pre-tool guardrail and a background
/// post-tool HTTP observer. Its one copy is this crate's
/// `tests/fixtures/hooks/run_override.json`, which the published package
/// carries, so the surface crates' tests that read it also run from their
/// packages.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub const HOOK_RUN_OVERRIDES_FIXTURE_JSON: &str =
    include_str!("../tests/fixtures/hooks/run_override.json");

/// One hook registration entry.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(default)]
pub struct HookEntryConfig {
    pub id: HookId,
    pub enabled: bool,
    pub point: HookPoint,
    pub mode: HookExecutionMode,
    pub capability: HookCapability,
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Which model operations this entry governs. Only meaningful at
    /// `pre_llm_request` and `post_llm_response`; absent means every model
    /// request, including the separate controller-feedback request.
    #[serde(default, skip_serializing_if = "HookModelOperationScope::is_all")]
    pub model_operations: HookModelOperationScope,
    pub runtime: HookAdapterConfig,
}

impl Default for HookEntryConfig {
    fn default() -> Self {
        Self {
            id: HookId::new("hook"),
            enabled: true,
            point: HookPoint::TurnBoundary,
            mode: HookExecutionMode::Foreground,
            capability: HookCapability::Observe,
            priority: 100,
            timeout_ms: None,
            model_operations: HookModelOperationScope::All,
            runtime: HookAdapterConfig::in_process("noop"),
        }
    }
}

/// Stable identity for an in-process hook handler registered with the runtime.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct HookInProcessHandlerId(String);

impl HookInProcessHandlerId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for HookInProcessHandlerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl From<&str> for HookInProcessHandlerId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for HookInProcessHandlerId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl Default for HookInProcessHandlerId {
    fn default() -> Self {
        Self::new("noop")
    }
}

/// Typed payload for [`HookRuntimeKind::InProcess`].
///
/// `name` remains accepted for existing configs, but runtime dispatch uses the
/// typed handler id rather than fishing a string out of opaque adapter config.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(default)]
pub struct HookInProcessRuntimeConfig {
    #[serde(alias = "name")]
    pub handler: HookInProcessHandlerId,
}

impl HookInProcessRuntimeConfig {
    pub fn new(handler: impl Into<HookInProcessHandlerId>) -> Self {
        Self {
            handler: handler.into(),
        }
    }
}

impl Default for HookInProcessRuntimeConfig {
    fn default() -> Self {
        Self::new("noop")
    }
}

/// Discriminant naming the runtime adapter a [`HookAdapterConfig`] selects.
///
/// This is a pure derivation of the [`HookAdapterConfig`] variant
/// ([`HookAdapterConfig::kind`]); it carries no payload and exists only for
/// wire/logging labels and for the `(kind, value)` convenience constructor
/// [`HookAdapterConfig::from_kind_and_value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookRuntimeKind {
    InProcess,
    Command,
    Http,
}

impl HookRuntimeKind {
    /// Canonical wire/logging string for this runtime kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InProcess => "in_process",
            Self::Command => "command",
            Self::Http => "http",
        }
    }

    /// Parse the canonical wire form. Returns `None` for unrecognized strings.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "in_process" => Some(Self::InProcess),
            "command" => Some(Self::Command),
            "http" => Some(Self::Http),
            _ => None,
        }
    }
}

impl std::fmt::Display for HookRuntimeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed payload for a [`HookRuntimeKind::Command`] adapter.
#[derive(Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct CommandRuntimeConfig {
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
}

fn default_http_method() -> String {
    "POST".to_string()
}

/// Typed payload for a [`HookRuntimeKind::Http`] adapter.
#[derive(Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct HttpRuntimeConfig {
    pub url: String,
    #[serde(default = "default_http_method")]
    pub method: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
}

/// Keeps the command and env names but redacts argument and env values.
impl std::fmt::Debug for CommandRuntimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandRuntimeConfig")
            .field("command", &self.command)
            .field("args", &crate::redact::RedactedList(self.args.len()))
            .field("env", &crate::redact::RedactedValues::of(self.env.keys()))
            .finish()
    }
}

/// Keeps the method, header names and URL location but redacts header values
/// and URL userinfo, query and fragment.
impl std::fmt::Debug for HttpRuntimeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpRuntimeConfig")
            .field("url", &crate::redact::RedactedUrl(&self.url))
            .field("method", &self.method)
            .field(
                "headers",
                &crate::redact::RedactedValues::of(self.headers.keys()),
            )
            .finish()
    }
}

/// Closed, typed set of hook runtime adapters the engine can dispatch to.
///
/// This is the single typed owner of "which runtime adapter and its config".
/// It is deserialized once at the config-layering boundary; the hook engine
/// reads the typed variant directly rather than re-parsing an opaque JSON
/// payload on every execution. A malformed command/HTTP payload therefore fails
/// closed at config-deserialization time, not at hook-execution time.
///
/// Wire format is internally tagged on `type` (`in_process`, `command`,
/// `http`), with the variant payload flattened alongside the tag, e.g.
/// `{"type":"command","command":"sh","args":["-c","..."]}`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HookAdapterConfig {
    InProcess(HookInProcessRuntimeConfig),
    Command(CommandRuntimeConfig),
    Http(HttpRuntimeConfig),
}

impl HookAdapterConfig {
    /// Build an in-process adapter referencing a registered handler id.
    pub fn in_process(handler: impl Into<HookInProcessHandlerId>) -> Self {
        Self::InProcess(HookInProcessRuntimeConfig::new(handler))
    }

    /// Build a command adapter.
    pub fn command(
        command: impl Into<String>,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> Self {
        Self::Command(CommandRuntimeConfig {
            command: command.into(),
            args,
            env,
        })
    }

    /// Build an HTTP adapter.
    pub fn http(
        url: impl Into<String>,
        method: impl Into<String>,
        headers: HashMap<String, String>,
    ) -> Self {
        Self::Http(HttpRuntimeConfig {
            url: url.into(),
            method: method.into(),
            headers,
        })
    }

    /// Deserialize a `(kind, flattened-payload)` pair into the typed adapter.
    ///
    /// The payload is the variant's fields without the `type` tag (e.g.
    /// `{"command":"sh"}` for [`HookRuntimeKind::Command`]); a `None`/`Null`
    /// payload is treated as an empty object so defaulted fields apply. The
    /// payload is validated here, at the config boundary, and fails closed on
    /// an unknown/malformed shape.
    pub fn from_kind_and_value(
        kind: HookRuntimeKind,
        config: Option<Value>,
    ) -> Result<Self, serde_json::Error> {
        let mut obj = match config {
            Some(Value::Object(obj)) => obj,
            Some(Value::Null) | None => Map::new(),
            Some(other) => {
                let mut obj = Map::new();
                obj.insert("config".to_string(), other);
                obj
            }
        };
        obj.insert("type".to_string(), Value::String(kind.as_str().to_string()));
        serde_json::from_value(Value::Object(obj))
    }

    /// Pure-derivation discriminant of this adapter.
    pub fn kind(&self) -> HookRuntimeKind {
        match self {
            Self::InProcess(_) => HookRuntimeKind::InProcess,
            Self::Command(_) => HookRuntimeKind::Command,
            Self::Http(_) => HookRuntimeKind::Http,
        }
    }
}

impl Default for HookAdapterConfig {
    fn default() -> Self {
        Self::in_process("noop")
    }
}

/// Config scope for persisted settings.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConfigScope {
    Global,
    Project,
}

/// Config patch payload (merge-patch semantics applied by ConfigStore).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct ConfigDelta(pub serde_json::Value);

/// A config section the host administers in the documents themselves: an
/// ordinary config write cannot change it, nor change what a realm composes
/// of it ([`ConfigError::administered_section`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdministeredSection {
    /// `[confinement]`.
    Confinement,
    /// `[governance]`.
    Governance,
}

/// What the host does instead of a refused write that changes realm
/// sections ([`ConfigError::CompositionAdministration`]): a missing
/// `[realm.global]` (as a sign-in that provisions credentials under it
/// adds) is added to the user document by hand.
fn composition_remedy(change: &str) -> &'static str {
    if change.contains("adding [realm.global]") {
        "add [realm.global] to the user document by hand, as its host"
    } else {
        "make the change by editing the document as its host"
    }
}

impl AdministeredSection {
    /// Every administered section, in the order hosts report them.
    pub const ALL: [Self; 2] = [Self::Confinement, Self::Governance];
}

impl Config {
    /// The administered sections that `document`, the text of a config file
    /// this configuration was not composed from, states and that are not in
    /// effect here.
    ///
    /// A section counts when its table is present, not empty, and either
    /// does not parse as the section or states something other than this
    /// configuration does: for `[confinement]`, another requirement for some
    /// launch kind ([`crate::ConfinementConfig::requires_the_same`]); for
    /// `[governance]`, a section that differs from the one here, an absent
    /// one being the default. In text that is not TOML at all, a table
    /// header of the section counts. A file that states what is in effect
    /// misleads nobody and is not listed.
    #[must_use]
    pub fn administered_sections_not_in_effect(&self, document: &str) -> Vec<AdministeredSection> {
        let Ok(stated) = toml::from_str::<toml::Table>(document) else {
            return AdministeredSection::ALL
                .into_iter()
                .filter(|section| states_table_header(document, *section))
                .collect();
        };
        AdministeredSection::ALL
            .into_iter()
            .filter(|section| {
                let Some(table) = stated.get(&section.to_string()) else {
                    return false;
                };
                if table.as_table().is_some_and(toml::Table::is_empty) {
                    return false;
                }
                let in_effect = match section {
                    AdministeredSection::Confinement => table
                        .clone()
                        .try_into::<crate::ConfinementConfig>()
                        .is_ok_and(|stated| stated.requires_the_same(&self.confinement)),
                    AdministeredSection::Governance => table
                        .clone()
                        .try_into::<crate::GovernanceConfig>()
                        .is_ok_and(|stated| {
                            self.governance
                                .as_ref()
                                .map_or_else(|| stated.is_empty(), |here| *here == stated)
                        }),
                };
                !in_effect
            })
            .collect()
    }
}

/// Whether a line of `document`, text that is not TOML, opens a table of
/// `section`: `[section]`, `[section.key]` or an array form of either.
fn states_table_header(document: &str, section: AdministeredSection) -> bool {
    let name = section.to_string();
    document.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with('[')
            && line
                .trim_start_matches('[')
                .trim_start()
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.trim_start().starts_with([']', '.']))
    })
}

impl std::fmt::Display for AdministeredSection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Confinement => "confinement",
            Self::Governance => "governance",
        })
    }
}

/// Configuration errors
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    /// A document that does not parse. The text says where the error sits
    /// (line and column) and what is wrong, never the reader's own display,
    /// which quotes the line of the document; an error converted with `?`
    /// or [`From`] no longer holds the document either.
    #[error("Parse error: {}", crate::redact::toml_error_text(.0))]
    Parse(toml::de::Error),

    #[error("TOML serialization error: {0}")]
    TomlSerialize(#[from] toml::ser::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("UTF-8 error: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),

    #[allow(dead_code)]
    #[error("Invalid value for {0}")]
    InvalidValue(String),

    #[error("Missing required field: {0}")]
    MissingField(String),

    #[error("Internal error: {0}")]
    InternalError(String),

    #[error("Validation error: {0}")]
    Validation(String),

    /// A write adds or changes a realm MCP server that holds an environment
    /// reference; realm MCP servers are literal. The caller's own entry is
    /// refused and nothing is written.
    #[error(transparent)]
    RealmMcpServerEnvReference(#[from] crate::mcp_config::McpRealmServerEnvReference),

    /// A write would change, remove or restate the document's governance
    /// section ([`crate::GovernanceConfig`]). Ordinary config write
    /// permission is not governance administration: the realm's trusted
    /// host administers the section in the document itself. Nothing is
    /// written.
    #[error(
        "the governance section is administered by the realm's trusted host; a config write cannot change, remove or restate it"
    )]
    GovernanceAdministration,

    /// A write would add, change or remove the document's `[confinement]`
    /// section ([`crate::ConfinementConfig`]). Ordinary config write
    /// permission is not confinement administration: the host administers
    /// the section in the documents themselves. Nothing is written.
    #[error(
        "the confinement section is administered by the host in the config documents; a config write cannot add, change or remove it"
    )]
    ConfinementAdministration,

    /// A write would change the realm sections a document states (a realm's
    /// parent edge, or the `[realm.global]` section that puts the user
    /// document on the chain of every realm whose own documents state none)
    /// so that a realm composes a different `[confinement]` or
    /// `[governance]` from the documents on its chain, adding or dropping a
    /// requirement alike. Ordinary config write permission is not their
    /// administration: the host administers them in the documents
    /// themselves. Nothing is written.
    #[error(
        "{change} would change the [{administered}] section {composer} composes; the host administers it in the config documents, so a config write cannot change it ({})",
        composition_remedy(.change)
    )]
    CompositionAdministration {
        /// The section the realm would compose differently.
        administered: AdministeredSection,
        /// The realm sections the write changes, for example `removing
        /// [realm.global]`.
        change: String,
        /// The realm that would compose it differently.
        composer: String,
    },

    /// A write would add a credential command (an auth profile's
    /// `source = { kind = "command" }`), change what one runs (its program,
    /// arguments, environment or working directory), or change where its
    /// token goes: the profile's provider or auth method, a binding of the
    /// section that uses the profile (added, re-pointed at it, or moved to
    /// another backend), or the backend such a binding names and the
    /// `[self_hosted.servers]` entry that backend names. The host runs a
    /// credential command as itself, outside its OS process confinement, so
    /// the command and its routes are confinement administration: the host
    /// administers them in the document itself. Keeping them, changing only
    /// a command's timeout or caching, or removing a command or a binding is
    /// ordinary config. Nothing is written.
    #[error(
        "the credential command of auth profile '{profile}' in [realm.{realm}] runs as the host, outside its confinement; the host administers it in the config document, so a config write cannot add it, change what it runs, or change where its token is sent (edit the document as its host)"
    )]
    CredentialCommandAdministration {
        /// The realm section that states the auth profile.
        realm: String,
        /// The auth profile whose source is the command.
        profile: String,
    },

    /// A less trusted config document states confinement for a launch kind
    /// differently from the more trusted document that decided it.
    #[error(transparent)]
    ConfinementLayerConflict(#[from] crate::ConfinementLayerConflict),

    /// A binding whose auth profile runs a credential command would send
    /// the command's token to a `[self_hosted.servers]` entry another config
    /// document states or changes. A realm section composes whole from one
    /// document, but server entries compose field by field across the
    /// documents on the realm's chain, so the composition takes such an
    /// entry only from the document that states the command; nothing is
    /// composed.
    #[error(
        "binding '{binding}' of [realm.{realm}] would send the token of credential command profile '{profile}' to self-hosted server '{server}', whose entry another config document states or changes; state the whole [self_hosted.servers.{server}] entry in the document that states the command, and in no other document on the realm's chain"
    )]
    CredentialCommandServer {
        /// The realm section that states the binding and the profile.
        realm: String,
        /// The binding that uses the profile.
        binding: String,
        /// The auth profile whose source is the command.
        profile: String,
        /// The self-hosted server the binding's backend names.
        server: String,
    },

    /// A binding whose auth profile runs a credential command names a
    /// self-hosted backend that declares no server. Such a backend's
    /// endpoint is the server that serves a request's model, so the
    /// command's token would go wherever a request's model (or the
    /// binding's `default_model`) is served instead of where its document
    /// sends it; nothing is composed.
    #[error(
        "binding '{binding}' of [realm.{realm}] runs a credential command on self-hosted backend '{backend}', which declares no server, so the command's token would go to whichever server serves a request's model; add server = \"<id>\" to [realm.{realm}.backend.{backend}], naming the [self_hosted.servers] entry the token is for"
    )]
    CredentialCommandServerUndeclared {
        /// The realm section that states the binding.
        realm: String,
        /// The binding whose auth profile runs the command.
        binding: String,
        /// The self-hosted backend profile the binding names.
        backend: String,
    },

    #[error("realm inheritance chain error: {0}")]
    RealmChain(#[from] crate::connection::RealmChainError),

    /// The document's admission fence (`crate::realm_admission`) is held,
    /// by an admission or another fenced write, beyond this write's bound.
    /// The write did not start and nothing was written. It may be retried,
    /// though an admission's hold can last until the process holding it
    /// restarts.
    #[error(
        "an admission is in progress for this config document; nothing was written; retry \
         later (an admission's hold may last until its process restarts)"
    )]
    AdmissionInProgress,

    /// The document's admission fence could not be opened, created, locked
    /// or identity-checked, or the write's guard does not hold it. The write
    /// did not start and nothing was written; it fails closed.
    #[error("the config document's admission fence is unavailable; nothing was written: {0}")]
    AdmissionFenceUnavailable(String),
}

#[cfg(not(target_arch = "wasm32"))]
impl From<crate::realm_admission::AdmissionRefusal> for ConfigError {
    fn from(refusal: crate::realm_admission::AdmissionRefusal) -> Self {
        match refusal {
            crate::realm_admission::AdmissionRefusal::InProgress => Self::AdmissionInProgress,
            crate::realm_admission::AdmissionRefusal::Unavailable(unavailable) => {
                Self::AdmissionFenceUnavailable(unavailable.to_string())
            }
        }
    }
}

/// A TOML reader's error becomes [`ConfigError::Parse`] without the
/// document it was read from: the place and the message stay.
impl From<toml::de::Error> for ConfigError {
    fn from(error: toml::de::Error) -> Self {
        Self::Parse(crate::redact::toml_error_without_document(&error))
    }
}

impl ConfigError {
    /// The administered section a refused write would change, when this
    /// error is such a refusal ([`Self::ConfinementAdministration`],
    /// [`Self::GovernanceAdministration`],
    /// [`Self::CompositionAdministration`]): surfaces report it as
    /// `confinement_administration_required` or
    /// `governance_administration_required`.
    #[must_use]
    pub fn administered_section(&self) -> Option<AdministeredSection> {
        match self {
            Self::ConfinementAdministration => Some(AdministeredSection::Confinement),
            Self::GovernanceAdministration => Some(AdministeredSection::Governance),
            Self::CompositionAdministration { administered, .. } => Some(*administered),
            Self::CredentialCommandAdministration { .. } => Some(AdministeredSection::Confinement),
            _ => None,
        }
    }

    /// A rule refused the document as it is persisted, not a caller's
    /// candidate. The stored state is at fault, so a validation refusal here
    /// becomes an internal error; surfaces keep `Validation` for the caller's
    /// own candidate, including final validation of a write.
    fn in_persisted_document(self) -> Self {
        match self {
            Self::Validation(message) => {
                Self::InternalError(format!("persisted config document is invalid: {message}"))
            }
            other => other,
        }
    }
}

/// Typed, non-fatal diagnostic produced while loading a persisted config
/// document. The document still loads (normalized); the surface reports the
/// warning to the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ConfigWarning {
    /// `[model_fallback] enabled = true` without any `[[model_fallback.chain]]`
    /// target: the config-template default through 0.8.36, when an empty
    /// chain meant the catalog default chain. 0.8.37 removed that chain and
    /// made fallback explicit, so the table loads as no fallback policy: it
    /// inherits the parent realm's explicit policy, off if there is none.
    LegacyModelFallbackDefault,
    /// `use_catalog_default_chain` under `[model_fallback]`: documented through
    /// 0.8.36 to restore the catalog default chain, which 0.8.37 removed. The
    /// key is ignored on load and dropped by the next write; without other
    /// settings the table is no fallback policy and inherits the parent
    /// realm's explicit policy, off if there is none.
    LegacyModelFallbackCatalogChain,
    /// `[agent] output_schema` in a realm document. A schema is a per-build
    /// setting, so the realm value applies to no session; the document still
    /// loads.
    UnappliedAgentOutputSchema,
    /// `[agent] budget_warning_threshold` outside `(0, 1]`. Releases through
    /// 0.9.0 never read the key, so the document still loads: the value is
    /// ignored and the threshold is inherited from the parent realm, or the
    /// default if there is none.
    OutOfRangeBudgetWarningThreshold,
    /// A binding whose auth profile holds an inline secret was left out of
    /// the realm's composition: the `[self_hosted.servers]` entry its
    /// backend names (or, when the backend names no server, the
    /// `[self_hosted]` section) is stated or changed by another config
    /// document on the realm's chain, so the secret would go to a server
    /// its own document does not state. The realm composes without the
    /// binding, which the warning names with its auth profile.
    InlineSecretBindingLeftOut {
        /// The binding the composition left out.
        binding: &'static str,
        /// The auth profile it names, which holds the inline secret.
        profile: &'static str,
    },
}

impl std::fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LegacyModelFallbackDefault => f.write_str(
                "model_fallback.enabled = true with no [[model_fallback.chain]] was the \
                 config default before 0.8.37 (it meant the removed catalog fallback chain); \
                 this [model_fallback] table is ignored, so the config inherits the parent \
                 realm's explicit fallback policy (fallback is off if there is none). To \
                 silence this warning, delete the [model_fallback] table, or add a reviewed \
                 [[model_fallback.chain]] target to enable fallback here",
            ),
            Self::LegacyModelFallbackCatalogChain => f.write_str(
                "model_fallback.use_catalog_default_chain was removed in 0.8.37 together with \
                 the catalog fallback chain; the key is ignored and the next config write \
                 drops it, so unless this [model_fallback] table sets its own policy the \
                 config inherits the parent realm's explicit fallback policy (fallback is off \
                 if there is none). To silence this warning, delete the key (or the whole \
                 [model_fallback] table), or add a reviewed [[model_fallback.chain]] target \
                 to enable fallback here",
            ),
            Self::UnappliedAgentOutputSchema => f.write_str(
                "[agent] output_schema in a realm config applies to no session: structured \
                 output is requested per run (rkat run --schema, output_schema on session \
                 create or turn start, or AgentBuildConfig.output_schema). To silence this \
                 warning, delete the key",
            ),
            Self::OutOfRangeBudgetWarningThreshold => write!(
                f,
                "[agent] budget_warning_threshold must be greater than 0 and at most 1; the \
                 value is ignored, so the threshold is inherited from the parent realm, or \
                 is the default {} if there is none. To silence this warning, set a value \
                 in that range or delete the key",
                AgentConfig::default().budget_warning_threshold
            ),
            Self::InlineSecretBindingLeftOut { binding, profile } => write!(
                f,
                "binding '{binding}' was left out of this realm: its auth profile \
                 '{profile}' holds an inline secret, and the [self_hosted.servers] entry \
                 its backend names (or, when the backend names no server, the \
                 [self_hosted] section) is stated or changed by another config document \
                 on the realm's chain. State the whole entry in the document that holds \
                 the secret and in no other document on the chain, or declare \
                 server = \"<id>\" on the backend; until then a session that names the \
                 binding gets the binding of that id from an ancestor realm if one defines \
                 it, with that realm's credential and backend, and fails as an unknown \
                 binding otherwise, and a session that names none uses another binding \
                 of the realm or of an ancestor if there is one"
            ),
        }
    }
}

/// `name` with a `'static` lifetime, kept once per distinct name. Load
/// warnings are small `Copy` values; the names they carry are the few
/// bindings and auth profiles a composition leaves out, so the names kept
/// are bounded by what the host's documents state.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn warning_name(name: &str) -> &'static str {
    static NAMES: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(kept) = names.get(name) {
        return kept;
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(kept);
    kept
}

/// One persisted config document as written on disk, parsed strictly except
/// for keys earlier releases persisted, and NOT yet load-normalized.
///
/// This is the single owner of the persisted-document load contract:
/// [`Self::into_loaded`] is what a load returns, and
/// [`Self::patch_content`] is what a patch writes (the delta edits the
/// document as persisted, so a patch keeps the operator's other keys, and a
/// patch that repairs a legacy shape keeps their values instead of their
/// load-normalized form).
#[derive(Debug, Clone)]
pub(crate) struct PersistedConfigDocument {
    /// The document without its legacy keys; legacy VALUE shapes are kept.
    config: Config,
    /// Warnings for legacy keys removed from the document.
    removed_key_warnings: Vec<ConfigWarning>,
}

/// A persisted config document after a JSON merge patch.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct PatchedConfigDocument {
    /// The document bytes the write stores.
    pub(crate) content: String,
    /// The config those bytes load as.
    pub(crate) config: Config,
    /// Warnings for legacy state the write normalized or dropped.
    pub(crate) warnings: Vec<ConfigWarning>,
}

/// Keys under `[model_fallback]` that earlier releases persisted and the
/// strict schema no longer accepts. Each is removed before strict parsing,
/// never serialized back, and reported as a typed warning.
#[derive(Debug, Default)]
struct LegacyModelFallbackKeys {
    /// `use_catalog_default_chain` (through 0.8.36). Typed as its old `bool`.
    use_catalog_default_chain: Option<bool>,
}

impl LegacyModelFallbackKeys {
    const USE_CATALOG_DEFAULT_CHAIN: &'static str = "use_catalog_default_chain";

    /// Remove the legacy keys from a parsed document's `[model_fallback]`
    /// table. A value of the wrong type is a parse error, as it was then.
    fn take_from(document: &mut toml::Table) -> Result<Self, ConfigError> {
        let Some(toml::Value::Table(model_fallback)) = document.get_mut("model_fallback") else {
            return Ok(Self::default());
        };
        let use_catalog_default_chain = model_fallback
            .remove(Self::USE_CATALOG_DEFAULT_CHAIN)
            .map(toml::Value::try_into::<bool>)
            .transpose()
            .map_err(ConfigError::from)?;
        // Through 0.8.36 `use_catalog_default_chain = true` replaced the
        // whole table with the catalog default, so its sibling values never
        // took effect. The catalog chain no longer exists; the faithful
        // reading is the absent table, which inherits the parent's explicit
        // policy (off if there is none).
        if use_catalog_default_chain == Some(true) {
            model_fallback.clear();
        }
        Ok(Self {
            use_catalog_default_chain,
        })
    }

    /// Drop the legacy keys from a document being edited, exactly as
    /// [`Self::take_from`] drops them from a parsed one, so the written
    /// document no longer carries them. The caller has already parsed the
    /// same document, so a value of the wrong type was refused there.
    #[cfg(not(target_arch = "wasm32"))]
    fn drop_from_document(document: &mut toml_edit::DocumentMut) {
        let Some(model_fallback) = document
            .get_mut("model_fallback")
            .and_then(toml_edit::Item::as_table_like_mut)
        else {
            return;
        };
        let use_catalog_default_chain = model_fallback.remove(Self::USE_CATALOG_DEFAULT_CHAIN);
        if use_catalog_default_chain
            .as_ref()
            .and_then(toml_edit::Item::as_bool)
            == Some(true)
        {
            model_fallback.clear();
        }
    }

    fn is_empty(&self) -> bool {
        self.use_catalog_default_chain.is_none()
    }

    fn warnings(&self) -> Vec<ConfigWarning> {
        self.use_catalog_default_chain
            .map(|_| ConfigWarning::LegacyModelFallbackCatalogChain)
            .into_iter()
            .collect()
    }
}

impl PersistedConfigDocument {
    pub(crate) fn parse(content: &str) -> Result<Self, ConfigError> {
        let mut document: toml::Table = toml::from_str(content).map_err(ConfigError::from)?;
        let legacy_keys = LegacyModelFallbackKeys::take_from(&mut document)
            .map_err(ConfigError::in_persisted_document)?;
        // Without legacy keys, parse the original text so errors keep their
        // source spans; otherwise parse the document with the keys removed.
        let config: Config = if legacy_keys.is_empty() {
            toml::from_str(content)
        } else {
            document.try_into()
        }
        .map_err(ConfigError::from)?;
        config
            .reject_unwired_agent_provider_params()
            .map_err(ConfigError::in_persisted_document)?;
        Ok(Self {
            config,
            removed_key_warnings: legacy_keys.warnings(),
        })
    }

    /// The loaded document: legacy value shapes normalized, all warnings.
    pub(crate) fn into_loaded(self) -> (Config, Vec<ConfigWarning>) {
        let Self {
            mut config,
            mut removed_key_warnings,
        } = self;
        removed_key_warnings.extend(config.normalize_persisted());
        if config.agent.output_schema.is_some() {
            removed_key_warnings.push(ConfigWarning::UnappliedAgentOutputSchema);
        }
        (config, removed_key_warnings)
    }

    /// What a JSON merge patch writes over the persisted document `content`
    /// (empty for a document that does not exist yet): the new document
    /// bytes, the config they load as, and the warnings for legacy state the
    /// write normalizes or drops.
    ///
    /// The patch edits the document itself, never a typed round trip of it:
    /// keys the patch does not name keep their presence, values, comments and
    /// order. Presence is policy here. Realm composition reads an explicit
    /// key as the realm's own override even when it equals the struct
    /// default, so a typed re-serialization would turn every default into an
    /// override and stop the realm inheriting it, including capabilities a
    /// parent realm disabled. A `null` member removes the key, so the field
    /// inherits again. A per-tool timeout string the patch sets
    /// (`tools.tool_timeouts.<tool>`) is written as the `{ secs, nanos }`
    /// table a typed write stores, so the document stays readable by 0.9.9
    /// and 0.9.8 after a rollback.
    ///
    /// Legacy keys are dropped before the patch applies, and the patched
    /// document is loaded strictly, so a patch that introduces a removed key
    /// is refused. The legacy fallback default is normalized only when the
    /// document had it AND the patched document still has it; a write that
    /// newly introduces that shape is left for [`Config::validate`] to
    /// reject.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn patch_content(
        content: &str,
        patch: serde_json::Value,
    ) -> Result<PatchedConfigDocument, ConfigError> {
        let persisted = Self::parse(content)?;
        let mut document = crate::config_document::parse(content)?;
        LegacyModelFallbackKeys::drop_from_document(&mut document);
        crate::config_document::apply_merge_patch(
            &mut document,
            tool_timeouts_serde::patch_in_struct_form(patch),
        )?;
        let mut config: Config = toml::from_str(&document.to_string())
            .map_err(|error| crate::config_document::invalid_patched_document(&error))?;
        let mut warnings = persisted.removed_key_warnings;
        if persisted.config.model_fallback.has_legacy_default_shape()
            && config.model_fallback.has_legacy_default_shape()
        {
            // Persist the normalization: the `enabled` key goes, so the
            // table is no fallback policy and the document keeps inheriting.
            if let Some(model_fallback) = document
                .get_mut("model_fallback")
                .and_then(toml_edit::Item::as_table_like_mut)
            {
                model_fallback.remove("enabled");
            }
            warnings.extend(config.model_fallback.normalize_persisted());
        }
        Ok(PatchedConfigDocument {
            content: document.to_string(),
            config,
            warnings,
        })
    }
}

/// Compose the effective flat [`Config`] for `head` by folding the per-realm
/// config docs along `head`'s parent chain, root-first / child-wins.
///
/// `docs` is the set of fetched per-realm Configs keyed by realm id. An absent
/// ancestor simply contributes nothing — it is NOT a `Config::default` clobber
/// (the caller passes only the docs it actually found; see
/// [`crate::config_store::RealmConfigSource`]). [`crate::connection::RealmChain`]
/// is the single chain authority (cycle/depth/global/env_default validation),
/// so this composition order can never diverge from the connection resolvers'
/// chain order. The fold reuses the one `Config` merge engine.
pub fn compose_effective_config(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    raw_docs: &std::collections::BTreeMap<crate::connection::RealmId, toml::Value>,
    head: &crate::connection::RealmId,
) -> Result<Config, crate::connection::RealmChainError> {
    compose_effective_config_with_chain(docs, raw_docs, head).map(|(config, _)| config)
}

/// [`compose_effective_config`], also returning the resolved chain whose
/// documents were folded (callers use it to report only composed documents).
pub(crate) fn compose_effective_config_with_chain(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    raw_docs: &std::collections::BTreeMap<crate::connection::RealmId, toml::Value>,
    head: &crate::connection::RealmId,
) -> Result<(Config, crate::connection::RealmChain), crate::connection::RealmChainError> {
    let chain = composition_chain(docs, head)?;
    // Fold root-first (chain is head-first, so iterate reversed) — the
    // most-derived head merges last and wins.
    let mut effective = Config::default();
    let default_self_hosted = SelfHostedConfig::default();
    let default_provider_tools = ProviderToolsConfig::default();
    for member in chain.realms().iter().rev() {
        if let Some(doc) = docs.get(member) {
            // Persisted documents are normalized where they are parsed
            // (`Config::from_persisted_toml`); re-applying the idempotent
            // normalization here keeps a source that bypasses that parser
            // from composing a policy no later validation can accept.
            let mut normalized = doc.clone();
            normalized.normalize_persisted();
            effective.merge(normalized);
            // Presence-aware correction. `Config::merge` uses a `!= default`
            // heuristic that cannot distinguish an unset scalar from one
            // explicitly set to its struct default — so a child cannot override
            // a parent's non-default `tools.*_enabled` toggle (or max_concurrent
            // / timeouts / retry field) back to the default. When the doc's raw
            // TOML is available (filesystem source), re-apply the same
            // presence helpers `apply_toml` uses, so an EXPLICIT child key wins
            // even when its value equals the default — honoring the plan's
            // `child-wins-scalar` contract. Without raw TOML (e.g. an in-memory
            // head supplied to `effective_config_over_head`) this is a no-op and
            // the value-merge stands.
            // `Config::merge` does NOT carry self_hosted/provider_tools at all,
            // so when raw TOML is available the presence helpers are the sole
            // composition path for them (and for the tools/retry presence-
            // sensitive scalars). They honor an explicit child key even when its
            // value equals the struct default — so a child realm can re-enable a
            // parent-disabled provider web_search (default true) it inherited.
            if let Some(raw) = raw_docs.get(member) {
                effective.merge_tools_from_toml_presence(raw, &doc.tools);
                effective.merge_retry_from_toml_presence(raw, &doc.retry);
                effective.merge_provider_tools_from_toml_presence(raw, &doc.provider_tools);
                effective.merge_self_hosted_from_toml_presence(raw, &doc.self_hosted);
                effective.merge_skills_from_toml_presence(raw, &doc.skills);
                effective.merge_agent_from_toml_presence(raw);
            } else {
                // No raw TOML for this doc (e.g. a non-filesystem source): fall
                // back to a whole-section child-wins swap so self_hosted /
                // provider_tools still compose (the value-merge ignores them).
                if doc.self_hosted != default_self_hosted {
                    effective.self_hosted = doc.self_hosted.clone();
                }
                if doc.provider_tools != default_provider_tools {
                    effective.provider_tools = doc.provider_tools.clone();
                }
            }
        }
    }
    // Confinement folds over its own layer order, from the most trusted
    // document: the user document first even when it is not on the chain.
    effective.confinement = fold_confinement(docs, &chain);
    // NOTE (Finding D, non-blocking per adversarial review): `effective.realm`
    // is the outer-key union of every folded doc's sections (via Config::merge),
    // so a doc that hand-places a foreign `[realm.X]` (X != its owning realm)
    // could shadow the authoritative ancestor section. Reachability is narrow —
    // the standard tooling reads `global` from a dedicated home-rooted doc and
    // each realm from its own path, never co-locating a foreign section — and a
    // strict owner-only rebuild is INCOMPATIBLE with the supported
    // single-file-multiple-realms model (one doc carrying `[realm.a]`,
    // `[realm.b]`, ... is how the CLI and surfaces resolve a `--realm`/section
    // that is not itself a chain member). Tracked, not gated.
    Ok((effective, chain))
}

/// The documents whose `[confinement]` a composition for `chain` folds, from
/// the most trusted: the reserved `global` document (the home-rooted user
/// document), whether or not a `[realm.global]` section puts it on the
/// chain, then the chain's other realms from the root to the head.
pub(crate) fn confinement_layers<'a>(
    docs: &'a std::collections::BTreeMap<crate::connection::RealmId, Config>,
    chain: &crate::connection::RealmChain,
) -> Vec<(&'a crate::connection::RealmId, &'a crate::ConfinementConfig)> {
    let mut layers = Vec::new();
    if let Some((realm, doc)) = docs.get_key_value(&crate::connection::RealmId::global()) {
        layers.push((realm, &doc.confinement));
    }
    for member in chain.realms().iter().rev() {
        if member.is_global() {
            continue;
        }
        if let Some((realm, doc)) = docs.get_key_value(member) {
            layers.push((realm, &doc.confinement));
        }
    }
    layers
}

/// The `[confinement]` a composition over `chain` folds from `docs`, each
/// layer under the more trusted ones ([`confinement_layers`]).
fn fold_confinement(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    chain: &crate::connection::RealmChain,
) -> crate::ConfinementConfig {
    let mut confinement = crate::ConfinementConfig::default();
    for (_, layer) in confinement_layers(docs, chain) {
        confinement.fold_less_trusted(layer);
    }
    confinement
}

/// Refuse a composition in which a less trusted document weakens or
/// replaces a confinement requirement ([`crate::check_confinement_layers`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_composed_confinement(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    chain: &crate::connection::RealmChain,
) -> Result<(), crate::ConfinementLayerConflict> {
    crate::check_confinement_layers(
        confinement_layers(docs, chain)
            .into_iter()
            .map(|(realm, layer)| (realm.as_str(), layer)),
    )
}

/// Keep the credential of a binding whose auth profile runs a credential
/// command, or holds an inline secret, where its document sends it.
///
/// A binding with a credential command refuses the composition: when its
/// backend is self-hosted and declares no server
/// ([`ConfigError::CredentialCommandServerUndeclared`]; such a backend's
/// endpoint is the server that serves a request's model), or when it takes
/// the `[self_hosted.servers]` entry its backend names from a document
/// other than the one that states the binding
/// ([`ConfigError::CredentialCommandServer`]).
///
/// A binding with an inline secret is judged by the same rule for the entry
/// its backend names; and when its self-hosted backend declares no server,
/// the `[self_hosted]` section, which then decides the server through a
/// request's model, must be that of the document that states the binding.
/// Such a binding does not refuse the composition: it is returned, by realm,
/// binding id and auth profile, for the composer to leave out of the composed realm
/// section, so the realm composes and only that binding does not resolve.
/// One document, and a chain whose other documents leave `[self_hosted]`
/// alone, keep every binding.
///
/// A composed realm section is the section of the chain member nearest the
/// head whose document states it, whole, so the binding, its auth profile
/// and its backend all come from that document; `[self_hosted]` composes
/// field by field across the chain and must equal that document's own where
/// the credential goes by it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn check_composed_command_servers(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    chain: &crate::connection::RealmChain,
    composed: &Config,
) -> Result<Vec<(String, String, String)>, ConfigError> {
    use crate::connection::CredentialSourceSpec;

    let mut left_out = Vec::new();
    for (realm, section) in &composed.realm {
        let stated_by = chain
            .realms()
            .iter()
            .find_map(|member| docs.get(member).filter(|doc| doc.realm.contains_key(realm)));
        for (binding_id, binding) in &section.binding {
            let profile = &binding.auth_profile;
            let commanded = match section.auth.get(profile).map(|auth| &auth.source) {
                Some(CredentialSourceSpec::Command { .. }) => true,
                Some(CredentialSourceSpec::InlineSecret { .. }) => false,
                _ => continue,
            };
            let Some(backend) = section.backend.get(&binding.backend_profile) else {
                continue;
            };
            let Some(server) = backend.server.as_ref() else {
                if crate::provider::Provider::parse_strict(&backend.provider)
                    != Some(crate::provider::Provider::SelfHosted)
                {
                    continue;
                }
                if commanded {
                    return Err(ConfigError::CredentialCommandServerUndeclared {
                        realm: realm.clone(),
                        binding: binding_id.clone(),
                        backend: binding.backend_profile.clone(),
                    });
                }
                if stated_by.is_some_and(|stated_by| stated_by.self_hosted != composed.self_hosted)
                {
                    left_out.push((realm.clone(), binding_id.clone(), profile.clone()));
                }
                continue;
            };
            if let Some(stated_by) = stated_by
                && stated_by.self_hosted.servers.get(server)
                    != composed.self_hosted.servers.get(server)
            {
                if commanded {
                    return Err(ConfigError::CredentialCommandServer {
                        realm: realm.clone(),
                        binding: binding_id.clone(),
                        profile: profile.clone(),
                        server: server.clone(),
                    });
                }
                left_out.push((realm.clone(), binding_id.clone(), profile.clone()));
            }
        }
    }
    Ok(left_out)
}

/// The chain [`compose_effective_config`] folds for `head`, resolved by the
/// chain authority over each member's own document. A realm with its own
/// document is configured by that document alone: its own section decides
/// its parent edge, and it has none when the section is absent. A section
/// another document states for a realm never stands in for it, so a chain
/// through an ancestor whose own document is missing does not resolve (a
/// missing parent) instead of composing as if that ancestor, and every
/// realm above it, required nothing. Only the head, which may have no
/// document, takes a section another document states for it when its own
/// states none, and any document's `[realm.global]` section configures the
/// reserved `global` root. Outer-key only: sub-maps are never merged across
/// realms.
fn composition_chain(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    head: &crate::connection::RealmId,
) -> Result<crate::connection::RealmChain, crate::connection::RealmChainError> {
    let global = crate::connection::RealmId::global();
    let mut topology = Config::default();
    for doc in docs.values() {
        for (realm_id, section) in &doc.realm {
            if realm_id == head.as_str() || realm_id == global.as_str() {
                topology.realm.insert(realm_id.clone(), section.clone());
            }
        }
    }
    for (owner, doc) in docs {
        match doc.realm.get(owner.as_str()) {
            Some(section) => {
                topology
                    .realm
                    .insert(owner.as_str().to_owned(), section.clone());
            }
            None if owner != head && !owner.is_global() => {
                topology.realm.insert(
                    owner.as_str().to_owned(),
                    crate::connection::RealmConfigSection::default(),
                );
            }
            None => {}
        }
    }
    crate::connection::RealmChain::resolve(&topology, head)
}

/// The realm whose OWN document defines the MCP server `name` in `head`'s
/// effective configuration, with that definition: the nearest member of the
/// chain [`compose_effective_config`] folds (head first) whose document lists
/// the name, and that document's last entry of the name. Servers fold by
/// name with the later entry and the child winning, so this is exactly the
/// definition the composition yields for the name, from the same documents
/// and chain authority. `None` when no document on the chain defines it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mcp_server_definition_owner(
    docs: &std::collections::BTreeMap<crate::connection::RealmId, Config>,
    head: &crate::connection::RealmId,
    name: &str,
) -> Result<
    Option<(
        crate::connection::RealmId,
        crate::mcp_config::McpServerConfig,
    )>,
    crate::connection::RealmChainError,
> {
    let chain = composition_chain(docs, head)?;
    Ok(chain.realms().iter().find_map(|member| {
        docs.get(member)?
            .tools
            .mcp_servers
            .iter()
            .rfind(|server| server.name == name)
            .map(|server| (member.clone(), server.clone()))
    }))
}

/// Serde helpers for `Option<Duration>` with humantime format.
mod optional_duration_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::time::Duration;

    // Signature constrained by serde's `#[serde(with)]` contract:
    // `serialize_with` passes `&Option<T>`, not `Option<&T>`.
    #[allow(clippy::ref_option)]
    pub fn serialize<S>(duration: &Option<Duration>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match duration {
            Some(d) => {
                let s = humantime_serde::re::humantime::format_duration(*d).to_string();
                s.serialize(serializer)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error;

        // Try deserializing as string first (humantime format)
        let value: Option<serde_json::Value> = Option::deserialize(deserializer)?;
        match value {
            None => Ok(None),
            Some(serde_json::Value::String(s)) => {
                humantime_serde::re::humantime::parse_duration(&s)
                    .map(Some)
                    .map_err(|e| D::Error::custom(e.to_string()))
            }
            Some(serde_json::Value::Number(n)) => {
                // Support milliseconds as number for backward compat
                let millis = n
                    .as_u64()
                    .ok_or_else(|| D::Error::custom("invalid number"))?;
                Ok(Some(Duration::from_millis(millis)))
            }
            _ => Err(D::Error::custom("expected string or number for duration")),
        }
    }
}

/// Serde reader for `ToolsConfig::tool_timeouts`: each entry is a humantime
/// string (`"840s"`, `"14m"`, `"1h 2m"`) or the `{ secs, nanos }` table of
/// `Duration`'s own serde form.
///
/// The table goes through `Duration`'s own reader, so it loads exactly as it
/// did when it was the only form, errors included. A string that is not a
/// duration is a load error naming its key; no entry falls back to a
/// default. Zero and negative values follow the table: `"0s"` is a zero
/// timeout, as `{ secs = 0, nanos = 0 }` is, and a negative value is
/// refused, as a negative `secs` is.
///
/// There is deliberately no writer: the field keeps `Duration`'s derived
/// `Serialize`, the table, because 0.9.9, 0.9.8 and earlier read only the
/// table, and a config this release writes must stay readable by them when
/// a host rolls back. `patch_in_struct_form` holds config patches to the
/// same form.
mod tool_timeouts_serde {
    use serde::Deserialize;
    use serde::de::value::{MapAccessDeserializer, SeqAccessDeserializer};
    use serde::de::{DeserializeSeed, Deserializer, Error, MapAccess, SeqAccess, Visitor};
    use std::collections::HashMap;
    use std::fmt;
    use std::time::Duration;

    /// The forms a per-tool timeout takes, for error messages.
    const FORMS: &str =
        "a humantime duration such as \"30s\", \"14m\" or \"1h 2m\", or a { secs, nanos } table";

    pub(super) fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<HashMap<String, Duration>, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(Timeouts)
    }

    struct Timeouts;

    impl<'de> Visitor<'de> for Timeouts {
        type Value = HashMap<String, Duration>;

        // The derived map reader's own text.
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map")
        }

        fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut timeouts = HashMap::new();
            while let Some(tool) = map.next_key::<String>()? {
                let timeout = map.next_value_seed(Timeout { tool: &tool })?;
                timeouts.insert(tool, timeout);
            }
            Ok(timeouts)
        }
    }

    /// One entry's value; `tool` is its key, which errors name.
    struct Timeout<'a> {
        tool: &'a str,
    }

    impl<'de> DeserializeSeed<'de> for Timeout<'_> {
        type Value = Duration;

        fn deserialize<D>(self, deserializer: D) -> Result<Duration, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Timeout<'_> {
        type Value = Duration;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(formatter, "`tools.tool_timeouts.{}` as {FORMS}", self.tool)
        }

        fn visit_str<E>(self, text: &str) -> Result<Duration, E>
        where
            E: Error,
        {
            humantime_serde::re::humantime::parse_duration(text).map_err(|error| {
                E::custom(format_args!(
                    "`tools.tool_timeouts.{}` = {text:?} is not a duration ({error}); use {FORMS}",
                    self.tool
                ))
            })
        }

        // The `{ secs, nanos }` table, and the `[secs, nanos]` sequence that
        // `Duration`'s reader also takes, go through that reader itself.
        fn visit_map<A>(self, map: A) -> Result<Duration, A::Error>
        where
            A: MapAccess<'de>,
        {
            Duration::deserialize(MapAccessDeserializer::new(map))
        }

        fn visit_seq<A>(self, seq: A) -> Result<Duration, A::Error>
        where
            A: SeqAccess<'de>,
        {
            Duration::deserialize(SeqAccessDeserializer::new(seq))
        }
    }

    /// `patch` with each duration string it sets under `tools.tool_timeouts`
    /// replaced by the `{ secs, nanos }` table a typed write stores, so a
    /// patched document stays readable by 0.9.9 and 0.9.8 after a rollback.
    /// A string that is not a duration stays as written: loading the patched
    /// document then refuses it, naming its key.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn patch_in_struct_form(mut patch: serde_json::Value) -> serde_json::Value {
        if let Some(entries) = patch
            .get_mut("tools")
            .and_then(|tools| tools.get_mut("tool_timeouts"))
            .and_then(serde_json::Value::as_object_mut)
        {
            for entry in entries.values_mut() {
                let table = entry
                    .as_str()
                    .and_then(|text| humantime_serde::re::humantime::parse_duration(text).ok())
                    .and_then(|duration| serde_json::to_value(duration).ok());
                if let Some(table) = table {
                    *entry = table;
                }
            }
        }
        patch
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::Provider;

    #[test]
    fn hook_runtime_configs_debug_redact_env_args_and_headers() {
        const SECRET: &str = "sk-live-secret-value";
        let adapters = [
            HookAdapterConfig::command(
                "hook-cmd",
                vec!["--token".into(), SECRET.into()],
                HashMap::from([("HOOK_TOKEN".to_string(), SECRET.to_string())]),
            ),
            HookAdapterConfig::http(
                format!("https://hooks.example.com/run?sig={SECRET}"),
                "POST",
                HashMap::from([("Authorization".to_string(), format!("Bearer {SECRET}"))]),
            ),
        ];
        let rendered = format!("{adapters:?} {adapters:#?}");
        assert!(!rendered.contains(SECRET), "secret leaked: {rendered}");
        for kept in [
            "hook-cmd",
            "HOOK_TOKEN",
            "Authorization",
            "POST",
            "https://hooks.example.com/run?<redacted>",
        ] {
            assert!(rendered.contains(kept), "missing {kept}: {rendered}");
        }
    }

    #[test]
    fn mob_host_config_toml_roundtrip() {
        let toml_src = r#"
[mob_host]
realm = "ws-abc"
listen_tcp = "127.0.0.1:7801"
advertise_tcp = "tcp://198.51.100.7:7801"
live_ws = "127.0.0.1:7802"
live_ws_advertise = "wss://host.example:7802"
identity_dir = "/var/lib/rkat/host-identity"
descriptor_out = "/var/lib/rkat/host-binding.json"
max_connections = 128
read_deadline_ms = 5000
pairing_rate = 6
live_buffer_events = 2048
"#;
        let config: Config = toml::from_str(toml_src).expect("mob_host block parses");
        assert_eq!(config.mob_host.realm.as_deref(), Some("ws-abc"));
        assert_eq!(
            config.mob_host.listen_tcp.as_deref(),
            Some("127.0.0.1:7801")
        );
        assert_eq!(
            config.mob_host.advertise_tcp.as_deref(),
            Some("tcp://198.51.100.7:7801")
        );
        assert_eq!(config.mob_host.live_ws.as_deref(), Some("127.0.0.1:7802"));
        assert_eq!(
            config.mob_host.live_ws_advertise.as_deref(),
            Some("wss://host.example:7802")
        );
        assert_eq!(config.mob_host.max_connections, Some(128));
        assert_eq!(config.mob_host.read_deadline_ms, Some(5000));
        assert_eq!(config.mob_host.pairing_rate, Some(6));
        assert_eq!(config.mob_host.live_buffer_events, Some(2048));

        let rendered = toml::to_string(&config).expect("config renders");
        let reparsed: Config = toml::from_str(&rendered).expect("rendered config reparses");
        assert_eq!(reparsed.mob_host, config.mob_host);
    }

    #[test]
    fn mob_host_config_defaults_when_absent() {
        let config: Config = toml::from_str("").expect("empty config parses");
        assert_eq!(config.mob_host, MobHostConfig::default());
    }

    #[test]
    fn layered_merge_preserves_mob_host_process_ingress() {
        let mut effective: Config = toml::from_str(
            r#"
[mob_host]
listen_tcp = "0.0.0.0:7801"
advertise_tcp = "tcp://198.51.100.7:7801"
"#,
        )
        .expect("parent mob host layer parses");
        let child: Config = toml::from_str(
            r"
[mob_host]
max_connections = 17
",
        )
        .expect("mob host layer parses");

        effective.merge(child);

        assert_eq!(
            effective.mob_host.listen_tcp.as_deref(),
            Some("0.0.0.0:7801")
        );
        assert_eq!(
            effective.mob_host.advertise_tcp.as_deref(),
            Some("tcp://198.51.100.7:7801")
        );
        assert_eq!(effective.mob_host.max_connections, Some(17));
    }

    #[test]
    fn mob_host_config_rejects_unknown_fields() {
        let toml_src = r#"
[mob_host]
listen = "127.0.0.1:7801"
"#;
        assert!(
            toml::from_str::<Config>(toml_src).is_err(),
            "unknown [mob_host] keys must fail closed"
        );
    }

    #[test]
    fn mob_host_pairing_password_never_serializes() {
        let mut config = Config::default();
        config.mob_host.pairing_password = Some("super-secret-pairing-material".to_string());
        let rendered = toml::to_string(&config).expect("config renders");
        assert!(
            !rendered.contains("super-secret-pairing-material"),
            "pairing secret must never persist into rendered config"
        );
        let debug = format!("{:?}", config.mob_host);
        assert!(debug.contains("[REDACTED]"));
        assert!(
            !debug.contains("super-secret-pairing-material"),
            "pairing secret must never appear in MobHostConfig debug output"
        );
    }

    #[test]
    fn test_config_default() {
        let config = Config::default();
        assert!(
            config.agent.model.is_empty(),
            "core embeds no provider data: the default agent model is empty \
             and resolves through the injected catalog at build time"
        );
        // The field is `None` by default (presence semantics for realm
        // inheritance); the operative default resolves to the template's 16384.
        assert_eq!(config.agent.max_tokens_per_turn, None);
        assert_eq!(config.agent.resolved_max_tokens_per_turn(), 16384);
        assert_eq!(config.retry.max_retries, 3);
        assert_eq!(config.max_sessions(), DEFAULT_MAX_SESSIONS);
    }

    #[test]
    fn config_template_pins_no_model() {
        let config = Config::template().expect("template parses");
        assert!(
            config.agent.model.is_empty(),
            "the core config template must not pin a provider model; defaults \
             come from the injected catalog (meerkat-models)"
        );
        assert!(config.models.anthropic.is_empty());
        assert!(config.models.openai.is_empty());
        assert!(config.models.gemini.is_empty());
    }

    #[test]
    fn test_limits_max_sessions_configures_runtime_capacity() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r"
[limits]
max_sessions = 7
",
            )
            .expect("merge max_sessions");
        assert_eq!(config.max_sessions(), 7);
    }

    #[test]
    fn test_limits_max_tool_calls_reaches_budget_limits() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r"
[limits]
max_tool_calls = 12
",
            )
            .expect("merge max_tool_calls");
        assert_eq!(config.budget_limits().max_tool_calls, Some(12));

        // An explicit CLI override wins over the configured value.
        config.apply_cli_overrides(CliOverrides {
            max_tool_calls: Some(3),
            ..Default::default()
        });
        assert_eq!(config.budget_limits().max_tool_calls, Some(3));
    }

    #[test]
    fn test_config_layering() {
        // 1. Test defaults
        let config = Config::default();
        assert!(config.agent.model.is_empty());
        assert_eq!(config.budget.max_tokens, None);

        // 2. Test env override (secrets only)
        {
            // Plan §6.9 deleted the `config.provider = ProviderConfig::X`
            // mutable sink. apply_env_overrides_from is now a no-op;
            // env-var-based credential resolution happens at resolve
            // time in the provider-runtime registry. This branch retains
            // the call-site shape so the merge precedence test passes.
            let env = std::collections::HashMap::from([(
                "RKAT_MODEL".to_string(),
                "env-model".to_string(),
            )]);
            let mut config = Config::default();
            config
                .apply_env_overrides_from(|key| env.get(key).cloned())
                .expect("apply env overrides");
        }

        // 3. Test file merge
        let mut config = Config::default();
        let file_config = Config {
            agent: AgentConfig {
                model: "file-model".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        config.merge(file_config);
        assert_eq!(config.agent.model, "file-model");

        // 4. Test CLI override (highest precedence)
        let mut config = Config::default();
        config.apply_cli_overrides(CliOverrides {
            model: Some("cli-model".to_string()),
            max_tokens: Some(50000),
            ..Default::default()
        });
        // CLI should win over defaults. The token budget lands in the
        // enforced `[limits]` table, not the legacy `[budget]` table.
        assert_eq!(config.agent.model, "cli-model");
        assert_eq!(config.budget_limits().max_tokens, Some(50000));
        assert_eq!(config.budget.max_tokens, None);
    }

    /// A config file a configuration was not composed from is judged
    /// against what is in effect: an administered section it states
    /// differently, or that does not parse, is listed; one that states what
    /// is in effect, an empty or absent one, and every ordinary section are
    /// not.
    #[test]
    fn a_file_is_judged_on_the_administered_sections_not_in_effect() {
        const WORKSPACE: &str = "[confinement.all]\nmode = \"workspace\"\n";
        const APPROVERS: &str =
            "[governance.decisions]\noperator_approver_ids = [\"team:owners\"]\n";
        let nothing = Config::default();
        let confined = Config {
            confinement: crate::ConfinementConfig::for_all(crate::LaunchConfinement::Workspace(
                crate::WorkspaceConfinement::default(),
            )),
            ..Config::default()
        };
        let governed = Config {
            governance: Some(
                toml::from_str::<Config>(APPROVERS)
                    .expect("a governance section")
                    .governance
                    .expect("a present section"),
            ),
            ..Config::default()
        };

        // Stated differently from what is in effect.
        assert_eq!(
            nothing.administered_sections_not_in_effect(WORKSPACE),
            vec![AdministeredSection::Confinement]
        );
        assert_eq!(
            confined.administered_sections_not_in_effect(
                "[confinement.all]\nmode = \"workspace\"\nnetwork = \"unrestricted\"\n"
            ),
            vec![AdministeredSection::Confinement]
        );
        assert_eq!(
            confined.administered_sections_not_in_effect(
                "[confinement.shell]\nmode = \"trusted_host\"\n"
            ),
            vec![AdministeredSection::Confinement]
        );
        assert_eq!(
            nothing.administered_sections_not_in_effect(APPROVERS),
            vec![AdministeredSection::Governance]
        );
        assert_eq!(
            nothing.administered_sections_not_in_effect(&format!("{WORKSPACE}{APPROVERS}")),
            AdministeredSection::ALL.to_vec()
        );

        // A table that does not parse as its section, and a table header in
        // text that is not TOML.
        for unreadable in [
            "[confinement]\nmode = \"workspace\"\n",
            "confinement = \"workspace\"\n",
            "[confinement.all]\nmode = workspace\n",
        ] {
            assert_eq!(
                confined.administered_sections_not_in_effect(unreadable),
                vec![AdministeredSection::Confinement],
                "{unreadable}"
            );
        }
        assert_eq!(
            governed.administered_sections_not_in_effect("[governance]\nreviewers = 2\n"),
            vec![AdministeredSection::Governance]
        );

        // What is in effect, restated: per launch kind for confinement,
        // with `trusted_host` the same as no statement.
        assert!(
            confined
                .administered_sections_not_in_effect(WORKSPACE)
                .is_empty()
        );
        assert!(
            confined
                .administered_sections_not_in_effect(
                    "[confinement.shell]\nmode = \"workspace\"\n\n[confinement.command_hooks]\nmode = \"workspace\"\n\n[confinement.mcp_stdio]\nmode = \"workspace\"\n"
                )
                .is_empty()
        );
        assert!(
            nothing
                .administered_sections_not_in_effect("[confinement.all]\nmode = \"trusted_host\"\n")
                .is_empty()
        );
        assert!(
            governed
                .administered_sections_not_in_effect(APPROVERS)
                .is_empty()
        );

        // Nothing stated: absent, empty, ordinary sections, and text that is
        // not TOML without a header of an administered section.
        for silent in [
            "",
            "[confinement]\n",
            "[governance]\n",
            "[agent]\nmax_turns = 3\n\n[limits]\nmax_sessions = 4\n",
            "[agent\nconfinement_note = 1\n",
        ] {
            assert!(
                confined
                    .administered_sections_not_in_effect(silent)
                    .is_empty(),
                "{silent}"
            );
        }
    }

    /// The operator's `--confinement*` selection replaces the composed
    /// `[confinement]` for every launch kind; without it the configuration
    /// decides.
    #[test]
    fn cli_confinement_override_replaces_the_composed_section() {
        let composed = crate::ConfinementConfig {
            shell: Some(crate::LaunchConfinement::Workspace(
                crate::WorkspaceConfinement::default(),
            )),
            ..crate::ConfinementConfig::default()
        };
        let mut config = Config {
            confinement: composed.clone(),
            ..Config::default()
        };
        config.apply_cli_overrides(CliOverrides::default());
        assert_eq!(
            config.confinement, composed,
            "without a flag the documents decide"
        );

        config.apply_cli_overrides(CliOverrides {
            confinement: Some(crate::LaunchConfinement::TrustedHost),
            ..CliOverrides::default()
        });
        assert_eq!(
            config.confinement,
            crate::ConfinementConfig::for_all(crate::LaunchConfinement::TrustedHost),
            "the flag replaces every launch kind's statement"
        );
    }

    #[test]
    fn test_agent_max_turns_survives_config_layering() {
        let parent_id = crate::connection::RealmId::parse("parent").unwrap();
        let child_id = crate::connection::RealmId::parse("child").unwrap();
        for (parent_limit, child_limit, expected) in [
            (None, None, None),
            (Some(7), None, Some(7)),
            (Some(7), Some(0), Some(0)),
            (Some(7), Some(DEFAULT_MAX_TURNS), Some(DEFAULT_MAX_TURNS)),
            (Some(7), Some(2), Some(2)),
        ] {
            let mut parent = Config::default();
            parent.agent.max_turns = parent_limit;
            parent.realm.insert(
                parent_id.to_string(),
                crate::connection::RealmConfigSection::default(),
            );
            let mut child = Config::default();
            child.agent.max_turns = child_limit;
            child.realm.insert(
                child_id.to_string(),
                crate::connection::RealmConfigSection {
                    parent: Some(parent_id.clone()),
                    ..Default::default()
                },
            );
            let docs = std::collections::BTreeMap::from([
                (parent_id.clone(), parent.clone()),
                (child_id.clone(), child),
            ]);
            let effective =
                compose_effective_config(&docs, &std::collections::BTreeMap::new(), &child_id)
                    .unwrap();
            assert_eq!(effective.agent.max_turns, expected);

            let child_toml = child_limit.map_or_else(
                || "[agent]\n".to_owned(),
                |limit| format!("[agent]\nmax_turns = {limit}\n"),
            );
            parent.merge_toml_str(&child_toml).unwrap();
            assert_eq!(parent.agent.max_turns, expected);
        }
    }

    #[test]
    fn test_merge_extraction_prompt_survives_layering() {
        let mut base = Config::default();
        assert!(base.agent.extraction_prompt.is_none());

        // Merge from TOML config file
        let toml = r#"
[agent]
extraction_prompt = "Return JSON only."
"#;
        base.merge_toml_str(toml).expect("merge toml");
        assert_eq!(
            base.agent.extraction_prompt.as_deref(),
            Some("Return JSON only.")
        );

        // A second merge without the field should preserve it
        let toml2 = r#"
[agent]
model = "custom-model"
"#;
        base.merge_toml_str(toml2).expect("merge toml2");
        assert_eq!(
            base.agent.extraction_prompt.as_deref(),
            Some("Return JSON only."),
            "extraction_prompt must survive merge when absent in later layer"
        );
        assert_eq!(base.agent.model, "custom-model");
    }

    #[test]
    fn test_merge_budget_warning_threshold_survives_layering() {
        let mut base = Config::default();
        base.merge_toml_str("[agent]\nbudget_warning_threshold = 0.5\n")
            .expect("merge toml");
        assert_eq!(base.agent.budget_warning_threshold, 0.5);

        base.merge_toml_str("[agent]\nmodel = \"custom-model\"\n")
            .expect("merge toml2");
        assert_eq!(
            base.agent.budget_warning_threshold, 0.5,
            "budget_warning_threshold must survive merge when absent in later layer"
        );

        // An explicit child value wins even when it equals the template
        // default; an omitted or out-of-range one keeps the parent's. Realm
        // composition follows the same rule.
        for (child_agent, expected) in [
            ("budget_warning_threshold = 0.8\n", 0.8),
            ("model = \"custom-model\"\n", 1.0),
            ("budget_warning_threshold = 7.0\n", 1.0),
        ] {
            let mut layered = Config::default();
            layered
                .merge_toml_str("[agent]\nbudget_warning_threshold = 1.0\n")
                .expect("merge the parent layer");
            layered
                .merge_toml_str(&format!("[agent]\n{child_agent}"))
                .expect("merge the child layer");
            assert_eq!(
                layered.agent.budget_warning_threshold, expected,
                "merged {child_agent}"
            );

            let parent_id =
                crate::connection::RealmId::parse("parent").expect("valid parent realm");
            let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");
            let mut parent = Config::default();
            parent.agent.budget_warning_threshold = 1.0;
            parent.realm.insert(
                parent_id.to_string(),
                crate::connection::RealmConfigSection::default(),
            );
            // Every child document loads with the default threshold: an
            // explicit 0.8, an omitted key, and an out-of-range value alike.
            let mut child = Config::default();
            child.realm.insert(
                child_id.to_string(),
                crate::connection::RealmConfigSection {
                    parent: Some(parent_id.clone()),
                    ..Default::default()
                },
            );
            let docs =
                std::collections::BTreeMap::from([(parent_id, parent), (child_id.clone(), child)]);
            let raw_docs = std::collections::BTreeMap::from([(
                child_id.clone(),
                toml::from_str(&format!("[agent]\n{child_agent}")).expect("raw child config"),
            )]);
            let effective = compose_effective_config(&docs, &raw_docs, &child_id)
                .expect("realm composition should succeed");
            assert_eq!(
                effective.agent.budget_warning_threshold, expected,
                "composed {child_agent}"
            );
        }
    }

    /// Releases through 0.9.0 never read `[agent] budget_warning_threshold`,
    /// so a document they wrote may hold any value. It still loads and
    /// validates: an out-of-range value warns and falls back to the default,
    /// and a layer that holds one keeps the threshold it inherits.
    #[test]
    fn test_out_of_range_budget_warning_threshold_loads_as_the_default_with_a_warning() {
        let default = AgentConfig::default().budget_warning_threshold;
        assert_eq!(default, 0.8, "the template default");
        for threshold in ["0.0", "-0.5", "1.5", "nan", "inf"] {
            let (config, warnings) = Config::from_persisted_toml(&format!(
                "[agent]\nbudget_warning_threshold = {threshold}\n"
            ))
            .expect("a document with any threshold loads");
            assert_eq!(
                config.agent.budget_warning_threshold, default,
                "{threshold} falls back to the default"
            );
            assert_eq!(
                warnings,
                vec![ConfigWarning::OutOfRangeBudgetWarningThreshold],
                "{threshold}"
            );
            config
                .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
                .expect("the loaded document validates");
        }
        for (text, threshold) in [("0.5", 0.5), ("1.0", 1.0)] {
            let (config, warnings) = Config::from_persisted_toml(&format!(
                "[agent]\nbudget_warning_threshold = {text}\n"
            ))
            .expect("an in-range threshold loads");
            assert_eq!(config.agent.budget_warning_threshold, threshold, "{text}");
            assert!(warnings.is_empty(), "{text}: {warnings:?}");
        }

        let mut layered = Config::default();
        layered
            .merge_toml_str("[agent]\nbudget_warning_threshold = 0.5\n")
            .expect("merge the parent layer");
        let warnings = layered
            .merge_toml_str_with_warnings("[agent]\nbudget_warning_threshold = 7.0\n")
            .expect("merge the out-of-range layer");
        assert_eq!(
            warnings,
            vec![ConfigWarning::OutOfRangeBudgetWarningThreshold]
        );
        assert_eq!(
            layered.agent.budget_warning_threshold, 0.5,
            "an ignored value keeps the inherited threshold"
        );

        // A config that bypassed the load boundary is not refused either.
        let mut config = Config::default();
        config.agent.budget_warning_threshold = 1.5;
        config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("an out-of-range threshold never fails validation");
    }

    #[test]
    fn test_realm_agent_output_schema_loads_with_an_unapplied_warning() {
        let (config, warnings) =
            Config::from_persisted_toml("[agent.output_schema]\ntype = \"object\"\n")
                .expect("a realm output_schema still loads");
        assert!(config.agent.output_schema.is_some());
        assert!(
            warnings
                .iter()
                .any(|warning| warning.to_string().contains("[agent] output_schema")),
            "a realm output_schema must warn that it applies to no session: {warnings:?}"
        );
    }

    #[test]
    fn test_merge_hooks_entries_append() {
        let mut base = Config::default();
        let base_entry = HookEntryConfig {
            id: HookId::new("base"),
            ..HookEntryConfig::default()
        };
        base.hooks.entries.push(base_entry);

        let mut other = Config::default();
        let other_entry = HookEntryConfig {
            id: HookId::new("other"),
            ..HookEntryConfig::default()
        };
        other.hooks.entries.push(other_entry);

        base.merge(other);
        let ids = base
            .hooks
            .entries
            .iter()
            .map(|entry| entry.id.0.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["base", "other"]);
    }

    // ---- P3a: Config::merge inheritance reworks ---------------------------

    fn mcp_server(name: &str, command: &str) -> crate::mcp_config::McpServerConfig {
        crate::mcp_config::McpServerConfig {
            name: name.to_string(),
            transport: crate::mcp_config::McpTransportConfig::Stdio(
                crate::mcp_config::McpStdioConfig {
                    command: command.to_string(),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    secret_env: std::collections::BTreeSet::new(),
                    cwd: None,
                },
            ),
            connect_timeout_secs: None,
            tool_names: Default::default(),
            access: None,
            connector: None,
            account: None,
        }
    }

    fn skill_repo(
        name: &str,
        uuid: &str,
        path: &str,
    ) -> crate::skills_config::SkillRepositoryConfig {
        crate::skills_config::SkillRepositoryConfig {
            name: name.to_string(),
            source_uuid: crate::skills::SourceUuid::parse(uuid).expect("valid uuid"),
            transport: crate::skills_config::SkillRepoTransport::Filesystem {
                path: path.to_string(),
            },
        }
    }

    fn skills_identity_overlay(
        label: &str,
        from_uuid: &str,
        to_uuid: &str,
    ) -> crate::skills_config::SkillsIdentityConfig {
        let from = crate::skills::SourceUuid::parse(from_uuid).expect("valid source uuid");
        let to = crate::skills::SourceUuid::parse(to_uuid).expect("valid source uuid");
        let from_skill = crate::skills::SkillName::parse(&format!("{label}-old"))
            .expect("valid source skill name");
        let to_skill = crate::skills::SkillName::parse(&format!("{label}-new"))
            .expect("valid target skill name");
        crate::skills_config::SkillsIdentityConfig {
            lineage: vec![crate::skills::SourceIdentityLineage {
                event_id: format!("{label}-lineage"),
                recorded_at_unix_secs: 1,
                required_from_skills: vec![from_skill.clone()],
                event: crate::skills::SourceIdentityLineageEvent::Rotate {
                    from: from.clone(),
                    to: to.clone(),
                },
            }],
            remaps: vec![crate::skills::SkillKeyRemap {
                from: crate::skills::SkillKey::new(from, from_skill),
                to: crate::skills::SkillKey::new(to.clone(), to_skill.clone()),
                reason: Some(format!("{label}-remap")),
            }],
            aliases: vec![crate::skills::SkillAlias {
                alias: format!("{label}-alias"),
                to: crate::skills::SkillKey::new(to, to_skill),
            }],
        }
    }

    #[test]
    fn ordinary_toml_merge_honors_explicit_default_skills_health_thresholds() {
        let mut config = Config::default();
        config.skills.health_thresholds = crate::skills::SourceHealthThresholds {
            degraded_invalid_ratio: 0.25,
            unhealthy_invalid_ratio: 0.75,
            degraded_failure_streak: 8,
            unhealthy_failure_streak: 20,
        };

        config
            .merge_toml_str(
                r"
[skills.health_thresholds]
degraded_invalid_ratio = 0.05
unhealthy_invalid_ratio = 0.40
degraded_failure_streak = 3
unhealthy_failure_streak = 10
",
            )
            .expect("explicit default health thresholds should parse");

        assert_eq!(
            config.skills.health_thresholds,
            crate::skills::SourceHealthThresholds::default(),
            "an explicitly present default-valued health section must reset an inherited value"
        );
    }

    #[test]
    fn realm_skills_compose_identity_parent_first_and_reset_health_by_presence() {
        let parent_id = crate::connection::RealmId::parse("parent").expect("valid parent realm");
        let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");

        let mut parent = Config::default();
        parent.realm.insert(
            parent_id.to_string(),
            crate::connection::RealmConfigSection::default(),
        );
        parent.skills.health_thresholds = crate::skills::SourceHealthThresholds {
            degraded_invalid_ratio: 0.25,
            unhealthy_invalid_ratio: 0.75,
            degraded_failure_streak: 8,
            unhealthy_failure_streak: 20,
        };
        parent.skills.identity = skills_identity_overlay(
            "parent",
            "00000000-0000-4000-8000-000000000021",
            "00000000-0000-4000-8000-000000000022",
        );

        let mut child = Config::default();
        child.realm.insert(
            child_id.to_string(),
            crate::connection::RealmConfigSection {
                parent: Some(parent_id.clone()),
                ..Default::default()
            },
        );
        child.skills.identity = skills_identity_overlay(
            "child",
            "00000000-0000-4000-8000-000000000023",
            "00000000-0000-4000-8000-000000000024",
        );

        let docs =
            std::collections::BTreeMap::from([(parent_id, parent), (child_id.clone(), child)]);
        let raw_docs = std::collections::BTreeMap::from([(
            child_id.clone(),
            toml::from_str(
                r"
[skills.health_thresholds]
degraded_invalid_ratio = 0.05
unhealthy_invalid_ratio = 0.40
degraded_failure_streak = 3
unhealthy_failure_streak = 10
",
            )
            .expect("raw child skills config should parse"),
        )]);

        let effective = compose_effective_config(&docs, &raw_docs, &child_id)
            .expect("realm composition should succeed");

        assert_eq!(
            effective.skills.health_thresholds,
            crate::skills::SourceHealthThresholds::default(),
            "an explicit child default must reset the parent's health thresholds"
        );
        assert_eq!(
            effective
                .skills
                .identity
                .lineage
                .iter()
                .map(|entry| entry.event_id.as_str())
                .collect::<Vec<_>>(),
            vec!["parent-lineage", "child-lineage"]
        );
        assert_eq!(
            effective
                .skills
                .identity
                .remaps
                .iter()
                .map(|entry| entry.reason.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("parent-remap"), Some("child-remap")]
        );
        assert_eq!(
            effective
                .skills
                .identity
                .aliases
                .iter()
                .map(|entry| entry.alias.as_str())
                .collect::<Vec<_>>(),
            vec!["parent-alias", "child-alias"]
        );
    }

    // RCT-12
    #[test]
    fn effective_config_unions_model_defaults_child_wins() {
        let mut base = Config::default();
        base.models.openai = "parent-openai".to_string();
        base.models.anthropic = "parent-anthropic".to_string();
        let mut child = Config::default();
        child.models.anthropic = "child-anthropic".to_string();
        base.merge(child);
        assert_eq!(
            base.models.openai, "parent-openai",
            "child inherits the parent's openai default"
        );
        assert_eq!(
            base.models.anthropic, "child-anthropic",
            "child overrides only its anthropic default"
        );
    }

    // RCT-14
    #[test]
    fn effective_config_unions_mcp_limits_skills() {
        let mut base = Config::default();
        base.limits.budget = Some(1000);
        base.tools.mcp_servers = vec![mcp_server("shared", "base-cmd")];
        base.skills.repositories = vec![skill_repo(
            "base-repo",
            "00000000-0000-4000-8000-000000000001",
            "/b",
        )];

        let mut child = Config::default();
        child.limits.max_sessions = Some(7);
        child.tools.mcp_servers = vec![mcp_server("shared", "child-cmd"), mcp_server("extra", "x")];
        child.skills.repositories = vec![skill_repo(
            "child-repo",
            "00000000-0000-4000-8000-000000000002",
            "/c",
        )];

        base.merge(child);

        // limits: per-field child-wins (both survive).
        assert_eq!(base.limits.budget, Some(1000));
        assert_eq!(base.limits.max_sessions, Some(7));

        // mcp: union by name, child overrides same name, appends new.
        let names: Vec<&str> = base
            .tools
            .mcp_servers
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, vec!["shared", "extra"]);
        let shared = base
            .tools
            .mcp_servers
            .iter()
            .find(|s| s.name == "shared")
            .unwrap();
        assert!(
            matches!(
                &shared.transport,
                crate::mcp_config::McpTransportConfig::Stdio(c) if c.command == "child-cmd"
            ),
            "child overrides the same-named inherited server"
        );

        // skills: repositories append parent-first.
        let repos: Vec<&str> = base
            .skills
            .repositories
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(repos, vec!["base-repo", "child-repo"]);
    }

    #[test]
    fn realm_skill_composition_preserves_distinct_same_named_source_uuids() {
        let parent_id = crate::connection::RealmId::parse("parent").expect("valid parent realm");
        let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");
        let parent_source =
            crate::skills::SourceUuid::parse("00000000-0000-4000-8000-000000000011")
                .expect("valid parent source uuid");
        let child_source = crate::skills::SourceUuid::parse("00000000-0000-4000-8000-000000000012")
            .expect("valid child source uuid");

        let mut parent = Config::default();
        parent.realm.insert(
            parent_id.to_string(),
            crate::connection::RealmConfigSection::default(),
        );
        parent.skills.repositories = vec![skill_repo(
            "shared-display-name",
            &parent_source.to_string(),
            "/parent",
        )];

        let mut child = Config::default();
        child.realm.insert(
            child_id.to_string(),
            crate::connection::RealmConfigSection {
                parent: Some(parent_id.clone()),
                ..Default::default()
            },
        );
        child.skills.repositories = vec![skill_repo(
            "shared-display-name",
            &child_source.to_string(),
            "/child",
        )];

        let docs =
            std::collections::BTreeMap::from([(parent_id, parent), (child_id.clone(), child)]);
        let effective =
            compose_effective_config(&docs, &std::collections::BTreeMap::new(), &child_id)
                .expect("realm composition should succeed");

        assert_eq!(effective.skills.repositories.len(), 2);
        assert_eq!(
            effective
                .skills
                .repositories
                .iter()
                .map(|repo| (&repo.source_uuid, repo.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (&parent_source, "shared-display-name"),
                (&child_source, "shared-display-name"),
            ],
            "display-name collisions must not erase a distinct canonical source"
        );
    }

    #[test]
    fn skill_repository_merge_overrides_matching_source_uuid() {
        let source_uuid = "00000000-0000-4000-8000-000000000013";
        let mut parent = Config::default();
        parent.skills.repositories = vec![skill_repo("parent-name", source_uuid, "/parent")];
        let mut child = Config::default();
        child.skills.repositories = vec![skill_repo("child-name", source_uuid, "/child")];

        parent.merge(child);

        assert_eq!(parent.skills.repositories.len(), 1);
        assert_eq!(parent.skills.repositories[0].name, "child-name");
        assert!(matches!(
            &parent.skills.repositories[0].transport,
            crate::skills_config::SkillRepoTransport::Filesystem { path } if path == "/child"
        ));
    }

    const RESOURCE_SOURCE: &str = "00000000-0000-4000-8000-000000000031";

    fn resource_skill(skill: &str) -> crate::skills::SkillKey {
        crate::skills::SkillKey::new(
            crate::skills::SourceUuid::parse(RESOURCE_SOURCE).expect("valid source uuid"),
            crate::skills::SkillName::parse(skill).expect("valid skill name"),
        )
    }

    fn shared_document(
        plugin_root: &str,
        skills: &[&str],
    ) -> crate::skills_config::SharedSkillDocumentConfig {
        crate::skills_config::SharedSkillDocumentConfig::new(
            plugin_root,
            "docs/conventions.md",
            skills.iter().map(|skill| resource_skill(skill)),
        )
    }

    /// `[skills.resources]` composes like the identity overlays: a child
    /// realm adds to what its parents declare, parent first, and takes
    /// nothing away. Each realm composes its own chain only.
    #[test]
    fn realm_skill_resources_compose_parent_first_and_are_never_removed() {
        use crate::skills_config::SkillResourcesConfig;

        let parent_id = crate::connection::RealmId::parse("parent").expect("valid parent realm");
        let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");

        let mut parent = Config::default();
        parent.realm.insert(
            parent_id.to_string(),
            crate::connection::RealmConfigSection::default(),
        );
        parent.skills.resources = SkillResourcesConfig::new(
            [resource_skill("alpha")],
            [shared_document("/opt/plugins/parent", &["alpha"])],
        );

        let mut child = Config::default();
        child.realm.insert(
            child_id.to_string(),
            crate::connection::RealmConfigSection {
                parent: Some(parent_id.clone()),
                ..Default::default()
            },
        );
        child.skills.resources = SkillResourcesConfig::new(
            [resource_skill("alpha"), resource_skill("beta")],
            [
                shared_document("/opt/plugins/parent", &["alpha"]),
                shared_document("/opt/plugins/child", &["beta"]),
            ],
        );

        let docs = std::collections::BTreeMap::from([
            (parent_id.clone(), parent),
            (child_id.clone(), child),
        ]);
        let compose = |head: &crate::connection::RealmId| {
            compose_effective_config(&docs, &std::collections::BTreeMap::new(), head)
                .expect("realm composition should succeed")
                .skills
                .resources
        };

        assert_eq!(
            compose(&child_id),
            SkillResourcesConfig::new(
                [resource_skill("alpha"), resource_skill("beta")],
                [
                    shared_document("/opt/plugins/parent", &["alpha"]),
                    shared_document("/opt/plugins/child", &["beta"]),
                ],
            ),
            "the parent's declarations first, the child's after them, an equal one once"
        );
        assert_eq!(
            compose(&parent_id),
            SkillResourcesConfig::new(
                [resource_skill("alpha")],
                [shared_document("/opt/plugins/parent", &["alpha"])],
            ),
            "a parent realm composes nothing of its child"
        );
    }

    /// A child realm that states no `[skills.resources]` composes its
    /// parent's, and a chain that states none composes none.
    #[test]
    fn realm_skill_resources_are_inherited_and_absent_when_no_realm_states_them() {
        use crate::skills_config::SkillResourcesConfig;

        let parent_id = crate::connection::RealmId::parse("parent").expect("valid parent realm");
        let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");
        let chain = |parent_resources: SkillResourcesConfig| {
            let mut parent = Config::default();
            parent.realm.insert(
                parent_id.to_string(),
                crate::connection::RealmConfigSection::default(),
            );
            parent.skills.resources = parent_resources;
            let mut child = Config::default();
            child.realm.insert(
                child_id.to_string(),
                crate::connection::RealmConfigSection {
                    parent: Some(parent_id.clone()),
                    ..Default::default()
                },
            );
            let docs = std::collections::BTreeMap::from([
                (parent_id.clone(), parent),
                (child_id.clone(), child),
            ]);
            compose_effective_config(&docs, &std::collections::BTreeMap::new(), &child_id)
                .expect("realm composition should succeed")
                .skills
                .resources
        };

        let declared = SkillResourcesConfig::new(
            [resource_skill("alpha")],
            [shared_document("/opt/plugins/parent", &["alpha", "beta"])],
        );
        assert_eq!(chain(declared.clone()), declared);
        assert!(chain(SkillResourcesConfig::default()).is_empty());
    }

    /// A parent and a child that declare one plugin root and document for
    /// different skills: the child composes both declarations, so both
    /// skills are named for the document there, and the parent composes its
    /// own alone. Only a declaration equal in root, document and skills is
    /// kept once.
    #[test]
    fn realm_skill_resources_keep_each_declaration_of_one_document() {
        use crate::skills_config::SkillResourcesConfig;

        let parent_id = crate::connection::RealmId::parse("parent").expect("valid parent realm");
        let child_id = crate::connection::RealmId::parse("child").expect("valid child realm");

        let mut parent = Config::default();
        parent.realm.insert(
            parent_id.to_string(),
            crate::connection::RealmConfigSection::default(),
        );
        parent.skills.resources =
            SkillResourcesConfig::new([], [shared_document("/opt/plugins/team", &["alpha"])]);

        let mut child = Config::default();
        child.realm.insert(
            child_id.to_string(),
            crate::connection::RealmConfigSection {
                parent: Some(parent_id.clone()),
                ..Default::default()
            },
        );
        child.skills.resources =
            SkillResourcesConfig::new([], [shared_document("/opt/plugins/team", &["beta"])]);

        let docs = std::collections::BTreeMap::from([
            (parent_id.clone(), parent),
            (child_id.clone(), child),
        ]);
        let compose = |head: &crate::connection::RealmId| {
            compose_effective_config(&docs, &std::collections::BTreeMap::new(), head)
                .expect("realm composition should succeed")
                .skills
                .resources
        };

        assert_eq!(
            compose(&child_id),
            SkillResourcesConfig::new(
                [],
                [
                    shared_document("/opt/plugins/team", &["alpha"]),
                    shared_document("/opt/plugins/team", &["beta"]),
                ],
            ),
            "the child composes the parent's declaration and its own"
        );
        assert_eq!(
            compose(&parent_id),
            SkillResourcesConfig::new([], [shared_document("/opt/plugins/team", &["alpha"])]),
            "the parent composes its own declaration alone"
        );
    }

    /// The layers of one realm's documents fold the same way
    /// (`Config::merge`): a layer adds to the one below it.
    #[test]
    fn skill_resources_merge_adds_a_layer_to_the_one_below() {
        use crate::skills_config::SkillResourcesConfig;

        let mut base = Config::default();
        base.skills.resources = SkillResourcesConfig::new([resource_skill("alpha")], []);
        let mut layer = Config::default();
        layer.skills.resources = SkillResourcesConfig::new(
            [resource_skill("beta"), resource_skill("alpha")],
            [shared_document("/opt/plugins/team", &["alpha"])],
        );
        base.merge(layer);
        let merged = SkillResourcesConfig::new(
            [resource_skill("alpha"), resource_skill("beta")],
            [shared_document("/opt/plugins/team", &["alpha"])],
        );
        assert_eq!(base.skills.resources, merged);

        // A layer that declares nothing leaves the declarations as they are.
        base.merge(Config::default());
        assert_eq!(base.skills.resources, merged);
    }

    // RCT-15
    #[test]
    fn config_merge_folds_realm_map_child_wins() {
        let mut base = Config::default();
        base.realm.insert(
            "global".to_string(),
            crate::connection::RealmConfigSection::default(),
        );
        let mut child = Config::default();
        child.realm.insert(
            "team".to_string(),
            crate::connection::RealmConfigSection {
                parent: Some(crate::connection::RealmId::global()),
                ..Default::default()
            },
        );
        base.merge(child);
        assert!(base.realm.contains_key("global"), "inherited realm visible");
        assert!(base.realm.contains_key("team"));
        assert_eq!(
            base.realm.get("team").and_then(|s| s.parent.clone()),
            Some(crate::connection::RealmId::global())
        );
    }

    // RCT-37
    #[test]
    fn child_cannot_remove_inherited_mcp_or_hook_entries() {
        let mut base = Config::default();
        base.tools.mcp_servers = vec![mcp_server("inherited", "cmd")];
        base.hooks.entries.push(HookEntryConfig {
            id: HookId::new("inherited-hook"),
            ..HookEntryConfig::default()
        });

        // Child sets nothing: an empty child must NOT drop inherited entries
        // (emptiness != removal, no tombstones).
        let child = Config::default();
        base.merge(child);

        assert_eq!(
            base.tools.mcp_servers.len(),
            1,
            "empty child must not remove an inherited mcp server"
        );
        assert_eq!(base.tools.mcp_servers[0].name, "inherited");
        assert!(
            base.hooks
                .entries
                .iter()
                .any(|h| h.id.0.as_str() == "inherited-hook"),
            "empty child must not remove an inherited hook"
        );
    }

    #[test]
    fn test_merge_self_hosted_preserves_lower_layer_servers_and_models() {
        let mut base = Config::default();
        base.merge_toml_str(
            r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"
"#,
        )
        .expect("base self-hosted server");
        base.merge_toml_str(
            r#"
[self_hosted.models.test-self-hosted-edge]
server = "local"
remote_model = "test-remote-edge"
display_name = "Test Edge Model"
family = "test-self-hosted-family"
"#,
        )
        .expect("overlay self-hosted model");

        assert!(base.self_hosted.servers.contains_key("local"));
        assert!(
            base.self_hosted
                .models
                .contains_key("test-self-hosted-edge")
        );
        let registry = base
            .model_registry(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("merged self-hosted registry");
        assert_eq!(
            registry
                .entry("test-self-hosted-edge")
                .and_then(|entry| entry.self_hosted.as_ref())
                .map(|server| server.server_id.as_str()),
            Some("local")
        );
    }

    #[test]
    fn test_merge_self_hosted_partial_server_override_preserves_existing_fields() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"
api_style = "responses"
"#,
            )
            .expect("base server");
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
transport = "openai_compatible"
"#,
            )
            .expect("overlay server");

        let server = config
            .self_hosted
            .servers
            .get("local")
            .expect("merged server");
        assert_eq!(server.base_url, "http://127.0.0.1:11434");
        assert_eq!(server.api_style, SelfHostedApiStyle::Responses);
        assert_eq!(server.transport, SelfHostedTransport::OpenAiCompatible);
    }

    #[test]
    fn test_merge_self_hosted_input_ceiling_is_presence_based() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
base_url = "http://localhost:11434"
[self_hosted.models.budget-test]
server = "local"
remote_model = "budget-test"
context_window = 1000
max_input_tokens = 800
"#,
            )
            .expect("base");
        config
            .merge_toml_str(
                r"
[self_hosted.models.budget-test]
max_output_tokens = 100
",
            )
            .expect("unrelated overlay");
        assert_eq!(
            config.self_hosted.models["budget-test"].max_input_tokens,
            Some(800)
        );
        config
            .merge_toml_str(
                r"
[self_hosted.models.budget-test]
max_input_tokens = 700
",
            )
            .expect("ceiling override");
        let registry = config
            .model_registry(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("registry");
        let witness = registry
            .profile_witness_for_provider(crate::Provider::SelfHosted, "budget-test")
            .expect("witness");
        assert_eq!(witness.context_window(), Some(1000));
        assert_eq!(witness.max_input_tokens(), Some(700));
        assert_eq!(witness.max_output_tokens(), Some(100));
    }

    /// A self-hosted model's stream-inactivity window merges by presence and
    /// reaches its registry profile; an omitted value keeps the global window.
    #[test]
    fn test_merge_self_hosted_stream_inactivity_window_is_presence_based() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted]
default_model = "slow-prefill"
[self_hosted.servers.local]
base_url = "http://localhost:11434"
[self_hosted.models.slow-prefill]
server = "local"
remote_model = "slow-prefill"
stream_inactivity_timeout_secs = 900
[self_hosted.models.default-window]
server = "local"
remote_model = "default-window"
"#,
            )
            .expect("base");
        config
            .merge_toml_str(
                r"
[self_hosted.models.slow-prefill]
call_timeout_secs = 1200
",
            )
            .expect("unrelated overlay");
        assert_eq!(
            config.self_hosted.models["slow-prefill"].stream_inactivity_timeout_secs,
            Some(900)
        );
        config
            .merge_toml_str(
                r"
[self_hosted.models.slow-prefill]
stream_inactivity_timeout_secs = 600
",
            )
            .expect("window override");
        let restored: Config =
            toml::from_str(&toml::to_string(&config).expect("serialize")).expect("roundtrip");
        let registry = restored
            .model_registry(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("registry");
        let profile = |model| {
            registry
                .profile_for_provider(crate::Provider::SelfHosted, model)
                .expect("self-hosted profile")
        };
        assert_eq!(
            profile("slow-prefill").stream_inactivity_timeout_secs,
            Some(600)
        );
        assert_eq!(profile("slow-prefill").call_timeout_secs, Some(1200));
        assert_eq!(
            profile("default-window").stream_inactivity_timeout_secs,
            None
        );
    }

    /// The reasoning effort levels an operator declares for a
    /// self-hosted model merge by presence, reach the model's registry entry
    /// (each level once, from `none` to `max`), and need
    /// `supports_reasoning`: a declaration without it, an empty one
    /// included, refuses the config.
    #[test]
    fn operator_levels_require_supports_reasoning() {
        use crate::model_profile::capabilities::EffortLevel;

        let catalog = *crate::model_profile::test_catalog::TEST_CATALOG;
        let registry_levels = |config: &Config, model: &str| {
            config
                .model_registry(catalog)
                .expect("registry")
                .entry_for_provider(crate::Provider::SelfHosted, model)
                .and_then(|entry| entry.self_hosted.as_ref())
                .expect("a self-hosted entry")
                .reasoning_effort_levels
                .clone()
        };

        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted]
default_model = "reasoner"
[self_hosted.servers.local]
base_url = "http://localhost:11434"
[self_hosted.models.reasoner]
server = "local"
remote_model = "reasoner"
supports_reasoning = true
reasoning_effort_levels = ["high", "low", "high", "medium"]
[self_hosted.models.plain]
server = "local"
remote_model = "plain"
"#,
            )
            .expect("base");
        assert_eq!(
            config.self_hosted.models["reasoner"].reasoning_effort_levels,
            Some(vec![
                EffortLevel::High,
                EffortLevel::Low,
                EffortLevel::High,
                EffortLevel::Medium
            ]),
            "the config keeps the declaration as the operator wrote it"
        );
        assert_eq!(
            config.self_hosted.models["plain"].reasoning_effort_levels,
            None
        );
        config
            .validate(catalog)
            .expect("declared levels with supports_reasoning are accepted");
        assert_eq!(
            registry_levels(&config, "reasoner"),
            Some(vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High
            ]),
            "the registry holds each declared level once, from none to max"
        );
        assert_eq!(registry_levels(&config, "plain"), None);

        // A layer that does not name the field keeps the declaration.
        config
            .merge_toml_str(
                r"
[self_hosted.models.reasoner]
max_output_tokens = 100
",
            )
            .expect("unrelated overlay");
        assert_eq!(
            registry_levels(&config, "reasoner"),
            Some(vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High
            ])
        );

        // A layer that names it replaces it; an empty list is a declaration
        // (the model takes no effort level), not an omission.
        config
            .merge_toml_str(
                r"
[self_hosted.models.reasoner]
reasoning_effort_levels = []
",
            )
            .expect("replacing overlay");
        assert_eq!(
            config.self_hosted.models["reasoner"].reasoning_effort_levels,
            Some(Vec::new())
        );
        assert_eq!(registry_levels(&config, "reasoner"), Some(Vec::new()));

        // Declared levels on a model without reasoning support: refused,
        // naming the model and the field.
        for declaration in [r#"["low"]"#, "[]"] {
            let mut refused = config.clone();
            refused
                .merge_toml_str(&format!(
                    "[self_hosted.models.plain]\nreasoning_effort_levels = {declaration}\n"
                ))
                .expect("the layer parses");
            let error = refused
                .validate(catalog)
                .expect_err("levels declared without supports_reasoning must fail");
            assert!(matches!(error, ConfigError::Validation(_)), "{error}");
            assert_eq!(
                error.to_string(),
                "Validation error: self_hosted.models.plain.reasoning_effort_levels is declared, \
                 but the model does not declare supports_reasoning = true; reasoning effort \
                 levels can be declared only for a model that supports reasoning",
                "{declaration}"
            );
            assert!(refused.model_registry(catalog).is_err(), "{declaration}");
        }

        // A word that is not an effort level does not parse.
        assert!(
            config
                .clone()
                .merge_toml_str(
                    "[self_hosted.models.reasoner]\nreasoning_effort_levels = [\"ultra\"]\n"
                )
                .is_err()
        );
    }

    /// A self-hosted model that declares no reasoning effort levels
    /// serializes as it did before the field existed; a declaration
    /// round-trips in the level words.
    #[test]
    fn operator_levels_serialize_only_when_declared() {
        use crate::model_profile::capabilities::EffortLevel;

        let undeclared = serde_json::to_value(SelfHostedModelConfig::default()).expect("json");
        assert!(undeclared.get("reasoning_effort_levels").is_none());
        assert!(
            !toml::to_string(&SelfHostedModelConfig::default())
                .expect("toml")
                .contains("reasoning_effort_levels")
        );

        let declared = SelfHostedModelConfig {
            supports_reasoning: true,
            reasoning_effort_levels: Some(vec![EffortLevel::Low, EffortLevel::Xhigh]),
            ..Default::default()
        };
        let value = serde_json::to_value(&declared).expect("json");
        assert_eq!(
            value["reasoning_effort_levels"],
            serde_json::json!(["low", "xhigh"])
        );
        let restored: SelfHostedModelConfig = serde_json::from_value(value).expect("roundtrip");
        assert_eq!(restored, declared);
        let from_toml: SelfHostedModelConfig =
            toml::from_str(&toml::to_string(&declared).expect("toml")).expect("toml roundtrip");
        assert_eq!(from_toml, declared);
    }

    #[test]
    fn custom_model_input_ceiling_roundtrips_and_reaches_registry() {
        let config: Config = toml::from_str(
            r#"
[models.budget-test]
provider = "openai"
context_window = 1000
max_input_tokens = 800
max_output_tokens = 100
"#,
        )
        .expect("config");
        let restored: Config =
            toml::from_str(&toml::to_string(&config).expect("serialize")).expect("roundtrip");
        assert_eq!(
            restored.models.custom["budget-test"].max_input_tokens,
            Some(800)
        );
        let registry = restored
            .model_registry(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("registry");
        let witness = registry
            .profile_witness_for_provider(crate::Provider::OpenAI, "budget-test")
            .expect("witness");
        assert_eq!(witness.context_window(), Some(1000));
        assert_eq!(witness.max_input_tokens(), Some(800));
        assert_eq!(witness.max_output_tokens(), Some(100));
    }

    #[test]
    fn test_merge_self_hosted_partial_override_preserves_unrelated_inherited_entries() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted]
default_model = "test-self-hosted-medium"

[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"

[self_hosted.servers.backup]
base_url = "http://127.0.0.1:11435"

[self_hosted.models.test-self-hosted-edge]
server = "local"
remote_model = "test-remote-edge"
display_name = "Test Edge Model"
family = "test-self-hosted-family"

[self_hosted.models.test-self-hosted-medium]
server = "backup"
remote_model = "test-remote-medium"
display_name = "Test Medium Model"
family = "test-self-hosted-family"
"#,
            )
            .expect("base self-hosted config");
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
api_style = "responses"
"#,
            )
            .expect("overlay self-hosted config");

        assert!(config.self_hosted.servers.contains_key("backup"));
        assert!(
            config
                .self_hosted
                .models
                .contains_key("test-self-hosted-medium")
        );
        let registry = config
            .model_registry(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("registry should remain valid");
        assert_eq!(
            registry
                .entry("test-self-hosted-medium")
                .and_then(|entry| entry.self_hosted.as_ref())
                .map(|server| server.server_id.as_str()),
            Some("backup")
        );
    }

    #[test]
    fn test_merge_self_hosted_empty_table_clears_inherited_entries() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"

[self_hosted.models.test-self-hosted-edge]
server = "local"
remote_model = "test-remote-edge"
display_name = "Test Edge Model"
family = "test-self-hosted-family"
"#,
            )
            .expect("base self-hosted config");

        config
            .merge_toml_str(
                r"
[self_hosted.servers]

[self_hosted.models]
",
            )
            .expect("clear self-hosted config");

        assert!(config.self_hosted.servers.is_empty());
        assert!(config.self_hosted.models.is_empty());
    }

    #[test]
    fn test_self_hosted_legacy_bearer_token_rejected_at_parse() {
        // Pre-1.0 clean break: server credentials live exclusively in realm
        // auth profiles. The retired `bearer_token` carrier is rejected at
        // config parse with a typed error, never tolerated.
        let err = toml::from_str::<Config>(
            r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"
bearer_token = "secret-token"
"#,
        )
        .expect_err("legacy bearer_token must be rejected at config parse");
        assert!(
            err.to_string().contains("bearer_token"),
            "rejection must name the offending field: {err}"
        );
    }

    #[test]
    fn test_self_hosted_legacy_bearer_token_env_rejected_at_parse() {
        let err = toml::from_str::<Config>(
            r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"
bearer_token_env = "OLLAMA_TOKEN"
"#,
        )
        .expect_err("legacy bearer_token_env must be rejected at config parse");
        assert!(
            err.to_string().contains("bearer_token_env"),
            "rejection must name the offending field: {err}"
        );
    }

    #[test]
    fn test_self_hosted_legacy_bearer_token_rejected_in_layered_merge() {
        // The layered merge path parses each overlay through the same typed
        // Config deserializer, so a legacy credential field in any layer is
        // rejected with the same typed parse error.
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
base_url = "http://127.0.0.1:11434"
"#,
            )
            .expect("base server");
        let err = config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
bearer_token_env = "OLLAMA_TOKEN"
"#,
            )
            .expect_err("legacy bearer_token_env overlay must be rejected");
        assert!(matches!(err, ConfigError::Parse(_)));
        assert!(err.to_string().contains("bearer_token_env"));
    }

    // Plan §6.10 deleted the ProviderSettings struct (and its api_keys /
    // base_urls maps) entirely. The corresponding merge test that
    // asserted the "non-default other replaces self" semantics went
    // with it. Realm-scoped base_urls now live in
    // `[realm.<id>.backend.<b>.base_url]` and round-trip through the
    // normal TOML merge path that the
    // `test_merge_extraction_prompt_survives_layering` case exercises.

    #[test]
    fn test_merge_toml_tools_omitted_fields_preserve_lower_layer() {
        let mut config = Config::default();
        config.tools.mob_enabled = true;
        config.tools.shell_enabled = true;

        config
            .merge_toml_str(
                r"
[tools]
shell_enabled = false
",
            )
            .expect("merge should succeed");

        assert!(config.tools.mob_enabled);
        assert!(!config.tools.shell_enabled);
    }

    #[test]
    fn test_merge_toml_tools_explicit_default_overrides_lower_layer() {
        let mut config = Config::default();
        config.tools.mob_enabled = true;

        config
            .merge_toml_str(
                r"
[tools]
mob_enabled = false
",
            )
            .expect("merge should succeed");

        assert!(!config.tools.mob_enabled);
    }

    /// The `[tools] tool_timeouts` reader of 0.9.9 and 0.9.8: serde's own
    /// `Duration`, which reads only the `{ secs, nanos }` form. A host that
    /// rolls back reads the configs this release wrote with it.
    #[derive(Deserialize)]
    struct StructOnlyToolTimeouts {
        #[serde(default)]
        tools: StructOnlyTools,
    }

    #[derive(Default, Deserialize)]
    struct StructOnlyTools {
        #[serde(default)]
        tool_timeouts: HashMap<String, Duration>,
    }

    /// The documented per-tool timeout form, a humantime string, loads on
    /// every config read path: a persisted document, a layered merge and a
    /// JSON config.
    #[test]
    fn tool_timeouts_load_humantime_strings() {
        let document = r#"
[tools.tool_timeouts]
my_tool = "840s"
other_tool = "14m"
third_tool = "1h 2m"
"#;
        let expected = HashMap::from([
            ("my_tool".to_string(), Duration::from_mins(14)),
            ("other_tool".to_string(), Duration::from_mins(14)),
            ("third_tool".to_string(), Duration::from_mins(62)),
        ]);

        let (persisted, _) =
            Config::from_persisted_toml(document).expect("the persisted document loads");
        assert_eq!(persisted.tools.tool_timeouts, expected);

        let mut layered = Config::default();
        layered
            .merge_toml_str(document)
            .expect("the config layer merges");
        assert_eq!(layered.tools.tool_timeouts, expected);

        let json: Config = serde_json::from_value(serde_json::json!({
            "tools": { "tool_timeouts": {
                "my_tool": "840s",
                "other_tool": "14m",
                "third_tool": "1h 2m",
            } }
        }))
        .expect("the JSON config loads");
        assert_eq!(json.tools.tool_timeouts, expected);
    }

    /// The `{ secs, nanos }` form loads exactly as it did when it was the
    /// only one: each document gives the same timeouts, or the same error
    /// text, as serde's own `Duration` reader.
    #[test]
    fn tool_timeouts_struct_form_loads_exactly_as_serde_duration() {
        for document in [
            "[tools.tool_timeouts]\nmy_tool = { secs = 90, nanos = 0 }\n",
            "[tools.tool_timeouts]\nmy_tool = { nanos = 5, secs = 0 }\n",
            "[tools.tool_timeouts]\nmy_tool = { secs = 1, nanos = 1500000000 }\n",
            "[tools.tool_timeouts.my_tool]\nsecs = 90\nnanos = 0\n",
            "[tools.tool_timeouts]\nmy_tool = [90, 0]\n",
            "[tools.tool_timeouts]\nmy_tool = { secs = 90 }\n",
            "[tools.tool_timeouts]\nmy_tool = { secs = -1, nanos = 0 }\n",
            "[tools.tool_timeouts]\nmy_tool = { secs = 90, nanos = 0, millis = 0 }\n",
            "[tools.tool_timeouts]\nmy_tool = [90]\n",
        ] {
            let loaded = toml::from_str::<Config>(document)
                .map(|config| config.tools.tool_timeouts)
                .map_err(|error| error.to_string());
            let reference = toml::from_str::<StructOnlyToolTimeouts>(document)
                .map(|config| config.tools.tool_timeouts)
                .map_err(|error| error.to_string());
            assert_eq!(loaded, reference, "{document}");
        }
        for document in [
            r#"{"tools":{"tool_timeouts":{"my_tool":{"secs":90,"nanos":0}}}}"#,
            r#"{"tools":{"tool_timeouts":{"my_tool":[90,0]}}}"#,
            r#"{"tools":{"tool_timeouts":{"my_tool":{"secs":90}}}}"#,
            r#"{"tools":{"tool_timeouts":{"my_tool":{"secs":-1,"nanos":0}}}}"#,
        ] {
            let loaded = serde_json::from_str::<Config>(document)
                .map(|config| config.tools.tool_timeouts)
                .map_err(|error| error.to_string());
            let reference = serde_json::from_str::<StructOnlyToolTimeouts>(document)
                .map(|config| config.tools.tool_timeouts)
                .map_err(|error| error.to_string());
            assert_eq!(loaded, reference, "{document}");
        }
    }

    #[test]
    fn tool_timeouts_mixed_string_and_struct_entries_load() {
        let document = r#"
[tools.tool_timeouts]
my_tool = "840s"
other_tool = { secs = 90, nanos = 0 }

[tools.tool_timeouts.third_tool]
secs = 1
nanos = 500000000
"#;
        let expected = HashMap::from([
            ("my_tool".to_string(), Duration::from_mins(14)),
            ("other_tool".to_string(), Duration::from_secs(90)),
            ("third_tool".to_string(), Duration::from_millis(1500)),
        ]);
        let (config, _) = Config::from_persisted_toml(document).expect("mixed entries load");
        assert_eq!(config.tools.tool_timeouts, expected);

        let json: Config = serde_json::from_value(serde_json::json!({
            "tools": { "tool_timeouts": {
                "my_tool": "14m",
                "other_tool": { "secs": 90, "nanos": 0 },
                "third_tool": [1, 500_000_000],
            } }
        }))
        .expect("mixed JSON entries load");
        assert_eq!(json.tools.tool_timeouts, expected);
    }

    /// A per-tool timeout string that is not a duration fails the load with
    /// a config error naming its key; it never loads as a default.
    #[test]
    fn tool_timeouts_invalid_string_is_an_error_naming_the_key() {
        for invalid in ["nope", "", "14", "5 parsecs"] {
            let document = format!("[tools.tool_timeouts]\nmy_tool = {invalid:?}\n");
            let error = Config::from_persisted_toml(&document)
                .expect_err("an invalid per-tool timeout fails the load");
            assert!(
                matches!(&error, ConfigError::Parse(_))
                    && error.to_string().contains("`tools.tool_timeouts.my_tool`"),
                "the load error names the key: {error}"
            );
            let error = Config::default()
                .merge_toml_str(&document)
                .expect_err("an invalid per-tool timeout fails the merge");
            assert!(
                error.to_string().contains("`tools.tool_timeouts.my_tool`"),
                "the merge error names the key: {error}"
            );
            let error = serde_json::from_value::<Config>(serde_json::json!({
                "tools": { "tool_timeouts": { "my_tool": invalid } }
            }))
            .expect_err("an invalid per-tool timeout fails the JSON load");
            assert!(
                error.to_string().contains("`tools.tool_timeouts.my_tool`"),
                "the JSON error names the key: {error}"
            );
        }
    }

    /// Zero and negative strings follow the `{ secs, nanos }` form: zero
    /// loads as a zero timeout, as `{ secs = 0, nanos = 0 }` does, and a
    /// negative value is refused, as a negative `secs` is.
    #[test]
    fn tool_timeouts_zero_and_negative_strings_follow_the_struct_form() {
        let load = |entry: &str| {
            Config::from_persisted_toml(&format!("[tools.tool_timeouts]\nmy_tool = {entry}\n"))
                .map(|(config, _)| config.tools.tool_timeouts.get("my_tool").copied())
        };
        assert_eq!(load("\"0s\"").expect("zero loads"), Some(Duration::ZERO));
        assert_eq!(
            load("{ secs = 0, nanos = 0 }").expect("zero loads"),
            Some(Duration::ZERO)
        );
        assert!(load("\"-5s\"").is_err(), "a negative string is refused");
        assert!(
            load("{ secs = -5, nanos = 0 }").is_err(),
            "a negative secs is refused"
        );
    }

    /// Whatever form a per-tool timeout was read in, a config writes it in
    /// the `{ secs, nanos }` form, in TOML and in JSON, and reads it back.
    #[test]
    fn tool_timeouts_serialize_in_the_struct_form() {
        let (config, _) = Config::from_persisted_toml(
            "[tools.tool_timeouts]\nmy_tool = \"840s\"\nother_tool = { secs = 90, nanos = 0 }\n",
        )
        .expect("the config loads");

        for written in [
            toml::to_string(&config).expect("the config serializes"),
            toml::to_string_pretty(&config).expect("the config serializes"),
        ] {
            let table: toml::Table = toml::from_str(&written).expect("the written TOML parses");
            let entry = table
                .get("tools")
                .and_then(|tools| tools.get("tool_timeouts"))
                .and_then(|timeouts| timeouts.get("my_tool"))
                .expect("the entry is written");
            assert_eq!(
                entry.get("secs").and_then(toml::Value::as_integer),
                Some(840),
                "{written}"
            );
            assert_eq!(
                entry.get("nanos").and_then(toml::Value::as_integer),
                Some(0),
                "{written}"
            );
            let reread: Config = toml::from_str(&written).expect("the written TOML loads");
            assert_eq!(reread.tools.tool_timeouts, config.tools.tool_timeouts);
        }

        let written = serde_json::to_value(&config).expect("the config serializes");
        assert_eq!(
            written["tools"]["tool_timeouts"]["my_tool"],
            serde_json::json!({ "secs": 840, "nanos": 0 })
        );
        let reread: Config = serde_json::from_value(written).expect("the written JSON loads");
        assert_eq!(reread.tools.tool_timeouts, config.tools.tool_timeouts);
    }

    /// A host that rolls back to 0.9.9 or 0.9.8 reads the per-tool timeouts
    /// this release writes: the struct-only reader of those releases reads
    /// the written TOML and JSON.
    #[test]
    fn tool_timeouts_output_reads_with_the_struct_only_reader() {
        let (config, _) = Config::from_persisted_toml(
            "[tools.tool_timeouts]\nmy_tool = \"840s\"\nother_tool = \"1h 2m\"\n",
        )
        .expect("the config loads");
        assert_eq!(config.tools.tool_timeouts.len(), 2);

        let written = toml::to_string_pretty(&config).expect("the config serializes");
        let reader: StructOnlyToolTimeouts =
            toml::from_str(&written).expect("the struct-only reader reads the written TOML");
        assert_eq!(reader.tools.tool_timeouts, config.tools.tool_timeouts);

        let written = serde_json::to_value(&config).expect("the config serializes");
        let reader: StructOnlyToolTimeouts =
            serde_json::from_value(written).expect("the struct-only reader reads the written JSON");
        assert_eq!(reader.tools.tool_timeouts, config.tools.tool_timeouts);
    }

    /// A config patch that sets a per-tool timeout string writes it in the
    /// `{ secs, nanos }` form, like a typed write, so the patched document
    /// stays readable after a rollback to 0.9.9 or 0.9.8. A string that is
    /// not a duration is refused, naming its key.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tool_timeouts_patch_writes_strings_in_the_struct_form() {
        for content in [
            "",
            "[tools.tool_timeouts]\nother_tool = { secs = 90, nanos = 0 }\nmy_tool = { secs = 1, nanos = 0 }\n",
            "[tools.tool_timeouts]\nmy_tool = \"1m\"\n",
        ] {
            let patched = PersistedConfigDocument::patch_content(
                content,
                serde_json::json!({ "tools": { "tool_timeouts": { "my_tool": "840s" } } }),
            )
            .expect("the patch applies");
            assert_eq!(
                patched.config.tools.tool_timeouts.get("my_tool"),
                Some(&Duration::from_mins(14)),
                "{}",
                patched.content
            );
            assert!(
                !patched.content.contains("840s"),
                "the patch writes the struct form: {}",
                patched.content
            );
            let reader: StructOnlyToolTimeouts = toml::from_str(&patched.content)
                .expect("the struct-only reader reads the patched document");
            assert_eq!(
                reader.tools.tool_timeouts,
                patched.config.tools.tool_timeouts
            );
        }

        let error = PersistedConfigDocument::patch_content(
            "",
            serde_json::json!({ "tools": { "tool_timeouts": { "my_tool": "nope" } } }),
        )
        .expect_err("an invalid per-tool timeout is refused");
        assert!(
            error.to_string().contains("`tools.tool_timeouts.my_tool`"),
            "the refusal names the key: {error}"
        );
    }

    #[test]
    fn test_merge_toml_retry_omitted_fields_preserve_lower_layer() {
        let mut config = Config::default();
        config.retry.max_retries = 9;

        config
            .merge_toml_str(
                r#"
[retry]
initial_delay = "750ms"
"#,
            )
            .expect("merge should succeed");

        assert_eq!(config.retry.max_retries, 9);
        assert_eq!(config.retry.initial_delay, Duration::from_millis(750));
    }

    #[test]
    fn test_compaction_threshold_presence_is_preserved_at_default_value() {
        let config: Config = toml::from_str(
            r"
[compaction]
auto_compact_threshold = 100000
",
        )
        .expect("config should parse");

        assert_eq!(config.compaction.auto_compact_threshold, 100_000);
        assert!(config.compaction.auto_compact_threshold_explicit);
    }

    #[test]
    fn test_default_compaction_threshold_serializes_as_inherited() {
        let toml = toml::to_string_pretty(&Config::default()).expect("config should serialize");

        assert!(
            !toml.contains("auto_compact_threshold"),
            "default config should not persist an inherited compaction threshold: {toml}"
        );
    }

    #[test]
    fn test_explicit_default_compaction_threshold_serializes() {
        let mut config = Config::default();
        config.compaction.auto_compact_threshold_explicit = true;

        let toml = toml::to_string_pretty(&config).expect("config should serialize");

        assert!(
            toml.contains("auto_compact_threshold = 100000"),
            "explicit default threshold must survive persistence: {toml}"
        );
    }

    #[test]
    fn test_compaction_max_request_bytes_round_trips_and_defaults_absent() {
        // Absent by default: the factory fills the catalog's approximate
        // per-provider cap, so an inherited value must not be persisted.
        let toml = toml::to_string_pretty(&Config::default()).expect("config should serialize");
        assert!(
            !toml.contains("max_request_bytes"),
            "default config should not persist an inherited request-byte cap: {toml}"
        );

        let config: Config = toml::from_str(
            r"
[compaction]
max_request_bytes = 9000000
",
        )
        .expect("config should parse");
        assert_eq!(config.compaction.max_request_bytes, Some(9_000_000));

        let reserialized = toml::to_string_pretty(&config).expect("config should serialize");
        assert!(
            reserialized.contains("max_request_bytes = 9000000"),
            "explicit request-byte cap must survive persistence: {reserialized}"
        );
    }

    /// The near-compaction switch a config document states under
    /// `[compaction]`, as the document is written back: `None` when the
    /// written document holds no such key.
    fn written_near_notice(config: &Config) -> Option<bool> {
        serde_json::to_value(config).expect("config should serialize")["compaction"]["near_notice"]
            .as_bool()
    }

    /// The `[compaction]` key that switches the near-compaction notice is
    /// read, written back and read again, in a TOML document and in the JSON
    /// a configuration method carries. A document that states nothing is
    /// written without the key. One that states the default keeps the key:
    /// the statement is what a child realm overrides its parent with.
    #[test]
    fn test_compaction_near_notice_survives_a_write_and_is_absent_by_default() {
        let toml = toml::to_string_pretty(&Config::default()).expect("config should serialize");
        assert!(
            !toml.contains("near_notice"),
            "a default config should not persist the notice switch: {toml}"
        );
        assert_eq!(written_near_notice(&Config::default()), None);

        for stated in [false, true] {
            let config: Config = toml::from_str(&format!("[compaction]\nnear_notice = {stated}\n"))
                .expect("config should parse");
            let reserialized = toml::to_string_pretty(&config).expect("config should serialize");
            assert!(
                reserialized.contains(&format!("near_notice = {stated}")),
                "a stated notice switch must survive persistence: {reserialized}"
            );
            let reread: Config = toml::from_str(&reserialized).expect("the written config parses");
            assert_eq!(
                written_near_notice(&reread),
                Some(stated),
                "the switch is read back from the written document"
            );

            let patched: Config = serde_json::from_value(serde_json::json!({
                "compaction": { "near_notice": stated },
            }))
            .expect("the JSON form parses");
            assert_eq!(
                written_near_notice(&patched),
                Some(stated),
                "the JSON form hands the switch back"
            );
        }
    }

    /// A child document inherits its parent's notice switch when it states
    /// no compaction section, keeps it when it states another key of the
    /// section and not the switch, and overrides it when it states the
    /// switch, in either direction. The documents are folded root first, as
    /// a realm's chain is.
    #[test]
    fn test_compaction_near_notice_is_inherited_and_overridden_by_statement() {
        let fold = |documents: &[&str]| -> Config {
            let mut config = Config::default();
            for document in documents {
                config
                    .merge_toml_str(document)
                    .expect("the document should merge");
            }
            config
        };
        let off = "[compaction]\nnear_notice = false\n";
        let on = "[compaction]\nnear_notice = true\n";
        let no_compaction_section = "max_tokens = 1000\n";
        let another_compaction_key = "[compaction]\nrecent_turn_budget = 6\n";

        assert_eq!(
            written_near_notice(&fold(&[off, no_compaction_section])),
            Some(false),
            "a child that states no compaction section inherits its parent's switch"
        );
        // The section's other keys are replaced as a whole by a child that
        // states any of them. The switch is a host's standing choice: a
        // child that tunes another key and says nothing of the notice keeps
        // it.
        let tuned = fold(&[off, another_compaction_key]);
        assert_eq!(
            written_near_notice(&tuned),
            Some(false),
            "a child that states another compaction key and not the switch keeps its parent's"
        );
        assert_eq!(
            serde_json::to_value(&tuned).expect("config should serialize")["compaction"]["recent_turn_budget"],
            6,
            "and its own key is the child's"
        );
        assert_eq!(
            written_near_notice(&fold(&[off, on])),
            Some(true),
            "a child that states the notice on overrides a parent that switched it off"
        );
        assert_eq!(
            written_near_notice(&fold(&[on, off])),
            Some(false),
            "a child that switches the notice off overrides a parent that states it on"
        );
    }

    /// The switch is inherited on its own. A child document that states the
    /// switch and no other key of the section takes the switch and keeps
    /// its parent's other compaction keys, which a child that states one of
    /// them replaces as a whole.
    #[test]
    fn test_compaction_near_notice_stated_alone_resets_no_other_key() {
        let mut config = Config::default();
        config
            .merge_toml_str("[compaction]\nrecent_turn_budget = 6\nmax_summary_tokens = 2048\n")
            .expect("the parent document should merge");
        config
            .merge_toml_str("[compaction]\nnear_notice = false\n")
            .expect("the child document should merge");

        assert_eq!(
            written_near_notice(&config),
            Some(false),
            "the child's switch is taken"
        );
        assert_eq!(
            config.compaction.recent_turn_budget, 6,
            "a child that states the switch alone keeps its parent's other keys"
        );
        assert_eq!(config.compaction.max_summary_tokens, 2048);
    }

    /// The mixed case: a child document that states the switch and another
    /// key of the section, over a parent that states the switch the other
    /// way and tunes a key the child does not state. The child's switch is
    /// taken, in either direction; its own key is the child's; and the
    /// section's other keys are replaced together, so the key the parent
    /// tuned is back at its default.
    #[test]
    fn test_compaction_near_notice_stated_with_another_key_takes_both_and_replaces_the_rest() {
        for (parents, childs) in [(false, true), (true, false)] {
            let mut config = Config::default();
            config
                .merge_toml_str(&format!(
                    "[compaction]\nnear_notice = {parents}\nrecent_turn_budget = 6\n"
                ))
                .expect("the parent document should merge");
            assert_eq!(config.compaction.recent_turn_budget, 6);
            config
                .merge_toml_str(&format!(
                    "[compaction]\nnear_notice = {childs}\nmax_summary_tokens = 2048\n"
                ))
                .expect("the child document should merge");

            assert_eq!(
                written_near_notice(&config),
                Some(childs),
                "the child's switch is taken over its parent's ({parents})"
            );
            assert_eq!(
                config.compaction.max_summary_tokens, 2048,
                "the child's own key is the child's"
            );
            assert_eq!(
                config.compaction.recent_turn_budget,
                CompactionRuntimeConfig::default().recent_turn_budget,
                "a key the parent tuned and the child does not state is back at its default"
            );
        }
    }

    #[test]
    fn test_validate_rejects_zero_compaction_max_request_bytes() {
        let config = Config {
            compaction: CompactionRuntimeConfig {
                max_request_bytes: Some(0),
                ..CompactionRuntimeConfig::default()
            },
            ..Config::default()
        };
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("max_request_bytes=0 should be invalid");
        assert!(
            err.to_string().contains("max_request_bytes"),
            "unexpected validation error: {err}"
        );
    }

    #[test]
    fn test_validate_rejects_zero_min_turns_between_compactions() {
        let config = Config {
            compaction: CompactionRuntimeConfig {
                min_turns_between_compactions: 0,
                ..CompactionRuntimeConfig::default()
            },
            ..Config::default()
        };
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("min_turns_between_compactions=0 should be invalid");
        assert!(
            err.to_string()
                .contains("compaction.min_turns_between_compactions")
        );
    }

    #[test]
    fn test_validate_rejects_zero_history_retained_rewrites() {
        let config = Config {
            compaction: CompactionRuntimeConfig {
                history_retained_rewrites: 0,
                ..CompactionRuntimeConfig::default()
            },
            ..Config::default()
        };
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("history_retained_rewrites=0 should be invalid");
        assert!(
            err.to_string()
                .contains("compaction.history_retained_rewrites")
        );
    }

    #[test]
    fn history_retained_rewrites_round_trips_and_defaults_stay_unserialized() {
        let default_json = serde_json::to_value(CompactionRuntimeConfig::default()).unwrap();
        assert!(
            default_json.get("history_retained_rewrites").is_none(),
            "the default bound keeps existing config bytes unchanged"
        );
        let custom = CompactionRuntimeConfig {
            history_retained_rewrites: 9,
            ..CompactionRuntimeConfig::default()
        };
        let json = serde_json::to_value(&custom).unwrap();
        assert_eq!(json["history_retained_rewrites"], 9);
        let decoded: CompactionRuntimeConfig = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, custom);
        let core: crate::CompactionConfig = decoded.into();
        assert_eq!(core.transcript_history_retention().retained_rewrites(), 9);
        let absent: CompactionRuntimeConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(
            absent.history_retained_rewrites,
            crate::TranscriptHistoryRetention::DEFAULT_RETAINED_REWRITES
        );
    }

    // Plan §6.9 deleted the ProviderConfig enum and the
    // `test_provider_config_serialization` test that exercised its
    // serde discriminator. Realm-based credential configs are round-
    // tripped by tests in crates/meerkat-contracts/tests/auth_binding_wire.rs.

    #[test]
    fn test_budget_config_serialization() {
        let budget = BudgetConfig {
            max_tokens: Some(100_000),
            max_duration: Some(Duration::from_mins(5)),
            max_tool_calls: Some(50),
        };

        let json = serde_json::to_string(&budget).unwrap();
        let parsed: BudgetConfig = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.max_tokens, Some(100_000));
        assert_eq!(parsed.max_duration, Some(Duration::from_mins(5)));
        assert_eq!(parsed.max_tool_calls, Some(50));
    }

    #[test]
    fn test_self_hosted_transport_accepts_openai_compatible_alias() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.ollama]
transport = "openai_compatible"
base_url = "http://127.0.0.1:11434"
api_style = "chat_completions"
"#,
            )
            .expect("alias should parse");

        assert_eq!(
            config
                .self_hosted
                .servers
                .get("ollama")
                .expect("server should exist")
                .transport,
            SelfHostedTransport::OpenAiCompatible
        );
    }

    #[test]
    fn test_self_hosted_server_config_defaults_to_chat_completions() {
        assert_eq!(
            SelfHostedServerConfig::default().api_style,
            SelfHostedApiStyle::ChatCompletions
        );
    }

    #[test]
    fn test_retry_config_to_policy() {
        let config = RetryConfig::default();
        let policy: RetryPolicy = config.into();

        assert_eq!(policy.max_retries, 3);
        assert_eq!(policy.initial_delay, Duration::from_millis(500));
    }

    /// Regression test: Config::load() should succeed when .rkat/ directory exists
    /// but config.toml is missing. This is a common first-run state where .rkat/
    /// is created for session storage.
    #[tokio::test]
    async fn test_regression_load_succeeds_without_config_toml() {
        use tempfile::TempDir;

        // Create temp dir with .rkat/ but NO config.toml
        let temp_dir = TempDir::new().unwrap();
        let rkat_dir = temp_dir.path().join(".rkat");
        std::fs::create_dir(&rkat_dir).unwrap();

        // Verify .rkat exists but config.toml doesn't
        assert!(rkat_dir.exists());
        assert!(!rkat_dir.join("config.toml").exists());

        // Verify load succeeds without consulting process-global HOME/cwd.
        let result =
            Config::load_from_with_env(temp_dir.path(), Some(temp_dir.path()), |_| None).await;

        assert!(
            result.is_ok(),
            "Config::load() should succeed when .rkat/ exists without config.toml: {:?}",
            result.err()
        );
    }

    #[test]
    fn test_validate_rejects_zero_max_tokens() {
        let config = Config {
            max_tokens: Some(0),
            ..Config::default()
        };
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("max_tokens=0 should be invalid");
        assert!(
            err.to_string()
                .contains("max_tokens must be greater than 0")
        );
    }

    #[test]
    fn test_validate_rejects_zero_limits_max_sessions() {
        let mut config = Config::default();
        config.limits.max_sessions = Some(0);
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("limits.max_sessions=0 should be invalid");
        assert!(err.to_string().contains("limits.max_sessions"));
    }

    #[test]
    fn test_validate_rejects_zero_agent_max_tokens_per_turn() {
        let mut config = Config::default();
        config.agent.max_tokens_per_turn = Some(0);
        let err = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("agent.max_tokens_per_turn=0 should be invalid");
        assert!(err.to_string().contains("agent.max_tokens_per_turn"));
    }

    // Plan §6.9 deleted the `config.provider = ProviderConfig::X` block
    // and the matching validate-time conflict checks against
    // `providers.{base_urls,api_keys}`. Those tests went with it.

    #[test]
    fn test_provider_parse_strict() {
        assert_eq!(
            Provider::parse_strict("anthropic"),
            Some(Provider::Anthropic)
        );
        assert_eq!(Provider::parse_strict("openai"), Some(Provider::OpenAI));
        assert_eq!(Provider::parse_strict("gemini"), Some(Provider::Gemini));
        assert_eq!(Provider::parse_strict("other"), None);
        assert_eq!(Provider::parse_strict("claude"), None);
        assert_eq!(Provider::parse_strict(""), None);
    }

    // === CommsAuthMode tests ===

    #[test]
    fn test_comms_auth_mode_default_is_open() {
        assert_eq!(CommsAuthMode::default(), CommsAuthMode::Open);
    }

    #[test]
    fn test_comms_auth_mode_serde_roundtrip() {
        // Open serializes as "none"
        let json = serde_json::to_string(&CommsAuthMode::Open).unwrap();
        assert_eq!(json, r#""none""#);
        let parsed: CommsAuthMode = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, CommsAuthMode::Open);

        // Ed25519 serializes as "ed25519"
        let json = serde_json::to_string(&CommsAuthMode::Ed25519).unwrap();
        assert_eq!(json, r#""ed25519""#);
        let parsed: CommsAuthMode = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, CommsAuthMode::Ed25519);
    }

    #[test]
    fn test_comms_auth_mode_toml_roundtrip() {
        let config = CommsRuntimeConfig::default();
        let toml_str = toml::to_string(&config).unwrap();
        let parsed: CommsRuntimeConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed.auth, CommsAuthMode::Open);
        assert!(parsed.require_peer_auth);

        // Explicit ed25519
        let toml_str = r#"
mode = "inproc"
auth = "ed25519"
"#;
        let parsed: CommsRuntimeConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(parsed.auth, CommsAuthMode::Ed25519);
        assert!(parsed.require_peer_auth);
    }

    #[test]
    fn test_comms_runtime_config_default_has_open_auth() {
        let config = CommsRuntimeConfig::default();
        assert_eq!(config.auth, CommsAuthMode::Open);
        assert!(config.require_peer_auth);
    }

    // === PlainEventSource tests ===

    #[test]
    fn test_plain_event_source_serde_roundtrip() {
        let cases = [
            (PlainEventSource::Tcp, r#""tcp""#),
            (PlainEventSource::Uds, r#""uds""#),
            (PlainEventSource::Stdin, r#""stdin""#),
            (PlainEventSource::Webhook, r#""webhook""#),
            (PlainEventSource::Rpc, r#""rpc""#),
        ];
        for (variant, expected_json) in cases {
            let json = serde_json::to_string(&variant).unwrap();
            assert_eq!(json, expected_json, "serialize {variant:?}");
            let parsed: PlainEventSource = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, variant, "deserialize {variant:?}");
        }
    }

    #[test]
    fn test_plain_event_source_display() {
        assert_eq!(PlainEventSource::Tcp.to_string(), "tcp");
        assert_eq!(PlainEventSource::Uds.to_string(), "uds");
        assert_eq!(PlainEventSource::Stdin.to_string(), "stdin");
        assert_eq!(PlainEventSource::Webhook.to_string(), "webhook");
        assert_eq!(PlainEventSource::Rpc.to_string(), "rpc");
    }

    // === Regression: event_address in CommsRuntimeConfig ===

    #[test]
    fn test_comms_config_event_address_toml_roundtrip() {
        let toml_str = r#"
mode = "tcp"
address = "127.0.0.1:4200"
advertise_address = "tcp://203.0.113.10:4200"
auth = "none"
require_peer_auth = false
event_address = "127.0.0.1:4201"
"#;
        let parsed: CommsRuntimeConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(parsed.event_address.as_deref(), Some("127.0.0.1:4201"));
        assert_eq!(
            parsed.advertise_address.as_deref(),
            Some("tcp://203.0.113.10:4200")
        );
        assert_eq!(parsed.auth, CommsAuthMode::Open);
        assert!(!parsed.require_peer_auth);
    }

    #[test]
    fn test_comms_config_event_address_defaults_none() {
        let config = CommsRuntimeConfig::default();
        assert!(config.event_address.is_none());
    }

    // ── CallTimeoutOverride tests ──

    #[test]
    fn call_timeout_override_default_is_inherit() {
        assert_eq!(CallTimeoutOverride::default(), CallTimeoutOverride::Inherit);
        assert!(CallTimeoutOverride::default().is_inherit());
    }

    #[test]
    fn call_timeout_override_disabled_is_not_inherit() {
        assert!(!CallTimeoutOverride::Disabled.is_inherit());
    }

    #[test]
    fn call_timeout_override_value_is_not_inherit() {
        assert!(!CallTimeoutOverride::Value(Duration::from_secs(45)).is_inherit());
    }

    #[test]
    fn call_timeout_override_toml_deserialize_disabled() {
        let toml_str = r#"call_timeout = "disabled""#;
        #[derive(Deserialize)]
        struct Wrapper {
            call_timeout: CallTimeoutOverride,
        }
        let w: Wrapper = toml::from_str(toml_str).unwrap();
        assert_eq!(w.call_timeout, CallTimeoutOverride::Disabled);
    }

    #[test]
    fn call_timeout_override_toml_deserialize_duration() {
        let toml_str = r#"call_timeout = "45s""#;
        #[derive(Deserialize)]
        struct Wrapper {
            call_timeout: CallTimeoutOverride,
        }
        let w: Wrapper = toml::from_str(toml_str).unwrap();
        assert_eq!(
            w.call_timeout,
            CallTimeoutOverride::Value(Duration::from_secs(45))
        );
    }

    #[test]
    fn call_timeout_override_toml_deserialize_complex_duration() {
        let toml_str = r#"call_timeout = "2m 30s""#;
        #[derive(Deserialize)]
        struct Wrapper {
            call_timeout: CallTimeoutOverride,
        }
        let w: Wrapper = toml::from_str(toml_str).unwrap();
        assert_eq!(
            w.call_timeout,
            CallTimeoutOverride::Value(Duration::from_secs(150))
        );
    }

    // ── SystemPromptOverride tests ──

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct SystemPromptWrapper {
        #[serde(default, skip_serializing_if = "SystemPromptOverride::is_inherit")]
        system_prompt: SystemPromptOverride,
    }

    #[test]
    fn system_prompt_override_default_is_inherit() {
        assert_eq!(
            SystemPromptOverride::default(),
            SystemPromptOverride::Inherit
        );
        assert!(SystemPromptOverride::default().is_inherit());
        assert!(!SystemPromptOverride::default().is_explicit());
        assert!(SystemPromptOverride::Set("p".to_string()).is_explicit());
        assert!(SystemPromptOverride::Disable.is_explicit());
        assert_eq!(
            SystemPromptOverride::Set("p".to_string()).as_set_prompt(),
            Some("p")
        );
        assert_eq!(SystemPromptOverride::Disable.as_set_prompt(), None);
    }

    #[test]
    fn system_prompt_override_absent_field_parses_as_inherit() {
        // Lossless with the retired `Option<String>` shape: an omitted field
        // (old `None`) is `Inherit`.
        let w: SystemPromptWrapper = serde_json::from_str("{}").unwrap();
        assert_eq!(w.system_prompt, SystemPromptOverride::Inherit);
    }

    #[test]
    fn system_prompt_override_null_parses_as_inherit() {
        let w: SystemPromptWrapper = serde_json::from_str(r#"{"system_prompt": null}"#).unwrap();
        assert_eq!(w.system_prompt, SystemPromptOverride::Inherit);
    }

    #[test]
    fn system_prompt_override_string_round_trips_as_set() {
        // Lossless with the retired `Some(prompt)` shape.
        let w: SystemPromptWrapper =
            serde_json::from_str(r#"{"system_prompt": "You are helpful."}"#).unwrap();
        assert_eq!(
            w.system_prompt,
            SystemPromptOverride::Set("You are helpful.".to_string())
        );
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(json, r#"{"system_prompt":"You are helpful."}"#);
        let back: SystemPromptWrapper = serde_json::from_str(&json).unwrap();
        assert_eq!(back, w);
    }

    #[test]
    fn system_prompt_override_disable_round_trips() {
        // The suppression fact survives serialize → deserialize: no lossy
        // Disable→Inherit collapse at any persist/wire boundary.
        let w = SystemPromptWrapper {
            system_prompt: SystemPromptOverride::Disable,
        };
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(json, r#"{"system_prompt":{"action":"disable"}}"#);
        let back: SystemPromptWrapper = serde_json::from_str(&json).unwrap();
        assert_eq!(back.system_prompt, SystemPromptOverride::Disable);
    }

    #[test]
    fn system_prompt_override_inherit_is_omitted_when_serialized() {
        let w = SystemPromptWrapper {
            system_prompt: SystemPromptOverride::Inherit,
        };
        assert_eq!(serde_json::to_string(&w).unwrap(), "{}");
    }

    #[test]
    fn system_prompt_override_unknown_action_rejected() {
        let err = serde_json::from_str::<SystemPromptWrapper>(
            r#"{"system_prompt": {"action": "clear"}}"#,
        )
        .expect_err("unknown action must be rejected");
        assert!(
            err.to_string()
                .contains("unknown system_prompt override action")
        );
    }

    #[test]
    fn system_prompt_override_unknown_key_rejected() {
        serde_json::from_str::<SystemPromptWrapper>(r#"{"system_prompt": {"disable": true}}"#)
            .expect_err("object form must carry exactly the action key");
    }

    #[test]
    fn system_prompt_override_non_string_rejected() {
        serde_json::from_str::<SystemPromptWrapper>(r#"{"system_prompt": 42}"#)
            .expect_err("numeric system_prompt must be rejected");
    }

    #[test]
    fn retry_config_default_has_inherit_call_timeout() {
        let config = RetryConfig::default();
        assert_eq!(config.call_timeout_override, CallTimeoutOverride::Inherit);
    }

    #[test]
    fn retry_config_from_toml_with_call_timeout_value() {
        let toml_str = r#"
[retry]
max_retries = 5
call_timeout = "60s"
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.retry.max_retries, 5);
        assert_eq!(
            config.retry.call_timeout_override,
            CallTimeoutOverride::Value(Duration::from_mins(1))
        );
    }

    #[test]
    fn retry_config_from_toml_with_call_timeout_disabled() {
        let toml_str = r#"
[retry]
call_timeout = "disabled"
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(
            config.retry.call_timeout_override,
            CallTimeoutOverride::Disabled
        );
    }

    #[test]
    fn retry_config_from_toml_omitted_is_inherit() {
        let toml_str = r"
[retry]
max_retries = 2
";
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(
            config.retry.call_timeout_override,
            CallTimeoutOverride::Inherit
        );
    }

    #[test]
    fn retry_policy_from_config_with_value_override() {
        let config = RetryConfig {
            call_timeout_override: CallTimeoutOverride::Value(Duration::from_secs(90)),
            ..RetryConfig::default()
        };
        let policy: crate::retry::RetryPolicy = config.into();
        assert_eq!(policy.call_timeout, Some(Duration::from_secs(90)));
    }

    #[test]
    fn retry_policy_from_config_with_disabled_override() {
        let config = RetryConfig {
            call_timeout_override: CallTimeoutOverride::Disabled,
            ..RetryConfig::default()
        };
        let policy: crate::retry::RetryPolicy = config.into();
        // Disabled collapses to None — the agent loop treats None as "no timeout"
        assert_eq!(policy.call_timeout, None);
    }

    #[test]
    fn retry_policy_from_config_with_inherit_override() {
        let config = RetryConfig {
            call_timeout_override: CallTimeoutOverride::Inherit,
            ..RetryConfig::default()
        };
        let policy: crate::retry::RetryPolicy = config.into();
        assert_eq!(policy.call_timeout, None);
    }

    #[test]
    fn retry_policy_from_config_stream_inactivity_inherit_defaults_on() {
        let config = RetryConfig::default();
        let policy: crate::retry::RetryPolicy = config.into();
        assert_eq!(
            policy.stream_inactivity_timeout,
            Some(crate::retry::DEFAULT_STREAM_INACTIVITY_TIMEOUT)
        );
    }

    #[test]
    fn retry_policy_from_config_stream_inactivity_disabled() {
        let config = RetryConfig {
            stream_inactivity_timeout_override: CallTimeoutOverride::Disabled,
            ..RetryConfig::default()
        };
        let policy: crate::retry::RetryPolicy = config.into();
        assert_eq!(policy.stream_inactivity_timeout, None);
    }

    #[test]
    fn retry_config_parses_stream_inactivity_timeout_from_toml() {
        let toml_str = r#"
[retry]
stream_inactivity_timeout = "2m"
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(
            config.retry.stream_inactivity_timeout_override,
            CallTimeoutOverride::Value(Duration::from_mins(2))
        );

        let toml_str = r#"
[retry]
stream_inactivity_timeout = "disabled"
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(
            config.retry.stream_inactivity_timeout_override,
            CallTimeoutOverride::Disabled
        );
    }

    /// A zero stream-inactivity window would stall every model call at once,
    /// so config validation refuses it. `"disabled"` turns the watchdog off,
    /// and a short window (even one under the per-model minimum) still loads.
    #[test]
    fn test_validate_rejects_zero_stream_inactivity_timeout() {
        for zero in ["0s", "0ms"] {
            let config: Config = toml::from_str(&format!(
                "[retry]\nstream_inactivity_timeout = \"{zero}\"\n"
            ))
            .expect("a zero duration parses");
            assert_eq!(
                config.retry.stream_inactivity_timeout_override,
                CallTimeoutOverride::Value(Duration::ZERO)
            );
            let err = config
                .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
                .expect_err("a zero stream_inactivity_timeout should be invalid");
            assert!(
                matches!(
                    &err,
                    ConfigError::Validation(message)
                        if message.contains("retry.stream_inactivity_timeout")
                ),
                "unexpected validation error: {err}"
            );
        }
        for accepted in ["1s", "30s", "disabled"] {
            let config: Config = toml::from_str(&format!(
                "[retry]\nstream_inactivity_timeout = \"{accepted}\"\n"
            ))
            .expect("the window parses");
            let result = config.validate(*crate::model_profile::test_catalog::TEST_CATALOG);
            assert!(
                result.is_ok(),
                "stream_inactivity_timeout = {accepted:?} must still load: {result:?}"
            );
        }
    }

    #[test]
    fn config_merge_preserves_call_timeout_override() {
        let toml_base = r"
[retry]
max_retries = 2
";
        let toml_overlay = r#"
[retry]
call_timeout = "30s"
"#;
        let mut config: Config = toml::from_str(toml_base).unwrap();
        let overlay: Config = toml::from_str(toml_overlay).unwrap();
        let overlay_parsed: toml::Value = toml::from_str(toml_overlay).unwrap();
        config.merge_retry_from_toml_presence(&overlay_parsed, &overlay.retry);
        assert_eq!(config.retry.max_retries, 2); // Not overridden
        assert_eq!(
            config.retry.call_timeout_override,
            CallTimeoutOverride::Value(Duration::from_secs(30))
        );
    }

    /// A layered `[retry] stream_inactivity_timeout` must survive the file
    /// merge path (`merge_toml_str`), not just direct deserialization, and
    /// resolve into the effective `RetryPolicy`.
    #[test]
    fn config_merge_toml_str_applies_stream_inactivity_timeout() {
        let mut config = Config::default();
        config
            .merge_toml_str("[retry]\nstream_inactivity_timeout = \"disabled\"\n")
            .unwrap();
        assert_eq!(
            config.retry.stream_inactivity_timeout_override,
            CallTimeoutOverride::Disabled
        );
        let policy: crate::retry::RetryPolicy = config.retry.into();
        assert_eq!(policy.stream_inactivity_timeout, None);
    }

    #[test]
    fn config_merge_preserves_stream_inactivity_timeout_override() {
        let toml_base = r"
[retry]
max_retries = 2
";
        let toml_overlay = r#"
[retry]
stream_inactivity_timeout = "2m"
"#;
        let mut config: Config = toml::from_str(toml_base).unwrap();
        let overlay: Config = toml::from_str(toml_overlay).unwrap();
        let overlay_parsed: toml::Value = toml::from_str(toml_overlay).unwrap();
        config.merge_retry_from_toml_presence(&overlay_parsed, &overlay.retry);
        assert_eq!(config.retry.max_retries, 2); // Not overridden
        assert_eq!(
            config.retry.stream_inactivity_timeout_override,
            CallTimeoutOverride::Value(Duration::from_mins(2))
        );
    }

    /// Pins the whole class of forgotten-field retry merges: every
    /// `RetryConfig` field is set to a non-default value with no
    /// `..Default::default()`, so adding a field forces this constructor to
    /// name it, and a merge seam that drops the field fails the round-trip
    /// equality below.
    #[test]
    fn retry_config_full_overlay_survives_merge_toml_str() {
        let overlay = RetryConfig {
            max_retries: 9,
            initial_delay: Duration::from_millis(123),
            max_delay: Duration::from_secs(77),
            multiplier: 3.5,
            call_timeout_override: CallTimeoutOverride::Value(Duration::from_secs(31)),
            stream_inactivity_timeout_override: CallTimeoutOverride::Value(Duration::from_secs(41)),
        };
        let overlay_toml = format!(
            "[retry]\n{}",
            toml::to_string(&overlay).expect("retry config serializes")
        );
        let mut merged = Config::default();
        merged.merge_toml_str(&overlay_toml).unwrap();
        assert_eq!(merged.retry, overlay);
    }

    // ---- Provider tools config tests ----

    #[test]
    fn test_provider_tools_defaults_all_enabled() {
        let config = Config::default();
        assert!(config.provider_tools.anthropic.web_search);
        assert!(config.provider_tools.openai.web_search);
        assert!(config.provider_tools.gemini.google_search);
    }

    #[test]
    fn test_provider_tools_roundtrip_toml() {
        let config = Config::default();
        let toml_str = toml::to_string(&config.provider_tools).unwrap();
        let parsed: ProviderToolsConfig = toml::from_str(&toml_str).unwrap();
        assert_eq!(parsed, config.provider_tools);
    }

    /// The allowance for agents' schedules that create a session is off
    /// unless a `[tools]` table sets it, and is written only when on, so a
    /// document of a host that never set it is the document an earlier
    /// build wrote. A later layer that does not name it keeps it; one that
    /// names it wins. A `[tools]` table with a key the build does not know
    /// still loads, which is how an earlier build reads a document that
    /// carries this key.
    #[test]
    fn the_allowance_for_schedules_that_create_sessions_is_written_only_when_on() {
        const KEY: &str = "agent_schedules_may_create_sessions";
        let off = Config::default();
        assert!(!off.tools.agent_schedules_may_create_sessions);
        let written = toml::to_string(&off.tools).unwrap();
        assert!(!written.contains(KEY), "off is not written: {written}");
        let whole = toml::to_string(&off).unwrap();
        assert!(!whole.contains(KEY), "off is not written: {whole}");

        let on: Config = toml::from_str(&format!("[tools]\n{KEY} = true\n")).unwrap();
        assert!(on.tools.agent_schedules_may_create_sessions);
        let written = toml::to_string(&on.tools).unwrap();
        assert!(written.contains(&format!("{KEY} = true")), "{written}");
        let read_back: ToolsConfig = toml::from_str(&written).unwrap();
        assert!(read_back.agent_schedules_may_create_sessions);

        let mut layered = Config::default();
        layered
            .merge_toml_str(&format!("[tools]\n{KEY} = true\n"))
            .unwrap();
        assert!(layered.tools.agent_schedules_may_create_sessions);
        layered
            .merge_toml_str("[tools]\nschedule_enabled = true\n")
            .unwrap();
        assert!(
            layered.tools.agent_schedules_may_create_sessions,
            "a layer that does not name it keeps it"
        );
        layered
            .merge_toml_str(&format!("[tools]\n{KEY} = false\n"))
            .unwrap();
        assert!(
            !layered.tools.agent_schedules_may_create_sessions,
            "a layer that names it wins"
        );

        let later: Config =
            toml::from_str("[tools]\na_key_of_a_later_build = true\nschedule_enabled = true\n")
                .unwrap();
        assert!(later.tools.schedule_enabled);
        assert!(!later.tools.agent_schedules_may_create_sessions);
        let mut merged = Config::default();
        merged
            .merge_toml_str("[tools]\na_key_of_a_later_build = true\n")
            .unwrap();
        assert!(!merged.tools.agent_schedules_may_create_sessions);
    }

    #[test]
    fn test_model_fallback_defaults_disabled_without_chain() {
        let config = Config::default();
        assert!(!config.model_fallback.is_enabled());
        assert!(config.model_fallback.chain.is_empty());
    }

    #[test]
    fn test_model_fallback_chain_parses_typed_targets() {
        let config: Config = toml::from_str(
            r#"
[model_fallback]
enabled = true

[[model_fallback.chain]]
model = "backup-openai"
provider = "openai"

[[model_fallback.chain]]
model = "backup-anthropic"
provider = "anthropic"
"#,
        )
        .unwrap();

        assert!(config.model_fallback.is_enabled());
        assert_eq!(config.model_fallback.chain.len(), 2);
        assert_eq!(config.model_fallback.chain[0].model, "backup-openai");
        assert_eq!(
            config.model_fallback.chain[0].provider,
            Some(crate::Provider::OpenAI)
        );
        assert_eq!(
            config.model_fallback.chain[1].provider,
            Some(crate::Provider::Anthropic)
        );
    }

    #[test]
    fn test_model_fallback_explicit_false_overrides_enabled_layer() {
        let mut config: Config = toml::from_str(
            r#"
[model_fallback]
enabled = true

[[model_fallback.chain]]
model = "backup-openai"
provider = "openai"
"#,
        )
        .unwrap();
        let reset: Config = toml::from_str(
            r"
[model_fallback]
enabled = false
",
        )
        .unwrap();

        config.merge(reset);

        assert_eq!(config.model_fallback.enabled, Some(false));
        assert!(config.model_fallback.chain.is_empty());
        config.model_fallback.validate().unwrap();
    }

    #[test]
    fn test_model_fallback_validation_and_strict_policy() {
        let enabled: ModelFallbackConfig = toml::from_str("enabled = true").unwrap();
        assert!(enabled.validate().is_err());
        let disabled: ModelFallbackConfig = toml::from_str("enabled = false").unwrap();
        disabled.validate().unwrap();
        // The typed schema stays strict: this is what every WRITE parses.
        // Persisted-document LOADS accept `use_catalog_default_chain` as an
        // ignored legacy key (see
        // `test_legacy_use_catalog_default_chain_loads_ignored_with_typed_warning`).
        for invalid in [
            "scope = 'turn'",
            "use_catalog_default_chain = true",
            "[policy]\nunknown = true",
            "[policy]\ntriggers = ['typo']",
        ] {
            assert!(
                toml::from_str::<ModelFallbackConfig>(invalid).is_err(),
                "{invalid}"
            );
        }
        for invalid in [
            "[policy]\nmin_context_headroom = nan",
            "[policy]\nmin_context_headroom = -0.1",
            "[policy]\nmin_context_headroom = 1.0",
            "[policy]\ntrigger_after_attempts = 0",
        ] {
            assert!(
                toml::from_str::<ModelFallbackConfig>(invalid)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }

    /// The config template shipped through 0.8.36 wrote `[model_fallback]
    /// enabled = true` with no chain (then: "use the catalog default chain").
    /// 0.8.37 removed the catalog chain, so a persisted document with that
    /// shape must still LOAD, as NO fallback policy (the absent table), with
    /// one typed warning: never an unreviewed backup model, and never an
    /// explicit override of an inherited policy (in 0.8.36 this table equalled
    /// the default and was a no-op under inheritance).
    #[test]
    fn test_legacy_model_fallback_default_loads_as_no_policy_with_typed_warning() {
        let (config, warnings) =
            Config::from_persisted_toml("[model_fallback]\nenabled = true\n").unwrap();

        assert_eq!(
            config.model_fallback,
            ModelFallbackConfig::default(),
            "the legacy table loads as no fallback policy"
        );
        assert_eq!(config.model_fallback.enabled, None);
        assert!(!config.model_fallback.is_enabled());
        assert_eq!(warnings, vec![ConfigWarning::LegacyModelFallbackDefault]);
        config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("a normalized legacy document validates");

        let rendered = ConfigWarning::LegacyModelFallbackDefault.to_string();
        for needle in [
            "model_fallback.enabled = true",
            "0.8.37",
            "ignored",
            "inherits",
            "off if there is none",
            "delete the [model_fallback] table",
            "[[model_fallback.chain]]",
        ] {
            assert!(rendered.contains(needle), "{needle} missing: {rendered}");
        }
        assert!(
            !rendered.contains("enabled = false"),
            "an explicit `enabled = false` would block inheritance; not advised: {rendered}"
        );
    }

    /// 0.8.36 and earlier documented `use_catalog_default_chain` under
    /// `[model_fallback]`. The catalog chain is gone, so a persisted document
    /// carrying the key must still LOAD: the key is ignored (never an
    /// unreviewed backup model), reported as a typed warning, and never
    /// serialized back. Fallback then follows the ordinary enabled rules.
    #[test]
    fn test_legacy_use_catalog_default_chain_loads_ignored_with_typed_warning() {
        let with_chain = "[model_fallback]\nenabled = true\nuse_catalog_default_chain = true\n\n[[model_fallback.chain]]\nmodel = \"backup-openai\"\nprovider = \"openai\"\n";
        // (document, `enabled` after load, chain length, also the legacy
        // enabled-without-chain default). Without an explicit chain every
        // legacy shape loads as NO policy (`None`), which inherits.
        for (text, enabled, chain_len, legacy_default) in [
            (
                "[model_fallback]\nuse_catalog_default_chain = true\n",
                None,
                0,
                false,
            ),
            (
                "[model_fallback]\nuse_catalog_default_chain = false\n",
                None,
                0,
                false,
            ),
            (
                "[model_fallback]\nenabled = true\nuse_catalog_default_chain = true\n",
                None,
                0,
                false,
            ),
            // `true` replaced the whole table in 0.8.36, so sibling values
            // (an explicit chain or `enabled = false`) never took effect.
            (with_chain, None, 0, false),
            (
                "[model_fallback]\nenabled = false\nuse_catalog_default_chain = true\n",
                None,
                0,
                false,
            ),
            // `false` never reset the table, so an explicit sibling stands.
            (
                "[model_fallback]\nenabled = false\nuse_catalog_default_chain = false\n",
                Some(false),
                0,
                false,
            ),
        ] {
            let (config, warnings) =
                Config::from_persisted_toml(text).expect("a persisted legacy key must load");
            assert_eq!(config.model_fallback.enabled, enabled, "{text}");
            if enabled.is_none() {
                assert_eq!(
                    config.model_fallback,
                    ModelFallbackConfig::default(),
                    "{text}: a legacy table without a chain is the absent table"
                );
            }
            assert_eq!(config.model_fallback.chain.len(), chain_len, "{text}");
            assert_eq!(
                warnings.first(),
                Some(&ConfigWarning::LegacyModelFallbackCatalogChain),
                "{text}: the legacy key is reported"
            );
            assert_eq!(
                warnings.contains(&ConfigWarning::LegacyModelFallbackDefault),
                legacy_default,
                "{text}: {warnings:?}"
            );
            config
                .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
                .expect("the loaded config validates");
            let rendered = toml::to_string(&config).expect("serialize");
            assert!(
                !rendered.contains("use_catalog_default_chain"),
                "{text}: the legacy key is never serialized back: {rendered}"
            );
        }

        let rendered = ConfigWarning::LegacyModelFallbackCatalogChain.to_string();
        for needle in [
            "use_catalog_default_chain",
            "0.8.37",
            "ignored",
            "inherits",
            "off if there is none",
            "[[model_fallback.chain]]",
        ] {
            assert!(rendered.contains(needle), "{needle} missing: {rendered}");
        }
        assert!(!rendered.contains("enabled = false"), "{rendered}");
        // A wrongly typed legacy value is still a parse error.
        assert!(
            Config::from_persisted_toml("[model_fallback]\nuse_catalog_default_chain = 1\n")
                .is_err()
        );
    }

    #[test]
    fn test_persisted_model_fallback_explicit_shapes_are_unchanged() {
        let with_chain = "[model_fallback]\nenabled = true\n\n[[model_fallback.chain]]\nmodel = \"backup-openai\"\nprovider = \"openai\"\n";
        let (config, warnings) = Config::from_persisted_toml(with_chain).unwrap();
        assert!(config.model_fallback.is_enabled());
        assert_eq!(config.model_fallback.chain.len(), 1);
        assert!(warnings.is_empty());

        for (text, expected) in [
            ("[model_fallback]\nenabled = false\n", Some(false)),
            ("[agent]\n", None),
        ] {
            let (config, warnings) = Config::from_persisted_toml(text).unwrap();
            assert_eq!(config.model_fallback.enabled, expected, "{text}");
            assert!(!config.model_fallback.is_enabled(), "{text}");
            assert!(warnings.is_empty(), "{text}");
        }
    }

    /// Writes stay strict: only the persisted-document load boundary
    /// normalizes. A write that introduces the legacy shape is still refused.
    #[test]
    fn test_legacy_model_fallback_default_rejected_on_validate_without_load() {
        let config: Config = toml::from_str("[model_fallback]\nenabled = true\n").unwrap();
        let error = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("validate (the write-path check) stays strict");
        assert!(
            error
                .to_string()
                .contains("model_fallback.enabled = true requires a nonempty explicit chain"),
            "{error}"
        );
    }

    #[test]
    fn test_merge_toml_str_normalizes_legacy_model_fallback_default() {
        let mut config = Config::default();
        config
            .merge_toml_str("[model_fallback]\nenabled = true\n")
            .unwrap();
        assert!(!config.model_fallback.is_enabled());
        config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("merged legacy layer validates");
    }

    /// Layered loads (SDK / Meta `merge_toml_str`): a legacy layer over a
    /// base with an explicit chain is a no-op for fallback, as in 0.8.36, and
    /// still reports the typed warning. Over no explicit policy it is off.
    #[test]
    fn test_merge_toml_str_legacy_layers_keep_inherited_explicit_chain() {
        let base = "[model_fallback]\nenabled = true\n\n[[model_fallback.chain]]\nmodel = \"backup-openai\"\n";
        for (legacy, expected) in [
            (
                "[model_fallback]\nenabled = true\n",
                vec![ConfigWarning::LegacyModelFallbackDefault],
            ),
            (
                "[model_fallback]\nuse_catalog_default_chain = true\n",
                vec![ConfigWarning::LegacyModelFallbackCatalogChain],
            ),
        ] {
            let mut config = Config::default();
            assert!(
                config
                    .merge_toml_str_with_warnings(base)
                    .unwrap()
                    .is_empty()
            );
            let warnings = config.merge_toml_str_with_warnings(legacy).unwrap();
            assert_eq!(warnings, expected, "{legacy}");
            assert!(config.model_fallback.is_enabled(), "{legacy}");
            assert_eq!(config.model_fallback.chain.len(), 1, "{legacy}");
            assert_eq!(config.model_fallback.chain[0].model, "backup-openai");

            let mut top_level = Config::default();
            let warnings = top_level.merge_toml_str_with_warnings(legacy).unwrap();
            assert_eq!(warnings, expected, "{legacy}");
            assert!(!top_level.model_fallback.is_enabled(), "{legacy}");
            assert!(top_level.model_fallback.chain.is_empty(), "{legacy}");
        }
    }

    /// A 0.8.36 child realm doc carries `[model_fallback] enabled = true` (the
    /// old bool was always serialized). In 0.8.36 that table equalled the
    /// default, so the child inherited its parent's explicit chain; it must
    /// still do so, never replacing a reviewed inherited chain with "off".
    #[test]
    fn test_compose_effective_config_legacy_child_inherits_parent_explicit_chain() {
        use crate::connection::RealmId;
        let head = RealmId::parse("child").unwrap();
        let mut parent: Config = toml::from_str(
            "[model_fallback]\nenabled = true\n\n[[model_fallback.chain]]\nmodel = \"backup-openai\"\n",
        )
        .unwrap();
        parent
            .realm
            .insert("global".to_string(), crate::RealmConfigSection::default());
        let mut child: Config = toml::from_str("[model_fallback]\nenabled = true\n").unwrap();
        child.realm.insert(
            "child".to_string(),
            crate::RealmConfigSection {
                parent: Some(RealmId::global()),
                ..Default::default()
            },
        );
        let mut docs = std::collections::BTreeMap::new();
        docs.insert(RealmId::global(), parent);
        docs.insert(head.clone(), child);

        let effective =
            compose_effective_config(&docs, &std::collections::BTreeMap::new(), &head).unwrap();
        assert!(
            effective.model_fallback.is_enabled(),
            "the legacy child table is no policy, so the parent's explicit chain is inherited"
        );
        assert_eq!(effective.model_fallback.chain.len(), 1);
        assert_eq!(effective.model_fallback.chain[0].model, "backup-openai");
        effective
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect("composed config validates");
    }

    #[test]
    fn test_provider_tools_merge_preserves_when_absent() {
        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"[agent]
model = "custom-model"
"#,
            )
            .unwrap();
        // provider_tools should be untouched
        assert!(config.provider_tools.anthropic.web_search);
        assert!(config.provider_tools.openai.web_search);
        assert!(config.provider_tools.gemini.google_search);
    }

    #[test]
    fn test_provider_tools_merge_overrides_single_provider() {
        let mut config = Config::default();
        config
            .merge_toml_str("[provider_tools.anthropic]\nweb_search = false\n")
            .unwrap();
        // Only anthropic should be disabled
        assert!(!config.provider_tools.anthropic.web_search);
        // Others unchanged
        assert!(config.provider_tools.openai.web_search);
        assert!(config.provider_tools.gemini.google_search);
    }

    // ---- AgentConfig.provider_params carrier serialization tests ----

    #[test]
    fn test_provider_tool_defaults_not_serialized() {
        use crate::lifecycle::run_primitive::{
            AnthropicProviderTag, OpaqueProviderBody, ProviderParamsCarrier, ProviderTag,
        };

        let agent_config = AgentConfig {
            provider_params: ProviderParamsCarrier {
                params: Default::default(),
                tool_defaults: Some(ProviderTag::Anthropic(AnthropicProviderTag {
                    web_search: Some(OpaqueProviderBody::from_value(&serde_json::json!({
                        "type": "web_search_20250305"
                    }))),
                    ..Default::default()
                })),
            },
            ..Default::default()
        };
        let json = serde_json::to_value(&agent_config).unwrap();
        // The carrier is transparent over `params`; build-derived tool
        // defaults never persist, and an empty params half serializes nothing.
        assert!(
            json.get("provider_params").is_none(),
            "build-derived tool defaults must not be serialized: {json}"
        );
    }

    /// K2 invariant: malformed provider params are rejected at CONFIG PARSE,
    /// not deferred to the first LLM call.
    #[test]
    fn test_malformed_provider_params_rejected_at_config_parse() {
        // Unknown key inside the typed override shape.
        let unknown_key = serde_json::json!({
            "model": "test-anthropic-default",
            "provider_params": { "not_a_known_knob": true }
        });
        assert!(
            serde_json::from_value::<AgentConfig>(unknown_key).is_err(),
            "unknown provider-params key must fail closed at config ingress"
        );

        // Wrong type for a known knob.
        let wrong_type = serde_json::json!({
            "model": "test-anthropic-default",
            "provider_params": { "temperature": "hot" }
        });
        assert!(
            serde_json::from_value::<AgentConfig>(wrong_type).is_err(),
            "mistyped provider-params knob must fail closed at config ingress"
        );

        // Well-formed typed shape parses.
        let typed = serde_json::json!({
            "model": "test-anthropic-default",
            "provider_params": {
                "temperature": 0.2,
                "provider_tag": { "provider": "anthropic", "effort": "high" }
            }
        });
        let parsed: AgentConfig =
            serde_json::from_value(typed).expect("typed provider params parse");
        assert_eq!(parsed.provider_params.params.temperature, Some(0.2));
    }

    /// A persisted document that a load rule refuses is the stored state's
    /// fault, never the caller's: it reports as an internal error, while the
    /// same rule on a caller's candidate stays a validation error.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_persisted_document_refused_on_load_is_a_stored_fault() {
        let stored = r#"
[agent]
provider_params = { provider_tag = { provider = "anthropic", cache_control = "disabled" } }
"#;
        let err = Config::from_persisted_toml(stored).expect_err("the stored document is refused");
        assert!(
            matches!(
                &err,
                ConfigError::InternalError(message)
                    if message.contains("[agent] provider_params")
            ),
            "unexpected error: {err}"
        );
        let patched = PersistedConfigDocument::patch_content(
            stored,
            serde_json::json!({ "max_tokens": 200 }),
        );
        assert!(
            matches!(patched, Err(ConfigError::InternalError(_))),
            "a patch over the refused document is a stored fault: {:?}",
            patched.as_ref().err()
        );

        let mut candidate = Config::default();
        candidate.agent.provider_params.params.temperature = Some(0.2);
        let err = candidate
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("the caller's candidate is refused");
        assert!(
            matches!(err, ConfigError::Validation(_)),
            "unexpected error: {err}"
        );
    }

    /// Realm `[agent] provider_params` has no consumer (the factory never reads
    /// it and `Config::merge` does not carry it), so a fleet-wide cache policy
    /// placed there would parse and then silently do nothing. It is refused at
    /// config ingress with a typed error naming the carrier that does work.
    #[test]
    fn realm_agent_provider_params_is_rejected_as_unwired() {
        let mut config = Config::default();
        let err = config
            .merge_toml_str(
                r#"
[agent]
provider_params = { provider_tag = { provider = "anthropic", cache_control = "disabled" } }
"#,
            )
            .expect_err("realm-level provider_params must not be silently ignored");
        // `merge_toml_str` merges a persisted layer, so the refusal is a
        // stored-document fault; the message still names the carrier.
        assert!(
            matches!(
                &err,
                ConfigError::InternalError(message)
                    if message.contains("[agent] provider_params")
                        && message.contains("provider_tag")
            ),
            "unexpected error: {err}"
        );

        // Ordinary `[agent]` keys keep merging.
        config
            .merge_toml_str("[agent]\nmodel = \"custom-model\"\n")
            .expect("ordinary agent keys merge");
        assert_eq!(config.agent.model, "custom-model");

        // A programmatically constructed realm config is refused by validate() too.
        let mut carried = Config::default();
        carried.agent.provider_params.params.temperature = Some(0.2);
        let err = carried
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("validate must refuse an unwired realm provider_params");
        assert!(
            matches!(err, ConfigError::Validation(_)),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rest_allowed_origins_default_to_none_and_round_trip() {
        let default = Config::default();
        assert!(default.rest.allowed_origins.is_empty());
        let rendered = toml::to_string(&default).expect("the default config renders");
        assert!(
            !rendered.contains("allowed_origins"),
            "a realm that lists no origin writes no key: {rendered}"
        );

        // A document written before the key existed.
        let earlier = toml::from_str::<Config>("[rest]\nhost = \"127.0.0.1\"\nport = 8080\n")
            .expect("a document without the key loads");
        assert!(earlier.rest.allowed_origins.is_empty());

        let listed = toml::from_str::<Config>(
            "[rest]\nallowed_origins = [\"https://app.example.com\", \"http://localhost:5173\"]\n",
        )
        .expect("a document that lists origins loads");
        assert_eq!(
            listed.rest.allowed_origins,
            ["https://app.example.com", "http://localhost:5173"]
        );
        let reloaded =
            toml::from_str::<Config>(&toml::to_string(&listed).expect("the config renders"))
                .expect("the rendered config loads");
        assert_eq!(reloaded.rest, listed.rest);
    }

    #[test]
    fn rest_allowed_origins_lists_origins_only() {
        let with = |entry: &str| RestServerConfig {
            allowed_origins: vec![entry.to_string()],
            ..RestServerConfig::default()
        };
        for origin in [
            "https://app.example.com",
            "https://app.example.com:8443",
            "http://localhost:5173",
            "http://127.0.0.1:3000",
            "http://[::1]:3000",
            "http://[::1]",
            "tauri://localhost",
            "HTTPS://App.Example.com",
        ] {
            let checked = with(origin).validate();
            assert!(checked.is_ok(), "`{origin}` is an origin: {checked:?}");
        }
        for entry in [
            "*",
            "null",
            "",
            "app.example.com",
            "https://",
            "https://app.example.com/",
            "https://app.example.com/console",
            "https://app.example.com?x=1",
            "https://user@app.example.com",
            "https://*.example.com",
            "https://app.example.com:",
            "https://app.example.com:https",
            "https://a:b:80",
            "http://[::1",
            "http://[::1]x",
            "https://app.example.com https://other.example.com",
            "://app.example.com",
        ] {
            let error = with(entry)
                .validate()
                .expect_err("an entry that is not one origin is refused");
            assert!(
                error.to_string().contains("rest.allowed_origins"),
                "`{entry}`: {error}"
            );
        }

        // The whole config refuses it too, so a load and a write both do.
        let mut config = Config::default();
        config.rest.allowed_origins = vec!["*".to_string()];
        let error = config
            .validate(*crate::model_profile::test_catalog::TEST_CATALOG)
            .expect_err("a config that lists a wildcard origin is refused");
        assert!(
            error.to_string().contains("rest.allowed_origins"),
            "{error}"
        );
    }

    #[test]
    fn rest_served_hosts_default_to_none_and_list_host_names_only() {
        let default = Config::default();
        assert!(default.rest.served_hosts.is_empty());
        let rendered = toml::to_string(&default).expect("the default config renders");
        assert!(
            !rendered.contains("served_hosts"),
            "a realm that lists no name writes no key: {rendered}"
        );
        let listed = toml::from_str::<Config>(
            "[rest]\nserved_hosts = [\"api.example.com\", \"rkat-rest\"]\n",
        )
        .expect("a document that lists names loads");
        assert_eq!(listed.rest.served_hosts, ["api.example.com", "rkat-rest"]);
        let reloaded =
            toml::from_str::<Config>(&toml::to_string(&listed).expect("the config renders"))
                .expect("the rendered config loads");
        assert_eq!(reloaded.rest, listed.rest);

        let with = |entry: &str| RestServerConfig {
            served_hosts: vec![entry.to_string()],
            ..RestServerConfig::default()
        };
        for name in [
            "api.example.com",
            "API.Example.com",
            "rkat-rest",
            "rest_internal",
            "10.0.0.7",
            "::1",
            "fd00::7",
        ] {
            let checked = with(name).validate();
            assert!(checked.is_ok(), "`{name}` is a host name: {checked:?}");
        }
        for entry in [
            "*",
            "*.example.com",
            "",
            "https://api.example.com",
            "api.example.com:443",
            "api.example.com/console",
            "api example.com",
            "[::1]",
            "user@api.example.com",
        ] {
            let error = with(entry)
                .validate()
                .expect_err("an entry that is not one host name is refused");
            assert!(
                error.to_string().contains("rest.served_hosts"),
                "`{entry}`: {error}"
            );
        }
    }
}
