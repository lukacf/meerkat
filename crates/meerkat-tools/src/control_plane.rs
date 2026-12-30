use async_trait::async_trait;
use meerkat_core::error::ToolError;
use meerkat_core::ops::{SessionEffect, ToolDispatchOutcome};
use meerkat_core::session::{
    DeferredToolLoadAuthority, SessionToolVisibilityState, ToolVisibilityWitness,
};
use meerkat_core::types::{ToolCallView, ToolDef, ToolProvenance, ToolResult, ToolSourceKind};
use meerkat_core::{
    AgentToolDispatcher, ToolCatalogCapabilities, ToolCatalogDeferredEligibility, ToolCatalogEntry,
    ToolCatalogLoadRejectedReason, ToolCatalogLoadResolution, ToolCatalogMode, ToolPlaneClass,
    ToolScope, select_tool_catalog_mode, should_compose_tool_catalog_control_plane,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::schema::schema_for;

use meerkat_core::tool_catalog::{
    TOOL_CATALOG_LOAD_NAME as LOAD_TOOL_NAME, TOOL_CATALOG_SEARCH_NAME as SEARCH_TOOL_NAME,
};
const CONTROL_SOURCE_ID: &str = "control_plane";
static NEXT_CATALOG_CONTROL_AUTHORITY_ID: AtomicU64 = AtomicU64::new(1);

/// Typed refusal raised when the deferred tool-load control plane has no
/// [`ToolScope`] bound.
///
/// Without a bound scope there is no visibility authority to consult, so the
/// control plane refuses to act rather than fall back to default visibility and
/// admit loads under truth it does not actually own. The deferred-load path
/// fails closed on this marker (it emits no `RequestDeferredTools` effect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoToolScope;

/// Visibility facts resolved from a *bound* [`ToolScope`] (or, in tests, an
/// injected visibility-state override).
///
/// This is produced only when a scope authority is actually present; it replaces
/// the prior `unwrap_or_default()` fallbacks that let the control plane serve
/// default visibility as if it were authoritative.
struct ResolvedLoadVisibility {
    visibility_state: SessionToolVisibilityState,
    visible_tool_names: BTreeSet<meerkat_core::ToolName>,
}

#[derive(Default)]
pub struct CatalogControlVisibilityProvider {
    scope: RwLock<Option<ToolScope>>,
    #[cfg(test)]
    visibility_state_override: RwLock<Option<SessionToolVisibilityState>>,
    /// Test-only: how many more filter reads answer before the read starts
    /// failing as an unreadable scope does. `None` never fails.
    #[cfg(test)]
    filter_reads_before_failure: RwLock<Option<usize>>,
    /// Test-only: whether the read of the owner's deferred authority catalog
    /// fails, as the read of an owner that cannot be asked does.
    #[cfg(test)]
    authority_catalog_reads_fail: std::sync::atomic::AtomicBool,
}

impl CatalogControlVisibilityProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_scope(&self, scope: ToolScope) {
        let mut guard = self
            .scope
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(scope);
    }

    #[cfg(test)]
    fn set_visibility_state_for_test(&self, visibility_state: SessionToolVisibilityState) {
        let mut guard = self
            .visibility_state_override
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(visibility_state);
    }

    /// Test-only: let `successful_reads` filter reads answer, then fail every
    /// later one as an unreadable scope does.
    #[cfg(test)]
    fn fail_filter_reads_after_for_test(&self, successful_reads: usize) {
        let mut guard = self
            .filter_reads_before_failure
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(successful_reads);
    }

    /// Test-only: fail every later read of the owner's deferred authority
    /// catalog, as the read of an owner that cannot be asked does.
    #[cfg(test)]
    fn fail_authority_catalog_reads_for_test(&self) {
        self.authority_catalog_reads_fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Resolve the visibility facts the deferred-load path needs from a *bound*
    /// scope authority. Returns [`NoToolScope`] when no scope is present so the
    /// caller fails closed instead of serving default visibility.
    ///
    /// In tests, an injected `visibility_state_override` stands in for a bound
    /// scope (the override exists precisely to exercise control-plane behavior
    /// without a live scope), so its presence resolves successfully.
    fn resolve_load_visibility(&self) -> Result<ResolvedLoadVisibility, NoToolScope> {
        #[cfg(test)]
        if let Some(visibility_state) = self
            .visibility_state_override
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Ok(ResolvedLoadVisibility {
                visibility_state,
                visible_tool_names: BTreeSet::new(),
            });
        }

        let guard = self
            .scope
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let scope = guard.as_ref().ok_or(NoToolScope)?;
        // A bound scope whose visibility cannot be projected is treated as no
        // authoritative visibility (fail closed), never as default visibility.
        let visibility_state = scope.visibility_state().map_err(|_| NoToolScope)?;
        let visible_tool_names = scope.visible_tool_names().unwrap_or_default();
        Ok(ResolvedLoadVisibility {
            visibility_state,
            visible_tool_names,
        })
    }

    /// The deferred names the bound scope's owner backs now, each with the
    /// witness it holds: the names a deferred request can be made for, and
    /// from which source. `Ok(None)` is an owner that keeps no such catalog
    /// and backs every name. Fail-closed: an absent scope or a failed read
    /// yields [`NoToolScope`], so the caller makes no request of an owner it
    /// could not ask.
    ///
    /// In tests, an injected `visibility_state_override` stands in for a
    /// bound scope whose owner keeps no catalog.
    fn deferred_authority_catalog(
        &self,
    ) -> Result<Option<BTreeMap<meerkat_core::ToolName, ToolVisibilityWitness>>, NoToolScope> {
        #[cfg(test)]
        if self
            .visibility_state_override
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            return Ok(None);
        }
        #[cfg(test)]
        if self
            .authority_catalog_reads_fail
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(NoToolScope);
        }

        let guard = self
            .scope
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_ref()
            .ok_or(NoToolScope)?
            .deferred_authority_catalog()
            .map_err(|_| NoToolScope)
    }

    /// The bound scope's staged session filters, composed once for a caller
    /// that asks about several names. Fail-closed: an absent scope or a
    /// scope projection failure yields [`NoToolScope`], so the caller
    /// refuses instead of composing a local fallback filter. The control
    /// plane is never a fallback visibility authority.
    ///
    /// In tests, an injected `visibility_state_override` stands in for a bound
    /// scope, so the filter is composed from that injected state.
    fn staged_session_filters(&self) -> Result<meerkat_core::ComposedToolFilter, NoToolScope> {
        #[cfg(test)]
        {
            let mut remaining = self
                .filter_reads_before_failure
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(left) = remaining.as_mut() {
                if *left == 0 {
                    return Err(NoToolScope);
                }
                *left -= 1;
            }
        }
        #[cfg(test)]
        if let Some(visibility_state) = self
            .visibility_state_override
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Ok(ToolScope::compose(&[
                visibility_state.inherited_base_filter,
                visibility_state.staged_filter,
            ]));
        }
        let guard = self
            .scope
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let scope = guard.as_ref().ok_or(NoToolScope)?;
        scope.staged_session_filters().map_err(|_| NoToolScope)
    }
}

pub struct CatalogControlDispatcher {
    session_dispatcher: Arc<dyn AgentToolDispatcher>,
    visibility_provider: Arc<CatalogControlVisibilityProvider>,
    tools: Arc<[Arc<ToolDef>]>,
    /// This instance's ephemeral execution owner identity: it binds the
    /// session dispatcher and visibility provider it retains, so a plan
    /// resolved by another instance never dispatches here.
    execution_authority_id: u64,
}

impl CatalogControlDispatcher {
    pub fn mode_for(session_dispatcher: &dyn AgentToolDispatcher) -> ToolCatalogMode {
        select_tool_catalog_mode(session_dispatcher)
    }

    pub fn should_enable_for(session_dispatcher: &dyn AgentToolDispatcher) -> bool {
        matches!(
            Self::mode_for(session_dispatcher),
            ToolCatalogMode::Deferred
        )
    }

    pub fn should_compose_for(session_dispatcher: &dyn AgentToolDispatcher) -> bool {
        if session_dispatcher.tool_catalog_capabilities().exact_catalog {
            let catalog = session_dispatcher.tool_catalog();
            if catalog.iter().any(|entry| {
                entry.plane == ToolPlaneClass::Control
                    && (entry.tool.name == SEARCH_TOOL_NAME || entry.tool.name == LOAD_TOOL_NAME)
            }) {
                return false;
            }
        }
        should_compose_tool_catalog_control_plane(session_dispatcher)
    }

    pub fn new(
        session_dispatcher: Arc<dyn AgentToolDispatcher>,
        visibility_provider: Arc<CatalogControlVisibilityProvider>,
    ) -> Self {
        Self {
            session_dispatcher,
            visibility_provider,
            tools: vec![Arc::new(search_tool_def()), Arc::new(load_tool_def())].into(),
            execution_authority_id: NEXT_CATALOG_CONTROL_AUTHORITY_ID
                .fetch_add(1, Ordering::Relaxed),
        }
    }

    fn execution_authority_key(&self) -> String {
        format!("tool-catalog-control:{}", self.execution_authority_id)
    }

    fn catalog_operation(tool_name: &str) -> Option<meerkat_core::CatalogOperation> {
        match tool_name {
            SEARCH_TOOL_NAME => Some(meerkat_core::CatalogOperation::Search),
            LOAD_TOOL_NAME => Some(meerkat_core::CatalogOperation::Load),
            _ => None,
        }
    }

    /// The plan was resolved by this instance for exactly this catalog
    /// operation, and its binding is still current.
    fn owner_witness_matches(
        &self,
        call: ToolCallView<'_>,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> bool {
        let Some(operation) = Self::catalog_operation(call.name) else {
            return false;
        };
        let Ok(live) = self.execution_binding_fingerprint(call.name) else {
            return false;
        };
        plan.owner_witness(&self.execution_authority_key())
            .is_some_and(|witness| {
                witness.owner_key() == call.name
                    && witness.binding_fingerprint() == &live
                    && witness.operation_target()
                        == Some(&meerkat_core::ToolOperationTarget::CatalogControl { operation })
            })
    }

    fn exact_session_catalog(&self) -> Option<Arc<[ToolCatalogEntry]>> {
        if !self
            .session_dispatcher
            .tool_catalog_capabilities()
            .exact_catalog
        {
            return None;
        }
        Some(
            self.session_dispatcher
                .tool_catalog()
                .iter()
                .filter(|entry| entry.tool.audience.allows_model())
                .cloned()
                .collect::<Vec<_>>()
                .into(),
        )
    }

    fn request_witness_matches_entry(
        witness: Option<&ToolVisibilityWitness>,
        provenance: &ToolProvenance,
        tool: &ToolDef,
    ) -> bool {
        let Some(witness) = witness else {
            return false;
        };
        let Some(witness_provenance) = witness.last_seen_provenance.as_ref() else {
            return false;
        };
        witness_provenance == provenance && Some(witness_provenance) == tool.provenance.as_ref()
    }

    fn deferred_authority_for_entry(
        provenance: &ToolProvenance,
        tool: &ToolDef,
    ) -> Option<ToolVisibilityWitness> {
        let tool_provenance = tool.provenance.as_ref()?;
        if tool_provenance != provenance {
            return None;
        }
        Some(ToolVisibilityWitness {
            last_seen_provenance: Some(tool_provenance.clone()),
        })
    }

    /// Whether the session holds a load of `name`, applied at a boundary or
    /// still staged, that was witnessed with another source than
    /// `provenance` names. The comparison is the one tool visibility makes:
    /// the source's kind and id, not the artifact. A load whose witness
    /// names no source binds the name to none.
    fn held_by_another_source(
        visibility_state: &SessionToolVisibilityState,
        name: &str,
        provenance: &ToolProvenance,
    ) -> bool {
        let held = visibility_state
            .active_requested_deferred_names
            .contains(name)
            || visibility_state
                .staged_requested_deferred_names
                .contains(name);
        held && visibility_state
            .requested_witnesses
            .get(name)
            .and_then(|witness| witness.last_seen_provenance.as_ref())
            .is_some_and(|held_from| !held_from.same_source(provenance))
    }

    /// Whether the scope's owner backs a deferred request for `name` from
    /// the source `provenance` names. `backed` is the owner's deferred tool
    /// authority catalog; an owner that keeps none (`None`) backs every
    /// name. The comparison is the one the owner makes: the source's kind
    /// and id, not the artifact.
    fn backed_by_the_owner(
        backed: Option<&BTreeMap<meerkat_core::ToolName, ToolVisibilityWitness>>,
        name: &str,
        provenance: &ToolProvenance,
    ) -> bool {
        let Some(backed) = backed else {
            return true;
        };
        backed
            .get(name)
            .and_then(|witness| witness.last_seen_provenance.as_ref())
            .is_some_and(|backed_from| backed_from.same_source(provenance))
    }

    fn search_results(&self, args: SearchArgs) -> SearchResponse {
        let Some(catalog) = self.exact_session_catalog() else {
            return SearchResponse {
                catalog_exact: false,
                total_matches: 0,
                results: Vec::new(),
                pending_sources: Vec::new(),
                empty_result_status: None,
            };
        };

        let limit = args.limit.unwrap_or(10).clamp(1, 50);
        let words = SearchWords::of(args.query.as_deref().unwrap_or_default());
        let pending_sources = self.session_dispatcher.pending_catalog_sources();

        // Fail closed: without a readable scope there is no telling which
        // entries the session's filters allow, so the answer names none of
        // them. Both reads below are made before the query is held against
        // any entry, so the answer says so at the result level, the same
        // for every query.
        let scope_unreadable = || SearchResponse {
            catalog_exact: true,
            total_matches: 0,
            results: Vec::new(),
            pending_sources: pending_sources.iter().cloned().collect(),
            empty_result_status: Some(SearchVisibilityStatus::TemporarilyUnavailable),
        };
        let Ok(ResolvedLoadVisibility {
            visible_tool_names, ..
        }) = self.visibility_provider.resolve_load_visibility()
        else {
            return scope_unreadable();
        };
        // The session's filters, composed once for the whole search.
        let Ok(session_filters) = self.visibility_provider.staged_session_filters() else {
            return scope_unreadable();
        };

        let mut results = catalog
            .iter()
            .filter(|entry| entry.plane == ToolPlaneClass::Session)
            .filter(|entry| {
                matches!(
                    entry.deferred_eligibility,
                    ToolCatalogDeferredEligibility::DeferredEligible { .. }
                )
            })
            .filter_map(|entry| words.rank(entry).map(|rank| (rank, entry)))
            .filter_map(|(rank, entry)| {
                let currently_loaded = visible_tool_names.contains(entry.tool.name.as_str());
                let visibility_status = if currently_loaded {
                    SearchVisibilityStatus::Loaded
                } else if !session_filters.allows(&entry.tool.name) {
                    // The session's filters do not allow the tool: the model
                    // is not shown its name or its description. No row, and
                    // so no total and no limit slot that counts it. Its load
                    // and its call stay refused as they were.
                    return None;
                } else if entry.currently_callable() {
                    SearchVisibilityStatus::Deferred
                } else {
                    SearchVisibilityStatus::TemporarilyUnavailable
                };

                Some((
                    rank,
                    SearchResultItem {
                        name: entry.tool.name.clone().into(),
                        description: entry.tool.description.clone(),
                        currently_callable: currently_loaded,
                        visibility_status,
                    },
                ))
            })
            .collect::<Vec<_>>();
        // The fullest matches first. The sort is stable, so rows that hold
        // the query alike keep catalog order, and a query of one word (every
        // row holds it alike) is answered in catalog order.
        results.sort_by(|(left, _), (right, _)| right.cmp(left));

        let empty_result_status = if results.is_empty() && !pending_sources.is_empty() {
            Some(SearchVisibilityStatus::PendingSource)
        } else {
            None
        };

        SearchResponse {
            catalog_exact: true,
            total_matches: results.len(),
            results: results
                .into_iter()
                .take(limit)
                .map(|(_, item)| item)
                .collect(),
            pending_sources: pending_sources.iter().cloned().collect(),
            empty_result_status,
        }
    }

    fn load_response(&self, args: LoadArgs) -> (LoadResponse, Option<SessionEffect>) {
        let Some(catalog) = self.exact_session_catalog() else {
            let resolutions = args
                .names
                .into_iter()
                .map(|name| ToolCatalogLoadResolution {
                    name,
                    accepted: false,
                    accepted_noop: false,
                    rejected_reason: Some(ToolCatalogLoadRejectedReason::UnknownKey),
                })
                .collect();
            return (
                LoadResponse {
                    catalog_exact: false,
                    accepted_names: Vec::new(),
                    noop_names: Vec::new(),
                    resolutions,
                },
                None,
            );
        };

        // Fail closed: a deferred load requires a bound `ToolScope` to consult.
        // Without one there is no visibility authority, so we refuse every name
        // and emit no `RequestDeferredTools` effect rather than accepting loads
        // under default visibility.
        let Ok(ResolvedLoadVisibility {
            visibility_state,
            visible_tool_names,
        }) = self.visibility_provider.resolve_load_visibility()
        else {
            let resolutions = args
                .names
                .into_iter()
                .map(|name| ToolCatalogLoadResolution {
                    name,
                    accepted: false,
                    accepted_noop: false,
                    rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
                })
                .collect();
            return (
                LoadResponse {
                    catalog_exact: true,
                    accepted_names: Vec::new(),
                    noop_names: Vec::new(),
                    resolutions,
                },
                None,
            );
        };
        let mut accepted_authorities = BTreeMap::new();
        let mut noop_names = BTreeSet::new();
        let mut resolutions = Vec::new();
        // The session's filters, composed at most once for the whole load:
        // when the first name needs them, and not at all when no name does
        // (a load of names that are unknown, inline or already asked for
        // reads nothing). What that one read answered, an unreadable scope
        // included, is what every name of this load is held against.
        let mut session_filters: Option<Result<meerkat_core::ComposedToolFilter, NoToolScope>> =
            None;
        // The deferred names the scope's owner backs, read at most once for
        // the whole load, when the first name is about to be accepted.
        let mut backed_names: Option<
            Result<Option<BTreeMap<meerkat_core::ToolName, ToolVisibilityWitness>>, NoToolScope>,
        > = None;

        for name in args.names {
            let Some(entry) = catalog
                .iter()
                .find(|entry| entry.plane == ToolPlaneClass::Session && entry.tool.name == name)
            else {
                resolutions.push(ToolCatalogLoadResolution {
                    name,
                    accepted: false,
                    accepted_noop: false,
                    rejected_reason: Some(ToolCatalogLoadRejectedReason::UnknownKey),
                });
                continue;
            };

            match &entry.deferred_eligibility {
                ToolCatalogDeferredEligibility::InlineOnly => {
                    resolutions.push(ToolCatalogLoadResolution {
                        name,
                        accepted: false,
                        accepted_noop: false,
                        rejected_reason: Some(ToolCatalogLoadRejectedReason::NotDeferredEligible),
                    });
                }
                ToolCatalogDeferredEligibility::DeferredEligible { provenance } => {
                    let Some(authority) =
                        Self::deferred_authority_for_entry(provenance, &entry.tool)
                    else {
                        resolutions.push(ToolCatalogLoadResolution {
                            name,
                            accepted: false,
                            accepted_noop: false,
                            rejected_reason: Some(
                                ToolCatalogLoadRejectedReason::TemporarilyUnavailable,
                            ),
                        });
                        continue;
                    };
                    let staged_or_accepted = visibility_state
                        .staged_requested_deferred_names
                        .contains(name.as_str())
                        || accepted_authorities.contains_key(&name);
                    let already_requested = staged_or_accepted
                        && (Self::request_witness_matches_entry(
                            visibility_state.requested_witnesses.get(name.as_str()),
                            provenance,
                            &entry.tool,
                        ) || Self::request_witness_matches_entry(
                            accepted_authorities.get(&name),
                            provenance,
                            &entry.tool,
                        ));
                    let already_visible = visible_tool_names.contains(name.as_str());
                    if already_requested || already_visible {
                        noop_names.insert(name.clone());
                        resolutions.push(ToolCatalogLoadResolution {
                            name,
                            accepted: true,
                            accepted_noop: true,
                            rejected_reason: None,
                        });
                        continue;
                    }
                    let allowed = session_filters
                        .get_or_insert_with(|| self.visibility_provider.staged_session_filters())
                        .as_ref()
                        .map(|filters| filters.allows(&name));
                    match allowed {
                        Ok(true) => {}
                        Ok(false) => {
                            resolutions.push(ToolCatalogLoadResolution {
                                name,
                                accepted: false,
                                accepted_noop: false,
                                rejected_reason: Some(ToolCatalogLoadRejectedReason::NotFilterable),
                            });
                            continue;
                        }
                        // The scope authority could not project filter truth:
                        // fail closed, never compose a local fallback filter.
                        Err(_) => {
                            resolutions.push(ToolCatalogLoadResolution {
                                name,
                                accepted: false,
                                accepted_noop: false,
                                rejected_reason: Some(
                                    ToolCatalogLoadRejectedReason::TemporarilyUnavailable,
                                ),
                            });
                            continue;
                        }
                    }
                    if !entry.currently_callable() {
                        resolutions.push(ToolCatalogLoadResolution {
                            name,
                            accepted: false,
                            accepted_noop: false,
                            rejected_reason: Some(
                                ToolCatalogLoadRejectedReason::TemporarilyUnavailable,
                            ),
                        });
                        continue;
                    }
                    // A name the session holds a load of stays bound to the
                    // source that load was witnessed with, and the generated
                    // authority refuses a request for it from another source.
                    // The name is refused here with its own reason, so that
                    // the authority is not asked for a change it refuses and
                    // the run goes on. The other names of this load are
                    // still judged.
                    if Self::held_by_another_source(&visibility_state, name.as_str(), provenance) {
                        resolutions.push(ToolCatalogLoadResolution {
                            name,
                            accepted: false,
                            accepted_noop: false,
                            rejected_reason: Some(
                                ToolCatalogLoadRejectedReason::HeldByAnotherSource,
                            ),
                        });
                        continue;
                    }
                    // The scope's owner backs the deferred names the last
                    // model-call boundary mounted, each from the source it
                    // mounted then, and refuses a request for any other. The
                    // catalog read here is the dispatcher's as it stands, so
                    // a name a source brought since that boundary, or took
                    // over while no load holds it, is not backed yet. The
                    // name is put off: the next boundary backs it, and one
                    // precedes the model's next call. An owner that cannot
                    // be asked is not asked for a request either.
                    let backed = backed_names
                        .get_or_insert_with(|| {
                            self.visibility_provider.deferred_authority_catalog()
                        })
                        .as_ref()
                        .is_ok_and(|backed| {
                            Self::backed_by_the_owner(backed.as_ref(), name.as_str(), provenance)
                        });
                    if !backed {
                        resolutions.push(ToolCatalogLoadResolution {
                            name,
                            accepted: false,
                            accepted_noop: false,
                            rejected_reason: Some(
                                ToolCatalogLoadRejectedReason::TemporarilyUnavailable,
                            ),
                        });
                        continue;
                    }

                    accepted_authorities.insert(name.clone(), authority);
                    resolutions.push(ToolCatalogLoadResolution {
                        name,
                        accepted: true,
                        accepted_noop: false,
                        rejected_reason: None,
                    });
                }
            }
        }

        let accepted_names_vec = accepted_authorities.keys().cloned().collect::<Vec<_>>();
        let accepted_authorities = accepted_authorities
            .into_iter()
            .map(|(name, witness)| DeferredToolLoadAuthority::new(name, witness))
            .collect::<Vec<_>>();
        let effect =
            (!accepted_authorities.is_empty()).then_some(SessionEffect::RequestDeferredTools {
                authorities: accepted_authorities,
            });

        (
            LoadResponse {
                catalog_exact: true,
                accepted_names: accepted_names_vec,
                noop_names: noop_names.into_iter().collect(),
                resolutions,
            },
            effect,
        )
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for CatalogControlDispatcher {
    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        Arc::clone(&self.tools)
    }

    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        match tool_name {
            // Loading changes session visibility only, not the underlying tool's
            // execution authority or any external state.
            SEARCH_TOOL_NAME | LOAD_TOOL_NAME => meerkat_core::ToolMutationClass::ReadOnly,
            _ => meerkat_core::ToolMutationClass::Unknown,
        }
    }

    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.tools
            .iter()
            .map(|tool| ToolCatalogEntry::control_inline(Arc::clone(tool), true))
            .collect::<Vec<_>>()
            .into()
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
                .with_live_authority(self.execution_authority_id as usize, 0),
        )
    }

    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        _dispatch_context: &meerkat_core::ToolDispatchContext,
        resolution_context: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        let catalog = self.tool_catalog();
        let entry = catalog
            .iter()
            .find(|entry| entry.tool.name == call.name)
            .ok_or_else(|| meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            })?;
        if let Some(reason) = entry.callability.unavailable_reason() {
            return Err(meerkat_core::ToolExecutionResolutionError::Unavailable {
                tool_name: call.name.to_string(),
                reason,
            });
        }
        let operation = Self::catalog_operation(call.name).ok_or_else(|| {
            meerkat_core::ToolExecutionResolutionError::NotFound {
                tool_name: call.name.to_string(),
            }
        })?;
        // The typed catalog fact, produced and revalidated at dispatch only
        // by this owner: the operation policy owner classifies catalog reads
        // from it, never from a name.
        let witness = meerkat_core::ToolExecutionOwnerWitness::new(
            self.execution_authority_key(),
            call.name,
            self.execution_binding_fingerprint(call.name)?,
        )?
        .with_operation_target(meerkat_core::ToolOperationTarget::CatalogControl { operation });
        entry
            .execution
            .resolve_default(resolution_context.deadlines().clone())?
            .with_owner_witness(witness)
    }

    /// A resolved plan runs only when this instance resolved it for exactly
    /// this catalog operation; the inherited Fast lowering validates no
    /// leaf owner.
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        if !self.owner_witness_matches(call, plan) {
            return Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
            ));
        }
        match plan.mode() {
            meerkat_core::ToolExecutionMode::Fast => {
                self.dispatch_with_context(call, context).await
            }
            meerkat_core::ToolExecutionMode::Streaming
            | meerkat_core::ToolExecutionMode::Detached => Err(ToolError::unavailable(
                call.name,
                meerkat_core::ToolUnavailableReason::ExecutionModeOwnerUnavailable,
            )),
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        match call.name {
            SEARCH_TOOL_NAME => {
                let args =
                    call.parse_args::<SearchArgs>()
                        .map_err(|err| ToolError::InvalidArguments {
                            name: call.name.into(),
                            reason: err.to_string(),
                        })?;
                // Serialization failure propagates as a typed ToolError; a
                // structured success must never collapse into an empty
                // successful result.
                let content = serde_json::to_string(&self.search_results(args)).map_err(|err| {
                    ToolError::ExecutionFailed {
                        message: format!("failed to serialize tool_catalog_search result: {err}"),
                    }
                })?;
                let result = ToolResult::new(call.id.to_string(), content, false);
                Ok(ToolDispatchOutcome::sync_result(result))
            }
            LOAD_TOOL_NAME => {
                let args =
                    call.parse_args::<LoadArgs>()
                        .map_err(|err| ToolError::InvalidArguments {
                            name: call.name.into(),
                            reason: err.to_string(),
                        })?;
                let (response, effect) = self.load_response(args);
                // Serialization failure propagates as a typed ToolError; a
                // structured success must never collapse into an empty
                // successful result.
                let content =
                    serde_json::to_string(&response).map_err(|err| ToolError::ExecutionFailed {
                        message: format!("failed to serialize tool_catalog_load result: {err}"),
                    })?;
                let mut outcome = ToolDispatchOutcome::sync_result(ToolResult::new(
                    call.id.to_string(),
                    content,
                    false,
                ));
                if let Some(effect) = effect {
                    outcome.session_effects.push(effect);
                }
                Ok(outcome)
            }
            _ => Err(ToolError::NotFound {
                name: call.name.into(),
            }),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SearchArgs {
    /// Words to look for in tool names and descriptions, separated by spaces
    /// and read without regard to case. A tool that holds any of the words
    /// is found; a tool that holds the whole query as one phrase is listed
    /// first, then the tools that hold more of its words. Omit it to list
    /// every deferred tool.
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    #[schemars(range(min = 1, max = 50))]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LoadArgs {
    #[schemars(length(min = 1))]
    names: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SearchResponse {
    catalog_exact: bool,
    total_matches: usize,
    results: Vec<SearchResultItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    empty_result_status: Option<SearchVisibilityStatus>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SearchResultItem {
    name: String,
    description: String,
    currently_callable: bool,
    visibility_status: SearchVisibilityStatus,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SearchVisibilityStatus {
    Loaded,
    Deferred,
    PendingSource,
    TemporarilyUnavailable,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct LoadResponse {
    catalog_exact: bool,
    accepted_names: Vec<String>,
    noop_names: Vec<String>,
    resolutions: Vec<ToolCatalogLoadResolution>,
}

/// A search query read as words: split at whitespace, lowercased, each word
/// kept once in the order it first occurs.
struct SearchWords {
    words: Vec<String>,
    /// The query's words as it wrote them, repeats included, joined by
    /// single spaces: what an entry holds when it holds the whole query as
    /// one phrase.
    phrase: String,
}

impl SearchWords {
    fn of(query: &str) -> Self {
        let lowered = query.to_lowercase();
        let mut words: Vec<String> = Vec::new();
        let mut phrase = String::with_capacity(lowered.len());
        for word in lowered.split_whitespace() {
            if !phrase.is_empty() {
                phrase.push(' ');
            }
            phrase.push_str(word);
            if !words.iter().any(|held| held == word) {
                words.push(word.to_string());
            }
        }
        Self { words, phrase }
    }

    /// How fully `entry` holds the query, or `None` when its name and its
    /// description hold none of the query's words. A query without a word
    /// is held by every entry alike.
    fn rank(&self, entry: &ToolCatalogEntry) -> Option<SearchRank> {
        if self.words.is_empty() {
            return Some(SearchRank {
                whole_phrase: false,
                words_held: 0,
            });
        }
        let haystack = format!(
            "{} {}",
            entry.tool.name.to_lowercase(),
            entry.tool.description.to_lowercase()
        );
        let words_held = self
            .words
            .iter()
            .filter(|word| haystack.contains(word.as_str()))
            .count();
        (words_held > 0).then(|| SearchRank {
            whole_phrase: haystack.contains(&self.phrase),
            words_held,
        })
    }
}

/// How fully one catalog entry holds a search query. The derived order
/// compares the members as declared: an entry that holds the whole query as
/// one phrase ranks above an entry that does not, and of two entries alike
/// in that, the one that holds more of the query's words ranks higher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SearchRank {
    whole_phrase: bool,
    words_held: usize,
}

fn control_provenance() -> Option<ToolProvenance> {
    Some(ToolProvenance {
        kind: ToolSourceKind::Builtin,
        source_id: CONTROL_SOURCE_ID.into(),
        artifact: None,
    })
}

fn search_tool_def() -> ToolDef {
    ToolDef {
        audience: Default::default(),
        name: SEARCH_TOOL_NAME.into(),
        description:
            "Search the deferred session tool catalog by words in a tool's name or description. A query of several words finds the tools that hold any of them and lists the fullest matches first. Returns deferred-eligible session tools without loading them."
                .to_string(),
        input_schema: schema_for::<SearchArgs>(),
        provenance: control_provenance(),
    }
}

fn load_tool_def() -> ToolDef {
    ToolDef {
        audience: Default::default(),
        name: LOAD_TOOL_NAME.into(),
        description:
            "Load one or more deferred session tools by canonical tool name so they become part of the staged session tool surface on the next boundary."
                .to_string(),
        input_schema: schema_for::<LoadArgs>(),
        provenance: control_provenance(),
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;
    use meerkat_core::ToolFilter;
    use meerkat_core::types::ToolProvenance;
    use serde_json::json;
    use serde_json::value::RawValue;
    use std::collections::{BTreeMap, HashSet};

    struct ExactCatalogDispatcher {
        tools: Arc<[Arc<ToolDef>]>,
        catalog: Arc<[ToolCatalogEntry]>,
        pending_sources: Arc<[String]>,
        may_require_control_plane: bool,
    }

    struct HybridSessionDispatcher {
        catalog: Arc<[ToolCatalogEntry]>,
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for ExactCatalogDispatcher {
        fn tools(&self) -> Arc<[Arc<ToolDef>]> {
            Arc::clone(&self.tools)
        }

        fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
            ToolCatalogCapabilities {
                exact_catalog: true,
                may_require_catalog_control_plane: self.may_require_control_plane,
            }
        }

        fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
            Arc::clone(&self.catalog)
        }

        fn pending_catalog_sources(&self) -> Arc<[String]> {
            Arc::clone(&self.pending_sources)
        }

        async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
            Err(ToolError::NotFound {
                name: call.name.into(),
            })
        }
    }

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl AgentToolDispatcher for HybridSessionDispatcher {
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
            _dispatch_context: &meerkat_core::ToolDispatchContext,
            resolution_context: &meerkat_core::ToolExecutionResolutionContext,
        ) -> Result<
            meerkat_core::ResolvedToolExecutionPlan,
            meerkat_core::ToolExecutionResolutionError,
        > {
            let args: serde_json::Value =
                serde_json::from_str(call.args.get()).map_err(|error| {
                    meerkat_core::ToolExecutionResolutionError::InvalidArguments {
                        tool_name: call.name.to_string(),
                        reason: error.to_string(),
                    }
                })?;
            let mode = if args["detached"] == true {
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
            Err(ToolError::not_found(call.name))
        }
    }

    fn callback_provenance(source_id: &str) -> ToolProvenance {
        ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: source_id.into(),
            artifact: None,
        }
    }

    fn hybrid_session_dispatcher() -> Arc<dyn AgentToolDispatcher> {
        let detached = meerkat_core::DetachedToolExecutionPolicy::new(
            meerkat_core::RunnerIdentity::new("test.catalog-session", "v1")
                .expect("runner declaration"),
            meerkat_core::RestartClass::NonResumable,
            meerkat_core::IdempotencyScope::ToolCall,
            std::time::Duration::from_secs(10),
        )
        .expect("detached policy");
        let contract = meerkat_core::ToolExecutionContract::new(
            BTreeSet::from([
                meerkat_core::ToolExecutionMode::Fast,
                meerkat_core::ToolExecutionMode::Detached,
            ]),
            meerkat_core::ToolExecutionMode::Fast,
            None,
            Some(detached),
        )
        .expect("hybrid execution contract");
        Arc::new(HybridSessionDispatcher {
            catalog: vec![
                ToolCatalogEntry::session_inline(
                    session_tool("hybrid_session_tool", "Hybrid session tool"),
                    true,
                )
                .with_execution_contract(contract),
            ]
            .into(),
        })
    }

    #[test]
    fn control_dispatcher_resolves_only_control_owned_names() {
        let control = CatalogControlDispatcher::new(
            hybrid_session_dispatcher(),
            Arc::new(CatalogControlVisibilityProvider::new()),
        );
        let resolution = meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("deadline chain"),
        );
        let raw = RawValue::from_string(r#"{"detached":true}"#.to_string())
            .expect("raw control arguments");

        let control_plan = control
            .resolve_execution_plan(
                ToolCallView {
                    id: "control-plan",
                    name: LOAD_TOOL_NAME,
                    args: raw.as_ref(),
                },
                &meerkat_core::ToolDispatchContext::default(),
                &resolution,
            )
            .expect("control-owned name should resolve locally");
        assert_eq!(
            control_plan.mode(),
            meerkat_core::ToolExecutionMode::Fast,
            "control arguments must not be interpreted by the hybrid session resolver"
        );
        // The plan carries this owner's typed catalog target, the only
        // classification an operation policy owner may use.
        let targets: Vec<_> = control_plan
            .owner_witnesses()
            .iter()
            .filter_map(|witness| witness.operation_target())
            .collect();
        assert_eq!(
            targets,
            vec![&meerkat_core::ToolOperationTarget::CatalogControl {
                operation: meerkat_core::CatalogOperation::Load,
            }]
        );
        let search_plan = control
            .resolve_execution_plan(
                ToolCallView {
                    id: "control-search-plan",
                    name: SEARCH_TOOL_NAME,
                    args: raw.as_ref(),
                },
                &meerkat_core::ToolDispatchContext::default(),
                &resolution,
            )
            .expect("control-owned search should resolve locally");
        let search_targets: Vec<_> = search_plan
            .owner_witnesses()
            .iter()
            .filter_map(|witness| witness.operation_target())
            .collect();
        assert_eq!(
            search_targets,
            vec![&meerkat_core::ToolOperationTarget::CatalogControl {
                operation: meerkat_core::CatalogOperation::Search,
            }],
            "a search is never tagged as a load"
        );

        let session_error = control
            .resolve_execution_plan(
                ToolCallView {
                    id: "session-plan",
                    name: "hybrid_session_tool",
                    args: raw.as_ref(),
                },
                &meerkat_core::ToolDispatchContext::default(),
                &resolution,
            )
            .expect_err("the control dispatcher does not dispatch session-owned names");
        assert!(matches!(
            session_error,
            meerkat_core::ToolExecutionResolutionError::NotFound { .. }
        ));
    }

    #[tokio::test]
    async fn catalog_plans_dispatch_only_through_their_resolving_instance_and_operation() {
        let deferred = session_tool("deferred_tool", "Deferred tool");
        let tools: Arc<[Arc<ToolDef>]> = vec![Arc::clone(&deferred)].into();
        let session: Arc<dyn AgentToolDispatcher> = Arc::new(ExactCatalogDispatcher {
            tools: Arc::clone(&tools),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(
            Arc::clone(&tools),
            tools.iter().map(|tool| tool.name.clone()).collect(),
        ));
        let control = Arc::new(CatalogControlDispatcher::new(
            Arc::clone(&session),
            Arc::clone(&visibility_provider),
        ));
        // An equal second instance over the same composition.
        let other = CatalogControlDispatcher::new(Arc::clone(&session), visibility_provider);
        // The factory's composition: session tools, then the control plane.
        let root: Arc<dyn AgentToolDispatcher> =
            Arc::new(meerkat_core::DynamicToolComposite::new(vec![
                Arc::clone(&session),
                control.clone() as Arc<dyn AgentToolDispatcher>,
            ]));
        let context = meerkat_core::ToolDispatchContext::default();
        let resolution = meerkat_core::ToolExecutionResolutionContext::new(
            meerkat_core::ToolDeadlineChain::new(vec![
                meerkat_core::ToolDeadlineContributor::finite(
                    meerkat_core::ToolDeadlineOwner::CoreToolDispatch,
                    std::time::Duration::from_mins(10),
                ),
            ])
            .expect("deadline chain"),
        );
        let search = search_call(SEARCH_TOOL_NAME, json!({"query": "deferred"}));
        let load = search_call(LOAD_TOOL_NAME, json!({"names": ["deferred_tool"]}));
        let resolve = |call| {
            meerkat_core::resolve_tool_execution_plan_fenced(&root, call, &context, &resolution)
                .expect("root plan")
        };
        let catalog_targets = |plan: &meerkat_core::ResolvedToolExecutionPlan| {
            plan.owner_witnesses()
                .iter()
                .filter_map(|witness| witness.operation_target().cloned())
                .collect::<Vec<_>>()
        };

        // Genuine search and load, routed through the gateway and the root
        // fence, carry exactly their own operation and execute.
        let search_plan = resolve(search);
        assert_eq!(
            catalog_targets(&search_plan),
            vec![meerkat_core::ToolOperationTarget::CatalogControl {
                operation: meerkat_core::CatalogOperation::Search,
            }]
        );
        let found = meerkat_core::dispatch_tool_execution_plan_fenced(
            &root,
            search,
            &context,
            &search_plan,
        )
        .await
        .expect("genuine search");
        assert!(found.session_effects.is_empty());
        let load_plan = resolve(load);
        assert_eq!(
            catalog_targets(&load_plan),
            vec![meerkat_core::ToolOperationTarget::CatalogControl {
                operation: meerkat_core::CatalogOperation::Load,
            }]
        );
        let loaded =
            meerkat_core::dispatch_tool_execution_plan_fenced(&root, load, &context, &load_plan)
                .await
                .expect("genuine load");
        assert!(matches!(
            loaded.session_effects.as_slice(),
            [SessionEffect::RequestDeferredTools { .. }]
        ));

        let owner_changed =
            |result: Result<ToolDispatchOutcome, ToolError>, name: &str, label: &str| {
                assert_eq!(
                    result.expect_err(label),
                    ToolError::unavailable(
                        name,
                        meerkat_core::ToolUnavailableReason::ExecutionOwnerChanged,
                    ),
                    "{label}"
                );
            };
        // A plan resolved by another instance never dispatches here.
        owner_changed(
            other
                .dispatch_resolved_with_context(load, &context, &load_plan)
                .await,
            LOAD_TOOL_NAME,
            "load plan on a second instance",
        );
        // A search plan cannot run as a load (no load effect), nor the
        // reverse.
        owner_changed(
            control
                .dispatch_resolved_with_context(load, &context, &search_plan)
                .await,
            LOAD_TOOL_NAME,
            "load call with a search plan",
        );
        owner_changed(
            control
                .dispatch_resolved_with_context(search, &context, &load_plan)
                .await,
            SEARCH_TOOL_NAME,
            "search call with a load plan",
        );
        // A plan without this owner's witness is refused.
        let bare = ToolCatalogEntry::control_inline(Arc::new(load_tool_def()), true)
            .execution
            .resolve_default(resolution.deadlines().clone())
            .expect("bare plan");
        owner_changed(
            control
                .dispatch_resolved_with_context(load, &context, &bare)
                .await,
            LOAD_TOOL_NAME,
            "load without a witness",
        );
    }

    fn session_tool(name: &str, description: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: description.to_string(),
            input_schema: json!({ "type": "object" }),
            provenance: Some(ToolProvenance {
                kind: ToolSourceKind::Callback,
                source_id: "test".into(),
                artifact: None,
            }),
        })
    }

    fn session_tool_without_provenance(name: &str, description: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: description.to_string(),
            input_schema: json!({ "type": "object" }),
            provenance: None,
        })
    }

    fn search_call(name: &'static str, args: serde_json::Value) -> ToolCallView<'static> {
        let raw = RawValue::from_string(args.to_string()).unwrap();
        let raw = Box::leak(raw);
        ToolCallView {
            id: "toolu_search",
            name,
            args: raw,
        }
    }

    fn generated_visibility_scope(
        tools: Arc<[Arc<ToolDef>]>,
        deferred_tool_names: HashSet<meerkat_core::ToolName>,
    ) -> ToolScope {
        let identity = meerkat_core::SessionLlmIdentity {
            model: "test-model".to_string(),
            provider: meerkat_core::Provider::Anthropic,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        };
        let owner = meerkat_runtime::standalone_tool_visibility_owner(
            &meerkat_core::SessionId::new(),
            &identity,
            None,
            &ToolFilter::All,
        )
        .expect("generated standalone visibility owner should initialize");
        ToolScope::new_with_visibility_owner(tools, HashSet::new(), deferred_tool_names, owner)
            .expect("generated visibility test owner should accept catalog authority")
    }

    #[tokio::test]
    async fn read_only_gate_allows_catalog_discovery_and_load_without_authorizing_mutation() {
        use meerkat_core::ops::ToolAccessPolicy;
        use meerkat_core::{
            DynamicToolComposite, ExecutionPolicyGatedDispatcher, ToolExecutionPolicy,
            ToolMutationClass,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct DeclaredSessionDispatcher {
            catalog: ExactCatalogDispatcher,
            calls: AtomicUsize,
        }

        #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
        #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
        impl AgentToolDispatcher for DeclaredSessionDispatcher {
            fn tools(&self) -> Arc<[Arc<ToolDef>]> {
                self.catalog.tools()
            }

            fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
                self.catalog.tool_catalog_capabilities()
            }

            fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
                self.catalog.tool_catalog()
            }

            fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
                match name {
                    "workspace_read" => ToolMutationClass::ReadOnly,
                    "workspace_apply" => ToolMutationClass::Mutating,
                    _ => ToolMutationClass::Unknown,
                }
            }

            async fn dispatch(
                &self,
                call: ToolCallView<'_>,
            ) -> Result<ToolDispatchOutcome, ToolError> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(ToolDispatchOutcome::sync_result(ToolResult::new(
                    call.id.to_string(),
                    "session operation executed".to_string(),
                    false,
                )))
            }
        }

        let tools: Arc<[Arc<ToolDef>]> = vec![
            session_tool("workspace_read", "Read a workspace"),
            session_tool("workspace_apply", "Change a workspace"),
        ]
        .into();
        let session = Arc::new(DeclaredSessionDispatcher {
            catalog: ExactCatalogDispatcher {
                tools: Arc::clone(&tools),
                catalog: tools
                    .iter()
                    .map(|tool| {
                        ToolCatalogEntry::session_deferred(
                            Arc::clone(tool),
                            true,
                            callback_provenance("test"),
                        )
                    })
                    .collect::<Vec<_>>()
                    .into(),
                pending_sources: Arc::from([]),
                may_require_control_plane: false,
            },
            calls: AtomicUsize::new(0),
        });
        let scope = generated_visibility_scope(
            Arc::clone(&tools),
            tools.iter().map(|tool| tool.name.clone()).collect(),
        );
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(scope.clone());
        let control = Arc::new(CatalogControlDispatcher::new(
            session.clone(),
            visibility_provider,
        ));
        for name in ["workspace_read", "workspace_apply", "unknown"] {
            assert_eq!(
                control.tool_mutation_class(name),
                ToolMutationClass::Unknown
            );
        }
        let composed: Arc<dyn AgentToolDispatcher> =
            Arc::new(DynamicToolComposite::new(vec![control, session.clone()]));
        let gated = ExecutionPolicyGatedDispatcher::new(
            composed,
            ToolExecutionPolicy::resolve(ToolAccessPolicy::ReadOnly).unwrap(),
        );

        let search = gated
            .dispatch(search_call(SEARCH_TOOL_NAME, json!({"query": "workspace"})))
            .await
            .expect("read-only agents must be able to discover deferred tools");
        assert!(!search.result.is_error);
        assert!(search.session_effects.is_empty());
        let found: SearchResponse = serde_json::from_str(&search.result.text_content()).unwrap();
        assert!(found.catalog_exact);
        assert_eq!(found.total_matches, 2);
        assert!(found.results.iter().all(|tool| !tool.currently_callable));
        assert!(scope.visible_tool_names().unwrap().is_empty());

        let loaded = gated
            .dispatch_with_context(
                search_call(
                    LOAD_TOOL_NAME,
                    json!({"names": ["workspace_read", "workspace_apply"]}),
                ),
                &meerkat_core::ToolDispatchContext::default(),
            )
            .await
            .expect("catalog load is a permitted session visibility operation");
        assert!(!loaded.result.is_error);
        let response: LoadResponse = serde_json::from_str(&loaded.result.text_content()).unwrap();
        assert!(response.catalog_exact);
        assert_eq!(
            response.accepted_names.into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from(["workspace_read".to_string(), "workspace_apply".to_string()])
        );
        assert!(response.noop_names.is_empty());
        let [SessionEffect::RequestDeferredTools { authorities }] =
            loaded.session_effects.as_slice()
        else {
            panic!("expected exactly one deferred-load effect");
        };
        assert_eq!(authorities.len(), 2);
        scope
            .add_requested_deferred_authorities(authorities)
            .unwrap();
        assert!(scope.visible_tool_names().unwrap().is_empty());
        scope.apply_staged(Arc::clone(&tools)).unwrap();
        assert_eq!(
            scope.visible_tool_names().unwrap(),
            tools.iter().map(|tool| tool.name.clone()).collect()
        );

        gated
            .dispatch(search_call("workspace_read", json!({})))
            .await
            .expect("the loaded read remains executable");
        let error = gated
            .dispatch(search_call("workspace_apply", json!({})))
            .await
            .expect_err("loading a mutating tool must not authorize its execution");
        assert_eq!(error, ToolError::access_denied("workspace_apply"));
        assert_eq!(session.calls.load(Ordering::SeqCst), 1);

        session
            .dispatch(search_call("workspace_apply", json!({})))
            .await
            .expect("the ungated fixture can execute the same mutating call");
        assert_eq!(session.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn search_only_returns_deferred_eligible_session_entries() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let inline = session_tool("inline_tool", "Inline callback tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred), Arc::clone(&inline)].into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_inline(Arc::clone(&inline), true),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let scope = generated_visibility_scope(
            vec![Arc::clone(&deferred), Arc::clone(&inline)].into(),
            ["deferred_mcp_tool".into()].into_iter().collect(),
        );
        visibility_provider.set_scope(scope);
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(SEARCH_TOOL_NAME, json!({ "query": "mcp" })))
            .await
            .unwrap();
        let response: SearchResponse =
            serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.catalog_exact);
        assert_eq!(response.total_matches, 1);
        assert_eq!(response.results[0].name, "deferred_mcp_tool");
        assert!(!response.results[0].currently_callable);
    }

    #[tokio::test]
    async fn app_only_tools_cannot_be_searched_or_loaded_into_model_catalog() {
        let model = session_tool("model_tool", "Visible model tool");
        let app = Arc::new(
            session_tool("app_secret", "Private app operation")
                .as_ref()
                .clone()
                .with_audience(meerkat_core::ToolAudience::App),
        );
        let tools: Arc<[Arc<ToolDef>]> = vec![Arc::clone(&model), Arc::clone(&app)].into();
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: Arc::clone(&tools),
            catalog: tools
                .iter()
                .map(|tool| {
                    ToolCatalogEntry::session_deferred(
                        Arc::clone(tool),
                        true,
                        callback_provenance("test"),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility = Arc::new(CatalogControlVisibilityProvider::new());
        let scope = generated_visibility_scope(
            tools,
            ["model_tool".into(), "app_secret".into()]
                .into_iter()
                .collect(),
        );
        visibility.set_scope(scope.clone());
        let control = CatalogControlDispatcher::new(dispatcher, visibility);
        let searched = control
            .dispatch(search_call(SEARCH_TOOL_NAME, json!({})))
            .await
            .unwrap();
        let searched: SearchResponse =
            serde_json::from_str(&searched.result.text_content()).unwrap();
        assert_eq!(
            searched
                .results
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["model_tool"]
        );
        let loaded = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({"names": ["app_secret"]}),
            ))
            .await
            .unwrap();
        assert!(loaded.session_effects.is_empty());
        let loaded: LoadResponse = serde_json::from_str(&loaded.result.text_content()).unwrap();
        assert_eq!(
            loaded.resolutions[0].rejected_reason,
            Some(ToolCatalogLoadRejectedReason::UnknownKey)
        );
        assert!(scope.visible_tool_names().unwrap().is_empty());
        assert_eq!(
            scope.app_visible_tool_names().unwrap(),
            vec![meerkat_core::ToolName::from("app_secret")]
        );
    }

    #[test]
    fn should_enable_requires_exact_catalog_with_deferred_session_entries() {
        let inline = session_tool("inline_tool", "Inline callback tool");
        let exact_inline_only = ExactCatalogDispatcher {
            tools: vec![Arc::clone(&inline)].into(),
            catalog: vec![ToolCatalogEntry::session_inline(Arc::clone(&inline), true)].into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        };
        assert!(
            !CatalogControlDispatcher::should_enable_for(&exact_inline_only),
            "inline-only exact catalogs should not expose control-plane tools"
        );

        let deferred = session_tool(
            "deferred_mcp_tool",
            "Deferred MCP tool with enough surface area to justify catalog mode.",
        );
        let deferred_two = session_tool(
            "deferred_mcp_tool_two",
            "Another deferred MCP tool so the exact catalog crosses the adaptive threshold.",
        );
        let exact_with_deferred = ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred), Arc::clone(&deferred_two)].into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred_two),
                    true,
                    callback_provenance("test"),
                ),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        };
        assert!(
            CatalogControlDispatcher::should_enable_for(&exact_with_deferred),
            "exact catalogs with deferred session entries should enable the control plane"
        );
    }

    #[test]
    fn should_enable_when_pending_sources_are_warming_without_catalog_entries_yet() {
        let pending_only = ExactCatalogDispatcher {
            tools: Arc::from([]),
            catalog: Arc::from([]),
            pending_sources: Arc::from(["pending-mcp".to_string()]),
            may_require_control_plane: false,
        };
        assert!(
            CatalogControlDispatcher::should_enable_for(&pending_only),
            "pending exact sources should keep the catalog control plane available"
        );
    }

    #[test]
    fn should_compose_for_dynamic_exact_dispatchers_even_before_threshold() {
        let deferred = session_tool("secret_lookup", "Deferred secret lookup");
        let below_threshold_dynamic = ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: true,
        };

        assert!(
            CatalogControlDispatcher::should_compose_for(&below_threshold_dynamic),
            "dynamic exact dispatchers should pre-compose the control plane before adaptive mode flips"
        );
        assert!(
            !CatalogControlDispatcher::should_enable_for(&below_threshold_dynamic),
            "a single deferred tool should still stay inline until the adaptive threshold is crossed"
        );
    }

    #[test]
    fn should_compose_for_is_idempotent_when_control_plane_is_already_present() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let deferred_two = session_tool("deferred_mcp_tool_two", "Second deferred MCP tool");
        let search = Arc::new(search_tool_def());
        let load = Arc::new(load_tool_def());
        let already_composed = ExactCatalogDispatcher {
            tools: vec![
                Arc::clone(&deferred),
                Arc::clone(&deferred_two),
                Arc::clone(&search),
                Arc::clone(&load),
            ]
            .into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred_two),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::control_inline(search, true),
                ToolCatalogEntry::control_inline(load, true),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        };

        assert!(
            CatalogControlDispatcher::should_enable_for(&already_composed),
            "already-composed deferred catalogs should still project control tools"
        );
        assert!(
            !CatalogControlDispatcher::should_compose_for(&already_composed),
            "factory auto-hoisting must not add a second catalog control plane"
        );
    }

    #[tokio::test]
    async fn load_noops_for_already_requested_names_and_rejects_unknown_or_inline_entries() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let inline = session_tool("inline_tool", "Inline callback tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred), Arc::clone(&inline)].into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred),
                    false,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_inline(Arc::clone(&inline), true),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let scope = generated_visibility_scope(
            vec![Arc::clone(&deferred), Arc::clone(&inline)].into(),
            ["deferred_mcp_tool".into()].into_iter().collect(),
        );
        scope
            .set_visibility_state(SessionToolVisibilityState {
                staged_requested_deferred_names: ["deferred_mcp_tool".into()].into_iter().collect(),
                staged_revision: 1,
                requested_witnesses: [(
                    "deferred_mcp_tool".into(),
                    ToolVisibilityWitness {
                        last_seen_provenance: deferred.provenance.clone(),
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .unwrap();
        visibility_provider.set_scope(scope);

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool", "inline_tool", "missing_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.catalog_exact);
        assert!(response.accepted_names.is_empty());
        assert_eq!(response.noop_names, vec!["deferred_mcp_tool".to_string()]);
        assert_eq!(
            response.resolutions,
            vec![
                ToolCatalogLoadResolution {
                    name: "deferred_mcp_tool".into(),
                    accepted: true,
                    accepted_noop: true,
                    rejected_reason: None,
                },
                ToolCatalogLoadResolution {
                    name: "inline_tool".into(),
                    accepted: false,
                    accepted_noop: false,
                    rejected_reason: Some(ToolCatalogLoadRejectedReason::NotDeferredEligible),
                },
                ToolCatalogLoadResolution {
                    name: "missing_tool".into(),
                    accepted: false,
                    accepted_noop: false,
                    rejected_reason: Some(ToolCatalogLoadRejectedReason::UnknownKey),
                },
            ]
        );
        assert!(outcome.session_effects.is_empty());
    }

    #[tokio::test]
    async fn load_repairs_already_requested_names_missing_witnesses() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_visibility_state_for_test(SessionToolVisibilityState {
            staged_requested_deferred_names: ["deferred_mcp_tool".into()].into_iter().collect(),
            ..Default::default()
        });

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.catalog_exact);
        assert_eq!(
            response.accepted_names,
            vec!["deferred_mcp_tool".to_string()]
        );
        assert!(response.noop_names.is_empty());
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: true,
                accepted_noop: false,
                rejected_reason: None,
            }]
        );
        assert_eq!(outcome.session_effects.len(), 1);
        let SessionEffect::RequestDeferredTools { authorities } = &outcome.session_effects[0]
        else {
            panic!("expected RequestDeferredTools session effect");
        };
        assert_eq!(
            authorities.as_slice(),
            &[DeferredToolLoadAuthority::new(
                "deferred_mcp_tool",
                ToolVisibilityWitness {
                    last_seen_provenance: deferred.provenance.clone(),
                }
            )]
        );
    }

    #[tokio::test]
    async fn load_effect_carries_deferred_authority_values_not_name_keyed_witnesses() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(
            vec![Arc::clone(&deferred)].into(),
            ["deferred_mcp_tool".into()].into_iter().collect(),
        ));

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();

        assert_eq!(outcome.session_effects.len(), 1);
        let effect = serde_json::to_value(&outcome.session_effects[0]).unwrap();
        assert_eq!(effect["effect_type"], "request_deferred_tools");
        assert!(
            effect["authorities"].is_array(),
            "deferred load authority should serialize as typed authority values, not a name-keyed witness map: {effect}"
        );
        assert_eq!(effect["authorities"][0]["name"], "deferred_mcp_tool");
        assert_eq!(
            effect["authorities"][0]["witness"]["last_seen_provenance"]["kind"],
            "callback"
        );
        assert_eq!(
            effect["authorities"][0]["witness"]["last_seen_provenance"]["source_id"],
            "test"
        );
    }

    /// Gate (#201): with NO `ToolScope` bound, the deferred-load control plane
    /// fails closed — it refuses every requested name and emits NO
    /// `RequestDeferredTools` effect, rather than accepting loads under default
    /// visibility. (Fails-old: the prior `unwrap_or_default()` fallback admitted
    /// the load and emitted the effect.)
    #[tokio::test]
    async fn load_without_scope_refuses_and_emits_no_effect() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        // No scope and no test-override is set on the provider: there is no
        // visibility authority to consult.
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(
            response.accepted_names.is_empty(),
            "no name may be accepted without a bound ToolScope"
        );
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
            }]
        );
        assert!(
            outcome.session_effects.is_empty(),
            "no RequestDeferredTools effect may be emitted without a bound ToolScope"
        );
    }

    /// Without a bound `ToolScope` the search surface must fail closed too:
    /// it names no entry at all. Whether the session's filters allow an
    /// entry cannot be told, so neither its name nor its description is
    /// answered; the answer says temporarily unavailable at the result
    /// level. The control plane is not a fallback visibility authority.
    #[tokio::test]
    async fn search_without_scope_names_no_entry_and_reports_temporarily_unavailable() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        // The same answer whether the query matches an entry or not.
        for query in ["deferred", "matches-nothing"] {
            let outcome = control
                .dispatch(search_call(SEARCH_TOOL_NAME, json!({ "query": query })))
                .await
                .unwrap();
            let answer = outcome.result.text_content();
            let response: SearchResponse = serde_json::from_str(&answer).unwrap();

            assert!(
                response.results.is_empty(),
                "no bound scope means no visibility truth: no entry is named: {answer}"
            );
            assert_eq!(response.total_matches, 0, "{answer}");
            assert_eq!(
                response.empty_result_status,
                Some(SearchVisibilityStatus::TemporarilyUnavailable),
                "the caller is told the catalog is temporarily unavailable: {answer}"
            );
            assert!(
                !answer.contains("deferred_mcp_tool") && !answer.contains("Deferred MCP tool"),
                "neither a name nor a description is in the answer: {answer}"
            );
        }
    }

    /// Three deferred tools behind a bound scope, for the two rows on how a
    /// search reads the session's filters.
    fn control_over_three_deferred() -> (
        CatalogControlDispatcher,
        Arc<CatalogControlVisibilityProvider>,
    ) {
        let tools = [
            session_tool("first_deferred_tool", "First deferred MCP tool"),
            session_tool("second_deferred_tool", "Second deferred MCP tool"),
            session_tool("third_deferred_tool", "Third deferred MCP tool"),
        ];
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: tools.to_vec().into(),
            catalog: tools
                .iter()
                .map(|tool| {
                    ToolCatalogEntry::session_deferred(
                        Arc::clone(tool),
                        true,
                        callback_provenance("test"),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(
            tools.to_vec().into(),
            tools.iter().map(|tool| tool.name.clone()).collect(),
        ));
        (
            CatalogControlDispatcher::new(dispatcher, Arc::clone(&visibility_provider)),
            visibility_provider,
        )
    }

    /// A search whose session filters cannot be read answers the same for
    /// every query: the empty answer that says temporarily unavailable,
    /// whether the query matches every entry, one entry, no entry, or is
    /// absent. What a caller is told does not depend on what it asked for.
    #[tokio::test]
    async fn search_whose_filters_cannot_be_read_answers_the_same_for_every_query() {
        let (control, visibility_provider) = control_over_three_deferred();
        visibility_provider.fail_filter_reads_after_for_test(0);
        let mut answers = Vec::new();
        for arguments in [
            json!({ "query": "deferred" }),
            json!({ "query": "second" }),
            json!({ "query": "matches-nothing" }),
            json!({}),
        ] {
            let outcome = control
                .dispatch(search_call(SEARCH_TOOL_NAME, arguments))
                .await
                .unwrap();
            answers.push(outcome.result.text_content());
        }
        let response: SearchResponse = serde_json::from_str(&answers[0]).unwrap();
        assert!(response.results.is_empty(), "{}", answers[0]);
        assert_eq!(response.total_matches, 0, "{}", answers[0]);
        assert_eq!(
            response.empty_result_status,
            Some(SearchVisibilityStatus::TemporarilyUnavailable),
            "{}",
            answers[0]
        );
        assert_eq!(
            answers,
            vec![answers[0].clone(); 4],
            "the same answer for every query"
        );
    }

    /// A search reads the session's filters once, however many entries its
    /// query matches. With one read allowed, a search that matches all three
    /// entries answers all three; the next search needs a read of its own
    /// and gets none.
    #[tokio::test]
    async fn search_reads_the_session_filters_once() {
        let (control, visibility_provider) = control_over_three_deferred();
        visibility_provider.fail_filter_reads_after_for_test(1);
        let search = || async {
            let outcome = control
                .dispatch(search_call(
                    SEARCH_TOOL_NAME,
                    json!({ "query": "deferred" }),
                ))
                .await
                .unwrap();
            outcome.result.text_content()
        };

        let answer = search().await;
        let response: SearchResponse = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            response
                .results
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "first_deferred_tool",
                "second_deferred_tool",
                "third_deferred_tool"
            ],
            "one read of the filters serves the whole search: {answer}"
        );

        let answer = search().await;
        let response: SearchResponse = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            (response.total_matches, response.empty_result_status),
            (0, Some(SearchVisibilityStatus::TemporarilyUnavailable)),
            "the next search reads the filters again: {answer}"
        );
    }

    /// A load reads the session's filters once, however many names it is
    /// asked for. With one read allowed, a load of all three deferred tools
    /// accepts all three; the next load needs a read of its own and gets
    /// none, so its name is refused as temporarily unavailable.
    #[tokio::test]
    async fn load_reads_the_session_filters_once() {
        let (control, visibility_provider) = control_over_three_deferred();
        visibility_provider.fail_filter_reads_after_for_test(1);
        let names = [
            "first_deferred_tool",
            "second_deferred_tool",
            "third_deferred_tool",
        ];

        let outcome = control
            .dispatch(search_call(LOAD_TOOL_NAME, json!({ "names": names })))
            .await
            .unwrap();
        let answer = outcome.result.text_content();
        let response: LoadResponse = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            response.accepted_names, names,
            "one read of the filters serves the whole load: {answer}"
        );

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["first_deferred_tool"] }),
            ))
            .await
            .unwrap();
        let answer = outcome.result.text_content();
        let response: LoadResponse = serde_json::from_str(&answer).unwrap();
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "first_deferred_tool".to_string(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
            }],
            "the next load reads the filters again: {answer}"
        );
    }

    /// Gate (#201): with a `ToolScope` bound, behavior is unchanged — a valid
    /// deferred load is accepted and the `RequestDeferredTools` effect is
    /// emitted as before.
    #[tokio::test]
    async fn load_with_scope_still_accepts_and_emits_effect() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(
            vec![Arc::clone(&deferred)].into(),
            ["deferred_mcp_tool".into()].into_iter().collect(),
        ));
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert_eq!(
            response.accepted_names,
            vec!["deferred_mcp_tool".to_string()]
        );
        assert_eq!(outcome.session_effects.len(), 1);
        assert!(matches!(
            &outcome.session_effects[0],
            SessionEffect::RequestDeferredTools { .. }
        ));
    }

    #[tokio::test]
    async fn load_repairs_already_requested_names_missing_provenance_authority() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_visibility_state_for_test(SessionToolVisibilityState {
            staged_requested_deferred_names: ["deferred_mcp_tool".into()].into_iter().collect(),
            requested_witnesses: [(
                "deferred_mcp_tool".into(),
                ToolVisibilityWitness {
                    last_seen_provenance: None,
                },
            )]
            .into_iter()
            .collect(),
            ..Default::default()
        });

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.catalog_exact);
        assert_eq!(
            response.accepted_names,
            vec!["deferred_mcp_tool".to_string()],
            "a staged name with only a stable-owner string must be repaired with provenance authority"
        );
        assert!(response.noop_names.is_empty());
        assert_eq!(outcome.session_effects.len(), 1);
        let SessionEffect::RequestDeferredTools { authorities } = &outcome.session_effects[0]
        else {
            panic!("expected RequestDeferredTools session effect");
        };
        assert_eq!(
            authorities.as_slice(),
            &[DeferredToolLoadAuthority::new(
                "deferred_mcp_tool",
                ToolVisibilityWitness {
                    last_seen_provenance: deferred.provenance.clone(),
                }
            )]
        );
    }

    #[tokio::test]
    async fn load_rejects_deferred_entry_missing_provenance_authority() {
        let deferred = session_tool_without_provenance("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let control = CatalogControlDispatcher::new(
            dispatcher,
            Arc::new(CatalogControlVisibilityProvider::new()),
        );

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.accepted_names.is_empty());
        assert!(response.noop_names.is_empty());
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
            }]
        );
        assert!(
            outcome.session_effects.is_empty(),
            "missing provenance authority must be rejected before RequestDeferredTools"
        );
    }

    #[tokio::test]
    async fn load_rejects_deferred_entry_with_mismatched_owner_and_provenance() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("other"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let control = CatalogControlDispatcher::new(
            dispatcher,
            Arc::new(CatalogControlVisibilityProvider::new()),
        );

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.accepted_names.is_empty());
        assert!(response.noop_names.is_empty());
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
            }]
        );
        assert!(
            outcome.session_effects.is_empty(),
            "mismatched deferred owner/provenance authority must not be staged"
        );
    }

    fn session_tool_of(name: &str, source: &str) -> Arc<ToolDef> {
        Arc::new(ToolDef {
            audience: Default::default(),
            name: name.into(),
            description: format!("{name} of {source}"),
            input_schema: json!({ "type": "object" }),
            provenance: Some(callback_provenance(source)),
        })
    }

    /// A session that holds a load of a name from one source does not load a
    /// same-name tool of another source: the name stays with its first
    /// source. The control tool refuses that name itself with
    /// `held_by_another_source`, for a load a boundary applied and for one
    /// still staged. It still judges the other names of the same load, and
    /// its effect does not carry the refused name, so the machine is never
    /// asked for a change it refuses.
    #[tokio::test]
    async fn load_refuses_a_name_the_session_holds_from_another_source() {
        for applied in [true, false] {
            let first = session_tool_of("orders_lookup", "first");
            let second = session_tool_of("orders_lookup", "second");
            let beside = session_tool_of("stock_count", "first");
            let scope = generated_visibility_scope(
                vec![Arc::clone(&first), Arc::clone(&beside)].into(),
                ["orders_lookup".into(), "stock_count".into()]
                    .into_iter()
                    .collect(),
            );
            scope
                .add_requested_deferred_authorities(&[
                    meerkat_core::DeferredToolLoadAuthority::new(
                        "orders_lookup",
                        meerkat_core::ToolVisibilityWitness {
                            last_seen_provenance: first.provenance.clone(),
                        },
                    ),
                ])
                .expect("the load from the first source is accepted");
            if applied {
                scope
                    .apply_staged(vec![Arc::clone(&first), Arc::clone(&beside)].into())
                    .expect("a boundary applies the load");
                scope
                    .apply_staged(vec![Arc::clone(&second), Arc::clone(&beside)].into())
                    .expect("a boundary takes the second source's tool");
            }
            let dispatcher = Arc::new(ExactCatalogDispatcher {
                tools: vec![Arc::clone(&second), Arc::clone(&beside)].into(),
                catalog: vec![
                    ToolCatalogEntry::session_deferred(
                        Arc::clone(&second),
                        true,
                        callback_provenance("second"),
                    ),
                    ToolCatalogEntry::session_deferred(
                        Arc::clone(&beside),
                        true,
                        callback_provenance("first"),
                    ),
                ]
                .into(),
                pending_sources: Arc::from([]),
                may_require_control_plane: false,
            });
            let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
            visibility_provider.set_scope(scope);
            let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

            let outcome = control
                .dispatch(search_call(
                    LOAD_TOOL_NAME,
                    json!({ "names": ["orders_lookup", "stock_count"] }),
                ))
                .await
                .unwrap();
            let answer: serde_json::Value =
                serde_json::from_str(&outcome.result.text_content()).unwrap();

            assert_eq!(
                answer["accepted_names"],
                json!(["stock_count"]),
                "applied {applied}: only the other name of the load is accepted: {answer}"
            );
            assert_eq!(
                answer["resolutions"],
                json!([
                    {
                        "name": "orders_lookup",
                        "accepted": false,
                        "rejected_reason": "held_by_another_source"
                    },
                    { "name": "stock_count", "accepted": true }
                ]),
                "applied {applied}: the held name is refused with its cause, the other is judged"
            );
            assert_eq!(outcome.session_effects.len(), 1, "applied {applied}");
            let effect = serde_json::to_value(&outcome.session_effects[0]).unwrap();
            assert_eq!(effect["effect_type"], "request_deferred_tools");
            let asked = effect["authorities"]
                .as_array()
                .expect("the effect lists its authorities")
                .iter()
                .map(|authority| authority["name"].clone())
                .collect::<Vec<_>>();
            assert_eq!(
                asked,
                vec![json!("stock_count")],
                "applied {applied}: the machine is not asked for the refused name"
            );
        }
    }

    /// A CONTROL for the comparison the refusal makes: the source's kind and
    /// id, not the artifact. A name the session holds a staged load of from
    /// the same source, witnessed before that source named an artifact, is
    /// not refused as held by another source: the load is accepted with the
    /// witness of the tool as it is mounted now.
    #[tokio::test]
    async fn load_does_not_refuse_a_name_held_from_the_same_source_under_another_artifact() {
        let loaded = session_tool_of("orders_lookup", "first");
        let mut mounted = (*loaded).clone();
        mounted.provenance = mounted.provenance.map(|provenance| {
            provenance.with_artifact(
                meerkat_core::types::ToolArtifactRef::new("pkg.orders", "sha256:aa").unwrap(),
            )
        });
        let mounted = Arc::new(mounted);
        let scope = generated_visibility_scope(
            vec![Arc::clone(&loaded)].into(),
            ["orders_lookup".into()].into_iter().collect(),
        );
        scope
            .add_requested_deferred_authorities(&[meerkat_core::DeferredToolLoadAuthority::new(
                "orders_lookup",
                meerkat_core::ToolVisibilityWitness {
                    last_seen_provenance: loaded.provenance.clone(),
                },
            )])
            .expect("the load is accepted");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&mounted)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&mounted),
                true,
                mounted.provenance.clone().expect("a sourced tool"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(scope);
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["orders_lookup"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert_eq!(
            answer["resolutions"],
            json!([{ "name": "orders_lookup", "accepted": true }]),
            "the same source under another artifact is not another source: {answer}"
        );
        assert_eq!(outcome.session_effects.len(), 1);
    }

    /// The authorities of the deferred request an outcome carries, or none.
    fn requested_authorities(
        outcome: &meerkat_core::ToolDispatchOutcome,
    ) -> Vec<meerkat_core::DeferredToolLoadAuthority> {
        outcome
            .session_effects
            .iter()
            .find_map(|effect| match effect {
                SessionEffect::RequestDeferredTools { authorities } => Some(authorities.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// A model-call boundary over `tools`, each of which waits behind the
    /// catalog: the staged loads are promoted and the scope's owner is given
    /// the catalog of those tools.
    fn boundary_over_waiting_tools(scope: &ToolScope, tools: &[Arc<ToolDef>]) {
        let promoted = scope
            .promote_staged_visibility()
            .expect("the boundary promotes the staged loads");
        scope
            .apply_staged_projection(
                tools.to_vec().into(),
                HashSet::new(),
                tools.iter().map(|tool| tool.name.clone()).collect(),
                &promoted,
            )
            .expect("the boundary mounts the tools");
    }

    /// The generated authority backs the deferred names the last model-call
    /// boundary mounted. The load reads the dispatcher's catalog as it stands
    /// at the call, so a name a source brought since that boundary is in the
    /// catalog and is not backed yet. The load puts that name off with
    /// `temporarily_unavailable`, still judges the other names, and its
    /// effect does not carry the name: the authority is not asked for a
    /// change it refuses, and the run goes on. After the boundary that mounts
    /// the tool the load of the name is accepted, and the authority takes it.
    #[tokio::test]
    async fn load_puts_off_a_name_the_authority_does_not_back_yet() {
        let beside = session_tool_of("stock_count", "first");
        let late = session_tool_of("returns_lookup", "first");
        // The last boundary mounted `stock_count` alone.
        let scope = generated_visibility_scope(
            vec![Arc::clone(&beside)].into(),
            ["stock_count".into()].into_iter().collect(),
        );
        // The source has brought `returns_lookup` since.
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&late), Arc::clone(&beside)].into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&late),
                    true,
                    callback_provenance("first"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&beside),
                    true,
                    callback_provenance("first"),
                ),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(scope.clone());
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["returns_lookup", "stock_count"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(
            answer["accepted_names"],
            json!(["stock_count"]),
            "only the name the authority backs is accepted: {answer}"
        );
        assert_eq!(
            answer["resolutions"],
            json!([
                {
                    "name": "returns_lookup",
                    "accepted": false,
                    "rejected_reason": "temporarily_unavailable"
                },
                { "name": "stock_count", "accepted": true }
            ]),
            "the name that is not backed yet is put off, the other is judged"
        );
        let asked = requested_authorities(&outcome);
        assert_eq!(
            asked
                .iter()
                .map(|authority| authority.name.to_string())
                .collect::<Vec<_>>(),
            vec!["stock_count".to_string()],
            "the authority is not asked for the name it does not back"
        );
        scope
            .add_requested_deferred_authorities(&asked)
            .expect("the authority takes what the load accepted");

        boundary_over_waiting_tools(&scope, &[Arc::clone(&late), Arc::clone(&beside)]);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["returns_lookup"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(
            answer["resolutions"],
            json!([{ "name": "returns_lookup", "accepted": true }]),
            "after the boundary that mounts the tool the load is accepted: {answer}"
        );
        scope
            .add_requested_deferred_authorities(&requested_authorities(&outcome))
            .expect("the authority takes the load made after the boundary");
    }

    /// The load asks the scope's owner which names it backs. When the owner
    /// cannot be asked (its read fails), the load makes no request of it:
    /// every name that waits behind the catalog is put off with
    /// `temporarily_unavailable`, the outcome carries no effect, and a name
    /// the catalog does not hold is still judged for what it is.
    #[tokio::test]
    async fn load_puts_off_every_waiting_name_when_the_owner_cannot_be_asked() {
        let first = session_tool_of("stock_count", "first");
        let second = session_tool_of("returns_lookup", "first");
        let scope = generated_visibility_scope(
            vec![Arc::clone(&first), Arc::clone(&second)].into(),
            ["stock_count".into(), "returns_lookup".into()]
                .into_iter()
                .collect(),
        );
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&first), Arc::clone(&second)].into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&first),
                    true,
                    callback_provenance("first"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&second),
                    true,
                    callback_provenance("first"),
                ),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(scope);
        visibility_provider.fail_authority_catalog_reads_for_test();
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["stock_count", "no_such_tool", "returns_lookup"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(
            answer["accepted_names"],
            json!([]),
            "no name is accepted while the owner cannot be asked: {answer}"
        );
        let resolutions = answer["resolutions"]
            .as_array()
            .expect("one resolution for each name");
        let resolution = |name: &str| {
            resolutions
                .iter()
                .find(|resolution| resolution["name"] == name)
                .expect("a resolution for the name")
        };
        for name in ["stock_count", "returns_lookup"] {
            assert_eq!(resolution(name)["accepted"], false, "{answer}");
            assert_eq!(
                resolution(name)["rejected_reason"],
                "temporarily_unavailable",
                "a name that waits behind the catalog is put off: {answer}"
            );
        }
        assert_eq!(resolution("no_such_tool")["accepted"], false, "{answer}");
        assert_ne!(
            resolution("no_such_tool")["rejected_reason"],
            "temporarily_unavailable",
            "a name the catalog does not hold is judged for what it is: {answer}"
        );
        assert!(
            requested_authorities(&outcome).is_empty(),
            "the outcome carries no effect: the owner is asked for nothing"
        );
    }

    /// The same when another source took a name since the last boundary and
    /// the session holds no load of it: the authority still backs the name
    /// from the source that boundary mounted, and a request witnessed with
    /// the other source is one it refuses. The load puts the name off, with
    /// no effect; after the boundary that mounts the other source's tool it
    /// is accepted, and the authority takes it.
    #[tokio::test]
    async fn load_puts_off_a_name_the_authority_backs_from_another_source() {
        let first = session_tool_of("orders_lookup", "first");
        let second = session_tool_of("orders_lookup", "second");
        // The last boundary mounted the first source's tool.
        let scope = generated_visibility_scope(
            vec![Arc::clone(&first)].into(),
            ["orders_lookup".into()].into_iter().collect(),
        );
        // The second source carries the name now.
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&second)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&second),
                true,
                callback_provenance("second"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(scope.clone());
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["orders_lookup"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(
            answer["resolutions"],
            json!([{
                "name": "orders_lookup",
                "accepted": false,
                "rejected_reason": "temporarily_unavailable"
            }]),
            "the name the authority backs from another source is put off: {answer}"
        );
        assert!(
            outcome.session_effects.is_empty(),
            "the authority is not asked for a request it refuses"
        );

        boundary_over_waiting_tools(&scope, &[Arc::clone(&second)]);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["orders_lookup"] }),
            ))
            .await
            .unwrap();
        let answer: serde_json::Value =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        assert_eq!(
            answer["resolutions"],
            json!([{ "name": "orders_lookup", "accepted": true }]),
            "after the boundary that mounts the other source's tool the load is accepted: {answer}"
        );
        scope
            .add_requested_deferred_authorities(&requested_authorities(&outcome))
            .expect("the authority takes the load made after the boundary");
    }

    #[tokio::test]
    async fn load_rejects_temporarily_unavailable_deferred_names() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: Arc::from([]),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                false,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let control = CatalogControlDispatcher::new(
            dispatcher,
            Arc::new(CatalogControlVisibilityProvider::new()),
        );

        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.accepted_names.is_empty());
        assert!(response.noop_names.is_empty());
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::TemporarilyUnavailable),
            }]
        );
        assert!(outcome.session_effects.is_empty());
    }

    #[tokio::test]
    async fn load_rejects_deferred_names_hidden_by_staged_filters() {
        let deferred = session_tool("deferred_mcp_tool", "Deferred MCP tool");
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![Arc::clone(&deferred)].into(),
            catalog: vec![ToolCatalogEntry::session_deferred(
                Arc::clone(&deferred),
                true,
                callback_provenance("test"),
            )]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let scope = generated_visibility_scope(
            vec![Arc::clone(&deferred)].into(),
            ["deferred_mcp_tool".into()].into_iter().collect(),
        );
        scope
            .set_visibility_state(SessionToolVisibilityState {
                staged_filter: ToolFilter::Deny(
                    ["deferred_mcp_tool".to_string()].into_iter().collect(),
                ),
                staged_revision: 1,
                filter_witnesses: [(
                    "deferred_mcp_tool".into(),
                    ToolVisibilityWitness {
                        last_seen_provenance: deferred.provenance.clone(),
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .unwrap();
        visibility_provider.set_scope(scope);

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(
                LOAD_TOOL_NAME,
                json!({ "names": ["deferred_mcp_tool"] }),
            ))
            .await
            .unwrap();
        let response: LoadResponse = serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.accepted_names.is_empty());
        assert!(response.noop_names.is_empty());
        assert_eq!(
            response.resolutions,
            vec![ToolCatalogLoadResolution {
                name: "deferred_mcp_tool".into(),
                accepted: false,
                accepted_noop: false,
                rejected_reason: Some(ToolCatalogLoadRejectedReason::NotFilterable),
            }]
        );
        assert!(
            outcome.session_effects.is_empty(),
            "filter-hidden deferred tools should not emit a staged load effect"
        );
    }

    #[tokio::test]
    async fn search_reports_pending_sources_when_catalog_is_still_warming() {
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: Arc::from([]),
            catalog: Arc::from([]),
            pending_sources: Arc::from(["pending-mcp".to_string()]),
            may_require_control_plane: false,
        });
        // A session's control plane always has its scope bound; the pending
        // status below is the answer of a readable scope with nothing to find.
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(Arc::from([]), HashSet::new()));
        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);

        let outcome = control
            .dispatch(search_call(SEARCH_TOOL_NAME, json!({ "query": "secret" })))
            .await
            .unwrap();
        let response: SearchResponse =
            serde_json::from_str(&outcome.result.text_content()).unwrap();

        assert!(response.catalog_exact);
        assert_eq!(response.total_matches, 0);
        assert_eq!(response.pending_sources, vec!["pending-mcp".to_string()]);
        assert_eq!(
            response.empty_result_status,
            Some(SearchVisibilityStatus::PendingSource)
        );
    }

    /// A search over four entries that all match the query: the loaded, the
    /// deferred and the temporarily unavailable entries are returned with
    /// their states (the permitted-entry control), and the entry the
    /// session's filter blocks is not returned, not counted and not
    /// described.
    #[tokio::test]
    async fn search_reports_loaded_deferred_and_unavailable_states_and_leaves_a_blocked_tool_out() {
        let loaded = session_tool(
            "loaded_secret_lookup",
            "Deferred secret lookup that is already loaded and visible.",
        );
        let deferred = session_tool(
            "deferred_secret_lookup",
            "Deferred secret lookup that still needs tool_catalog_load.",
        );
        let blocked = session_tool(
            "blocked_secret_lookup",
            "Deferred secret lookup that is currently blocked by a session filter.",
        );
        let unavailable = session_tool(
            "offline_secret_lookup",
            "Deferred secret lookup whose source is temporarily unavailable.",
        );
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: vec![
                Arc::clone(&loaded),
                Arc::clone(&deferred),
                Arc::clone(&blocked),
            ]
            .into(),
            catalog: vec![
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&loaded),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&deferred),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&blocked),
                    true,
                    callback_provenance("test"),
                ),
                ToolCatalogEntry::session_deferred(
                    Arc::clone(&unavailable),
                    false,
                    callback_provenance("test"),
                ),
            ]
            .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        let scope = generated_visibility_scope(
            vec![
                Arc::clone(&loaded),
                Arc::clone(&deferred),
                Arc::clone(&blocked),
            ]
            .into(),
            [
                "loaded_secret_lookup".into(),
                "deferred_secret_lookup".into(),
                "blocked_secret_lookup".into(),
                "offline_secret_lookup".into(),
            ]
            .into_iter()
            .collect(),
        );
        scope
            .set_visibility_state(SessionToolVisibilityState {
                active_requested_deferred_names: ["loaded_secret_lookup".into()]
                    .into_iter()
                    .collect(),
                staged_requested_deferred_names: ["loaded_secret_lookup".into()]
                    .into_iter()
                    .collect(),
                requested_witnesses: [(
                    "loaded_secret_lookup".into(),
                    meerkat_core::ToolVisibilityWitness {
                        last_seen_provenance: loaded.provenance.clone(),
                    },
                )]
                .into_iter()
                .collect(),
                staged_filter: ToolFilter::Deny(
                    ["blocked_secret_lookup".to_string()].into_iter().collect(),
                ),
                active_filter: ToolFilter::Deny(
                    ["blocked_secret_lookup".to_string()].into_iter().collect(),
                ),
                filter_witnesses: [(
                    "blocked_secret_lookup".into(),
                    ToolVisibilityWitness {
                        last_seen_provenance: blocked.provenance.clone(),
                    },
                )]
                .into_iter()
                .collect(),
                ..Default::default()
            })
            .unwrap();
        visibility_provider.set_scope(scope);

        let control = CatalogControlDispatcher::new(dispatcher, visibility_provider);
        let outcome = control
            .dispatch(search_call(SEARCH_TOOL_NAME, json!({ "query": "secret" })))
            .await
            .unwrap();
        let answer = outcome.result.text_content();
        let response: SearchResponse = serde_json::from_str(&answer).unwrap();

        assert_eq!(
            response.total_matches, 3,
            "the blocked entry is not counted: {answer}"
        );
        assert!(
            !answer.contains("blocked_secret_lookup")
                && !answer.contains("currently blocked by a session filter"),
            "neither the blocked entry's name nor its description is in the answer: {answer}"
        );

        let statuses = response
            .results
            .into_iter()
            .map(|item| (item.name, item.visibility_status))
            .collect::<BTreeMap<_, _>>();

        assert_eq!(
            statuses.get("loaded_secret_lookup"),
            Some(&SearchVisibilityStatus::Loaded)
        );
        assert_eq!(
            statuses.get("deferred_secret_lookup"),
            Some(&SearchVisibilityStatus::Deferred)
        );
        assert_eq!(
            statuses.get("blocked_secret_lookup"),
            None,
            "an entry the session's filter blocks has no row"
        );
        assert_eq!(
            statuses.get("offline_secret_lookup"),
            Some(&SearchVisibilityStatus::TemporarilyUnavailable)
        );
        assert_eq!(statuses.len(), 3);
    }

    /// Five deferred tools of an invented office suite, in catalog order.
    fn office_tools() -> Vec<Arc<ToolDef>> {
        vec![
            session_tool("calendar_list", "List the calendars of an account"),
            session_tool("mail_send", "Send a mail message"),
            session_tool("calendar_create_event", "Create an event on a calendar"),
            session_tool("notes_archive", "Move a note to the archive"),
            session_tool("archive_note", "Archive note by id"),
        ]
    }

    /// A control plane over `tools`, every one of them deferred-eligible and
    /// still deferred, with a bound scope whose filters allow them all.
    fn control_over_deferred(tools: &[Arc<ToolDef>]) -> CatalogControlDispatcher {
        let dispatcher = Arc::new(ExactCatalogDispatcher {
            tools: tools.to_vec().into(),
            catalog: tools
                .iter()
                .map(|tool| {
                    ToolCatalogEntry::session_deferred(
                        Arc::clone(tool),
                        true,
                        callback_provenance("test"),
                    )
                })
                .collect::<Vec<_>>()
                .into(),
            pending_sources: Arc::from([]),
            may_require_control_plane: false,
        });
        let visibility_provider = Arc::new(CatalogControlVisibilityProvider::new());
        visibility_provider.set_scope(generated_visibility_scope(
            tools.to_vec().into(),
            tools.iter().map(|tool| tool.name.clone()).collect(),
        ));
        CatalogControlDispatcher::new(dispatcher, visibility_provider)
    }

    /// The names a search answers, in its order, and its total.
    async fn searched(
        control: &CatalogControlDispatcher,
        args: serde_json::Value,
    ) -> (Vec<String>, usize) {
        let outcome = control
            .dispatch(search_call(SEARCH_TOOL_NAME, args))
            .await
            .unwrap();
        let response: SearchResponse =
            serde_json::from_str(&outcome.result.text_content()).unwrap();
        (
            response.results.into_iter().map(|item| item.name).collect(),
            response.total_matches,
        )
    }

    /// A query of two words finds the tools that hold either of them, where
    /// the words stand apart in a name and a description, and lists the tool
    /// that holds both before the tool that holds one. Read as one substring
    /// the query occurs in no tool, so a search for the whole phrase alone
    /// finds nothing.
    #[tokio::test]
    async fn search_with_several_words_finds_tools_that_hold_them_apart() {
        let control = control_over_deferred(&office_tools());

        let (names, total) = searched(&control, json!({ "query": "calendar event" })).await;

        assert_eq!(
            names,
            vec!["calendar_create_event", "calendar_list"],
            "the tool holding both words comes before the tool holding one"
        );
        assert_eq!(total, 2, "tools that hold neither word are not counted");
    }

    /// A tool that holds the whole query as one phrase is listed before a
    /// tool that holds its words apart, also when it stands later in the
    /// catalog.
    #[tokio::test]
    async fn search_lists_the_whole_phrase_before_separate_words() {
        let control = control_over_deferred(&office_tools());

        let (names, total) = searched(&control, json!({ "query": "archive note" })).await;

        assert_eq!(
            names,
            vec!["archive_note", "notes_archive"],
            "`archive_note` holds the phrase; `notes_archive` holds both words apart"
        );
        assert_eq!(total, 2);
    }

    /// The limit is applied after the order: the one row a limit of one
    /// keeps is the fullest match, not the first match in the catalog, and
    /// the total still counts every match.
    #[tokio::test]
    async fn search_limit_keeps_the_fullest_matches() {
        let control = control_over_deferred(&office_tools());

        let (names, total) =
            searched(&control, json!({ "query": "calendar event", "limit": 1 })).await;

        assert_eq!(names, vec!["calendar_create_event"]);
        assert_eq!(total, 2);
    }

    /// Words are read without regard to case, to the whitespace around and
    /// between them, to their order and to repeats.
    #[tokio::test]
    async fn search_reads_words_without_regard_to_case_spacing_order_or_repeats() {
        let control = control_over_deferred(&office_tools());

        for query in [
            "calendar event",
            "  Calendar \t EVENT\n",
            "event calendar",
            "calendar calendar event",
        ] {
            let (names, total) = searched(&control, json!({ "query": query })).await;
            assert_eq!(
                names,
                vec!["calendar_create_event", "calendar_list"],
                "query {query:?}"
            );
            assert_eq!(total, 2, "query {query:?}");
        }
    }

    /// A query that holds no word, like no query, lists every deferred tool
    /// in catalog order.
    #[tokio::test]
    async fn search_without_a_word_lists_every_deferred_tool() {
        let tools = office_tools();
        let control = control_over_deferred(&tools);
        let every_name = tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect::<Vec<_>>();

        for args in [
            json!({}),
            json!({ "query": "" }),
            json!({ "query": " \t " }),
        ] {
            let (names, total) = searched(&control, args.clone()).await;
            assert_eq!(names, every_name, "arguments {args}");
            assert_eq!(total, tools.len(), "arguments {args}");
        }
    }

    /// CONTROL: a query of one word answers the rows it answered before
    /// several words were read apart, in catalog order: the tools that hold
    /// the word in their name or description.
    #[tokio::test]
    async fn search_with_one_word_answers_the_substring_matches_in_catalog_order() {
        let control = control_over_deferred(&office_tools());

        let (names, total) = searched(&control, json!({ "query": "calendar" })).await;
        assert_eq!(names, vec!["calendar_list", "calendar_create_event"]);
        assert_eq!(total, 2);

        let (names, total) = searched(&control, json!({ "query": "ARCHIVE" })).await;
        assert_eq!(names, vec!["notes_archive", "archive_note"]);
        assert_eq!(total, 2);

        let (names, total) = searched(&control, json!({ "query": "ledger" })).await;
        assert!(names.is_empty());
        assert_eq!(total, 0);
    }
}
