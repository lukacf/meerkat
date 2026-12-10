//! The WorkGraph tools as one session is offered them.

use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::agent::{
    BindOutcome, DispatcherCapabilities, ExternalToolUpdate, OpsLifecycleBindError,
};
use meerkat_core::error::ToolError;
use meerkat_core::ops::ToolDispatchOutcome;
use meerkat_core::types::{SessionId, ToolCallView, ToolDef};
use meerkat_core::{
    AgentToolDispatcher, ToolCatalogCapabilities, ToolCatalogEntry, ToolDispatchContext,
    ToolExecutionResolutionError,
};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::{GoalAttentionTarget, WorkOwnerKey};

#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::RwLock;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::RwLock;

/// The tools whose waiter this adapter binds: the wait, which names who is
/// woken, and the status read, which names whose waits are read.
const WAIT_TOOL: &str = "workgraph_wait";
const WAIT_STATUS_TOOL: &str = "workgraph_wait_status";

/// Whether `tool_name` takes a waiter that this adapter binds.
fn binds_waiter(tool_name: &str) -> bool {
    tool_name == WAIT_TOOL || tool_name == WAIT_STATUS_TOOL
}
/// The argument of the raw tool that names the waiter.
const WAITER_ARGUMENT: &str = "waiter";

/// Session-scoped adapter for the agent-facing WorkGraph tools.
///
/// The composition that builds a session wraps the WorkGraph tools it mounts
/// for that session in this adapter, naming the session the tools are built
/// for. The raw `workgraph_wait` takes the waiter as an argument, for a
/// caller that is not an agent. An agent does not get to name who is woken:
/// through this adapter the waiter is the session the tools were built for,
/// never a value of the call. The wait it offers has no `waiter` argument, a
/// call that carries one is refused before the wrapped tools see it, and a
/// call without one reaches them with that session as the waiter. Every
/// other tool passes through as the wrapped tools define and run it.
///
/// The status read (`workgraph_wait_status`) is bound the same way: an agent
/// reads the waits of the session its tools were built for, is offered no
/// `waiter` argument, and a call that carries one is refused.
///
/// A mob member is not a session: its sessions come and go while the member
/// stays. The composition that builds a member's session binds the waiter to
/// the member's owner key with [`Self::for_owner`]; the wait then records
/// that owner and no session id, and everything else is the same.
///
/// The calls of one session are made in order. The tool calls of one model
/// response are polled by one task in the response's order, and a call
/// through this adapter is made only once every earlier call through it has
/// its answer. So a later call of a response reads what an earlier one
/// wrote, and a write that names the revision an earlier write of the same
/// response leaves is admitted. The calls of another session, which has an
/// adapter of its own, and the tools outside the wrapped ones wait for none
/// of this. A call that is dropped (its deadline passed, its run was
/// aborted) lets the next one start at once, unless a write of it is under
/// way in the store: that write keeps the call's place until it has been
/// made and told, so the session's next call is applied after it. A write
/// that waits for the file's write lock when its caller is dropped is such
/// a write, and the next call then waits with it.
pub struct CurrentSessionWorkGraphToolDispatcher {
    inner: Arc<dyn AgentToolDispatcher>,
    waiter: BoundWaiter,
    /// The place of a call among this session's calls: taken at the call's
    /// first poll, kept until the call has its answer, and given to the
    /// calls that wait in the order they asked for it (the lock is fair,
    /// and only its write side is ever taken). A write whose caller is
    /// dropped keeps the place it was made in until it has ended
    /// ([`crate::write_unit`]), which is why the place is owned and not
    /// borrowed from this adapter.
    in_order: Arc<RwLock<()>>,
    /// The definitions built for the wrapped tools' wait and status read
    /// of the latest listing ([`BoundDefinitions`]).
    bound_definitions: BoundDefinitions,
}

/// The wait and the status read as a [`CurrentSessionWorkGraphToolDispatcher`]
/// has built them from the wrapped tools' own, for the wrapped definitions
/// of its latest listing.
///
/// A shown definition is read from the wrapped definition and from whether
/// the adapter is bound to a session or to an owner, which is set when the
/// adapter is built and never changes. So it is built once for a wrapped
/// definition and listed for as long as the wrapped tools list that same
/// definition. Each entry holds the wrapped definition it was built from,
/// which is how the next listing recognises it: while the entry lives no
/// other definition can be that object.
///
/// Every listing keeps the entries of the definitions it listed and no
/// other: nothing is kept of a wrapped definition that is listed no more.
/// The entries go with the adapter.
#[derive(Default)]
struct BoundDefinitions {
    of_latest_listing: std::sync::Mutex<Vec<BoundDefinition>>,
}

struct BoundDefinition {
    /// The wrapped tools' definition `shown` was built from.
    wrapped: Arc<ToolDef>,
    shown: Arc<ToolDef>,
}

/// Who the waits opened through one adapter wake. Set by the composition
/// that builds the tools, never by a call.
#[derive(Debug, Clone)]
enum BoundWaiter {
    Session(SessionId),
    Owner(WorkOwnerKey),
}

impl BoundWaiter {
    fn target(&self) -> GoalAttentionTarget {
        match self {
            Self::Session(session_id) => GoalAttentionTarget::Session {
                session_id: session_id.clone(),
            },
            Self::Owner(owner_key) => GoalAttentionTarget::Owner {
                owner_key: owner_key.clone(),
            },
        }
    }

    /// The caller as the tool's texts name it.
    fn caller(&self) -> &'static str {
        match self {
            Self::Session(_) => "session",
            Self::Owner(_) => "agent",
        }
    }
}

impl CurrentSessionWorkGraphToolDispatcher {
    pub fn new(inner: Arc<dyn AgentToolDispatcher>, current_session_id: SessionId) -> Self {
        Self {
            inner,
            waiter: BoundWaiter::Session(current_session_id),
            in_order: Arc::new(RwLock::new(())),
            bound_definitions: BoundDefinitions::default(),
        }
    }

    /// The same adapter with the waiter bound to an owner key instead of a
    /// session: the waiter of every wait opened through it is
    /// `GoalAttentionTarget::Owner { owner_key }`. `owner_key` comes from
    /// the composition (a mob member's [`WorkOwnerKey::mob_agent`] key),
    /// never from the agent.
    pub fn for_owner(inner: Arc<dyn AgentToolDispatcher>, owner_key: WorkOwnerKey) -> Self {
        Self {
            inner,
            waiter: BoundWaiter::Owner(owner_key),
            in_order: Arc::new(RwLock::new(())),
            bound_definitions: BoundDefinitions::default(),
        }
    }

    /// The place of one call among this session's calls, once every earlier
    /// call through this adapter has given its own back.
    async fn place(&self) -> crate::write_unit::PlaceOfACall {
        crate::write_unit::PlaceOfACall::held(Arc::clone(&self.in_order).write_owned().await)
    }

    /// The arguments a `workgraph_wait` call reaches the wrapped tools with:
    /// the call's own, parsed once, with this adapter's bound waiter. A call
    /// that names a waiter, whatever the value, is refused.
    fn bound_wait_arguments(&self, call: &ToolCallView<'_>) -> Result<Box<RawValue>, ToolError> {
        let args: Value = serde_json::from_str(call.args.get()).map_err(|error| {
            ToolError::invalid_arguments(
                call.name,
                format!("invalid WorkGraph tool-call arguments JSON: {error}"),
            )
        })?;
        let Value::Object(mut object) = args else {
            return Err(ToolError::invalid_arguments(
                call.name,
                "WorkGraph tools require object arguments",
            ));
        };
        let caller = self.waiter.caller();
        if object.contains_key(WAITER_ARGUMENT) {
            return Err(ToolError::invalid_arguments(
                call.name,
                format!(
                    "the waiter of a wait is the calling {caller} and cannot be named; \
                     call again without the `waiter` argument"
                ),
            ));
        }
        let waiter = serde_json::to_value(self.waiter.target()).map_err(|error| {
            ToolError::invalid_arguments(
                call.name,
                format!("failed to encode the calling {caller} as the waiter: {error}"),
            )
        })?;
        object.insert(WAITER_ARGUMENT.to_string(), waiter);
        RawValue::from_string(Value::Object(object).to_string()).map_err(|error| {
            ToolError::invalid_arguments(
                call.name,
                format!("failed to encode the bound wait arguments: {error}"),
            )
        })
    }

    /// The definition an agent is shown for `tool`: the wait without its
    /// `waiter` argument, every other tool as it is.
    fn shown_tool_def(&self, tool: &Arc<ToolDef>) -> Arc<ToolDef> {
        if !binds_waiter(tool.name.as_str()) {
            return Arc::clone(tool);
        }
        let mut rewritten = tool.as_ref().clone();
        rewritten.description = if tool.name == WAIT_STATUS_TOOL {
            format!(
                "{} The waits read are those of the {} that calls this tool; whose waits is not an argument.",
                rewritten.description,
                self.waiter.caller()
            )
        } else {
            format!(
                "{} The waiter is the {} that calls this tool; it is not an argument.",
                rewritten.description,
                self.waiter.caller()
            )
        };
        if let Some(schema) = rewritten.input_schema.as_object_mut() {
            if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
                properties.remove(WAITER_ARGUMENT);
            }
            if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
                required.retain(|name| name.as_str() != Some(WAITER_ARGUMENT));
            }
        }
        Arc::new(rewritten)
    }

    /// The definitions an agent is shown for `wrapped`, in its order: the
    /// wait and the status read as this adapter built them from these same
    /// wrapped definitions at an earlier listing, built now where it has
    /// not, and every other tool as it is.
    fn shown_tool_defs<'a>(
        &self,
        wrapped: impl Iterator<Item = &'a Arc<ToolDef>>,
    ) -> Vec<Arc<ToolDef>> {
        let mut kept = self
            .bound_definitions
            .of_latest_listing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut listed = Vec::new();
        let shown = wrapped
            .map(|tool| {
                if !binds_waiter(tool.name.as_str()) {
                    return Arc::clone(tool);
                }
                let shown = kept
                    .iter()
                    .find(|known| Arc::ptr_eq(&known.wrapped, tool))
                    .map_or_else(
                        || self.shown_tool_def(tool),
                        |known| Arc::clone(&known.shown),
                    );
                listed.push(BoundDefinition {
                    wrapped: Arc::clone(tool),
                    shown: Arc::clone(&shown),
                });
                shown
            })
            .collect();
        *kept = listed;
        shown
    }
}

fn plan_refusal(tool_name: &str, error: ToolError) -> ToolExecutionResolutionError {
    match error {
        ToolError::InvalidArguments { reason, .. } => {
            ToolExecutionResolutionError::InvalidArguments {
                tool_name: tool_name.to_string(),
                reason,
            }
        }
        other => ToolExecutionResolutionError::InvalidArguments {
            tool_name: tool_name.to_string(),
            reason: format!("wait arguments could not be bound before dispatch: {other}"),
        },
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CurrentSessionWorkGraphToolDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.shown_tool_defs(self.inner.tools().iter()).into()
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

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        let wrapped = self.inner.tool_catalog();
        let shown = self.shown_tool_defs(wrapped.iter().map(|entry| &entry.tool));
        wrapped
            .iter()
            .zip(shown)
            .map(|(entry, tool)| {
                let mut shown = entry.clone();
                shown.tool = tool;
                shown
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
    ) -> Result<meerkat_core::EphemeralToolBindingFingerprint, ToolExecutionResolutionError> {
        // The binding an agent sees is the definition this adapter shows,
        // resting on the wrapped tools' own binding.
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == tool_name)
            .ok_or_else(|| ToolExecutionResolutionError::NotFound {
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
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, ToolExecutionResolutionError> {
        if !binds_waiter(call.name) {
            return self
                .inner
                .resolve_execution_plan(call, dispatch_context, resolution_context);
        }
        let bound = self
            .bound_wait_arguments(&call)
            .map_err(|error| plan_refusal(call.name, error))?;
        self.inner.resolve_execution_plan(
            ToolCallView {
                id: call.id,
                name: call.name,
                args: &bound,
            },
            dispatch_context,
            resolution_context,
        )
    }

    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), ToolExecutionResolutionError> {
        if !binds_waiter(call.name) {
            return self
                .inner
                .validate_resolved_execution_plan(call, resolution_context, plan);
        }
        let bound = self
            .bound_wait_arguments(&call)
            .map_err(|error| plan_refusal(call.name, error))?;
        self.inner.validate_resolved_execution_plan(
            ToolCallView {
                id: call.id,
                name: call.name,
                args: &bound,
            },
            resolution_context,
            plan,
        )
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }

    fn adjudicates_tool_grants(&self) -> bool {
        self.inner.adjudicates_tool_grants()
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        let place = self.place().await;
        place
            .while_calling(async {
                if !binds_waiter(call.name) {
                    return self.inner.dispatch(call).await;
                }
                let bound = self.bound_wait_arguments(&call)?;
                self.inner
                    .dispatch(ToolCallView {
                        id: call.id,
                        name: call.name,
                        args: &bound,
                    })
                    .await
            })
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let place = self.place().await;
        place
            .while_calling(async {
                if !binds_waiter(call.name) {
                    return self.inner.dispatch_with_context(call, context).await;
                }
                let bound = self.bound_wait_arguments(&call)?;
                self.inner
                    .dispatch_with_context(
                        ToolCallView {
                            id: call.id,
                            name: call.name,
                            args: &bound,
                        },
                        context,
                    )
                    .await
            })
            .await
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let place = self.place().await;
        place
            .while_calling(async {
                if !binds_waiter(call.name) {
                    return self
                        .inner
                        .dispatch_resolved_with_context(call, context, plan)
                        .await;
                }
                let bound = self.bound_wait_arguments(&call)?;
                self.inner
                    .dispatch_resolved_with_context(
                        ToolCallView {
                            id: call.id,
                            name: call.name,
                            args: &bound,
                        },
                        context,
                        plan,
                    )
                    .await
            })
            .await
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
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
        registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
        owner_bridge_session_id: SessionId,
    ) -> Result<BindOutcome, OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self).map_err(|_| OpsLifecycleBindError::SharedOwnership)?;
        // An inner dispatcher that needs the binding but is still shared
        // cannot be rebound; leaving it unbound would drop its registry.
        if Arc::strong_count(&owned.inner) != 1 {
            if owned.inner.capabilities().ops_lifecycle {
                return Err(OpsLifecycleBindError::SharedOwnership);
            }
            return Ok(BindOutcome::Skipped(Arc::new(owned)));
        }
        let outcome = owned
            .inner
            .bind_ops_lifecycle(registry, owner_bridge_session_id)?;
        let bound = outcome.was_bound();
        let rewrapped = Arc::new(Self {
            inner: outcome.into_dispatcher(),
            waiter: owned.waiter,
            // The same session's place: this value is the only owner of
            // the adapter here, so no call holds or waits for it.
            in_order: owned.in_order,
            // Built again from what the rebound tools list.
            bound_definitions: BoundDefinitions::default(),
        });
        Ok(if bound {
            BindOutcome::Bound(rewrapped)
        } else {
            BindOutcome::Skipped(rewrapped)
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod kept_definition_rows;

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    use chrono::{Duration, Utc};
    use serde_json::value::RawValue;
    use serde_json::{Value, json};

    use crate::{MemoryWorkGraphStore, WorkGraphService, WorkGraphToolSurface, WorkNamespace};

    const WAIT: &str = "workgraph_wait";

    /// The timer of a host that arms every deadline. The wait is offered
    /// only where a host has lent one.
    struct ArmingTimer;

    #[async_trait]
    impl crate::WorkWaitTimer for ArmingTimer {
        async fn arm(
            &self,
            request: &crate::WorkWaitTimerRequest,
        ) -> Result<crate::WorkWaitTimerArmed, crate::WorkWaitTimerError> {
            Ok(crate::WorkWaitTimerArmed::new(
                format!("deadline-of-{}", request.wait_id),
                crate::WorkWaitWakeDelivery::Delivered,
                vec![
                    crate::WorkWaitWakeTargetKind::Session,
                    crate::WorkWaitWakeTargetKind::MobAgentOwner,
                ],
            ))
        }

        fn wakes_may_be_owed(&self) {}
    }

    /// A service over a memory store that a host serves: its timer is
    /// installed.
    fn hosted_service() -> WorkGraphService {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "wait-realm",
            WorkNamespace::default(),
        );
        service
            .wait_timer_slot()
            .expect("the memory store keeps a timer slot")
            .install(Arc::new(ArmingTimer));
        service
    }

    fn raw(args: &Value) -> Box<RawValue> {
        RawValue::from_string(args.to_string()).expect("raw tool arguments")
    }

    fn view<'a>(name: &'a str, args: &'a RawValue) -> ToolCallView<'a> {
        ToolCallView {
            id: "call-wait-row",
            name,
            args,
        }
    }

    /// One call through `dispatcher`, answered as the tool's JSON result.
    async fn call(
        dispatcher: &dyn AgentToolDispatcher,
        name: &str,
        args: Value,
    ) -> Result<Value, ToolError> {
        let args = raw(&args);
        let outcome = dispatcher.dispatch(view(name, &args)).await?;
        Ok(serde_json::from_str(&outcome.result.text_content()).expect("tool result as JSON"))
    }

    fn resolution_context() -> meerkat_core::ToolExecutionResolutionContext {
        meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("deadline chain"),
        )
    }

    fn definition(tools: &[Arc<ToolDef>], name: &str) -> Value {
        let tool = tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("{name} is offered"));
        serde_json::to_value(tool.as_ref()).expect("tool definition as JSON")
    }

    fn names_waiter(definition: &Value) -> (bool, bool) {
        let schema = &definition["input_schema"];
        let property = schema["properties"].get("waiter").is_some();
        let required = schema["required"]
            .as_array()
            .expect("a list of required arguments")
            .iter()
            .any(|name| name == "waiter");
        (property, required)
    }

    /// A claimed, open item, created and claimed through `dispatcher`. An
    /// agent's write answers a receipt; this helper reads the whole item,
    /// so each of its writes asks for it.
    async fn open_item(dispatcher: &dyn AgentToolDispatcher, title: &str) -> Value {
        let created = call(
            dispatcher,
            "workgraph_create",
            json!({ "title": title, "answer": "full" }),
        )
        .await
        .expect("create passes through")["item"]
            .clone();
        call(
            dispatcher,
            "workgraph_claim",
            json!({
                "id": created["id"],
                "expected_revision": created["revision"],
                "owner": { "key": { "kind": "label", "id": "owning-worker" } },
                "answer": "full",
            }),
        )
        .await
        .expect("claim passes through")["item"]
            .clone()
    }

    async fn close(dispatcher: &dyn AgentToolDispatcher, item: &Value) {
        call(
            dispatcher,
            "workgraph_close",
            json!({
                "id": item["id"],
                "expected_revision": item["revision"],
                "status": "completed",
            }),
        )
        .await
        .expect("close passes through");
    }

    /// The wakes WorkGraph owes after a close: one per wait that was open on
    /// the closed item, so none means no wait was opened.
    async fn owed_wakes(service: &WorkGraphService) -> Vec<Value> {
        let wakes = service
            .undelivered_wait_wakes(None, None, 16)
            .await
            .expect("the host's read of owed wakes");
        serde_json::to_value(wakes)
            .expect("wakes as JSON")
            .as_array()
            .expect("a list of wakes")
            .clone()
    }

    fn refusal_names_the_calling_session(reason: &str) -> bool {
        reason.contains("calling session") && reason.contains("waiter")
    }

    /// The waiter of a wait an agent opens is the session the tools were
    /// built for. The agent is not offered a `waiter` argument and a call
    /// that carries one is refused before the WorkGraph tools see it, whoever
    /// it names; the raw tool below the adapter keeps the argument for a
    /// caller that is not an agent.
    #[tokio::test]
    async fn an_agent_cannot_name_the_waiter_of_its_wait() {
        let service = hosted_service();
        let inner: Arc<dyn AgentToolDispatcher> =
            Arc::new(WorkGraphToolSurface::new(service.clone()));
        let bound = SessionId::parse("019e63c2-0000-7000-8000-0000000000c1").expect("session id");
        let other = SessionId::parse("019e63c2-0000-7000-8000-0000000000c2").expect("session id");
        let bound_waiter = json!({ "kind": "session", "session_id": bound });
        let agent_tools =
            CurrentSessionWorkGraphToolDispatcher::new(Arc::clone(&inner), bound.clone());
        let deadline = (Utc::now() + Duration::hours(1)).to_rfc3339();
        let context = ToolDispatchContext::default();
        let resolution = resolution_context();
        let mut wrong: Vec<String> = Vec::new();

        // What the agent is offered: the wait without a waiter, everything
        // else exactly as the WorkGraph tools define it.
        assert_eq!(
            names_waiter(&definition(&inner.tools(), WAIT)),
            (true, true),
            "the raw tool takes the waiter as a required argument"
        );
        let offered = agent_tools.tools();
        let cataloged = agent_tools
            .tool_catalog()
            .iter()
            .map(|entry| Arc::clone(&entry.tool))
            .collect::<Vec<_>>();
        for (place, tools) in [
            ("tools()", &offered[..]),
            ("tool_catalog()", &cataloged[..]),
        ] {
            let wait = definition(tools, WAIT);
            if names_waiter(&wait) != (false, false) {
                wrong.push(format!(
                    "{place} offers the agent a waiter argument: {}",
                    wait["input_schema"]
                ));
            }
            for argument in ["id", "until", "deadline_at"] {
                assert!(
                    wait["input_schema"]["properties"].get(argument).is_some()
                        && wait["input_schema"]["required"]
                            .as_array()
                            .expect("required arguments")
                            .iter()
                            .any(|name| name == argument),
                    "{place} keeps `{argument}` as a required argument: {wait}"
                );
            }
            for tool in inner
                .tools()
                .iter()
                .filter(|tool| !binds_waiter(tool.name.as_str()))
            {
                assert_eq!(
                    definition(tools, tool.name.as_str()),
                    serde_json::to_value(tool.as_ref()).expect("tool definition as JSON"),
                    "{place} leaves {} as the WorkGraph tools define it",
                    tool.name
                );
            }
        }
        assert_eq!(offered.len(), inner.tools().len());

        // A call that names a waiter is refused on every path a call takes,
        // whether it names another session or the caller's own.
        let named_item = open_item(&agent_tools, "item of the refused waits").await;
        let unnamed_args = json!({
            "id": named_item["id"],
            "until": "closed",
            "deadline_at": deadline,
        });
        let unnamed_plan = inner
            .resolve_execution_plan(view(WAIT, &raw(&unnamed_args)), &context, &resolution)
            .expect("the raw tool resolves a plan for a wait");
        for (whose, session) in [("another session", &other), ("its own session", &bound)] {
            let mut named_args = unnamed_args.clone();
            named_args["waiter"] = json!({ "kind": "session", "session_id": session });
            let named = raw(&named_args);
            let refusals = [
                (
                    "dispatch",
                    agent_tools.dispatch(view(WAIT, &named)).await.map(|_| ()),
                ),
                (
                    "dispatch_with_context",
                    agent_tools
                        .dispatch_with_context(view(WAIT, &named), &context)
                        .await
                        .map(|_| ()),
                ),
                (
                    "dispatch_resolved_with_context",
                    agent_tools
                        .dispatch_resolved_with_context(view(WAIT, &named), &context, &unnamed_plan)
                        .await
                        .map(|_| ()),
                ),
            ];
            for (path, answer) in refusals {
                match answer {
                    Err(ToolError::InvalidArguments { name, reason })
                        if name == WAIT && refusal_names_the_calling_session(&reason) => {}
                    answer => wrong.push(format!(
                        "{path} of a wait naming {whose} as the waiter was not refused as \
                         invalid arguments that say the waiter is the calling session: {answer:?}"
                    )),
                }
            }
            match agent_tools.resolve_execution_plan(view(WAIT, &named), &context, &resolution) {
                Err(meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                    tool_name,
                    reason,
                }) if tool_name == WAIT && refusal_names_the_calling_session(&reason) => {}
                answer => wrong.push(format!(
                    "resolve_execution_plan of a wait naming {whose} as the waiter was not \
                     refused: {:?}",
                    answer.map(|plan| plan.mode())
                )),
            }
        }
        close(&agent_tools, &named_item).await;
        let owed = owed_wakes(&service).await;
        if !owed.is_empty() {
            wrong.push(format!(
                "a refused call opened a wait: its close owes {owed:?}"
            ));
        }
        for wake in &owed {
            let delivered = serde_json::from_value(json!({
                "wait_id": wake["wait_id"],
                "recipient": wake["recipient"]["kind"],
            }))
            .expect("delivery report");
            service
                .record_wait_wake_delivered(delivered)
                .await
                .expect("the delivery report");
        }

        // A call that names nobody opens a wait whose waiter is the session
        // the tools were built for, on the resolved path a turn takes and on
        // the plain one.
        let waited_item = open_item(&agent_tools, "item the session waits for").await;
        let args = raw(&json!({
            "id": waited_item["id"],
            "until": "closed",
            "deadline_at": deadline,
        }));
        let mut opened = Vec::new();
        match agent_tools.resolve_execution_plan(view(WAIT, &args), &context, &resolution) {
            Ok(plan) => opened.push((
                "dispatch_resolved_with_context",
                agent_tools
                    .dispatch_resolved_with_context(view(WAIT, &args), &context, &plan)
                    .await,
            )),
            Err(error) => wrong.push(format!(
                "a wait that names no waiter resolves no plan: {error:?}"
            )),
        }
        opened.push(("dispatch", agent_tools.dispatch(view(WAIT, &args)).await));
        let mut waits = 0;
        for (path, answer) in opened {
            match answer {
                Ok(outcome) => {
                    let wait: Value = serde_json::from_str(&outcome.result.text_content())
                        .expect("tool result as JSON");
                    if wait["wait"]["waiter"] == bound_waiter {
                        waits += 1;
                    } else {
                        wrong.push(format!(
                            "{path} opened a wait whose waiter is not the bound session: {wait}"
                        ));
                    }
                }
                Err(error) => wrong.push(format!(
                    "{path} of a wait that names no waiter opened none: {error:?}"
                )),
            }
        }
        close(&agent_tools, &waited_item).await;
        let owed = owed_wakes(&service).await;
        if owed.len() != waits
            || owed
                .iter()
                .any(|wake| wake["recipient"]["target"] != bound_waiter)
        {
            wrong.push(format!(
                "the close of the waited item owes a wake to somebody other than the bound \
                 session, once per wait ({waits}): {owed:?}"
            ));
        }

        // Every other tool passes through untouched.
        let read = json!({ "id": waited_item["id"] });
        assert_eq!(
            call(&agent_tools, "workgraph_get", read.clone())
                .await
                .expect("get through the adapter"),
            call(inner.as_ref(), "workgraph_get", read)
                .await
                .expect("get on the raw tools"),
        );

        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
