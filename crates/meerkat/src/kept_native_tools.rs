//! A gated construction's tools without the native tools its host does not
//! keep.
//!
//! A host that records the tool surface of what it builds (an installed
//! application's host records each member's) refuses a construction that
//! shows a tool its record does not name. A runtime that mounts one native
//! tool more than the record names would therefore build something the host
//! has to refuse. Such a host names the native tools it keeps
//! ([`meerkat_core::ToolSurfaceGate::mounted_native_tools`]), and the
//! construction is finished with [`KeptNativeTools`] over everything it
//! composed: a tool of one of the runtime's own families that the host did
//! not name is absent from the tools, from the catalog and from dispatch.
//!
//! What the host itself supplies is never left out here: a callback tool, a
//! registered bundle's tool, an MCP server's tool, and a tool that states no
//! provenance. Those stay for the host's own checks to judge. Neither are
//! the runtime's control tools for a deferred catalog and for tool grants:
//! they exist because of how the construction is composed, not because the
//! runtime gained a tool.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::agent::{
    BindOutcome, DispatcherCapabilities, OpsLifecycleBindError, ToolDispatchContext,
};
use meerkat_core::error::ToolError;
use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
use meerkat_core::types::{ToolCallView, ToolDef, ToolSourceKind};
use meerkat_core::{AgentToolDispatcher, ToolNameSet};

/// The log target of the warning a gated construction logs when it is
/// composed without native tools its configuration mounts, because its
/// host's recorded tool surface does not name them. One warning per
/// construction, with the session and the names left out.
pub(crate) const LEFT_OUT_LOG_TARGET: &str = "meerkat::tools::left_out";

/// Whether `kind` is one of the runtime's own tool families: the tools a
/// runtime mounts by itself, which a later runtime may mount more of. The
/// other kinds are tools a host supplies. The match is exhaustive on
/// purpose: a new source kind has to say which of the two it is.
fn is_runtime_family(kind: &ToolSourceKind) -> bool {
    match kind {
        ToolSourceKind::Builtin
        | ToolSourceKind::Shell
        | ToolSourceKind::Comms
        | ToolSourceKind::Memory
        | ToolSourceKind::Schedule
        | ToolSourceKind::WorkGraph
        | ToolSourceKind::Mob => true,
        ToolSourceKind::Callback | ToolSourceKind::Mcp | ToolSourceKind::RustBundle => false,
    }
}

/// The runtime's control tools, which are of the builtin kind and are never
/// left out: the deferred catalog's search and load, and the grant request.
fn is_runtime_control_tool(name: &str) -> bool {
    name == meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME
        || name == meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME
        || name == meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL
}

/// Whether a construction whose host keeps `kept` is composed without
/// `tool`: it is of a runtime family, it is no control tool, and the host did
/// not name it.
pub(crate) fn host_leaves_out(kept: &ToolNameSet, tool: &ToolDef) -> bool {
    let Some(provenance) = &tool.provenance else {
        return false;
    };
    is_runtime_family(&provenance.kind)
        && !is_runtime_control_tool(tool.name.as_str())
        && !kept.contains(tool.name.as_str())
}

/// The names `dispatcher` shows now that a host keeping `kept` leaves out,
/// sorted: what [`KeptNativeTools`] over it will not show.
pub(crate) fn names_left_out(
    dispatcher: &dyn AgentToolDispatcher,
    kept: &ToolNameSet,
) -> Vec<String> {
    let mut names: Vec<String> = dispatcher
        .tool_catalog()
        .iter()
        .map(|entry| &entry.tool)
        .chain(dispatcher.tools().iter())
        .filter(|tool| host_leaves_out(kept, tool))
        .map(|tool| tool.name.to_string())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// `dispatcher` as a construction shows it whose host keeps `kept`: without
/// the native tools the host does not keep, or itself where the host named
/// no set. For a read that is taken before the construction's last tool is
/// composed: the system prompt's guidance for tools that are composed.
pub(crate) fn as_kept_by(
    dispatcher: &Arc<dyn AgentToolDispatcher>,
    kept: Option<&ToolNameSet>,
) -> Arc<dyn AgentToolDispatcher> {
    match kept {
        Some(kept) => Arc::new(KeptNativeTools::new(Arc::clone(dispatcher), kept.clone())),
        None => Arc::clone(dispatcher),
    }
}

/// `inner` without the native tools its construction's host does not keep.
/// It reads `inner` at every call, so a tool that arrives later (an MCP
/// server that connects, a host tool published between turns) is judged
/// when it arrives, by the same rule.
pub(crate) struct KeptNativeTools {
    inner: Arc<dyn AgentToolDispatcher>,
    kept: ToolNameSet,
}

impl KeptNativeTools {
    pub(crate) fn new(inner: Arc<dyn AgentToolDispatcher>, kept: ToolNameSet) -> Self {
        Self { inner, kept }
    }

    /// Whether the tool `inner` shows under `name` is left out. A name the
    /// host keeps is answered without reading `inner`.
    fn leaves_out(&self, name: &str) -> bool {
        if self.kept.contains(name) {
            return false;
        }
        if let Some(entry) = self
            .inner
            .tool_catalog()
            .iter()
            .find(|entry| entry.tool.name == name)
        {
            return host_leaves_out(&self.kept, &entry.tool);
        }
        self.inner
            .tools()
            .iter()
            .find(|tool| tool.name == name)
            .is_some_and(|tool| host_leaves_out(&self.kept, tool))
    }

    fn not_found(name: &str) -> meerkat_core::ToolExecutionResolutionError {
        meerkat_core::ToolExecutionResolutionError::NotFound {
            tool_name: name.to_string(),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for KeptNativeTools {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner
            .tools()
            .iter()
            .filter(|tool| !host_leaves_out(&self.kept, tool))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        if self.leaves_out(source_tool) {
            return Err(ToolError::not_found(source_tool));
        }
        let resolution = self
            .inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        if let meerkat_core::tool_application::ToolApplicationResolution::Call { name, .. } =
            &resolution
            && self.leaves_out(name)
        {
            return Err(ToolError::not_found(name));
        }
        Ok(resolution)
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner
            .tool_catalog()
            .iter()
            .filter(|entry| !host_leaves_out(&self.kept, &entry.tool))
            .cloned()
            .collect::<Vec<_>>()
            .into()
    }

    /// The owner's mutation class; a name left out stays `Unknown`.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if self.leaves_out(tool_name) {
            return meerkat_core::ToolMutationClass::Unknown;
        }
        self.inner.tool_mutation_class(tool_name)
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(tool_name)
    }

    /// The owner's review entry support; a name left out stays `Unsupported`.
    fn review_entry_support(
        &self,
        tool_name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        if self.leaves_out(tool_name) {
            return meerkat_core::approval::review::ReviewEntrySupport::Unsupported;
        }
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
        if self.leaves_out(tool_name) {
            return Err(Self::not_found(tool_name));
        }
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| Self::not_found(tool_name))?;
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
        if self.leaves_out(call.name) {
            return Err(Self::not_found(call.name));
        }
        self.inner
            .resolve_execution_plan(call, dispatch_context, resolution_context)
    }

    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), meerkat_core::ToolExecutionResolutionError> {
        if self.leaves_out(call.name) {
            return Err(Self::not_found(call.name));
        }
        self.inner
            .validate_resolved_execution_plan(call, resolution_context, plan)
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    fn adjudicates_tool_grants(&self) -> bool {
        self.inner.adjudicates_tool_grants()
    }

    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if self.leaves_out(call.name) {
            return Err(ToolError::not_found(call.name));
        }
        self.inner.dispatch(call).await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if self.leaves_out(call.name) {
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
        if self.leaves_out(call.name) {
            return Err(ToolError::not_found(call.name));
        }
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
        owner_bridge_session_id: meerkat_core::SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let wrapper = Arc::new(KeptNativeTools {
            inner: outcome.into_dispatcher(),
            kept: owned.kept,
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
        authority: Option<Arc<std::sync::RwLock<meerkat_core::service::MobToolAuthorityContext>>>,
    ) {
        self.inner.bind_session_mob_tool_authority(authority);
    }

    fn observes_bindings_only(&self) -> bool {
        self.inner.observes_bindings_only()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::types::{ToolProvenance, ToolResult};
    use serde_json::value::RawValue;

    /// Lists the tools it was given and runs every one of them.
    struct Lists(std::sync::Mutex<Vec<Arc<ToolDef>>>);

    impl Lists {
        fn of(tools: Vec<ToolDef>) -> Arc<Self> {
            Arc::new(Self(std::sync::Mutex::new(
                tools.into_iter().map(Arc::new).collect(),
            )))
        }

        fn gain(&self, tool: ToolDef) {
            self.0.lock().unwrap().push(Arc::new(tool));
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for Lists {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.lock().unwrap().clone().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
            if !self.tools().iter().any(|tool| tool.name == call.name) {
                return Err(ToolError::not_found(call.name));
            }
            Ok(meerkat_core::ToolDispatchOutcome::from(ToolResult::new(
                call.id.to_string(),
                format!("ran {}", call.name),
                false,
            )))
        }
    }

    fn tool(name: &str, kind: Option<ToolSourceKind>) -> ToolDef {
        let tool = ToolDef::new(name, name, serde_json::json!({"type": "object"}));
        match kind {
            Some(kind) => tool.with_provenance(ToolProvenance::new(kind, "source")),
            None => tool,
        }
    }

    fn kept(names: &[&str]) -> ToolNameSet {
        names.iter().copied().collect()
    }

    fn names(tools: &[Arc<ToolDef>]) -> Vec<String> {
        let mut names: Vec<String> = tools.iter().map(|tool| tool.name.to_string()).collect();
        names.sort_unstable();
        names
    }

    async fn runs(dispatcher: &dyn AgentToolDispatcher, name: &str) -> Result<(), ToolError> {
        let args = RawValue::from_string("{}".to_string()).unwrap();
        dispatcher
            .dispatch(ToolCallView {
                id: "call-1",
                name,
                args: &args,
            })
            .await
            .map(|_| ())
    }

    /// Every runtime family is narrowed by the host's set and nothing else
    /// is: a host's callback tool, a registered bundle's tool, an MCP
    /// server's tool and a tool without provenance stay whatever the set
    /// names, and so do the runtime's control tools, which are builtins.
    #[tokio::test]
    async fn the_hosts_set_narrows_the_runtime_families_and_nothing_else() {
        let families = [
            ("builtin_tool", ToolSourceKind::Builtin),
            ("shell_tool", ToolSourceKind::Shell),
            ("comms_tool", ToolSourceKind::Comms),
            ("memory_tool", ToolSourceKind::Memory),
            ("schedule_tool", ToolSourceKind::Schedule),
            ("workgraph_tool", ToolSourceKind::WorkGraph),
            ("mob_tool", ToolSourceKind::Mob),
        ];
        let host_supplied = [
            ("callback_tool", Some(ToolSourceKind::Callback)),
            ("mcp_tool", Some(ToolSourceKind::Mcp)),
            ("bundle_tool", Some(ToolSourceKind::RustBundle)),
            ("unowned_tool", None),
        ];
        let control = [
            meerkat_core::tool_catalog::TOOL_CATALOG_SEARCH_NAME,
            meerkat_core::tool_catalog::TOOL_CATALOG_LOAD_NAME,
            meerkat_core::tool_grant::REQUEST_TOOL_GRANT_TOOL,
        ];
        let mut composed: Vec<ToolDef> = families
            .iter()
            .map(|(name, kind)| tool(name, Some(kind.clone())))
            .collect();
        composed.extend(
            host_supplied
                .iter()
                .map(|(name, kind)| tool(name, kind.clone())),
        );
        composed.extend(
            control
                .iter()
                .map(|name| tool(name, Some(ToolSourceKind::Builtin))),
        );
        let inner = Lists::of(composed);

        // A host that names nothing keeps no tool of a runtime family.
        let none = KeptNativeTools::new(inner.clone(), kept(&[]));
        let mut expected: Vec<String> = host_supplied
            .iter()
            .map(|(name, _)| (*name).to_string())
            .chain(control.iter().map(|name| (*name).to_string()))
            .collect();
        expected.sort_unstable();
        assert_eq!(names(&none.tools()), expected);
        let catalog: Vec<Arc<ToolDef>> = none
            .tool_catalog()
            .iter()
            .map(|entry| Arc::clone(&entry.tool))
            .collect();
        assert_eq!(names(&catalog), expected, "the catalog is narrowed alike");
        let mut left_out: Vec<String> = families
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect();
        left_out.sort_unstable();
        assert_eq!(names_left_out(inner.as_ref(), &kept(&[])), left_out);

        // A tool left out is not found, at resolution and at dispatch; a
        // tool the host supplies runs.
        for (name, _) in &families {
            assert!(
                matches!(runs(&none, name).await, Err(ToolError::NotFound { .. })),
                "{name} is left out"
            );
            assert!(
                matches!(
                    none.execution_binding_fingerprint(name),
                    Err(meerkat_core::ToolExecutionResolutionError::NotFound { .. })
                ),
                "{name} has no binding"
            );
        }
        for (name, _) in &host_supplied {
            assert!(runs(&none, name).await.is_ok(), "{name} runs");
        }

        // A host that names every runtime tool leaves nothing out.
        let every: Vec<&str> = families.iter().map(|(name, _)| *name).collect();
        let all = KeptNativeTools::new(inner.clone(), kept(&every));
        assert_eq!(names(&all.tools()), names(&inner.tools()));
        assert!(names_left_out(inner.as_ref(), &kept(&every)).is_empty());
        for (name, _) in &families {
            assert!(runs(&all, name).await.is_ok(), "{name} runs");
        }
    }

    /// The set judges by name. A tool the host supplies under a name the
    /// runtime also uses is kept as the host's tool, and a runtime tool is
    /// kept when the host named it, whatever kind the host recorded under
    /// that name: the host's own check then judges the identity.
    #[tokio::test]
    async fn a_name_the_host_keeps_is_kept_whatever_supplies_it() {
        let inner = Lists::of(vec![
            tool("peers", Some(ToolSourceKind::Comms)),
            tool("send_message", Some(ToolSourceKind::Callback)),
        ]);
        let narrowed = KeptNativeTools::new(inner.clone(), kept(&["peers"]));
        assert_eq!(names(&narrowed.tools()), ["peers", "send_message"]);
        let none = KeptNativeTools::new(inner, kept(&[]));
        assert_eq!(
            names(&none.tools()),
            ["send_message"],
            "the host's own tool stays; the runtime's is left out"
        );
    }

    /// The wrapper reads its inner dispatcher at every call: a tool that
    /// arrives after the construction is judged by the same rule.
    #[tokio::test]
    async fn a_tool_that_arrives_later_is_judged_when_it_arrives() {
        let inner = Lists::of(vec![tool("peers", Some(ToolSourceKind::Comms))]);
        let narrowed = KeptNativeTools::new(inner.clone(), kept(&["peers"]));
        assert_eq!(names(&narrowed.tools()), ["peers"]);

        inner.gain(tool("later_mcp_tool", Some(ToolSourceKind::Mcp)));
        inner.gain(tool("later_native_tool", Some(ToolSourceKind::Memory)));
        assert_eq!(names(&narrowed.tools()), ["later_mcp_tool", "peers"]);
        assert!(runs(&narrowed, "later_mcp_tool").await.is_ok());
        assert!(matches!(
            runs(&narrowed, "later_native_tool").await,
            Err(ToolError::NotFound { .. })
        ));
    }
}
