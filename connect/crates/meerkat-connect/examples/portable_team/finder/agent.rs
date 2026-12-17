//! A finder turn has its own empty store and no route into the running team.
use meerkat::{AgentBuildConfig, AgentFactory, SystemPromptOverride};
use meerkat_core::{Config, ToolCategoryOverride, ToolDiscovery, ToolDiscoveryMode};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(90);

pub(super) async fn suggest(
    config: &Config,
    model: &str,
    web_search: bool,
    prompt: &str,
) -> Result<String, &'static str> {
    if config.governance.as_ref().is_some_and(|g| !g.is_empty())
        || !config.confinement.is_empty()
        || !config.tools.mcp_servers.is_empty()
    {
        return Err(
            "Finder requires a standalone host without governance, confinement or MCP servers",
        );
    }

    tokio::time::timeout(TIMEOUT, async {
        let mut directory = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            directory.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let root = directory
            .tempdir()
            .map_err(|_| "Could not create a temporary finder directory")?;
        let factory = AgentFactory::new(root.path())
            .project_root(root.path())
            .context_root(root.path())
            .user_config_root(root.path());

        // Keep the host's provider routes. Do not copy its hooks, prompt files,
        // tool instructions, skill sources, storage paths or fallback chain.
        let mut isolated = Config {
            models: config.models.clone(),
            self_hosted: config.self_hosted.clone(),
            realm: config.realm.clone(),
            provider_tools: config.provider_tools.clone(),
            retry: config.retry.clone(),
            ..Config::default()
        };
        isolated.skills.enabled = false;
        isolated.agent.max_turns = Some(config.agent.max_turns.unwrap_or(8).min(8));
        let mut limits = config.budget_limits();
        limits.max_tool_calls = Some(limits.max_tool_calls.unwrap_or(6).min(6));
        limits.max_tokens = Some(limits.max_tokens.unwrap_or(32_768).min(32_768));
        limits.max_turn_duration = Some(limits.max_turn_duration.unwrap_or(TIMEOUT).min(TIMEOUT));
        let build = AgentBuildConfig {
            // Use Core's call-level allow list, including for unadvertised calls.
            tool_access_policy: Some(meerkat_core::ops::ToolAccessPolicy::AllowList(
                web_search.then_some("web_search").into_iter().collect(),
            )),
            system_prompt: SystemPromptOverride::Disable,
            max_tokens: Some(config.resolved_max_tokens().min(4096)),
            budget_limits: Some(limits),
            override_builtins: ToolCategoryOverride::Disable,
            override_shell: ToolCategoryOverride::Disable,
            override_memory: ToolCategoryOverride::Disable,
            override_schedule: ToolCategoryOverride::Disable,
            override_workgraph: ToolCategoryOverride::Disable,
            override_mob: ToolCategoryOverride::Disable,
            override_comms: ToolCategoryOverride::Disable,
            override_image_generation: ToolCategoryOverride::Disable,
            override_web_search: if web_search {
                ToolCategoryOverride::Enable
            } else {
                ToolCategoryOverride::Disable
            },
            tool_discovery: ToolDiscovery::with_mode(Some(ToolDiscoveryMode::Inline)),
            ..AgentBuildConfig::new(model)
        };
        let mut agent = Box::pin(factory.build_agent(build, &isolated))
            .await
            .map_err(|_| "Could not start the finder. Check the model and provider settings.")?;

        // A provider-native search need not appear in the dispatcher. A Core
        // fallback may expose just web_search. Refuse any other composition.
        let catalog = agent
            .tool_catalog_view()
            .ok_or("Finder tool catalog unavailable")?;
        if !catalog.pending_sources.is_empty()
            || catalog.staged_changes_pending
            || catalog.entries.iter().any(|entry| {
                entry.visibility != meerkat_core::ToolCatalogVisibility::Hidden
                    && (!web_search || entry.name.as_str() != "web_search")
            })
        {
            return Err("Unexpected tools in the finder session");
        }
        Box::pin(agent.run(prompt.into()))
            .await
            .map(|reply| reply.text)
            .map_err(|_| "Finder turn failed. Check the model, provider and budget.")
    })
    .await
    .map_err(|_| "Finder timed out")?
}
