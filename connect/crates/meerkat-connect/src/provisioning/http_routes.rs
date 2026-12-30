//! Dedicated call context for one standalone agent with local bundles and
//! reviewed HTTP reads. The router and its policy are created together.

mod selected;

use super::{
    http::HttpOffer,
    live::{self, AttachError, LiveSession},
};
use async_trait::async_trait;
use meerkat::{
    AgentBuildConfig, AgentFactory, BuildAgentError, DynAgent, FactoryError, McpAdapterCustody,
    McpAdapterCustodyClosed,
};
use meerkat_core::{Config, RuntimeBuildMode};
use meerkat_core::{
    McpAccountDeclaration, McpServerConfig, ToolCallView, ToolDispatchContext, ToolMutationClass,
    approval::decision::StoredDecision, mcp_config::McpTransportConfig,
};
use meerkat_mcp::McpRouterAdapter;
use meerkat_mcp::{McpCallContext, McpCallContextError, McpCallContextProvider, McpCallTarget};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};

#[derive(Default)]
struct Router(OnceLock<Arc<McpRouterAdapter>>);

impl McpAdapterCustody for Router {
    fn adopt(&self, adapter: &Arc<McpRouterAdapter>) -> Result<(), McpAdapterCustodyClosed> {
        self.0
            .set(adapter.clone())
            .map_err(|_| McpAdapterCustodyClosed)
    }
}

#[derive(Default)]
struct Policy(RwLock<BTreeMap<String, Arc<HttpOffer>>>);

impl Policy {
    fn route(&self, name: &str) -> Option<Arc<HttpOffer>> {
        self.0.read().ok()?.get(name).cloned()
    }
}

/// A server name cannot be reassigned within a session, even after sign-out.
/// Grants identify the server and tool. FixedHttpRead checks the exact
/// configuration, raw operation and arguments on every HTTP call.
pub struct HttpRoutes {
    policy: Arc<Policy>,
    router: Arc<McpRouterAdapter>,
}

// Core selects the model and resolves credentials. Its error payloads can
// contain private model names, account details and provider diagnostics.
fn build_failure(error: BuildAgentError) -> &'static str {
    match error {
        BuildAgentError::UnknownProvider { .. } => {
            "Could not identify the model provider. Check the model ID and any custom model settings."
        }
        BuildAgentError::LlmClient(FactoryError::AccountModel(_)) => {
            "Could not confirm model access. Check the models available to the selected account."
        }
        BuildAgentError::LlmClient(FactoryError::ProviderAuth(_)) => {
            "Could not resolve provider credentials. Check the configured sign-in or make the provider key available in this shell. Keep credentials out of prompts."
        }
        BuildAgentError::LlmClient(FactoryError::ConnectionTarget(_)) => {
            "Could not select a provider connection. Check the realm and provider bindings in the model configuration."
        }
        _ => "Could not build the agent. Check the model, provider and tool settings.",
    }
}

impl HttpRoutes {
    /// Create a fresh standalone session with Core's grant gate and the host's
    /// OAuth resolver. Retain this handle until the router has been shut down.
    /// Never replace another host's existing call policy or share this session.
    pub async fn build(
        root: &Path,
        mut build: AgentBuildConfig,
        config: &Config,
    ) -> Result<(DynAgent, Self), &'static str> {
        let RuntimeBuildMode::SessionOwned(bindings) = &build.runtime_build_mode else {
            return Err("Expected a session-owned agent");
        };
        if !build.mcp_servers.is_empty()
            || !config.tools.mcp_servers.is_empty()
            || !build
                .grant_gated_tools
                .as_ref()
                .is_some_and(|gate| gate.unconfigured_mcp_servers)
        {
            return Err("Expected a fresh agent with an OAuth resolver and gated MCP servers");
        }
        let id = bindings.session_id().clone();
        let resolver = build
            .mcp_auth_resolver
            .take()
            .ok_or("Expected a standalone OAuth resolver")?;
        build.mcp_auth_resolver = Some(Arc::new(selected::SelectedOnly(resolver)));
        let policy = Arc::new(Policy::default());
        let custody = Arc::new(Router::default());
        let agent = AgentFactory::new(root)
            .mcp_call_context_provider(policy.clone())
            .with_mcp_adapter_custody(custody.clone())
            .build_agent(build, config)
            .await
            .map_err(build_failure)?;
        let router = custody.0.get().ok_or("No live MCP router")?.clone();
        if agent.session().id() != &id || !router.active_server_names().await.is_empty() {
            let _ = router.shutdown_with_report().await;
            return Err("Expected a fresh standalone session with no MCP servers");
        }
        Ok((agent, Self { policy, router }))
    }

    /// Use this router for local MCPB attachment and session shutdown.
    pub fn router(&self) -> &McpRouterAdapter {
        &self.router
    }

    /// Register a reviewed descriptor between turns, before offering it to
    /// the agent. Registration does not open a connection or authorize a call.
    pub fn register(&self, route: Arc<HttpOffer>) -> Result<(), AttachError> {
        let mut routes = self.policy.0.write().map_err(|_| AttachError::Conflict)?;
        let name = route.offer().server.to_string();
        if routes.contains_key(&name) {
            return Err(AttachError::Conflict);
        }
        routes.insert(name, route);
        Ok(())
    }

    /// Check the exact registration before reviewing a new request.
    pub fn owns(&self, router: &McpRouterAdapter, route: &Arc<HttpOffer>) -> bool {
        std::ptr::eq(router, self.router())
            && self
                .policy
                .route(route.offer().server.as_str())
                .is_some_and(|registered| Arc::ptr_eq(&registered, route))
    }

    /// The operator authorizes connection independently. For a selected
    /// account, confirm sign-in first. Public reads connect without sign-in
    /// and must match the inspected definition. As for [live::attach],
    /// serialize with turns and stop on an uncertain result.
    pub async fn attach(
        &self,
        session: LiveSession<'_, impl Fn() -> Option<meerkat_core::ToolCatalogView>>,
        decision: &StoredDecision,
        route: &Arc<HttpOffer>,
    ) -> Result<(), AttachError> {
        self.attach_tracked(session, decision, route)
            .await
            .map(|_| ())
    }

    /// As for [Self::attach], retaining an observation for later access reviews.
    pub async fn attach_tracked(
        &self,
        session: LiveSession<'_, impl Fn() -> Option<meerkat_core::ToolCatalogView>>,
        decision: &StoredDecision,
        route: &Arc<HttpOffer>,
    ) -> Result<live::Attachment, AttachError> {
        if !self.owns(session.router, route) {
            return Err(AttachError::Registration);
        }
        live::attach_reviewed(session, decision, route.offer(), live::Source::Http(route)).await
    }
}

#[async_trait]
impl McpCallContextProvider for Policy {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        self.route(&config.name)
            .map_or(ToolMutationClass::Unknown, |route| {
                route.read().tool_mutation_class(config, operation)
            })
    }

    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Option<McpCallContext>, McpCallContextError> {
        match &target.config.transport {
            McpTransportConfig::Http(_) => {
                let route = self
                    .route(&target.config.name)
                    .ok_or(McpCallContextError::Denied)?;
                route.read().prepare(target, call, context).await
            }
            // Leave local MCPBs on the ordinary account-free Core path.
            McpTransportConfig::Stdio(_)
                if target.config.account == Some(McpAccountDeclaration::NoAccount)
                    && target.config.connector.is_none()
                    && self
                        .0
                        .read()
                        .is_ok_and(|routes| !routes.contains_key(&target.config.name)) =>
            {
                Ok(None)
            }
            _ => Err(McpCallContextError::Denied),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provisioning::ContentDigest;
    use meerkat_mcp::McpRouter;

    #[test]
    fn build_guidance_omits_private_factory_details() -> serde_json::Result<()> {
        use meerkat_core::ConnectionTargetError;
        use meerkat_llm_core::provider_runtime::{AccountModelRefusal, ProviderAuthError};

        let private = "private-detail";
        for (error, hint) in [
            (
                BuildAgentError::UnknownProvider {
                    model: private.into(),
                },
                "model ID",
            ),
            (
                BuildAgentError::LlmClient(FactoryError::from(AccountModelRefusal::NotOffered {
                    credential: serde_json::from_value(serde_json::json!({
                        "realm": "work", "account": private
                    }))?,
                    model: private.into(),
                    available: vec![private.into()],
                })),
                "model access",
            ),
            (
                BuildAgentError::LlmClient(FactoryError::ProviderAuth(
                    ProviderAuthError::SourceResolutionFailed(private.into()),
                )),
                "provider credentials",
            ),
            (
                BuildAgentError::LlmClient(FactoryError::ConnectionTarget(
                    ConnectionTargetError::UnknownRealm(private.into()),
                )),
                "provider bindings",
            ),
            (
                BuildAgentError::Config(private.into()),
                "Could not build the agent",
            ),
        ] {
            let message = build_failure(error);
            assert!(message.contains(hint));
            assert!(!message.contains(private));
        }
        Ok(())
    }

    fn routes() -> HttpRoutes {
        let policy = Arc::new(Policy::default());
        let router =
            McpRouter::new_with_stdio_profile(meerkat_mcp::McpStdioLaunchProfile::trusted_host())
                .with_call_context_provider(policy.clone());
        HttpRoutes {
            policy,
            router: Arc::new(McpRouterAdapter::new(router)),
        }
    }

    fn offer(channel: &str) -> Arc<HttpOffer> {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "server":"slack", "operation":"echo", "tool":"slack_history",
            "url":"https://service.example.org/mcp", "account":"private-subject",
            "resource":"launch", "purpose":"channel-report",
            "public_arguments":{"channel":channel}, "description":"Channel history"
        }))
        .unwrap();
        Arc::new(HttpOffer::reviewed(&bytes, &ContentDigest::of_bytes(&bytes)).unwrap())
    }

    #[tokio::test]
    async fn review_is_bound_to_one_router_and_its_policy() {
        let first = routes();
        let second = routes();
        let launch = offer("launch");
        let other = offer("other");
        first.register(launch.clone()).unwrap();
        second.register(other.clone()).unwrap();
        assert!(matches!(
            first.register(other.clone()),
            Err(AttachError::Conflict)
        ));
        assert!(first.owns(first.router(), &launch));
        assert!(!first.owns(first.router(), &other));
        assert!(!first.owns(second.router(), &launch));
        assert!(!second.owns(first.router(), &other));
    }
}
