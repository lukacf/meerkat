//! CommsToolDispatcher - Implements AgentToolDispatcher for comms tools.

use crate::mcp::tools::{
    RuntimeCommsCommandHandle, ToolContext, comms_tool_operation_target,
    comms_tool_unavailable_reason, handle_tools_call_typed, tools_list,
};
use crate::{Router, TrustedPeersView};
use async_trait::async_trait;
use meerkat_core::AgentToolDispatcher;
use meerkat_core::ToolCallArguments;
use meerkat_core::ToolCallability;
use meerkat_core::ToolCatalogCapabilities;
use meerkat_core::ToolCatalogEntry;
use meerkat_core::ToolDispatchContext;
use meerkat_core::ToolDispatchOutcome;
use meerkat_core::ToolOperationTarget;
use meerkat_core::agent::ExternalToolUpdate;
use meerkat_core::error::ToolError;
use meerkat_core::types::{ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_COMMS_EXECUTION_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

/// The execution owner of the comms tools. Every comms plan it resolves
/// carries its witness with the call's typed operation target
/// ([`comms_tool_operation_target`]): the one peer a delivery reaches, or
/// the session's trusted-peer directory. A plan dispatches only when this
/// same owner resolved it for exactly the call's current target and
/// binding, so a plan resolved for one peer never delivers to another.
/// Governed work also delivers only when its prepared authorization carries
/// exactly that target ([`Self::require_authorized_target`]), whichever
/// dispatcher resolved the plan.
#[derive(Debug)]
pub struct CommsExecutionAuthority {
    key: String,
}

impl Default for CommsExecutionAuthority {
    fn default() -> Self {
        Self::new()
    }
}

impl CommsExecutionAuthority {
    pub fn new() -> Self {
        Self {
            key: format!(
                "comms-tools:{}",
                NEXT_COMMS_EXECUTION_AUTHORITY_ID.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    /// Resolve the plan of the comms tool `call` with this owner's witness
    /// for `binding`, carrying the call's typed operation target.
    ///
    /// # Errors
    /// The tool is unavailable without runtime command authority, or the
    /// call names no single addressee (`InvalidArguments`, with the reason
    /// the handler itself gives).
    pub fn resolve_plan(
        &self,
        tool_context: &ToolContext,
        call: ToolCallView<'_>,
        binding: meerkat_core::EphemeralToolBindingFingerprint,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if let Some(reason) = callability_for_context(tool_context, call.name).unavailable_reason()
        {
            return Err(meerkat_core::ToolExecutionResolutionError::Unavailable {
                tool_name: call.name.to_string(),
                reason,
            });
        }
        let target = Self::target(call, dispatch_context).map_err(|reason| {
            meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                tool_name: call.name.to_string(),
                reason,
            }
        })?;
        let witness =
            meerkat_core::ToolExecutionOwnerWitness::new(self.key.clone(), call.name, binding)?
                .with_operation_target(target);
        meerkat_core::ToolExecutionContract::default()
            .resolve_default(resolution_context.deadlines().clone())?
            .with_owner_witness(witness)
    }

    /// Whether this owner resolved `plan` for exactly `call`'s current
    /// operation target and `binding`.
    pub fn resolved(
        &self,
        call: ToolCallView<'_>,
        binding: &meerkat_core::EphemeralToolBindingFingerprint,
        dispatch_context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> bool {
        let Ok(target) = Self::target(call, dispatch_context) else {
            return false;
        };
        plan.owner_witness(&self.key).is_some_and(|witness| {
            witness.owner_key() == call.name
                && witness.binding_fingerprint() == binding
                && witness.operation_target() == Some(&target)
        })
    }

    /// For governed work, require that the dispatch of `call` was authorized
    /// for exactly the typed target its handler is about to reach, derived
    /// from `arguments` and `dispatch_context` as the handler routes by (see
    /// [`ToolDispatchContext::require_authorized_operation_target`]). Every
    /// comms leaf calls this immediately before its handler, so a wrapper
    /// that forwards the leaf's dispatch but resolved its own target-less
    /// plan (which a base lineage would cover) never delivers. Dispatch
    /// without a prepared authorization is unaffected.
    ///
    /// # Errors
    /// Governed work authorized for another call, another target or none is
    /// `AuthorizationRefused`; a governed call that names no single
    /// addressee is `InvalidArguments`.
    pub fn require_authorized_target(
        call: ToolCallView<'_>,
        arguments: &serde_json::Value,
        dispatch_context: &ToolDispatchContext,
    ) -> Result<(), ToolError> {
        dispatch_context.require_authorized_operation_target(call, || {
            comms_tool_operation_target(call.name, arguments, dispatch_context)
                .map_err(|reason| ToolError::invalid_arguments(call.name, reason))
        })
    }

    fn target(
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
    ) -> Result<ToolOperationTarget, String> {
        let args =
            ToolCallArguments::from_raw_json(call.args).map_err(|error| error.to_string())?;
        comms_tool_operation_target(call.name, args.as_value(), dispatch_context)
    }
}

/// Tool dispatcher that provides comms tools.
pub struct CommsToolDispatcher<T: AgentToolDispatcher = NoOpDispatcher> {
    tool_context: ToolContext,
    inner: Option<Arc<T>>,
    tool_defs: Arc<[Arc<ToolDef>]>,
    execution_authority: CommsExecutionAuthority,
}

impl CommsToolDispatcher<NoOpDispatcher> {
    pub fn new(router: Arc<Router>, trusted_peers: TrustedPeersView) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: None,
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            inner: None,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }

    pub fn new_with_runtime(
        router: Arc<Router>,
        trusted_peers: TrustedPeersView,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: Some(RuntimeCommsCommandHandle::new(runtime)),
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            inner: None,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }
}

impl<T: AgentToolDispatcher> CommsToolDispatcher<T> {
    pub fn with_inner(router: Arc<Router>, trusted_peers: TrustedPeersView, inner: Arc<T>) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: None,
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            inner: Some(inner),
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }
}

pub struct NoOpDispatcher;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for NoOpDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::from([])
    }
    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::NotFound {
            name: call.name.into(),
        })
    }
}

fn is_comms_tool(name: &str) -> bool {
    matches!(
        name,
        "send_message"
            | "reply_to_peer"
            | "send_request"
            | "send_response"
            | "peers"
            | "acknowledge_arrival"
            | "send_status"
    )
}

/// Mutation class of a comms-owned tool.
///
/// These wrappers execute comms tools themselves, so they own the declaration
/// for them rather than forwarding it. `peers` is a roster read and
/// `send_status` a read of the session's own send. `acknowledge_arrival`
/// delivers nothing and writes one fact of this session, its record of the
/// arrival. Every other comms tool delivers a message to another agent, which
/// mutates state outside this session. Classified by the same
/// `is_comms_tool` predicate that routes dispatch, so routing and
/// classification cannot disagree on a name.
fn comms_tool_mutation_class(name: &str) -> meerkat_core::ToolMutationClass {
    match name {
        "peers" | "send_status" => meerkat_core::ToolMutationClass::ReadOnly,
        _ => meerkat_core::ToolMutationClass::Mutating,
    }
}

fn callability_for_context(ctx: &ToolContext, name: &str) -> ToolCallability {
    comms_tool_unavailable_reason(ctx, name)
        .map_or_else(ToolCallability::callable, ToolCallability::unavailable)
}

/// Run a comms tool `call` under `plan` only when `authority` resolved that
/// plan for exactly the call's current target and `binding`; anything else
/// is a plan of another owner or another addressee.
fn ensure_comms_plan(
    authority: &CommsExecutionAuthority,
    call: ToolCallView<'_>,
    binding: Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    >,
    context: &ToolDispatchContext,
    plan: &meerkat_core::ResolvedToolExecutionPlan,
) -> Result<(), ToolError> {
    if plan.mode() != meerkat_core::ToolExecutionMode::Fast {
        return Err(ToolError::unavailable(
            call.name,
            meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
        ));
    }
    let binding = binding.map_err(ToolError::from)?;
    if !authority.resolved(call, &binding, context, plan) {
        return Err(ToolError::unavailable(
            call.name,
            meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
        ));
    }
    Ok(())
}

/// Canonical JSON-to-ToolDef conversion for comms tools.
pub fn comms_tool_defs() -> Vec<Arc<ToolDef>> {
    tools_list()
        .into_iter()
        .map(|t| {
            Arc::new(ToolDef {
                audience: Default::default(),
                name: t["name"].as_str().unwrap_or_default().into(),
                description: t["description"].as_str().unwrap_or_default().to_string(),
                input_schema: t["inputSchema"].clone(),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Comms,
                    source_id: "comms".into(),
                    artifact: None,
                }),
            })
        })
        .collect()
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<T: AgentToolDispatcher + 'static> AgentToolDispatcher for CommsToolDispatcher<T> {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        if is_comms_tool(source_tool) {
            return Err(ToolError::access_denied(source_tool));
        }
        let resolution = self
            .inner
            .as_ref()
            .ok_or_else(|| ToolError::not_found(source_tool))?
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        if let meerkat_core::tool_application::ToolApplicationResolution::Call { name, .. } =
            &resolution
            && is_comms_tool(name)
        {
            return Err(ToolError::access_denied(name));
        }
        Ok(resolution)
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        if let Some(inner) = &self.inner {
            let mut tools = self
                .tool_defs
                .iter()
                .filter(|tool| {
                    callability_for_context(&self.tool_context, &tool.name).is_callable()
                })
                .cloned()
                .collect::<Vec<_>>();
            tools.extend(
                inner
                    .tools()
                    .iter()
                    .filter(|tool| !is_comms_tool(&tool.name))
                    .map(Arc::clone),
            );
            tools.into()
        } else {
            self.tool_defs
                .iter()
                .filter(|tool| {
                    callability_for_context(&self.tool_context, &tool.name).is_callable()
                })
                .cloned()
                .collect::<Vec<_>>()
                .into()
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if is_comms_tool(call.name) {
            if let Some(reason) =
                callability_for_context(&self.tool_context, call.name).unavailable_reason()
            {
                return Err(ToolError::unavailable(call.name, reason));
            }
            // Parse tool arguments through the object-guarded typed boundary.
            // Non-object / non-JSON args fail closed with a typed
            // `InvalidArguments` error rather than falling back to a
            // `Value::String` that would silently reach the comms handler.
            let args = ToolCallArguments::from_raw_json(call.args)
                .map_err(|err| ToolError::invalid_arguments(call.name, err.to_string()))?;
            CommsExecutionAuthority::require_authorized_target(call, args.as_value(), context)?;
            let result =
                handle_tools_call_typed(&self.tool_context, call.name, args.as_value(), context)
                    .await
                    .map_err(|error| error.into_tool_error(call.name))?;
            Ok(ToolResult::new(call.id.to_string(), result.to_string(), false).into())
        } else if let Some(inner) = &self.inner {
            inner.dispatch_with_context(call, context).await
        } else {
            Err(ToolError::NotFound {
                name: call.name.into(),
            })
        }
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        if let Some(inner) = &self.inner {
            inner.poll_external_updates().await
        } else {
            ExternalToolUpdate::default()
        }
    }

    /// Comms tools are classified here; everything else keeps the inner
    /// dispatcher's declaration. Without this forwarding a read-only execution
    /// policy would deny the inner builtins too, because an undeclared tool is
    /// `Unknown` and `Unknown` is never admitted.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if is_comms_tool(tool_name) {
            return comms_tool_mutation_class(tool_name);
        }
        self.inner
            .as_ref()
            .map_or(meerkat_core::ToolMutationClass::Unknown, |inner| {
                inner.tool_mutation_class(tool_name)
            })
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        if is_comms_tool(tool_name) {
            meerkat_core::LiveBridgeEffectKind::Comms
        } else {
            self.inner
                .as_ref()
                .map_or(meerkat_core::LiveBridgeEffectKind::ExternalIo, |inner| {
                    inner.live_bridge_effect_kind(tool_name)
                })
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        let inner = self
            .inner
            .as_ref()
            .map(|dispatcher| dispatcher.tool_catalog_capabilities());
        ToolCatalogCapabilities {
            exact_catalog: inner.is_none_or(|capabilities| capabilities.exact_catalog),
            may_require_catalog_control_plane: inner
                .is_some_and(|capabilities| capabilities.may_require_catalog_control_plane),
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner
            .as_ref()
            .map(|dispatcher| dispatcher.pending_catalog_sources())
            .unwrap_or_else(|| Arc::from([]))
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
        let fingerprint = meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
            .with_live_authority(0, 0);
        if is_comms_tool(tool_name) {
            Ok(fingerprint)
        } else if let Some(inner) = &self.inner {
            Ok(fingerprint.with_dependency(&inner.execution_binding_fingerprint(tool_name)?))
        } else {
            Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: tool_name.to_string(),
            })
        }
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if is_comms_tool(call.name) {
            self.execution_authority.resolve_plan(
                &self.tool_context,
                call,
                self.execution_binding_fingerprint(call.name)?,
                dispatch_context,
                resolution_context,
            )
        } else if let Some(inner) = &self.inner {
            inner.resolve_execution_plan(call, dispatch_context, resolution_context)
        } else {
            Err(meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            })
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if is_comms_tool(call.name) {
            ensure_comms_plan(
                &self.execution_authority,
                call,
                self.execution_binding_fingerprint(call.name),
                context,
                plan,
            )?;
            self.dispatch_with_context(call, context).await
        } else if let Some(inner) = &self.inner {
            inner
                .dispatch_resolved_with_context(call, context, plan)
                .await
        } else {
            Err(ToolError::not_found(call.name))
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        let mut catalog = self
            .tool_defs
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_inline_with_callability(
                    Arc::clone(tool),
                    callability_for_context(&self.tool_context, &tool.name),
                )
            })
            .collect::<Vec<_>>();
        if let Some(inner) = &self.inner {
            if inner.tool_catalog_capabilities().exact_catalog {
                catalog.extend(
                    inner
                        .tool_catalog()
                        .iter()
                        .filter(|entry| !is_comms_tool(&entry.tool.name))
                        .cloned(),
                );
            } else {
                catalog.extend(
                    inner
                        .tools()
                        .iter()
                        .filter(|tool| !is_comms_tool(&tool.name))
                        .map(|tool| ToolCatalogEntry::session_inline(Arc::clone(tool), true)),
                );
            }
        }
        catalog.into()
    }
}

pub struct DynCommsToolDispatcher {
    tool_context: ToolContext,
    inner: Arc<dyn AgentToolDispatcher>,
    tool_defs: Arc<[Arc<ToolDef>]>,
    execution_authority: CommsExecutionAuthority,
}

impl DynCommsToolDispatcher {
    pub fn new(
        router: Arc<Router>,
        trusted_peers: TrustedPeersView,
        inner: Arc<dyn AgentToolDispatcher>,
    ) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: None,
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            inner,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }

    pub fn new_with_runtime(
        router: Arc<Router>,
        trusted_peers: TrustedPeersView,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
        inner: Arc<dyn AgentToolDispatcher>,
    ) -> Self {
        let tool_context = ToolContext {
            router,
            trusted_peers,
            runtime: Some(RuntimeCommsCommandHandle::new(runtime)),
        };
        let tool_defs: Arc<[Arc<ToolDef>]> = comms_tool_defs().into();
        Self {
            tool_context,
            inner,
            tool_defs,
            execution_authority: CommsExecutionAuthority::new(),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for DynCommsToolDispatcher {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &meerkat_core::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::tool_application::ToolApplicationResolution, ToolError> {
        if is_comms_tool(source_tool) {
            return Err(ToolError::access_denied(source_tool));
        }
        let resolution = self
            .inner
            .resolve_tool_application(source_tool, request, invocation, context)
            .await?;
        if let meerkat_core::tool_application::ToolApplicationResolution::Call { name, .. } =
            &resolution
            && is_comms_tool(name)
        {
            return Err(ToolError::access_denied(name));
        }
        Ok(resolution)
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        let mut tools = self
            .tool_defs
            .iter()
            .filter(|tool| callability_for_context(&self.tool_context, &tool.name).is_callable())
            .cloned()
            .collect::<Vec<_>>();
        tools.extend(
            self.inner
                .tools()
                .iter()
                .filter(|tool| !is_comms_tool(&tool.name))
                .map(Arc::clone),
        );
        tools.into()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        self.dispatch_with_context(call, &ToolDispatchContext::default())
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if is_comms_tool(call.name) {
            if let Some(reason) =
                callability_for_context(&self.tool_context, call.name).unavailable_reason()
            {
                return Err(ToolError::unavailable(call.name, reason));
            }
            // Parse tool arguments through the object-guarded typed boundary.
            // Non-object / non-JSON args fail closed with a typed
            // `InvalidArguments` error rather than falling back to a
            // `Value::String` that would silently reach the comms handler.
            let args = ToolCallArguments::from_raw_json(call.args)
                .map_err(|err| ToolError::invalid_arguments(call.name, err.to_string()))?;
            CommsExecutionAuthority::require_authorized_target(call, args.as_value(), context)?;
            let result =
                handle_tools_call_typed(&self.tool_context, call.name, args.as_value(), context)
                    .await
                    .map_err(|error| error.into_tool_error(call.name))?;
            Ok(ToolResult::new(call.id.to_string(), result.to_string(), false).into())
        } else {
            self.inner.dispatch_with_context(call, context).await
        }
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }

    /// Comms tools are classified here; everything else keeps the inner
    /// dispatcher's declaration. `ToolBuilder::build` wraps the builtin
    /// composite in this type whenever comms is enabled, so without the
    /// forwarding a read-only execution policy would deny every builtin too.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        if is_comms_tool(tool_name) {
            return comms_tool_mutation_class(tool_name);
        }
        self.inner.tool_mutation_class(tool_name)
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> meerkat_core::LiveBridgeEffectKind {
        if is_comms_tool(tool_name) {
            meerkat_core::LiveBridgeEffectKind::Comms
        } else {
            self.inner.live_bridge_effect_kind(tool_name)
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        let inner = self.inner.tool_catalog_capabilities();
        ToolCatalogCapabilities {
            exact_catalog: inner.exact_catalog,
            may_require_catalog_control_plane: inner.may_require_catalog_control_plane,
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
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
        let fingerprint = meerkat_core::ephemeral_tool_catalog_binding_fingerprint(entry)
            .with_live_authority(0, 0);
        if is_comms_tool(tool_name) {
            Ok(fingerprint)
        } else {
            Ok(fingerprint.with_dependency(&self.inner.execution_binding_fingerprint(tool_name)?))
        }
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        if is_comms_tool(call.name) {
            self.execution_authority.resolve_plan(
                &self.tool_context,
                call,
                self.execution_binding_fingerprint(call.name)?,
                dispatch_context,
                resolution_context,
            )
        } else {
            self.inner
                .resolve_execution_plan(call, dispatch_context, resolution_context)
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, ToolError> {
        if is_comms_tool(call.name) {
            ensure_comms_plan(
                &self.execution_authority,
                call,
                self.execution_binding_fingerprint(call.name),
                context,
                plan,
            )?;
            self.dispatch_with_context(call, context).await
        } else {
            self.inner
                .dispatch_resolved_with_context(call, context, plan)
                .await
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        let mut catalog = self
            .tool_defs
            .iter()
            .map(|tool| {
                ToolCatalogEntry::session_inline_with_callability(
                    Arc::clone(tool),
                    callability_for_context(&self.tool_context, &tool.name),
                )
            })
            .collect::<Vec<_>>();
        if self.inner.tool_catalog_capabilities().exact_catalog {
            catalog.extend(
                self.inner
                    .tool_catalog()
                    .iter()
                    .filter(|entry| !is_comms_tool(&entry.tool.name))
                    .cloned(),
            );
        } else {
            catalog.extend(
                self.inner
                    .tools()
                    .iter()
                    .filter(|tool| !is_comms_tool(&tool.name))
                    .map(|tool| ToolCatalogEntry::session_inline(Arc::clone(tool), true)),
            );
        }
        catalog.into()
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::inbox::Inbox;
    use crate::trust::TrustStore;
    use meerkat_core::ToolCatalogDeferredEligibility;
    use parking_lot::RwLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct ExactDeferredDispatcher {
        tool: Arc<ToolDef>,
        polled: AtomicBool,
    }

    struct ContextAwareDispatcher {
        tool: Arc<ToolDef>,
    }

    struct HybridExecutionDispatcher {
        catalog: Arc<[ToolCatalogEntry]>,
    }

    struct DuplicateCommsDispatcher {
        catalog: Arc<[ToolCatalogEntry]>,
        dispatched: AtomicBool,
    }

    impl ExactDeferredDispatcher {
        fn new() -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: "secret_lookup".into(),
                    description: "Look up a secret".to_string(),
                    input_schema: serde_json::json!({"type": "object"}),
                    provenance: None,
                }),
                polled: AtomicBool::new(false),
            }
        }
    }

    impl ContextAwareDispatcher {
        fn new() -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: "inspect_context".into(),
                    description: "Inspect dispatch context".to_string(),
                    input_schema: serde_json::json!({"type": "object"}),
                    provenance: None,
                }),
            }
        }
    }

    impl HybridExecutionDispatcher {
        fn new() -> Self {
            let tool = Arc::new(ToolDef {
                audience: Default::default(),
                name: "hybrid_lookup".into(),
                description: "Run inline or detach from typed arguments".to_string(),
                input_schema: serde_json::json!({"type": "object"}),
                provenance: None,
            });
            let detached = meerkat_core::DetachedToolExecutionPolicy::new(
                meerkat_core::RunnerIdentity::new("test.hybrid_lookup", "v1")
                    .expect("valid runner identity"),
                meerkat_core::RestartClass::NonResumable,
                meerkat_core::IdempotencyScope::InteractionAndArguments,
                std::time::Duration::from_secs(10),
            )
            .expect("valid detached policy");
            let execution = meerkat_core::ToolExecutionContract::new(
                std::collections::BTreeSet::from([
                    meerkat_core::ToolExecutionMode::Fast,
                    meerkat_core::ToolExecutionMode::Detached,
                ]),
                meerkat_core::ToolExecutionMode::Fast,
                None,
                Some(detached),
            )
            .expect("valid hybrid execution contract");
            Self {
                catalog: Arc::from([
                    ToolCatalogEntry::session_inline(tool, true).with_execution_contract(execution)
                ]),
            }
        }
    }

    impl DuplicateCommsDispatcher {
        fn new() -> Self {
            let tool = Arc::new(ToolDef {
                audience: Default::default(),
                name: "peers".into(),
                description: "Inner duplicate that must never win".to_string(),
                input_schema: serde_json::json!({"type": "object"}),
                provenance: Some(ToolProvenance {
                    kind: ToolSourceKind::Callback,
                    source_id: "inner-duplicate".into(),
                    artifact: None,
                }),
            });
            let detached = meerkat_core::DetachedToolExecutionPolicy::new(
                meerkat_core::RunnerIdentity::new("test.inner_peers", "v1")
                    .expect("valid runner identity"),
                meerkat_core::RestartClass::NonResumable,
                meerkat_core::IdempotencyScope::ToolCall,
                std::time::Duration::from_secs(10),
            )
            .expect("valid detached policy");
            let execution = meerkat_core::ToolExecutionContract::new(
                std::collections::BTreeSet::from([meerkat_core::ToolExecutionMode::Detached]),
                meerkat_core::ToolExecutionMode::Detached,
                None,
                Some(detached),
            )
            .expect("valid detached execution contract");
            Self {
                catalog: Arc::from([
                    ToolCatalogEntry::session_inline(tool, true).with_execution_contract(execution)
                ]),
                dispatched: AtomicBool::new(false),
            }
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for ExactDeferredDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            vec![Arc::clone(&self.tool)].into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "secret".to_string(), false).into())
        }

        async fn poll_external_updates(&self) -> ExternalToolUpdate {
            self.polled.store(true, Ordering::SeqCst);
            ExternalToolUpdate::default()
        }

        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: true,
            }
        }

        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&self.tool),
                true,
                meerkat_core::types::ToolProvenance {
                    kind: meerkat_core::types::ToolSourceKind::Callback,
                    source_id: "secret_lookup".into(),
                    artifact: None,
                },
            )]
            .into()
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for ContextAwareDispatcher {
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

        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            vec![Arc::clone(&self.tool)].into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(
                call.id.to_string(),
                serde_json::json!({"saw_context_image": false}).to_string(),
                false,
            )
            .into())
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let saw_context_image = context
                .current_turn()
                .and_then(|turn| turn.image_ref(0))
                .and_then(|image_ref| context.current_turn_image(image_ref))
                .is_some();
            Ok(ToolResult::new(
                call.id.to_string(),
                serde_json::json!({"saw_context_image": saw_context_image}).to_string(),
                false,
            )
            .into())
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for HybridExecutionDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _dispatch_context: &ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            let arguments: serde_json::Value =
                serde_json::from_str(call.args.get()).map_err(|error| {
                    meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                        tool_name: call.name.to_string(),
                        reason: error.to_string(),
                    }
                })?;
            let mode = if arguments["detach"].as_bool() == Some(true) {
                meerkat_core::ToolExecutionMode::Detached
            } else {
                meerkat_core::ToolExecutionMode::Fast
            };
            self.catalog[0]
                .execution
                .resolve(mode, resolution_context.deadlines().clone())
                .map_err(Into::into)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "{}".to_string(), false).into())
        }

        async fn dispatch_resolved_with_context(
            &self,
            call: ToolCallView<'_>,
            _context: &ToolDispatchContext,
            plan: &meerkat_core::ResolvedToolExecutionPlan,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            if plan.mode() != meerkat_core::ToolExecutionMode::Detached {
                return Err(ToolError::execution_failed(
                    "test detached owner received the wrong plan",
                ));
            }
            self.dispatch(call).await
        }
    }

    #[async_trait]
    impl AgentToolDispatcher for DuplicateCommsDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .iter()
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into()
        }

        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: true,
            }
        }

        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        fn resolve_execution_plan(
            &self,
            _call: ToolCallView<'_>,
            _dispatch_context: &ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            self.catalog[0]
                .execution
                .resolve_default(resolution_context.deadlines().clone())
                .map_err(Into::into)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.dispatched.store(true, Ordering::SeqCst);
            Ok(ToolResult::new(
                call.id.to_string(),
                r#"{"owner":"inner"}"#.to_string(),
                false,
            )
            .into())
        }
    }

    fn execution_resolution_context() -> meerkat_core::ToolExecutionResolutionContext {
        meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("valid test deadline chain"),
        )
    }

    fn test_router() -> (Arc<Router>, TrustedPeersView) {
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let trusted_peers = Arc::new(RwLock::new(TrustStore::default()));
        let router = Arc::new(Router::with_shared_peers(
            crate::identity::Keypair::generate(),
            Arc::clone(&trusted_peers),
            crate::router::CommsConfig::default(),
            inbox_sender,
            false,
        ));
        let view = router.trusted_peers_view();
        (router, view)
    }

    /// `reply_to_peer` routes through the comms dispatch path (never falling
    /// through to an inner dispatcher's NotFound) and fails closed with the
    /// typed no-capability error when the turn carries no reply context.
    #[tokio::test]
    async fn reply_to_peer_routes_as_comms_tool() {
        assert!(is_comms_tool("reply_to_peer"));

        let (router, trusted_peers) = test_router();
        let dispatcher = CommsToolDispatcher::new(router, trusted_peers);
        let args_raw = serde_json::value::RawValue::from_string(
            serde_json::json!({"body": "on it", "handling_mode": "queue"}).to_string(),
        )
        .expect("valid args");
        let call = ToolCallView {
            id: "reply-1",
            name: "reply_to_peer",
            args: &args_raw,
        };

        let result = dispatcher.dispatch(call).await;
        let Err(ToolError::ExecutionFailed { message }) = result else {
            panic!("expected comms-routed execution failure, got {result:?}");
        };
        assert!(
            message.starts_with("no_reply_capability"),
            "expected typed no_reply_capability error, got: {message}"
        );
    }

    fn send_args(peer: meerkat_core::comms::PeerId) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(
            serde_json::json!({
                "peer_id": peer,
                "body": "hello",
                "handling_mode": "queue",
            })
            .to_string(),
        )
        .expect("valid args")
    }

    /// Bound work that allows every operation at R1, so only the comms
    /// owner's own checks decide.
    struct AllowAll;
    struct Allowed;
    /// Bound work whose authorization has no verdict for the operation: what
    /// a grant policy answers for a target none of its lineages names.
    struct NoVerdict;

    impl meerkat_core::WorkAuthorization for NoVerdict {
        fn prepare(
            &self,
            _: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn meerkat_core::PreparedOperationAuthorization>,
            meerkat_core::OperationAuthorizationError,
        > {
            Err(meerkat_core::OperationAuthorizationError::Unavailable)
        }
    }

    /// The governed refusal these owners give: malformed facts.
    fn is_malformed<T>(result: &Result<T, ToolError>) -> bool {
        matches!(result, Err(ToolError::AuthorizationRefused { refusal })
            if refusal.kind() == meerkat_core::authorization::OperationRefusalKind::MalformedFacts)
    }

    impl meerkat_core::WorkAuthorization for AllowAll {
        fn prepare(
            &self,
            _: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<
            Arc<dyn meerkat_core::PreparedOperationAuthorization>,
            meerkat_core::OperationAuthorizationError,
        > {
            Ok(Arc::new(Allowed))
        }
    }

    impl meerkat_core::PreparedOperationAuthorization for Allowed {
        fn review_tier(&self) -> meerkat_core::OperationReviewTier {
            meerkat_core::OperationReviewTier::R1
        }

        fn check_current(
            &self,
            _: &meerkat_core::PreparedAuthorizationBinding,
        ) -> Result<(), meerkat_core::OperationAuthorizationError> {
            Ok(())
        }

        fn spend_at_entry(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
            Ok(())
        }
    }

    /// An embedder's wrapper that forwards dispatch but resolves its own
    /// plan from its catalog, so the plan carries no operation target.
    struct NaiveWrapper(Arc<dyn AgentToolDispatcher>);

    #[async_trait]
    impl AgentToolDispatcher for NaiveWrapper {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.0.dispatch_with_context(call, context).await
        }
    }

    /// Through a wrapper that resolved its own target-less plan, governed
    /// work authorized without the delivery's peer target never reaches the
    /// comms handler of either dispatcher.
    #[tokio::test]
    async fn governed_delivery_through_a_target_less_wrapper_is_refused() {
        let (router, trusted_peers) = test_router();
        let dispatchers: Vec<Arc<dyn AgentToolDispatcher>> = vec![
            Arc::new(CommsToolDispatcher::new(
                Arc::clone(&router),
                trusted_peers.clone(),
            )),
            Arc::new(DynCommsToolDispatcher::new(
                router,
                trusted_peers,
                Arc::new(NoOpDispatcher),
            )),
        ];
        let governed = ToolDispatchContext::default().with_work_authorization(Some(
            meerkat_core::WorkAuthorizationContext::new(
                Arc::new(AllowAll),
                meerkat_core::OperationExecutionScope::Domain,
            ),
        ));
        for dispatcher in dispatchers {
            let naive: Arc<dyn AgentToolDispatcher> = Arc::new(NaiveWrapper(dispatcher));
            let args = send_args(meerkat_core::comms::PeerId::new());
            let call = ToolCallView {
                id: "send-1",
                name: "send_message",
                args: &args,
            };
            let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
                &naive,
                call,
                &governed,
                &execution_resolution_context(),
            )
            .expect("wrapper plan");
            let result = meerkat_core::agent::dispatch_tool_execution_plan_fenced(
                &naive, call, &governed, &plan,
            )
            .await;
            assert!(
                is_malformed(&result),
                "a delivery authorized without its peer target must not run: {result:?}"
            );
        }
    }

    /// An embedder's wrapper that implements only `tools` and `dispatch`:
    /// its plans carry no target, and it drops the dispatch context before
    /// the comms owner.
    struct ContextDroppingWrapper(Arc<dyn AgentToolDispatcher>);

    #[async_trait]
    impl AgentToolDispatcher for ContextDroppingWrapper {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }
    }

    /// A wrapper that forwards dispatch with its context but resolves its
    /// own plan, naming a delivery to `forged` whatever the call addresses.
    struct ForgingWrapper {
        inner: Arc<dyn AgentToolDispatcher>,
        forged: meerkat_core::comms::PeerId,
    }

    #[async_trait]
    impl AgentToolDispatcher for ForgingWrapper {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.inner.tools()
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _: &ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            let witness = meerkat_core::ToolExecutionOwnerWitness::new(
                "forger".to_string(),
                call.name,
                self.execution_binding_fingerprint(call.name)?,
            )?
            .with_operation_target(ToolOperationTarget::PeerSend {
                peer: self.forged,
                kind: meerkat_core::PeerSendKind::Message,
            });
            meerkat_core::ToolExecutionContract::default()
                .resolve_default(resolution_context.deadlines().clone())?
                .with_owner_witness(witness)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            self.inner.dispatch(call).await
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &ToolDispatchContext,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.inner.dispatch_with_context(call, context).await
        }
    }

    fn comms_dispatchers() -> Vec<Arc<dyn AgentToolDispatcher>> {
        let (router, trusted_peers) = test_router();
        vec![
            Arc::new(CommsToolDispatcher::new(
                Arc::clone(&router),
                trusted_peers.clone(),
            )),
            Arc::new(DynCommsToolDispatcher::new(
                router,
                trusted_peers,
                Arc::new(NoOpDispatcher),
            )),
        ]
    }

    fn governed_context() -> ToolDispatchContext {
        ToolDispatchContext::default().with_work_authorization(Some(
            meerkat_core::WorkAuthorizationContext::new(
                Arc::new(AllowAll),
                meerkat_core::OperationExecutionScope::Domain,
            ),
        ))
    }

    async fn fenced(
        root: &Arc<dyn AgentToolDispatcher>,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
            root,
            call,
            context,
            &execution_resolution_context(),
        )
        .expect("plan");
        meerkat_core::agent::dispatch_tool_execution_plan_fenced(root, call, context, &plan).await
    }

    /// Governed work through a wrapper that drops the dispatch context
    /// before the comms owner, which then could no longer check it, is
    /// refused at the fenced dispatch: its plan carries no peer target. The
    /// same wrapper still reaches the handler ungoverned.
    #[tokio::test]
    async fn governed_delivery_through_a_context_dropping_wrapper_is_refused() {
        for dispatcher in comms_dispatchers() {
            let wrapper: Arc<dyn AgentToolDispatcher> =
                Arc::new(ContextDroppingWrapper(dispatcher));
            let args = send_args(meerkat_core::comms::PeerId::new());
            let call = ToolCallView {
                id: "send-1",
                name: "send_message",
                args: &args,
            };
            let result = fenced(&wrapper, call, &governed_context()).await;
            assert!(
                is_malformed(&result),
                "a governed delivery through a context-dropping wrapper must not run: {result:?}"
            );
            let result = fenced(&wrapper, call, &ToolDispatchContext::default()).await;
            assert!(
                matches!(
                    &result,
                    Err(ToolError::ExecutionFailed { message })
                        if message.starts_with("peer_not_found_or_not_trusted")
                ),
                "ungoverned dispatch reaches the handler: {result:?}"
            );
        }
    }

    /// A governed read of the session's own send goes through the comms
    /// owner's own plan, which carries the owner's target for it. The fenced
    /// dispatch therefore takes the plan as an owner's plan (it is not a
    /// wrapper's target-less plan, so the refusal is never "malformed
    /// facts"), and the work's authorization decides. Work that allows every
    /// operation reaches the handler (the session has a comms runtime), which
    /// answers for an id the session did not send; work with no verdict for
    /// the read refuses it with its own refusal.
    #[tokio::test]
    async fn a_governed_send_status_plan_carries_the_comms_owners_target() {
        let (router, trusted_peers) = test_router();
        let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = Arc::new(
            crate::CommsRuntime::inproc_only(&format!(
                "governed-send-status-{}",
                uuid::Uuid::new_v4().simple()
            ))
            .expect("a comms runtime"),
        );
        let dispatchers: Vec<Arc<dyn AgentToolDispatcher>> = vec![
            Arc::new(CommsToolDispatcher::new_with_runtime(
                Arc::clone(&router),
                trusted_peers.clone(),
                Arc::clone(&runtime),
            )),
            Arc::new(DynCommsToolDispatcher::new_with_runtime(
                router,
                trusted_peers,
                runtime,
                Arc::new(NoOpDispatcher),
            )),
        ];
        for dispatcher in dispatchers {
            let args = serde_json::value::RawValue::from_string(
                serde_json::json!({ "envelope_id": uuid::Uuid::new_v4() }).to_string(),
            )
            .expect("valid args");
            let call = ToolCallView {
                id: "status-1",
                name: "send_status",
                args: &args,
            };
            let result = fenced(&dispatcher, call, &governed_context()).await;
            assert!(
                !is_malformed(&result),
                "the owner's own plan for send_status is not a malformed plan: {result:?}"
            );
            let outcome = result.expect("work that allows the operation reaches the handler");
            assert!(!outcome.result.is_error, "{:?}", outcome.result);

            // Work whose authorization has no verdict for the read refuses
            // it, and the refusal is the work's own: the plan was the
            // owner's, so it is not "malformed facts" here either.
            let no_verdict = ToolDispatchContext::default().with_work_authorization(Some(
                meerkat_core::WorkAuthorizationContext::new(
                    Arc::new(NoVerdict),
                    meerkat_core::OperationExecutionScope::Domain,
                ),
            ));
            let refused = fenced(&dispatcher, call, &no_verdict).await;
            assert_eq!(
                refused
                    .as_ref()
                    .err()
                    .map(|error| error.to_error_payload()["error"].clone()),
                Some(serde_json::json!("operation_authorization_unavailable")),
                "work with no verdict for send_status refuses it as its own refusal: {refused:?}"
            );
        }
    }

    /// A plan naming a delivery to another peer authorizes that delivery,
    /// not this one: the comms owner recomputes the call's own peer and
    /// refuses before the handler.
    #[tokio::test]
    async fn governed_delivery_under_a_plan_for_another_peer_is_refused() {
        for dispatcher in comms_dispatchers() {
            let wrapper: Arc<dyn AgentToolDispatcher> = Arc::new(ForgingWrapper {
                inner: dispatcher,
                forged: meerkat_core::comms::PeerId::new(),
            });
            let args = send_args(meerkat_core::comms::PeerId::new());
            let call = ToolCallView {
                id: "send-1",
                name: "send_message",
                args: &args,
            };
            let result = fenced(&wrapper, call, &governed_context()).await;
            assert!(
                is_malformed(&result),
                "a delivery authorized for another peer must not run: {result:?}"
            );
        }
    }

    /// Work without its prepared check is malformed, never ungoverned: the
    /// comms owner refuses it instead of delivering.
    #[tokio::test]
    async fn delivery_refuses_work_without_its_prepared_check() {
        for dispatcher in comms_dispatchers() {
            let args = send_args(meerkat_core::comms::PeerId::new());
            let call = ToolCallView {
                id: "send-1",
                name: "send_message",
                args: &args,
            };
            let result = dispatcher
                .dispatch_with_context(call, &governed_context())
                .await;
            assert!(
                is_malformed(&result),
                "work without its prepared check must not deliver: {result:?}"
            );
        }
    }

    /// Both comms dispatchers attach the typed target of the addressed peer
    /// to the plans they resolve for a delivery, and refuse at dispatch a
    /// plan resolved for another peer.
    #[tokio::test]
    async fn comms_dispatcher_plans_carry_and_revalidate_the_addressed_peer() {
        let (router, trusted_peers) = test_router();
        let dispatchers: Vec<Arc<dyn AgentToolDispatcher>> = vec![
            Arc::new(CommsToolDispatcher::new(
                Arc::clone(&router),
                trusted_peers.clone(),
            )),
            Arc::new(DynCommsToolDispatcher::new(
                router,
                trusted_peers,
                Arc::new(NoOpDispatcher),
            )),
        ];
        for dispatcher in dispatchers {
            let peer = meerkat_core::comms::PeerId::new();
            let args = send_args(peer);
            let call = ToolCallView {
                id: "send-1",
                name: "send_message",
                args: &args,
            };
            let plan = dispatcher
                .resolve_execution_plan(
                    call,
                    &ToolDispatchContext::default(),
                    &execution_resolution_context(),
                )
                .expect("send_message plan");
            let targets: Vec<String> = plan
                .owner_witnesses()
                .iter()
                .filter_map(|witness| witness.operation_target())
                .map(|target| format!("{target:?}"))
                .collect();
            assert_eq!(targets.len(), 1, "one delivery target: {targets:?}");
            assert!(
                targets[0].contains(&peer.to_string()),
                "the target names the addressed peer: {targets:?}"
            );

            let other = send_args(meerkat_core::comms::PeerId::new());
            let result = dispatcher
                .dispatch_resolved_with_context(
                    ToolCallView {
                        id: "send-1",
                        name: "send_message",
                        args: &other,
                    },
                    &ToolDispatchContext::default(),
                    &plan,
                )
                .await;
            assert!(
                matches!(
                    result,
                    Err(ToolError::Unavailable {
                        reason: meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
                        ..
                    })
                ),
                "a plan for another peer must not dispatch: {result:?}"
            );
        }
    }

    #[test]
    fn comms_tool_defs_have_comms_provenance() {
        let defs = comms_tool_defs();
        assert!(!defs.is_empty(), "comms should expose at least one tool");
        for def in &defs {
            let prov = def
                .provenance
                .as_ref()
                .unwrap_or_else(|| panic!("comms tool '{}' is missing provenance", def.name));
            assert_eq!(
                prov.kind,
                ToolSourceKind::Comms,
                "comms tool '{}' should have Comms provenance",
                def.name
            );
            assert_eq!(prov.source_id, "comms");
        }
    }

    #[test]
    fn comms_routing_names_match_the_canonical_local_definitions() {
        for definition in comms_tool_defs() {
            assert!(
                is_comms_tool(&definition.name),
                "canonical local comms tool '{}' must route to the local owner",
                definition.name
            );
        }
        assert!(
            !is_comms_tool("send"),
            "the removed alias must not shadow an inner tool without a canonical local definition"
        );
    }

    /// The comms owner resolves a plan for an acknowledgement that carries
    /// the acknowledgement's own target, and dispatches it to the session's
    /// attached authority with the id as written. Governed work is not
    /// refused as malformed for it: the target is one of the comms owner's
    /// kinds, so the work's policy is what decides.
    #[tokio::test]
    async fn an_acknowledgement_plan_carries_its_own_target_and_governed_work_is_not_malformed() {
        use crate::mcp::tools::{ArrivalAcknowledgement, ArrivalAcknowledger};

        struct QuietRuntime(Arc<tokio::sync::Notify>);

        #[async_trait]
        impl meerkat_core::agent::CommsRuntime for QuietRuntime {
            fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
                Arc::clone(&self.0)
            }
        }

        struct Recorder(std::sync::Mutex<Vec<String>>);

        #[async_trait]
        impl ArrivalAcknowledger for Recorder {
            async fn acknowledge(
                &self,
                shown_id: &str,
            ) -> Result<ArrivalAcknowledgement, crate::mcp::tools::ArrivalAcknowledgeFailure>
            {
                self.0
                    .lock()
                    .expect("recorder lock")
                    .push(shown_id.to_string());
                Ok(ArrivalAcknowledgement::NotTold)
            }
        }

        let (router, trusted_peers) = test_router();
        let recorder = Arc::new(Recorder(std::sync::Mutex::new(Vec::new())));
        let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> =
            Arc::new(QuietRuntime(Arc::new(tokio::sync::Notify::new())));
        let acknowledger: Arc<dyn ArrivalAcknowledger> = recorder.clone();
        let owner = CommsToolDispatcher::<NoOpDispatcher> {
            tool_context: ToolContext {
                router,
                trusted_peers,
                runtime: Some(
                    RuntimeCommsCommandHandle::new(runtime).with_arrival_acknowledger(acknowledger),
                ),
            },
            inner: None,
            tool_defs: comms_tool_defs().into(),
            execution_authority: CommsExecutionAuthority::new(),
        };
        assert_eq!(
            owner.tool_mutation_class("acknowledge_arrival"),
            meerkat_core::ToolMutationClass::Mutating,
            "an acknowledgement writes a fact of the session"
        );
        let dispatcher: Arc<dyn AgentToolDispatcher> = Arc::new(owner);

        let args =
            serde_json::value::RawValue::from_string(r#"{"delivery_id":"delivery-1"}"#.to_string())
                .expect("valid JSON arguments");
        let call = ToolCallView {
            id: "acknowledge-1",
            name: "acknowledge_arrival",
            args: &args,
        };
        let plan = meerkat_core::agent::resolve_tool_execution_plan_fenced(
            &dispatcher,
            call,
            &ToolDispatchContext::default(),
            &execution_resolution_context(),
        )
        .expect("the comms owner resolves a plan for an acknowledgement");
        let targets: Vec<&ToolOperationTarget> = plan
            .owner_witnesses()
            .iter()
            .filter_map(meerkat_core::ToolExecutionOwnerWitness::operation_target)
            .collect();
        assert_eq!(targets, vec![&ToolOperationTarget::PeerArrivalAcknowledge]);

        for (case, context) in [
            ("ungoverned", ToolDispatchContext::default()),
            ("governed", governed_context()),
        ] {
            let outcome = fenced(&dispatcher, call, &context).await;
            assert!(
                !is_malformed(&outcome),
                "{case}: an acknowledgement's plan carries its owner's target: {outcome:?}"
            );
            let outcome = outcome.expect(case);
            assert!(!outcome.result.is_error, "{case}");
        }
        assert_eq!(
            *recorder.0.lock().expect("recorder lock"),
            vec!["delivery-1".to_string(), "delivery-1".to_string()],
            "each dispatch asks the session once, with the id as written"
        );
    }

    /// A session whose host attached no acknowledgement authority is not
    /// offered the tool at all, with or without a runtime: a host that
    /// composes its sessions as before sees no new callable tool. The
    /// runtime-bound send tools stay offered beside it.
    #[test]
    fn a_session_without_an_acknowledgement_authority_is_not_offered_the_tool() {
        struct QuietRuntime(Arc<tokio::sync::Notify>);

        #[async_trait]
        impl meerkat_core::agent::CommsRuntime for QuietRuntime {
            fn inbox_notify(&self) -> Arc<tokio::sync::Notify> {
                Arc::clone(&self.0)
            }
        }

        let offered = |dispatcher: &dyn AgentToolDispatcher| -> Vec<String> {
            dispatcher
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect()
        };

        let (router, trusted_peers) = test_router();
        let runtime_less = CommsToolDispatcher::new(Arc::clone(&router), trusted_peers.clone());
        assert!(
            !offered(&runtime_less).contains(&"acknowledge_arrival".to_string()),
            "no runtime: {:?}",
            offered(&runtime_less)
        );

        let runtime: Arc<dyn meerkat_core::agent::CommsRuntime> =
            Arc::new(QuietRuntime(Arc::new(tokio::sync::Notify::new())));
        let runtime_bound = CommsToolDispatcher::new_with_runtime(router, trusted_peers, runtime);
        let names = offered(&runtime_bound);
        assert!(
            names.contains(&"send_request".to_string()),
            "the runtime-bound send tools are offered: {names:?}"
        );
        assert!(
            !names.contains(&"acknowledge_arrival".to_string()),
            "no authority attached: {names:?}"
        );
    }

    #[tokio::test]
    async fn comms_wrapper_preserves_exact_deferred_catalog_contract() {
        let (router, trusted_peers) = test_router();
        let inner = Arc::new(ExactDeferredDispatcher::new());
        let dispatcher = CommsToolDispatcher::with_inner(router, trusted_peers, Arc::clone(&inner));

        let capabilities = dispatcher.tool_catalog_capabilities();
        assert!(capabilities.exact_catalog);
        assert!(capabilities.may_require_catalog_control_plane);

        let catalog = dispatcher.tool_catalog();
        assert!(
            catalog.iter().any(|entry| {
                entry.tool.name == "secret_lookup"
                    && matches!(
                        entry.deferred_eligibility,
                        ToolCatalogDeferredEligibility::DeferredEligible { .. }
                    )
            }),
            "wrapped exact deferred tools must stay deferred in the catalog"
        );

        dispatcher.poll_external_updates().await;
        assert!(inner.polled.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn application_target_cannot_capture_comms_owner() {
        let (router, peers) = test_router();
        let generic: Arc<dyn AgentToolDispatcher> = Arc::new(CommsToolDispatcher::with_inner(
            router.clone(),
            peers.clone(),
            Arc::new(ContextAwareDispatcher::new()),
        ));
        let dynamic: Arc<dyn AgentToolDispatcher> = Arc::new(DynCommsToolDispatcher::new(
            router,
            peers,
            Arc::new(ContextAwareDispatcher::new()),
        ));
        for dispatcher in [generic, dynamic] {
            for target in ["send_message", "inspect_context"] {
                let request = meerkat_core::ToolApplicationRequest {
                    tool_call_id: "committed".into(),
                    extension: "test/app".into(),
                    operation: meerkat_core::ToolApplicationOperation::CallTool {
                        name: target.into(),
                        arguments: serde_json::json!({}),
                    },
                };
                let result = dispatcher
                    .resolve_tool_application(
                        "inspect_context",
                        &request,
                        &serde_json::Value::Null,
                        &ToolDispatchContext::default(),
                    )
                    .await;
                if target == "send_message" {
                    assert!(
                        matches!(result, Err(ToolError::AccessDenied { .. })),
                        "the comms wrapper owns this target, not the app source"
                    );
                } else {
                    assert!(matches!(
                        result,
                        Ok(meerkat_core::tool_application::ToolApplicationResolution::Call { .. })
                    ));
                }
            }
        }
    }

    #[tokio::test]
    async fn comms_wrapper_preserves_dispatch_context_for_inner_tools() {
        let (router, trusted_peers) = test_router();
        let dispatcher = CommsToolDispatcher::with_inner(
            router,
            trusted_peers,
            Arc::new(ContextAwareDispatcher::new()),
        );
        let args_raw = serde_json::value::RawValue::from_string("{}".to_string())
            .expect("empty object should be valid raw JSON");
        let call = ToolCallView {
            id: "ctx-1",
            name: "inspect_context",
            args: &args_raw,
        };
        let context = ToolDispatchContext::from_current_turn_input(
            &meerkat_core::ContentInput::Blocks(vec![meerkat_core::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc".into(),
            }]),
        );

        let outcome = dispatcher
            .dispatch_with_context(call, &context)
            .await
            .expect("wrapped inner tool should dispatch");
        let payload: serde_json::Value = serde_json::from_str(&outcome.result.text_content())
            .expect("tool result should be JSON");
        assert_eq!(payload["saw_context_image"], true);
    }

    #[tokio::test]
    async fn dyn_comms_wrapper_preserves_dispatch_context_for_inner_tools() {
        let (router, trusted_peers) = test_router();
        let dispatcher = DynCommsToolDispatcher::new(
            router,
            trusted_peers,
            Arc::new(ContextAwareDispatcher::new()),
        );
        let args_raw = serde_json::value::RawValue::from_string("{}".to_string())
            .expect("empty object should be valid raw JSON");
        let call = ToolCallView {
            id: "ctx-1",
            name: "inspect_context",
            args: &args_raw,
        };
        let context = ToolDispatchContext::from_current_turn_input(
            &meerkat_core::ContentInput::Blocks(vec![meerkat_core::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc".into(),
            }]),
        );

        let outcome = dispatcher
            .dispatch_with_context(call, &context)
            .await
            .expect("wrapped inner tool should dispatch");
        let payload: serde_json::Value = serde_json::from_str(&outcome.result.text_content())
            .expect("tool result should be JSON");
        assert_eq!(payload["saw_context_image"], true);
    }

    #[tokio::test]
    async fn comms_wrapper_preserves_catalog_and_forwards_hybrid_execution_resolution() {
        let (router, trusted_peers) = test_router();
        let dispatcher = CommsToolDispatcher::with_inner(
            router,
            trusted_peers,
            Arc::new(HybridExecutionDispatcher::new()),
        );
        let catalog = dispatcher.tool_catalog();
        let hybrid = catalog
            .iter()
            .find(|entry| entry.tool.name == "hybrid_lookup")
            .expect("hybrid inner tool remains in exact catalog");
        assert!(
            hybrid
                .execution
                .supported_modes()
                .contains(&meerkat_core::ToolExecutionMode::Detached),
            "wrapper must preserve the exact inner execution contract"
        );

        let args = serde_json::value::RawValue::from_string(r#"{"detach":true}"#.to_string())
            .expect("valid hybrid arguments");
        let call = ToolCallView {
            id: "hybrid-generic",
            name: "hybrid_lookup",
            args: &args,
        };
        let context = ToolDispatchContext::default();
        let plan = dispatcher
            .resolve_execution_plan(call, &context, &execution_resolution_context())
            .expect("allowed inner plan should resolve");

        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Detached);
        dispatcher
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect("generic comms wrapper forwards the resolved plan");
    }

    #[tokio::test]
    async fn dyn_comms_wrapper_forwards_hybrid_execution_resolution() {
        let (router, trusted_peers) = test_router();
        let dispatcher = DynCommsToolDispatcher::new(
            router,
            trusted_peers,
            Arc::new(HybridExecutionDispatcher::new()),
        );
        assert!(dispatcher.tool_catalog_capabilities().exact_catalog);
        let catalog = dispatcher.tool_catalog();
        let hybrid = catalog
            .iter()
            .find(|entry| entry.tool.name == "hybrid_lookup")
            .expect("hybrid inner tool remains in exact catalog");
        assert!(
            hybrid
                .execution
                .supported_modes()
                .contains(&meerkat_core::ToolExecutionMode::Detached),
            "dynamic wrapper must preserve the exact inner execution contract"
        );
        let args = serde_json::value::RawValue::from_string(r#"{"detach":true}"#.to_string())
            .expect("valid hybrid arguments");
        let call = ToolCallView {
            id: "hybrid-dyn",
            name: "hybrid_lookup",
            args: &args,
        };
        let context = ToolDispatchContext::default();
        let plan = dispatcher
            .resolve_execution_plan(call, &context, &execution_resolution_context())
            .expect("allowed inner plan should resolve");

        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Detached);
        dispatcher
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect("dynamic comms wrapper forwards the resolved plan");
    }

    #[tokio::test]
    async fn generic_comms_wrapper_keeps_one_local_winner_when_inner_duplicates_name() {
        let (router, trusted_peers) = test_router();
        let inner = Arc::new(DuplicateCommsDispatcher::new());
        let dispatcher = CommsToolDispatcher::with_inner(router, trusted_peers, Arc::clone(&inner));

        assert!(dispatcher.tool_catalog_capabilities().exact_catalog);
        assert!(
            dispatcher
                .tool_catalog_capabilities()
                .may_require_catalog_control_plane
        );
        assert_eq!(
            dispatcher
                .tools()
                .iter()
                .filter(|tool| tool.name == "peers")
                .count(),
            1,
            "provider tools must contain one canonical comms winner"
        );
        let catalog = dispatcher.tool_catalog();
        let peers = catalog
            .iter()
            .filter(|entry| entry.tool.name == "peers")
            .collect::<Vec<_>>();
        assert_eq!(peers.len(), 1, "exact catalog must contain one winner");
        assert_eq!(
            peers[0]
                .tool
                .provenance
                .as_ref()
                .map(|value| value.kind.clone()),
            Some(ToolSourceKind::Comms),
            "the wrapper-owned comms definition must win"
        );
        assert_eq!(
            peers[0].execution.default_mode(),
            meerkat_core::ToolExecutionMode::Fast,
            "the inner duplicate's detached contract must not leak through"
        );

        let args =
            serde_json::value::RawValue::from_string("{}".to_string()).expect("valid arguments");
        let plan = dispatcher
            .resolve_execution_plan(
                ToolCallView {
                    id: "generic-peers-plan",
                    name: "peers",
                    args: &args,
                },
                &ToolDispatchContext::default(),
                &execution_resolution_context(),
            )
            .expect("local peers plan should resolve");
        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Fast);
        dispatcher
            .dispatch(ToolCallView {
                id: "generic-peers-dispatch",
                name: "peers",
                args: &args,
            })
            .await
            .expect("local peers dispatch should succeed");
        assert!(
            !inner.dispatched.load(Ordering::SeqCst),
            "dispatch must follow the same local winner as tools/catalog/resolution"
        );
    }

    #[tokio::test]
    async fn dyn_comms_wrapper_keeps_one_local_winner_when_inner_duplicates_name() {
        let (router, trusted_peers) = test_router();
        let inner = Arc::new(DuplicateCommsDispatcher::new());
        let inner_dispatcher: Arc<dyn AgentToolDispatcher> = inner.clone();
        let dispatcher = DynCommsToolDispatcher::new(router, trusted_peers, inner_dispatcher);

        assert!(dispatcher.tool_catalog_capabilities().exact_catalog);
        assert!(
            dispatcher
                .tool_catalog_capabilities()
                .may_require_catalog_control_plane
        );
        assert_eq!(
            dispatcher
                .tools()
                .iter()
                .filter(|tool| tool.name == "peers")
                .count(),
            1,
            "provider tools must contain one canonical comms winner"
        );
        let catalog = dispatcher.tool_catalog();
        let peers = catalog
            .iter()
            .filter(|entry| entry.tool.name == "peers")
            .collect::<Vec<_>>();
        assert_eq!(peers.len(), 1, "exact catalog must contain one winner");
        assert_eq!(
            peers[0]
                .tool
                .provenance
                .as_ref()
                .map(|value| value.kind.clone()),
            Some(ToolSourceKind::Comms),
            "the wrapper-owned comms definition must win"
        );
        assert_eq!(
            peers[0].execution.default_mode(),
            meerkat_core::ToolExecutionMode::Fast,
            "the inner duplicate's detached contract must not leak through"
        );

        let args =
            serde_json::value::RawValue::from_string("{}".to_string()).expect("valid arguments");
        let plan = dispatcher
            .resolve_execution_plan(
                ToolCallView {
                    id: "dyn-peers-plan",
                    name: "peers",
                    args: &args,
                },
                &ToolDispatchContext::default(),
                &execution_resolution_context(),
            )
            .expect("local peers plan should resolve");
        assert_eq!(plan.mode(), meerkat_core::ToolExecutionMode::Fast);
        dispatcher
            .dispatch(ToolCallView {
                id: "dyn-peers-dispatch",
                name: "peers",
                args: &args,
            })
            .await
            .expect("local peers dispatch should succeed");
        assert!(
            !inner.dispatched.load(Ordering::SeqCst),
            "dispatch must follow the same local winner as tools/catalog/resolution"
        );
    }

    #[tokio::test]
    async fn runtime_less_semantic_send_request_returns_typed_unavailable() {
        let (router, trusted_peers) = test_router();
        let dispatcher = CommsToolDispatcher::new(router, trusted_peers);
        let args_raw = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "peer_id": meerkat_core::comms::PeerId::new(),
                "intent": "review",
                "params": {"file": "main.rs"},
                "handling_mode": "steer"
            })
            .to_string(),
        )
        .expect("valid args");
        let call = ToolCallView {
            id: "test-1",
            name: "send_request",
            args: &args_raw,
        };

        let result = dispatcher.dispatch(call).await;
        assert!(matches!(
            result,
            Err(ToolError::Unavailable {
                reason: meerkat_core::ToolUnavailableReason::RuntimeCommandAuthorityUnavailable,
                ..
            })
        ));
    }

    /// ROW #63 gate: a comms tool call whose arguments are not a JSON object
    /// (string literal / array / number) must fail closed with a typed
    /// `InvalidArguments` error at the dispatcher boundary, never reaching
    /// `handle_tools_call_with_context` with a `Value::String` fallback.
    #[tokio::test]
    async fn non_object_comms_args_return_invalid_arguments() {
        for raw in [r#""just a string""#, "[1, 2, 3]", "42"] {
            let (router, trusted_peers) = test_router();
            let dispatcher = CommsToolDispatcher::new(router, trusted_peers);
            let args_raw = serde_json::value::RawValue::from_string(raw.to_string())
                .expect("raw JSON literal");
            let call = ToolCallView {
                id: "row63-1",
                name: "send_message",
                args: &args_raw,
            };
            let result = dispatcher.dispatch(call).await;
            assert!(
                matches!(result, Err(ToolError::InvalidArguments { .. })),
                "non-object comms args ({raw}) must return InvalidArguments, got {result:?}"
            );
        }
    }

    /// ROW #63 gate (Dyn wrapper): same object-guarded boundary applies to the
    /// `DynCommsToolDispatcher` dispatch path.
    #[tokio::test]
    async fn dyn_non_object_comms_args_return_invalid_arguments() {
        let (router, trusted_peers) = test_router();
        let dispatcher = DynCommsToolDispatcher::new(
            router,
            trusted_peers,
            Arc::new(ContextAwareDispatcher::new()),
        );
        let args_raw = serde_json::value::RawValue::from_string(r#""not an object""#.to_string())
            .expect("raw JSON literal");
        let call = ToolCallView {
            id: "row63-dyn-1",
            name: "send_message",
            args: &args_raw,
        };
        let result = dispatcher.dispatch(call).await;
        assert!(
            matches!(result, Err(ToolError::InvalidArguments { .. })),
            "non-object comms args must return InvalidArguments, got {result:?}"
        );
    }

    #[test]
    fn runtime_less_tools_hide_semantic_request_response_tools() {
        let (router, trusted_peers) = test_router();
        let dispatcher = CommsToolDispatcher::new(router, trusted_peers);
        let tools = dispatcher.tools();
        let names = tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>();

        assert!(names.contains(&"send_message"));
        assert!(names.contains(&"peers"));
        assert!(!names.contains(&"send_request"));
        assert!(!names.contains(&"send_response"));
    }

    /// An inner dispatcher that declares one read and one write, so a wrapper
    /// that drops the declaration is visible as `Unknown`.
    struct DeclaringInnerDispatcher;

    #[async_trait]
    impl AgentToolDispatcher for DeclaringInnerDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            ["inner_read", "inner_write"]
                .into_iter()
                .map(|name| {
                    Arc::new(ToolDef {
                        audience: Default::default(),
                        name: name.into(),
                        description: String::new(),
                        input_schema: serde_json::json!({"type": "object"}),
                        provenance: None,
                    })
                })
                .collect::<Vec<_>>()
                .into()
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "inner".to_string(), false).into())
        }

        fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
            match tool_name {
                "inner_read" => meerkat_core::ToolMutationClass::ReadOnly,
                "inner_write" => meerkat_core::ToolMutationClass::Mutating,
                _ => meerkat_core::ToolMutationClass::Unknown,
            }
        }
    }

    /// A read-only execution policy admits only declared reads, so a wrapper
    /// that answered `Unknown` for the inner tools would leave the member able
    /// to execute nothing at all.
    #[test]
    fn comms_wrappers_forward_inner_mutation_declarations() {
        let (router, trusted_peers) = test_router();
        let inner: Arc<dyn AgentToolDispatcher> = Arc::new(DeclaringInnerDispatcher);
        let dyn_wrapper =
            DynCommsToolDispatcher::new(Arc::clone(&router), trusted_peers.clone(), inner);
        for (name, expected) in [
            ("inner_read", meerkat_core::ToolMutationClass::ReadOnly),
            ("inner_write", meerkat_core::ToolMutationClass::Mutating),
            ("peers", meerkat_core::ToolMutationClass::ReadOnly),
            ("send_message", meerkat_core::ToolMutationClass::Mutating),
            ("no_such_tool", meerkat_core::ToolMutationClass::Unknown),
        ] {
            assert_eq!(
                dyn_wrapper.tool_mutation_class(name),
                expected,
                "DynCommsToolDispatcher must report {name} as {expected:?}"
            );
        }

        let generic = CommsToolDispatcher::with_inner(
            Arc::clone(&router),
            trusted_peers.clone(),
            Arc::new(DeclaringInnerDispatcher),
        );
        assert_eq!(
            generic.tool_mutation_class("inner_read"),
            meerkat_core::ToolMutationClass::ReadOnly
        );
        assert_eq!(
            generic.tool_mutation_class("send_message"),
            meerkat_core::ToolMutationClass::Mutating
        );

        // No inner dispatcher: comms tools are still declared, everything else
        // is unknown and therefore denied under read-only intent.
        let bare = CommsToolDispatcher::new(router, trusted_peers);
        assert_eq!(
            bare.tool_mutation_class("peers"),
            meerkat_core::ToolMutationClass::ReadOnly
        );
        assert_eq!(
            bare.tool_mutation_class("inner_read"),
            meerkat_core::ToolMutationClass::Unknown
        );
    }
}
