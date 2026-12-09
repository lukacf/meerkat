//! A construction's tools as its host's tool discovery choice offers them.
//!
//! A session leaves the tools that may wait behind the deferred tool catalog
//! out of its model requests until the model has loaded them. The host of a
//! build can say otherwise (`AgentBuildConfig::tool_discovery`, which a mob's
//! member build sets from the `tools.discovery` sub-table of the member's
//! role):
//!
//! - **mode `inline`**: nothing waits. Every tool is offered as one that
//!   never waits, which is what a pin of every tool gives, and the catalog
//!   stays as exact as the dispatcher under the layer reports it. What
//!   reads an exact catalog beside the deferred catalog (the live bridge's
//!   policy check, the refusal of a call of a catalogued tool, a host's
//!   catalog view) therefore answers as it does without the choice. No
//!   catalog control tool is composed for such a build, also while a source
//!   is still connecting ([`composes_catalog_control_plane`]).
//! - **pinned names**: a pinned tool's catalog entry is one that never
//!   waits. The rest of the tools that may wait are left to the catalog's
//!   own rule, which reads a pinned tool as one that never waits: it defers
//!   what is left only when that is worth deferring, and it mounts its
//!   control tools when a tool waits or a source may still bring one.
//!
//! The choice decides how a tool is offered and nothing about who may use
//! it. The layer adds no tool, removes none and answers no call itself:
//! the tool filters, the execution policy and the grant gate read the same
//! names as without it, so a tool the session may not use stays hidden and
//! refused.
//!
//! What a listing costs: the layer asks the dispatcher under it once for
//! each list it is asked for ([`AgentToolDispatcher::tools`],
//! [`AgentToolDispatcher::tool_catalog`]), and no other method of it lists.
//! How a tool is offered is no part of its execution contract, so a tool's
//! binding, the resolution of a call's plan and its validation are the
//! dispatcher's under it, unread and unchanged.
//!
//! A gate above the layer reads the catalog entry the layer offers. The
//! execution gate, which the factory mounts outermost for a build with a
//! tool policy, a dispatch admission or a grant gate, answers a tool's
//! binding from that entry. In such a build a tool the choice keeps inline
//! therefore has another binding, and another declaration digest, than
//! without the choice, and an approval held for a call of it across a
//! change of the choice is withdrawn and asked again. In a build without
//! such a gate the tool's binding is the same with and without the choice.
//!
//! A build whose host states neither is not wrapped: [`offered_by`] hands
//! back the dispatcher it was given.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::agent::{
    BindOutcome, DispatcherCapabilities, OpsLifecycleBindError, ToolDispatchContext,
};
use meerkat_core::error::ToolError;
use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
use meerkat_core::types::{ToolCallView, ToolDef};
use meerkat_core::{
    AgentToolDispatcher, ToolCatalogCapabilities, ToolCatalogDeferredEligibility, ToolCatalogEntry,
    ToolDiscovery, ToolNameSet, ToolPlaneClass,
};
use meerkat_tools::CatalogControlDispatcher;

/// The tools a host's choice keeps inline.
#[derive(Clone)]
enum Inline {
    /// Mode `inline`: every tool.
    Everything,
    /// The pinned names.
    Named(ToolNameSet),
}

/// `tools` as `discovery` offers them. Mode `inline` keeps every tool inline
/// (pinned names then add nothing); otherwise the pinned names are kept
/// inline while the rest may wait. A choice that is neither (the default,
/// which states nothing, and mode `deferred` with no pinned name) changes
/// nothing about how a tool is offered here, and `tools` itself is returned:
/// such a build has no layer on its path.
pub(crate) fn offered_by(
    tools: Arc<dyn AgentToolDispatcher>,
    discovery: &ToolDiscovery,
) -> Arc<dyn AgentToolDispatcher> {
    let inline = if discovery.keeps_every_tool_inline() {
        Inline::Everything
    } else if !discovery.inline.is_empty() {
        Inline::Named(discovery.inline.clone())
    } else {
        return tools;
    };
    Arc::new(InlineByChoice {
        inner: tools,
        inline,
    })
}

/// Whether the catalog's control tools, and the guidance for them, are
/// composed over `tools` for a build whose host states `discovery`. Under
/// mode `inline` they never are: nothing waits, so there is nothing for them
/// to find or load, and the tools of a source that is still connecting are
/// sent once it has connected. The catalog's own rule would compose them for
/// an exact catalog with such a source, so the build asks here. Every other
/// choice leaves the answer to that rule.
pub(crate) fn composes_catalog_control_plane(
    discovery: &ToolDiscovery,
    tools: &dyn AgentToolDispatcher,
) -> bool {
    !discovery.keeps_every_tool_inline() && CatalogControlDispatcher::should_compose_for(tools)
}

/// `inner` with the tools the host's choice keeps inline offered as tools
/// that never wait. It reads `inner` at every call, so a tool that arrives
/// later (an MCP server that connects, a host tool published between turns)
/// is offered by the same rule when it arrives.
struct InlineByChoice {
    inner: Arc<dyn AgentToolDispatcher>,
    inline: Inline,
}

impl InlineByChoice {
    fn keeps_inline(&self, name: &str) -> bool {
        match &self.inline {
            Inline::Everything => true,
            Inline::Named(names) => names.contains(name),
        }
    }

    /// `entry` as this construction offers it. Only a session tool that may
    /// wait changes; a control tool and a tool that never waits are theirs.
    fn offered(&self, entry: &ToolCatalogEntry) -> ToolCatalogEntry {
        let mut entry = entry.clone();
        if entry.plane == ToolPlaneClass::Session && self.keeps_inline(entry.tool.name.as_str()) {
            entry.deferred_eligibility = ToolCatalogDeferredEligibility::InlineOnly;
        }
        entry
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for InlineByChoice {
    /// One ask of `inner`.
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.inner.tools()
    }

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

    /// The layer adds no name and removes none, so the catalog is exact
    /// exactly when `inner`'s is, under either choice. With pinned names
    /// the rest of the report is `inner`'s too. Mode `inline` reports that
    /// the catalog's control tools will never be needed: nothing waits, so
    /// there is nothing for them to find or load.
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        let inner = self.inner.tool_catalog_capabilities();
        match &self.inline {
            Inline::Everything => ToolCatalogCapabilities {
                exact_catalog: inner.exact_catalog,
                may_require_catalog_control_plane: false,
            },
            Inline::Named(_) => inner,
        }
    }

    /// One ask of `inner`: its entries, each as this construction offers it.
    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.inner
            .tool_catalog()
            .iter()
            .map(|entry| self.offered(entry))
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

    /// `inner`'s, as it is: the layer answers a tool's binding with the
    /// binding of the dispatcher under it, and opens no listing for it (the
    /// trait's default would list this construction's catalog). A gate
    /// above the layer that answers a binding from the catalog entry it is
    /// offered, as the factory's execution gate does, reads the entry this
    /// layer offers: there a tool the choice keeps inline has another
    /// binding than without the choice.
    fn execution_binding_fingerprint(
        &self,
        tool_name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        self.inner.execution_binding_fingerprint(tool_name)
    }

    /// `inner`'s, as it is: the layer changes neither whether a tool can be
    /// called nor its execution contract, and opens no listing.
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

    /// `inner`'s, as it is, for the same reason.
    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), meerkat_core::ToolExecutionResolutionError> {
        self.inner
            .validate_resolved_execution_plan(call, resolution_context, plan)
    }

    /// The sources that are still connecting are `inner`'s in every case:
    /// what a pending source may still provide is read from here by more
    /// than the deferred catalog (the grant gate's build check, for one).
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
        owner_bridge_session_id: meerkat_core::SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let wrapper = Arc::new(InlineByChoice {
            inner: outcome.into_dispatcher(),
            inline: owned.inline,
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use meerkat_core::types::{ToolProvenance, ToolSourceKind};
    use meerkat_core::{ToolDiscoveryMode, ToolDispatchOutcome};

    /// A source of two tools that may wait, one that never waits and one
    /// control tool, with an exact catalog and one source still connecting.
    /// It counts how often it is asked for its tools and for its catalog.
    #[derive(Default)]
    struct Source {
        tools_asks: AtomicUsize,
        catalog_asks: AtomicUsize,
    }

    impl Source {
        /// The asks so far, of the tools and of the catalog.
        fn asks(&self) -> (usize, usize) {
            (
                self.tools_asks.load(Ordering::SeqCst),
                self.catalog_asks.load(Ordering::SeqCst),
            )
        }
    }

    fn source() -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: "desk".into(),
            artifact: None,
        }
    }

    fn tool(name: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef::new(
            name,
            format!("tool {name}"),
            serde_json::json!({"type": "object"}),
        ))
    }

    #[async_trait]
    impl AgentToolDispatcher for Source {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.tools_asks.fetch_add(1, Ordering::SeqCst);
            vec![tool("waits_a"), tool("waits_b"), tool("never_waits")].into()
        }

        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: true,
            }
        }

        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            self.catalog_asks.fetch_add(1, Ordering::SeqCst);
            vec![
                ToolCatalogEntry::session_deferred(tool("waits_a"), true, source()),
                ToolCatalogEntry::session_deferred(tool("waits_b"), false, source()),
                ToolCatalogEntry::session_inline(tool("never_waits"), true),
                ToolCatalogEntry::control_inline(tool("control"), true),
            ]
            .into()
        }

        fn pending_catalog_sources(&self) -> Arc<[String]> {
            vec!["slow-server".to_string()].into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolDispatchOutcome::sync_result(
                meerkat_core::types::ToolResult::new(
                    call.id.to_string(),
                    format!("ran {}", call.name),
                    false,
                ),
            ))
        }
    }

    fn choice(mode: Option<ToolDiscoveryMode>, pinned: &[&str]) -> ToolDiscovery {
        let mut discovery = ToolDiscovery::with_mode(mode);
        discovery.inline = pinned.iter().copied().collect();
        discovery
    }

    fn offered(mode: Option<ToolDiscoveryMode>, pinned: &[&str]) -> Arc<dyn AgentToolDispatcher> {
        offered_by(Arc::new(Source::default()), &choice(mode, pinned))
    }

    /// What the catalog says of each entry: its name, whether it may wait,
    /// and whether it can be called now.
    fn catalog_of(dispatcher: &dyn AgentToolDispatcher) -> Vec<(String, bool, bool)> {
        dispatcher
            .tool_catalog()
            .iter()
            .map(|entry| {
                (
                    entry.tool.name.to_string(),
                    matches!(
                        entry.deferred_eligibility,
                        ToolCatalogDeferredEligibility::DeferredEligible { .. }
                    ),
                    entry.currently_callable(),
                )
            })
            .collect()
    }

    fn row(name: &str, may_wait: bool, callable: bool) -> (String, bool, bool) {
        (name.to_string(), may_wait, callable)
    }

    fn names(tools: Arc<[Arc<ToolDef>]>) -> Vec<String> {
        tools.iter().map(|tool| tool.name.to_string()).collect()
    }

    /// A build whose host states nothing, or only mode `deferred`, has no
    /// layer on its path: the dispatcher handed back is the very one that
    /// was given.
    #[test]
    fn a_choice_that_keeps_nothing_inline_hands_back_the_same_dispatcher() {
        for discovery in [
            ToolDiscovery::default(),
            choice(Some(ToolDiscoveryMode::Deferred), &[]),
        ] {
            let given: Arc<dyn AgentToolDispatcher> = Arc::new(Source::default());
            let back = offered_by(Arc::clone(&given), &discovery);
            assert!(
                Arc::ptr_eq(&given, &back),
                "{discovery:?}: the same dispatcher, not a layer over it"
            );
        }
        for discovery in [
            choice(Some(ToolDiscoveryMode::Inline), &[]),
            choice(None, &["waits_a"]),
            choice(Some(ToolDiscoveryMode::Deferred), &["waits_a"]),
        ] {
            let given: Arc<dyn AgentToolDispatcher> = Arc::new(Source::default());
            let back = offered_by(Arc::clone(&given), &discovery);
            assert!(
                !Arc::ptr_eq(&given, &back),
                "{discovery:?}: a choice that keeps a tool inline is applied"
            );
        }
    }

    #[test]
    fn a_pinned_tool_never_waits_and_every_other_entry_is_its_sources() {
        for mode in [None, Some(ToolDiscoveryMode::Deferred)] {
            assert_eq!(
                catalog_of(offered(mode, &["waits_a"]).as_ref()),
                vec![
                    row("waits_a", false, true),
                    row("waits_b", true, false),
                    row("never_waits", false, true),
                    row("control", false, true),
                ],
                "{mode:?}: the pin changes whether its tool may wait, and nothing else"
            );
        }
        assert_eq!(
            catalog_of(offered(None, &["waits_b"]).as_ref())[1],
            row("waits_b", false, false),
            "a pinned tool that cannot be called now still cannot"
        );
    }

    #[test]
    fn a_pin_adds_no_tool_and_removes_none() {
        let dispatcher = offered(None, &["waits_a", "no_such_tool", "never_waits", "control"]);
        let source = Source::default();
        assert_eq!(names(dispatcher.tools()), names(source.tools()));
        assert_eq!(
            catalog_of(dispatcher.as_ref()),
            vec![
                row("waits_a", false, true),
                row("waits_b", true, false),
                row("never_waits", false, true),
                row("control", false, true),
            ],
            "a name no tool carries pins nothing, and a tool that never waits is unchanged"
        );
        assert_eq!(
            dispatcher.tool_catalog_capabilities(),
            source.tool_catalog_capabilities(),
            "with pinned names the catalog is as exact as its source's"
        );
        assert_eq!(
            dispatcher.pending_catalog_sources(),
            source.pending_catalog_sources()
        );
    }

    /// A source that reports no exact catalog: the trait's defaults.
    struct Loose;

    #[async_trait]
    impl AgentToolDispatcher for Loose {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            vec![tool("loose")].into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolDispatchOutcome::sync_result(
                meerkat_core::types::ToolResult::new(
                    call.id.to_string(),
                    format!("ran {}", call.name),
                    false,
                ),
            ))
        }
    }

    /// Mode `inline` does not make a catalog exact either: a build with a
    /// source that reports none stays in that form.
    #[test]
    fn mode_inline_leaves_a_catalog_that_is_not_exact_as_it_is() {
        let discovery = choice(Some(ToolDiscoveryMode::Inline), &[]);
        let dispatcher = offered_by(Arc::new(Loose), &discovery);
        assert_eq!(
            dispatcher.tool_catalog_capabilities(),
            ToolCatalogCapabilities {
                exact_catalog: false,
                may_require_catalog_control_plane: false,
            }
        );
        assert!(!composes_catalog_control_plane(
            &discovery,
            dispatcher.as_ref()
        ));
    }

    /// Mode `inline`: every session tool is offered as one that never waits,
    /// the catalog stays exact, no control tool is composed for the build
    /// although a source is still connecting, and that source is still
    /// reported as connecting.
    #[test]
    fn mode_inline_offers_every_tool_as_one_that_never_waits_and_asks_for_no_control_tools() {
        let source = Source::default();
        for pinned in [&[][..], &["waits_a"][..]] {
            let dispatcher = offered(Some(ToolDiscoveryMode::Inline), pinned);
            assert_eq!(names(dispatcher.tools()), names(source.tools()));
            assert_eq!(
                catalog_of(dispatcher.as_ref()),
                vec![
                    row("waits_a", false, true),
                    row("waits_b", false, false),
                    row("never_waits", false, true),
                    row("control", false, true),
                ],
                "{pinned:?}: nothing may wait; what can be called now is unchanged"
            );
            assert_eq!(
                dispatcher.tool_catalog_capabilities(),
                ToolCatalogCapabilities {
                    exact_catalog: true,
                    may_require_catalog_control_plane: false,
                },
                "{pinned:?}: the catalog stays exact and never needs the control tools"
            );
            let discovery = choice(Some(ToolDiscoveryMode::Inline), pinned);
            assert!(
                !composes_catalog_control_plane(&discovery, dispatcher.as_ref()),
                "{pinned:?}: no control tool is composed for a build where nothing waits"
            );
            assert!(
                meerkat_core::should_compose_tool_catalog_control_plane(dispatcher.as_ref()),
                "{pinned:?}: the catalog's own rule would compose them while a source \
                 connects, which is why the build asks through its host's choice"
            );
            assert_eq!(
                dispatcher.pending_catalog_sources(),
                source.pending_catalog_sources(),
                "{pinned:?}: the connecting source is still reported"
            );
        }
        // The source itself, and the same source with a pin, are given them.
        assert!(composes_catalog_control_plane(
            &ToolDiscovery::default(),
            &source
        ));
        assert!(composes_catalog_control_plane(
            &choice(None, &["waits_a"]),
            offered(None, &["waits_a"]).as_ref()
        ));
    }

    #[tokio::test]
    async fn a_call_reaches_the_source_whatever_the_choice() {
        for dispatcher in [
            offered(None, &["waits_a"]),
            offered(Some(ToolDiscoveryMode::Inline), &[]),
        ] {
            for name in ["waits_a", "waits_b"] {
                let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
                dispatcher
                    .dispatch(ToolCallView {
                        id: "call-1",
                        name,
                        args: &args,
                    })
                    .await
                    .map(|_| ())
                    .expect("the source answers");
            }
        }
    }

    /// What a listing costs. The layer asks its source once for the list it
    /// is asked for, and the methods that the trait would answer from a
    /// listing of the layer's own catalog (a tool's binding, a plan and its
    /// validation) go to the source as they are: the source answers each as
    /// it would without the layer, and the layer lists nothing for them.
    #[test]
    fn the_layer_asks_its_source_once_for_a_list_and_lists_nothing_else() {
        for discovery in [
            choice(None, &["waits_a"]),
            choice(Some(ToolDiscoveryMode::Inline), &[]),
        ] {
            let source = Arc::new(Source::default());
            let dispatcher = offered_by(source.clone(), &discovery);
            assert_eq!(
                source.asks(),
                (0, 0),
                "{discovery:?}: applying a choice lists nothing"
            );

            let _ = dispatcher.tools();
            assert_eq!(
                source.asks(),
                (1, 0),
                "{discovery:?}: one ask for the tools"
            );
            let _ = dispatcher.tool_catalog();
            assert_eq!(
                source.asks(),
                (1, 1),
                "{discovery:?}: one ask for the catalog"
            );
            let _ = dispatcher.tool_catalog_capabilities();
            let _ = dispatcher.pending_catalog_sources();
            assert_eq!(
                source.asks(),
                (1, 1),
                "{discovery:?}: neither of these lists"
            );

            // The binding of a tool is the source's own answer. The source
            // of this row answers it from one listing of its catalog (the
            // trait's default), so one ask more, and the same binding as
            // the source gives without the layer, whatever the choice.
            let through_the_layer = dispatcher.execution_binding_fingerprint("waits_a").unwrap();
            assert_eq!(
                source.asks(),
                (1, 2),
                "{discovery:?}: the layer opened no listing of its own for a binding"
            );
            assert_eq!(
                through_the_layer,
                source.execution_binding_fingerprint("waits_a").unwrap(),
                "{discovery:?}: a tool's binding is the same with and without the choice"
            );
            assert!(matches!(
                dispatcher.execution_binding_fingerprint("no_such_tool"),
                Err(meerkat_core::ToolExecutionResolutionError::NotFound { .. })
            ));
        }
    }

    /// A tool's binding at the root of a build, with and without a choice
    /// that keeps the tool inline. With nothing above the layer the binding
    /// is the source's own. Under the execution gate, which the factory
    /// mounts outermost for a build with a tool policy, a dispatch admission
    /// or a grant gate, a binding is answered from the catalog entry the
    /// gate is offered: a tool the choice keeps inline is another binding
    /// there than without the choice, and a tool the choice leaves as it is
    /// is the same binding.
    #[test]
    fn under_the_execution_gate_a_tool_kept_inline_is_another_binding_than_without_the_choice() {
        fn gated(tools: Arc<dyn AgentToolDispatcher>) -> Arc<dyn AgentToolDispatcher> {
            Arc::new(meerkat_core::ExecutionPolicyGatedDispatcher::new(
                tools,
                meerkat_core::ToolExecutionPolicy::unrestricted(),
            ))
        }
        fn binding(
            dispatcher: &Arc<dyn AgentToolDispatcher>,
            name: &str,
        ) -> meerkat_core::EphemeralToolBindingFingerprint {
            dispatcher.execution_binding_fingerprint(name).unwrap()
        }
        let plain: Arc<dyn AgentToolDispatcher> = Arc::new(Source::default());
        let plain_gated = gated(Arc::new(Source::default()));
        for discovery in [
            choice(None, &["waits_a"]),
            choice(Some(ToolDiscoveryMode::Inline), &[]),
        ] {
            let chosen = offered_by(Arc::new(Source::default()), &discovery);
            assert_eq!(
                binding(&chosen, "waits_a"),
                binding(&plain, "waits_a"),
                "{discovery:?}: with no gate above, the binding is the source's"
            );
            let chosen_gated = gated(offered_by(Arc::new(Source::default()), &discovery));
            assert_ne!(
                binding(&chosen_gated, "waits_a"),
                binding(&plain_gated, "waits_a"),
                "{discovery:?}: under the gate, a tool the choice keeps inline is another binding"
            );
            assert_eq!(
                binding(&chosen_gated, "never_waits"),
                binding(&plain_gated, "never_waits"),
                "{discovery:?}: a tool that never waited is the same binding"
            );
        }
    }
}
