//! Private to one approved action. A prepared Core call uses the protected
//! HTTP client, which disables redirects and retries even on the same origin.
//! The member never gets this router or its operator-only tool.

use super::{Result, ToolDef, WriteError, WriteProposal};
use async_trait::async_trait;
use meerkat_auth_core::{McpAuthMode, McpServerIdentity};
use meerkat_core::{McpServerConfig, ToolCallView, ToolDispatchContext, ToolMutationClass};
use meerkat_mcp::{
    HttpEgressProfile, McpAuthResolver, McpCallContext, McpCallContextError,
    McpCallContextProvider, McpCallTarget, McpRouter, McpStdioLaunchProfile, McpSurfaceOwnership,
};
use meerkat_runtime::RuntimeExternalToolSurfaceHandle;
use std::sync::{Arc, OnceLock};

struct Policy {
    config: McpServerConfig,
    proposal: WriteProposal,
    entered: OnceLock<()>,
}

#[async_trait]
impl McpCallContextProvider for Policy {
    fn tool_mutation_class(&self, config: &McpServerConfig, operation: &str) -> ToolMutationClass {
        if config == &self.config && operation == self.proposal.destination().raw_operation.as_str()
        {
            ToolMutationClass::Mutating
        } else {
            ToolMutationClass::Unknown
        }
    }

    async fn prepare(
        &self,
        target: McpCallTarget<'_>,
        call: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> std::result::Result<Option<McpCallContext>, McpCallContextError> {
        if self.tool_mutation_class(target.config, target.raw_operation)
            != ToolMutationClass::Mutating
            || call.name != self.proposal.destination().tool
            || !toolkit_package::strict_mcpb_json(call.args.get().as_bytes())
                .is_ok_and(|args| args == self.proposal.review.arguments)
            || self.entered.set(()).is_err()
        {
            return Err(McpCallContextError::Denied);
        }
        Ok(Some(McpCallContext::new(Default::default(), ())))
    }
}

pub(super) struct Transport {
    policy: Arc<Policy>,
    router: McpRouter,
}

pub(super) fn open(
    proposal: &WriteProposal,
    resolver: Option<Arc<dyn McpAuthResolver>>,
) -> Result<Transport> {
    let destination = proposal.destination();
    if resolver.is_some() != destination.account.is_some() {
        return Err(WriteError::Inspection);
    }
    let mut config = destination.config()?;
    config.tool_names.insert(
        destination.raw_operation.to_string(),
        destination.tool.clone(),
    );
    if let Some(resolver) = &resolver {
        let mut target =
            McpServerIdentity::from_config(&config).map_err(|_| WriteError::Destination)?;
        if let Some(realm) = resolver.credential_realm() {
            target = target.in_realm(realm);
        }
        if !destination.matches_account(&resolver.selected_account(&target)) {
            return Err(WriteError::Inspection);
        }
    }
    let egress = resolver
        .as_ref()
        .and_then(|r| r.http_egress())
        .unwrap_or_else(HttpEgressProfile::trusted_host);
    let policy = Arc::new(Policy {
        config,
        proposal: proposal.clone(),
        entered: OnceLock::new(),
    });
    let router = McpRouter::new_with_surface_handle_and_stdio_profile(
        Arc::new(RuntimeExternalToolSurfaceHandle::ephemeral()),
        McpStdioLaunchProfile::trusted_host(),
    )
    .with_surface_ownership(McpSurfaceOwnership::Owned)
    .with_mcp_auth(McpAuthMode::Stored, resolver)
    .with_http_egress_profile(egress)
    .with_call_context_provider(policy.clone());
    Ok(Transport { policy, router })
}

impl Transport {
    pub(super) async fn connect(&mut self) -> Result<()> {
        self.router
            .add_server(self.policy.config.clone())
            .await
            .map_err(|_| WriteError::Inspection)
    }

    pub(super) fn tools(&self) -> &[Arc<ToolDef>] {
        self.router.list_tools()
    }

    pub(super) async fn call_acknowledged(&self) -> bool {
        let proposal = &self.policy.proposal;
        self.router
            .call_tool(&proposal.destination().tool, &proposal.review.arguments)
            .await
            .is_ok()
    }

    pub(super) async fn close(self) {
        self.router.shutdown().await;
    }
}
