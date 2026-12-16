//! Request a host-selected read through the session's own grant host.
//! Calls to the resulting tool stay entirely on the original MCP route.

use super::{
    AgentToolDispatcher, Arc, BTreeMap, Id, Object, RegistrationError, ReviewEntrySupport,
    ServiceAccess, SessionId, ToolCallView, ToolDef, ToolDispatchContext, ToolDispatchOutcome,
    ToolError, ToolMutationClass, ToolResult, async_trait, json, valid_tool_name,
};
use meerkat_core::{
    SessionRuntimeBindings, ToolCatalogCapabilities, ToolCatalogDeferredEligibility,
    ToolCatalogEntry, ToolPlaneClass, ToolSourceKind,
    approval::decision::{DecisionId, DecisionPhase},
    tool_grant::{
        REQUEST_TOOL_GRANT_TOOL, SessionToolGrants, ToolGrantAgentRequest,
        ToolGrantAgentRequestRefusal, ToolGrantTarget,
    },
    tool_scope::GeneratedToolVisibilityOwner,
    types::ToolName,
};
use std::{
    collections::BTreeSet,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub(super) const NAME: &str = "request_connected_read";

/// A trusted host mapping for an operation already restricted by its
/// provider to the declared account and resource. The native grant covers
/// the exact server and published tool name, *all* its arguments, and no
/// sibling tool. Never derive this mapping from a model or a team file.
#[derive(Clone)]
pub struct McpRead {
    pub access: ServiceAccess,
    pub purpose: Id,
    pub server: Id,
    pub tool: String,
    /// Requested lifetime. A joined request keeps the original lifetime.
    pub duration: Duration,
}

struct Binding {
    read: McpRead,
    route: Route,
}

enum Route {
    Connected {
        catalog: Arc<dyn AgentToolDispatcher>,
        definition: Box<ToolCatalogEntry>,
        epoch: u64,
    },
    // An explicit reservation from the host. Never selected as a fallback
    // after a failed catalog lookup.
    Reserved {
        current: Arc<dyn Fn() -> bool + Send + Sync>,
        submitted: AtomicBool,
        decision: OnceLock<DecisionId>,
    },
}

enum Source {
    Connected(Arc<dyn AgentToolDispatcher>),
    Reserved(Arc<dyn Fn() -> bool + Send + Sync>),
}

impl McpRead {
    /// The exact singleton target submitted to the Core approval owner.
    pub fn target(&self) -> ToolGrantTarget {
        ToolGrantTarget::McpServer {
            server: self.server.to_string(),
            tools: Some(BTreeSet::from([ToolName::from(self.tool.as_str())])),
        }
    }

    pub fn reason(&self) -> String {
        format!(
            "{} on {} for {}",
            self.access.operation, self.access.resource, self.purpose
        )
    }

    fn resolve(&self, catalog: &dyn AgentToolDispatcher) -> Option<ToolCatalogEntry> {
        if !catalog.tool_catalog_capabilities().exact_catalog {
            return None;
        }
        let entries = catalog.tool_catalog();
        let mut matches = entries.iter().filter(|d| d.tool.name.as_str() == self.tool);
        let entry = matches.next()?;
        let def = &entry.tool;
        if entry.plane != ToolPlaneClass::Session
            || !entry.currently_callable()
            || matches!(&entry.deferred_eligibility, ToolCatalogDeferredEligibility::DeferredEligible {provenance} if def.provenance.as_ref() != Some(provenance))
            || !def.audience.allows_model()
            || matches.next().is_some()
            || !def.provenance.as_ref().is_some_and(|p| {
                p.kind == ToolSourceKind::Mcp && p.source_id.as_str() == self.server.as_str()
            })
            || catalog.tool_mutation_class(&self.tool) != ToolMutationClass::ReadOnly
        {
            return None;
        }
        Some(entry.clone())
    }
}

impl Binding {
    fn current(&self) -> bool {
        let (catalog, definition, epoch) = match &self.route {
            Route::Connected {
                catalog,
                definition,
                epoch,
            } => (catalog, definition, epoch),
            Route::Reserved { current, .. } => return current(),
        };
        self.read.resolve(catalog.as_ref()).is_some_and(|entry| {
            let def = &entry.tool;
            entry.execution == definition.execution
                && entry.deferred_eligibility == definition.deferred_eligibility
                && def.input_schema == definition.tool.input_schema
                && def.provenance == definition.tool.provenance
                && def.description == definition.tool.description
                && def.audience == definition.tool.audience
                && catalog.execution_binding_epoch(&self.read.tool) == *epoch
        })
    }
}

/// Mount beside the original router, once per session. Supply the build's
/// runtime bindings and trusted MCP catalog before grant
/// filtering. Keep server/name identities stable through decision and use.
/// When replacing a route, retire outstanding decisions and grants first.
/// The catalog check here is a preflight, never authority to execute.
pub struct McpReadRequests {
    session: SessionId,
    grants: Arc<dyn SessionToolGrants>,
    visibility: GeneratedToolVisibilityOwner,
    bindings: BTreeMap<ServiceAccess, Binding>,
    tools: Arc<[Arc<ToolDef>]>,
}

impl McpReadRequests {
    /// For a session build without a mob member subject.
    pub fn new(
        runtime: &SessionRuntimeBindings,
        catalog: Arc<dyn AgentToolDispatcher>,
        reads: Vec<McpRead>,
    ) -> Result<Self, RegistrationError> {
        let grants = runtime
            .tool_grants()
            .ok_or(RegistrationError::MissingGrantHost)?;
        Self::bind(runtime, grants.clone(), Source::Connected(catalog), reads)
    }

    /// Use the same trusted member binding and live incarnation as the build.
    /// Refuse a host that cannot scope its requests to that member.
    pub fn for_member(
        runtime: &SessionRuntimeBindings,
        member: &meerkat_core::MobMemberBinding,
        incarnation: &meerkat_core::service::LiveMobIncarnation,
        catalog: Arc<dyn AgentToolDispatcher>,
        reads: Vec<McpRead>,
    ) -> Result<Self, RegistrationError> {
        let grants = runtime
            .tool_grants()
            .and_then(|g| g.for_member(member, incarnation))
            .ok_or(RegistrationError::MissingGrantHost)?;
        Self::bind(runtime, grants, Source::Connected(catalog), reads)
    }

    /// For a standalone host that has reserved an exclusive, grant-gated
    /// server identity for one reviewed operation before the server starts.
    /// The host must enforce that mapping through startup and every call.
    /// Check the current construction through a local, nonblocking predicate.
    /// At most one submission per reservation. Reconcile a missing receipt
    /// with the decision owner before rebuilding, never retry an uncertain write.
    pub fn for_reserved_server(
        runtime: &SessionRuntimeBindings,
        read: McpRead,
        current: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Self, RegistrationError> {
        let grants = runtime
            .tool_grants()
            .ok_or(RegistrationError::MissingGrantHost)?;
        Self::bind(
            runtime,
            grants.clone(),
            Source::Reserved(Arc::new(current)),
            vec![read],
        )
    }

    /// Correlate a host decision with the reservation request on this
    /// build. This observation conveys no authority to attach or call.
    pub fn requested_reservation(&self, decision: &DecisionId) -> bool {
        self.bindings.values().any(|b| {
            matches!(&b.route, Route::Reserved {decision: id, ..}
            if id.get() == Some(decision))
        })
    }

    fn bind(
        runtime: &SessionRuntimeBindings,
        grants: Arc<dyn SessionToolGrants>,
        source: Source,
        reads: Vec<McpRead>,
    ) -> Result<Self, RegistrationError> {
        let invalid = RegistrationError::InvalidCatalog;
        let mut bindings = BTreeMap::new();
        let mut names = BTreeSet::new();
        if reads.is_empty() {
            return Err(invalid);
        }
        for read in reads {
            if !valid_tool_name(&read.tool)
                || read.tool == REQUEST_TOOL_GRANT_TOOL
                || !names.insert(read.tool.clone())
                || bindings.contains_key(&read.access)
                || read.duration.as_millis() == 0
                || read.duration.as_millis() > u128::from(u64::MAX)
                || !read.duration.subsec_nanos().is_multiple_of(1_000_000)
            {
                return Err(invalid);
            }
            let route = match &source {
                Source::Connected(catalog) => {
                    let epoch = catalog.execution_binding_epoch(&read.tool);
                    let definition = read
                        .resolve(catalog.as_ref())
                        .ok_or(RegistrationError::UnavailableRead)?;
                    Route::Connected {
                        catalog: catalog.clone(),
                        definition: Box::new(definition),
                        epoch,
                    }
                }
                Source::Reserved(current) => Route::Reserved {
                    current: current.clone(),
                    submitted: AtomicBool::new(false),
                    decision: OnceLock::new(),
                },
            };
            let binding = Binding { read, route };
            if matches!(&binding.route, Route::Connected { .. }) && !binding.current() {
                return Err(RegistrationError::UnavailableRead);
            }
            bindings.insert(binding.read.access.clone(), binding);
        }
        let scopes = bindings
            .keys()
            .map(|s| format!("{} on {}", s.operation, s.resource))
            .collect::<Vec<_>>()
            .join(", ");
        let tool = ToolDef::new(
            NAME,
            format!(
                "Ask for operator review of a host-provided read. Wait for the named tool to appear before using it. Supported scopes are {scopes}."
            ),
            json!({"type":"object","properties":{"operation":{"type":"string"},"resource":{"type":"string"}},
                "required":["operation","resource"],"additionalProperties":false}),
        );
        Ok(Self {
            session: runtime.session_id().clone(),
            visibility: runtime.tool_visibility_owner().clone(),
            grants,
            bindings,
            tools: Arc::from([Arc::new(tool)]),
        })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for McpReadRequests {
    fn tool_catalog_capabilities(&self) -> ToolCatalogCapabilities {
        ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.tools.clone()
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if name == NAME {
            ToolMutationClass::Mutating
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if name == NAME {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }

    async fn dispatch(&self, call: ToolCallView<'_>) -> Result<ToolDispatchOutcome, ToolError> {
        Err(ToolError::access_denied(call.name))
    }

    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<ToolDispatchOutcome, ToolError> {
        let denied = || ToolError::access_denied(call.name);
        if call.name != NAME {
            return Err(ToolError::not_found(call.name));
        }
        if context.origin_session_id() != Some(&self.session) || call.id.trim().is_empty() {
            return Err(denied());
        }
        let run_id = context.run_id().ok_or_else(denied)?;
        let Object(scope) = call
            .parse_args::<Object<ServiceAccess>>()
            .map_err(|_| ToolError::invalid_arguments(NAME, "expected operation and resource"))?;
        let binding = self
            .bindings
            .get(&scope)
            .filter(|b| b.current())
            .ok_or_else(denied)?;
        let read = &binding.read;
        if !self
            .visibility
            .visibility_state()
            .is_ok_and(|state| state.tool_grant_gates_server(read.server.as_str()))
        {
            return Err(denied());
        }
        let target = read.target();
        let reason = read.reason();
        let _entered = context.enter_reviewed_effect(call, None)?;
        if let Route::Reserved {
            submitted,
            decision,
            ..
        } = &binding.route
            && submitted.swap(true, Ordering::AcqRel)
        {
            let id = decision.get().ok_or_else(|| {
                ToolError::execution_failed("Check the original request with the host.")
            })?;
            return Ok(ToolResult::new(
                call.id.to_owned(),
                json!({
                    "status":"already_requested", "request_id":id.as_str(), "tool":read.tool
                })
                .to_string(),
                false,
            )
            .into());
        }
        let receipt = self
            .grants
            .request_grant(ToolGrantAgentRequest {
                target: &target,
                duration: read.duration,
                reason: Some(&reason),
                run_id,
                call_id: call.id,
            })
            .await
            .map_err(|e| match e {
                ToolGrantAgentRequestRefusal::NotTaken
                | ToolGrantAgentRequestRefusal::Invalid(_) => denied(),
                _ => ToolError::execution_failed("Could not confirm request. Check with the host."),
            })?;
        if let Route::Reserved { decision, .. } = &binding.route {
            decision
                .set(receipt.decision_id.clone())
                .map_err(|_| denied())?;
        }
        // Executed is a historical decision. Expiry and revocation still
        // apply, and only Core can surface the tool in the current catalog.
        let status = match receipt.phase {
            DecisionPhase::Open | DecisionPhase::Approved => "requested",
            DecisionPhase::Executed => "issued",
            _ => "declined",
        };
        Ok(ToolResult::new(
            call.id.to_owned(),
            json!({
                "status":status, "phase":receipt.phase.as_str(), "deadline_at_ms":receipt.deadline_at_ms, "request_id":receipt.decision_id.as_str(),
                "grant_id":receipt.grant_id.to_string(), "duration_ms":receipt.duration_ms,
                "joined":receipt.joined, "tool":read.tool,
            })
            .to_string(),
            false,
        )
        .into())
    }
}
