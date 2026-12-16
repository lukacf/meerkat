//! In-process projection of pre-authorized, read-only service operations.
//!
//! Mount one dispatcher per session. Give it only operations the host has
//! explicitly made requestable in that session. Resolve visible/deferred
//! tools in Core first. Never use a filtered catalog miss as permission to
//! mount an alternative. This path installs no software and grants no rights.
//!
//! A request stages a scope. Only the agent's next catalog poll publishes it.
//! Publication here describes this leaf, not what won precedence or passed
//! filters in the final model catalog. The ordinary named call goes through
//! Core review and the live owner again, even after publication.

pub use crate::binding::ServiceAccess;
use async_trait::async_trait;
use meerkat_core::tool_catalog::{TOOL_CATALOG_LOAD_NAME, TOOL_CATALOG_SEARCH_NAME};
use meerkat_core::{
    AgentToolDispatcher, ExternalToolUpdate, SessionId, ToolCallView, ToolDef, ToolDispatchContext,
    ToolDispatchOutcome, ToolError, ToolMutationClass, ToolResult,
    approval::review::ReviewEntrySupport,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
pub use toolkit_package::Id;
use uuid::Uuid;

const REQUEST: &str = "tools_request";
const STATUS: &str = "tools_status";

/// A trusted host leaf bound to exactly one account, operation and resource.
///
/// Definition and scope are fixed at registration. The host owns credentials,
/// policy, generation and requester checks. Never accept overrides of those
/// from business arguments. Use a different interface for writes or setup.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait PreparedRead: Send + Sync {
    fn definition(&self) -> ToolDef;

    /// Current host binding, absent on revocation or uncertainty. Advance on
    /// any change (including revoke and regrant). Never recycle a revision.
    fn current_revision(&self) -> Option<u64>;

    /// Check the trusted caller against the actual policy owner. This and
    /// revision lookup must be local, side-effect free and nonblocking.
    fn permits(&self, context: &ToolDispatchContext) -> bool;

    /// Validate business arguments and perform the scoped read. At the
    /// actual point of use pin the supplied revision or refuse the call.
    async fn read(
        &self,
        revision: u64,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<Value, ToolError>;
}

#[derive(Debug, thiserror::Error)]
pub enum RegistrationError {
    #[error("invalid operation or resource identifier")]
    InvalidScope,
    #[error("expected a nonempty set of distinct operations and model-visible tool names")]
    InvalidCatalog,
}

#[derive(Clone, Copy)]
struct Projection {
    id: Uuid,
    revision: u64,
    published: bool,
}

struct Entry {
    definition: Arc<ToolDef>,
    owner: Arc<dyn PreparedRead>,
    // One slot per registered scope. Retries coalesce without an ever-growing
    // ledger of model-generated call ids. No host code runs under this lock.
    projection: Mutex<Option<Projection>>,
}

impl Entry {
    fn current(&self) -> Option<Projection> {
        let snapshot = (*self.projection.lock().ok()?)?;
        (self.owner.current_revision() == Some(snapshot.revision)).then_some(snapshot)
    }

    fn stage(&self, context: &ToolDispatchContext) -> Option<Projection> {
        let revision = self.owner.current_revision()?;
        if !self.owner.permits(context) || self.owner.current_revision() != Some(revision) {
            return None;
        }
        let mut slot = self.projection.lock().ok()?;
        if let Some(existing) = *slot {
            if existing.revision == revision {
                return Some(existing);
            }
            if existing.revision > revision {
                return None;
            }
        }
        let staged = Projection {
            id: Uuid::new_v4(),
            revision,
            published: false,
        };
        *slot = Some(staged);
        Some(staged)
    }

    fn report(&self, projection: Projection) -> Value {
        json!({
            "request_id": projection.id,
            "status": if projection.published { "published" } else { "staged" },
            "tool": self.definition.name,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusQuery {
    request_id: Uuid,
}

/// A session-local Core dispatcher. Dropping it forgets projections. On
/// restore the host builds it again from current authority and asks anew.
pub struct EmbeddedConnect {
    session: SessionId,
    controls: [Arc<ToolDef>; 2],
    entries: BTreeMap<ServiceAccess, Entry>,
    names: BTreeMap<String, ServiceAccess>,
}

impl EmbeddedConnect {
    pub fn new(
        session: SessionId,
        operation: impl Into<String>,
        resource: impl Into<String>,
        adapter: Arc<dyn PreparedRead>,
    ) -> Result<Self, RegistrationError> {
        let access = ServiceAccess {
            operation: Id::new(operation).map_err(|_| RegistrationError::InvalidScope)?,
            resource: Id::new(resource).map_err(|_| RegistrationError::InvalidScope)?,
        };
        Self::from_operations(session, [(access, adapter)])
    }

    /// Supply a small host-selected shortlist. Every scope identifier is
    /// listed in the request description for the lifetime of the session.
    /// Use opaque aliases for resources whose real names are private.
    pub fn from_operations(
        session: SessionId,
        operations: impl IntoIterator<Item = (ServiceAccess, Arc<dyn PreparedRead>)>,
    ) -> Result<Self, RegistrationError> {
        let mut entries = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (scope, owner) in operations {
            let definition = Arc::new(owner.definition());
            let name = definition.name.as_str();
            if !definition.audience.allows_model()
                || matches!(
                    name,
                    REQUEST | STATUS | TOOL_CATALOG_LOAD_NAME | TOOL_CATALOG_SEARCH_NAME
                )
                || name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || names.insert(name.to_owned(), scope.clone()).is_some()
                || entries.contains_key(&scope)
            {
                return Err(RegistrationError::InvalidCatalog);
            }
            entries.insert(
                scope,
                Entry {
                    definition,
                    owner,
                    projection: Mutex::new(None),
                },
            );
        }
        if entries.is_empty() {
            return Err(RegistrationError::InvalidCatalog);
        }
        let scopes = entries
            .keys()
            .map(|s| format!("{} on {}", s.operation, s.resource))
            .collect::<Vec<_>>()
            .join(", ");
        let controls = [
            Arc::new(ToolDef::new(
                REQUEST,
                format!(
                    "Request an existing read tool. Use its name once it appears in your tools. Supported scopes are {scopes}."
                ),
                json!({"type":"object","properties":{"operation":{"type":"string"},"resource":{"type":"string"}},
                    "required":["operation","resource"],"additionalProperties":false}),
            )),
            Arc::new(ToolDef::new(
                STATUS,
                "Check a read tool request. A published tool can still be filtered by the host.",
                json!({"type":"object","properties":{"request_id":{"type":"string"}},
                    "required":["request_id"],"additionalProperties":false}),
            )),
        ];
        Ok(Self {
            session,
            controls,
            entries,
            names,
        })
    }

    fn named(&self, name: &str) -> Option<&Entry> {
        self.entries.get(self.names.get(name)?)
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for EmbeddedConnect {
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        // Every winner is unique and inline. Preserve the deferred catalog
        // of sibling dispatchers when composed through Core's ToolGateway.
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.controls
            .iter()
            .cloned()
            .chain(self.entries.values().filter_map(|e| {
                e.current()
                    .filter(|p| p.published)
                    .map(|_| e.definition.clone())
            }))
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if matches!(name, REQUEST | STATUS) || self.named(name).is_some() {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if self.tool_mutation_class(name) == ToolMutationClass::ReadOnly {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }

    fn execution_binding_epoch(&self, name: &str) -> u64 {
        self.named(name)
            .and_then(Entry::current)
            .filter(|p| p.published)
            .map_or(0, |p| p.revision)
    }

    async fn poll_external_updates(&self) -> ExternalToolUpdate {
        for entry in self.entries.values() {
            if let Ok(mut slot) = entry.projection.lock()
                && let Some(projection) = slot.as_mut()
            {
                projection.published = true;
            }
        }
        ExternalToolUpdate::default()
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
        if context.origin_session_id() != Some(&self.session) {
            return Err(denied());
        }
        let invalid = |_| ToolError::invalid_arguments(call.name, "invalid request fields");
        let result = match call.name {
            REQUEST => {
                let scope = call.parse_args::<ServiceAccess>().map_err(invalid)?;
                let entry = self.entries.get(&scope).ok_or_else(denied)?;
                let entered = context.enter_reviewed_effect(call, None)?;
                entry.report(
                    entry
                        .stage(entered.as_ref().unwrap_or(context))
                        .ok_or_else(denied)?,
                )
            }
            STATUS => {
                let query = call.parse_args::<StatusQuery>().map_err(invalid)?;
                let entered = context.enter_reviewed_effect(call, None)?;
                self.entries
                    .values()
                    .find_map(|entry| {
                        let p = entry.current()?;
                        (p.id == query.request_id
                            && entry.owner.permits(entered.as_ref().unwrap_or(context)))
                        .then(|| entry.report(p))
                    })
                    .ok_or_else(denied)?
            }
            name => {
                let entry = self.named(name).ok_or_else(denied)?;
                let p = entry.current().filter(|p| p.published).ok_or_else(denied)?;
                let entered = context.enter_reviewed_effect(call, None)?;
                let context = entered.as_ref().unwrap_or(context);
                if !entry.owner.permits(context)
                    || entry.owner.current_revision() != Some(p.revision)
                {
                    return Err(denied());
                }
                entry.owner.read(p.revision, call, context).await?
            }
        };
        Ok(ToolResult::new(call.id.to_owned(), result.to_string(), false).into())
    }
}
