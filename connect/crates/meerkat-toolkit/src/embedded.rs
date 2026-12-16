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

mod grants;
pub use grants::{McpRead, McpReadRequests};
mod recovery;
pub use recovery::RecoveryError;
mod snapshots;
pub use snapshots::{SnapshotCatalog, SnapshotScope};
mod requirements;
use requirements::Object;
pub use requirements::{
    PlanError, ReadIntent, ReadPlan, ReadRequirement, ReadResolver, valid_member_identity,
};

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
pub use toolkit_store::{SqliteStore, ToolkitStore};
use uuid::Uuid;

const REQUEST: &str = "tools_request";
const STATUS: &str = "tools_status";

fn valid_tool_name(name: &str) -> bool {
    !matches!(
        name,
        REQUEST | STATUS | grants::NAME | TOOL_CATALOG_LOAD_NAME | TOOL_CATALOG_SEARCH_NAME
    ) && (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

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
    #[error("the runtime cannot hold grant requests for this subject")]
    MissingGrantHost,
    #[error("expected an exact catalog with a callable, model-visible read from this MCP server")]
    UnavailableRead,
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

enum Exposure {
    Direct,
    Required(u64),
    Review(Id),
}

/// A session-local proposal for the host's approval owner. Only the exact
/// dispatcher that surfaced a proposal can settle it. Nothing in this value
/// authorizes a read. The owner retains the account and its durable decision.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRead {
    pub call_id: String,
    pub session: SessionId,
    pub access: ServiceAccess,
    pub purpose: Id,
    pub request_id: Uuid,
    pub requester: Option<meerkat_core::TurnRequester>,
    pub run_id: Option<meerkat_core::RunId>,
    pub round: Option<u64>,
}

/// An approval must reference the owner's actual live binding generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ReviewDecision {
    Approve { revision: u64 },
    Deny,
}

#[derive(Clone)]
enum Slot {
    Pending(Arc<PendingRead>),
    Denied(Arc<PendingRead>),
    Stale(Arc<PendingRead>),
    Bound(Projection, Option<Arc<PendingRead>>),
}

impl Slot {
    fn receipt(&self) -> (Uuid, &'static str) {
        match self {
            Self::Pending(p) => (p.request_id, "pending_review"),
            Self::Stale(p) => (p.request_id, "stale"),
            Self::Denied(p) => (p.request_id, "denied"),
            Self::Bound(p, _) => (p.id, if p.published { "published" } else { "staged" }),
        }
    }

    fn belongs_to(&self, context: &ToolDispatchContext) -> bool {
        match self {
            Self::Pending(p) | Self::Denied(p) | Self::Stale(p) | Self::Bound(_, Some(p)) => {
                p.requester.as_ref() == context.requester()
            }
            Self::Bound(_, None) => true,
        }
    }
}

struct Entry {
    exposure: Exposure,
    definition: Arc<ToolDef>,
    owner: Arc<dyn PreparedRead>,
    // One slot per registered scope. Retries coalesce without an ever-growing
    // ledger of model-generated call ids. No host code runs under this lock.
    projection: Mutex<Option<Slot>>,
}

impl Entry {
    fn requestable(&self) -> bool {
        !matches!(self.exposure, Exposure::Required(_))
    }

    fn snapshot(&self) -> Option<Slot> {
        let slot = self.projection.lock().ok()?.clone()?;
        if let Slot::Bound(p, _) = slot
            && self.owner.current_revision() != Some(p.revision)
        {
            return None;
        }
        Some(slot)
    }

    fn current(&self) -> Option<Projection> {
        match self.snapshot()? {
            Slot::Bound(p, _) => Some(p),
            _ => None,
        }
    }

    fn stage(
        &self,
        access: ServiceAccess,
        call_id: &str,
        context: &ToolDispatchContext,
    ) -> Option<Slot> {
        if !self.owner.permits(context) {
            return None;
        }
        // Coalesce before consulting the adapter. A pending review can
        // become bound while a concurrent caller observes the old revision.
        // Only replace a stale binding we actually saw before that lookup.
        let observed = match self.projection.lock().ok()?.as_ref() {
            Some(old) if !old.belongs_to(context) => return None,
            Some(old @ (Slot::Pending(_) | Slot::Denied(_) | Slot::Stale(_))) => {
                return Some(old.clone());
            }
            Some(Slot::Bound(p, _)) => Some(p.id),
            None => None,
        };
        let revision = self.owner.current_revision();
        let mut slot = self.projection.lock().ok()?;
        match slot.as_ref() {
            Some(old) if !old.belongs_to(context) => return None,
            Some(Slot::Bound(existing, _)) if revision == Some(existing.revision) => {
                return slot.clone();
            }
            Some(Slot::Bound(existing, _))
                if observed != Some(existing.id)
                    || revision.is_some_and(|r| r < existing.revision) =>
            {
                return None;
            }
            Some(Slot::Pending(_) | Slot::Denied(_) | Slot::Stale(_)) => return slot.clone(),
            _ => {}
        }
        *slot = Some(match &self.exposure {
            Exposure::Required(_) => return None,
            Exposure::Review(purpose) => Slot::Pending(Arc::new(PendingRead {
                call_id: call_id.to_owned(),
                session: context.origin_session_id()?.clone(),
                access,
                purpose: purpose.clone(),
                request_id: Uuid::new_v4(),
                requester: context.requester().cloned(),
                run_id: context.run_id().cloned(),
                round: context.round(),
            })),
            Exposure::Direct => Slot::Bound(
                Projection {
                    id: Uuid::new_v4(),
                    revision: revision?,
                    published: false,
                },
                None,
            ),
        });
        slot.clone()
    }

    fn report(&self, slot: Slot) -> Value {
        let (request_id, status) = slot.receipt();
        match slot {
            Slot::Bound(_, _) => {
                json!({"request_id": request_id, "status": status, "tool": self.definition.name})
            }
            _ => json!({"request_id": request_id, "status": status}),
        }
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
    plan_identity: Option<(Id, Id)>,
    reviews: Option<recovery::Journal>,
    session: SessionId,
    controls: Vec<Arc<ToolDef>>,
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
        Self::register(
            session,
            operations
                .into_iter()
                .map(|(scope, owner)| (scope, owner, Exposure::Direct)),
        )
    }

    fn register(
        session: SessionId,
        operations: impl IntoIterator<Item = (ServiceAccess, Arc<dyn PreparedRead>, Exposure)>,
    ) -> Result<Self, RegistrationError> {
        let mut entries = BTreeMap::new();
        let mut names = BTreeMap::new();
        for (scope, owner, exposure) in operations {
            let definition = Arc::new(owner.definition());
            let name = definition.name.as_str();
            if !definition.audience.allows_model()
                || !valid_tool_name(name)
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
                    projection: Mutex::new(match exposure {
                        Exposure::Required(revision) => Some(Slot::Bound(
                            Projection {
                                id: Uuid::new_v4(),
                                revision,
                                published: true,
                            },
                            None,
                        )),
                        _ => None,
                    }),
                    exposure,
                },
            );
        }
        if entries.is_empty() {
            return Err(RegistrationError::InvalidCatalog);
        }
        let scopes = entries
            .iter()
            .filter(|(_, entry)| entry.requestable())
            .map(|(s, _)| format!("{} on {}", s.operation, s.resource))
            .collect::<Vec<_>>()
            .join(", ");
        let controls = if scopes.is_empty() {
            Vec::new()
        } else {
            vec![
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
            ]
        };
        Ok(Self {
            session,
            plan_identity: None,
            reviews: None,
            controls,
            entries,
            names,
        })
    }

    /// Snapshot outstanding requests without consuming them. Relay these to
    /// the host's existing operator surface outside the agent dispatch.
    pub fn pending_reviews(&self) -> Vec<PendingRead> {
        self.entries
            .values()
            .filter_map(|entry| {
                if let Some(Slot::Pending(p)) = entry.projection.lock().ok()?.as_ref() {
                    Some(p.as_ref().clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// Called only by the host after checking its own approval record.
    /// False means stale, mismatched or already settled. Granting elsewhere
    /// cannot publish the tool without this acknowledgment and a catalog poll.
    #[must_use]
    pub fn settle_review(&self, pending: &PendingRead, decision: ReviewDecision) -> bool {
        if self.reviews.is_some() {
            return false;
        }
        let Some(entry) = self.entries.get(&pending.access) else {
            return false;
        };
        if let ReviewDecision::Approve { revision } = decision
            && entry.owner.current_revision() != Some(revision)
        {
            return false;
        }
        let Ok(mut slot) = entry.projection.lock() else {
            return false;
        };
        let Some(Slot::Pending(original)) = slot.as_ref() else {
            return false;
        };
        if original.as_ref() != pending {
            return false;
        }
        *slot = Some(match decision {
            ReviewDecision::Deny => Slot::Denied(original.clone()),
            ReviewDecision::Approve { revision } => Slot::Bound(
                Projection {
                    id: pending.request_id,
                    revision,
                    published: false,
                },
                Some(original.clone()),
            ),
        });
        true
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
        if name == REQUEST && !self.controls.is_empty() && self.reviews.is_some() {
            // Persisting a proposal writes outside the session even if the
            // service behind it is a read. Respect Core's read-only filter.
            return ToolMutationClass::Mutating;
        }
        if (!self.controls.is_empty() && matches!(name, REQUEST | STATUS))
            || self.named(name).is_some()
        {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if self.tool_mutation_class(name) != ToolMutationClass::Unknown {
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
                && let Some(Slot::Bound(projection, _)) = slot.as_mut()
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
                let Object(scope) = call
                    .parse_args::<Object<ServiceAccess>>()
                    .map_err(invalid)?;
                let entry = self
                    .entries
                    .get(&scope)
                    .filter(|e| e.requestable())
                    .ok_or_else(denied)?;
                let entered = context.enter_reviewed_effect(call, None)?;
                let caller = entered.as_ref().unwrap_or(context);
                let proposal = if let Some(journal) = &self.reviews {
                    if !entry.owner.permits(caller) {
                        return Err(denied());
                    }
                    journal
                        .request(entry, scope, call.id, caller)
                        .await
                        .map_err(|_| {
                            ToolError::execution_failed(
                                "Cannot confirm the read request. Reconcile with the host.",
                            )
                        })?
                } else {
                    entry.stage(scope, call.id, caller)
                };
                entry.report(proposal.ok_or_else(denied)?)
            }
            STATUS => {
                let Object(query) = call.parse_args::<Object<StatusQuery>>().map_err(invalid)?;
                let entered = context.enter_reviewed_effect(call, None)?;
                self.entries
                    .values()
                    .filter(|e| e.requestable())
                    .find_map(|entry| {
                        let p = entry.snapshot()?;
                        (p.receipt().0 == query.request_id
                            && p.belongs_to(context)
                            && entry.owner.permits(entered.as_ref().unwrap_or(context)))
                        .then(|| entry.report(p))
                    })
                    .ok_or_else(denied)?
            }
            name => {
                let entry = self.named(name).ok_or_else(denied)?;
                let snapshot = entry
                    .snapshot()
                    .filter(|p| p.belongs_to(context))
                    .ok_or_else(denied)?;
                let Slot::Bound(p, _) = snapshot else {
                    return Err(denied());
                };
                if !p.published {
                    return Err(denied());
                }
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
