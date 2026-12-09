use super::*;
use meerkat_core::SessionId;
use meerkat_core::agent::{
    BindOutcome, DispatcherCapabilities, OpsLifecycleBindError, ToolDispatchContext,
};
use meerkat_core::ops::AsyncOpRef;
use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
use meerkat_core::service::MobToolAuthorityContext;
use meerkat_core::types::{ToolProvenance, ToolSourceKind};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// NameFilteredDispatcher
// ---------------------------------------------------------------------------

use meerkat_core::DynamicToolComposite;

pub(crate) fn mob_error_to_tool_error(tool_name: &str, error: MobError) -> ToolError {
    let message = format!("tool '{tool_name}' failed: {error}");
    match error.structured_data() {
        Some(data) => ToolError::execution_failed_with_data(message, data),
        None => ToolError::execution_failed(message),
    }
}

pub(crate) fn mob_spawn_many_failure_entry(
    error: &MobSpawnManyFailure,
) -> meerkat_contracts::MobSpawnManyResultEntry {
    meerkat_contracts::MobSpawnManyResultEntry::failed_with_error_details(
        error.cause(),
        error.to_string(),
        error.error().wire_error_code(),
        error.error().structured_data(),
    )
}

// ---------------------------------------------------------------------------
// NameFilteredDispatcher
// ---------------------------------------------------------------------------

/// Wraps an inner dispatcher and hides tools whose names collide with
/// profile-declared tools. Profile tools always win on name collision.
pub(crate) struct NameFilteredDispatcher {
    inner: Arc<dyn AgentToolDispatcher>,
    excluded: HashSet<String>,
}

impl NameFilteredDispatcher {
    pub(crate) fn new(inner: Arc<dyn AgentToolDispatcher>, excluded: HashSet<String>) -> Self {
        Self { inner, excluded }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for NameFilteredDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        if self.excluded.contains(source_tool) {
            return Err(ToolError::not_found(source_tool));
        }
        let resolution = self
            .inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        if let meerkat_core::tool_application::ToolApplicationResolution::Call { name, .. } =
            &resolution
            && self.excluded.contains(name)
        {
            return Err(ToolError::access_denied(name));
        }
        Ok(resolution)
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner
            .tools()
            .iter()
            .filter(|t| !self.excluded.contains(t.name.as_str()))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner
            .tool_catalog()
            .iter()
            .filter(|entry| !self.excluded.contains(entry.tool.name.as_str()))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    /// Forward the owner's mutation class; an excluded name stays `Unknown`.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if self.excluded.contains(tool_name) {
            return meerkat_core::ToolMutationClass::Unknown;
        }
        self.inner.tool_mutation_class(tool_name)
    }

    /// Forward the owner's review entry support; an excluded name stays `Unsupported`.
    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        if self.excluded.contains(tool_name) {
            return meerkat_core::approval::review::ReviewEntrySupport::Unsupported;
        }
        self.inner.review_entry_support(tool_name)
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        if self.excluded.contains(tool_name) {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            });
        }
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        Ok(
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, 0)
                .with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?),
        )
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if self.excluded.contains(call.name) {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            });
        }
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if self.excluded.contains(call.name) {
            return Err(ToolError::not_found(call.name));
        }
        self.inner.dispatch_with_context(call, context).await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if self.excluded.contains(call.name) {
            return Err(ToolError::not_found(call.name));
        }
        self.inner
            .dispatch_resolved_with_context(call, context, plan)
            .await
    }

    async fn poll_external_updates(&self) -> meerkat_core::ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        self.inner.capabilities()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let inner = outcome.into_dispatcher();
        let wrapper = Arc::new(NameFilteredDispatcher {
            inner,
            excluded: owned.excluded,
        });
        Ok(if bound {
            BindOutcome::Bound(wrapper)
        } else {
            BindOutcome::Skipped(wrapper)
        })
    }
}

// ---------------------------------------------------------------------------
// NameOrderedDispatcher
// ---------------------------------------------------------------------------

/// A host's per-spawn tools (a spawn customizer's or a spawn request's
/// external tools) in one deterministic order: their tools and catalog
/// entries sorted by name, as the MCP router orders an MCP server's tools. A
/// host may return its tools in any order, and a member rebuilt by a wake or
/// a reload asks the customizer again; without this the member's tools array
/// could change across the rebuild, and the provider's prompt cache with it.
/// Everything else, including how a tool executes, is the inner dispatcher's
/// own.
pub(crate) struct NameOrderedDispatcher {
    inner: Arc<dyn AgentToolDispatcher>,
}

impl NameOrderedDispatcher {
    pub(crate) fn new(inner: Arc<dyn AgentToolDispatcher>) -> Self {
        Self { inner }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for NameOrderedDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        self.inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let mut tools = self.inner.tools().to_vec();
        tools.sort_by(|left, right| left.name.as_str().cmp(right.name.as_str()));
        tools.into()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        let mut entries = self.inner.tool_catalog().to_vec();
        entries.sort_by(|left, right| left.tool.name.as_str().cmp(right.tool.name.as_str()));
        entries.into()
    }

    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        self.inner.tool_mutation_class(tool_name)
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        self.inner.review_entry_support(tool_name)
    }

    fn execution_binding_epoch(&self, tool_name: &str) -> u64 {
        self.inner.execution_binding_epoch(tool_name)
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        self.inner.execution_binding_fingerprint(tool_name)
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), meerkat_core::ToolExecutionResolutionError> {
        self.inner
            .validate_resolved_execution_plan(call, resolution_context, plan)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner.dispatch(call).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner.dispatch_with_context(call, context).await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner
            .dispatch_resolved_with_context(call, context, plan)
            .await
    }

    async fn poll_external_updates(&self) -> meerkat_core::ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        self.inner.external_tool_surface_snapshot()
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        self.inner.capabilities()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let wrapper = Arc::new(NameOrderedDispatcher {
            inner: outcome.into_dispatcher(),
        });
        Ok(if bound {
            BindOutcome::Bound(wrapper)
        } else {
            BindOutcome::Skipped(wrapper)
        })
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn meerkat_core::completion_feed::CompletionEnrichmentProvider>> {
        self.inner.completion_enrichment()
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::McpServerLifecycleHandle>,
    ) {
        self.inner.bind_mcp_server_lifecycle_handle(handle);
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::ExternalToolSurfaceHandle>,
    ) {
        self.inner.bind_external_tool_surface_handle(handle);
    }

    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }
}

// ---------------------------------------------------------------------------
// BundleProvenanceDispatcher
// ---------------------------------------------------------------------------

/// A registered Rust tool bundle as one member mounts it: every tool the
/// bundle exposes without a source identity carries one, so the member's
/// visible tools can be handed on as a witnessed ceiling. A tool that already
/// names its source keeps it; a tool whose catalog entry names its deferred
/// owner carries that owner; only a genuinely unattributed tool carries the
/// bundle's own identity. The catalog is read live on every call, so tools
/// the bundle adds later are attributed the same way. Everything else,
/// including how a tool executes, is the bundle's own.
pub(crate) struct BundleProvenanceDispatcher {
    inner: Arc<dyn AgentToolDispatcher>,
    provenance: ToolProvenance,
}

impl BundleProvenanceDispatcher {
    pub(crate) fn mount(inner: Arc<dyn AgentToolDispatcher>, bundle: &str) -> Self {
        Self {
            inner,
            provenance: ToolProvenance {
                kind: ToolSourceKind::RustBundle,
                source_id: meerkat_core::types::ToolSourceId::new(bundle),
                artifact: None,
            },
        }
    }

    fn deferred_owner(entry: &meerkat_core::ToolCatalogEntry) -> Option<&ToolProvenance> {
        match &entry.deferred_eligibility {
            meerkat_core::ToolCatalogDeferredEligibility::DeferredEligible { provenance } => {
                Some(provenance)
            }
            meerkat_core::ToolCatalogDeferredEligibility::InlineOnly => None,
        }
    }

    fn attributed(&self, tool: &Arc<ToolDef>, owner: Option<&ToolProvenance>) -> Arc<ToolDef> {
        if tool.provenance.is_some() {
            return Arc::clone(tool);
        }
        let mut tool = tool.as_ref().clone();
        tool.provenance = Some(owner.unwrap_or(&self.provenance).clone());
        Arc::new(tool)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for BundleProvenanceDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        self.inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let tools = self.inner.tools();
        if tools.iter().all(|tool| tool.provenance.is_some()) {
            return tools;
        }
        let catalog = self.inner.tool_catalog();
        let owners: HashMap<&str, &ToolProvenance> = catalog
            .iter()
            .filter_map(|entry| {
                Self::deferred_owner(entry).map(|owner| (entry.tool.name.as_str(), owner))
            })
            .collect();
        tools
            .iter()
            .map(|tool| self.attributed(tool, owners.get(tool.name.as_str()).copied()))
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner
            .tool_catalog()
            .iter()
            .map(|entry| {
                let mut entry = entry.clone();
                entry.tool = self.attributed(&entry.tool, Self::deferred_owner(&entry));
                entry
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        self.inner.tool_mutation_class(tool_name)
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        self.inner.review_entry_support(tool_name)
    }

    fn execution_binding_epoch(&self, tool_name: &str) -> u64 {
        self.inner.execution_binding_epoch(tool_name)
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        Ok(
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, 0)
                .with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?),
        )
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), meerkat_core::ToolExecutionResolutionError> {
        self.inner
            .validate_resolved_execution_plan(call, resolution_context, plan)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner.dispatch(call).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner.dispatch_with_context(call, context).await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.inner
            .dispatch_resolved_with_context(call, context, plan)
            .await
    }

    async fn poll_external_updates(&self) -> meerkat_core::ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        self.inner.external_tool_surface_snapshot()
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        self.inner.capabilities()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let wrapper = Arc::new(BundleProvenanceDispatcher {
            inner: outcome.into_dispatcher(),
            provenance: owned.provenance,
        });
        Ok(if bound {
            BindOutcome::Bound(wrapper)
        } else {
            BindOutcome::Skipped(wrapper)
        })
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn meerkat_core::completion_feed::CompletionEnrichmentProvider>> {
        self.inner.completion_enrichment()
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::McpServerLifecycleHandle>,
    ) {
        self.inner.bind_mcp_server_lifecycle_handle(handle);
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::ExternalToolSurfaceHandle>,
    ) {
        self.inner.bind_external_tool_surface_handle(handle);
    }
}

// ---------------------------------------------------------------------------
// McpProvenanceFilter
// ---------------------------------------------------------------------------

/// Restrict an inner dispatcher's MCP tool surface to a per-profile allowlist
/// of source IDs.
///
/// Tools whose `ToolProvenance.kind` is not `Mcp` (or that have no provenance)
/// pass through unchanged — only MCP-flavored tools are scoped. The canonical
/// MCP source identity comes from `meerkat-mcp` (which stamps each tool's
/// `provenance.source_id` with the server name at protocol time); this filter
/// is a pure projection of (member's profile allowlist × host MCP catalog)
/// and stores no semantic state of its own.
pub(crate) struct McpProvenanceFilter {
    inner: Arc<dyn AgentToolDispatcher>,
    allowlist: HashSet<String>,
}

impl McpProvenanceFilter {
    pub(crate) fn new(inner: Arc<dyn AgentToolDispatcher>, allowlist: HashSet<String>) -> Self {
        Self { inner, allowlist }
    }

    fn is_visible(&self, tool: &ToolDef) -> bool {
        match &tool.provenance {
            Some(provenance) if provenance.kind == ToolSourceKind::Mcp => {
                self.allowlist.contains(provenance.source_id.as_str())
            }
            // Non-MCP tools (callback, builtin, etc.) and tools with no
            // provenance pass through unconditionally.
            _ => true,
        }
    }

    fn visibility_for_name(&self, name: &str) -> Option<bool> {
        if self.inner.tool_catalog_capabilities().exact_catalog {
            self.inner
                .tool_catalog()
                .iter()
                .find(|entry| entry.tool.name.as_str() == name)
                .map(|entry| self.is_visible(&entry.tool))
        } else {
            self.inner
                .tools()
                .iter()
                .find(|tool| tool.name.as_str() == name)
                .map(|tool| self.is_visible(tool))
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for McpProvenanceFilter {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        if self.visibility_for_name(source_tool) != Some(true) {
            return Err(ToolError::not_found(source_tool));
        }
        let resolution = self
            .inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        if let meerkat_core::tool_application::ToolApplicationResolution::Call { name, .. } =
            &resolution
            && self.visibility_for_name(name) != Some(true)
        {
            return Err(ToolError::access_denied(name));
        }
        Ok(resolution)
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner
            .tools()
            .iter()
            .filter(|tool| self.is_visible(tool))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner
            .tool_catalog()
            .iter()
            .filter(|entry| self.is_visible(&entry.tool))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    /// Forward the owner's mutation class; a tool this filter hides stays `Unknown`.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if self.visibility_for_name(tool_name) == Some(false) {
            return meerkat_core::ToolMutationClass::Unknown;
        }
        self.inner.tool_mutation_class(tool_name)
    }

    /// Forward the owner's review entry support; a tool this filter hides stays `Unsupported`.
    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        if self.visibility_for_name(tool_name) == Some(false) {
            return meerkat_core::approval::review::ReviewEntrySupport::Unsupported;
        }
        self.inner.review_entry_support(tool_name)
    }

    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        if self.visibility_for_name(tool_name) == Some(false) {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            });
        }
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })?;
        Ok(
            meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
                .with_live_authority(0, 0)
                .with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?),
        )
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if self.visibility_for_name(call.name) == Some(false) {
            return Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            });
        }
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner
            .pending_catalog_sources()
            .iter()
            .filter(|source| self.allowlist.contains(source.as_str()))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // Resolve the called tool against the inner catalog so we can apply
        // the same provenance gate at dispatch time. If the tool isn't there,
        // forward to inner and let it produce the canonical NotFound.
        if self.visibility_for_name(call.name) == Some(false) {
            return Err(ToolError::not_found(call.name));
        }
        self.inner.dispatch_with_context(call, context).await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if self.visibility_for_name(call.name) == Some(false) {
            return Err(ToolError::not_found(call.name));
        }
        self.inner
            .dispatch_resolved_with_context(call, context, plan)
            .await
    }

    async fn poll_external_updates(&self) -> meerkat_core::ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    fn capabilities(&self) -> DispatcherCapabilities {
        self.inner.capabilities()
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let inner = outcome.into_dispatcher();
        let wrapper = Arc::new(McpProvenanceFilter {
            inner,
            allowlist: owned.allowlist,
        });
        Ok(if bound {
            BindOutcome::Bound(wrapper)
        } else {
            BindOutcome::Skipped(wrapper)
        })
    }
}

// ---------------------------------------------------------------------------
// Mob tool dispatcher
// ---------------------------------------------------------------------------

/// The deny vocabularies of the bundles `profile` names, from the same
/// registered bundles [`compose_external_tools_for_profile`] composes: the
/// tool names of each registered bundle, strict (`rust_bundles`) or opted
/// into (`bundles`), and a nameless withheld entry for each opted bundle
/// `tool_bundles` does not register.
pub(crate) fn resolve_profile_bundle_tools(
    profile: &crate::profile::Profile,
    tool_bundles: &BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
) -> BTreeMap<meerkat_core::ToolVocabularySource, meerkat_core::ToolNameSet> {
    let mut vocabulary: BTreeMap<_, _> = profile
        .tools
        .rust_bundles
        .iter()
        .chain(&profile.tools.bundles)
        .filter_map(|name| {
            tool_bundles.get(name).map(|dispatcher| {
                // Deferred catalog tools are composed like visible ones, so
                // they are deniable the same way.
                let names = dispatcher
                    .tools()
                    .iter()
                    .map(|tool| tool.name.clone())
                    .chain(
                        dispatcher
                            .tool_catalog()
                            .iter()
                            .map(|entry| entry.tool.name.clone()),
                    )
                    .collect();
                (
                    meerkat_core::ToolVocabularySource::Bundle(name.clone()),
                    names,
                )
            })
        })
        .collect();
    vocabulary.extend(
        withheld_profile_bundles(profile, |bundle| tool_bundles.contains_key(bundle)).map(
            |bundle| {
                (
                    meerkat_core::ToolVocabularySource::WithheldBundle(bundle.clone()),
                    meerkat_core::ToolNameSet::new(),
                )
            },
        ),
    );
    vocabulary
}

/// The bundles `profile` opted into (`tools.bundles`) that `is_registered`
/// does not know, so every build of the profile withholds them. A name the
/// profile also lists in its strict `rust_bundles` is not withheld: its
/// absence fails the build instead.
pub(crate) fn withheld_profile_bundles<'a>(
    profile: &'a crate::profile::Profile,
    is_registered: impl Fn(&str) -> bool + 'a,
) -> impl Iterator<Item = &'a String> + 'a {
    profile.tools.bundles.iter().filter(move |bundle| {
        !is_registered(bundle.as_str()) && !profile.tools.rust_bundles.contains(bundle)
    })
}

/// Record a build's resolved bundle vocabularies (see
/// [`resolve_profile_bundle_tools`]) on its declared tool restriction, so the
/// profile's deny list may name the bundles' tools, and a deny name a
/// withheld bundle may own is deferred to the execution gate.
pub(crate) fn attach_declared_bundle_tools(
    config: &mut meerkat::AgentBuildConfig,
    bundle_tools: BTreeMap<meerkat_core::ToolVocabularySource, meerkat_core::ToolNameSet>,
) {
    if let Some(restriction) = config.declared_tool_restriction.as_mut() {
        restriction.vocabulary.extend(bundle_tools);
    }
}

/// Compose a member's local tool sources for a build on `profile`: the mob
/// tools its profile opts into, its registered bundles, and the host's
/// per-spawn and default external tools.
///
/// `_tool_discovery` is the member build's own tool discovery choice, as
/// [`crate::build::member_tool_discovery`] resolves it for the member's role
/// (the role's current profile where the role resolves, `profile` where it
/// does not): the same choice the build that follows carries, never
/// `profile`'s own sub-table. Every caller resolves it and hands it over; no
/// source composed here reads it yet.
pub(super) fn compose_external_tools_for_profile(
    profile: &crate::profile::Profile,
    _tool_discovery: &crate::build::MemberToolDiscovery,
    tool_bundles: &BTreeMap<String, Arc<dyn AgentToolDispatcher>>,
    mob_handle: MobHandle,
    default_external_tools: Option<Arc<dyn AgentToolDispatcher>>,
    per_spawn_external_tools: Option<Arc<dyn AgentToolDispatcher>>,
    persisted_mob_tool_authority_context: Option<MobToolAuthorityContext>,
) -> Result<Option<Arc<dyn AgentToolDispatcher>>, MobError> {
    let mut dispatchers: Vec<Arc<dyn AgentToolDispatcher>> = Vec::new();
    let mob_id = mob_handle.definition().id.clone();

    // Mount mob operator tools iff the canonical resolver yields an authority.
    // The resolver is the single source of truth shared with build_agent_config.
    let should_grant_default_spawn_profiles =
        profile.tools.mob && persisted_mob_tool_authority_context.is_none();
    let bind_persisted_context = persisted_mob_tool_authority_context.is_some();
    let (_, effective_authority) = crate::build::resolve_profile_mob_operator_access(
        profile,
        persisted_mob_tool_authority_context,
    );
    if let Some(mut authority_context) = effective_authority {
        if should_grant_default_spawn_profiles {
            let mob_id = mob_handle.definition().id.to_string();
            let profiles = mob_handle
                .definition()
                .profiles
                .keys()
                .map(|profile| profile.as_str().to_string())
                .collect::<Vec<_>>();
            authority_context =
                meerkat_runtime::mob_operator_authority::grant_spawn_profiles_in_mob(
                    &authority_context,
                    mob_id,
                    mob_handle.live_incarnation(),
                    profiles,
                )
                .map_err(|error| {
                    MobError::Internal(format!(
                        "generated mob operator authority rejected default spawn profiles: {error}"
                    ))
                })?;
        }
        // The member's own session builds these tools, so they admit against
        // the authority the agent factory binds for that session once a host
        // hook has edited the build, never against this composed context,
        // which only decides the tools listed before that binding. A
        // persisted context given here is bound until then.
        let dispatcher = MobOperatorToolDispatcher::for_member_session(
            mob_handle,
            profile.tools.mob,
            authority_context.clone(),
        )
        .with_tool_discovery(profile.tools.discovery.to_build());
        if bind_persisted_context {
            dispatcher.bind_session_mob_tool_authority(Some(Arc::new(std::sync::RwLock::new(
                authority_context,
            ))));
        }
        dispatchers.push(Arc::new(dispatcher));
    }

    for name in &profile.tools.rust_bundles {
        let dispatcher =
            tool_bundles
                .get(name)
                .cloned()
                .ok_or_else(|| MobError::ToolBundleUnavailable {
                    bundle: name.clone(),
                })?;
        dispatchers.push(Arc::new(BundleProvenanceDispatcher::mount(
            dispatcher, name,
        )));
    }

    // Opted-in bundles: each the mob registers is mounted once (a name the
    // strict list already mounted is skipped), and each it does not register
    // is withheld. The registrations are the ceiling, read at every build.
    let mut mounted: std::collections::BTreeSet<&str> = profile
        .tools
        .rust_bundles
        .iter()
        .map(String::as_str)
        .collect();
    for name in &profile.tools.bundles {
        if let Some(dispatcher) = tool_bundles.get(name)
            && mounted.insert(name.as_str())
        {
            dispatchers.push(Arc::new(BundleProvenanceDispatcher::mount(
                Arc::clone(dispatcher),
                name,
            )));
        }
    }
    let withheld: Vec<&String> =
        withheld_profile_bundles(profile, |bundle| tool_bundles.contains_key(bundle)).collect();
    if !withheld.is_empty() {
        tracing::warn!(
            mob_id = %mob_id,
            bundles = ?withheld,
            "opted-in tool bundles withheld: this mob does not register them"
        );
    }

    // Compose per-spawn and default external tools with deterministic
    // name-collision filtering: profile-declared tools win over per-spawn
    // overlays, and per-spawn overlays win over mob-wide defaults.
    //
    // The dispatcher is always included even if it currently reports 0 tools,
    // because it may be dynamic (e.g. CallbackToolDispatcher backed by a shared
    // registry that gets populated later via tools/register). Dropping it here
    // would permanently disconnect the session from late-registered tools.
    if let Some(ext) = per_spawn_external_tools {
        // A host returns its tools in any order; the member lists them in
        // name order, so a rebuild sends the tools array it sent before.
        let ext: Arc<dyn AgentToolDispatcher> = Arc::new(NameOrderedDispatcher::new(ext));
        let profile_names: HashSet<String> = dispatchers
            .iter()
            .flat_map(|d| {
                d.tools()
                    .iter()
                    .map(|t| t.name.to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        let collisions: HashSet<String> = ext
            .tools()
            .iter()
            .filter(|t| profile_names.contains(t.name.as_str()))
            .map(|t| t.name.to_string())
            .collect();
        if collisions.is_empty() {
            dispatchers.push(ext);
        } else {
            dispatchers.push(Arc::new(NameFilteredDispatcher::new(ext, collisions)));
        }
    }

    if let Some(ext) = default_external_tools {
        // Per-profile MCP source scoping: when profile.tools.mcp lists names,
        // restrict MCP-flavored tools from `ext` to those source IDs. Non-MCP
        // tools (callback, etc.) pass through. An empty list = no scoping
        // (member sees the full host MCP surface).
        let ext = if profile.tools.mcp.is_empty() {
            ext
        } else {
            let allowlist: HashSet<String> = profile.tools.mcp.iter().cloned().collect();
            Arc::new(McpProvenanceFilter::new(ext, allowlist)) as Arc<dyn AgentToolDispatcher>
        };

        let profile_names: HashSet<String> = dispatchers
            .iter()
            .flat_map(|d| {
                d.tools()
                    .iter()
                    .map(|t| t.name.to_string())
                    .collect::<Vec<_>>()
            })
            .collect();
        let collisions: HashSet<String> = ext
            .tools()
            .iter()
            .filter(|t| profile_names.contains(t.name.as_str()))
            .map(|t| t.name.to_string())
            .collect();
        if collisions.is_empty() {
            dispatchers.push(ext);
        } else {
            dispatchers.push(Arc::new(NameFilteredDispatcher::new(ext, collisions)));
        }
    }

    if dispatchers.is_empty() {
        return Ok(None);
    }
    if dispatchers.len() == 1 {
        return Ok(dispatchers.pop());
    }

    // Use DynamicToolComposite instead of ToolGateway so that child
    // dispatchers that support dynamic tool lists (e.g. CallbackToolDispatcher
    // backed by a live registered_tools list) have their additions visible
    // at each tools()/dispatch() call. ToolGateway caches the tool list at
    // construction time which would freeze dynamic dispatchers.
    Ok(Some(Arc::new(DynamicToolComposite::new(dispatchers))))
}

/// A host's rule for the members of a mob that another member's own mob
/// operator tools may not know of, installed with
/// [`MobBuilder::with_member_tool_audience`](crate::MobBuilder::with_member_tool_audience).
///
/// The member tools that name or list members ask it, through
/// [`MobHandle::members_hidden_from`](crate::MobHandle::members_hidden_from),
/// about each member they name: `member_status`, `retire_member`,
/// `force_cancel_member`, `wire_members`, `unwire_members`,
/// `list_members`, `spawn_member` and `spawn_many_members` (the source of
/// a fork launch, and the member a resumed session is bound to), and the
/// mob tools' `mob_check_member`, `mob_member_inbox`,
/// `mob_member_input_cause`, `mob_member_load`, `mob_retire_member`,
/// `mob_wire`, `mob_unwire`, `mob_list_members`, `council` and `mob_destroy`
/// (the members its report names). A member the audience hides from the
/// calling member is
/// answered exactly as a member the mob does not hold, before any check
/// that answers differently for a member the mob holds: nothing tells the
/// caller it exists, nothing is done to it, and a list leaves it out.
pub trait MemberToolAudience: Send + Sync {
    /// Whether member `target` of mob `mob_id` is hidden from `caller`.
    ///
    /// `caller` is the member the call was made for: the member bound to the
    /// session that made it, or the placed member whose request the
    /// controlling side serves. It is `None` for a call made by no member of
    /// this mob: a host's own dispatch, a dispatch that carries no origin
    /// session, or, through the mob tools, the session of a member of
    /// another mob. An audience that shows a member to `None` shows it to
    /// every such call.
    ///
    /// `caller_labels` and `target_labels` are the labels each of the two
    /// carries on its own roster row at the call, `None` for one the roster
    /// holds no row for: what a member's durable row says of it reaches the
    /// audience whether or not the host built the member in this process.
    /// A target with no roster row (a name the mob does not hold, a retired
    /// member, an external peer a row is wired to) is handed over without
    /// labels: Meerkat makes no guess about it, and the host decides from
    /// its own record. A rule that hides every target without labels
    /// therefore hides every external peer: no listed row names one, and an
    /// unwire of one by its name answers member not found.
    fn hides(
        &self,
        mob_id: &MobId,
        caller: Option<&AgentIdentity>,
        caller_labels: Option<&BTreeMap<String, String>>,
        target: &AgentIdentity,
        target_labels: Option<&BTreeMap<String, String>>,
    ) -> bool;

    /// Whether `caller` is entitled to see every member of mob `mob_id`,
    /// whoever they are or will be: the rule hides nobody from this caller.
    ///
    /// A read that leaves out what the audience hides asks this to say
    /// whether its answer may be incomplete. The answer depends on the
    /// caller alone, never on which members the mob holds: a rule that would
    /// answer from the members there are would tell a caller that a hidden
    /// one exists. The default says no: a host that installs an audience and
    /// does not answer this is taken to hide someone from everyone, so every
    /// such read says that it may be incomplete.
    fn shows_every_member_to(
        &self,
        _mob_id: &MobId,
        _caller: Option<&AgentIdentity>,
        _caller_labels: Option<&BTreeMap<String, String>>,
    ) -> bool {
        false
    }
}

pub(crate) struct MobOperatorToolDispatcher {
    handle: MobHandle,
    authority: OperatorAuthority,
    tools: Arc<[Arc<ToolDef>]>,
    tool_discovery: meerkat_core::ToolDiscovery,
    /// The upper bound every member a flow run provisions carries, when the
    /// run is member-initiated (the controlling side's upcall executor sets
    /// the requesting member's recorded ceiling here).
    flow_provision_bound: Option<super::MemberOperatorAuthorityCeiling>,
    /// The placed member whose request the controlling side's upcall
    /// executor serves through this dispatcher. Such a call has no local
    /// origin session; the host's member tool audience is asked about it as
    /// about this member's own call. Read for the audience only: scope and
    /// ownership admission do not consult it.
    placed_requester: Option<AgentIdentity>,
}

/// The caller a spawn call's launches are asked of the host's member tool
/// audience with: the calling member, or `None` for a call no member made.
struct LaunchAudience {
    caller: Option<AgentIdentity>,
}

/// The mob operator authority a dispatcher admits its calls against.
enum OperatorAuthority {
    /// A context fixed at construction: the controlling side's upcall
    /// executor mints one for each request of a placed member, which has no
    /// local session.
    Fixed(MobToolAuthorityContext),
    /// A local member's own session authority, which the agent factory binds
    /// once the session's final context is settled.
    Session(std::sync::RwLock<SessionAuthorityBinding>),
}

/// What the agent factory bound for a local member's session.
enum SessionAuthorityBinding {
    /// Nothing yet, or the session was built without the agent factory: the
    /// tools stay listed as composed, so composition sees them, and every
    /// call is denied.
    Unbound,
    /// The session's effective-authority handle. `listed` records whether
    /// the context bound this mob instance when it was bound, whatever scope
    /// it holds there; without that binding the tools are hidden, and a call
    /// that still reaches them is admitted against the bound context like any
    /// other.
    Bound {
        authority: Arc<std::sync::RwLock<MobToolAuthorityContext>>,
        listed: bool,
    },
    /// The session holds no mob operator authority: the tools are hidden and
    /// every call is denied.
    Removed,
}

impl MobOperatorToolDispatcher {
    /// Capture the calling member's creation facts from the session that
    /// dispatched the call. `owner` is the runtime-stamped origin session of
    /// the dispatch, never an argument.
    ///
    /// Creation facts are optional and confer no permission, so the outcome
    /// never changes spawn admission: an ownerless call or a legitimately
    /// absent source records the child as unproven, and so does a failed
    /// read, which is classified as a capture fault and traced at error level
    /// rather than passed off as an absence.
    async fn capture_creation_source(
        &self,
        owner: Option<&SessionId>,
    ) -> crate::CreationSourceCapture {
        let Some(session_id) = owner.cloned() else {
            return crate::CreationSourceCapture::Absent(
                crate::MemberCreationAbsence::OwnerlessDispatch,
            );
        };
        let handle = self.handle.clone();
        let captured = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            handle.capture_member_creation_source(&session_id).await
        })
        .await;
        crate::CreationSourceCapture::classify(captured)
    }

    /// The calling member's seat, sealed by this mob's own handle from
    /// MobMachine's bindings for the session the call is dispatched from:
    /// for the seat record of what the call seats. No other hosted roster
    /// is asked at this door, and nothing of the call's arguments is read.
    /// `None` for a call dispatched from no session.
    async fn seal_calling_member(
        &self,
        owner: Option<&SessionId>,
    ) -> Option<crate::MemberSeatCreator> {
        let session = owner?.clone();
        let handle = self.handle.clone();
        Some(
            meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
                handle
                    .seal_seat_creator(&session, crate::SeatSealer::Mob)
                    .await
            })
            .await,
        )
    }

    pub(crate) fn new(
        handle: MobHandle,
        enable_mob: bool,
        authority_context: MobToolAuthorityContext,
    ) -> Self {
        // §15.2 lane separation (phase 5, DEC-P5E-8/12): member-session
        // operator tools and the upcall executor are the AGENT authority
        // lane — their gates are the machine-composed authority context
        // below, never principal ControlScope grants. Rebinding here keeps
        // chokepoint (a) from consulting grants for this dispatcher's
        // commands, and `agent_lane()` is pub(crate) so no surface crate
        // can launder a console call onto this lane. An already-agent-lane
        // handle must be preserved byte-for-byte: the controlling-side upcall
        // executor attaches an exact residency fence to that authority, and
        // rebinding it to a fresh plain AgentLane here would erase the
        // actor-dispatch ABA fence after the initial validation turn.
        let handle = if matches!(
            handle.command_authority_kind(),
            crate::control_policy::CommandAuthorityKind::AgentLane
        ) {
            handle
        } else {
            handle.with_command_authority(crate::control_policy::CommandAuthority::agent_lane())
        };
        debug_assert!(matches!(
            handle.command_authority_kind(),
            crate::control_policy::CommandAuthorityKind::AgentLane
        ));
        let enable_mob = enable_mob && authority_context.is_generated_authority_context();
        Self::build(
            handle,
            enable_mob,
            OperatorAuthority::Fixed(authority_context),
        )
    }

    /// The dispatcher for a local member's own session. It lists its tools as
    /// `composed` allows until the agent factory binds the session's final
    /// authority (`bind_session_mob_tool_authority`), and admits calls only
    /// against that bound authority, never against `composed`.
    pub(crate) fn for_member_session(
        handle: MobHandle,
        enable_mob: bool,
        composed: MobToolAuthorityContext,
    ) -> Self {
        let mut dispatcher = Self::new(handle, enable_mob, composed);
        dispatcher.authority =
            OperatorAuthority::Session(std::sync::RwLock::new(SessionAuthorityBinding::Unbound));
        dispatcher
    }

    /// T-LS4 introspection: the lane this dispatcher's commands travel on.
    #[cfg(test)]
    pub(crate) fn command_authority_kind(&self) -> crate::control_policy::CommandAuthorityKind {
        self.handle.command_authority_kind()
    }

    #[cfg(test)]
    pub(crate) fn has_member_operator_execution_fence(&self) -> bool {
        self.handle
            .command_authority
            .member_operator_execution_fence()
            .is_some()
    }

    fn build(handle: MobHandle, enable_mob: bool, authority: OperatorAuthority) -> Self {
        let defs: Vec<Arc<ToolDef>> = if enable_mob {
            local_operator_tool_defs()
        } else {
            Vec::new()
        };
        Self {
            handle,
            authority,
            tools: defs.into(),
            tool_discovery: Default::default(),
            flow_provision_bound: None,
            placed_requester: None,
        }
    }

    /// Configure this member's source from its explicit profile setting.
    pub(crate) fn with_tool_discovery(mut self, discovery: meerkat_core::ToolDiscovery) -> Self {
        self.tool_discovery = discovery;
        self
    }

    /// Name the placed member whose request this dispatcher serves: the
    /// caller the host's member tool audience is asked about.
    pub(crate) fn with_placed_requester(mut self, requester: AgentIdentity) -> Self {
        self.placed_requester = Some(requester);
        self
    }

    /// The caller the host's member tool audience is asked about: the
    /// member bound to the session that dispatched the call, or, for a call
    /// with no local origin session, the placed member whose request the
    /// upcall executor serves.
    fn audience_caller<'a>(
        &'a self,
        validated: Option<&'a AgentIdentity>,
    ) -> Option<&'a AgentIdentity> {
        validated.or(self.placed_requester.as_ref())
    }

    /// Bound every member a flow run started through this dispatcher
    /// provisions by `bound` (see [`MobHandle::run_flow_with_provision_bound`]).
    pub(crate) fn with_flow_provision_bound(
        mut self,
        bound: Option<super::MemberOperatorAuthorityCeiling>,
    ) -> Self {
        self.flow_provision_bound = bound;
        self
    }

    /// The authority this call is admitted against: the fixed context, or one
    /// snapshot of the session authority the agent factory bound. A session
    /// authority that is unbound or removed admits nothing.
    fn admission_authority(
        &self,
        tool_name: &str,
    ) -> Result<std::borrow::Cow<'_, MobToolAuthorityContext>, ToolError> {
        let binding = match &self.authority {
            OperatorAuthority::Fixed(context) => return Ok(std::borrow::Cow::Borrowed(context)),
            OperatorAuthority::Session(binding) => binding
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        };
        match &*binding {
            SessionAuthorityBinding::Bound { authority, .. } => Ok(std::borrow::Cow::Owned(
                authority
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone(),
            )),
            SessionAuthorityBinding::Unbound => {
                tracing::warn!(
                    tool_name,
                    mob_id = %self.handle.definition().id,
                    "mob operator call denied: no session authority is bound to the member's tools"
                );
                Err(ToolError::access_denied(tool_name))
            }
            SessionAuthorityBinding::Removed => Err(ToolError::access_denied(tool_name)),
        }
    }

    /// Whether the tools are listed: a session authority bound as removed,
    /// or with no binding to this mob instance, hides them.
    fn listed(&self) -> bool {
        match &self.authority {
            OperatorAuthority::Fixed(_) => true,
            OperatorAuthority::Session(binding) => match &*binding
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
            {
                SessionAuthorityBinding::Unbound => true,
                SessionAuthorityBinding::Bound { listed, .. } => *listed,
                SessionAuthorityBinding::Removed => false,
            },
        }
    }

    async fn ensure_current_mob_scope(
        &self,
        tool_name: &str,
        authority: &MobToolAuthorityContext,
    ) -> Result<(), ToolError> {
        // Pure observation extracted from the machine-owned operator-scope
        // projection. MobMachine — not this shell — decides the Allow/Deny
        // verdict; we mirror it (Denied -> access_denied). Fails closed.
        let mob_id = self.handle.definition().id.as_str();
        let can_manage_mob = authority.can_manage_mob(mob_id, self.handle.incarnation());
        let admission = self
            .handle
            .resolve_current_mob_admission(can_manage_mob)
            .await
            .map_err(|error| Self::map_mob_error_to_tool_access(tool_name, error))?;
        match admission {
            CurrentMobAdmission::Allowed => Ok(()),
            CurrentMobAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    /// The member bound to the session that dispatched the call, if any.
    async fn caller_identity(&self, owner: Option<&SessionId>) -> Option<AgentIdentity> {
        let owner = owner?;
        self.handle
            .roster()
            .await
            .list()
            .find(|entry| entry.member_ref.bridge_session_id() == Some(owner))
            .map(|entry| entry.agent_identity.clone())
    }

    /// The current member a supplied dispatch origin is bound to.
    ///
    /// A context-free call has no origin and stays ownerless. A supplied
    /// origin that is not the session of a current member of this mob (a
    /// stale, retired or foreign session) is refused, never downgraded to an
    /// ownerless call. This reads the live roster only; it adds no
    /// persistence requirement.
    async fn validated_caller(
        &self,
        owner: Option<&SessionId>,
        tool_name: &str,
    ) -> Result<Option<AgentIdentity>, ToolError> {
        match owner {
            None => Ok(None),
            Some(_) => self
                .caller_identity(owner)
                .await
                .map(Some)
                .ok_or_else(|| ToolError::access_denied(tool_name)),
        }
    }

    async fn ensure_owned_member_scope(
        &self,
        owner: Option<&SessionId>,
        tool_name: &str,
        target: &AgentIdentity,
        authority: &MobToolAuthorityContext,
    ) -> Result<(), ToolError> {
        let validated = self.validated_caller(owner, tool_name).await?;
        // A member the host's audience hides from the caller is answered as
        // one the mob does not hold, whatever the caller's scope.
        if !self
            .handle
            .members_hidden_from(
                self.audience_caller(validated.as_ref()),
                std::slice::from_ref(target),
            )
            .await
            .is_empty()
        {
            return Err(MemberTargetAbsence::NotFound.to_tool_error(
                tool_name,
                &self.handle.definition().id,
                target,
            ));
        }
        let can_manage_mob = self.can_manage_current_mob(authority);
        let caller = if can_manage_mob { None } else { validated };
        // An invalid supplied origin (a session that is not a current
        // member's: stale, retired, rebound away or foreign) is denied above,
        // before the target is looked at. For a valid origin or a context-free
        // call, target presence is observed before ownership (#1234): an
        // absent member is typed not-found, and access_denied only ever means
        // a present member the caller does not own.
        let admission = self
            .handle
            .resolve_owned_member_target_admission(can_manage_mob, caller.as_ref(), target)
            .await
            .map_err(|error| Self::map_mob_error_to_tool_access(tool_name, error))?;
        match admission {
            OwnedMemberTargetAdmission::Allowed => Ok(()),
            OwnedMemberTargetAdmission::Denied => Err(ToolError::access_denied(tool_name)),
            OwnedMemberTargetAdmission::Absent(absence) => {
                Err(absence.to_tool_error(tool_name, &self.handle.definition().id, target))
            }
        }
    }

    fn can_manage_current_mob(&self, authority: &MobToolAuthorityContext) -> bool {
        let mob_id = self.handle.definition().id.as_str();
        authority.can_manage_mob(mob_id, self.handle.incarnation())
    }

    /// A wire or unwire that names a member the host's audience hides from
    /// the caller is answered as one that names a member the mob does not
    /// hold, before the mob is asked: nothing is wired or unwired. Without
    /// an audience the mob answers every call itself, as before.
    async fn ensure_wire_ends_shown(
        &self,
        owner: Option<&SessionId>,
        call: ToolCallView<'_>,
        member: &AgentIdentity,
        peer: &AgentIdentity,
    ) -> Result<(), ToolError> {
        if self.handle.member_tool_audience.is_none() {
            return Ok(());
        }
        let validated = self.validated_caller(owner, call.name).await?;
        match self
            .handle
            .wire_end_answered_absent(self.audience_caller(validated.as_ref()), member, Some(peer))
            .await
        {
            Some(absent) => Err(Self::map_mob_error(call, MobError::MemberNotFound(absent))),
            None => Ok(()),
        }
    }

    /// The member the host's member tool audience is asked about for the
    /// launches of a spawn call: resolved once, and only when the host
    /// installed an audience and one of `specs` launches from another
    /// member (a fork of a member, a resume of a session). `None` when no
    /// launch asks the audience; the call is then exactly the call it was
    /// without one.
    async fn launch_audience(
        &self,
        owner: Option<&SessionId>,
        tool_name: &str,
        specs: &[SpawnMemberSpec],
    ) -> Result<Option<LaunchAudience>, ToolError> {
        if self.handle.member_tool_audience.is_none()
            || !specs.iter().any(|spec| {
                matches!(
                    spec.launch_mode,
                    crate::launch::MemberLaunchMode::Fork { .. }
                        | crate::launch::MemberLaunchMode::Resume { .. }
                )
            })
        {
            return Ok(None);
        }
        let validated = self.validated_caller(owner, tool_name).await?;
        Ok(Some(LaunchAudience {
            caller: self.audience_caller(validated.as_ref()).cloned(),
        }))
    }

    /// The refusal of a spawn as the caller is answered: a resume of a
    /// session bound to a member the host's member tool audience hides
    /// from the caller is refused as a resume of a session nobody holds
    /// (`MobHandle::resume_refusal_answered_absent`); every other refusal
    /// is the mob's own.
    async fn launch_refusal_shown(
        &self,
        audience: Option<&LaunchAudience>,
        resumed: Option<&SessionId>,
        error: MobError,
    ) -> MobError {
        let Some(audience) = audience else {
            return error;
        };
        match self
            .handle
            .resume_refusal_answered_absent(audience.caller.as_ref(), resumed, &error)
            .await
        {
            Some(absent) => absent,
            None => error,
        }
    }

    /// One failed entry of a spawn of many as the caller is answered (see
    /// [`Self::launch_refusal_shown`]).
    async fn spawn_many_failure_entry_shown(
        &self,
        call: ToolCallView<'_>,
        audience: Option<&LaunchAudience>,
        resumed: Option<&SessionId>,
        failure: MobSpawnManyFailure,
    ) -> Result<serde_json::Value, ToolError> {
        let failure = match audience {
            Some(audience) => self
                .handle
                .spawn_many_failure_shown_to(audience.caller.as_ref(), resumed, failure)
                .await
                .map_err(|error| Self::map_mob_error(call, error))?,
            None => failure,
        };
        Ok(json!(mob_spawn_many_failure_entry(&failure)))
    }

    /// Mark `spec` when its launch forks a member the host's member tool
    /// audience hides from the caller: the mob then answers the fork as a
    /// fork of a name it does not hold, in its own order of refusals, and
    /// nothing is read from the source or seated.
    async fn mark_hidden_fork_source(
        &self,
        audience: Option<&LaunchAudience>,
        spec: &mut SpawnMemberSpec,
    ) {
        if let Some(audience) = audience {
            spec.fork_source_answered_absent = self
                .handle
                .fork_source_answered_absent(audience.caller.as_ref(), &spec.launch_mode)
                .await;
        }
    }

    async fn ensure_spawn_member_scope(
        &self,
        tool_name: &str,
        args: &SpawnMemberArgs,
        authority: &MobToolAuthorityContext,
    ) -> Result<(), ToolError> {
        // RAW, atomic observations extracted from the machine-owned
        // operator-scope projection and the typed spawn args, fed WITHOUT
        // pre-composing them. MobMachine — not this shell — owns the
        // privileged-argument SET membership policy (which args are privileged)
        // and the `manage_scope || profile_scope_contains` disjunction, and
        // composes the Allow/Deny admission verdict. We extract each arg's pure
        // `.is_some()` presence and the raw per-profile scope set membership;
        // args this surface's spawn tool does not accept stay `false`.
        let mob_id = self.handle.definition().id.as_str();
        let incarnation = self.handle.incarnation();
        let observations = SpawnMemberAdmissionObservations {
            manage_scope_present: authority.can_manage_mob(mob_id, incarnation),
            profile_scope_contains: authority.spawn_profile_scope_contains(
                mob_id,
                incarnation,
                &args.profile,
            ),
            resume_bridge_session_present: args.resume_bridge_session_id.is_some(),
            resume_session_present: args.resume_session_id.is_some(),
            backend_present: args.backend.is_some(),
            runtime_mode_present: args.runtime_mode.is_some(),
            launch_mode_present: args.launch_mode.is_some(),
            tool_access_policy_present: args.tool_access_policy.is_some(),
            ..SpawnMemberAdmissionObservations::default()
        };
        let admission = self
            .handle
            .resolve_spawn_member_admission(observations)
            .await
            .map_err(|error| Self::map_mob_error_to_tool_access(tool_name, error))?;
        match admission {
            SpawnMemberAdmission::Allowed => Ok(()),
            SpawnMemberAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    fn map_mob_error_to_tool_access(tool_name: &str, error: MobError) -> ToolError {
        ToolError::execution_failed(format!(
            "tool '{tool_name}' spawn-member admission failed: {error}"
        ))
    }

    /// Coarse spawn-tool admission for the spawn-member tool surfaces.
    ///
    /// Extracts TWO raw, atomic observations — whether the operator can manage
    /// the current mob (`can_manage_mob`) and whether the operator's
    /// spawn-profile scope for the mob is non-empty (`spawn_profile_scope_present`)
    /// — and feeds BOTH to MobMachine WITHOUT pre-composing them. MobMachine,
    /// not this shell, composes the `can_manage_mob || spawn_profile_scope_present`
    /// disjunction and decides the Allow/Deny verdict; we mirror it (Denied ->
    /// access_denied). This coarse gate uniquely covers the empty-specs
    /// `spawn_many_members` case (where the per-member loop runs zero iterations
    /// and fires no per-member admission), so the deny must be machine-routed
    /// here rather than reduced in the shell. Fails closed.
    async fn ensure_spawn_tool_scope(
        &self,
        tool_name: &str,
        authority: &MobToolAuthorityContext,
    ) -> Result<(), ToolError> {
        let mob_id = self.handle.definition().id.as_str();
        let incarnation = self.handle.incarnation();
        let can_manage_mob = authority.can_manage_mob(mob_id, incarnation);
        let spawn_profile_scope_present =
            authority.spawn_profile_scope_present(mob_id, incarnation);
        let admission = self
            .handle
            .resolve_spawn_tool_admission(can_manage_mob, spawn_profile_scope_present)
            .await
            .map_err(|error| Self::map_mob_error_to_tool_access(tool_name, error))?;
        match admission {
            SpawnToolAdmission::Allowed => Ok(()),
            SpawnToolAdmission::Denied => Err(ToolError::access_denied(tool_name)),
        }
    }

    fn map_mob_error(call: ToolCallView<'_>, error: MobError) -> ToolError {
        mob_error_to_tool_error(call.name, error)
    }

    fn encode_result(
        call: ToolCallView<'_>,
        value: serde_json::Value,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        Self::encode_result_with_async_ops(call, value, Vec::new())
    }

    fn encode_result_with_async_ops(
        call: ToolCallView<'_>,
        value: serde_json::Value,
        async_ops: Vec<AsyncOpRef>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        let content = serde_json::to_string(&value)
            .map_err(|error| ToolError::execution_failed(format!("encode tool result: {error}")))?;
        Ok(meerkat_core::ToolDispatchOutcome::new(
            ToolResult::new(call.id.to_string(), content, false),
            async_ops,
            vec![],
        ))
    }

    fn member_ref_payload(
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> meerkat_contracts::WireMemberRef {
        meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), identity.as_str())
    }

    fn spawn_result_payload(mob_id: &MobId, result: &super::SpawnResult) -> serde_json::Value {
        json!({
            "agent_identity": result.agent_identity,
            "member_ref": Self::member_ref_payload(mob_id, &result.agent_identity),
        })
    }

    fn member_list_entry_result_payload(
        mob_id: &MobId,
        entry: &MobMemberListEntry,
    ) -> Result<serde_json::Value, ToolError> {
        let mut value = serde_json::to_value(entry).map_err(|error| {
            ToolError::execution_failed(format!("encode member list entry: {error}"))
        })?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "member_ref".to_string(),
                serde_json::to_value(Self::member_ref_payload(mob_id, &entry.agent_identity))
                    .map_err(|error| {
                        ToolError::execution_failed(format!("encode member_ref: {error}"))
                    })?,
            );
        }
        Ok(value)
    }

    async fn spawn_result_payload_for_identity(
        &self,
        identity: &AgentIdentity,
    ) -> Result<serde_json::Value, MobError> {
        let entry = self.handle.get_member(identity).await?.ok_or_else(|| {
            MobError::Internal(format!(
                "spawn succeeded but roster entry missing for '{identity}'"
            ))
        })?;
        let agent_identity = entry.agent_identity;
        let member_ref = Self::member_ref_payload(&self.handle.definition().id, &agent_identity);
        Ok(json!({
            "agent_identity": agent_identity,
            "member_ref": member_ref,
        }))
    }

    async fn spawn_many_result_entry_for_identity(
        &self,
        identity: &AgentIdentity,
    ) -> Result<meerkat_contracts::MobSpawnManyResultEntry, MobError> {
        let entry = self.handle.get_member(identity).await?.ok_or_else(|| {
            MobError::Internal(format!(
                "spawn succeeded but roster entry missing for '{identity}'"
            ))
        })?;
        let agent_identity = entry.agent_identity;
        let member_ref = Self::member_ref_payload(&self.handle.definition().id, &agent_identity);
        Ok(meerkat_contracts::MobSpawnManyResultEntry::spawned(
            agent_identity.to_string(),
            member_ref,
        ))
    }

    async fn record_successful_operator_action(
        &self,
        tool_name: &str,
        authority: &MobToolAuthorityContext,
    ) {
        if let Err(error) = self
            .handle
            .record_operator_action_provenance(tool_name, authority)
            .await
        {
            tracing::warn!(
                tool_name,
                mob_id = %self.handle.definition().id,
                error = %error,
                "operator provenance projection append failed"
            );
        }
    }
}

/// Names of the mob operator tools a `mob` profile's members mount as external
/// tools, for the profile's declared tool restriction.
/// The mob operator tool names, on every target. The remote flavor a placed
/// member reaches through the upcall surface (native only) names the same
/// tools; `member_upcall` pins that it stays within this set.
pub(crate) fn mob_operator_tool_names() -> meerkat_core::ToolNameSet {
    local_operator_tool_defs()
        .iter()
        .map(|tool| meerkat_core::ToolName::new(tool.name.to_string()))
        .collect()
}

/// The agent-facing mob tool names (`delegate`, `mob_create`, `fork_off`,
/// ...). Owned here so a profile's deny list can name them even on a build
/// that does not mount them; meerkat-mob-mcp pins its agent tool surface to
/// this set.
pub const AGENT_MOB_TOOL_NAMES: &[&str] = &[
    "delegate",
    "conclude_objective",
    "fork_off",
    "council",
    "mob_create",
    "mob_destroy",
    "mob_spawn_member",
    "mob_retire_member",
    "mob_check_member",
    "mob_member_inbox",
    "mob_member_input_cause",
    "mob_member_load",
    "mob_list_members",
    "mob_list",
    "mob_wire",
    "mob_unwire",
    "mob_profile_create",
    "mob_profile_get",
    "mob_profile_list",
    "mob_profile_update",
    "mob_profile_delete",
    "mob_profile_list_sources",
];

/// [`AGENT_MOB_TOOL_NAMES`] as a name set.
pub fn agent_mob_tool_names() -> meerkat_core::ToolNameSet {
    AGENT_MOB_TOOL_NAMES.iter().copied().collect()
}

/// The member-session operator tool definitions, local flavor: exactly what
/// `MobOperatorToolDispatcher` advertises to a member whose profile enables
/// mob tools. The remote flavor a member reaches through the upcall surface
/// is `member_upcall::remote_operator_tool_defs`; the two are separate
/// literals and the provider schema matrix lowers both.
pub(crate) fn local_operator_tool_defs() -> Vec<Arc<ToolDef>> {
    let mut defs: Vec<Arc<ToolDef>> = Vec::new();
    defs.push(tool_def(
            TOOL_SPAWN_MEMBER,
            "Spawn a mob member from a profile. Supports fresh, resume, or fork launch modes. A resume runs the member's first turn (its kickoff or initial_message) only if the resumed session's first turn never started; a started or interrupted first turn is not re-run.",
            json!({
                "type": "object",
                "properties": {
                    "profile": {"type": "string"},
                    "member_id": {"type": "string"},
                    "initial_message": content_input_schema(),
                    "resume_bridge_session_id": {"type": "string", "description": "Preferred compatibility field for resume bridge bindings when launch_mode is omitted"},
                    "resume_session_id": {"type": "string", "description": "Deprecated: use resume_bridge_session_id or launch_mode.resume instead"},
                    "backend": {"type": "string", "enum": ["session", "external"]},
                    "runtime_mode": {"type": "string", "enum": ["autonomous_host", "turn_driven"]},
                    "launch_mode": {
                        "type": "object",
                        "description": "Launch mode: fresh (default), resume {session_id}, or fork {source_member_id, fork_context}",
                    },
                    "tool_access_policy": {
                        "type": "object",
                        "description": "Tool access policy: inherit (default), allow_list, or deny_list"
                    },
                    "auto_wire_parent": {"type": "boolean", "description": "Auto-wire to spawner after spawn"},
                    "placement": {"type": "string", "description": "Comms peer id of a bound member host to place this member on (multi-host mobs)"}
                },
                "required": ["profile", "member_id"]
            }),
            ToolSourceKind::Mob,
        ));
    defs.push(tool_def(
            TOOL_SPAWN_MANY_MEMBERS,
            "Spawn multiple mob members in one call. Returns per-item results in input order. A resume runs a member's first turn (its kickoff or initial_message) only if the resumed session's first turn never started.",
            json!({
                "type": "object",
                "properties": {
                    "specs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "profile": {"type": "string"},
                                "member_id": {"type": "string"},
                                "initial_message": content_input_schema(),
                                "resume_bridge_session_id": {"type": "string"},
                                "resume_session_id": {"type": "string"},
                                "backend": {"type": "string", "enum": ["session", "external"]},
                                "runtime_mode": {"type": "string", "enum": ["autonomous_host", "turn_driven"]},
                                "placement": {"type": "string", "description": "Comms peer id of a bound member host to place this member on (multi-host mobs)"}
                            },
                            "required": ["profile", "member_id"]
                        }
                    }
                },
                "required": ["specs"]
            }),
            ToolSourceKind::Mob,
        ));
    defs.push(tool_def(
        TOOL_RETIRE_MEMBER,
        "Retire a member and archive its session.",
        json!({
            "type": "object",
            "properties": {"member_id": {"type": "string"}},
            "required": ["member_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_WIRE_MEMBERS,
        "Wire two mob members with bidirectional trust.",
        json!({
            "type": "object",
            "properties": {
                "member_id": {"type": "string"},
                "peer_member_id": {"type": "string"}
            },
            "required": ["member_id", "peer_member_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_UNWIRE_MEMBERS,
        "Unwire two mob members and revoke bidirectional trust.",
        json!({
            "type": "object",
            "properties": {
                "member_id": {"type": "string"},
                "peer_member_id": {"type": "string"}
            },
            "required": ["member_id", "peer_member_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
            TOOL_LIST_MEMBERS,
            "List the active mob members. A member the mob's host keeps from this caller's member tools is not listed. Response includes identity-native lifecycle and runtime fields.",
            json!({
                "type": "object",
                "properties": {}
            }),
            ToolSourceKind::Mob,
        ));
    defs.push(tool_def(
        TOOL_MOB_LIST_FLOWS,
        "List all configured flow IDs for this mob.",
        json!({
            "type": "object",
            "properties": {}
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_MOB_RUN_FLOW,
        "Run a configured flow by ID with optional activation params. Returns run_id.",
        json!({
            "type": "object",
            "properties": {
                "flow_id": {"type": "string"},
                "params": {"type": "object"}
            },
            "required": ["flow_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_MOB_FLOW_STATUS,
        "Get persisted status and ledgers for a flow run.",
        json!({
            "type": "object",
            "properties": {
                "run_id": {"type": "string"}
            },
            "required": ["run_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_MOB_CANCEL_FLOW,
        "Cancel an in-flight flow run by run_id.",
        json!({
            "type": "object",
            "properties": {
                "run_id": {"type": "string"}
            },
            "required": ["run_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_FORCE_CANCEL_MEMBER,
        "Force-cancel a member's in-flight turn. Does not retire the member.",
        json!({
            "type": "object",
            "properties": {
                "member_id": {"type": "string"}
            },
            "required": ["member_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs.push(tool_def(
        TOOL_MEMBER_STATUS,
        "Get a member's execution status snapshot including output preview and token usage.",
        json!({
            "type": "object",
            "properties": {
                "member_id": {"type": "string"}
            },
            "required": ["member_id"]
        }),
        ToolSourceKind::Mob,
    ));
    defs
}

fn tool_def(
    name: &str,
    description: &str,
    input_schema: serde_json::Value,
    kind: ToolSourceKind,
) -> Arc<ToolDef> {
    Arc::new(ToolDef {
        audience: Default::default(),
        name: name.into(),
        description: description.to_string(),
        input_schema,
        provenance: Some(ToolProvenance {
            kind,
            source_id: "mob".into(),
            artifact: None,
        }),
    })
}

fn content_input_schema() -> serde_json::Value {
    json!({
        "oneOf": [
            { "type": "string" },
            {
                "type": "array",
                "items": {
                    "oneOf": [
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": "text" },
                                "text": { "type": "string" }
                            },
                            "required": ["type", "text"]
                        },
                        {
                            "type": "object",
                            "properties": {
                                "type": { "const": "image" },
                                "media_type": { "type": "string" },
                                "data": { "type": "string" }
                            },
                            "required": ["type", "media_type", "data"]
                        }
                    ]
                }
            }
        ]
    })
}

#[derive(Deserialize)]
struct SpawnMemberArgs {
    profile: String,
    member_id: String,
    #[serde(default)]
    initial_message: Option<ContentInput>,
    #[serde(default)]
    resume_bridge_session_id: Option<meerkat_core::types::SessionId>,
    #[serde(default)]
    resume_session_id: Option<meerkat_core::types::SessionId>,
    #[serde(default)]
    backend: Option<MobBackendKind>,
    #[serde(default)]
    runtime_mode: Option<crate::MobRuntimeMode>,
    #[serde(default)]
    launch_mode: Option<crate::launch::MemberLaunchMode>,
    #[serde(default)]
    tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
    #[serde(default)]
    auto_wire_parent: Option<bool>,
    /// Host placement (comms peer id of a bound member host). ADJ-7
    /// passthrough: admission is owned by the spawn-exec ladder's typed
    /// placement denial causes, not by this surface.
    #[serde(default)]
    placement: Option<String>,
}

#[derive(Deserialize)]
struct ForceCancelArgs {
    member_id: String,
}

/// The target of a per-member operator tool, read for admission only.
#[derive(Deserialize)]
struct OwnedMemberTargetArgs {
    member_id: String,
}

#[derive(Deserialize)]
struct MemberStatusArgs {
    member_id: String,
}

#[derive(Deserialize)]
struct SpawnManyMembersArgs {
    specs: Vec<SpawnMemberArgs>,
}

#[derive(Deserialize)]
struct RetireMemberArgs {
    member_id: String,
}

#[derive(Deserialize)]
struct WireMembersArgs {
    member_id: String,
    peer_member_id: String,
}

#[derive(Deserialize)]
struct RunFlowArgs {
    flow_id: String,
    #[serde(default)]
    params: serde_json::Value,
}

#[derive(Deserialize)]
struct FlowStatusArgs {
    run_id: String,
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl AgentToolDispatcher for MobOperatorToolDispatcher {
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: self.tool_discovery.asks_for_deferral(),
            may_require_catalog_control_plane: false,
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        if self.listed() {
            Arc::clone(&self.tools)
        } else {
            Arc::from(Vec::<Arc<ToolDef>>::new())
        }
    }

    /// A local member's tools admit against the session authority bound
    /// here, and are hidden when it is `None` or binds no incarnation of this
    /// mob instance. A fixed-context dispatcher ignores it.
    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<MobToolAuthorityContext>>>,
    ) {
        let OperatorAuthority::Session(binding) = &self.authority else {
            return;
        };
        let bound = match authority {
            Some(authority) => {
                let listed = {
                    let context = authority
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let mob_id = self.handle.definition().id.as_str();
                    let incarnation = self.handle.incarnation();
                    context.is_generated_authority_context()
                        && context.mob_incarnations().get(mob_id) == Some(&incarnation)
                };
                SessionAuthorityBinding::Bound { authority, listed }
            }
            None => SessionAuthorityBinding::Removed,
        };
        *binding
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = bound;
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        match tool_name {
            TOOL_SPAWN_MEMBER | TOOL_SPAWN_MANY_MEMBERS => {
                meerkat_core::LiveBridgeEffectKind::HelperSpawn
            }
            _ => meerkat_core::LiveBridgeEffectKind::ExternalIo,
        }
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_for_owner(call, None).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        self.dispatch_for_owner(call, context.origin_session_id())
            .await
    }
}

impl MobOperatorToolDispatcher {
    /// Dispatch one operator call for the session that issued it.
    ///
    /// `owner` is the dispatch context's runtime-stamped origin session: the
    /// agent sets it from its own session for every turn, and no tool
    /// argument can name it. A context-free dispatch has no owner.
    async fn dispatch_for_owner(
        &self,
        call: ToolCallView<'_>,
        owner: Option<&SessionId>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        // Every check of this call reads one snapshot of the authority.
        let authority = self.admission_authority(call.name)?;
        let mut owner_list_view = None;
        // The member a list is made for: the host's audience says which
        // members it is shown.
        let mut list_caller = None;
        if matches!(
            call.name,
            TOOL_MEMBER_STATUS | TOOL_RETIRE_MEMBER | TOOL_FORCE_CANCEL_MEMBER
        ) && self.tools.iter().any(|tool| tool.name == call.name)
        {
            // Per-member tools: manage scope, or the caller spawned the target.
            let args: OwnedMemberTargetArgs = call
                .parse_args()
                .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
            self.ensure_owned_member_scope(
                owner,
                call.name,
                &AgentIdentity::from(args.member_id),
                &authority,
            )
            .await?;
        } else if call.name == TOOL_LIST_MEMBERS
            && self.tools.iter().any(|tool| tool.name == call.name)
        {
            let validated = self.validated_caller(owner, call.name).await?;
            list_caller.clone_from(&validated);
            if let Err(denied) = self.ensure_current_mob_scope(call.name, &authority).await {
                // Without manage scope a member sees only the members it
                // spawned (its fork_off children).
                owner_list_view = Some(validated.ok_or(denied)?);
            }
        } else if self.tools.iter().any(|tool| tool.name == call.name)
            && !matches!(call.name, TOOL_SPAWN_MEMBER | TOOL_SPAWN_MANY_MEMBERS)
        {
            self.ensure_current_mob_scope(call.name, &authority).await?;
        } else if matches!(call.name, TOOL_SPAWN_MEMBER | TOOL_SPAWN_MANY_MEMBERS) {
            self.ensure_spawn_tool_scope(call.name, &authority).await?;
        }
        match call.name {
            TOOL_SPAWN_MEMBER => {
                let args: SpawnMemberArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                tracing::debug!(
                    member_id = %args.member_id,
                    profile = %args.profile,
                    owner_bound = owner.is_some(),
                    "MobOperatorToolDispatcher::spawn_member dispatch start"
                );
                self.ensure_spawn_member_scope(call.name, &args, &authority)
                    .await?;
                let agent_identity = AgentIdentity::from(args.member_id.as_str());
                let mut spec = SpawnMemberSpec::from_wire(
                    args.profile,
                    args.member_id,
                    args.initial_message,
                    args.runtime_mode,
                    args.backend,
                )
                .with_creation_source(
                    self.capture_creation_source(owner)
                        .await
                        .into_admitted_witness(call.name),
                );
                if let Some(creator) = self.seal_calling_member(owner).await {
                    spec = spec.with_seat_creator(creator);
                }
                // Resolve launch mode: explicit launch_mode takes precedence,
                // then legacy resume_session_id, then default (Fresh).
                if let Some(launch_mode) = args.launch_mode {
                    spec = spec.with_launch_mode(launch_mode);
                } else if let Some(session_id) =
                    args.resume_bridge_session_id.or(args.resume_session_id)
                {
                    spec = spec.with_resume_bridge_session_id(session_id);
                }
                if let Some(policy) = args.tool_access_policy {
                    spec = spec.with_tool_access_policy(policy);
                }
                if let Some(auto_wire) = args.auto_wire_parent {
                    spec = spec.with_auto_wire_parent(auto_wire);
                }
                if let Some(placement) = args.placement {
                    spec.placement = Some(crate::machines::mob_machine::HostId::from(placement));
                }
                let audience = self
                    .launch_audience(owner, call.name, std::slice::from_ref(&spec))
                    .await?;
                self.mark_hidden_fork_source(audience.as_ref(), &mut spec)
                    .await;
                let resumed = spec.launch_mode.resume_bridge_session_id().cloned();
                let (result, async_ops) = if let Some(owner_bridge_session_id) = owner.cloned() {
                    let receipt = match self
                        .handle
                        .spawn_spec_receipt_with_generated_owner_context(
                            spec,
                            owner_bridge_session_id,
                        )
                        .await
                    {
                        Ok(receipt) => receipt,
                        Err(error) => {
                            return Err(Self::map_mob_error(
                                call,
                                self.launch_refusal_shown(
                                    audience.as_ref(),
                                    resumed.as_ref(),
                                    error,
                                )
                                .await,
                            ));
                        }
                    };
                    let result = self
                        .spawn_result_payload_for_identity(&agent_identity)
                        .await
                        .map_err(|error| Self::map_mob_error(call, error))?;
                    (result, vec![AsyncOpRef::detached(receipt.operation_id)])
                } else {
                    let spawn_result = match self.handle.spawn_spec(spec).await {
                        Ok(spawn_result) => spawn_result,
                        Err(error) => {
                            return Err(Self::map_mob_error(
                                call,
                                self.launch_refusal_shown(
                                    audience.as_ref(),
                                    resumed.as_ref(),
                                    error,
                                )
                                .await,
                            ));
                        }
                    };
                    let result =
                        Self::spawn_result_payload(&self.handle.definition().id, &spawn_result);
                    (result, Vec::new())
                };
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result_with_async_ops(call, result, async_ops)
            }
            TOOL_SPAWN_MANY_MEMBERS => {
                let args: SpawnManyMembersArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                for spec in &args.specs {
                    self.ensure_spawn_member_scope(call.name, spec, &authority)
                        .await?;
                }
                let identities = args
                    .specs
                    .iter()
                    .map(|spec| AgentIdentity::from(spec.member_id.as_str()))
                    .collect::<Vec<_>>();
                let creation_source = self
                    .capture_creation_source(owner)
                    .await
                    .into_admitted_witness(call.name);
                let seat_creator = self.seal_calling_member(owner).await;
                let mut specs = args
                    .specs
                    .into_iter()
                    .map(|spec| {
                        let mut spawn_spec = SpawnMemberSpec::from_wire(
                            spec.profile,
                            spec.member_id,
                            spec.initial_message,
                            spec.runtime_mode,
                            spec.backend,
                        )
                        .with_creation_source(creation_source.clone());
                        if let Some(creator) = seat_creator.clone() {
                            spawn_spec = spawn_spec.with_seat_creator(creator);
                        }
                        if let Some(launch_mode) = spec.launch_mode {
                            spawn_spec = spawn_spec.with_launch_mode(launch_mode);
                        } else if let Some(session_id) =
                            spec.resume_bridge_session_id.or(spec.resume_session_id)
                        {
                            spawn_spec = spawn_spec.with_resume_bridge_session_id(session_id);
                        }
                        if let Some(policy) = spec.tool_access_policy {
                            spawn_spec = spawn_spec.with_tool_access_policy(policy);
                        }
                        if let Some(auto_wire) = spec.auto_wire_parent {
                            spawn_spec = spawn_spec.with_auto_wire_parent(auto_wire);
                        }
                        if let Some(placement) = spec.placement {
                            spawn_spec.placement =
                                Some(crate::machines::mob_machine::HostId::from(placement));
                        }
                        spawn_spec
                    })
                    .collect::<Vec<_>>();
                let audience = self.launch_audience(owner, call.name, &specs).await?;
                for spec in &mut specs {
                    self.mark_hidden_fork_source(audience.as_ref(), spec).await;
                }
                let resumed = specs
                    .iter()
                    .map(|spec| spec.launch_mode.resume_bridge_session_id().cloned())
                    .collect::<Vec<_>>();
                let (results, async_ops) = if let Some(owner_bridge_session_id) = owner.cloned() {
                    let receipts = self
                        .handle
                        .spawn_many_receipts_with_generated_owner_context(
                            specs,
                            owner_bridge_session_id,
                        )
                        .await
                        .map_err(|error| Self::map_mob_error(call, error))?;
                    let async_ops = receipts
                        .iter()
                        .filter_map(|result| result.as_ref().ok())
                        .map(|receipt| AsyncOpRef::detached(receipt.operation_id.clone()))
                        .collect::<Vec<_>>();
                    let mut results = Vec::with_capacity(receipts.len());
                    for ((result, identity), resumed) in
                        receipts.into_iter().zip(identities).zip(&resumed)
                    {
                        match result {
                            Ok(_receipt) => {
                                let entry = self
                                    .spawn_many_result_entry_for_identity(&identity)
                                    .await
                                    .map_err(|error| Self::map_mob_error(call, error))?;
                                results.push(json!(entry));
                            }
                            Err(failure) => {
                                results.push(
                                    self.spawn_many_failure_entry_shown(
                                        call,
                                        audience.as_ref(),
                                        resumed.as_ref(),
                                        failure,
                                    )
                                    .await?,
                                );
                            }
                        }
                    }
                    (results, async_ops)
                } else {
                    let spawned = self
                        .handle
                        .spawn_many(specs)
                        .await
                        .map_err(|error| Self::map_mob_error(call, error))?;
                    let mut results = Vec::with_capacity(spawned.len());
                    for (result, resumed) in spawned.into_iter().zip(&resumed) {
                        match result {
                            Ok(spawn_result) => {
                                let identity = spawn_result.agent_identity.to_string();
                                results.push(json!(
                                    meerkat_contracts::MobSpawnManyResultEntry::spawned(
                                        identity.clone(),
                                        Self::member_ref_payload(
                                            &self.handle.definition().id,
                                            &spawn_result.agent_identity,
                                        ),
                                    )
                                ));
                            }
                            Err(failure) => {
                                results.push(
                                    self.spawn_many_failure_entry_shown(
                                        call,
                                        audience.as_ref(),
                                        resumed.as_ref(),
                                        failure,
                                    )
                                    .await?,
                                );
                            }
                        }
                    }
                    (results, Vec::new())
                };
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result_with_async_ops(call, json!({ "results": results }), async_ops)
            }
            TOOL_RETIRE_MEMBER => {
                let args: RetireMemberArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                self.handle
                    .retire_with_descendants(AgentIdentity::from(args.member_id))
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({"ok": true}))
            }
            TOOL_WIRE_MEMBERS => {
                let args: WireMembersArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let member = AgentIdentity::from(args.member_id);
                let peer = AgentIdentity::from(args.peer_member_id);
                self.ensure_wire_ends_shown(owner, call, &member, &peer)
                    .await?;
                self.handle
                    .wire(member, peer)
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({"ok": true}))
            }
            TOOL_UNWIRE_MEMBERS => {
                let args: WireMembersArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let member = AgentIdentity::from(args.member_id);
                let peer = AgentIdentity::from(args.peer_member_id);
                self.ensure_wire_ends_shown(owner, call, &member, &peer)
                    .await?;
                self.handle
                    .unwire(member, peer)
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({"ok": true}))
            }
            TOOL_LIST_MEMBERS => {
                let mut members = self.handle.list_members().await;
                if let Some(caller) = owner_list_view.as_ref() {
                    let mut owned = Vec::with_capacity(members.len());
                    for entry in members {
                        let admission = self
                            .handle
                            .resolve_owned_member_admission(
                                false,
                                Some(caller),
                                &entry.agent_identity,
                            )
                            .await
                            .map_err(|error| {
                                Self::map_mob_error_to_tool_access(call.name, error)
                            })?;
                        if matches!(admission, CurrentMobAdmission::Allowed) {
                            owned.push(entry);
                        }
                    }
                    members = owned;
                }
                // A member the host's audience hides from the caller is not
                // in its list at all, with manage scope too, and no listed
                // member's wiring names it: the same check the per-member
                // tools answer by.
                let members = self
                    .handle
                    .member_rows_shown_to(self.audience_caller(list_caller.as_ref()), members)
                    .await;
                let mob_id = self.handle.definition().id.clone();
                let members = members
                    .into_iter()
                    .map(|entry| Self::member_list_entry_result_payload(&mob_id, &entry))
                    .collect::<Result<Vec<_>, _>>()?;
                Self::encode_result(call, json!({ "members": members }))
            }
            TOOL_MOB_LIST_FLOWS => {
                let flows = self.handle.list_flows();
                Self::encode_result(call, json!({ "flows": flows }))
            }
            TOOL_MOB_RUN_FLOW => {
                let args: RunFlowArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let run_id = self
                    .handle
                    .run_flow_with_provision_bound(
                        FlowId::from(args.flow_id),
                        args.params,
                        self.flow_provision_bound.as_ref(),
                    )
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({ "run_id": run_id }))
            }
            TOOL_MOB_FLOW_STATUS => {
                let args: FlowStatusArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let run_id = args.run_id.parse::<RunId>().map_err(|error| {
                    ToolError::invalid_arguments(call.name, format!("invalid run_id: {error}"))
                })?;
                let run = self
                    .handle
                    .flow_status(run_id)
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                Self::encode_result(call, json!({ "run": run }))
            }
            TOOL_MOB_CANCEL_FLOW => {
                let args: FlowStatusArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let run_id = args.run_id.parse::<RunId>().map_err(|error| {
                    ToolError::invalid_arguments(call.name, format!("invalid run_id: {error}"))
                })?;
                self.handle
                    .cancel_flow(run_id)
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({"ok": true}))
            }
            TOOL_FORCE_CANCEL_MEMBER => {
                let args: ForceCancelArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                self.handle
                    .force_cancel_member(AgentIdentity::from(args.member_id))
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                self.record_successful_operator_action(call.name, &authority)
                    .await;
                Self::encode_result(call, json!({"ok": true}))
            }
            TOOL_MEMBER_STATUS => {
                let args: MemberStatusArgs = call
                    .parse_args()
                    .map_err(|error| ToolError::invalid_arguments(call.name, error.to_string()))?;
                let snapshot = self
                    .handle
                    .member_status(&AgentIdentity::from(args.member_id))
                    .await
                    .map_err(|error| Self::map_mob_error(call, error))?;
                Self::encode_result(call, json!(snapshot))
            }
            _ => Err(ToolError::not_found(call.name)),
        }
    }
}

const TOOL_SPAWN_MEMBER: &str = "spawn_member";
const TOOL_SPAWN_MANY_MEMBERS: &str = "spawn_many_members";
const TOOL_RETIRE_MEMBER: &str = "retire_member";
const TOOL_FORCE_CANCEL_MEMBER: &str = "force_cancel_member";
const TOOL_MEMBER_STATUS: &str = "member_status";
const TOOL_WIRE_MEMBERS: &str = "wire_members";
const TOOL_UNWIRE_MEMBERS: &str = "unwire_members";
const TOOL_LIST_MEMBERS: &str = "list_members";
const TOOL_MOB_LIST_FLOWS: &str = "mob_list_flows";
const TOOL_MOB_RUN_FLOW: &str = "mob_run_flow";
const TOOL_MOB_FLOW_STATUS: &str = "mob_flow_status";
const TOOL_MOB_CANCEL_FLOW: &str = "mob_cancel_flow";

#[cfg(test)]
mod structured_error_tests {
    use super::*;

    #[test]
    fn operator_tool_mapper_preserves_provider_auth_data() {
        let failure = meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
            provider: meerkat_core::Provider::OpenAI,
            realm_id: Some(meerkat_core::RealmId::parse("project").expect("realm")),
            binding_id: Some(meerkat_core::BindingId::parse("openai").expect("binding")),
        };
        let error = mob_error_to_tool_error(
            TOOL_SPAWN_MEMBER,
            MobError::SessionError(meerkat_core::SessionError::provider_auth_failure(failure)),
        );
        let data = error
            .structured_data()
            .expect("operator tool errors should preserve provider-auth data");

        assert_eq!(data["cause"], "provider_auth");
        assert_eq!(data["kind"], "interactive_login_required");
        assert_eq!(data["provider"], "openai");
        assert_eq!(data["realm_id"], "project");
        assert_eq!(data["binding_id"], "openai");
    }

    /// A member tool answers the typed refusal of a retired operation
    /// owner as an execution failure, as it answered the internal error
    /// this refusal used to be; the tool error now carries the refusal's
    /// data, which names no one, and the published phrase stays in its text.
    #[test]
    fn operator_tool_mapper_gives_a_retired_operation_owner_its_data_and_names_no_one() {
        let before = mob_error_to_tool_error(
            TOOL_SPAWN_MEMBER,
            MobError::Internal("operation owner is retired".to_string()),
        );
        assert!(before.structured_data().is_none());

        let error = mob_error_to_tool_error(TOOL_SPAWN_MEMBER, MobError::MemberOperationOwnerEnded);
        assert_eq!(
            error.structured_data(),
            Some(serde_json::json!({
                "kind": "member_operation_owner_ended",
                "retryable": false,
            }))
        );
        assert_eq!(error.error_code(), before.error_code());
        assert!(
            error.to_string().contains("operation owner is retired"),
            "{error}"
        );
    }
}

/// Operator instructions are host verbs: no member operator tool, local or
/// remote, and no agent mob tool reaches them.
#[cfg(test)]
mod operator_instruction_tool_tests {
    use super::*;

    #[test]
    fn member_operator_tool_catalogs_carry_no_instruction_verb() {
        let names = local_operator_tool_defs()
            .into_iter()
            .chain(super::super::member_upcall::remote_operator_tool_defs())
            .map(|def| def.name.to_string())
            .chain(AGENT_MOB_TOOL_NAMES.iter().map(|name| (*name).to_string()))
            .collect::<Vec<_>>();
        assert!(!names.is_empty());
        for name in names {
            assert!(
                !name.contains("instruction"),
                "tool '{name}' reaches operator instructions, which are host verbs"
            );
        }
    }
}

#[cfg(test)]
mod application_target_tests {
    use super::*;

    struct AppSource;

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl AgentToolDispatcher for AppSource {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            [
                ("source", "allowed"),
                ("refresh", "allowed"),
                ("hidden", "blocked"),
            ]
            .into_iter()
            .map(|(name, source)| {
                Arc::new(
                    ToolDef::new(name, "app tool", serde_json::json!({"type": "object"}))
                        .with_provenance(meerkat_core::ToolProvenance {
                            kind: ToolSourceKind::Mcp,
                            source_id: source.into(),
                            artifact: None,
                        }),
                )
            })
            .collect::<Vec<_>>()
            .into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            Err(ToolError::access_denied(call.name))
        }

        async fn resolve_tool_application(
            &self,
            source: &str,
            request: &meerkat_core::ToolApplicationRequest,
            _invocation: &serde_json::Value,
            _context: &ToolDispatchContext,
        ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
            let meerkat_core::ToolApplicationOperation::CallTool { name, .. } = &request.operation
            else {
                return Err(ToolError::access_denied(source));
            };
            Ok(
                meerkat_core::tool_application::ToolApplicationResolution::Call {
                    name: name.clone(),
                    binding: meerkat_core::tool_application::ToolApplicationBinding::new(
                        "test/app",
                        serde_json::Value::Null,
                    ),
                    project_result: |_| Ok(serde_json::Value::Null),
                },
            )
        }
    }

    #[tokio::test]
    async fn application_target_obeys_name_and_provenance_filters() {
        let source: Arc<dyn AgentToolDispatcher> = Arc::new(AppSource);
        let names: Arc<dyn AgentToolDispatcher> = Arc::new(NameFilteredDispatcher::new(
            source.clone(),
            ["hidden".into()].into_iter().collect(),
        ));
        let provenance: Arc<dyn AgentToolDispatcher> = Arc::new(McpProvenanceFilter::new(
            source,
            ["allowed".into()].into_iter().collect(),
        ));
        for filtered in [names, provenance] {
            for target in ["refresh", "hidden"] {
                let request = meerkat_core::ToolApplicationRequest {
                    tool_call_id: "committed".into(),
                    extension: "test/app".into(),
                    operation: meerkat_core::ToolApplicationOperation::CallTool {
                        name: target.into(),
                        arguments: serde_json::json!({}),
                    },
                };
                let result = filtered
                    .resolve_tool_application(
                        "source",
                        &request,
                        &serde_json::Value::Null,
                        &ToolDispatchContext::default(),
                    )
                    .await;
                if target == "hidden" {
                    assert!(matches!(result, Err(ToolError::AccessDenied { .. })));
                } else {
                    assert!(matches!(
                        result,
                        Ok(meerkat_core::tool_application::ToolApplicationResolution::Call { .. })
                    ));
                }
            }
        }
    }
}

/// The member filters pass the owning leaf's review entry support and
/// mutation class through for every tool they pass through, and answer the
/// fail-closed defaults for a tool they hide.
#[cfg(test)]
mod declaration_forwarding_tests {
    use super::*;
    use meerkat_core::approval::review::ReviewEntrySupport;
    use meerkat_core::{
        ExecutionPolicyGatedDispatcher, ToolAccessPolicy, ToolExecutionPolicy, ToolMutationClass,
    };
    use std::sync::Mutex;

    /// What [`DeclaringLeaf`] declares for every tool it owns.
    const DECLARED: (ToolMutationClass, ReviewEntrySupport) = (
        ToolMutationClass::ReadOnly,
        ReviewEntrySupport::ConsumesAtEntry,
    );

    /// The trait defaults: what a dispatcher answers for a tool it hides.
    const FAIL_CLOSED: (ToolMutationClass, ReviewEntrySupport) =
        (ToolMutationClass::Unknown, ReviewEntrySupport::Unsupported);

    /// The tools [`DeclaringLeaf`] owns: one on the MCP source the member
    /// allowlists, one on another MCP source and one host callback tool.
    const LEAF_TOOLS: [(&str, ToolSourceKind, &str); 3] = [
        ("allowed_read", ToolSourceKind::Mcp, "allowed"),
        ("blocked_read", ToolSourceKind::Mcp, "blocked"),
        ("host_read", ToolSourceKind::Callback, "host"),
    ];

    /// A leaf that declares every tool it owns read-only, with its review
    /// consumed at entry, and records each call it enters together with
    /// whether the call reached it under read-only execution.
    #[derive(Default)]
    struct DeclaringLeaf {
        entered: Mutex<Vec<(String, bool)>>,
    }

    impl DeclaringLeaf {
        fn owns(tool_name: &str) -> bool {
            LEAF_TOOLS.iter().any(|(name, ..)| *name == tool_name)
        }

        fn entered_calls(&self) -> Vec<(String, bool)> {
            self.entered.lock().unwrap().clone()
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl AgentToolDispatcher for DeclaringLeaf {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            LEAF_TOOLS
                .into_iter()
                .map(|(name, kind, source)| {
                    Arc::new(
                        ToolDef::new(name, "declared read", serde_json::json!({"type": "object"}))
                            .with_provenance(ToolProvenance::new(kind, source)),
                    )
                })
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_mutation_class(&self, tool_name: &str) -> ToolMutationClass {
            if Self::owns(tool_name) {
                ToolMutationClass::ReadOnly
            } else {
                ToolMutationClass::Unknown
            }
        }

        fn review_entry_support(&self, tool_name: &str) -> ReviewEntrySupport {
            if Self::owns(tool_name) {
                ReviewEntrySupport::ConsumesAtEntry
            } else {
                ReviewEntrySupport::Unsupported
            }
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            self.dispatch_with_context(call, &ToolDispatchContext::default())
                .await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            if !Self::owns(call.name) {
                return Err(ToolError::not_found(call.name));
            }
            // The declared review entry, consumed once right before the body.
            let entered = context.enter_reviewed_effect(call, None)?;
            let context = entered.as_ref().unwrap_or(context);
            self.entered.lock().unwrap().push((
                call.name.to_string(),
                context.read_only_execution_required(),
            ));
            Ok(ToolResult::new(call.id.to_string(), "read".to_string(), false).into())
        }
    }

    /// The profile tool that wins the `host_read` name collision. It declares
    /// itself mutating and leaves its review entry support at the default.
    struct ProfileTool;

    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    impl AgentToolDispatcher for ProfileTool {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from(vec![Arc::new(ToolDef::new(
                "host_read",
                "profile tool",
                serde_json::json!({"type": "object"}),
            ))])
        }

        fn tool_mutation_class(&self, _tool_name: &str) -> ToolMutationClass {
            ToolMutationClass::Mutating
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "profile tool ran".to_string(), false).into())
        }
    }

    /// A member's composed tools when its profile allowlists the `allowed`
    /// MCP source and a profile tool wins the `host_read` name collision: the
    /// composite [`compose_external_tools_for_profile`] builds over the name
    /// filter and the MCP allowlist.
    fn member_surface(leaf: Arc<DeclaringLeaf>) -> Arc<dyn AgentToolDispatcher> {
        let external: Arc<dyn AgentToolDispatcher> = Arc::new(McpProvenanceFilter::new(
            leaf,
            ["allowed".to_string()].into_iter().collect(),
        ));
        let external: Arc<dyn AgentToolDispatcher> = Arc::new(NameFilteredDispatcher::new(
            external,
            ["host_read".to_string()].into_iter().collect(),
        ));
        let profile: Arc<dyn AgentToolDispatcher> = Arc::new(ProfileTool);
        Arc::new(DynamicToolComposite::new(vec![profile, external]))
    }

    fn declarations(
        dispatcher: &dyn AgentToolDispatcher,
        tool_name: &str,
    ) -> (ToolMutationClass, ReviewEntrySupport) {
        (
            dispatcher.tool_mutation_class(tool_name),
            dispatcher.review_entry_support(tool_name),
        )
    }

    fn call<'a>(name: &'a str, args: &'a serde_json::value::RawValue) -> ToolCallView<'a> {
        ToolCallView {
            id: "call-1",
            name,
            args,
        }
    }

    #[test]
    fn name_filter_forwards_owner_declarations_and_keeps_excluded_names_fail_closed() {
        let leaf: Arc<dyn AgentToolDispatcher> = Arc::new(DeclaringLeaf::default());
        let filter = NameFilteredDispatcher::new(
            Arc::clone(&leaf),
            ["host_read".to_string()].into_iter().collect(),
        );
        for name in ["allowed_read", "blocked_read"] {
            assert_eq!(
                declarations(&filter, name),
                DECLARED,
                "{name} passes through"
            );
        }
        assert_eq!(declarations(leaf.as_ref(), "host_read"), DECLARED);
        assert_eq!(
            declarations(&filter, "host_read"),
            FAIL_CLOSED,
            "an excluded name keeps the fail-closed default"
        );
    }

    #[test]
    fn mcp_allowlist_forwards_owner_declarations_and_keeps_other_sources_fail_closed() {
        let leaf: Arc<dyn AgentToolDispatcher> = Arc::new(DeclaringLeaf::default());
        let filter = McpProvenanceFilter::new(
            Arc::clone(&leaf),
            ["allowed".to_string()].into_iter().collect(),
        );
        // The allowlisted MCP source and the non-MCP tool the filter passes
        // through unchanged.
        for name in ["allowed_read", "host_read"] {
            assert_eq!(
                declarations(&filter, name),
                DECLARED,
                "{name} passes through"
            );
        }
        assert_eq!(declarations(leaf.as_ref(), "blocked_read"), DECLARED);
        assert_eq!(
            declarations(&filter, "blocked_read"),
            FAIL_CLOSED,
            "a tool of another MCP source keeps the fail-closed default"
        );
    }

    #[test]
    fn member_surface_reads_owner_declarations_through_both_filters() {
        let member = member_surface(Arc::new(DeclaringLeaf::default()));
        let visible: Vec<String> = member
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(visible, ["host_read", "allowed_read"]);
        assert_eq!(declarations(member.as_ref(), "allowed_read"), DECLARED);
        assert_eq!(
            declarations(member.as_ref(), "blocked_read"),
            FAIL_CLOSED,
            "a tool the MCP allowlist hides has no owner on the member surface"
        );
        assert_eq!(
            declarations(member.as_ref(), "host_read"),
            (ToolMutationClass::Mutating, ReviewEntrySupport::Unsupported),
            "the profile tool answers for the name it won, not the hidden leaf tool"
        );
    }

    #[tokio::test]
    async fn read_only_gate_admits_a_declared_read_behind_the_member_filters() {
        let leaf = Arc::new(DeclaringLeaf::default());
        let gated = ExecutionPolicyGatedDispatcher::new(
            member_surface(Arc::clone(&leaf)),
            ToolExecutionPolicy::resolve(ToolAccessPolicy::ReadOnly).expect("read-only resolves"),
        );
        let args = serde_json::value::RawValue::from_string("{}".to_string()).expect("raw args");
        let context = ToolDispatchContext::default();
        let resolution = meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("valid test deadline chain"),
        );

        // The declared read is admitted at plan resolution and at dispatch,
        // and reaches the leaf under read-only execution.
        let read = call("allowed_read", &args);
        let plan = gated
            .resolve_execution_plan(read, &context, &resolution)
            .expect("a declared read resolves behind the member filters");
        let outcome = gated
            .dispatch_resolved_with_context(read, &context, &plan)
            .await
            .expect("a declared read dispatches behind the member filters");
        assert!(!outcome.result.is_error);

        // Refused before anything runs: the tool of a source the allowlist
        // hides, and the mutating profile tool that won `host_read`.
        let hidden = gated
            .dispatch_with_context(call("blocked_read", &args), &context)
            .await
            .expect_err("a hidden MCP tool stays refused");
        assert_eq!(hidden, ToolError::not_found("blocked_read"));
        let shadowing = gated
            .dispatch_with_context(call("host_read", &args), &context)
            .await
            .expect_err("a mutating profile tool stays refused under read-only");
        assert_eq!(shadowing, ToolError::access_denied("host_read"));
        assert_eq!(leaf.entered_calls(), [("allowed_read".to_string(), true)]);
    }
}
