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
    tool_grant::{
        REQUEST_TOOL_GRANT_TOOL, SessionToolGrants, ToolGrantAgentRequest,
        ToolGrantAgentRequestRefusal, ToolGrantTarget,
    },
    tool_scope::GeneratedToolVisibilityOwner,
    types::ToolName,
};
use std::{collections::BTreeSet, time::Duration};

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
    Configured,
}

impl McpRead {
    /// The exact singleton target submitted to the Core approval owner.
    pub fn target(&self) -> ToolGrantTarget {
        Self::target_for(&self.server, &self.tool)
    }

    /// The same singleton target for hosts issuing an operator grant.
    pub fn target_for(server: &Id, tool: &str) -> ToolGrantTarget {
        ToolGrantTarget::McpServer {
            server: server.to_string(),
            tools: Some(BTreeSet::from([ToolName::from(tool)])),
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
            Route::Configured => return true,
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
        Self::bind(runtime, grants.clone(), Some(catalog), reads)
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
        Self::bind(runtime, grants, Some(catalog), reads)
    }

    /// Map trusted, preconfigured server operations for a standalone
    /// session. The host supplies stable names and enforces the declared
    /// read scope at the provider. Use only when no live catalog is needed
    /// to establish that mapping, never to retry failed connected validation.
    /// The factory owns startup under the grant at the next build.
    pub fn configured(
        runtime: &SessionRuntimeBindings,
        reads: Vec<McpRead>,
    ) -> Result<Self, RegistrationError> {
        let grants = runtime
            .tool_grants()
            .ok_or(RegistrationError::MissingGrantHost)?;
        Self::bind(runtime, grants.clone(), None, reads)
    }

    fn bind(
        runtime: &SessionRuntimeBindings,
        grants: Arc<dyn SessionToolGrants>,
        source: Option<Arc<dyn AgentToolDispatcher>>,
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
                Some(catalog) => {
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
                None => Route::Configured,
            };
            let binding = Binding { read, route };
            if !binding.current() {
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
        // A receipt describes the decision only. Core rechecks the
        // actual grant and the final catalog independently at call time.
        Ok(ToolResult::new(
            call.id.to_owned(),
            json!({
                "phase":receipt.phase.as_str(), "deadline_at_ms":receipt.deadline_at_ms, "request_id":receipt.decision_id.as_str(),
                "grant_id":receipt.grant_id.to_string(), "duration_ms":receipt.duration_ms,
                "joined":receipt.joined, "tool":read.tool,
            })
            .to_string(),
            false,
        )
        .into())
    }
}
