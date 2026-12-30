//! Project host-selected reads into one Core session build.
//!
//! Service adapters own their immutable scope and live data binding. Core
//! owns discovery, publication, grants, review and call admission. Connect
//! never saves an approval or restores access from a catalog observation.

mod live;
pub use live::LiveCatalog;
mod grants;
pub use grants::{McpRead, McpReadRequests};
mod snapshots;
pub use snapshots::{SnapshotCatalog, SnapshotScope};
mod requirements;
use requirements::Object;
pub use requirements::{
    ConnectorNeed, PlanError, ReadIntent, ReadPlan, ReadRequirement, ReadResolver,
    UnconfiguredRead, WriteRequest, valid_member_identity,
};

use async_trait::async_trait;
use meerkat_core::tool_catalog::{TOOL_CATALOG_LOAD_NAME, TOOL_CATALOG_SEARCH_NAME};
use meerkat_core::{
    AgentToolDispatcher, DynamicToolComposite, SessionId, ToolCallView, ToolCatalogEntry, ToolDef,
    ToolDispatchContext, ToolDispatchOutcome, ToolError, ToolMutationClass, ToolResult,
    approval::review::ReviewEntrySupport,
    service::SessionBuildOptions,
    tool_grant::{GrantGatedTools, REQUEST_TOOL_GRANT_TOOL},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};
pub use toolkit_package::Id;

/// An operation and resource requested together for a service.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceAccess {
    pub operation: Id,
    pub resource: Id,
}

/// Whether a name is available for a service tool, excluding host commands.
pub fn valid_tool_name(name: &str) -> bool {
    !matches!(
        name,
        REQUEST_TOOL_GRANT_TOOL | grants::NAME | TOOL_CATALOG_LOAD_NAME | TOOL_CATALOG_SEARCH_NAME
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
    #[error("the native member profile must gate each optional read")]
    MissingMemberGate,
    #[error("expected a current binding for the declared read")]
    UnavailableRead,
    #[error("adapter name differs from the reviewed tool for this scope")]
    ReviewedNameMismatch,
    #[error("invalid operation or resource identifier")]
    InvalidScope,
    #[error("expected a nonempty set of distinct operations and model-visible tool names")]
    InvalidCatalog,
}

struct Entry {
    owner: Arc<dyn PreparedRead>,
    definition: Arc<ToolDef>,
    revision: u64,
}

impl Entry {
    fn new(owner: Arc<dyn PreparedRead>) -> Result<Self, RegistrationError> {
        let revision = owner
            .current_revision()
            .ok_or(RegistrationError::UnavailableRead)?;
        let definition = Arc::new(owner.definition());
        if !definition.audience.allows_model() || !valid_tool_name(definition.name.as_str()) {
            return Err(RegistrationError::InvalidCatalog);
        }
        Ok(Self {
            owner,
            definition,
            revision,
        })
    }

    fn live(&self) -> bool {
        self.owner.current_revision() == Some(self.revision)
    }
}

// A reservation owns its name even while unavailable. This lets Core
// reject collisions before a live binding is published or after withdrawal.
struct Reservation {
    pending: Arc<ToolDef>,
    // Shared by all sessions. Retirement can never be undone by a resolver.
    retired: OnceLock<()>,
}

enum Slot {
    Fixed(Entry),
    Reserved {
        reservation: Arc<Reservation>,
        entry: OnceLock<Entry>,
    },
}

impl Slot {
    fn get(&self) -> Option<&Entry> {
        match self {
            Self::Fixed(entry) => Some(entry),
            Self::Reserved { reservation, entry } if reservation.retired.get().is_none() => {
                entry.get()
            }
            Self::Reserved { .. } => None,
        }
    }

    fn catalog_entry(&self) -> Option<ToolCatalogEntry> {
        let (tool, callable) = match self {
            Self::Fixed(entry) => {
                return entry
                    .live()
                    .then(|| ToolCatalogEntry::session_inline(entry.definition.clone(), true));
            }
            Self::Reserved { reservation, .. } => match self.get() {
                Some(entry) => (entry.definition.clone(), entry.live()),
                None => (reservation.pending.clone(), false),
            },
        };
        Some(ToolCatalogEntry::session_inline(tool, callable))
    }
}

struct Reads {
    session: SessionId,
    entries: BTreeMap<String, Slot>,
}

/// Install a host catalog together with its native gate. The raw dispatcher
/// is private so an embedder cannot accidentally omit the gate at assembly.
/// Never reuse a gated tool name for another resource, account or purpose
/// while a grant or decision for that subject can survive.
pub struct EmbeddedConnect {
    reads: Arc<Reads>,
    gated: GrantGatedTools,
}

#[derive(Clone, PartialEq, Eq)]
enum Admission {
    Required,
    Optional {
        reviewed_name: Option<meerkat_core::types::ToolName>,
    },
}

impl EmbeddedConnect {
    /// A required operation already authorized by the host.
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

    /// Required reads only. Use a ReadPlan for optional, gated operations.
    pub fn from_operations(
        session: SessionId,
        operations: impl IntoIterator<Item = (ServiceAccess, Arc<dyn PreparedRead>)>,
    ) -> Result<Self, RegistrationError> {
        Self::register(
            session,
            operations
                .into_iter()
                .map(|(scope, owner)| (scope, owner, Admission::Required)),
        )
    }

    fn register(
        session: SessionId,
        operations: impl IntoIterator<Item = (ServiceAccess, Arc<dyn PreparedRead>, Admission)>,
    ) -> Result<Self, RegistrationError> {
        let mut entries = BTreeMap::new();
        let mut scopes = BTreeSet::new();
        let mut gated = GrantGatedTools::default();
        for (access, owner, admission) in operations {
            let entry = Entry::new(owner)?;
            let name = entry.definition.name.as_str();
            if entries.contains_key(name) || !scopes.insert(access) {
                return Err(RegistrationError::InvalidCatalog);
            }
            if let Admission::Optional { reviewed_name } = admission {
                // Compare the same definition we publish. Gate membership alone
                // cannot distinguish a permutation of two optional resources.
                if reviewed_name.is_some_and(|expected| expected != entry.definition.name) {
                    return Err(RegistrationError::ReviewedNameMismatch);
                }
                gated = gated.with_tool(name);
            }
            entries.insert(name.to_owned(), Slot::Fixed(entry));
        }
        if entries.is_empty() {
            return Err(RegistrationError::InvalidCatalog);
        }
        Ok(Self {
            reads: Arc::new(Reads { session, entries }),
            gated,
        })
    }

    /// Compose into the session before Core constructs the final catalog.
    /// Preserve any stricter host gate. A name collision must never gate
    /// an unrelated host tool in place of a declared read.
    pub fn install(self, build: &mut SessionBuildOptions) -> Result<(), RegistrationError> {
        // A dormant server may have no catalog until the next granted
        // build. Its declared aliases are still reserved.
        if build
            .mcp_servers
            .iter()
            .flat_map(|s| s.tool_names.values())
            .any(|name| self.reads.entries.contains_key(name.as_str()))
        {
            return Err(RegistrationError::InvalidCatalog);
        }
        for source in [build.host_tools.as_ref(), build.external_tools.as_ref()]
            .into_iter()
            .flatten()
        {
            if source
                .tool_catalog()
                .iter()
                .any(|entry| self.reads.entries.contains_key(entry.tool.name.as_str()))
            {
                return Err(RegistrationError::InvalidCatalog);
            }
        }
        if build.mob_member_binding.is_some() {
            // A member grant is issued against its profile. Inventing a
            // session-only gate here would leave the operator unable to
            // issue it. Core may defer names while a member is held.
            if self.gated.tools.iter().any(|name| {
                ![
                    build.grant_gated_tools.as_ref(),
                    build.grant_gated_tools_where_mounted.as_ref(),
                ]
                .into_iter()
                .flatten()
                .any(|gate| gate.tools.contains(name.as_str()))
            }) {
                return Err(RegistrationError::MissingMemberGate);
            }
        } else if !self.gated.is_empty() {
            build
                .grant_gated_tools
                .get_or_insert_default()
                .extend(&self.gated);
        }
        let reads = self.reads;
        build.host_tools = Some(match build.host_tools.take() {
            Some(existing) => Arc::new(DynamicToolComposite::new(vec![existing, reads])),
            None => reads,
        });
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl AgentToolDispatcher for Reads {
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        meerkat_core::ToolCatalogCapabilities {
            exact_catalog: true,
            may_require_catalog_control_plane: false,
        }
    }

    // Reserved names already belong to this exact catalog. Announcing
    // an unresolved source would hide errors in unrelated gate names.
    fn tool_catalog(&self) -> Arc<[ToolCatalogEntry]> {
        self.entries
            .values()
            .filter_map(Slot::catalog_entry)
            .collect::<Vec<_>>()
            .into()
    }

    fn tools(&self) -> Arc<[Arc<ToolDef>]> {
        self.entries
            .values()
            .filter_map(Slot::get)
            .filter(|e| e.live())
            .map(|e| e.definition.clone())
            .collect::<Vec<_>>()
            .into()
    }

    fn tool_mutation_class(&self, name: &str) -> ToolMutationClass {
        if self.entries.contains_key(name) {
            ToolMutationClass::ReadOnly
        } else {
            ToolMutationClass::Unknown
        }
    }

    fn review_entry_support(&self, name: &str) -> ReviewEntrySupport {
        if self.entries.contains_key(name) {
            ReviewEntrySupport::ConsumesAtEntry
        } else {
            ReviewEntrySupport::Unsupported
        }
    }

    fn execution_binding_epoch(&self, name: &str) -> u64 {
        self.entries
            .get(name)
            .and_then(Slot::get)
            .filter(|e| e.live())
            .map_or(0, |e| e.revision)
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
        let slot = self.entries.get(call.name).ok_or_else(denied)?;
        let entry = slot.get().ok_or_else(denied)?;
        let entered = context.enter_reviewed_effect(call, None)?;
        let caller = entered.as_ref().unwrap_or(context);
        if !entry.owner.permits(caller) || !entry.live() {
            return Err(denied());
        }
        let result = entry.owner.read(entry.revision, call, caller).await;
        // A host read may finish after retirement or a revision change.
        // Withhold both the returned data and any adapter error in that case.
        if !slot.get().is_some_and(Entry::live) {
            return Err(denied());
        }
        let result = result?;
        Ok(ToolResult::new(call.id.to_owned(), result.to_string(), false).into())
    }
}
