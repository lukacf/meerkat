//! Tool gateway for composing multiple tool dispatchers
//!
//! The [`ToolGateway`] combines multiple tool dispatchers into a single unified
//! dispatcher. This enables composing core tool dispatchers (shell, task, MCP)
//! with infrastructure-provided tools (comms) without coupling them together.
//!
//! # Example
//!
//! ```text
//! use meerkat_core::{ToolGateway, ToolGatewayBuilder, AgentToolDispatcher};
//!
//! // Compose multiple dispatchers
//! let gateway = ToolGatewayBuilder::new()
//!     .add_dispatcher(base_dispatcher)
//!     .add_dispatcher(comms_dispatcher)
//!     .build()?;
//! ```

use crate::AgentToolDispatcher;
use crate::agent::ExternalToolUpdate;
use crate::error::ToolError;
use crate::event::ExternalToolDelta;
#[cfg(all(target_arch = "wasm32", test))]
use crate::tokio;
use crate::tool_catalog::{ToolCatalogCapabilities, ToolCatalogEntry, ToolUnavailableReason};
use crate::types::{ToolCallView, ToolDef, ToolName};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

// Process-local namespace for turn-local resolution witnesses. These IDs are
// deliberately neither serialized nor recovered.
static NEXT_EXECUTION_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

fn next_execution_authority_id() -> u64 {
    NEXT_EXECUTION_AUTHORITY_ID.fetch_add(1, Ordering::Relaxed)
}

/// Each composed child listed once per listing.
///
/// A listing is one synchronous computation of a composing dispatcher's
/// catalog or routing search: it starts at the outermost such computation on
/// this thread (a gateway's or dynamic composite's catalog, a dynamic
/// composite's routing or declaration search, or one child's listing) and
/// ends when that returns. Inside it, a child
/// that was already listed is answered with what it listed, so a composing
/// child asked for both its catalog and its list does not list its own
/// children twice, and the asks of one call grow with the composed levels by
/// addition, not by doubling.
///
/// Nothing outlives the listing: when the outermost call returns (or
/// unwinds) every recorded child is dropped. Two listings never share an
/// answer, so a later listing (the second fingerprint of a fenced
/// resolution, the next call) sees what each child lists then. The record
/// holds a reference to each child it names, so no other dispatcher can take
/// a recorded child's address while the listing lasts.
///
/// Why a record of one listing and not one ask of each child: a child that
/// is not exact gives two answers a composition needs, its catalog (the
/// execution contracts it states) and its list (the names it offers), and a
/// composing child computes each of them from its own children. No single
/// ask of the trait returns both, so the second answer would list the
/// grandchildren again; the record lets it reuse what the first listed. A
/// method that returns both in one pass would replace the record.
///
/// A listing is one synchronous call on one thread: no listing path awaits,
/// and the record is never borrowed while a child is called.
mod listing_once {
    use crate::AgentToolDispatcher;
    use crate::tool_catalog::ToolCatalogEntry;
    use std::cell::RefCell;
    use std::sync::Arc;

    type Listed = (Arc<dyn AgentToolDispatcher>, Arc<[ToolCatalogEntry]>);

    struct Listing {
        depth: usize,
        listed: Vec<Listed>,
    }

    thread_local! {
        static LISTING: RefCell<Listing> = const {
            RefCell::new(Listing {
                depth: 0,
                listed: Vec::new(),
            })
        };
    }

    /// Open while a child is being listed; the outermost one ends the listing.
    /// `None` when the thread's record is gone (the thread is ending): that
    /// listing then lists every child without a record.
    struct Open;

    impl Open {
        fn enter() -> Option<Self> {
            LISTING
                .try_with(|listing| listing.borrow_mut().depth += 1)
                .ok()
                .map(|()| Self)
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            let ended = LISTING
                .try_with(|listing| {
                    let mut listing = listing.borrow_mut();
                    listing.depth = listing.depth.saturating_sub(1);
                    if listing.depth == 0 {
                        std::mem::take(&mut listing.listed)
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default();
            // The children are released after the record's borrow ends.
            drop(ended);
        }
    }

    /// Run `listing` as one listing: every child it lists, at any depth and
    /// however often it is reached, is listed once, and the record ends when
    /// `listing` returns or unwinds (unless an outer listing is open).
    pub(super) fn within<R>(listing: impl FnOnce() -> R) -> R {
        let open = Open::enter();
        let result = listing();
        drop(open);
        result
    }

    /// What `child` lists in the current listing, listing it with `list`
    /// only the first time.
    pub(super) fn listed(
        child: &Arc<dyn AgentToolDispatcher>,
        list: fn(&dyn AgentToolDispatcher) -> Arc<[ToolCatalogEntry]>,
    ) -> Arc<[ToolCatalogEntry]> {
        let recorded = LISTING
            .try_with(|listing| {
                listing
                    .borrow()
                    .listed
                    .iter()
                    .find(|(listed, _)| std::ptr::addr_eq(Arc::as_ptr(listed), Arc::as_ptr(child)))
                    .map(|(_, entries)| Arc::clone(entries))
            })
            .ok()
            .flatten();
        if let Some(entries) = recorded {
            return entries;
        }
        let Some(open) = Open::enter() else {
            return list(child.as_ref());
        };
        let entries = list(child.as_ref());
        // When the thread's record is gone there is nothing to record into;
        // the listing is already right without it.
        let _ = LISTING.try_with(|listing| {
            listing
                .borrow_mut()
                .listed
                .push((Arc::clone(child), Arc::clone(&entries)));
        });
        drop(open);
        entries
    }
}

/// Entry for a dispatcher in the gateway.
struct DispatcherEntry {
    dispatcher: Arc<dyn AgentToolDispatcher>,
}

/// How a single dispatcher entry routes a given tool name. A flat, typed
/// three-way verdict (rather than `Option<Option<…>>`): the name is either not
/// surfaced by this entry, surfaced and callable, or surfaced but currently
/// unavailable for a typed reason.
enum EntryRouting {
    /// The entry does not surface this tool name live.
    NotSurfaced,
    /// The entry surfaces the tool and it is callable.
    Callable,
    /// The entry surfaces the tool but it is currently unavailable.
    Unavailable(ToolUnavailableReason),
}

/// Gateway-level routing verdict for a tool name: the single owning entry to
/// dispatch to, a typed unavailability, or no owner at all. Collisions are not
/// representable here — they fail closed as typed errors during resolution.
enum GatewayRouting<'a> {
    Dispatch(usize, &'a DispatcherEntry),
    Unavailable(ToolUnavailableReason),
    NotFound,
}

/// Dynamic composite routing verdict. It uses dispatcher borrows directly
/// because the dynamic compositor deliberately does not freeze ownership in a
/// build-time routing table.
enum DynamicRouting<'a> {
    Dispatch(usize, &'a dyn AgentToolDispatcher),
    Unavailable(ToolUnavailableReason),
    NotFound,
}

/// A tool dispatcher that composes multiple dispatchers into one.
///
/// The gateway validates the initial child catalogs for collisions and records
/// a typed routing table keyed by [`ToolName`] that owns the
/// `tool name -> owning dispatcher` decision. The build-time collision check
/// already proves uniqueness, so the routing table is the canonical authority
/// for build-known tools (deterministic owner per `ToolName`, stable regardless
/// of insertion order). Dynamic dispatchers that surface newly connected tools
/// after build time fall back to live catalog/list iteration, failing closed
/// when more than one dispatcher surfaces the same name.
///
/// ## Dynamic Visibility
///
/// Some tools may have dynamic availability based on runtime conditions.
/// The gateway handles this by:
/// - Only returning available tools from `tools()`
/// - Returning `ToolError::Unavailable` for hidden tools on dispatch
pub struct ToolGateway {
    /// Dispatcher entries in stable precedence order.
    entries: Vec<DispatcherEntry>,
    /// Typed routing authority: build-known tool name -> owning entry index.
    ///
    /// Populated from the frozen build-time catalogs (uniqueness already
    /// guaranteed by the collision check), so routing for build-known tools is
    /// a typed lookup, not first-wins iteration re-derived on every call.
    routing: HashMap<ToolName, usize>,
    execution_authority_id: u64,
}

impl std::fmt::Debug for ToolGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolGateway")
            .field(
                "tools",
                &self
                    .tool_catalog()
                    .iter()
                    .map(|entry| entry.tool.name.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl ToolGateway {
    fn execution_authority_key(&self) -> String {
        format!("tool-gateway:{}", self.execution_authority_id)
    }

    fn owner_witness(
        &self,
        owner_index: usize,
        binding_fingerprint: crate::EphemeralToolBindingFingerprint,
    ) -> Result<crate::ToolExecutionOwnerWitness, crate::ToolExecutionResolutionError> {
        crate::ToolExecutionOwnerWitness::new(
            self.execution_authority_key(),
            owner_index.to_string(),
            binding_fingerprint,
        )
        .map_err(crate::ToolExecutionResolutionError::from)
    }

    /// Create a new gateway with a base dispatcher and optional overlay.
    ///
    pub fn new(
        base: Arc<dyn AgentToolDispatcher>,
        overlay: Option<Arc<dyn AgentToolDispatcher>>,
    ) -> Result<Self, ToolError> {
        let mut builder = ToolGatewayBuilder::new().add_dispatcher(base);
        if let Some(o) = overlay {
            builder = builder.add_dispatcher(o);
        }
        builder.build()
    }

    /// The catalog a composing dispatcher lists for one child.
    ///
    /// A child that reports an exact catalog is listed as it states itself.
    /// Any other child is listed from its `tools()` as inline session
    /// entries: its catalog proves no precedence, plane or callability. A
    /// tool's execution contract is not such a fact. It is taken from the
    /// child's own catalog entry of that name (the default where the child
    /// states none), so a composition above the child still holds the modes
    /// the tool's owner resolves.
    ///
    /// Within one listing each child is listed once ([`listing_once`]): a
    /// child that is not exact is asked for its catalog and its list, and a
    /// composing child answers each by listing its own children, so without
    /// that the asks would double with every composed level.
    fn live_catalog_for_dispatcher(
        dispatcher: &Arc<dyn AgentToolDispatcher>,
    ) -> Arc<[ToolCatalogEntry]> {
        listing_once::listed(dispatcher, Self::list_child)
    }

    fn list_child(dispatcher: &dyn AgentToolDispatcher) -> Arc<[ToolCatalogEntry]> {
        if dispatcher.tool_catalog_capabilities().exact_catalog {
            return dispatcher.tool_catalog();
        }
        let stated = dispatcher.tool_catalog();
        let mut contracts: HashMap<&str, &crate::ToolExecutionContract> = HashMap::new();
        for entry in stated.iter() {
            contracts
                .entry(entry.tool.name.as_str())
                .or_insert(&entry.execution);
        }
        dispatcher
            .tools()
            .iter()
            .map(|tool| {
                let entry = ToolCatalogEntry::session_inline(Arc::clone(tool), true);
                match contracts.get(tool.name.as_str()) {
                    Some(contract) => entry.with_execution_contract((*contract).clone()),
                    None => entry,
                }
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn binding_fingerprint(
        dispatcher: &dyn AgentToolDispatcher,
        name: &str,
    ) -> Option<crate::EphemeralToolBindingFingerprint> {
        dispatcher.execution_binding_fingerprint(name).ok()
    }

    fn route_not_found_as_unavailable(name: &str, err: ToolError) -> ToolError {
        match err {
            ToolError::NotFound { name: err_name } if err_name == name => {
                ToolError::unavailable(name, ToolUnavailableReason::NotCurrentlyCallable)
            }
            other => other,
        }
    }

    fn resolution_not_found_as_unavailable(
        name: &str,
        error: crate::ToolExecutionResolutionError,
    ) -> crate::ToolExecutionResolutionError {
        match error {
            crate::ToolExecutionResolutionError::NotFound { tool_name } if tool_name == name => {
                crate::ToolExecutionResolutionError::Unavailable {
                    tool_name,
                    reason: ToolUnavailableReason::NotCurrentlyCallable,
                }
            }
            other => other,
        }
    }

    fn collision_resolution_error(name: &str) -> crate::ToolExecutionResolutionError {
        crate::ToolExecutionResolutionError::Unavailable {
            tool_name: name.to_string(),
            reason: ToolUnavailableReason::TemporarilyUnavailable,
        }
    }

    /// Resolve where `name` routes, through the typed routing authority.
    ///
    /// Build-known tools resolve to their recorded owner — exclusively. If the
    /// owner no longer surfaces the name, ownership does NOT silently migrate
    /// to another dispatcher that happens to surface the same name live: that
    /// is a typed collision fault. Names not in the routing table (surfaced
    /// dynamically after build time) resolve only when exactly one dispatcher
    /// surfaces them; live duplicates fail closed with the same collision
    /// fault instead of first-dispatcher-wins shell state.
    fn resolve_routing(&self, name: &str) -> Result<GatewayRouting<'_>, ToolError> {
        if let Some(&owner_index) = self.routing.get(name) {
            let Some(owner) = self.entries.get(owner_index) else {
                return Ok(GatewayRouting::NotFound);
            };
            return match Self::entry_routing(owner, name) {
                EntryRouting::Callable => Ok(GatewayRouting::Dispatch(owner_index, owner)),
                EntryRouting::Unavailable(reason) => Ok(GatewayRouting::Unavailable(reason)),
                EntryRouting::NotSurfaced => {
                    let surfaced_elsewhere = self.entries.iter().enumerate().any(|(idx, other)| {
                        idx != owner_index
                            && !matches!(
                                Self::entry_routing(other, name),
                                EntryRouting::NotSurfaced
                            )
                    });
                    if surfaced_elsewhere {
                        return Err(ToolError::Other(format!(
                            "tool name collision in gateway: '{name}' (build-known owner no \
                             longer surfaces it; ownership does not migrate to another \
                             dispatcher)"
                        )));
                    }
                    Ok(GatewayRouting::NotFound)
                }
            };
        }
        let mut surfaced: Option<(usize, &DispatcherEntry, EntryRouting)> = None;
        for (entry_index, entry) in self.entries.iter().enumerate() {
            match Self::entry_routing(entry, name) {
                EntryRouting::NotSurfaced => {}
                routing => {
                    if surfaced.is_some() {
                        return Err(ToolError::Other(format!(
                            "tool name collision in gateway: '{name}' (surfaced live by \
                             multiple dispatchers)"
                        )));
                    }
                    surfaced = Some((entry_index, entry, routing));
                }
            }
        }
        Ok(match surfaced {
            Some((entry_index, entry, EntryRouting::Callable)) => {
                GatewayRouting::Dispatch(entry_index, entry)
            }
            Some((_, _, EntryRouting::Unavailable(reason))) => GatewayRouting::Unavailable(reason),
            Some((_, _, EntryRouting::NotSurfaced)) | None => GatewayRouting::NotFound,
        })
    }

    /// The single dispatcher that owns `name` for declaration purposes.
    ///
    /// Deliberately callability-agnostic (unlike [`Self::resolve_routing`]):
    /// a declaration must not flicker with a tool's momentary availability.
    /// `None` when no entry surfaces the name or more than one does.
    fn declaring_owner(&self, name: &str) -> Option<&dyn AgentToolDispatcher> {
        if let Some(&owner_index) = self.routing.get(name) {
            let owner = self.entries.get(owner_index)?;
            if !matches!(Self::entry_routing(owner, name), EntryRouting::NotSurfaced) {
                return Some(owner.dispatcher.as_ref());
            }
        }
        let mut owner: Option<&DispatcherEntry> = None;
        for entry in &self.entries {
            if matches!(Self::entry_routing(entry, name), EntryRouting::NotSurfaced) {
                continue;
            }
            if owner.is_some() {
                return None;
            }
            owner = Some(entry);
        }
        owner.map(|entry| entry.dispatcher.as_ref())
    }

    /// Classify how the owning entry routes `name`: not surfaced, callable, or
    /// unavailable for a typed reason.
    fn entry_routing(entry: &DispatcherEntry, name: &str) -> EntryRouting {
        if entry.dispatcher.tool_catalog_capabilities().exact_catalog {
            match entry
                .dispatcher
                .tool_catalog()
                .iter()
                .find(|catalog_entry| catalog_entry.tool.name == name)
            {
                Some(catalog_entry) => match catalog_entry.callability.unavailable_reason() {
                    Some(reason) => EntryRouting::Unavailable(reason),
                    None => EntryRouting::Callable,
                },
                None => EntryRouting::NotSurfaced,
            }
        } else if entry
            .dispatcher
            .tools()
            .iter()
            .any(|tool| tool.name == name)
        {
            EntryRouting::Callable
        } else {
            EntryRouting::NotSurfaced
        }
    }
}

/// Builder for constructing a [`ToolGateway`].
///
/// Use this when you need to compose more than two dispatchers.
pub struct ToolGatewayBuilder {
    dispatchers: Vec<Arc<dyn AgentToolDispatcher>>,
}

impl Default for ToolGatewayBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolGatewayBuilder {
    /// Create a new empty builder.
    pub fn new() -> Self {
        Self {
            dispatchers: Vec::new(),
        }
    }

    /// Add a dispatcher with default availability (always).
    pub fn add_dispatcher(mut self, dispatcher: Arc<dyn AgentToolDispatcher>) -> Self {
        self.dispatchers.push(dispatcher);
        self
    }

    /// Optionally add a dispatcher if present.
    pub fn maybe_add_dispatcher(self, dispatcher: Option<Arc<dyn AgentToolDispatcher>>) -> Self {
        match dispatcher {
            Some(d) => self.add_dispatcher(d),
            None => self,
        }
    }

    /// Build the gateway, validating that there are no tool name collisions.
    ///
    /// Returns an error if any two dispatchers provide tools with the same name.
    /// All tools are checked for collisions regardless of their availability.
    pub fn build(self) -> Result<ToolGateway, ToolError> {
        let mut entries: Vec<DispatcherEntry> = Vec::new();
        let mut routing: HashMap<ToolName, usize> = HashMap::new();

        for dispatcher in self.dispatchers {
            let entry_index = entries.len();
            let frozen_catalog = ToolGateway::live_catalog_for_dispatcher(&dispatcher);
            for entry in frozen_catalog.iter() {
                let name = entry.tool.tool_name();
                if routing.insert(name, entry_index).is_some() {
                    return Err(ToolError::Other(format!(
                        "tool name collision in gateway: '{}'",
                        entry.tool.name.as_str()
                    )));
                }
            }
            entries.push(DispatcherEntry { dispatcher });
        }

        Ok(ToolGateway {
            entries,
            routing,
            execution_authority_id: next_execution_authority_id(),
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for ToolGateway {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &crate::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &crate::ToolDispatchContext,
    ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
        match self.resolve_routing(source_tool)? {
            GatewayRouting::Dispatch(source_index, owner) => {
                let changed = || {
                    ToolError::unavailable(
                        source_tool,
                        ToolUnavailableReason::ExecutionOwnerChanged,
                    )
                };
                let before = Self::binding_fingerprint(owner.dispatcher.as_ref(), source_tool)
                    .ok_or_else(changed)?;
                let resolution = owner
                    .dispatcher
                    .resolve_tool_application(source_tool, request, invocation, context)
                    .await?;
                if !matches!(self.resolve_routing(source_tool), Ok(GatewayRouting::Dispatch(index, _)) if index == source_index)
                    || Self::binding_fingerprint(owner.dispatcher.as_ref(), source_tool).as_ref()
                        != Some(&before)
                {
                    return Err(changed());
                }
                match resolution {
                    crate::tool_application::ToolApplicationResolution::Call {
                        name,
                        binding,
                        project_result,
                    } => {
                        let GatewayRouting::Dispatch(target_index, target) =
                            self.resolve_routing(&name)?
                        else {
                            return Err(ToolError::access_denied(name));
                        };
                        if target_index != source_index {
                            return Err(ToolError::access_denied(name));
                        }
                        let fingerprint =
                            Self::binding_fingerprint(target.dispatcher.as_ref(), &name)
                                .ok_or_else(changed)?;
                        let witness = self
                            .owner_witness(target_index, fingerprint)
                            .map_err(|_| changed())?;
                        Ok(crate::tool_application::ToolApplicationResolution::Call {
                            name,
                            binding: binding.with_owner_witness(witness).map_err(|_| changed())?,
                            project_result,
                        })
                    }
                    other => Ok(other),
                }
            }
            GatewayRouting::Unavailable(reason) => Err(ToolError::unavailable(source_tool, reason)),
            GatewayRouting::NotFound => Err(ToolError::not_found(source_tool)),
        }
    }

    /// Returns only tools whose owning catalog says they are currently callable.
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tool_catalog()
            .iter()
            .filter(|entry| entry.callability.is_callable())
            .map(|entry| Arc::clone(&entry.tool))
            .collect::<Vec<_>>()
            .into()
    }

    /// Forward the owning child's declaration.
    ///
    /// Mutation semantics are a static property of the tool, not of its current
    /// callability, so this forwards for any identifiable owner - including one
    /// whose tool is momentarily unavailable. A name no single dispatcher owns
    /// (absent, or ambiguously surfaced) has no declaration to forward and stays
    /// `Unknown`, which read-only intent denies.
    fn tool_mutation_class(&self, tool_name: &str) -> crate::ToolMutationClass {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.tool_mutation_class(tool_name))
            .unwrap_or_default()
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> crate::LiveBridgeEffectKind {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.live_bridge_effect_kind(tool_name))
            .unwrap_or(crate::LiveBridgeEffectKind::ExternalIo)
    }

    fn review_entry_support(&self, tool_name: &str) -> crate::approval::review::ReviewEntrySupport {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.review_entry_support(tool_name))
            .unwrap_or_default()
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &crate::ToolDispatchContext,
        resolution_context: &crate::ToolExecutionResolutionContext,
    ) -> Result<crate::ResolvedToolExecutionPlan, crate::ToolExecutionResolutionError> {
        match self
            .resolve_routing(call.name)
            .map_err(|_| Self::collision_resolution_error(call.name))?
        {
            GatewayRouting::Dispatch(owner_index, entry) => {
                let before = Self::binding_fingerprint(entry.dispatcher.as_ref(), call.name)
                    .ok_or_else(|| crate::ToolExecutionResolutionError::NotFound {
                        tool_name: call.name.to_string(),
                    })?;
                let plan = entry
                    .dispatcher
                    .resolve_execution_plan(call, dispatch_context, resolution_context)
                    .map_err(|error| Self::resolution_not_found_as_unavailable(call.name, error))?;
                if Self::binding_fingerprint(entry.dispatcher.as_ref(), call.name).as_ref()
                    != Some(&before)
                {
                    return Err(crate::ToolExecutionResolutionError::Unavailable {
                        tool_name: call.name.to_string(),
                        reason: ToolUnavailableReason::ExecutionOwnerChanged,
                    });
                }
                plan.with_owner_witness(self.owner_witness(owner_index, before)?)
            }
            GatewayRouting::Unavailable(reason) => {
                Err(crate::ToolExecutionResolutionError::Unavailable {
                    tool_name: call.name.to_string(),
                    reason,
                })
            }
            GatewayRouting::NotFound => Err(crate::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            }),
        }
    }

    /// Dispatch a tool call.
    ///
    /// Returns:
    /// - `ToolError::NotFound` if the tool doesn't exist
    /// - `ToolError::Unavailable` if the tool exists but is hidden or the
    ///   selected owner cannot route it anymore
    /// - The tool result if execution succeeds
    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        match self.resolve_routing(call.name)? {
            GatewayRouting::Dispatch(_, entry) => entry
                .dispatcher
                .dispatch(call)
                .await
                .map_err(|err| Self::route_not_found_as_unavailable(call.name, err)),
            GatewayRouting::Unavailable(reason) => Err(ToolError::unavailable(call.name, reason)),
            GatewayRouting::NotFound => Err(ToolError::not_found(call.name)),
        }
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &crate::ToolDispatchContext,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        match self.resolve_routing(call.name)? {
            GatewayRouting::Dispatch(_, entry) => entry
                .dispatcher
                .dispatch_with_context(call, context)
                .await
                .map_err(|err| Self::route_not_found_as_unavailable(call.name, err)),
            GatewayRouting::Unavailable(reason) => Err(ToolError::unavailable(call.name, reason)),
            GatewayRouting::NotFound => Err(ToolError::not_found(call.name)),
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &crate::ToolDispatchContext,
        plan: &crate::ResolvedToolExecutionPlan,
    ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
        let authority_key = self.execution_authority_key();
        let Some(witness) = plan.owner_witness(&authority_key) else {
            return Err(ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        };
        let routing = self.resolve_routing(call.name).map_err(|_| {
            ToolError::unavailable(call.name, ToolUnavailableReason::ExecutionOwnerChanged)
        })?;
        match routing {
            GatewayRouting::Dispatch(owner_index, entry)
                if witness.owner_key() == owner_index.to_string()
                    && Self::binding_fingerprint(entry.dispatcher.as_ref(), call.name).as_ref()
                        == Some(witness.binding_fingerprint()) =>
            {
                entry
                    .dispatcher
                    .dispatch_resolved_with_context(call, context, plan)
                    .await
                    .map_err(|error| Self::route_not_found_as_unavailable(call.name, error))
            }
            GatewayRouting::Dispatch(_, _)
            | GatewayRouting::Unavailable(_)
            | GatewayRouting::NotFound => Err(ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionOwnerChanged,
            )),
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self
                .entries
                .iter()
                .all(|entry| entry.dispatcher.tool_catalog_capabilities().exact_catalog),
            may_require_catalog_control_plane: self.entries.iter().any(|entry| {
                entry
                    .dispatcher
                    .tool_catalog_capabilities()
                    .may_require_catalog_control_plane
            }),
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        let mut pending = std::collections::BTreeSet::new();
        for entry in &self.entries {
            let sources = entry.dispatcher.pending_catalog_sources();
            pending.extend(sources.iter().cloned());
        }
        pending.into_iter().collect::<Vec<_>>().into()
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        // One listing: a child reached through more than one entry is
        // listed once.
        listing_once::within(|| {
            let mut seen = std::collections::HashSet::new();
            let mut result = Vec::new();
            for (entry_index, entry) in self.entries.iter().enumerate() {
                for catalog_entry in Self::live_catalog_for_dispatcher(&entry.dispatcher).iter() {
                    // Build-known names are listed only from their recorded
                    // owner; the typed routing table, not catalog iteration
                    // order, owns which dispatcher's entry represents the name.
                    if let Some(&owner_index) = self.routing.get(catalog_entry.tool.name.as_str())
                        && owner_index != entry_index
                    {
                        continue;
                    }
                    if seen.insert(catalog_entry.tool.name.clone()) {
                        result.push(catalog_entry.clone());
                    }
                }
            }
            result.into()
        })
    }

    fn capabilities(&self) -> crate::agent::DispatcherCapabilities {
        let mut caps = crate::agent::DispatcherCapabilities::default();
        for entry in &self.entries {
            let c = entry.dispatcher.capabilities();
            caps.ops_lifecycle |= c.ops_lifecycle;
        }
        caps
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>,
        owner_bridge_session_id: crate::types::SessionId,
    ) -> Result<crate::agent::BindOutcome, crate::agent::OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self)
            .map_err(|_| crate::agent::OpsLifecycleBindError::SharedOwnership)?;

        let mut builder = ToolGatewayBuilder::new();
        let mut any_bound = false;
        for entry in owned.entries {
            if entry.dispatcher.capabilities().ops_lifecycle {
                // A child that needs the binding but is still shared cannot
                // be rebound. Leaving it unbound would silently drop its
                // owner session and registry, so the bind is rejected.
                if Arc::strong_count(&entry.dispatcher) != 1 {
                    return Err(crate::agent::OpsLifecycleBindError::SharedOwnership);
                }
                let outcome = entry
                    .dispatcher
                    .bind_ops_lifecycle(Arc::clone(&registry), owner_bridge_session_id.clone())?;
                if outcome.was_bound() {
                    any_bound = true;
                }
                builder = builder.add_dispatcher(outcome.into_dispatcher());
            } else {
                builder = builder.add_dispatcher(entry.dispatcher);
            }
        }

        let gateway = builder
            .build()
            .map_err(|_| crate::agent::OpsLifecycleBindError::Unsupported)?;
        let d: Arc<dyn AgentToolDispatcher> = Arc::new(gateway);
        Ok(if any_bound {
            crate::agent::BindOutcome::Bound(d)
        } else {
            crate::agent::BindOutcome::Skipped(d)
        })
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn crate::completion_feed::CompletionEnrichmentProvider>> {
        self.entries
            .iter()
            .find_map(|e| e.dispatcher.completion_enrichment())
    }

    fn external_tool_surface_snapshot(&self) -> Option<crate::ExternalToolSurfaceSnapshot> {
        self.entries
            .iter()
            .find_map(|entry| entry.dispatcher.external_tool_surface_snapshot())
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn crate::handles::McpServerLifecycleHandle>,
    ) {
        for entry in &self.entries {
            entry
                .dispatcher
                .bind_mcp_server_lifecycle_handle(Arc::clone(&handle));
        }
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn crate::handles::ExternalToolSurfaceHandle>,
    ) {
        for entry in &self.entries {
            entry
                .dispatcher
                .bind_external_tool_surface_handle(Arc::clone(&handle));
        }
    }

    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<crate::service::MobToolAuthorityContext>>>,
    ) {
        for entry in &self.entries {
            entry
                .dispatcher
                .bind_session_mob_tool_authority(authority.clone());
        }
    }

    /// Aggregate external updates across all dispatcher entries.
    ///
    /// Deduplicates by server name for pending, by `(server, operation, status)`
    /// for notices. First-seen wins, stable order.
    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        let mut all_notices: Vec<ExternalToolDelta> = Vec::new();
        let mut all_pending: Vec<String> = Vec::new();
        let mut seen_pending: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut seen_notices: std::collections::HashSet<(
            String,
            String,
            String,
            bool,
            Option<u32>,
        )> = std::collections::HashSet::new();

        for entry in &self.entries {
            let update = entry.dispatcher.poll_external_updates().await;
            for notice in update.notices {
                let key = (
                    notice.target.clone(),
                    format!("{:?}", notice.operation),
                    notice.status_text(),
                    notice.settled(),
                    notice.applied_at_turn,
                );
                if seen_notices.insert(key) {
                    all_notices.push(notice);
                }
            }
            for pending in update.pending {
                if seen_pending.insert(pending.clone()) {
                    all_pending.push(pending);
                }
            }
        }

        ExternalToolUpdate {
            notices: all_notices,
            pending: all_pending,
        }
    }
}

// ---------------------------------------------------------------------------
// DynamicToolComposite
// ---------------------------------------------------------------------------

/// Composes multiple dispatchers with live tool list delegation.
///
/// Like [`ToolGateway`], this composite calls `tools()` on each child dispatcher every time,
/// enabling children with dynamic tool lists (e.g. callback tool dispatchers
/// backed by a shared registry) to surface additions/removals between turns.
///
/// Dynamic duplicate names fail closed. Callers that need legitimate profile
/// priority should express that priority before composing children; the shared
/// dynamic compositor is not a first-child ownership authority.
///
/// A name the composite leaves out because more than one child lists it is
/// logged as a warning (target [`SHARED_TOOL_NAME_LOG_TARGET`]), once per
/// composite and name, when the composite first computes its list with the
/// name shared: for children whose lists grow (an MCP adapter whose servers
/// connect), that is when the second lister appears, not when the composite
/// is made. The warning names the tool, the source of each child's tool of
/// that name, and the composite's label ([`Self::with_label`]).
pub struct DynamicToolComposite {
    dispatchers: Vec<Arc<dyn AgentToolDispatcher>>,
    execution_authority_id: u64,
    /// What this composite's tools are for, for its shared-name warning.
    label: Option<String>,
    /// The shared names this composite has warned about.
    warned_shared_names: std::sync::Mutex<std::collections::HashSet<ToolName>>,
}

/// The log target of the warning a [`DynamicToolComposite`] logs when it
/// leaves out a tool name more than one of its children lists.
pub const SHARED_TOOL_NAME_LOG_TARGET: &str = "meerkat::tools::shared_name";

impl DynamicToolComposite {
    pub fn new(dispatchers: Vec<Arc<dyn AgentToolDispatcher>>) -> Self {
        Self {
            dispatchers,
            execution_authority_id: next_execution_authority_id(),
            label: None,
            warned_shared_names: std::sync::Mutex::default(),
        }
    }

    /// Say what this composite's tools are for (a session, say). The
    /// warning it logs for a name more than one child lists carries the
    /// label; nothing else reads it.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    fn execution_authority_key(&self) -> String {
        format!("dynamic-tool-composite:{}", self.execution_authority_id)
    }

    fn owner_witness(
        &self,
        owner_index: usize,
        binding_fingerprint: crate::EphemeralToolBindingFingerprint,
    ) -> Result<crate::ToolExecutionOwnerWitness, crate::ToolExecutionResolutionError> {
        crate::ToolExecutionOwnerWitness::new(
            self.execution_authority_key(),
            owner_index.to_string(),
            binding_fingerprint,
        )
        .map_err(crate::ToolExecutionResolutionError::from)
    }

    fn duplicate_tool_error(name: &str) -> ToolError {
        ToolError::Other(format!(
            "tool name collision in dynamic composite: '{name}' surfaced by multiple dispatchers"
        ))
    }

    fn live_catalog_for_dispatcher(
        dispatcher: &Arc<dyn AgentToolDispatcher>,
    ) -> Arc<[ToolCatalogEntry]> {
        ToolGateway::live_catalog_for_dispatcher(dispatcher)
    }

    fn entry_routing(dispatcher: &Arc<dyn AgentToolDispatcher>, name: &str) -> EntryRouting {
        Self::live_catalog_for_dispatcher(dispatcher)
            .iter()
            .find(|catalog_entry| catalog_entry.tool.name == name)
            .map(
                |catalog_entry| match catalog_entry.callability.unavailable_reason() {
                    Some(reason) => EntryRouting::Unavailable(reason),
                    None => EntryRouting::Callable,
                },
            )
            .unwrap_or(EntryRouting::NotSurfaced)
    }

    /// The single dispatcher that surfaces `name`, regardless of whether it is
    /// currently callable. `None` when none or several surface it.
    fn declaring_owner(&self, name: &str) -> Option<&dyn AgentToolDispatcher> {
        // One listing for the whole search.
        listing_once::within(|| {
            let mut owner: Option<&dyn AgentToolDispatcher> = None;
            for dispatcher in &self.dispatchers {
                if matches!(
                    Self::entry_routing(dispatcher, name),
                    EntryRouting::NotSurfaced
                ) {
                    continue;
                }
                if owner.is_some() {
                    return None;
                }
                owner = Some(dispatcher.as_ref());
            }
            owner
        })
    }

    fn resolve_live_routing(&self, name: &str) -> Result<DynamicRouting<'_>, ToolError> {
        // One listing for the whole search; it ends before the caller reads
        // the owner's fingerprint.
        let surfaced = listing_once::within(|| {
            let mut surfaced: Option<(usize, &dyn AgentToolDispatcher, EntryRouting)> = None;
            for (owner_index, dispatcher) in self.dispatchers.iter().enumerate() {
                match Self::entry_routing(dispatcher, name) {
                    EntryRouting::NotSurfaced => {}
                    routing => {
                        if surfaced.is_some() {
                            return Err(Self::duplicate_tool_error(name));
                        }
                        surfaced = Some((owner_index, dispatcher.as_ref(), routing));
                    }
                }
            }
            Ok(surfaced)
        })?;
        Ok(match surfaced {
            Some((owner_index, dispatcher, EntryRouting::Callable)) => {
                DynamicRouting::Dispatch(owner_index, dispatcher)
            }
            Some((_, _, EntryRouting::Unavailable(reason))) => DynamicRouting::Unavailable(reason),
            Some((_, _, EntryRouting::NotSurfaced)) | None => DynamicRouting::NotFound,
        })
    }

    fn catalog_entries(&self) -> Vec<ToolCatalogEntry> {
        let mut counts: HashMap<ToolName, usize> = HashMap::new();
        let mut result = Vec::new();
        // One listing: a child reached through more than one of this
        // composite's children is listed once.
        listing_once::within(|| {
            for dispatcher in &self.dispatchers {
                for entry in Self::live_catalog_for_dispatcher(dispatcher).iter() {
                    *counts.entry(entry.tool.name.clone()).or_default() += 1;
                    result.push(entry.clone());
                }
            }
        });
        if counts.values().any(|count| *count > 1) {
            self.warn_of_shared_names(&result, &counts);
        }
        result.retain(|entry| counts.get(&entry.tool.name).copied().unwrap_or(0) == 1);
        result
    }

    /// Log each name of `counts` that more than one child lists, once for
    /// this composite. `listed` is every child's entries, the shared ones
    /// included. Changes nothing about what the composite lists or routes.
    fn warn_of_shared_names(&self, listed: &[ToolCatalogEntry], counts: &HashMap<ToolName, usize>) {
        let mut warned = self
            .warned_shared_names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (name, count) in counts {
            if *count < 2 || !warned.insert(name.clone()) {
                continue;
            }
            let listed_by = listed
                .iter()
                .filter(|entry| entry.tool.name == *name)
                .map(|entry| match &entry.tool.provenance {
                    Some(provenance) => {
                        format!("{:?}:{}", provenance.kind, provenance.source_id.as_str())
                    }
                    None => "a source that names itself nowhere".to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            tracing::warn!(
                target: SHARED_TOOL_NAME_LOG_TARGET,
                tool = %name,
                listed_by = %listed_by,
                tools_of = self.label.as_deref().unwrap_or("an unlabelled tool surface"),
                "more than one part of a tool surface lists this tool name: it is offered by none of them"
            );
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for DynamicToolComposite {
    async fn resolve_tool_application(
        &self,
        source_tool: &str,
        request: &crate::ToolApplicationRequest,
        invocation: &serde_json::Value,
        context: &crate::ToolDispatchContext,
    ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
        match self.resolve_live_routing(source_tool)? {
            DynamicRouting::Dispatch(source_index, owner) => {
                let changed = || {
                    ToolError::unavailable(
                        source_tool,
                        ToolUnavailableReason::ExecutionOwnerChanged,
                    )
                };
                let before =
                    ToolGateway::binding_fingerprint(owner, source_tool).ok_or_else(changed)?;
                let resolution = owner
                    .resolve_tool_application(source_tool, request, invocation, context)
                    .await?;
                if !matches!(self.resolve_live_routing(source_tool), Ok(DynamicRouting::Dispatch(index, _)) if index == source_index)
                    || ToolGateway::binding_fingerprint(owner, source_tool).as_ref()
                        != Some(&before)
                {
                    return Err(changed());
                }
                match resolution {
                    crate::tool_application::ToolApplicationResolution::Call {
                        name,
                        binding,
                        project_result,
                    } => {
                        let DynamicRouting::Dispatch(target_index, target) =
                            self.resolve_live_routing(&name)?
                        else {
                            return Err(ToolError::access_denied(name));
                        };
                        if target_index != source_index {
                            return Err(ToolError::access_denied(name));
                        }
                        let fingerprint =
                            ToolGateway::binding_fingerprint(target, &name).ok_or_else(changed)?;
                        let witness = self
                            .owner_witness(target_index, fingerprint)
                            .map_err(|_| changed())?;
                        Ok(crate::tool_application::ToolApplicationResolution::Call {
                            name,
                            binding: binding.with_owner_witness(witness).map_err(|_| changed())?,
                            project_result,
                        })
                    }
                    other => Ok(other),
                }
            }
            DynamicRouting::Unavailable(reason) => Err(ToolError::unavailable(source_tool, reason)),
            DynamicRouting::NotFound => Err(ToolError::not_found(source_tool)),
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.catalog_entries()
            .into_iter()
            .filter(|entry| entry.currently_callable())
            .map(|entry| entry.tool)
            .collect::<Vec<_>>()
            .into()
    }

    /// Forward the owning child's declaration, callability-agnostic for the
    /// same reason as [`ToolGateway::tool_mutation_class`]. An unowned or
    /// ambiguously surfaced name stays `Unknown` (denied under read-only
    /// intent).
    fn tool_mutation_class(&self, tool_name: &str) -> crate::ToolMutationClass {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.tool_mutation_class(tool_name))
            .unwrap_or_default()
    }

    fn live_bridge_effect_kind(&self, tool_name: &str) -> crate::LiveBridgeEffectKind {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.live_bridge_effect_kind(tool_name))
            .unwrap_or(crate::LiveBridgeEffectKind::ExternalIo)
    }

    fn review_entry_support(&self, tool_name: &str) -> crate::approval::review::ReviewEntrySupport {
        self.declaring_owner(tool_name)
            .map(|dispatcher| dispatcher.review_entry_support(tool_name))
            .unwrap_or_default()
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        dispatch_context: &crate::ToolDispatchContext,
        resolution_context: &crate::ToolExecutionResolutionContext,
    ) -> Result<crate::ResolvedToolExecutionPlan, crate::ToolExecutionResolutionError> {
        match self
            .resolve_live_routing(call.name)
            .map_err(|_| ToolGateway::collision_resolution_error(call.name))?
        {
            DynamicRouting::Dispatch(owner_index, dispatcher) => {
                let before =
                    ToolGateway::binding_fingerprint(dispatcher, call.name).ok_or_else(|| {
                        crate::ToolExecutionResolutionError::NotFound {
                            tool_name: call.name.to_string(),
                        }
                    })?;
                let plan = dispatcher
                    .resolve_execution_plan(call, dispatch_context, resolution_context)
                    .map_err(|error| {
                        ToolGateway::resolution_not_found_as_unavailable(call.name, error)
                    })?;
                if ToolGateway::binding_fingerprint(dispatcher, call.name).as_ref() != Some(&before)
                {
                    return Err(crate::ToolExecutionResolutionError::Unavailable {
                        tool_name: call.name.to_string(),
                        reason: ToolUnavailableReason::ExecutionOwnerChanged,
                    });
                }
                plan.with_owner_witness(self.owner_witness(owner_index, before)?)
            }
            DynamicRouting::Unavailable(reason) => {
                Err(crate::ToolExecutionResolutionError::Unavailable {
                    tool_name: call.name.to_string(),
                    reason,
                })
            }
            DynamicRouting::NotFound => Err(crate::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            }),
        }
    }

    async fn dispatch(
        &self,
        call: crate::types::ToolCallView<'_>,
    ) -> Result<crate::ops::ToolDispatchOutcome, crate::error::ToolError> {
        match self.resolve_live_routing(call.name)? {
            DynamicRouting::Dispatch(_, dispatcher) => dispatcher
                .dispatch(call)
                .await
                .map_err(|err| ToolGateway::route_not_found_as_unavailable(call.name, err)),
            DynamicRouting::Unavailable(reason) => {
                Err(crate::error::ToolError::unavailable(call.name, reason))
            }
            DynamicRouting::NotFound => Err(crate::error::ToolError::not_found(call.name)),
        }
    }

    async fn dispatch_with_context(
        &self,
        call: crate::types::ToolCallView<'_>,
        context: &crate::ToolDispatchContext,
    ) -> Result<crate::ops::ToolDispatchOutcome, crate::error::ToolError> {
        match self.resolve_live_routing(call.name)? {
            DynamicRouting::Dispatch(_, dispatcher) => dispatcher
                .dispatch_with_context(call, context)
                .await
                .map_err(|err| ToolGateway::route_not_found_as_unavailable(call.name, err)),
            DynamicRouting::Unavailable(reason) => {
                Err(crate::error::ToolError::unavailable(call.name, reason))
            }
            DynamicRouting::NotFound => Err(crate::error::ToolError::not_found(call.name)),
        }
    }

    async fn dispatch_resolved_with_context(
        &self,
        call: crate::types::ToolCallView<'_>,
        context: &crate::ToolDispatchContext,
        plan: &crate::ResolvedToolExecutionPlan,
    ) -> Result<crate::ops::ToolDispatchOutcome, crate::error::ToolError> {
        let authority_key = self.execution_authority_key();
        let Some(witness) = plan.owner_witness(&authority_key) else {
            return Err(crate::error::ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        };
        let routing = self.resolve_live_routing(call.name).map_err(|_| {
            crate::error::ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionOwnerChanged,
            )
        })?;
        match routing {
            DynamicRouting::Dispatch(owner_index, dispatcher)
                if witness.owner_key() == owner_index.to_string()
                    && ToolGateway::binding_fingerprint(dispatcher, call.name).as_ref()
                        == Some(witness.binding_fingerprint()) =>
            {
                dispatcher
                    .dispatch_resolved_with_context(call, context, plan)
                    .await
                    .map_err(|error| ToolGateway::route_not_found_as_unavailable(call.name, error))
            }
            DynamicRouting::Dispatch(_, _)
            | DynamicRouting::Unavailable(_)
            | DynamicRouting::NotFound => Err(crate::error::ToolError::unavailable(
                call.name,
                ToolUnavailableReason::ExecutionOwnerChanged,
            )),
        }
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        let mut all_notices = Vec::new();
        let mut all_pending = Vec::new();
        for d in &self.dispatchers {
            let update = d.poll_external_updates().await;
            all_notices.extend(update.notices);
            all_pending.extend(update.pending);
        }
        ExternalToolUpdate {
            notices: all_notices,
            pending: all_pending,
        }
    }

    fn capabilities(&self) -> crate::agent::DispatcherCapabilities {
        let mut caps = crate::agent::DispatcherCapabilities::default();
        for d in &self.dispatchers {
            let c = d.capabilities();
            caps.ops_lifecycle |= c.ops_lifecycle;
        }
        caps
    }

    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn crate::completion_feed::CompletionEnrichmentProvider>> {
        self.dispatchers
            .iter()
            .find_map(|d| d.completion_enrichment())
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: self
                .dispatchers
                .iter()
                .all(|dispatcher| dispatcher.tool_catalog_capabilities().exact_catalog),
            may_require_catalog_control_plane: self.dispatchers.iter().any(|dispatcher| {
                dispatcher
                    .tool_catalog_capabilities()
                    .may_require_catalog_control_plane
            }),
        }
    }

    fn pending_catalog_sources(&self) -> Arc<[String]> {
        let mut pending = std::collections::BTreeSet::new();
        for dispatcher in &self.dispatchers {
            let sources = dispatcher.pending_catalog_sources();
            pending.extend(sources.iter().cloned());
        }
        pending.into_iter().collect::<Vec<_>>().into()
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.catalog_entries().into()
    }

    fn external_tool_surface_snapshot(&self) -> Option<crate::ExternalToolSurfaceSnapshot> {
        self.dispatchers
            .iter()
            .find_map(|dispatcher| dispatcher.external_tool_surface_snapshot())
    }

    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn crate::handles::McpServerLifecycleHandle>,
    ) {
        for dispatcher in &self.dispatchers {
            dispatcher.bind_mcp_server_lifecycle_handle(Arc::clone(&handle));
        }
    }

    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn crate::handles::ExternalToolSurfaceHandle>,
    ) {
        for dispatcher in &self.dispatchers {
            dispatcher.bind_external_tool_surface_handle(Arc::clone(&handle));
        }
    }

    fn bind_session_mob_tool_authority(
        &self,
        authority: Option<Arc<std::sync::RwLock<crate::service::MobToolAuthorityContext>>>,
    ) {
        for dispatcher in &self.dispatchers {
            dispatcher.bind_session_mob_tool_authority(authority.clone());
        }
    }

    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>,
        owner_bridge_session_id: crate::types::SessionId,
    ) -> Result<crate::agent::BindOutcome, crate::agent::OpsLifecycleBindError> {
        let owned = Arc::try_unwrap(self)
            .map_err(|_| crate::agent::OpsLifecycleBindError::SharedOwnership)?;
        // The rebuilt composite is this composite for its shared-name
        // warning: it keeps the label and the names already reported.
        let Self {
            dispatchers,
            label,
            warned_shared_names,
            execution_authority_id: _,
        } = owned;
        let mut rebound = Vec::with_capacity(dispatchers.len());
        let mut any_bound = false;
        for d in dispatchers {
            if d.capabilities().ops_lifecycle {
                // A child that needs the binding but is still shared cannot
                // be rebound. Leaving it unbound would silently drop its
                // owner session and registry, so the bind is rejected.
                if Arc::strong_count(&d) != 1 {
                    return Err(crate::agent::OpsLifecycleBindError::SharedOwnership);
                }
                let outcome =
                    d.bind_ops_lifecycle(Arc::clone(&registry), owner_bridge_session_id.clone())?;
                if outcome.was_bound() {
                    any_bound = true;
                }
                rebound.push(outcome.into_dispatcher());
            } else {
                rebound.push(d);
            }
        }
        let d: Arc<dyn AgentToolDispatcher> = Arc::new(DynamicToolComposite {
            label,
            warned_shared_names,
            ..DynamicToolComposite::new(rebound)
        });
        Ok(if any_bound {
            crate::agent::BindOutcome::Bound(d)
        } else {
            crate::agent::BindOutcome::Skipped(d)
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::tool_catalog::ToolCallability;
    use crate::types::ToolResult;
    use serde_json::Value;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};

    async fn dispatch_json(
        gateway: &ToolGateway,
        name: &str,
        args: serde_json::Value,
    ) -> Result<Value, ToolError> {
        let args_raw =
            serde_json::value::RawValue::from_string(args.to_string()).expect("valid args json");
        let call = ToolCallView {
            id: "test-1",
            name,
            args: &args_raw,
        };
        let outcome = gateway.dispatch(call).await?;
        serde_json::from_str(&outcome.result.text_content())
            .map_err(|e| ToolError::execution_failed(e.to_string()))
    }

    fn empty_object_schema() -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("type".to_string(), Value::String("object".to_string()));
        obj.insert(
            "properties".to_string(),
            Value::Object(serde_json::Map::new()),
        );
        obj.insert("required".to_string(), Value::Array(Vec::new()));
        Value::Object(obj)
    }

    struct ApplicationProbe {
        catalog: std::sync::Mutex<Vec<ToolCatalogEntry>>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl ApplicationProbe {
        fn new(names: &[&str]) -> Self {
            Self {
                catalog: std::sync::Mutex::new(
                    names
                        .iter()
                        .map(|name| {
                            ToolCatalogEntry::session_inline(
                                Arc::new(ToolDef::new(*name, "app source", empty_object_schema())),
                                true,
                            )
                        })
                        .collect(),
                ),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ApplicationProbe {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.catalog
                .lock()
                .unwrap()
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
            self.catalog.lock().unwrap().clone().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ToolDispatchOutcome, ToolError> {
            Err(ToolError::access_denied(call.name))
        }

        async fn resolve_tool_application(
            &self,
            source_tool: &str,
            request: &crate::ToolApplicationRequest,
            invocation: &Value,
            context: &crate::ToolDispatchContext,
        ) -> Result<crate::tool_application::ToolApplicationResolution, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let crate::ToolApplicationOperation::CallTool { name, .. } = &request.operation {
                return Ok(crate::tool_application::ToolApplicationResolution::Call {
                    name: name.clone(),
                    binding: crate::tool_application::ToolApplicationBinding::new(
                        "example.test/app",
                        Value::Null,
                    ),
                    project_result: |_| Ok(Value::Null),
                });
            }
            Ok(crate::tool_application::ToolApplicationResolution::Value(
                json!({
                    "source": source_tool,
                    "extension": request.extension,
                    "invocation": invocation,
                    "read_only": context.read_only_execution_required(),
                }),
            ))
        }
    }

    fn application_request() -> crate::ToolApplicationRequest {
        crate::ToolApplicationRequest {
            tool_call_id: "committed-call".into(),
            extension: "example.test/app".into(),
            operation: crate::ToolApplicationOperation::ReadResource {
                uri: "ui://test/view".into(),
            },
        }
    }

    #[tokio::test]
    async fn application_target_retains_owner_before_execution_plan_resolution() {
        for dynamic in [false, true] {
            let source = Arc::new(ApplicationProbe::new(&["source"]));
            let other = Arc::new(ApplicationProbe::new(&["other"]));
            let outer: Arc<dyn AgentToolDispatcher> = if dynamic {
                Arc::new(DynamicToolComposite::new(vec![
                    source.clone(),
                    other.clone(),
                ]))
            } else {
                Arc::new(
                    ToolGatewayBuilder::new()
                        .add_dispatcher(source.clone())
                        .add_dispatcher(other.clone())
                        .build()
                        .unwrap(),
                )
            };
            let mut request = crate::ToolApplicationRequest {
                tool_call_id: "committed".into(),
                extension: "example.test/app".into(),
                operation: crate::ToolApplicationOperation::CallTool {
                    name: "other".into(),
                    arguments: json!({}),
                },
            };
            let context = crate::ToolDispatchContext::default();
            assert!(
                matches!(
                    outer
                        .resolve_tool_application("source", &request, &Value::Null, &context,)
                        .await,
                    Err(ToolError::AccessDenied { .. })
                ),
                "an app cannot select a target owned by another child"
            );

            // The target appears after gateway construction, so it has a live
            // route rather than a frozen build-time owner.
            let entry = ToolCatalogEntry::session_inline(
                Arc::new(ToolDef::new(
                    "refresh",
                    "app refresh",
                    empty_object_schema(),
                )),
                true,
            );
            source.catalog.lock().unwrap().push(entry.clone());
            request.operation = crate::ToolApplicationOperation::CallTool {
                name: "refresh".into(),
                arguments: json!({}),
            };
            let crate::tool_application::ToolApplicationResolution::Call { binding, .. } = outer
                .resolve_tool_application("source", &request, &Value::Null, &context)
                .await
                .unwrap()
            else {
                panic!("app action");
            };
            let args = serde_json::value::RawValue::from_string("{}".into()).unwrap();
            let call = ToolCallView {
                id: "app-action",
                name: "refresh",
                args: &args,
            };
            let resolution = crate::ToolExecutionResolutionContext::new(
                crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                    crate::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                )])
                .unwrap(),
            );
            let original = outer
                .resolve_execution_plan(call, &context, &resolution)
                .unwrap();
            binding
                .validate_execution_plan(call.name, &original)
                .unwrap();

            source
                .catalog
                .lock()
                .unwrap()
                .retain(|entry| entry.tool.name != "refresh");
            other.catalog.lock().unwrap().push(entry);
            let replacement = outer
                .resolve_execution_plan(call, &context, &resolution)
                .unwrap();
            assert!(
                matches!(
                    binding.validate_execution_plan(call.name, &replacement),
                    Err(crate::ToolExecutionResolutionError::Unavailable {
                        reason: ToolUnavailableReason::ExecutionOwnerChanged,
                        ..
                    })
                ),
                "a target moving after app resolution cannot capture the action"
            );
        }
    }

    #[tokio::test]
    async fn application_target_obeys_name_filter() {
        let source = Arc::new(ApplicationProbe::new(&["source", "hidden"]));
        let filtered = crate::agent::FilteredToolDispatcher::new(source, ["source"]);
        for target in ["source", "hidden"] {
            let request = crate::ToolApplicationRequest {
                tool_call_id: "committed".into(),
                extension: "example.test/app".into(),
                operation: crate::ToolApplicationOperation::CallTool {
                    name: target.into(),
                    arguments: json!({}),
                },
            };
            let result = filtered
                .resolve_tool_application(
                    "source",
                    &request,
                    &Value::Null,
                    &crate::ToolDispatchContext::default(),
                )
                .await;
            if target == "hidden" {
                assert!(matches!(result, Err(ToolError::AccessDenied { .. })));
            } else {
                assert!(matches!(
                    result,
                    Ok(crate::tool_application::ToolApplicationResolution::Call { .. })
                ));
            }
        }
    }

    #[tokio::test]
    async fn tool_application_wrappers_preserve_source_filters_and_read_only_context() {
        let source = Arc::new(ApplicationProbe::new(&["source"]));
        let other = Arc::new(ApplicationProbe::new(&["other"]));
        let dynamic = Arc::new(DynamicToolComposite::new(vec![
            source.clone(),
            other.clone(),
        ]));
        let gateway = Arc::new(ToolGateway::new(dynamic, None).unwrap());
        let filtered = Arc::new(crate::agent::FilteredToolDispatcher::new(
            gateway,
            ["source"],
        ));
        let gate = crate::ExecutionPolicyGatedDispatcher::new(
            filtered.clone(),
            crate::ToolExecutionPolicy::resolve(crate::ops::ToolAccessPolicy::ReadOnly).unwrap(),
        );
        let request = application_request();
        let invocation = json!({"host": "retained"});
        let context = crate::ToolDispatchContext::default();
        let crate::tool_application::ToolApplicationResolution::Value(value) = gate
            .resolve_tool_application("source", &request, &invocation, &context)
            .await
            .unwrap()
        else {
            panic!("expected source data");
        };
        assert_eq!(
            value,
            json!({"source": "source", "extension": request.extension,
            "invocation": invocation, "read_only": true})
        );
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
        assert!(
            gate.resolve_tool_application("other", &request, &invocation, &context)
                .await
                .is_err()
        );
        assert_eq!(other.calls.load(Ordering::SeqCst), 0);
        let denied = crate::ExecutionPolicyGatedDispatcher::new(
            filtered,
            crate::ToolExecutionPolicy::resolve(crate::ops::ToolAccessPolicy::AllowList(
                Default::default(),
            ))
            .unwrap(),
        );
        assert!(
            denied
                .resolve_tool_application("source", &request, &invocation, &context)
                .await
                .is_err()
        );
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn tool_application_routing_rejects_collisions_retirement_and_uncallable_sources() {
        let original = Arc::new(ApplicationProbe::new(&["source"]));
        let replacement = Arc::new(ApplicationProbe::new(&[]));
        let gateway = ToolGateway::new(original.clone(), Some(replacement.clone())).unwrap();
        let request = application_request();
        let context = crate::ToolDispatchContext::default();
        original.catalog.lock().unwrap()[0].callability =
            ToolCallability::Unavailable(crate::ToolUnavailableReason::NotCurrentlyCallable);
        assert!(
            gateway
                .resolve_tool_application("source", &request, &Value::Null, &context)
                .await
                .is_err()
        );
        original.catalog.lock().unwrap().clear();
        replacement
            .catalog
            .lock()
            .unwrap()
            .push(ToolCatalogEntry::session_inline(
                Arc::new(ToolDef::new("source", "replacement", empty_object_schema())),
                true,
            ));
        assert!(
            gateway
                .resolve_tool_application("source", &request, &Value::Null, &context)
                .await
                .is_err()
        );
        assert_eq!(original.calls.load(Ordering::SeqCst), 0);
        assert_eq!(replacement.calls.load(Ordering::SeqCst), 0);
        let duplicate = Arc::new(ApplicationProbe::new(&["source"]));
        let dynamic = DynamicToolComposite::new(vec![replacement.clone(), duplicate.clone()]);
        assert!(
            dynamic
                .resolve_tool_application("source", &request, &Value::Null, &context)
                .await
                .is_err()
        );
        assert_eq!(replacement.calls.load(Ordering::SeqCst), 0);
        assert_eq!(duplicate.calls.load(Ordering::SeqCst), 0);
    }

    /// A simple mock dispatcher for testing
    struct MockDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        prefix: String,
    }

    impl MockDispatcher {
        fn new(prefix: &str, tool_names: &[&str]) -> Self {
            let tools: Arc<[Arc<ToolDef>]> = tool_names
                .iter()
                .map(|name| {
                    Arc::new(ToolDef {
                        audience: Default::default(),
                        name: (*name).into(),
                        description: format!("{prefix} tool: {name}"),
                        input_schema: empty_object_schema(),
                        provenance: None,
                    })
                })
                .collect::<Vec<_>>()
                .into();
            Self {
                tools,
                prefix: prefix.to_string(),
            }
        }
    }

    struct ExactMockDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        catalog: Arc<[crate::ToolCatalogEntry]>,
        prefix: String,
    }

    impl ExactMockDispatcher {
        fn with_callability(prefix: &str, entries: &[(&str, bool)]) -> Self {
            let catalog: Vec<crate::ToolCatalogEntry> = entries
                .iter()
                .map(|(name, currently_callable)| {
                    crate::ToolCatalogEntry::session_inline(
                        Arc::new(ToolDef {
                            audience: Default::default(),
                            name: (*name).into(),
                            description: format!("{prefix} tool: {name}"),
                            input_schema: empty_object_schema(),
                            provenance: None,
                        }),
                        *currently_callable,
                    )
                })
                .collect();
            let tools: Arc<[Arc<ToolDef>]> = catalog
                .iter()
                .filter(|entry| entry.currently_callable())
                .map(|entry| Arc::clone(&entry.tool))
                .collect::<Vec<_>>()
                .into();
            Self {
                tools,
                catalog: catalog.into(),
                prefix: prefix.to_string(),
            }
        }

        fn with_unavailable_reason(
            prefix: &str,
            name: &str,
            reason: ToolUnavailableReason,
        ) -> Self {
            let tool = Arc::new(ToolDef {
                audience: Default::default(),
                name: name.into(),
                description: format!("{prefix} tool: {name}"),
                input_schema: empty_object_schema(),
                provenance: None,
            });
            let catalog = Arc::from([crate::ToolCatalogEntry::session_inline_with_callability(
                Arc::clone(&tool),
                ToolCallability::unavailable(reason),
            )]);
            Self {
                tools: Vec::<Arc<ToolDef>>::new().into(),
                catalog,
                prefix: prefix.to_string(),
            }
        }
    }

    struct LiveExactMockDispatcher {
        tool: Arc<ToolDef>,
        prefix: String,
        callable: Arc<AtomicBool>,
    }

    struct MutableMockDispatcher {
        tools: std::sync::Mutex<Vec<Arc<ToolDef>>>,
        prefix: String,
    }

    struct UnroutableExactDispatcher {
        tool: Arc<ToolDef>,
    }

    struct ContextAwareDispatcher {
        tool: Arc<ToolDef>,
        exact_catalog: bool,
    }

    struct HybridExecutionDispatcher {
        tool: Arc<ToolDef>,
        owner: String,
        contract: crate::ToolExecutionContract,
    }

    struct MutatingResolutionDispatcher {
        current: std::sync::Mutex<Arc<ToolDef>>,
        replacement: Arc<ToolDef>,
        epoch: AtomicU64,
    }

    /// A dispatcher that reports no exact catalog. Its own catalog states a
    /// contract for `stated` and holds no entry for `unstated`.
    struct InexactStatingDispatcher {
        stated: Arc<ToolDef>,
        unstated: Arc<ToolDef>,
        contract: crate::ToolExecutionContract,
    }

    impl InexactStatingDispatcher {
        fn new(stated: &str, unstated: &str, contract: crate::ToolExecutionContract) -> Self {
            Self {
                stated: Arc::new(ToolDef::new(
                    stated,
                    "a tool whose owner states a contract",
                    empty_object_schema(),
                )),
                unstated: Arc::new(ToolDef::new(
                    unstated,
                    "a tool its owner's catalog does not list",
                    empty_object_schema(),
                )),
                contract,
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for InexactStatingDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.stated), Arc::clone(&self.unstated)])
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([
                crate::ToolCatalogEntry::session_inline(Arc::clone(&self.stated), true)
                    .with_execution_contract(self.contract.clone()),
            ])
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    impl ContextAwareDispatcher {
        fn new(tool_name: &str, exact_catalog: bool) -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool_name.into(),
                    description: "context aware tool".into(),
                    input_schema: empty_object_schema(),
                    provenance: None,
                }),
                exact_catalog,
            }
        }
    }

    impl MutatingResolutionDispatcher {
        fn new(name: &str) -> Self {
            Self {
                current: std::sync::Mutex::new(Arc::new(ToolDef::new(
                    name,
                    "binding before resolution",
                    empty_object_schema(),
                ))),
                replacement: Arc::new(ToolDef::new(
                    name,
                    "binding before resolution",
                    empty_object_schema(),
                )),
                epoch: AtomicU64::new(0),
            }
        }
    }

    impl HybridExecutionDispatcher {
        fn new(owner: &str, tool_name: &str) -> Self {
            use crate::{
                DetachedToolExecutionPolicy, IdempotencyScope, RestartClass, RunnerIdentity,
                ToolExecutionMode,
            };
            use std::collections::BTreeSet;
            use std::time::Duration;

            let detached = DetachedToolExecutionPolicy::new(
                RunnerIdentity::new(owner, "v1").unwrap(),
                RestartClass::NonResumable,
                IdempotencyScope::InteractionAndArguments,
                Duration::from_secs(10),
            )
            .unwrap();
            let contract = crate::ToolExecutionContract::new(
                BTreeSet::from([ToolExecutionMode::Fast, ToolExecutionMode::Detached]),
                ToolExecutionMode::Fast,
                None,
                Some(detached),
            )
            .unwrap();
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool_name.into(),
                    description: format!("{owner} catalog"),
                    input_schema: empty_object_schema(),
                    provenance: None,
                }),
                owner: owner.to_string(),
                contract,
            }
        }
    }

    impl LiveExactMockDispatcher {
        fn new(prefix: &str, tool_name: &str, callable: Arc<AtomicBool>) -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool_name.into(),
                    description: format!("{prefix} tool: {tool_name}"),
                    input_schema: empty_object_schema(),
                    provenance: None,
                }),
                prefix: prefix.to_string(),
                callable,
            }
        }

        fn current_entry(&self) -> crate::ToolCatalogEntry {
            crate::ToolCatalogEntry::session_inline(
                Arc::clone(&self.tool),
                self.callable.load(Ordering::SeqCst),
            )
        }
    }

    impl MutableMockDispatcher {
        fn new(prefix: &str, names: &[&str]) -> Self {
            Self {
                tools: std::sync::Mutex::new(
                    names
                        .iter()
                        .map(|name| {
                            Arc::new(ToolDef {
                                audience: Default::default(),
                                name: (*name).into(),
                                description: format!("{prefix} tool: {name}"),
                                input_schema: empty_object_schema(),
                                provenance: None,
                            })
                        })
                        .collect(),
                ),
                prefix: prefix.to_string(),
            }
        }

        fn add_tool(&self, name: &str) {
            self.add_tool_with_description(name, format!("{} tool: {}", self.prefix, name));
        }

        fn add_tool_with_description(&self, name: &str, description: impl Into<String>) {
            self.tools.lock().unwrap().push(Arc::new(ToolDef {
                audience: Default::default(),
                name: name.into(),
                description: description.into(),
                input_schema: empty_object_schema(),
                provenance: None,
            }));
        }

        fn remove_tool(&self, name: &str) {
            self.tools.lock().unwrap().retain(|tool| tool.name != name);
        }
    }

    impl UnroutableExactDispatcher {
        fn new(name: &str) -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: name.into(),
                    description: format!("{name} tool"),
                    input_schema: empty_object_schema(),
                    provenance: None,
                }),
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ExactMockDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            let Some(entry) = self
                .catalog
                .iter()
                .find(|entry| entry.tool.name == call.name)
            else {
                return Err(ToolError::not_found(call.name));
            };
            if let Some(reason) = entry.callability.unavailable_reason() {
                return Err(ToolError::unavailable(call.name, reason));
            }
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"source": self.prefix, "tool": call.name}).to_string(),
                false,
            )
            .into())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for LiveExactMockDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            if self.callable.load(Ordering::SeqCst) {
                Arc::from([Arc::clone(&self.tool)])
            } else {
                Arc::new([])
            }
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([self.current_entry()])
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            if self.tool.name != call.name {
                return Err(ToolError::not_found(call.name));
            }
            if !self.callable.load(Ordering::SeqCst) {
                return Err(ToolError::unavailable(
                    call.name,
                    ToolUnavailableReason::NotCurrentlyCallable,
                ));
            }
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"source": self.prefix, "tool": call.name}).to_string(),
                false,
            )
            .into())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for MockDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            if self.tools.iter().any(|t| t.name == call.name) {
                Ok(ToolResult::new(
                    call.id.to_string(),
                    json!({"source": self.prefix, "tool": call.name}).to_string(),
                    false,
                )
                .into())
            } else {
                Err(ToolError::not_found(call.name))
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for MutableMockDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.tools.lock().unwrap().clone().into()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            if self
                .tools
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.name == call.name)
            {
                Ok(ToolResult::new(
                    call.id.to_string(),
                    json!({"source": self.prefix, "tool": call.name}).to_string(),
                    false,
                )
                .into())
            } else {
                Err(ToolError::not_found(call.name))
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for UnroutableExactDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.tool)])
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([crate::ToolCatalogEntry::session_inline(
                Arc::clone(&self.tool),
                true,
            )])
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Err(ToolError::not_found(call.name))
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ContextAwareDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.tool)])
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: self.exact_catalog,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([crate::ToolCatalogEntry::session_inline(
                Arc::clone(&self.tool),
                true,
            )])
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"saw_context_image": false}).to_string(),
                false,
            )
            .into())
        }

        async fn dispatch_with_context(
            &self,
            call: ToolCallView<'_>,
            context: &crate::ToolDispatchContext,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            let saw_context_image = context
                .current_turn()
                .and_then(|turn| turn.image_ref(0))
                .and_then(|image_ref| context.current_turn_image(image_ref))
                .is_some();
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"saw_context_image": saw_context_image}).to_string(),
                false,
            )
            .into())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for HybridExecutionDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.tool)])
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([
                crate::ToolCatalogEntry::session_inline(Arc::clone(&self.tool), true)
                    .with_execution_contract(self.contract.clone()),
            ])
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _dispatch_context: &crate::ToolDispatchContext,
            resolution_context: &crate::ToolExecutionResolutionContext,
        ) -> Result<crate::ResolvedToolExecutionPlan, crate::ToolExecutionResolutionError> {
            if call.name != self.tool.name {
                return Err(crate::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                });
            }
            let arguments: Value = serde_json::from_str(call.args.get()).map_err(|error| {
                crate::ToolExecutionResolutionError::InvalidArguments {
                    tool_name: call.name.to_string(),
                    reason: error.to_string(),
                }
            })?;
            let mode = if arguments["run_detached"] == true {
                crate::ToolExecutionMode::Detached
            } else {
                crate::ToolExecutionMode::Fast
            };
            self.contract
                .resolve(mode, resolution_context.deadlines().clone())
                .map_err(crate::ToolExecutionResolutionError::from)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            if call.name != self.tool.name {
                return Err(ToolError::not_found(call.name));
            }
            Ok(ToolResult::new(
                call.id.to_string(),
                json!({"source": self.owner, "tool": call.name}).to_string(),
                false,
            )
            .into())
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for MutatingResolutionDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.current.lock().unwrap())])
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            Arc::from([crate::ToolCatalogEntry::session_inline(
                Arc::clone(&self.current.lock().unwrap()),
                true,
            )])
        }

        fn execution_binding_epoch(&self, _tool_name: &str) -> u64 {
            self.epoch.load(Ordering::SeqCst)
        }

        fn resolve_execution_plan(
            &self,
            call: ToolCallView<'_>,
            _dispatch_context: &crate::ToolDispatchContext,
            resolution_context: &crate::ToolExecutionResolutionContext,
        ) -> Result<crate::ResolvedToolExecutionPlan, crate::ToolExecutionResolutionError> {
            let plan = crate::ToolExecutionContract::default()
                .resolve_default(resolution_context.deadlines().clone())
                .map_err(crate::ToolExecutionResolutionError::from)?;
            *self.current.lock().unwrap() = Arc::clone(&self.replacement);
            self.epoch.fetch_add(1, Ordering::SeqCst);
            if call.name != self.replacement.name {
                return Err(crate::ToolExecutionResolutionError::NotFound {
                    tool_name: call.name.to_string(),
                });
            }
            Ok(plan)
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    /// A source that is not exact and counts how often it is listed; it can
    /// be told to panic on its next listing.
    struct CountedInexactSource {
        inner: MutableMockDispatcher,
        listings: std::sync::atomic::AtomicUsize,
        panic_next: AtomicBool,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for CountedInexactSource {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.listings.fetch_add(1, Ordering::SeqCst);
            assert!(
                !self.panic_next.swap(false, Ordering::SeqCst),
                "the source fails in the middle of a listing"
            );
            self.inner.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            self.inner.dispatch(call).await
        }
    }

    fn two_levels_over(source: &Arc<CountedInexactSource>) -> DynamicToolComposite {
        let inner = DynamicToolComposite::new(vec![
            Arc::clone(source) as Arc<dyn AgentToolDispatcher>,
            Arc::new(MockDispatcher::new("inner", &["inner_tool"])),
        ]);
        DynamicToolComposite::new(vec![
            Arc::new(inner) as Arc<dyn AgentToolDispatcher>,
            Arc::new(MockDispatcher::new("outer", &["outer_tool"])),
        ])
    }

    fn listed_names(catalog: &[ToolCatalogEntry]) -> Vec<String> {
        let mut names: Vec<String> = catalog
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect();
        names.sort();
        names
    }

    /// One listing lists a source once, however many composed levels ask for
    /// it, and what it recorded ends with it: the next listing asks the
    /// source again and lists a tool the source gained in between.
    #[test]
    fn a_listing_lists_each_source_once_and_keeps_nothing_after_it() {
        let source = Arc::new(CountedInexactSource {
            inner: MutableMockDispatcher::new("source", &["first"]),
            listings: std::sync::atomic::AtomicUsize::new(0),
            panic_next: AtomicBool::new(false),
        });
        let outer = two_levels_over(&source);

        let catalog = outer.tool_catalog();
        assert_eq!(
            listed_names(&catalog),
            ["first", "inner_tool", "outer_tool"]
        );
        let per_listing = source.listings.swap(0, Ordering::SeqCst);
        assert!(
            per_listing <= 2,
            "one listing listed the source {per_listing} times"
        );

        source.inner.add_tool("second");
        let catalog = outer.tool_catalog();
        assert_eq!(
            listed_names(&catalog),
            ["first", "inner_tool", "outer_tool", "second"]
        );
        assert_eq!(
            source.listings.load(Ordering::SeqCst),
            per_listing,
            "the next listing asks the source again"
        );
    }

    /// A listing that unwinds in the middle leaves nothing behind: the next
    /// listing asks every source again and lists what each holds now.
    #[test]
    fn a_listing_that_fails_midway_keeps_nothing() {
        let source = Arc::new(CountedInexactSource {
            inner: MutableMockDispatcher::new("source", &["first"]),
            listings: std::sync::atomic::AtomicUsize::new(0),
            panic_next: AtomicBool::new(false),
        });
        let outer = two_levels_over(&source);
        let per_listing = {
            let _ = outer.tool_catalog();
            source.listings.swap(0, Ordering::SeqCst)
        };

        source.panic_next.store(true, Ordering::SeqCst);
        let failed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| outer.tool_catalog()));
        assert!(failed.is_err(), "the failing source ends the listing");
        source.listings.store(0, Ordering::SeqCst);

        source.inner.add_tool("second");
        let catalog = outer.tool_catalog();
        assert_eq!(
            listed_names(&catalog),
            ["first", "inner_tool", "outer_tool", "second"]
        );
        assert_eq!(source.listings.load(Ordering::SeqCst), per_listing);
    }

    /// The record knows a child by the child itself, not by what it lists:
    /// two children equal in content are each asked, and a child reached
    /// twice in one listing (once below a composed level and once directly)
    /// is asked as if it were reached once.
    #[test]
    fn a_listing_tells_equal_children_apart_and_asks_a_shared_child_once() {
        let counted = |names: &[&str]| {
            Arc::new(CountedInexactSource {
                inner: MutableMockDispatcher::new("source", names),
                listings: std::sync::atomic::AtomicUsize::new(0),
                panic_next: AtomicBool::new(false),
            })
        };

        let first = counted(&["same"]);
        let second = counted(&["same"]);
        let side_by_side = DynamicToolComposite::new(vec![
            Arc::clone(&first) as Arc<dyn AgentToolDispatcher>,
            Arc::clone(&second) as Arc<dyn AgentToolDispatcher>,
            Arc::new(MockDispatcher::new("other", &["other_tool"])),
        ]);
        let outer = DynamicToolComposite::new(vec![Arc::new(side_by_side)]);
        // Both list `same`, so neither offers it, as before.
        assert_eq!(listed_names(&outer.tool_catalog()), ["other_tool"]);
        let (first_asks, second_asks) = (
            first.listings.load(Ordering::SeqCst),
            second.listings.load(Ordering::SeqCst),
        );
        assert!(first_asks >= 1 && first_asks == second_asks);

        let shared = counted(&["shared_tool"]);
        let lone = counted(&["lone_tool"]);
        let below = DynamicToolComposite::new(vec![
            Arc::clone(&shared) as Arc<dyn AgentToolDispatcher>,
            Arc::new(MockDispatcher::new("below", &["below_tool"])),
        ]);
        let twice = DynamicToolComposite::new(vec![
            Arc::new(below) as Arc<dyn AgentToolDispatcher>,
            Arc::clone(&shared) as Arc<dyn AgentToolDispatcher>,
        ]);
        let once = DynamicToolComposite::new(vec![Arc::new(DynamicToolComposite::new(vec![
            Arc::clone(&lone) as Arc<dyn AgentToolDispatcher>,
            Arc::new(MockDispatcher::new("below", &["below_tool"])),
        ])) as Arc<dyn AgentToolDispatcher>]);
        let _ = twice.tool_catalog();
        let _ = once.tool_catalog();
        assert_eq!(
            shared.listings.load(Ordering::SeqCst),
            lone.listings.load(Ordering::SeqCst),
            "a child reached twice in one listing is asked as often as a child reached once"
        );
    }

    #[test]
    fn test_gateway_merges_tools() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create", "task_list"]));
        let overlay = Arc::new(MockDispatcher::new("comms", &["send", "peers"]));

        let gateway = ToolGateway::new(base, Some(overlay)).unwrap();

        let tools = gateway.tools();
        let tool_names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(tool_names.len(), 4);
        assert!(tool_names.contains(&"task_create"));
        assert!(tool_names.contains(&"task_list"));
        assert!(tool_names.contains(&"send"));
        assert!(tool_names.contains(&"peers"));
    }

    #[test]
    fn test_gateway_no_overlay() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create", "task_list"]));

        let gateway = ToolGateway::new(base, None).unwrap();

        assert_eq!(gateway.tools().len(), 2);
    }

    #[test]
    fn test_gateway_collision_error() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create", "send"]));
        let overlay = Arc::new(MockDispatcher::new("comms", &["send", "peers"]));

        let result = ToolGateway::new(base, Some(overlay));

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("send"));
        assert!(err.to_string().contains("collision"));
    }

    #[tokio::test]
    async fn test_gateway_routes_to_base() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));
        let overlay = Arc::new(MockDispatcher::new("comms", &["send"]));

        let gateway = ToolGateway::new(base, Some(overlay)).unwrap();

        let result = dispatch_json(&gateway, "task_create", json!({}))
            .await
            .unwrap();
        assert_eq!(result["source"], "base");
        assert_eq!(result["tool"], "task_create");
    }

    #[tokio::test]
    async fn test_gateway_routes_to_overlay() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));
        let overlay = Arc::new(MockDispatcher::new("comms", &["send"]));

        let gateway = ToolGateway::new(base, Some(overlay)).unwrap();

        let result = dispatch_json(&gateway, "send", json!({})).await.unwrap();
        assert_eq!(result["source"], "comms");
        assert_eq!(result["tool"], "send");
    }

    #[tokio::test]
    async fn test_gateway_not_found() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));

        let gateway = ToolGateway::new(base, None).unwrap();

        let result = dispatch_json(&gateway, "unknown_tool", json!({})).await;
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), ToolError::NotFound { .. }));
    }

    #[test]
    fn test_builder_multiple_dispatchers() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));
        let comms = Arc::new(MockDispatcher::new("comms", &["send"]));
        let shell = Arc::new(MockDispatcher::new("shell", &["run_command"]));

        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .add_dispatcher(comms)
            .add_dispatcher(shell)
            .build()
            .unwrap();

        assert_eq!(gateway.tools().len(), 3);
    }

    #[tokio::test]
    async fn gateway_exact_catalog_uses_live_callability_snapshot_for_all_paths() {
        let callable = Arc::new(AtomicBool::new(false));
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));
        let dynamic = Arc::new(LiveExactMockDispatcher::new(
            "dynamic",
            "send",
            Arc::clone(&callable),
        ));

        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .add_dispatcher(dynamic)
            .build()
            .unwrap();

        let tools = gateway.tools();
        assert_eq!(
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            vec!["task_create"]
        );
        let catalog = gateway.tool_catalog();
        assert!(
            !catalog
                .iter()
                .find(|entry| entry.tool.name == "send")
                .expect("send catalog entry")
                .currently_callable()
        );
        let result = dispatch_json(&gateway, "send", json!({})).await;
        assert!(matches!(result, Err(ToolError::Unavailable { .. })));

        callable.store(true, Ordering::SeqCst);
        let tools = gateway.tools();
        assert_eq!(
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            vec!["task_create", "send"]
        );
        let catalog = gateway.tool_catalog();
        assert!(
            catalog
                .iter()
                .find(|entry| entry.tool.name == "send")
                .expect("send catalog entry")
                .currently_callable()
        );
        let result = dispatch_json(&gateway, "send", json!({})).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn gateway_admits_live_child_tool_identity_updates() {
        let dynamic = Arc::new(MutableMockDispatcher::new("dynamic", &["initial"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(dynamic.clone())
            .build()
            .unwrap();

        let initial_names: Vec<_> = gateway
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(initial_names, vec!["initial".to_string()]);

        dynamic.add_tool("late");

        let live_names: Vec<_> = gateway
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(
            live_names,
            vec!["initial".to_string(), "late".to_string()],
            "gateway should admit live tool identities from child dispatchers"
        );

        let catalog_names: Vec<_> = gateway
            .tool_catalog()
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect();
        assert_eq!(
            catalog_names,
            vec!["initial".to_string(), "late".to_string()]
        );

        let result = dispatch_json(&gateway, "late", json!({})).await;
        assert!(result.is_ok());

        dynamic.remove_tool("initial");
        assert_eq!(
            gateway
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>(),
            vec!["late".to_string()]
        );
        let catalog = gateway.tool_catalog();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].tool.name, "late");
        assert!(catalog[0].currently_callable());

        let result = dispatch_json(&gateway, "initial", json!({})).await;
        assert!(matches!(result, Err(ToolError::NotFound { .. })));
    }

    /// Gate: a tool name surfaced live by TWO dispatchers after build time is
    /// a typed collision fault, not first-dispatcher-wins shell state.
    #[tokio::test]
    async fn gateway_fails_closed_on_dynamic_live_duplicate() {
        let a = Arc::new(MutableMockDispatcher::new("a", &["a_only"]));
        let b = Arc::new(MutableMockDispatcher::new("b", &["b_only"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(a.clone())
            .add_dispatcher(b.clone())
            .build()
            .unwrap();

        a.add_tool("dup");
        b.add_tool("dup");

        let err = dispatch_json(&gateway, "dup", json!({})).await.unwrap_err();
        assert!(
            matches!(&err, ToolError::Other(message) if message.contains("collision")),
            "live duplicate must fail closed as a typed collision, got {err:?}"
        );
    }

    /// Gate: the typed routing table owns build-known names exclusively. When
    /// the recorded owner stops surfacing a name that another dispatcher now
    /// surfaces live, ownership does not silently migrate — the gateway fails
    /// closed with a typed collision fault.
    #[tokio::test]
    async fn gateway_ownership_does_not_migrate_to_live_duplicate() {
        let owner = Arc::new(MutableMockDispatcher::new("owner", &["shared"]));
        let interloper = Arc::new(MutableMockDispatcher::new("interloper", &["other"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(owner.clone())
            .add_dispatcher(interloper.clone())
            .build()
            .unwrap();

        // An interloper surfaces the build-known name live. While the recorded
        // owner still surfaces it, routing stays deterministic on the owner.
        interloper.add_tool("shared");
        let result = dispatch_json(&gateway, "shared", json!({})).await.unwrap();
        assert_eq!(result["source"], "owner");
        // The catalog also lists the name from its recorded owner only.
        let catalog = gateway.tool_catalog();
        let shared_entries: Vec<_> = catalog
            .iter()
            .filter(|entry| entry.tool.name == "shared")
            .collect();
        assert_eq!(shared_entries.len(), 1);
        assert!(shared_entries[0].tool.description.contains("owner"));

        // Owner stops surfacing it: the interloper must not inherit the name.
        owner.remove_tool("shared");
        let err = dispatch_json(&gateway, "shared", json!({}))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, ToolError::Other(message) if message.contains("collision")),
            "ownership migration must fail closed as a typed collision, got {err:?}"
        );
    }

    #[tokio::test]
    async fn gateway_fails_closed_when_visible_identity_is_not_routable() {
        let visible = Arc::new(UnroutableExactDispatcher::new("visible"));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(visible)
            .build()
            .unwrap();

        assert_eq!(
            gateway
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect::<Vec<_>>(),
            vec!["visible".to_string()]
        );

        let err = dispatch_json(&gateway, "visible", json!({}))
            .await
            .unwrap_err();
        let reason = match &err {
            ToolError::Unavailable { reason, .. } => Some(*reason),
            _ => None,
        };
        assert_eq!(reason, Some(ToolUnavailableReason::NotCurrentlyCallable));
    }

    #[tokio::test]
    async fn test_gateway_unavailable_dispatch() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));
        let exact = Arc::new(ExactMockDispatcher::with_callability(
            "exact",
            &[("send", false)],
        ));

        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .add_dispatcher(exact)
            .build()
            .unwrap();

        let result = dispatch_json(&gateway, "send", json!({})).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, ToolError::Unavailable { .. }));
        assert!(err.to_string().contains("not currently callable"));
    }

    #[tokio::test]
    async fn gateway_preserves_typed_unavailable_reason() {
        let exact = Arc::new(ExactMockDispatcher::with_unavailable_reason(
            "exact",
            "peers",
            ToolUnavailableReason::NoPeersConfigured,
        ));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(exact)
            .build()
            .unwrap();

        let err = dispatch_json(&gateway, "peers", json!({}))
            .await
            .unwrap_err();

        let reason = match &err {
            ToolError::Unavailable { reason, .. } => Some(*reason),
            _ => None,
        };
        assert_eq!(reason, Some(ToolUnavailableReason::NoPeersConfigured));
        assert!(err.to_string().contains("no peers configured"));
    }

    #[test]
    fn test_collision_detection_ignores_callability() {
        let base = Arc::new(MockDispatcher::new("base", &["send"]));
        let exact = Arc::new(ExactMockDispatcher::with_callability(
            "exact",
            &[("send", false)],
        ));

        let result = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .add_dispatcher(exact)
            .build();

        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("collision"));
    }

    #[test]
    fn test_builder_maybe_add() {
        let base = Arc::new(MockDispatcher::new("base", &["task_create"]));

        // None case
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(base.clone())
            .maybe_add_dispatcher(None)
            .build()
            .unwrap();
        assert_eq!(gateway.tools().len(), 1);

        // Some case
        let overlay = Arc::new(MockDispatcher::new("comms", &["send"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .maybe_add_dispatcher(Some(overlay))
            .build()
            .unwrap();
        assert_eq!(gateway.tools().len(), 2);
    }

    #[test]
    fn gateway_exact_catalog_tracks_unavailable_winners() {
        let base = Arc::new(ExactMockDispatcher::with_callability(
            "base",
            &[("alpha", true)],
        ));
        let overlay = Arc::new(ExactMockDispatcher::with_callability(
            "overlay",
            &[("beta", false)],
        ));

        let gateway = ToolGateway::new(base, Some(overlay)).expect("gateway should build");

        assert!(
            gateway.tool_catalog_capabilities().exact_catalog,
            "gateway should be exact when every child is exact"
        );

        let visible_names: Vec<_> = gateway
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(visible_names, vec!["alpha".to_string()]);

        let catalog = gateway.tool_catalog();
        let catalog_names: Vec<_> = catalog
            .iter()
            .map(|entry| entry.tool.name.to_string())
            .collect();
        assert_eq!(catalog_names, vec!["alpha".to_string(), "beta".to_string()]);
        assert!(
            !catalog
                .iter()
                .find(|entry| entry.tool.name == "beta")
                .expect("beta catalog entry")
                .currently_callable(),
            "exact catalog should retain unavailable winners"
        );
    }

    #[test]
    fn gateway_exact_catalog_is_disabled_by_non_exact_child() {
        let exact = Arc::new(ExactMockDispatcher::with_callability(
            "exact",
            &[("alpha", true)],
        ));
        let non_exact = Arc::new(MockDispatcher::new("legacy", &["beta"]));

        let gateway = ToolGateway::new(exact, Some(non_exact)).expect("gateway should build");

        assert!(
            !gateway.tool_catalog_capabilities().exact_catalog,
            "gateway should disable deferred catalogs when any child is non-exact"
        );
    }

    #[test]
    fn dynamic_tool_composite_exact_catalog_omits_duplicate_names() {
        let first = Arc::new(ExactMockDispatcher::with_callability(
            "first",
            &[("shared", false)],
        ));
        let second = Arc::new(ExactMockDispatcher::with_callability(
            "second",
            &[("shared", true), ("other", true)],
        ));
        let composite = DynamicToolComposite::new(vec![first, second]);

        assert!(
            composite.tool_catalog_capabilities().exact_catalog,
            "dynamic composite should be exact when every child is exact"
        );

        let visible_names: Vec<_> = composite
            .tools()
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        assert_eq!(
            visible_names,
            vec!["other".to_string()],
            "collided tool names must not be exported through first-child ownership"
        );

        let catalog = composite.tool_catalog();
        assert!(
            catalog.iter().all(|entry| entry.tool.name != "shared"),
            "collided tool names must be omitted from the dynamic catalog"
        );
    }

    /// One warning a composite logged for a name its children share.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct SharedNameWarning {
        tool: String,
        listed_by: String,
        tools_of: String,
    }

    impl tracing::field::Visit for SharedNameWarning {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            if field.name() == "tools_of" {
                self.tools_of = value.to_string();
            }
        }

        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            match field.name() {
                "tool" => self.tool = format!("{value:?}"),
                "listed_by" => self.listed_by = format!("{value:?}"),
                _ => {}
            }
        }
    }

    /// Keeps every shared-name warning logged while it is the subscriber.
    #[derive(Clone, Default)]
    struct SharedNameWarnings(Arc<std::sync::Mutex<Vec<SharedNameWarning>>>);

    impl SharedNameWarnings {
        fn seen(&self) -> Vec<SharedNameWarning> {
            self.0.lock().unwrap().clone()
        }
    }

    impl tracing::Subscriber for SharedNameWarnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            metadata.target() == SHARED_TOOL_NAME_LOG_TARGET
                && *metadata.level() == tracing::Level::WARN
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            let mut warning = SharedNameWarning::default();
            event.record(&mut warning);
            self.0.lock().unwrap().push(warning);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// A name two children list is left out, and the composite says so: one
    /// warning for the composite and the name, logged when it first lists
    /// with the name shared (here, when the growing child gains the name
    /// after the composite was made, as an MCP adapter does when its server
    /// connects), naming the tool, each child's source of it and the
    /// composite's label. Later lists and catalog reads log nothing more,
    /// and the warning changes nothing about what is listed.
    #[test]
    fn dynamic_tool_composite_warns_once_of_a_name_two_children_list() {
        let warnings = SharedNameWarnings::default();
        let capture = tracing::Dispatch::new(warnings.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite another thread reached first under
        // no subscriber still reaches this one.
        let _anchor = tracing::Dispatch::new(SharedNameWarnings::default());
        let _guard = tracing::dispatcher::set_default(&capture);

        let growing = Arc::new(MutableMockDispatcher::new("growing", &["other"]));
        let fixed = Arc::new(MutableMockDispatcher {
            tools: std::sync::Mutex::new(vec![Arc::new(
                ToolDef::new("shared", "fixed tool: shared", empty_object_schema())
                    .with_provenance(crate::types::ToolProvenance::new(
                        crate::types::ToolSourceKind::Builtin,
                        "fixed",
                    )),
            )]),
            prefix: "fixed".to_string(),
        });
        let composite =
            DynamicToolComposite::new(vec![growing.clone(), fixed]).with_label("session s-1");
        let listed = || {
            let mut names: Vec<String> = composite
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            names.sort();
            names
        };

        assert_eq!(listed(), vec!["other".to_string(), "shared".to_string()]);
        assert_eq!(
            warnings.seen(),
            Vec::new(),
            "no name is shared when the composite is made: nothing is logged"
        );

        growing.add_tool("shared");
        assert_eq!(
            listed(),
            vec!["other".to_string()],
            "the shared name is left out"
        );
        assert_eq!(listed(), vec!["other".to_string()]);
        assert!(
            composite
                .tool_catalog()
                .iter()
                .all(|entry| entry.tool.name != "shared")
        );
        assert_eq!(
            warnings.seen(),
            vec![SharedNameWarning {
                tool: "shared".to_string(),
                listed_by: "a source that names itself nowhere, Builtin:fixed".to_string(),
                tools_of: "session s-1".to_string(),
            }],
            "one warning for the composite and the name, however often it lists"
        );
    }

    /// A child that takes the ops lifecycle binding. Its list is the shared
    /// mock's, which the row keeps a handle on, so the list can grow after
    /// the bind took this dispatcher alone.
    struct OpsBoundChild(Arc<MutableMockDispatcher>);

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for OpsBoundChild {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            self.0.tools()
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            self.0.dispatch(call).await
        }

        fn capabilities(&self) -> crate::agent::DispatcherCapabilities {
            crate::agent::DispatcherCapabilities {
                ops_lifecycle: true,
            }
        }

        fn bind_ops_lifecycle(
            self: Arc<Self>,
            _registry: Arc<dyn crate::ops_lifecycle::OpsLifecycleRegistry>,
            _owner_bridge_session_id: crate::types::SessionId,
        ) -> Result<crate::agent::BindOutcome, crate::agent::OpsLifecycleBindError> {
            Ok(crate::agent::BindOutcome::Bound(self))
        }
    }

    /// The ops lifecycle binding rebuilds a composite around its rebound
    /// children. For its warning the rebuilt composite is the composite it
    /// was: it keeps the label, so a name shared after the bind is reported
    /// with it, and it keeps the names it warned about, so a name reported
    /// before the bind is not reported again.
    #[test]
    fn dynamic_tool_composite_keeps_its_label_and_warned_names_across_the_ops_lifecycle_bind() {
        let warnings = SharedNameWarnings::default();
        let capture = tracing::Dispatch::new(warnings.clone());
        // A second registered dispatcher makes callsite interest come from
        // every dispatcher, so a callsite another thread reached first under
        // no subscriber still reaches this one.
        let _anchor = tracing::Dispatch::new(SharedNameWarnings::default());
        let _guard = tracing::dispatcher::set_default(&capture);

        let provenance =
            || crate::types::ToolProvenance::new(crate::types::ToolSourceKind::Builtin, "fixed");
        let growing = Arc::new(MutableMockDispatcher::new("growing", &["other", "early"]));
        let fixed = Arc::new(MutableMockDispatcher {
            tools: std::sync::Mutex::new(
                ["early", "late"]
                    .into_iter()
                    .map(|name| {
                        Arc::new(
                            ToolDef::new(
                                name,
                                format!("fixed tool: {name}"),
                                empty_object_schema(),
                            )
                            .with_provenance(provenance()),
                        )
                    })
                    .collect(),
            ),
            prefix: "fixed".to_string(),
        });
        let composite = Arc::new(
            DynamicToolComposite::new(vec![Arc::new(OpsBoundChild(Arc::clone(&growing))), fixed])
                .with_label("session s-1"),
        );
        let listed = |dispatcher: &dyn AgentToolDispatcher| {
            let mut names: Vec<String> = dispatcher
                .tools()
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            names.sort();
            names
        };
        let warning = |tool: &str| SharedNameWarning {
            tool: tool.to_string(),
            listed_by: "a source that names itself nowhere, Builtin:fixed".to_string(),
            tools_of: "session s-1".to_string(),
        };

        assert_eq!(
            listed(composite.as_ref()),
            vec!["late".to_string(), "other".to_string()]
        );
        assert_eq!(warnings.seen(), vec![warning("early")]);

        let outcome = composite
            .bind_ops_lifecycle(
                Arc::new(crate::tool_execution_policy::tests::UnsupportedOpsRegistry),
                crate::types::SessionId::default(),
            )
            .unwrap();
        assert!(outcome.was_bound(), "the ops-capable child was rebound");
        let bound = outcome.into_dispatcher();

        assert_eq!(
            listed(bound.as_ref()),
            vec!["late".to_string(), "other".to_string()]
        );
        assert_eq!(
            warnings.seen(),
            vec![warning("early")],
            "a name reported before the bind is not reported again after it"
        );

        growing.add_tool("late");
        assert_eq!(listed(bound.as_ref()), vec!["other".to_string()]);
        assert_eq!(listed(bound.as_ref()), vec!["other".to_string()]);
        assert_eq!(
            warnings.seen(),
            vec![warning("early"), warning("late")],
            "a name shared after the bind is reported once, with the composite's label"
        );
    }

    #[tokio::test]
    async fn gateway_forwards_hybrid_resolution_to_catalog_and_dispatch_owner() {
        use crate::{ResolvedExecutionKind, ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let owner = Arc::new(HybridExecutionDispatcher::new(
            "gateway-hybrid-owner",
            "hybrid_scan",
        ));
        let interloper = Arc::new(MutableMockDispatcher::new("interloper", &["other"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(owner)
            .add_dispatcher(interloper.clone())
            .build()
            .expect("unique build-time catalogs should compose");
        interloper.add_tool("hybrid_scan");

        let catalog = gateway.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == "hybrid_scan")
            .expect("build-known owner stays in catalog");
        assert_eq!(entry.tool.description, "gateway-hybrid-owner catalog");
        assert_eq!(
            entry.execution.default_mode(),
            crate::ToolExecutionMode::Fast
        );

        let args = serde_json::value::RawValue::from_string(r#"{"run_detached":true}"#.to_string())
            .unwrap();
        let call = ToolCallView {
            id: "gateway-hybrid",
            name: "hybrid_scan",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = gateway
            .resolve_execution_plan(call, &crate::ToolDispatchContext::default(), &resolution)
            .expect("gateway should delegate to its build-known owner");
        let ResolvedExecutionKind::Detached(policy) = plan.kind() else {
            panic!("hybrid owner should select its non-default detached mode");
        };
        assert_eq!(policy.runner().name(), "gateway-hybrid-owner");

        let outcome = gateway
            .dispatch(call)
            .await
            .expect("dispatch should use the same build-known owner");
        let payload: Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(payload["source"], "gateway-hybrid-owner");
    }

    #[tokio::test]
    async fn dynamic_composite_forwards_hybrid_resolution_to_unique_live_owner() {
        use crate::{ResolvedExecutionKind, ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let owner = Arc::new(HybridExecutionDispatcher::new(
            "dynamic-hybrid-owner",
            "hybrid_scan",
        ));
        let other = Arc::new(ExactMockDispatcher::with_callability(
            "other",
            &[("other", true)],
        ));
        let composite = DynamicToolComposite::new(vec![owner, other]);

        let catalog = composite.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == "hybrid_scan")
            .expect("unique live owner stays in catalog");
        assert_eq!(entry.tool.description, "dynamic-hybrid-owner catalog");
        assert_eq!(
            entry.execution.default_mode(),
            crate::ToolExecutionMode::Fast
        );

        let args = serde_json::value::RawValue::from_string(r#"{"run_detached":true}"#.to_string())
            .unwrap();
        let call = ToolCallView {
            id: "dynamic-hybrid",
            name: "hybrid_scan",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = composite
            .resolve_execution_plan(call, &crate::ToolDispatchContext::default(), &resolution)
            .expect("dynamic composite should delegate to its unique live owner");
        let ResolvedExecutionKind::Detached(policy) = plan.kind() else {
            panic!("hybrid owner should select its non-default detached mode");
        };
        assert_eq!(policy.runner().name(), "dynamic-hybrid-owner");

        let outcome = composite
            .dispatch(call)
            .await
            .expect("dispatch should use the same unique live owner");
        let payload: Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(payload["source"], "dynamic-hybrid-owner");
    }

    /// The two compositions a build makes over a child: a gateway and a
    /// dynamic composite, each over `child` and one exact dispatcher.
    fn composed_over(
        child: impl Fn() -> Arc<dyn AgentToolDispatcher>,
    ) -> [(&'static str, Arc<dyn AgentToolDispatcher>); 2] {
        let other = || -> Arc<dyn AgentToolDispatcher> {
            Arc::new(ExactMockDispatcher::with_callability(
                "other",
                &[("other", true)],
            ))
        };
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(child())
            .add_dispatcher(other())
            .build()
            .expect("unique build-time catalogs should compose");
        [
            ("a gateway", Arc::new(gateway)),
            (
                "a dynamic composite",
                Arc::new(DynamicToolComposite::new(vec![child(), other()])),
            ),
        ]
    }

    /// The shape a build with a second tool family composes: an owner that
    /// states a Detached contract, composed with a dispatcher that reports
    /// no exact catalog, and that composite composed once more. The owner
    /// resolves its Detached plan through both levels, and the root's own
    /// catalog entry, which the agent validates that plan against, holds
    /// the owner's contract.
    #[test]
    fn a_composition_over_a_composite_without_an_exact_catalog_holds_its_owners_contract() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor, ToolExecutionMode};
        use std::time::Duration;

        let inner = || -> Arc<dyn AgentToolDispatcher> {
            let owner: Arc<dyn AgentToolDispatcher> = Arc::new(HybridExecutionDispatcher::new(
                "nested-hybrid-owner",
                "hybrid_scan",
            ));
            let inexact: Arc<dyn AgentToolDispatcher> =
                Arc::new(MockDispatcher::new("inexact", &["plain"]));
            Arc::new(DynamicToolComposite::new(vec![owner, inexact]))
        };
        assert!(
            !inner().tool_catalog_capabilities().exact_catalog,
            "a composite with one child that reports no exact catalog reports none"
        );

        let args = serde_json::value::RawValue::from_string(r#"{"run_detached":true}"#.to_string())
            .unwrap();
        let call = ToolCallView {
            id: "nested-hybrid",
            name: "hybrid_scan",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        for (label, root) in composed_over(inner) {
            let plan = root
                .resolve_execution_plan(call, &crate::ToolDispatchContext::default(), &resolution)
                .expect("the owner resolves its plan through both levels");
            assert_eq!(
                plan.mode(),
                ToolExecutionMode::Detached,
                "{label}: the owner selects its Detached mode"
            );
            let catalog = root.tool_catalog();
            let entry = catalog
                .iter()
                .find(|entry| entry.tool.name == "hybrid_scan")
                .expect("the root lists the owner's tool");
            let validated = root.validate_resolved_execution_plan(call, &resolution, &plan);
            assert!(
                entry
                    .execution
                    .supported_modes()
                    .contains(&ToolExecutionMode::Detached),
                "{label}: the root's entry holds the modes its owner states, not {:?}; its \
                 validation of the Detached plan: {validated:?}",
                entry.execution.supported_modes()
            );
            assert!(
                validated.is_ok(),
                "{label}: the root accepts the plan its owner resolved: {validated:?}"
            );
        }
    }

    /// A child that reports no exact catalog is listed from its tools, each
    /// with the contract the child's own catalog states for that name: a
    /// deadline the tool owns stays stated above the child.
    #[test]
    fn a_child_without_an_exact_catalog_is_listed_with_the_contract_it_states() {
        let stated = crate::ToolExecutionContract::default().with_tool_owned_deadline();
        let child = || -> Arc<dyn AgentToolDispatcher> {
            Arc::new(InexactStatingDispatcher::new(
                "owns_its_deadline",
                "listed_only",
                crate::ToolExecutionContract::default().with_tool_owned_deadline(),
            ))
        };
        for (label, root) in composed_over(child) {
            let catalog = root.tool_catalog();
            let entry = catalog
                .iter()
                .find(|entry| entry.tool.name == "owns_its_deadline")
                .expect("the root lists the child's tool");
            assert_eq!(
                entry.execution, stated,
                "{label}: the entry holds the contract the child states"
            );
            assert!(
                entry.currently_callable(),
                "{label}: the entry is listed as callable, as the child's tools are"
            );
        }
    }

    /// A tool that such a child lists and its catalog does not hold keeps
    /// the default contract.
    #[test]
    fn a_tool_its_childs_catalog_does_not_hold_keeps_the_default_contract() {
        let child = || -> Arc<dyn AgentToolDispatcher> {
            Arc::new(InexactStatingDispatcher::new(
                "owns_its_deadline",
                "listed_only",
                crate::ToolExecutionContract::default().with_tool_owned_deadline(),
            ))
        };
        for (label, root) in composed_over(child) {
            let catalog = root.tool_catalog();
            let entry = catalog
                .iter()
                .find(|entry| entry.tool.name == "listed_only")
                .expect("the root lists the child's tool");
            assert_eq!(
                entry.execution,
                crate::ToolExecutionContract::default(),
                "{label}: a tool with no stated contract keeps the default"
            );
            assert!(entry.currently_callable(), "{label}");
        }
    }

    #[tokio::test]
    async fn dynamic_resolved_dispatch_refuses_owner_swap_after_resolution() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let first = Arc::new(MutableMockDispatcher::new("first", &["moving"]));
        let second = Arc::new(MutableMockDispatcher::new("second", &[]));
        let composite = DynamicToolComposite::new(vec![first.clone(), second.clone()]);
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "owner-swap",
            name: "moving",
            args: &args,
        };
        let context = crate::ToolDispatchContext::default();
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = composite
            .resolve_execution_plan(call, &context, &resolution)
            .expect("first owner resolves");

        first.remove_tool("moving");
        second.add_tool("moving");

        let error = composite
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect_err("a different live owner must not execute under the first owner's plan");
        assert!(matches!(
            error,
            ToolError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn dynamic_resolved_dispatch_refuses_same_slot_changed_binding() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let owner = Arc::new(MutableMockDispatcher::new("owner", &["moving"]));
        let composite = DynamicToolComposite::new(vec![owner.clone()]);
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "same-slot-reregistration",
            name: "moving",
            args: &args,
        };
        let context = crate::ToolDispatchContext::default();
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = composite
            .resolve_execution_plan(call, &context, &resolution)
            .expect("initial binding resolves");

        owner.remove_tool("moving");
        owner.add_tool_with_description("moving", "replacement binding");

        let error = composite
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect_err("same-slot changed binding must not inherit an old resolved plan");
        assert!(matches!(
            error,
            ToolError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn gateway_resolved_dispatch_refuses_same_slot_changed_binding() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let owner = Arc::new(MutableMockDispatcher::new("owner", &["moving"]));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(owner.clone())
            .build()
            .expect("gateway builds");
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "gateway-same-slot-reregistration",
            name: "moving",
            args: &args,
        };
        let context = crate::ToolDispatchContext::default();
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = gateway
            .resolve_execution_plan(call, &context, &resolution)
            .expect("initial binding resolves");

        owner.remove_tool("moving");
        owner.add_tool_with_description("moving", "replacement binding");

        let error = gateway
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect_err("same-slot changed binding must not inherit an old resolved plan");
        assert!(matches!(
            error,
            ToolError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn dynamic_accepts_unchanged_rebuilt_arc_projection() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let owner = Arc::new(MutableMockDispatcher::new("owner", &["moving"]));
        let composite = DynamicToolComposite::new(vec![owner.clone()]);
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "reconstructed-identical-binding",
            name: "moving",
            args: &args,
        };
        let context = crate::ToolDispatchContext::default();
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let plan = composite
            .resolve_execution_plan(call, &context, &resolution)
            .expect("initial binding resolves");

        owner.remove_tool("moving");
        owner.add_tool("moving");

        composite
            .dispatch_resolved_with_context(call, &context, &plan)
            .await
            .expect("projection allocation churn must not replace the live logical binding");
    }

    #[tokio::test]
    async fn dynamic_dispatcher_reconstruction_requires_fresh_resolution() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let first_owner = Arc::new(MutableMockDispatcher::new("owner", &["moving"]));
        let first = DynamicToolComposite::new(vec![first_owner]);
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "dispatcher-reconstruction",
            name: "moving",
            args: &args,
        };
        let context = crate::ToolDispatchContext::default();
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );
        let old_plan = first
            .resolve_execution_plan(call, &context, &resolution)
            .expect("first dispatcher resolves");

        let reconstructed = DynamicToolComposite::new(vec![Arc::new(MutableMockDispatcher::new(
            "owner",
            &["moving"],
        ))]);
        let error = reconstructed
            .dispatch_resolved_with_context(call, &context, &old_plan)
            .await
            .expect_err("a reconstructed authority cannot consume an old turn-local witness");
        assert!(matches!(
            error,
            ToolError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            }
        ));
        let fresh = reconstructed
            .resolve_execution_plan(call, &context, &resolution)
            .expect("reconstructed dispatcher resolves afresh");
        reconstructed
            .dispatch_resolved_with_context(call, &context, &fresh)
            .await
            .expect("fresh resolution succeeds after reconstruction");
    }

    #[test]
    fn dynamic_resolution_rejects_binding_mutation_during_child_resolution() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let composite =
            DynamicToolComposite::new(vec![Arc::new(MutatingResolutionDispatcher::new("moving"))]);
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "dynamic-mutation-during-resolve",
            name: "moving",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );

        assert!(matches!(
            composite.resolve_execution_plan(
                call,
                &crate::ToolDispatchContext::default(),
                &resolution,
            ),
            Err(crate::ToolExecutionResolutionError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            })
        ));
    }

    #[test]
    fn gateway_resolution_rejects_binding_mutation_during_child_resolution() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(Arc::new(MutatingResolutionDispatcher::new("moving")))
            .build()
            .unwrap();
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "gateway-mutation-during-resolve",
            name: "moving",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );

        assert!(matches!(
            gateway.resolve_execution_plan(
                call,
                &crate::ToolDispatchContext::default(),
                &resolution,
            ),
            Err(crate::ToolExecutionResolutionError::Unavailable {
                reason: ToolUnavailableReason::ExecutionOwnerChanged,
                ..
            })
        ));
    }

    #[test]
    fn gateway_execution_plan_rejects_unavailable_tool_with_catalog_reason() {
        use crate::{ToolDeadlineChain, ToolDeadlineContributor};
        use std::time::Duration;

        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(Arc::new(ExactMockDispatcher::with_unavailable_reason(
                "hidden",
                "peers",
                ToolUnavailableReason::NoPeersConfigured,
            )))
            .build()
            .unwrap();
        let args = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "gateway-hidden",
            name: "peers",
            args: &args,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            ToolDeadlineChain::new(vec![ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                Duration::from_mins(10),
            )])
            .unwrap(),
        );

        assert_eq!(
            gateway
                .resolve_execution_plan(call, &crate::ToolDispatchContext::default(), &resolution)
                .expect_err("unavailable catalog winner must not resolve"),
            crate::ToolExecutionResolutionError::Unavailable {
                tool_name: "peers".to_string(),
                reason: ToolUnavailableReason::NoPeersConfigured,
            }
        );
    }

    #[tokio::test]
    async fn dynamic_tool_composite_fails_closed_on_duplicate_dispatch() {
        let first = Arc::new(MockDispatcher::new("first", &["shared"]));
        let second = Arc::new(MockDispatcher::new("second", &["shared"]));
        let composite = DynamicToolComposite::new(vec![first, second]);
        let args_raw = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "collision-1",
            name: "shared",
            args: &args_raw,
        };
        let resolution = crate::ToolExecutionResolutionContext::new(
            crate::ToolDeadlineChain::new(vec![crate::ToolDeadlineContributor::finite(
                crate::ToolDeadlineOwner::CoreToolDispatch,
                std::time::Duration::from_mins(10),
            )])
            .unwrap(),
        );

        assert_eq!(
            composite
                .resolve_execution_plan(call, &crate::ToolDispatchContext::default(), &resolution,)
                .expect_err("duplicate dynamic tool names must not resolve"),
            crate::ToolExecutionResolutionError::Unavailable {
                tool_name: "shared".to_string(),
                reason: ToolUnavailableReason::TemporarilyUnavailable,
            }
        );

        let err = composite
            .dispatch(call)
            .await
            .expect_err("duplicate dynamic tool names must fail closed");
        assert!(
            matches!(err, ToolError::Other(ref message) if message.contains("collision")),
            "expected collision error, got {err:?}"
        );
    }

    #[tokio::test]
    async fn gateway_typed_routing_owner_is_stable_regardless_of_insertion_order() {
        // The typed routing table must resolve each ToolName to a single
        // deterministic owning dispatcher, regardless of the order dispatchers
        // were added. `alpha` is owned by "base" and `beta` by "comms" in both
        // orderings; routing identity (the source that answers a dispatch) must
        // not change with insertion order.
        let base_first = {
            let base = Arc::new(MockDispatcher::new("base", &["alpha"]));
            let comms = Arc::new(MockDispatcher::new("comms", &["beta"]));
            ToolGatewayBuilder::new()
                .add_dispatcher(base)
                .add_dispatcher(comms)
                .build()
                .expect("gateway builds")
        };
        let comms_first = {
            let base = Arc::new(MockDispatcher::new("base", &["alpha"]));
            let comms = Arc::new(MockDispatcher::new("comms", &["beta"]));
            ToolGatewayBuilder::new()
                .add_dispatcher(comms)
                .add_dispatcher(base)
                .build()
                .expect("gateway builds")
        };

        // The typed routing table owns the decision: same owner in both
        // orderings (the resolved entry's dispatcher answers the call).
        for name in ["alpha", "beta"] {
            let owner_tools = |gateway: &ToolGateway| -> Vec<String> {
                match gateway.resolve_routing(name) {
                    Ok(GatewayRouting::Dispatch(_, entry)) => entry
                        .dispatcher
                        .tools()
                        .iter()
                        .map(|t| t.name.to_string())
                        .collect(),
                    _ => Vec::new(),
                }
            };
            let owner_a = owner_tools(&base_first);
            let owner_b = owner_tools(&comms_first);
            assert!(
                !owner_a.is_empty(),
                "`{name}` must resolve to a dispatchable owner"
            );
            assert_eq!(
                owner_a, owner_b,
                "routing owner for `{name}` must be stable across insertion order"
            );
        }

        // And dispatch routes through the typed map to the correct source.
        let alpha = dispatch_json(&comms_first, "alpha", json!({}))
            .await
            .expect("alpha dispatches");
        assert_eq!(alpha["source"], "base");
        let beta = dispatch_json(&base_first, "beta", json!({}))
            .await
            .expect("beta dispatches");
        assert_eq!(beta["source"], "comms");
    }

    #[test]
    fn gateway_typed_routing_table_rejects_duplicate_owner() {
        // Two dispatchers claiming the same name still fail at build: the typed
        // routing table cannot admit two owners for one ToolName.
        let base = Arc::new(MockDispatcher::new("base", &["dup"]));
        let comms = Arc::new(MockDispatcher::new("comms", &["dup"]));
        let result = ToolGatewayBuilder::new()
            .add_dispatcher(base)
            .add_dispatcher(comms)
            .build();
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("collision"));
    }

    #[tokio::test]
    async fn tool_gateway_dispatch_with_context_delegates_turn_context() {
        let dispatcher = Arc::new(ContextAwareDispatcher::new("inspect_context", true));
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(dispatcher)
            .build()
            .expect("gateway should build");
        let args_raw = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ctx-1",
            name: "inspect_context",
            args: &args_raw,
        };
        let context = crate::ToolDispatchContext::from_current_turn_input(
            &crate::ContentInput::Blocks(vec![crate::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc".into(),
            }]),
        );

        let outcome = gateway.dispatch_with_context(call, &context).await.unwrap();
        let payload: Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(payload["saw_context_image"], true);
    }

    #[tokio::test]
    async fn dynamic_tool_composite_dispatch_with_context_delegates_turn_context() {
        let dispatcher = Arc::new(ContextAwareDispatcher::new("inspect_context", false));
        let composite = DynamicToolComposite::new(vec![dispatcher]);
        let args_raw = serde_json::value::RawValue::from_string("{}".to_string()).unwrap();
        let call = ToolCallView {
            id: "ctx-1",
            name: "inspect_context",
            args: &args_raw,
        };
        let context = crate::ToolDispatchContext::from_current_turn_input(
            &crate::ContentInput::Blocks(vec![crate::ContentBlock::Image {
                media_type: "image/png".into(),
                data: "abc".into(),
            }]),
        );

        let outcome = composite
            .dispatch_with_context(call, &context)
            .await
            .unwrap();
        let payload: Value = serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(payload["saw_context_image"], true);
    }
    /// Declares a mutation class and can be toggled to surface its tool as
    /// currently unavailable, so declaration lookup can be tested independently
    /// of callability.
    struct DeclaringToggleDispatcher {
        tool: Arc<ToolDef>,
        class: crate::ToolMutationClass,
        callable: Arc<AtomicBool>,
    }

    impl DeclaringToggleDispatcher {
        fn new(
            tool_name: &str,
            class: crate::ToolMutationClass,
            callable: Arc<AtomicBool>,
        ) -> Self {
            Self {
                tool: Arc::new(ToolDef {
                    audience: Default::default(),
                    name: tool_name.into(),
                    description: format!("declaring tool: {tool_name}"),
                    input_schema: empty_object_schema(),
                    provenance: None,
                }),
                class,
                callable,
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for DeclaringToggleDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::from([Arc::clone(&self.tool)])
        }

        fn tool_catalog_capabilities(&self) -> crate::ToolCatalogCapabilities {
            crate::ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: false,
            }
        }

        fn tool_catalog(&self) -> Arc<[crate::ToolCatalogEntry]> {
            let entry = if self.callable.load(Ordering::SeqCst) {
                crate::ToolCatalogEntry::session_inline(Arc::clone(&self.tool), true)
            } else {
                crate::ToolCatalogEntry::session_inline_with_callability(
                    Arc::clone(&self.tool),
                    crate::ToolCallability::unavailable(
                        ToolUnavailableReason::NotCurrentlyCallable,
                    ),
                )
            };
            Arc::from([entry])
        }

        fn tool_mutation_class(&self, tool_name: &str) -> crate::ToolMutationClass {
            if self.tool.name == tool_name {
                self.class
            } else {
                crate::ToolMutationClass::Unknown
            }
        }

        async fn dispatch(
            &self,
            call: ToolCallView<'_>,
        ) -> Result<crate::ops::ToolDispatchOutcome, ToolError> {
            Ok(ToolResult::new(call.id.to_string(), "ok".to_string(), false).into())
        }
    }

    /// A declaration is a static property of the tool: it must not flip to
    /// `Unknown` (and therefore deny under read-only intent) just because the
    /// owning dispatcher currently reports the tool as unavailable.
    #[test]
    fn composites_forward_declarations_for_currently_unavailable_tools() {
        let callable = Arc::new(AtomicBool::new(true));
        let reader = Arc::new(DeclaringToggleDispatcher::new(
            "declared_read",
            crate::ToolMutationClass::ReadOnly,
            Arc::clone(&callable),
        )) as Arc<dyn AgentToolDispatcher>;
        let gateway = ToolGatewayBuilder::new()
            .add_dispatcher(Arc::clone(&reader))
            .build()
            .expect("gateway builds");
        let composite = DynamicToolComposite::new(vec![Arc::clone(&reader)]);

        assert_eq!(
            gateway.tool_mutation_class("declared_read"),
            crate::ToolMutationClass::ReadOnly
        );
        assert_eq!(
            composite.tool_mutation_class("declared_read"),
            crate::ToolMutationClass::ReadOnly
        );

        callable.store(false, Ordering::SeqCst);
        assert_eq!(
            gateway.tool_mutation_class("declared_read"),
            crate::ToolMutationClass::ReadOnly,
            "an unavailable tool keeps its declaration"
        );
        assert_eq!(
            composite.tool_mutation_class("declared_read"),
            crate::ToolMutationClass::ReadOnly,
            "an unavailable tool keeps its declaration"
        );

        assert_eq!(
            gateway.tool_mutation_class("never_registered"),
            crate::ToolMutationClass::Unknown
        );
        assert_eq!(
            composite.tool_mutation_class("never_registered"),
            crate::ToolMutationClass::Unknown
        );
    }

    /// Two dispatchers surfacing the same name have no single owner, so no
    /// declaration may be trusted.
    #[test]
    fn ambiguously_surfaced_names_have_no_declaration() {
        let callable = Arc::new(AtomicBool::new(true));
        let first = Arc::new(DeclaringToggleDispatcher::new(
            "shared_name",
            crate::ToolMutationClass::ReadOnly,
            Arc::clone(&callable),
        )) as Arc<dyn AgentToolDispatcher>;
        let second = Arc::new(DeclaringToggleDispatcher::new(
            "shared_name",
            crate::ToolMutationClass::ReadOnly,
            Arc::clone(&callable),
        )) as Arc<dyn AgentToolDispatcher>;
        let composite = DynamicToolComposite::new(vec![first, second]);
        assert_eq!(
            composite.tool_mutation_class("shared_name"),
            crate::ToolMutationClass::Unknown
        );
    }
}
