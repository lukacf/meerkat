use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use strum::IntoEnumIterator;

use crate::service::ClaimWrite;
use crate::store::WorkGraphEventFilter;
use crate::targets::{CreateWorkItemWithTargets, UpdateWorkItemWithTargets};
use crate::types::{
    AddEvidenceRequest, AttentionReassignRequest, ClaimWorkItemRequest, CloseWorkItemRequest,
    LinkWorkItemsRequest, PolicyEscalateRequest, ReadyWorkFilter, ReleaseWorkItemRequest,
    WorkGraphSnapshotFilter, WorkItemFilter, WorkItemId, WorkNamespace,
};
use crate::{WorkGraphError, WorkGraphFeedFilter, WorkGraphService};

mod evidence_page;
mod links;
#[cfg(test)]
mod mutation_class_rows;
#[cfg(test)]
mod order_rows;
mod orders;
mod receipt;
mod register;
#[cfg(test)]
mod register_rows;
#[cfg(test)]
mod register_surface_rows;
mod summary;

pub(crate) use links::LinkScope;
use receipt::view_mutation_answer;
pub(crate) use receipt::{Change, MutationAnswer, mutation_answer};

pub use orders::{
    WorkOrderAcceptArgs, WorkOrderCloseArgs, WorkOrderDeclineArgs, WorkOrderGetArgs,
    WorkOrderListAnswer, WorkOrderMemberAcceptor, WorkOrderOfferArgs, WorkOrderPageResult,
    WorkOrderPendingArgs, WorkOrderReadResult, WorkOrderRow, WorkOrderRowsResult,
    WorkOrderSeverArgs, WorkOrderToolContract, WorkOrderToolError, WorkOrderWithdrawArgs,
    WorkOrderWriteAnswer, handle_work_order_tools_call, work_order_tool_names,
    work_order_tools_list,
};
pub use register::{
    WorkRegisterAnswerArgs, WorkRegisterBindDeciderArgs, WorkRegisterDelegateArgs,
    WorkRegisterDeleteArgs, WorkRegisterExceptionArg, WorkRegisterNameArgs, WorkRegisterOpenArgs,
    WorkRegisterProposeArgs, WorkRegisterReadArgs, WorkRegisterRevokeArgs, WorkRegisterRuleArgs,
    WorkRegisterSourceProposalArgs, WorkRegisterSpendArgs, WorkRegisterSuccessionArgs,
    WorkRegisterTakeOverArgs, WorkRegisterToolContract, WorkRegisterToolError,
    WorkRegisterWriteAnswer, handle_work_register_tools_call, work_register_tool_names,
    work_register_tools_list,
};

/// Typed tool-facing error class for WorkGraph operations.
///
/// This is the closed set of semantic error outcomes a WorkGraph tool call can
/// surface. It is derived directly from [`WorkGraphError`] (the canonical domain
/// error) in `map_error`, never re-parsed from text, and serializes to the
/// stable `snake_case` wire codes consumed by SDKs. Surfaces map this typed code
/// onto their own transport numbering (e.g. JSON-RPC) with an exhaustive match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkGraphToolErrorCode {
    InvalidArguments,
    NotFound,
    CapabilityUnavailable,
    Conflict,
    InvalidTransition,
    StoreError,
    InternalError,
    /// The write was valid and was not made: what it owes the attention
    /// weighing ledger could not be recorded. Nothing was committed; the
    /// same operation may be asked again later.
    AttentionMarkNotMade,
    /// The commit call of the write failed and whether the write was
    /// committed is not known. Read the item again before asking again.
    CommitNotKnown,
}

impl WorkGraphToolErrorCode {
    /// Stable wire/display token for this error class (matches the `snake_case`
    /// serde representation). For human-readable messages and logs only — never
    /// parse this back into a decision.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidArguments => "invalid_arguments",
            Self::NotFound => "not_found",
            Self::CapabilityUnavailable => "capability_unavailable",
            Self::Conflict => "conflict",
            Self::InvalidTransition => "invalid_transition",
            Self::StoreError => "store_error",
            Self::InternalError => "internal_error",
            Self::AttentionMarkNotMade => "attention_mark_not_made",
            Self::CommitNotKnown => "commit_not_known",
        }
    }
}

impl std::fmt::Display for WorkGraphToolErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkGraphToolError {
    pub code: WorkGraphToolErrorCode,
    pub message: String,
}

impl WorkGraphToolError {
    fn new(code: WorkGraphToolErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Closed catalog of WorkGraph tool operations.
///
/// The iteration order of [`strum::EnumIter`] is declaration order, so the
/// variant list below IS the catalog — there is no parallel hand-maintained
/// `ALL` slice to drift. Adding a variant automatically extends the advertised
/// tool list and the dispatch surface, and the compiler forces the exhaustive
/// `name()`/`description()`/`schema()` matches (and the dispatch match in
/// the attention-scoped dispatcher) to acknowledge it.
///
/// This is the catalog as first released: a tool this crate adds later and
/// a host serves is described by [`WorkGraphHostedToolContract`] and appears
/// only in the offered lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter)]
pub enum WorkGraphToolContract {
    Create,
    Get,
    List,
    Ready,
    Snapshot,
    Events,
    Claim,
    Release,
    Update,
    PolicyEscalate,
    Block,
    Close,
    Link,
    AddEvidence,
    AttentionReassign,
}

// What every tool that writes an item says of its answer.
macro_rules! with_receipt {
    ($what:literal) => {
        concat!(
            $what,
            " Answers a short receipt (the item's id, its revision, status and owner after the write, when it was written, what changed, and seq, the sequence of the write's event: pass the revision as the next write's expected_revision, and workgraph_events after seq reads what happened since) or, with answer: \"full\", the whole item as workgraph_get reads it (if it carries targets_not_read beside the item, the write happened and the item's targets could not be read after it: read the item, do not repeat the write). A call that names no answer gets the receipt from an agent's tool call and the whole item from a host's direct call."
        )
    };
}

impl WorkGraphToolContract {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Create => "workgraph_create",
            Self::Get => "workgraph_get",
            Self::List => "workgraph_list",
            Self::Ready => "workgraph_ready",
            Self::Snapshot => "workgraph_snapshot",
            Self::Events => "workgraph_events",
            Self::Claim => "workgraph_claim",
            Self::Release => "workgraph_release",
            Self::Update => "workgraph_update",
            Self::PolicyEscalate => "workgraph_policy_escalate",
            Self::Block => "workgraph_block",
            Self::Close => "workgraph_close",
            Self::Link => "workgraph_link",
            Self::AddEvidence => "workgraph_add_evidence",
            Self::AttentionReassign => "workgraph_attention_reassign",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Create => with_receipt!("Create a durable WorkGraph item."),
            Self::Get => {
                "Read one WorkGraph item in full. An explicit evidence_limit instead returns a page of its newest evidence, or with evidence_order \"oldest_first\" a page from its first evidence on; pass evidence_page.next_cursor as evidence_cursor with evidence_limit (and the same evidence_order) to continue. include_links: true adds the item's links with each linked item's status, owner, due time, evidence count and readiness (for a parent, its checklist)."
            }
            Self::List => {
                "List WorkGraph items, most recently updated first. A result that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`. Answers one short row for each item, as `rows` (id, title, status, priority, owner, revision, due_at, finish_by, labels, evidence_count, created_at, updated_at) or, with answer: \"full\", the whole items as `items`. A call that names no answer gets the rows from an agent's tool call and the whole items from a host's direct call. Read one item whole with workgraph_get."
            }
            Self::Ready => {
                "List ready, claimable WorkGraph items by priority (highest first), then age (oldest first). A result that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`. Answers one short row for each item, as `rows` (id, title, status, priority, owner, revision, due_at, finish_by, labels, evidence_count, created_at, updated_at) or, with answer: \"full\", the whole items as `items`. A call that names no answer gets the rows from an agent's tool call and the whole items from a host's direct call. Read one item whole with workgraph_get."
            }
            Self::Snapshot => {
                "Read a WorkGraph observability snapshot, most recently updated items first. A snapshot that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`."
            }
            Self::Events => {
                "Read WorkGraph event history in sequence order. A result that ends early has `truncated: true` and a `next_after_seq` to pass back as `after_seq`. Each event names its `actor`, the caller that wrote it, when the host knew one. `exclude_own: true` leaves out the events you wrote yourself; `labels` keeps only the events of items that carried every named label before the event or after it, so the event that takes a label off an item is still in that label's feed. With either of the two, one call reads a bounded stretch of the history: its result can say `truncated: true` with fewer events than `limit`, or with none, so pass `next_after_seq` back as `after_seq` until `truncated` is false."
            }
            Self::Claim => {
                with_receipt!(
                    "Claim a ready WorkGraph item with CAS revision checking. For a manually blocked item, use workgraph_unblock once the hold ends, then check workgraph_ready."
                )
            }
            Self::Release => with_receipt!("Release a claimed WorkGraph item."),
            Self::Update => with_receipt!("Update non-terminal WorkGraph item fields."),
            Self::PolicyEscalate => {
                with_receipt!("Monotonically tighten a WorkGraph completion policy.")
            }
            Self::Block => with_receipt!(
                "Park a WorkGraph item and clear its claim. Use workgraph_unblock to return it to open when the hold ends."
            ),
            Self::Close => with_receipt!("Close a WorkGraph item with a terminal status."),
            Self::Link => "Create a dependency or relationship edge.",
            Self::AddEvidence => {
                with_receipt!(
                    "Attach a typed evidence reference to a WorkGraph item. To withdraw earlier evidence on the same item, list its ids in `evidence.withdraws`: a ref whose id a later ref lists in `withdraws` is withdrawn and stays on the item."
                )
            }
            Self::AttentionReassign => "Reassign a WorkGraph attention binding.",
        }
    }

    fn schema(self) -> Value {
        match self {
            Self::Create => create_schema(),
            Self::Get => get_schema(),
            Self::List => list_schema(),
            Self::Ready => ready_schema(),
            Self::Snapshot => snapshot_schema(),
            Self::Events => events_schema(),
            Self::Claim => claim_schema(),
            Self::Release | Self::Block => revision_id_schema(),
            Self::Update => update_schema(),
            Self::PolicyEscalate => policy_escalate_schema(),
            Self::Close => close_schema(),
            Self::Link => link_schema(),
            Self::AddEvidence => evidence_schema(),
            Self::AttentionReassign => attention_reassign_schema(),
        }
    }

    pub const fn is_unscoped_surface_allowed(self) -> bool {
        !matches!(self, Self::AttentionReassign | Self::PolicyEscalate)
    }

    /// What the surface that serves this call declares of it to a tool
    /// access policy ([`meerkat_core::ToolMutationClass`]): read-only for a
    /// call that only reads, mutating for every other. A call that only
    /// reads writes nothing to a store: no item, no edge and no event. The
    /// match has no wildcard arm, so a call added to the catalog does not
    /// compile until it declares itself here.
    pub(crate) const fn mutation_class(self) -> meerkat_core::ToolMutationClass {
        match self {
            Self::Get | Self::List | Self::Ready | Self::Snapshot | Self::Events => {
                meerkat_core::ToolMutationClass::ReadOnly
            }
            Self::Create
            | Self::Claim
            | Self::Release
            | Self::Update
            | Self::PolicyEscalate
            | Self::Block
            | Self::Close
            | Self::Link
            | Self::AddEvidence
            | Self::AttentionReassign => meerkat_core::ToolMutationClass::Mutating,
        }
    }

    fn parse(name: &str) -> Result<Self, WorkGraphToolError> {
        Self::iter()
            .find(|contract| contract.name() == name)
            .ok_or_else(|| {
                WorkGraphToolError::new(
                    WorkGraphToolErrorCode::NotFound,
                    format!("unknown WorkGraph tool '{name}'"),
                )
            })
    }
}

/// WorkGraph tools added after the catalog's first release, each offered
/// only where a host serves it.
///
/// A hosted tool is described here, beside [`WorkGraphToolContract`], and
/// is in no catalog list: it follows the released catalog in the offered
/// lists ([`offered_workgraph_tools_list`],
/// [`offered_unscoped_workgraph_tools_list`], a
/// [`WorkGraphToolSurface`](crate::WorkGraphToolSurface)) while
/// [`Self::is_offered`] answers yes, and a dispatch looks a name up in the
/// released catalog first, then here. As for the released catalog, the
/// variant list IS the list of hosted tools, in declaration order.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumIter)]
pub enum WorkGraphHostedToolContract {
    /// `workgraph_wait`: wait on an item for a condition (its close, or new
    /// evidence; over the item or over its direct entries), until a
    /// deadline. Served by a host that fires wait deadlines.
    Wait,
    /// `workgraph_wait_status`: how a waiter's waits stand and how their
    /// wakes stand. A read, served wherever the store keeps waits.
    WaitStatus,
    /// Lift a manual block. Every WorkGraph service can serve this write.
    Unblock,
}

impl WorkGraphHostedToolContract {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wait => "workgraph_wait",
            Self::WaitStatus => "workgraph_wait_status",
            Self::Unblock => "workgraph_unblock",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Unblock => with_receipt!(
                "Return a manually blocked WorkGraph item to open at its current expected_revision. It stays unclaimed. Dependencies, checklist joins, not_before and snoozes still apply. Check workgraph_ready before workgraph_claim."
            ),
            Self::Wait => {
                "Wait on a WorkGraph item for a condition, until a deadline. `until: \"closed\"` waits for the item to close. `until: \"evidence\"` waits for the first evidence record added to the item after the wait was opened. With `on: \"checklist\"` the condition is judged over the item's direct entries (the items with a `parent` edge to it) instead of the item: `closed` is met when the item's child join over them is satisfied, and with `on: \"checklist\"`, `until: \"evidence\"` is met by the first evidence on any direct entry, whether written after the wait opened or brought by an entry linked after it opened. A wait for evidence, and a wait on a checklist, also end when the item itself closes with the condition not met: the wake then says the item closed first, and a wait for evidence reads `item_closed`, not `satisfied`. When the condition is met and the item is closed at once, the condition counts. The waiter is woken once when the wait ends. If `deadline_at` passes first, the wait also owes one wake to the owner that holds the item then: the host wakes an owner that is a session, or a member of the mob whose realm the item is in (named by its member owner key or by its name: the member the claim names, not the one that made the call), and no other owner; `owner_wake` in `workgraph_wait_status` says whether it was woken. Returns the wait at once and never blocks the turn. The host arms the deadline as a schedule of its own, which the schedule tools do not list; a wait is not cancelled. Read how it stands with `workgraph_wait_status`."
            }
            Self::WaitStatus => {
                "Read how a waiter's waits stand. Per wait: its item, what it waits for (`until`, and `on` for a wait on a checklist), its deadline, its state (`waiting`, `satisfied`, `timed_out`, or `item_closed` for a wait for evidence whose item closed first) and how each of its two wakes stands (`not_owed`, `owed`, `delivered`, `undeliverable`, `owner_not_found`), the waiter's and the item owner's. An ended wait for evidence or on a checklist also says what ended it, `ended_by`: `condition_met`, `item_closed_first` or `deadline_passed`. Lists the waits that are still waiting and the waits that owe a wake, newest first; a wait that ended and owes nothing is read with `wait_id`. A wait of another waiter is answered as a wait that does not exist. A wake reads `owed` until a host delivers it or it ends with nobody woken (`undeliverable`, `owner_not_found`): `owed` is not a promise of a delivery."
            }
        }
    }

    fn schema(self) -> Value {
        match self {
            Self::Wait => wait_schema(),
            Self::WaitStatus => wait_status_schema(),
            Self::Unblock => revision_id_schema(),
        }
    }

    /// The same name, schema and description for every host offering this tool.
    pub fn definition(self) -> Value {
        tool(self.name(), self.description(), self.schema())
    }

    pub const fn is_unscoped_surface_allowed(self) -> bool {
        match self {
            Self::Wait | Self::WaitStatus | Self::Unblock => true,
        }
    }

    /// What the surface that serves this tool declares of it to a tool
    /// access policy, as the released catalog does for its calls
    /// (`WorkGraphToolContract::mutation_class`): the wait stores a wait and
    /// arms a host's timer, the status read opens and fires nothing and
    /// leaves every wait as it is stored.
    pub(crate) const fn mutation_class(self) -> meerkat_core::ToolMutationClass {
        match self {
            Self::Wait | Self::Unblock => meerkat_core::ToolMutationClass::Mutating,
            Self::WaitStatus => meerkat_core::ToolMutationClass::ReadOnly,
        }
    }

    /// Whether this tool is offered over `service` now. The wait is offered
    /// only while a host has a timer installed for the service's store,
    /// because a wait whose deadline nothing fires must not be opened. The
    /// answer is read when it is asked for; a dispatch asks again. The
    /// status read opens nothing and fires nothing: it is offered wherever
    /// the service's store keeps waits a host can serve, with or without a
    /// timer installed.
    pub fn is_offered(self, service: &WorkGraphService) -> bool {
        match self {
            Self::Wait => service.wait_timer().is_some(),
            Self::WaitStatus => service.wait_timer_slot().is_some(),
            Self::Unblock => true,
        }
    }

    /// The hosted tool of this name, if there is one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::iter().find(|contract| contract.name() == name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkGraphToolSource {
    Platform,
    Mcp,
    Host,
}

/// Host-consumable capability row. Provenance is explicit and is never
/// inferred from a `workgraph_` name prefix. For example, a host-composed
/// `workgraph_ensure_items` remains `Host`; it is not part of the 15-operation
/// platform catalog above.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkGraphToolCapability {
    pub name: String,
    pub source: WorkGraphToolSource,
    pub declared: bool,
    pub resolved: bool,
    pub dispatch_gated: bool,
}

impl WorkGraphToolCapability {
    pub fn external(
        name: impl Into<String>,
        source: WorkGraphToolSource,
        resolved: bool,
        dispatch_gated: bool,
    ) -> Result<Self, WorkGraphToolError> {
        if source == WorkGraphToolSource::Platform {
            return Err(WorkGraphToolError::new(
                WorkGraphToolErrorCode::InvalidArguments,
                "platform WorkGraph capability rows are catalog-owned",
            ));
        }
        let name = name.into();
        if name.trim().is_empty() {
            return Err(WorkGraphToolError::new(
                WorkGraphToolErrorCode::InvalidArguments,
                "external WorkGraph capability name must be non-empty",
            ));
        }
        Ok(Self {
            name,
            source,
            declared: true,
            resolved,
            dispatch_gated,
        })
    }
}

pub fn workgraph_platform_capability_manifest(
    attention_bound: bool,
) -> Vec<WorkGraphToolCapability> {
    WorkGraphToolContract::iter()
        .map(|contract| {
            let gated = !contract.is_unscoped_surface_allowed();
            WorkGraphToolCapability {
                name: contract.name().to_string(),
                source: WorkGraphToolSource::Platform,
                declared: true,
                resolved: !gated || attention_bound,
                dispatch_gated: gated,
            }
        })
        .collect()
}

/// The names of every tool of the released WorkGraph catalog, including the
/// attention-scoped ones only a runtime-scoped surface advertises, followed
/// by the work order tools ([`work_order_tool_names`]) and the
/// responsibility register's tools ([`work_register_tool_names`]), each of
/// which only a surface whose host asked for them advertises. A tool
/// restriction may name any of them whether or not a given build offers it.
/// The list only grows at its end: the item tools, then the order tools,
/// then the register tools. The hosted tools are named by
/// [`workgraph_hosted_tool_names`].
pub fn workgraph_tool_names() -> Vec<&'static str> {
    WorkGraphToolContract::iter()
        .map(|contract| contract.name())
        .chain(work_order_tool_names())
        .chain(work_register_tool_names())
        .collect()
}

/// The names of every hosted WorkGraph tool, whether or not a host serves
/// it now: with [`workgraph_tool_names`], every tool name this crate can
/// provide.
pub fn workgraph_hosted_tool_names() -> Vec<&'static str> {
    WorkGraphHostedToolContract::iter()
        .map(|contract| contract.name())
        .collect()
}

/// What the WorkGraph call `name` is declared as to a tool access policy,
/// whichever catalog holds it: the released item tools, the hosted tools,
/// the work order tools or the register tools. Nothing is declared for a
/// name of no catalog.
pub(crate) fn workgraph_tool_mutation_class(name: &str) -> meerkat_core::ToolMutationClass {
    if let Some(contract) = WorkGraphToolContract::iter().find(|contract| contract.name() == name) {
        return contract.mutation_class();
    }
    if let Some(contract) = WorkGraphHostedToolContract::from_name(name) {
        return contract.mutation_class();
    }
    if let Some(contract) = WorkOrderToolContract::from_name(name) {
        return contract.mutation_class();
    }
    if let Some(contract) = WorkRegisterToolContract::from_name(name) {
        return contract.mutation_class();
    }
    meerkat_core::ToolMutationClass::Unknown
}

/// The definitions of every tool of the released WorkGraph catalog. This is
/// the catalog, not an offer: a surface that shows tools to a caller over a
/// service lists [`offered_workgraph_tools_list`].
pub fn workgraph_tools_list() -> Vec<Value> {
    WorkGraphToolContract::iter()
        .map(|contract| tool(contract.name(), contract.description(), contract.schema()))
        .collect()
}

/// The tools offered over `service` now: [`workgraph_tools_list`], followed
/// by every hosted tool whose [`WorkGraphHostedToolContract::is_offered`]
/// answers yes.
pub fn offered_workgraph_tools_list(service: &WorkGraphService) -> Vec<Value> {
    let mut tools = workgraph_tools_list();
    tools.extend(
        WorkGraphHostedToolContract::iter()
            .filter(|contract| contract.is_offered(service))
            .map(WorkGraphHostedToolContract::definition),
    );
    tools
}

/// Definitions for the default surface: the item catalog and the hosted
/// tools. Order and register tools are mounted separately by the host.
pub(crate) fn all_workgraph_tool_definitions() -> Vec<Value> {
    let mut tools = workgraph_tools_list();
    tools.extend(WorkGraphHostedToolContract::iter().map(WorkGraphHostedToolContract::definition));
    tools
}

/// Public WorkGraph MCP/default surface.
///
/// Attention-only operations require a runtime-injected attention projection
/// witness before dispatch, so they are advertised only by
/// [`WorkGraphToolSurface::with_attention_projection`](crate::WorkGraphToolSurface::with_attention_projection)
/// and rejected by [`handle_unscoped_workgraph_tools_call`].
///
/// This is the catalog of that surface, not an offer: a surface that shows
/// tools to a caller over a service lists
/// [`offered_unscoped_workgraph_tools_list`].
pub fn unscoped_workgraph_tools_list() -> Vec<Value> {
    WorkGraphToolContract::iter()
        .filter(|contract| contract.is_unscoped_surface_allowed())
        .map(|contract| tool(contract.name(), contract.description(), contract.schema()))
        .collect()
}

/// The tools of the public surface offered over `service` now:
/// [`unscoped_workgraph_tools_list`], followed by every hosted tool of that
/// surface whose [`WorkGraphHostedToolContract::is_offered`] answers yes.
pub fn offered_unscoped_workgraph_tools_list(service: &WorkGraphService) -> Vec<Value> {
    let mut tools = unscoped_workgraph_tools_list();
    tools.extend(
        WorkGraphHostedToolContract::iter()
            .filter(|contract| {
                contract.is_unscoped_surface_allowed() && contract.is_offered(service)
            })
            .map(WorkGraphHostedToolContract::definition),
    );
    tools
}

pub async fn handle_unscoped_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkGraphToolError> {
    let allowed = match WorkGraphToolContract::parse(name) {
        Ok(contract) => contract.is_unscoped_surface_allowed(),
        Err(unknown) => match WorkGraphHostedToolContract::from_name(name) {
            Some(hosted) => hosted.is_unscoped_surface_allowed(),
            None => return Err(unknown),
        },
    };
    if !allowed {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::NotFound,
            format!("unknown WorkGraph tool '{name}'"),
        ));
    }
    handle_workgraph_tools_call(service, name, arguments).await
}

/// A WorkGraph tool call that was refused, with what the refusal says of
/// its caller beside the error: the same members a successful answer
/// carries for that caller.
///
/// [`handle_unscoped_workgraph_tools_call`] answers the error alone.
/// [`answer_unscoped_workgraph_tools_call`] answers this, so that a refusal
/// tells its caller what an answer would have told it. A member is a typed
/// value: a caller tells two refusals with the same code apart by it and
/// never by the message.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkGraphToolRefusal {
    /// The error, as [`handle_unscoped_workgraph_tools_call`] answers it.
    pub error: WorkGraphToolError,
    /// Present when the host could not read the caller's audience
    /// membership: the caller's view may be incomplete, so an id it asked
    /// for and was refused as unknown may name an item it would be given.
    /// It depends on the caller alone: it is on every refusal made for
    /// such a caller, whatever was asked and whatever the store holds.
    pub audience_membership: Option<crate::WorkAudienceMembershipMarker>,
}

impl WorkGraphToolRefusal {
    pub(crate) fn of(service: &WorkGraphService, error: WorkGraphToolError) -> Self {
        Self {
            error,
            audience_membership: membership_marker_of(service),
        }
    }
}

/// What every answer and every refusal made for `service`'s caller says of
/// the caller's audience membership: the marker when the host could not
/// read it, nothing for every other caller.
fn membership_marker_of(service: &WorkGraphService) -> Option<crate::WorkAudienceMembershipMarker> {
    service
        .audience_membership_unreadable()
        .then_some(crate::WorkAudienceMembershipMarker::Unreadable)
}

/// The end of a refusal's text for a caller whose audience membership
/// could not be read; nothing for every other caller.
struct CallerClause(Option<crate::WorkAudienceMembershipMarker>);

impl std::fmt::Display for CallerClause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(crate::WorkAudienceMembershipMarker::Unreadable) => write!(
                f,
                "; {}: unreadable (your audience membership could not be read, so your view may be incomplete)",
                crate::WORK_AUDIENCE_MEMBERSHIP_MEMBER
            ),
            None => Ok(()),
        }
    }
}

impl std::fmt::Display for WorkGraphToolRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (code {}){}",
            self.error.message,
            self.error.code,
            CallerClause(self.audience_membership)
        )
    }
}

/// Put on an answer what every answer made for `service`'s caller says of
/// the caller. The tool entry does it for its own answers; a tool surface
/// that answers a call without the entry does it with this.
pub(crate) fn say_of_the_caller(service: &WorkGraphService, answer: &mut Value) {
    if let Some(marker) = membership_marker_of(service)
        && let Some(members) = answer.as_object_mut()
    {
        members.insert(
            crate::WORK_AUDIENCE_MEMBERSHIP_MEMBER.to_string(),
            json!(marker),
        );
    }
}

/// The text of a refusal a tool surface makes from a service error without
/// the tool entry: the error's own text, ended as the entry's refusals end
/// for `service`'s caller.
pub(crate) fn refusal_text_for_caller(
    service: &WorkGraphService,
    error: &WorkGraphError,
) -> String {
    format!("{error}{}", CallerClause(membership_marker_of(service)))
}

/// [`handle_unscoped_workgraph_tools_call`], answering a refusal with what
/// it says of its caller ([`WorkGraphToolRefusal`]). The answer of a call
/// that is not refused is the same value.
pub async fn answer_unscoped_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkGraphToolRefusal> {
    handle_unscoped_workgraph_tools_call(service, name, arguments)
        .await
        .map_err(|error| WorkGraphToolRefusal::of(service, error))
}

/// [`run_workgraph_tools_call`], answering a refusal as
/// [`answer_unscoped_workgraph_tools_call`] does.
pub(crate) async fn answer_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
    unnamed: MutationAnswer,
    links: &LinkScope,
) -> Result<Value, WorkGraphToolRefusal> {
    run_workgraph_tools_call(service, name, arguments, unnamed, links)
        .await
        .map_err(|error| WorkGraphToolRefusal::of(service, error))
}

/// One WorkGraph tool call as a host serves it directly (the MCP server's
/// `tools/call`): a write that names no answer answers the whole item, as
/// it did before a write could answer a receipt.
pub(crate) async fn handle_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkGraphToolError> {
    run_workgraph_tools_call(
        service,
        name,
        arguments,
        MutationAnswer::Full,
        &LinkScope::Whole,
    )
    .await
}

/// Run one WorkGraph tool. `unnamed` is the answer a write gives a call
/// that names none: the surface's own, a receipt on an agent's tool
/// dispatch and the whole item on a host's direct call. A call's `answer`
/// argument names the other. `links` is what the surface lets a read
/// answer of an item's links; no argument of the call changes it.
///
/// A name the released catalog does not hold is looked up among the hosted
/// tools. Hosted item writes use the same answer defaults as catalog writes.
pub(crate) async fn run_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
    unnamed: MutationAnswer,
    links: &LinkScope,
) -> Result<Value, WorkGraphToolError> {
    let mut answer = workgraph_tools_answer(service, name, arguments, unnamed, links).await?;
    // A caller whose audience membership the host could not read is given
    // the items that have no audience and nothing of any other. Every
    // answer made for it says so, whether or not anything was withheld:
    // the member depends on the outage, never on what the store holds.
    say_of_the_caller(service, &mut answer);
    Ok(answer)
}

/// The answer of [`run_workgraph_tools_call`], before it says of its caller
/// what every answer says.
async fn workgraph_tools_answer(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
    unnamed: MutationAnswer,
    links: &LinkScope,
) -> Result<Value, WorkGraphToolError> {
    // The released catalog first, then the hosted tools.
    let contract = match WorkGraphToolContract::parse(name) {
        Ok(contract) => contract,
        Err(unknown) => {
            return match WorkGraphHostedToolContract::from_name(name) {
                Some(hosted) => {
                    handle_hosted_workgraph_tools_call(service, hosted, arguments, unnamed).await
                }
                None => Err(unknown),
            };
        }
    };
    match contract {
        WorkGraphToolContract::Create => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            // The released request and, beside it in the same arguments, the
            // targets the new item starts with.
            let create: CreateWorkItemWithTargets = parse(arguments)?;
            let view = service
                .create_with_targets(create.request, create.targets)
                .await
                .map_err(map_error)?;
            let changed = Change::created(&view);
            view_mutation_answer(service, answer, view, changed).await
        }
        WorkGraphToolContract::Get => {
            let request: IdParams = parse(arguments)?;
            // Preserve the existing read and its scope refusal before parsing
            // presentation options. A cursor never supplies read authority.
            let view = service
                .get_view(request.realm_id, request.namespace, request.id)
                .await
                .map_err(map_error)?;
            // The links are asked of the item this read was given, by its
            // own scope and id, after the read itself.
            let linked = links::asked(arguments)?.then(|| {
                (
                    view.item.realm_id.clone(),
                    view.item.namespace.clone(),
                    view.item.id.clone(),
                )
            });
            let mut answer = evidence_page::project(view, arguments)?;
            if let Some((realm_id, namespace, id)) = linked {
                links::add_to(service, &realm_id, &namespace, &id, links, &mut answer).await?;
            }
            Ok(answer)
        }
        WorkGraphToolContract::List => {
            let answer = summary::ListAnswer::of(arguments, unnamed)?;
            let filter: WorkItemFilter = parse(arguments)?;
            let page = service.list_page_views(filter).await.map_err(map_error)?;
            summary::answer(answer, &page)
        }
        WorkGraphToolContract::Ready => {
            let answer = summary::ListAnswer::of(arguments, unnamed)?;
            let filter: ReadyWorkFilter = parse(arguments)?;
            let page = service.ready_page_views(filter).await.map_err(map_error)?;
            summary::answer(answer, &page)
        }
        WorkGraphToolContract::Snapshot => {
            let filter: WorkGraphSnapshotFilter = parse(arguments)?;
            service
                .snapshot_views(filter)
                .await
                .map(|snapshot| json!({ "snapshot": snapshot }))
                .map_err(map_error)
        }
        WorkGraphToolContract::Claim => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: ClaimWorkItemRequest = parse(arguments)?;
            // The receipt says what the service did with the item: a claim
            // of a parent that its failed or cancelled child closes claims
            // nothing and answers the closed parent.
            let (item, write) = service.claim_write(request).await.map_err(|error| {
                let mut refusal = map_error(error);
                if refusal.code == WorkGraphToolErrorCode::InvalidTransition {
                    refusal.message.push_str(
                        ". Check workgraph_get. If the status is blocked and the manual hold has ended, use workgraph_unblock. Check workgraph_ready before claiming.",
                    );
                }
                refusal
            })?;
            let changed = match write {
                ClaimWrite::Claimed => Change::claimed(&item),
                ClaimWrite::ClosedByChildJoin => Change::Closed,
            };
            mutation_answer(service, answer, item, changed).await
        }
        WorkGraphToolContract::Release => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: ReleaseWorkItemRequest = parse(arguments)?;
            let item = service.release(request).await.map_err(map_error)?;
            mutation_answer(service, answer, item, Change::Released).await
        }
        WorkGraphToolContract::Update => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            // The released request and, beside it in the same arguments, what
            // the update does to the item's targets.
            let update: UpdateWorkItemWithTargets = parse(arguments)?;
            // An update writes item and targets in one store write, which
            // answers both, an update that keeps every target included: no
            // read follows it, whichever answer the call asked for.
            let view = service
                .update_with_targets(update.request.clone(), update.targets.clone())
                .await
                .map_err(map_error)?;
            let changed =
                Change::updated(&update.request, &update.targets, &view.item, &view.targets);
            view_mutation_answer(service, answer, view, changed).await
        }
        WorkGraphToolContract::PolicyEscalate => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: PolicyEscalateRequest = parse(arguments)?;
            let item = service.escalate_policy(request).await.map_err(map_error)?;
            mutation_answer(service, answer, item, Change::PolicyEscalated).await
        }
        WorkGraphToolContract::Block => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: RevisionIdParams = parse(arguments)?;
            let item = service
                .block(
                    request.realm_id,
                    request.namespace,
                    request.id,
                    request.expected_revision,
                )
                .await
                .map_err(map_error)?;
            mutation_answer(service, answer, item, Change::Blocked).await
        }
        WorkGraphToolContract::Close => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: CloseWorkItemRequest = parse(arguments)?;
            let item = service.close(request).await.map_err(map_error)?;
            mutation_answer(service, answer, item, Change::Closed).await
        }
        WorkGraphToolContract::Link => {
            let request: LinkWorkItemsRequest = parse(arguments)?;
            service
                .link(request)
                .await
                .map(|edge| json!({ "edge": edge }))
                .map_err(map_error)
        }
        WorkGraphToolContract::AddEvidence => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            let request: AddEvidenceRequest = parse(arguments)?;
            let evidence = request.evidence.clone();
            let item = service.add_evidence(request).await.map_err(map_error)?;
            let changed = Change::evidence_added(&evidence, &item);
            mutation_answer(service, answer, item, changed).await
        }
        WorkGraphToolContract::AttentionReassign => {
            let request: AttentionReassignRequest = parse(arguments)?;
            service
                .reassign_attention(request)
                .await
                .map(|result| json!({ "previous": result.previous, "attention": result.attention }))
                .map_err(map_error)
        }
        WorkGraphToolContract::Events => {
            let filter: WorkGraphEventFilterParams = parse(arguments)?;
            // Whose events are the caller's own is the service's fact: the
            // arguments say only whether to leave them out.
            let feed = WorkGraphFeedFilter::default()
                .with_labels(filter.labels.clone())
                .excluding_own(filter.exclude_own);
            let page = service
                .events_page_in_feed(filter.into(), &feed)
                .await
                .map_err(map_error)?;
            page_value(&page)
        }
    }
}

async fn handle_hosted_workgraph_tools_call(
    service: &WorkGraphService,
    contract: WorkGraphHostedToolContract,
    arguments: &Value,
    unnamed: MutationAnswer,
) -> Result<Value, WorkGraphToolError> {
    match contract {
        WorkGraphHostedToolContract::Unblock => {
            let answer = MutationAnswer::of(arguments, unnamed)?;
            // Refuse extra instructions before writing. In particular an
            // unblock never accepts an owner or changes a wait note.
            let schema = contract.schema();
            if arguments.as_object().is_none_or(|args| {
                args.keys()
                    .any(|key| schema["properties"].get(key).is_none())
            }) {
                return Err(WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InvalidArguments,
                    "workgraph_unblock takes only id, expected_revision, realm_id, namespace and answer",
                ));
            }
            let request: RevisionIdParams = parse(arguments)?;
            let item = service
                .unblock(
                    request.realm_id,
                    request.namespace,
                    request.id,
                    request.expected_revision,
                )
                .await
                .map_err(map_error)?;
            mutation_answer(service, answer, item, Change::Unblocked).await
        }
        WorkGraphHostedToolContract::Wait => {
            // Asked again at every call, whatever a list said earlier: with
            // no timer installed nothing would fire the deadline.
            if !contract.is_offered(service) {
                return Err(wait_not_offered());
            }
            let request: crate::wait::OpenWorkWaitRequest = parse(arguments)?;
            let receipt = service
                .open_wait_with_timer(request)
                .await
                .map_err(map_wait_open_error)?;
            serde_json::to_value(&receipt).map_err(|err| {
                WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InternalError,
                    format!("WorkGraph wait receipt is not encodable: {err}"),
                )
            })
        }
        WorkGraphHostedToolContract::WaitStatus => {
            if !contract.is_offered(service) {
                return Err(WorkGraphToolError::new(
                    WorkGraphToolErrorCode::CapabilityUnavailable,
                    "this WorkGraph store keeps no waits",
                ));
            }
            let params: WaitStatusParams = parse(arguments)?;
            let mut request = crate::WorkWaitStatusRequest::of_waiter(params.waiter);
            request.realm_id = params.realm_id;
            request.namespace = params.namespace;
            request.wait_id = params.wait_id;
            request.item_id = params.id;
            request.owed_only = params.owed_only;
            request.limit = params.limit;
            let page = service.wait_status(request).await.map_err(map_error)?;
            serde_json::to_value(&page).map_err(|err| {
                WorkGraphToolError::new(
                    WorkGraphToolErrorCode::InternalError,
                    format!("WorkGraph wait status is not encodable: {err}"),
                )
            })
        }
    }
}

/// The arguments of the raw `workgraph_wait_status`. `waiter` names whose
/// waits are read; a host that serves the tool to an agent binds it and
/// never takes it from the agent.
#[derive(Debug, Deserialize)]
struct WaitStatusParams {
    waiter: crate::GoalAttentionTarget,
    #[serde(default)]
    wait_id: Option<crate::WorkWaitId>,
    #[serde(default)]
    id: Option<WorkItemId>,
    #[serde(default)]
    owed_only: bool,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<WorkNamespace>,
}

/// The refusal of a wait where no host fires deadlines.
fn wait_not_offered() -> WorkGraphToolError {
    WorkGraphToolError::new(
        WorkGraphToolErrorCode::CapabilityUnavailable,
        crate::wait_host::WorkWaitOpenError::TimerNotInstalled.to_string(),
    )
}

fn map_wait_open_error(error: crate::wait_host::WorkWaitOpenError) -> WorkGraphToolError {
    match error {
        crate::wait_host::WorkWaitOpenError::WorkGraph(error) => map_error(error),
        // No timer, or a timer that did not arm: what this call needs is not
        // available here, and no wait was opened.
        unavailable @ (crate::wait_host::WorkWaitOpenError::TimerNotInstalled
        | crate::wait_host::WorkWaitOpenError::Timer(_)) => WorkGraphToolError::new(
            WorkGraphToolErrorCode::CapabilityUnavailable,
            unavailable.to_string(),
        ),
    }
}

#[derive(Debug, Deserialize)]
struct IdParams {
    id: WorkItemId,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<WorkNamespace>,
}

#[derive(Debug, Deserialize)]
struct RevisionIdParams {
    id: WorkItemId,
    expected_revision: u64,
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<WorkNamespace>,
}

#[derive(Debug, Deserialize)]
struct WorkGraphEventFilterParams {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<WorkNamespace>,
    #[serde(default)]
    all_namespaces: bool,
    #[serde(default)]
    after_seq: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    labels: std::collections::BTreeSet<String>,
    #[serde(default)]
    exclude_own: bool,
}

impl From<WorkGraphEventFilterParams> for WorkGraphEventFilter {
    fn from(value: WorkGraphEventFilterParams) -> Self {
        Self {
            realm_id: value.realm_id,
            namespace: value.namespace,
            all_namespaces: value.all_namespaces,
            after_seq: value.after_seq,
            limit: value.limit,
        }
    }
}

/// A list, ready or events page in the shape RPC, REST and Meta send: the
/// rows, then the page fields, each omitted when absent.
fn page_value<T: Serialize>(page: &T) -> Result<Value, WorkGraphToolError> {
    serde_json::to_value(page).map_err(|err| {
        WorkGraphToolError::new(
            WorkGraphToolErrorCode::InternalError,
            format!("WorkGraph page is not encodable: {err}"),
        )
    })
}

fn parse<T: DeserializeOwned>(arguments: &Value) -> Result<T, WorkGraphToolError> {
    serde_json::from_value(arguments.clone()).map_err(|err| {
        WorkGraphToolError::new(
            WorkGraphToolErrorCode::InvalidArguments,
            format!("invalid WorkGraph arguments: {err}"),
        )
    })
}

fn map_error(error: WorkGraphError) -> WorkGraphToolError {
    let code = match error {
        WorkGraphError::NotFound { .. } | WorkGraphError::AttentionNotFound { .. } => {
            WorkGraphToolErrorCode::NotFound
        }
        WorkGraphError::StaleRevision { .. } | WorkGraphError::Conflict(_) => {
            WorkGraphToolErrorCode::Conflict
        }
        WorkGraphError::InvalidTransition(_) => WorkGraphToolErrorCode::InvalidTransition,
        WorkGraphError::InvalidInput(_)
        | WorkGraphError::InvalidTimestampMillis { .. }
        | WorkGraphError::AttentionTargetRealmMismatch { .. }
        | WorkGraphError::UnpairedAdmissionIdentity { .. } => {
            WorkGraphToolErrorCode::InvalidArguments
        }
        WorkGraphError::UnsupportedBackend(_) => WorkGraphToolErrorCode::CapabilityUnavailable,
        WorkGraphError::Store(_)
        | WorkGraphError::BackingStoreUnavailable { .. }
        | WorkGraphError::NamespaceAssignmentRequired { .. }
        | WorkGraphError::SchemaMismatch { .. } => WorkGraphToolErrorCode::StoreError,
        // The two answers of a marked write keep a code each: they ask for
        // opposite next steps, and the code is the one typed part of a
        // tool error.
        WorkGraphError::AttentionMarkNotMade { .. } => WorkGraphToolErrorCode::AttentionMarkNotMade,
        WorkGraphError::CommitNotKnown { .. } => WorkGraphToolErrorCode::CommitNotKnown,
    };
    WorkGraphToolError::new(code, error.to_string())
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
    })
}

fn base_properties() -> serde_json::Map<String, Value> {
    serde_json::Map::from_iter([
        ("realm_id".to_string(), json!({ "type": "string" })),
        ("namespace".to_string(), json!({ "type": "string" })),
    ])
}

/// [`base_properties`] with the `answer` option every tool that writes an
/// item takes.
fn mutation_properties() -> serde_json::Map<String, Value> {
    let mut properties = base_properties();
    properties.insert(
        "answer".to_string(),
        json!({
            "type": "string",
            "enum": ["receipt", "full"],
            "description": "What the call answers. `receipt`: the item's id, its revision, status and owner after the write, when it was written, what changed, and the sequence of the write's event. `full`: the whole item, as workgraph_get reads it. A call that names none gets `receipt` from an agent's tool call and `full` from a host's direct call (the MCP server)."
        }),
    );
    properties
}

fn external_ref_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string" },
            "id": { "type": "string" },
            "url": { "type": "string" }
        },
        "required": ["kind", "id"],
        "additionalProperties": false
    })
}

fn evidence_ref_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string" },
            "id": { "type": "string" },
            "label": { "type": "string" },
            "summary": { "type": "string" }
        },
        "required": ["kind", "id"],
        "additionalProperties": false
    })
}

/// The evidence `workgraph_add_evidence` takes: the create shape plus the
/// ids of earlier evidence on the item that the new ref withdraws. A create
/// has no earlier evidence on its item, so `workgraph_create` does not
/// advertise `withdraws`.
fn withdrawing_evidence_ref_schema() -> Value {
    let mut schema = evidence_ref_schema();
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(
            "withdraws".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        );
    }
    schema
}

fn owner_key_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": {
                "type": "string",
                "enum": ["principal", "agent", "session", "mob", "label"]
            },
            "id": { "type": "string" }
        },
        "required": ["kind", "id"],
        "additionalProperties": false
    })
}

fn goal_attention_target_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "properties": {
                    "kind": { "const": "session" },
                    "session_id": { "type": "string" }
                },
                "required": ["kind", "session_id"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "kind": { "const": "owner" },
                    "owner_key": owner_key_schema()
                },
                "required": ["kind", "owner_key"],
                "additionalProperties": false
            }
        ]
    })
}

fn object(properties: serde_json::Map<String, Value>, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn id_schema(include_revision: bool) -> Value {
    // Tools taking an id and a revision write the item.
    let mut properties = if include_revision {
        mutation_properties()
    } else {
        base_properties()
    };
    properties.insert("id".to_string(), json!({ "type": "string" }));
    if include_revision {
        properties.insert(
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        );
        object(properties, &["id", "expected_revision"])
    } else {
        object(properties, &["id"])
    }
}

fn revision_id_schema() -> Value {
    id_schema(true)
}

fn get_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "evidence_limit".to_string(),
            json!({
                "type": "integer",
                "minimum": 1,
                "maximum": evidence_page::MAX_EVIDENCE_LIMIT,
                "description": "Opt in to a page of the newest evidence by append position. Omit this and evidence_cursor for the unchanged full item. The bounded reply omits item.evidence_refs and supplies evidence_page with original positions, withdrawn flags, full evidence refs, truncation and an opaque next_cursor. Only entry count is bounded, not text or bytes."
            }),
        ),
        (
            "evidence_order".to_string(),
            json!({
                "type": "string",
                "enum": ["newest_first", "oldest_first"],
                "description": "The order of the evidence page, with evidence_limit. `newest_first` (the default) pages from the newest reference toward the oldest; `oldest_first` pages from the first reference the item was given toward the newest. evidence_page.order says which (`append_position_desc` or `append_position_asc`). Pass the same order with a cursor: a cursor continues the order it was made in."
            }),
        ),
        (
            "include_links".to_string(),
            json!({
                "type": "boolean",
                "description": "Also answer the item's links: every edge that starts or ends at this item, as `links`, each with its kind, its direction from this item (`outgoing` when the item is the edge's from_id, `incoming` when it is its to_id) and the item at the other end in short: id, title, status, owner, due_at, evidence_count and ready (whether workgraph_ready would list it now). A parent's children are its `parent` links with direction `incoming`, so one read of a parent answers its checklist. At most 100 links are answered; links_total counts them all. A session confined to one work item is answered only the links to the items its attention context names (its parents), each as kind, direction and id, and nothing of any other item."
            }),
        ),
        (
            "evidence_cursor".to_string(),
            json!({
                "type": "string",
                "description": "Pass back evidence_page.next_cursor with evidence_limit to read the next page in the same order. Access is checked on every page. The cursor belongs to one item, scope and revision; if the item changes, restart without the cursor."
            }),
        ),
    ]);
    object(properties, &["id"])
}

fn attention_reassign_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        ("binding_id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        ("target".to_string(), goal_attention_target_schema()),
    ]);
    object(properties, &["binding_id", "expected_revision", "target"])
}

fn create_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("title".to_string(), json!({ "type": "string" })),
        ("description".to_string(), json!({ "type": "string" })),
        (
            "priority".to_string(),
            json!({ "type": "string", "enum": ["low", "medium", "high"] }),
        ),
        (
            "failed_child_join_policy".to_string(),
            json!({ "type": "string", "enum": ["require_success", "propagate", "accept"] }),
        ),
        (
            "cancelled_child_join_policy".to_string(),
            json!({ "type": "string", "enum": ["require_success", "propagate", "accept"] }),
        ),
        (
            "labels".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        (
            "due_at".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "finish_by".to_string(),
            json!({ "type": ["string", "null"], "format": "date-time", "description": "Nonoperative finish-by target." }),
        ),
        (
            "not_before".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "snoozed_until".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "status".to_string(),
            json!({ "type": "string", "enum": ["open", "blocked"] }),
        ),
        (
            "external_refs".to_string(),
            json!({ "type": "array", "items": external_ref_schema() }),
        ),
        (
            "evidence_refs".to_string(),
            json!({ "type": "array", "items": evidence_ref_schema() }),
        ),
    ]);
    object(properties, &["title"])
}

/// What a list answers: the option's schema.
fn list_answer_property() -> (String, Value) {
    (
        "answer".to_string(),
        json!({
            "type": "string",
            "enum": ["summary", "full"],
            "description": "What the list answers. `summary`: one short row for each item, as `rows` (id, title, status, priority, owner, revision, due_at, finish_by, the first eight labels, evidence_count, created_at, updated_at), without descriptions or references. `full`: the whole items, as `items`. A call that names none gets `summary` from an agent's tool call and `full` from a host's direct call (the MCP server)."
        }),
    )
}

fn list_schema() -> Value {
    let mut properties = list_properties();
    properties.extend([list_answer_property()]);
    object(properties, &[])
}

/// The filters of a list read, which a snapshot takes too.
fn list_properties() -> serde_json::Map<String, Value> {
    let mut properties = base_properties();
    properties.extend([
        ("all_namespaces".to_string(), json!({ "type": "boolean" })),
        (
            "statuses".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        (
            "labels".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        ("include_terminal".to_string(), json!({ "type": "boolean" })),
        (
            "limit".to_string(),
            json!({ "type": "integer", "minimum": 1 }),
        ),
        ("cursor".to_string(), json!({ "type": "string" })),
    ]);
    properties
}

fn ready_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        (
            "labels".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        (
            "limit".to_string(),
            json!({ "type": "integer", "minimum": 1 }),
        ),
        ("cursor".to_string(), json!({ "type": "string" })),
        list_answer_property(),
    ]);
    object(properties, &[])
}

fn snapshot_schema() -> Value {
    object(list_properties(), &[])
}

fn events_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        ("all_namespaces".to_string(), json!({ "type": "boolean" })),
        (
            "after_seq".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        (
            "limit".to_string(),
            json!({ "type": "integer", "minimum": 1 }),
        ),
        (
            "labels".to_string(),
            json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Keep only the events of items that carried every one of these labels before the event or after it: the event that takes a label off an item is in that label's feed, the item's later events are not. An event with no item is in no label's feed."
            }),
        ),
        (
            "exclude_own".to_string(),
            json!({
                "type": "boolean",
                "description": "Leave out the events you wrote yourself. Events with no actor are kept."
            }),
        ),
    ]);
    object(properties, &[])
}

fn claim_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        (
            "owner".to_string(),
            json!({
                "type": "object",
                "properties": {
                    "key": {
                        "type": "object",
                        "properties": {
                            "kind": {
                                "type": "string",
                                "enum": ["principal", "agent", "session", "mob", "label"]
                            },
                            "id": { "type": "string" }
                        },
                        "required": ["kind", "id"],
                        "additionalProperties": false
                    },
                    "display_name": { "type": "string" }
                },
                "required": ["key"],
                "additionalProperties": false
            }),
        ),
        (
            "lease_seconds".to_string(),
            json!({
                "type": "integer",
                "minimum": 1,
                "maximum": crate::types::MAX_WORK_CLAIM_LEASE_SECONDS,
                "description": "Lease duration in seconds from the store's claim observation \
                    time. Omit for a claim without expiry."
            }),
        ),
    ]);
    // Advertise one lease representation: providers cannot reliably express
    // root-level exclusivity. The domain API still supports absolute leases
    // and rejects ambiguous requests; do not invent a precedence here.
    object(properties, &["id", "expected_revision", "owner"])
}

fn update_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        ("title".to_string(), json!({ "type": "string" })),
        ("description".to_string(), json!({ "type": "string" })),
        (
            "priority".to_string(),
            json!({ "type": "string", "enum": ["low", "medium", "high"] }),
        ),
        (
            "labels".to_string(),
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        (
            "due_at".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "finish_by".to_string(),
            json!({"description":"Absent or null keeps the target; explicitly set or clear it.", "oneOf":[
                {"type":"null"},
                {"type":"object","required":["op","value"],"additionalProperties":false,"properties":{"op":{"const":"set"},"value":{"type":"string","format":"date-time"}}},
                {"type":"object","required":["op"],"additionalProperties":false,"properties":{"op":{"const":"clear"}}}
            ]}),
        ),
        (
            "not_before".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "snoozed_until".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        (
            "external_refs".to_string(),
            json!({ "type": "array", "items": external_ref_schema() }),
        ),
    ]);
    object(properties, &["id", "expected_revision"])
}

fn completion_policy_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "properties": { "kind": { "const": "self_attest" } },
                "required": ["kind"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": { "kind": { "const": "host_confirmed" } },
                "required": ["kind"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": { "kind": { "const": "principal_confirmed" } },
                "required": ["kind"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "kind": { "const": "supervisor" },
                    "owner_key": owner_key_schema()
                },
                "required": ["kind", "owner_key"],
                "additionalProperties": false
            },
            {
                "type": "object",
                "properties": {
                    "kind": { "const": "reviewer_quorum" },
                    "threshold": { "type": "integer", "minimum": 1, "maximum": 64 }
                },
                "required": ["kind", "threshold"],
                "additionalProperties": false
            }
        ]
    })
}

fn policy_escalate_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        ("completion_policy".to_string(), completion_policy_schema()),
    ]);
    object(
        properties,
        &["id", "expected_revision", "completion_policy"],
    )
}

fn close_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        (
            "status".to_string(),
            json!({ "type": "string", "enum": ["completed", "cancelled", "failed"] }),
        ),
    ]);
    object(properties, &["id", "expected_revision"])
}

fn wait_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "until".to_string(),
            json!({
                "type": "string",
                "enum": ["closed", "evidence"],
                "description": "The condition the wait waits for. `closed`: the item closes or, with `on: \"checklist\"`, its checklist is complete as the item's child join counts it. `evidence`: the first evidence record added to the item after the wait was opened; with `on: \"checklist\"`, `until: \"evidence\"` is met by the first evidence on any direct entry, whether written after the wait opened or brought by an entry linked after it opened.",
            }),
        ),
        (
            "on".to_string(),
            json!({
                "type": "string",
                "enum": ["item", "checklist"],
                "description": "What `until` is judged over: `item` (the default), or `checklist`, the item's direct entries (the items with a `parent` edge to it). The evidence counted over a checklist never falls: nothing unlinks an entry and nothing removes an evidence record. On a store that keeps named audiences, a wait on a checklist is for a reader of every audience of the namespace; any other caller is refused it and can still wait on an item it is given.",
            }),
        ),
        (
            "deadline_at".to_string(),
            json!({ "type": "string", "format": "date-time" }),
        ),
        ("waiter".to_string(), goal_attention_target_schema()),
    ]);
    object(properties, &["id", "until", "deadline_at", "waiter"])
}

fn wait_status_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        ("waiter".to_string(), goal_attention_target_schema()),
        ("wait_id".to_string(), json!({ "type": "string" })),
        ("id".to_string(), json!({ "type": "string" })),
        ("owed_only".to_string(), json!({ "type": "boolean" })),
        (
            "limit".to_string(),
            json!({
                "type": "integer",
                "minimum": 1,
                "maximum": crate::WORK_WAIT_STATUS_MAX_LIMIT,
            }),
        ),
    ]);
    object(properties, &["waiter"])
}

fn link_schema() -> Value {
    let mut properties = base_properties();
    properties.extend([
        (
            "kind".to_string(),
            json!({
                "type": "string",
                "enum": ["blocks", "parent", "related", "supersedes", "derived_from"]
            }),
        ),
        ("from_id".to_string(), json!({ "type": "string" })),
        ("to_id".to_string(), json!({ "type": "string" })),
    ]);
    object(properties, &["kind", "from_id", "to_id"])
}

fn evidence_schema() -> Value {
    let mut properties = mutation_properties();
    properties.extend([
        ("id".to_string(), json!({ "type": "string" })),
        (
            "expected_revision".to_string(),
            json!({ "type": "integer", "minimum": 0 }),
        ),
        ("evidence".to_string(), withdrawing_evidence_ref_schema()),
    ]);
    object(properties, &["id", "expected_revision", "evidence"])
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use serde_json::json;

    use crate::{MemoryWorkGraphStore, WorkGraphService, WorkNamespace};

    use super::*;

    /// The family's vocabulary is the item tools' definitions followed by
    /// the work order tools' definitions and then the register tools'
    /// definitions, name for name.
    #[test]
    fn tool_names_match_the_tool_definitions() {
        let defined: Vec<String> = workgraph_tools_list()
            .iter()
            .chain(work_order_tools_list().iter())
            .chain(work_register_tools_list().iter())
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(defined, workgraph_tool_names());
    }

    /// The two answers of a marked write that does not simply commit reach
    /// a tool caller each under a code of its own, never under the store
    /// error's: "nothing was committed, ask again" and "not known, read the
    /// item first" ask for opposite next steps. The code's wire token is its
    /// serde form, and a store failure keeps the store error's code.
    #[test]
    fn marked_write_answers_keep_a_tool_error_code_each() {
        let service_answer = WorkGraphError::AttentionMarkNotMade {
            binding_id: None,
            detail: "one fixed sentence".to_string(),
        };
        let service_text = service_answer.to_string();
        let not_made = map_error(service_answer);
        assert_eq!(not_made.code, WorkGraphToolErrorCode::AttentionMarkNotMade);
        assert_eq!(
            not_made.message, service_text,
            "the tool error's text is the service's answer and nothing more"
        );
        let not_known = map_error(WorkGraphError::CommitNotKnown {
            detail: "the commit call failed".to_string(),
        });
        assert_eq!(not_known.code, WorkGraphToolErrorCode::CommitNotKnown);
        assert_eq!(
            map_error(WorkGraphError::Store("a store failure".to_string())).code,
            WorkGraphToolErrorCode::StoreError
        );
        for (code, token) in [
            (
                WorkGraphToolErrorCode::AttentionMarkNotMade,
                "attention_mark_not_made",
            ),
            (WorkGraphToolErrorCode::CommitNotKnown, "commit_not_known"),
        ] {
            assert_eq!(code.as_str(), token);
            assert_eq!(serde_json::to_value(code).unwrap(), json!(token));
            assert_eq!(
                serde_json::from_value::<WorkGraphToolErrorCode>(json!(token)).unwrap(),
                code
            );
        }
        // The serialized error is the code and the message, nothing else.
        assert_eq!(
            serde_json::to_value(&not_known).unwrap(),
            json!({ "code": "commit_not_known", "message": not_known.message })
        );
    }

    #[tokio::test]
    async fn workgraph_tools_create_and_ready_round_trip() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        let created = handle_workgraph_tools_call(
            &service,
            "workgraph_create",
            &json!({ "title": "tool item", "labels": ["a"] }),
        )
        .await
        .expect("create");
        let id = created["item"]["id"].as_str().expect("id").to_string();
        let ready =
            handle_workgraph_tools_call(&service, "workgraph_ready", &json!({ "labels": ["a"] }))
                .await
                .expect("ready");
        assert_eq!(ready["items"][0]["id"].as_str(), Some(id.as_str()));
    }

    /// Canonical WorkGraph tool operation set, in `make ci` via the crate unit
    /// lane. This is the single hand-authored snapshot of the operation surface;
    /// the drift gate below proves the derived `WorkGraphToolContract` catalog
    /// (`strum::EnumIter` over the enum — no hand list exists in the production
    /// code), the advertised tool list, and the dispatch entry point (`parse`)
    /// all agree with it exactly, in both directions.
    const CANONICAL_WORKGRAPH_TOOL_NAMES: &[&str] = &[
        "workgraph_create",
        "workgraph_get",
        "workgraph_list",
        "workgraph_ready",
        "workgraph_snapshot",
        "workgraph_events",
        "workgraph_claim",
        "workgraph_release",
        "workgraph_update",
        "workgraph_block",
        "workgraph_close",
        "workgraph_link",
        "workgraph_add_evidence",
        "workgraph_policy_escalate",
        "workgraph_attention_reassign",
    ];

    const UNSCOPED_WORKGRAPH_TOOL_NAMES: &[&str] = &[
        "workgraph_create",
        "workgraph_get",
        "workgraph_list",
        "workgraph_ready",
        "workgraph_snapshot",
        "workgraph_events",
        "workgraph_claim",
        "workgraph_release",
        "workgraph_update",
        "workgraph_block",
        "workgraph_close",
        "workgraph_link",
        "workgraph_add_evidence",
    ];

    /// Provider function-parameter validators (Gemini's `parameters` Schema
    /// proto, OpenAI Chat Completions) reject JSON Schema combinators at the
    /// root of a tool schema, so no platform WorkGraph tool may carry one
    /// there. Combinators nested under `properties` are lowered by the
    /// provider clients and are out of scope for this gate.
    #[test]
    fn workgraph_tool_schemas_carry_no_root_level_combinators() {
        const ROOT_COMBINATORS: &[&str] = &["not", "oneOf", "anyOf", "allOf", "if"];
        for contract in WorkGraphToolContract::iter() {
            let schema = contract.schema();
            let root = schema
                .as_object()
                .unwrap_or_else(|| panic!("{} schema root must be an object", contract.name()));
            assert_eq!(
                root.get("type").and_then(Value::as_str),
                Some("object"),
                "{} schema root must declare type object",
                contract.name()
            );
            for keyword in ROOT_COMBINATORS {
                assert!(
                    !root.contains_key(*keyword),
                    "{} carries root-level `{keyword}`",
                    contract.name()
                );
            }
        }
    }

    #[test]
    fn workgraph_claim_advertises_only_relative_leases() {
        for tools in [workgraph_tools_list(), unscoped_workgraph_tools_list()] {
            let claim = tools
                .iter()
                .find(|tool| tool["name"] == "workgraph_claim")
                .expect("claim tool");
            let schema = &claim["inputSchema"];
            let properties = schema["properties"].as_object().expect("properties");
            assert!(!properties.contains_key("lease_expires_at"));
            assert_eq!(properties["lease_seconds"]["type"], "integer");
            assert_eq!(properties["lease_seconds"]["minimum"], 1);
            assert_eq!(
                properties["lease_seconds"]["maximum"],
                crate::types::MAX_WORK_CLAIM_LEASE_SECONDS
            );
            assert_eq!(schema["additionalProperties"], false);
            assert!(
                !schema["required"]
                    .as_array()
                    .expect("required fields")
                    .iter()
                    .any(|field| field == "lease_seconds")
            );
        }
    }

    #[tokio::test]
    async fn workgraph_claim_advertised_leases_round_trip() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        for seconds in [
            None,
            Some(1),
            Some(3600),
            Some(crate::types::MAX_WORK_CLAIM_LEASE_SECONDS),
        ] {
            let created = handle_unscoped_workgraph_tools_call(
                &service,
                "workgraph_create",
                &json!({ "title": "claim lease" }),
            )
            .await
            .expect("create");
            let mut arguments = json!({
                "id": created["item"]["id"],
                "expected_revision": created["item"]["revision"],
                "owner": { "key": { "kind": "agent", "id": "review-worker" } }
            });
            if let Some(seconds) = seconds {
                arguments["lease_seconds"] = json!(seconds);
            }
            let result =
                handle_unscoped_workgraph_tools_call(&service, "workgraph_claim", &arguments)
                    .await
                    .expect("claim with advertised lease");
            let item: crate::WorkItem =
                serde_json::from_value(result["item"].clone()).expect("claimed item");
            assert_eq!(
                item.revision,
                created["item"]["revision"].as_u64().expect("revision") + 1
            );
            let claim = item.claim.expect("claim");
            assert_eq!(
                claim.lease_expires_at,
                seconds.map(|seconds| {
                    claim.claimed_at
                        + chrono::Duration::seconds(
                            i64::try_from(seconds).expect("bounded seconds"),
                        )
                })
            );
        }
    }

    #[tokio::test]
    async fn workgraph_claim_preserves_absolute_compatibility_without_accepting_dual_leases() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        let created = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_create",
            &json!({ "title": "legacy absolute lease" }),
        )
        .await
        .expect("create");
        let expiry = chrono::Utc::now() + chrono::Duration::hours(1);
        let mut arguments = json!({
            "id": created["item"]["id"],
            "expected_revision": created["item"]["revision"],
            "owner": { "key": { "kind": "agent", "id": "review-worker" } },
            "lease_seconds": 3600,
            "lease_expires_at": expiry
        });
        let error = handle_unscoped_workgraph_tools_call(&service, "workgraph_claim", &arguments)
            .await
            .expect_err("ambiguous lease remains invalid");
        assert_eq!(error.code, WorkGraphToolErrorCode::InvalidArguments);
        let unchanged = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_get",
            &json!({ "id": created["item"]["id"] }),
        )
        .await
        .expect("read after rejected claim");
        assert_eq!(unchanged, created);

        arguments
            .as_object_mut()
            .expect("claim arguments")
            .remove("lease_seconds");
        let result = handle_unscoped_workgraph_tools_call(&service, "workgraph_claim", &arguments)
            .await
            .expect("legacy absolute-only claim");
        let item: crate::WorkItem =
            serde_json::from_value(result["item"].clone()).expect("claimed item");
        assert_eq!(item.claim.expect("claim").lease_expires_at, Some(expiry));
    }

    #[test]
    fn workgraph_tool_catalog_matches_canonical_operation_set_without_drift() {
        let canonical = CANONICAL_WORKGRAPH_TOOL_NAMES
            .iter()
            .copied()
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            canonical.len(),
            CANONICAL_WORKGRAPH_TOOL_NAMES.len(),
            "canonical WorkGraph operation names must be unique"
        );

        // The derived contract catalog must equal the canonical set exactly —
        // neither a missing operation nor an undeclared extra.
        let catalog = WorkGraphToolContract::iter()
            .map(|contract| contract.name().to_string())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            catalog.len(),
            WorkGraphToolContract::iter().count(),
            "WorkGraphToolContract variants must not share operation names"
        );
        assert_eq!(
            catalog, canonical,
            "derived WorkGraphToolContract catalog drifted from the canonical operation set"
        );

        // The advertised tool list must expose exactly the canonical surface.
        let advertised = workgraph_tools_list()
            .into_iter()
            .filter_map(|tool| tool["name"].as_str().map(ToString::to_string))
            .collect::<BTreeSet<_>>();
        assert_eq!(
            advertised, canonical,
            "advertised WorkGraph tool list drifted from the canonical operation set"
        );

        // Every canonical operation must route through the single dispatch entry
        // point, and `parse` must reject anything not in the catalog — proving
        // the listed surface and the dispatchable surface are the same set.
        for name in CANONICAL_WORKGRAPH_TOOL_NAMES {
            let contract = WorkGraphToolContract::parse(name)
                .expect("canonical WorkGraph operation must be dispatchable");
            assert_eq!(
                contract.name(),
                *name,
                "dispatch round-trip changed the operation name for {name}"
            );
        }
        let unknown = WorkGraphToolContract::parse("workgraph_not_a_real_tool")
            .expect_err("dispatch must reject operations outside the catalog");
        assert_eq!(unknown.code, WorkGraphToolErrorCode::NotFound);
    }

    #[test]
    fn platform_capability_manifest_is_explicit_about_resolution_and_provenance() {
        let unbound = workgraph_platform_capability_manifest(false);
        assert_eq!(unbound.len(), CANONICAL_WORKGRAPH_TOOL_NAMES.len());
        assert!(unbound.iter().all(|row| {
            row.source == WorkGraphToolSource::Platform
                && row.declared
                && row.name != "workgraph_ensure_items"
        }));
        for name in ["workgraph_policy_escalate", "workgraph_attention_reassign"] {
            let row = unbound
                .iter()
                .find(|row| row.name == name)
                .expect("attention-bound operation is declared by the platform catalog");
            assert!(!row.resolved);
            assert!(row.dispatch_gated);
        }

        let bound = workgraph_platform_capability_manifest(true);
        assert!(bound.iter().all(|row| row.resolved));
        assert!(
            bound
                .iter()
                .filter(|row| row.dispatch_gated)
                .all(|row| matches!(
                    row.name.as_str(),
                    "workgraph_policy_escalate" | "workgraph_attention_reassign"
                ))
        );

        let host = WorkGraphToolCapability::external(
            "workgraph_ensure_items",
            WorkGraphToolSource::Host,
            true,
            false,
        )
        .expect("host composition may explicitly declare its own operation");
        assert_eq!(host.source, WorkGraphToolSource::Host);
    }

    #[tokio::test]
    async fn unscoped_workgraph_tools_exclude_attention_only_operations() {
        let unscoped = unscoped_workgraph_tools_list()
            .into_iter()
            .filter_map(|tool| tool["name"].as_str().map(ToString::to_string))
            .collect::<BTreeSet<_>>();
        let expected = UNSCOPED_WORKGRAPH_TOOL_NAMES
            .iter()
            .copied()
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>();
        assert_eq!(unscoped, expected);
        assert!(!unscoped.contains("workgraph_attention_reassign"));
        assert!(!unscoped.contains("workgraph_policy_escalate"));

        let service = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()));
        let err = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_attention_reassign",
            &json!({
                "binding_id": "attn_1",
                "expected_revision": 1,
                "target": {
                    "kind": "owner",
                    "owner_key": { "kind": "agent", "id": "agent:mob/demo/agent/member" }
                }
            }),
        )
        .await
        .expect_err("attention-only tool is not dispatchable from the unscoped surface");
        assert_eq!(err.code, WorkGraphToolErrorCode::NotFound);

        let err = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_policy_escalate",
            &json!({
                "id": "item-1",
                "expected_revision": 1,
                "completion_policy": { "kind": "host_confirmed" }
            }),
        )
        .await
        .expect_err("policy escalation is not dispatchable from the unscoped surface");
        assert_eq!(err.code, WorkGraphToolErrorCode::NotFound);
    }

    #[test]
    fn workgraph_tool_schemas_do_not_expose_bare_arrays_or_objects() {
        fn assert_schema_is_provider_safe(path: &str, schema: &Value) {
            match schema {
                Value::Object(map) => {
                    let is_array = map.get("type").and_then(Value::as_str) == Some("array");
                    assert!(
                        !is_array || map.contains_key("items"),
                        "{path} is an array schema without items"
                    );

                    let is_object = map.get("type").and_then(Value::as_str) == Some("object");
                    assert!(
                        !is_object || map.contains_key("properties"),
                        "{path} is an object schema without properties"
                    );

                    for (key, value) in map {
                        assert_schema_is_provider_safe(&format!("{path}.{key}"), value);
                    }
                }
                Value::Array(items) => {
                    for (index, value) in items.iter().enumerate() {
                        assert_schema_is_provider_safe(&format!("{path}[{index}]"), value);
                    }
                }
                _ => {}
            }
        }

        for tool in all_workgraph_tool_definitions() {
            let name = tool["name"].as_str().expect("tool name");
            assert_schema_is_provider_safe(name, &tool["inputSchema"]);
        }
    }

    /// The hosted tools are named by their own contract and by no catalog
    /// list: their names are pinned to their definitions, none is a name of
    /// the released catalog, each is found by its name, and each schema has
    /// the root the catalog's schemas have.
    #[test]
    fn hosted_tools_are_named_by_their_contract_and_by_no_catalog_list() {
        const ROOT_COMBINATORS: &[&str] = &["not", "oneOf", "anyOf", "allOf", "if"];
        let hosted_names = workgraph_hosted_tool_names();
        assert_eq!(
            hosted_names,
            vec![
                "workgraph_wait",
                "workgraph_wait_status",
                "workgraph_unblock"
            ]
        );
        // The released catalog's own names. `workgraph_tool_names()` holds
        // them first and ends with the work order and register tools, which
        // no catalog list and no hosted contract defines.
        let catalog_names: Vec<&str> = WorkGraphToolContract::iter()
            .map(|contract| contract.name())
            .collect();
        assert_eq!(
            workgraph_tool_names()[..catalog_names.len()],
            catalog_names[..]
        );
        let every_definition: Vec<String> = all_workgraph_tool_definitions()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        let every_name: Vec<&str> = catalog_names
            .iter()
            .chain(hosted_names.iter())
            .copied()
            .collect();
        assert_eq!(every_definition, every_name);

        for contract in WorkGraphHostedToolContract::iter() {
            let name = contract.name();
            assert!(!catalog_names.contains(&name), "{name} is a catalog name");
            assert!(
                !workgraph_tool_names().contains(&name),
                "{name} is a name of the family's own list"
            );
            assert!(
                WorkGraphToolContract::parse(name).is_err(),
                "{name} is not of the released catalog"
            );
            assert_eq!(WorkGraphHostedToolContract::from_name(name), Some(contract));
            for catalog in [workgraph_tools_list(), unscoped_workgraph_tools_list()] {
                assert!(
                    catalog.iter().all(|tool| tool["name"] != name),
                    "{name} is listed by a catalog"
                );
            }
            let schema = contract.schema();
            let root = schema.as_object().expect("schema root is an object");
            assert_eq!(root.get("type").and_then(Value::as_str), Some("object"));
            for keyword in ROOT_COMBINATORS {
                assert!(
                    !root.contains_key(*keyword),
                    "{name} carries root-level `{keyword}`"
                );
            }
        }
        assert_eq!(
            WorkGraphHostedToolContract::from_name("workgraph_create"),
            None
        );
        assert!(WorkGraphHostedToolContract::Wait.is_unscoped_surface_allowed());
    }

    fn listed_tool<'a>(tools: &'a [Value], name: &str) -> &'a Value {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .expect("the tool is listed")
    }

    #[test]
    fn workgraph_add_evidence_advertises_withdraws_and_create_does_not() {
        let tools = workgraph_tools_list();
        let add_evidence = listed_tool(&tools, "workgraph_add_evidence");
        assert_eq!(
            add_evidence["inputSchema"]["properties"]["evidence"]["properties"]["withdraws"],
            json!({ "type": "array", "items": { "type": "string" } })
        );
        let description = add_evidence["description"]
            .as_str()
            .expect("tool description");
        assert!(description.contains("`withdraws`"), "{description}");
        // A create has no earlier evidence on its item to withdraw.
        let create = listed_tool(&tools, "workgraph_create");
        assert!(
            create["inputSchema"]["properties"]["evidence_refs"]["items"]["properties"]
                .get("withdraws")
                .is_none()
        );
    }

    /// An item with one evidence ref, `e1`, created and evidenced through the
    /// tools.
    async fn tool_item_with_evidence(service: &WorkGraphService) -> Value {
        let created = handle_workgraph_tools_call(
            service,
            "workgraph_create",
            &json!({ "title": "evidence withdrawal" }),
        )
        .await
        .expect("create");
        let evidenced = handle_workgraph_tools_call(
            service,
            "workgraph_add_evidence",
            &json!({
                "id": created["item"]["id"],
                "expected_revision": created["item"]["revision"],
                "evidence": { "kind": "finding", "id": "e1", "summary": "first reading" }
            }),
        )
        .await
        .expect("first evidence");
        evidenced["item"].clone()
    }

    #[tokio::test]
    async fn workgraph_add_evidence_records_a_withdrawal_on_the_later_ref() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        let item = tool_item_with_evidence(&service).await;
        let withdrawn = handle_workgraph_tools_call(
            &service,
            "workgraph_add_evidence",
            &json!({
                "id": item["id"],
                "expected_revision": item["revision"],
                "evidence": {
                    "kind": "finding",
                    "id": "e2",
                    "summary": "corrected reading",
                    "withdraws": ["e1"]
                }
            }),
        )
        .await
        .expect("withdrawing evidence");
        let refs = &withdrawn["item"]["evidence_refs"];
        assert_eq!(refs[1]["withdraws"], json!(["e1"]), "{refs}");
        assert_eq!(
            refs[0], item["evidence_refs"][0],
            "the withdrawn ref is unchanged"
        );
        let read =
            handle_workgraph_tools_call(&service, "workgraph_get", &json!({ "id": item["id"] }))
                .await
                .expect("read back");
        assert_eq!(
            &read["item"]["evidence_refs"], refs,
            "the relation is stored"
        );
    }

    #[tokio::test]
    async fn workgraph_add_evidence_refuses_an_invalid_withdrawal_without_writing() {
        let service = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        let item = tool_item_with_evidence(&service).await;
        let error = handle_workgraph_tools_call(
            &service,
            "workgraph_add_evidence",
            &json!({
                "id": item["id"],
                "expected_revision": item["revision"],
                "evidence": { "kind": "finding", "id": "e2", "withdraws": ["e9"] }
            }),
        )
        .await
        .expect_err("a withdrawal must name earlier evidence on the same item");
        assert_eq!(
            error.code,
            WorkGraphToolErrorCode::InvalidArguments,
            "{}",
            error.message
        );
        let read =
            handle_workgraph_tools_call(&service, "workgraph_get", &json!({ "id": item["id"] }))
                .await
                .expect("read back");
        assert_eq!(read["item"], item, "a refused withdrawal writes nothing");
    }

    // --- a write's answer and an item's targets ---

    const FINISH_BY: &str = "2031-05-06T07:08:09Z";
    const LATER_FINISH_BY: &str = "2032-01-02T03:04:05Z";

    /// A service over each bundled store. The directory is the SQLite
    /// store's and lives as long as the row holds it.
    fn both_stores() -> Vec<(&'static str, WorkGraphService, Option<tempfile::TempDir>)> {
        let dir = tempfile::tempdir().expect("temporary directory");
        let sqlite =
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open");
        vec![
            (
                "memory",
                WorkGraphService::with_scope(
                    Arc::new(MemoryWorkGraphStore::new()),
                    "realm",
                    WorkNamespace::default(),
                ),
                None,
            ),
            (
                "sqlite",
                WorkGraphService::with_scope(Arc::new(sqlite), "realm", WorkNamespace::default()),
                Some(dir),
            ),
        ]
    }

    /// One tool call as an agent's dispatch makes it: a write that names no
    /// answer answers its receipt, a list its rows.
    async fn agent_call(service: &WorkGraphService, name: &str, arguments: Value) -> Value {
        run_workgraph_tools_call(
            service,
            name,
            &arguments,
            MutationAnswer::Receipt,
            &LinkScope::Whole,
        )
        .await
        .unwrap_or_else(|error| panic!("{name}: {} ({})", error.message, error.code))
    }

    /// A RECEIPT NAMES A CHANGE OF THE FINISH-BY TARGET. A create that
    /// gives the item a target names it in what it changed. An update that
    /// sets the target names the field and the new target; one that clears
    /// it names the field and no target, and the item then holds none. A
    /// write that leaves the target alone says nothing of it.
    #[tokio::test]
    async fn a_write_that_changes_the_finish_by_target_answers_a_receipt_that_names_it() {
        for (store, service, _dir) in both_stores() {
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY }),
            )
            .await;
            let receipt = &created["receipt"];
            assert_eq!(receipt["changed"]["kind"], "created", "{store}: {created}");
            assert_eq!(
                receipt["changed"]["finish_by"], FINISH_BY,
                "{store}: a create that gives a target names it: {created}"
            );
            let id = receipt["id"].clone();

            let set = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": receipt["revision"],
                    "finish_by": { "op": "set", "value": LATER_FINISH_BY },
                }),
            )
            .await;
            let changed = &set["receipt"]["changed"];
            assert_eq!(changed["kind"], "updated", "{store}: {set}");
            assert_eq!(changed["fields"], json!(["finish_by"]), "{store}: {set}");
            assert_eq!(changed["finish_by"], LATER_FINISH_BY, "{store}: {set}");

            let renamed = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": set["receipt"]["revision"],
                    "title": "renamed, the target left alone",
                }),
            )
            .await;
            let changed = &renamed["receipt"]["changed"];
            assert_eq!(changed["fields"], json!(["title"]), "{store}: {renamed}");
            assert!(
                changed.get("finish_by").is_none(),
                "{store}: an update that leaves the target alone names none: {renamed}"
            );

            let cleared = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": renamed["receipt"]["revision"],
                    "title": "renamed again",
                    "finish_by": { "op": "clear" },
                }),
            )
            .await;
            let changed = &cleared["receipt"]["changed"];
            assert_eq!(
                changed["fields"],
                json!(["title", "finish_by"]),
                "{store}: {cleared}"
            );
            assert!(
                changed.get("finish_by").is_none(),
                "{store}: a cleared target is named as a field and has no value: {cleared}"
            );
            let read = agent_call(&service, "workgraph_get", json!({ "id": id })).await;
            assert!(
                read["item"].get("finish_by").is_none(),
                "{store}: the item holds no target after the clear: {read}"
            );

            let plain = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "no target" }),
            )
            .await;
            assert!(
                plain["receipt"]["changed"].get("finish_by").is_none(),
                "{store}: a create without a target names none: {plain}"
            );
        }
    }

    /// A WHOLE ANSWER IS THE ITEM WITH ITS TARGET. Every write that is asked
    /// for the whole item answers it as a read does: the released members
    /// and, beside them, the finish-by target the item holds.
    #[tokio::test]
    async fn a_whole_answer_of_a_write_is_the_item_with_its_target() {
        for (store, service, _dir) in both_stores() {
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY, "answer": "full" }),
            )
            .await;
            let mut item = created["item"].clone();
            assert_eq!(item["finish_by"], FINISH_BY, "{store}: create: {created}");
            let id = item["id"].clone();
            for (name, arguments) in [
                (
                    "workgraph_add_evidence",
                    json!({ "evidence": { "kind": "finding", "id": "e1" } }),
                ),
                (
                    "workgraph_claim",
                    json!({ "owner": { "key": { "kind": "agent", "id": "a-worker" } } }),
                ),
                ("workgraph_update", json!({ "title": "renamed" })),
                ("workgraph_release", json!({})),
                ("workgraph_block", json!({})),
                ("workgraph_unblock", json!({})),
                ("workgraph_close", json!({ "status": "cancelled" })),
            ] {
                let mut arguments = arguments;
                arguments["id"] = id.clone();
                arguments["expected_revision"] = item["revision"].clone();
                arguments["answer"] = json!("full");
                let answered = agent_call(&service, name, arguments).await;
                assert!(
                    answered.get("receipt").is_none(),
                    "{store}: {name} asked whole answers no receipt: {answered}"
                );
                assert_eq!(
                    answered["item"]["finish_by"], FINISH_BY,
                    "{store}: {name} answers the item with its target: {answered}"
                );
                assert_eq!(answered["item"]["id"], id, "{store}: {name}");
                assert!(
                    answered["item"]["revision"].as_u64() > item["revision"].as_u64(),
                    "{store}: {name} moved the item: {answered}"
                );
                item = answered["item"].clone();
            }
        }
    }

    /// A LIST NAMES THE TARGET IN BOTH ITS FORMS. A row of `workgraph_list`
    /// and of `workgraph_ready` names the finish-by target of an item that
    /// has one and nothing for an item that has none; the same lists asked
    /// whole answer each item with its target.
    #[tokio::test]
    async fn a_list_names_the_finish_by_target_in_its_rows_and_in_its_whole_items() {
        for (store, service, _dir) in both_stores() {
            let with = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY }),
            )
            .await["receipt"]["id"]
                .clone();
            let without = agent_call(&service, "workgraph_create", json!({ "title": "none" }))
                .await["receipt"]["id"]
                .clone();
            for name in ["workgraph_list", "workgraph_ready"] {
                let rows = agent_call(&service, name, json!({})).await;
                let row = |id: &Value| {
                    rows["rows"]
                        .as_array()
                        .and_then(|rows| rows.iter().find(|row| &row["id"] == id))
                        .unwrap_or_else(|| panic!("{store}: {name}: no row of {id}: {rows}"))
                        .clone()
                };
                assert_eq!(
                    row(&with)["finish_by"],
                    FINISH_BY,
                    "{store}: {name}: {rows}"
                );
                assert!(
                    row(&without).get("finish_by").is_none(),
                    "{store}: {name}: an item without a target has none in its row: {rows}"
                );

                let whole = agent_call(&service, name, json!({ "answer": "full" })).await;
                let item = |id: &Value| {
                    whole["items"]
                        .as_array()
                        .and_then(|items| items.iter().find(|item| &item["id"] == id))
                        .unwrap_or_else(|| panic!("{store}: {name}: no item of {id}: {whole}"))
                        .clone()
                };
                assert_eq!(
                    item(&with)["finish_by"],
                    FINISH_BY,
                    "{store}: {name}: {whole}"
                );
                assert!(
                    item(&without).get("finish_by").is_none(),
                    "{store}: {name}: {whole}"
                );
            }
        }
    }

    /// A ROW SAYS NOTHING OF A TARGET THE ITEM DOES NOT HAVE, AND STAYS
    /// SHORT WITH ONE. The row of an item without a finish-by target is the
    /// row a list answered before items had targets: the same members with
    /// the item's own values, and no other. Once the item has a target its
    /// row is that row and `finish_by`; once the target is cleared the row
    /// is the earlier one again. A page whose every row names a target
    /// stays within the bound a row had, and so does its fullest row (a
    /// holder, a due time, a target and more labels than a row repeats).
    #[tokio::test]
    async fn a_row_names_a_target_only_where_the_item_has_one_and_stays_within_its_bound() {
        /// The most bytes one row takes in a page, with or without a target.
        const ROW_BYTES: usize = 600;
        const DUE_AT: &str = "2030-03-04T05:06:07Z";
        const PAST_DUE_AT: &str = "2020-03-04T05:06:07Z";

        /// The item as a read answers it, and its row in the list.
        async fn item_and_row(service: &WorkGraphService, id: &Value) -> (Value, Value) {
            let item =
                agent_call(service, "workgraph_get", json!({ "id": id })).await["item"].clone();
            let rows = agent_call(service, "workgraph_list", json!({})).await;
            let row = rows["rows"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| &row["id"] == id))
                .unwrap_or_else(|| panic!("no row of {id}: {rows}"))
                .clone();
            (item, row)
        }

        /// The row of `item` as a list answered it before items had
        /// targets: these members, and no other.
        fn row_without_a_target(item: &Value) -> Value {
            json!({
                "id": item["id"],
                "title": item["title"],
                "status": item["status"],
                "priority": item["priority"],
                "revision": item["revision"],
                "due_at": item["due_at"],
                "labels": item["labels"],
                "evidence_count": 0,
                "created_at": item["created_at"],
                "updated_at": item["updated_at"],
            })
        }

        for (store, service, _dir) in both_stores() {
            let description = "a long description of the work. ".repeat(120);
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({
                    "title": "first without a target",
                    "description": description,
                    "priority": "high",
                    "labels": ["notes", "release"],
                    "due_at": DUE_AT,
                }),
            )
            .await;
            let id = created["receipt"]["id"].clone();

            let (item, row) = item_and_row(&service, &id).await;
            assert!(item.get("finish_by").is_none(), "{store}: {item}");
            assert_eq!(
                row,
                row_without_a_target(&item),
                "{store}: the row of an item without a target is the row as it was"
            );

            let set = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": item["revision"],
                    "finish_by": { "op": "set", "value": FINISH_BY },
                }),
            )
            .await;
            let (item, row) = item_and_row(&service, &id).await;
            assert_eq!(item["revision"], set["receipt"]["revision"], "{store}");
            let mut with_the_target = row_without_a_target(&item);
            with_the_target["finish_by"] = json!(FINISH_BY);
            assert_eq!(
                row, with_the_target,
                "{store}: with a target the row is the same row and the target"
            );

            agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": item["revision"],
                    "finish_by": { "op": "clear" },
                }),
            )
            .await;
            let (item, row) = item_and_row(&service, &id).await;
            assert_eq!(
                row,
                row_without_a_target(&item),
                "{store}: after the clear the row names no target again"
            );
            agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": item["revision"],
                    "finish_by": { "op": "set", "value": LATER_FINISH_BY },
                }),
            )
            .await;

            // A page whose every row names a target.
            let many_labels = (0..12).map(|n| format!("label-{n:02}")).collect::<Vec<_>>();
            let held = agent_call(
                &service,
                "workgraph_create",
                json!({
                    "title": "held by a worker",
                    "description": description,
                    "priority": "high",
                    "labels": ["notes", "release"],
                    "finish_by": FINISH_BY,
                }),
            )
            .await;
            agent_call(
                &service,
                "workgraph_claim",
                json!({
                    "id": held["receipt"]["id"],
                    "expected_revision": held["receipt"]["revision"],
                    "owner": {
                        "key": { "kind": "agent", "id": "notes-writer" },
                        "display_name": "Notes writer"
                    },
                }),
            )
            .await;
            let evidenced = agent_call(
                &service,
                "workgraph_create",
                json!({
                    "title": "with five references",
                    "description": description,
                    "priority": "high",
                    "labels": ["release"],
                    "finish_by": FINISH_BY,
                }),
            )
            .await;
            let mut revision = evidenced["receipt"]["revision"].clone();
            for n in 0..5 {
                let added = agent_call(
                    &service,
                    "workgraph_add_evidence",
                    json!({
                        "id": evidenced["receipt"]["id"],
                        "expected_revision": revision,
                        "evidence": {
                            "kind": "finding",
                            "id": format!("e{n}"),
                            "summary": "what was found. ".repeat(20),
                        },
                    }),
                )
                .await;
                revision = added["receipt"]["revision"].clone();
            }
            // The fullest row: an owner, a due time (past, so the item can
            // be held), a target, more labels than a row repeats.
            let fullest = agent_call(
                &service,
                "workgraph_create",
                json!({
                    "title": "with twelve labels, a due time and a holder",
                    "description": description,
                    "priority": "high",
                    "labels": many_labels,
                    "due_at": PAST_DUE_AT,
                    "finish_by": FINISH_BY,
                }),
            )
            .await;
            agent_call(
                &service,
                "workgraph_claim",
                json!({
                    "id": fullest["receipt"]["id"],
                    "expected_revision": fullest["receipt"]["revision"],
                    "owner": {
                        "key": { "kind": "agent", "id": "release-reviewer" },
                        "display_name": "Release reviewer"
                    },
                }),
            )
            .await;

            let page = agent_call(&service, "workgraph_list", json!({})).await;
            let rows = page["rows"]
                .as_array()
                .unwrap_or_else(|| panic!("{store}: no rows: {page}"));
            assert_eq!(rows.len(), 4, "{store}: {page}");
            for row in rows {
                assert!(
                    row["finish_by"].is_string(),
                    "{store}: every row of this page names a target: {row}"
                );
            }
            let fullest_row = rows
                .iter()
                .find(|row| row["id"] == fullest["receipt"]["id"])
                .unwrap_or_else(|| panic!("{store}: no row of the fullest item: {page}"));
            assert_eq!(fullest_row["owner"]["id"], "release-reviewer", "{store}");
            assert_eq!(fullest_row["due_at"], PAST_DUE_AT, "{store}");
            assert_eq!(fullest_row["finish_by"], FINISH_BY, "{store}");
            assert_eq!(
                fullest_row["labels"].as_array().map(Vec::len),
                Some(8),
                "{store}"
            );
            assert_eq!(fullest_row["labels_total"], 12, "{store}");
            let bytes = page.to_string().len();
            let fullest_bytes = fullest_row.to_string().len();
            let longest = rows
                .iter()
                .map(|row| row.to_string().len())
                .max()
                .unwrap_or(0);
            println!(
                "{store}: a page of {} rows that each name a target takes {bytes} bytes (bound {}); its fullest row takes {fullest_bytes} bytes and its longest {longest} (bound {ROW_BYTES})",
                rows.len(),
                rows.len() * ROW_BYTES,
            );
            assert_eq!(
                fullest_bytes, longest,
                "{store}: the fullest row is the longest"
            );
            assert!(
                bytes <= rows.len() * ROW_BYTES,
                "{store}: {bytes} bytes for {} rows",
                rows.len()
            );
            assert!(longest <= ROW_BYTES, "{store}: a row of {longest} bytes");
        }
    }

    // --- a read made after a write ---

    /// A store over one of the bundled stores that counts every read of
    /// targets (alone, or in one read with their items) and, when told to,
    /// fails them. Every other call is the bundled store's.
    struct TargetsReadProbe {
        inner: Arc<dyn crate::WorkGraphStore>,
        reads: std::sync::atomic::AtomicUsize,
        failure: std::sync::Mutex<Option<String>>,
    }

    impl TargetsReadProbe {
        fn over(inner: Arc<dyn crate::WorkGraphStore>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                reads: std::sync::atomic::AtomicUsize::new(0),
                failure: std::sync::Mutex::new(None),
            })
        }

        /// The reads of targets since the last [`Self::forget`].
        fn reads(&self) -> usize {
            self.reads.load(std::sync::atomic::Ordering::SeqCst)
        }

        fn forget(&self) {
            self.reads.store(0, std::sync::atomic::Ordering::SeqCst);
        }

        /// Fail every read of targets with a store error of `text`, or
        /// answer them again with `None`.
        fn fail_with(&self, text: Option<&str>) {
            *self.failure.lock().expect("failure") = text.map(str::to_string);
        }

        /// Counts one read of targets and answers the failure the probe was
        /// told to give, if any.
        fn count_a_read_of_targets(&self) -> Result<(), WorkGraphError> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match self.failure.lock().expect("failure").clone() {
                Some(text) => Err(WorkGraphError::Store(text)),
                None => Ok(()),
            }
        }
    }

    #[async_trait::async_trait]
    impl crate::WorkGraphStore for TargetsReadProbe {
        fn kind(&self) -> crate::WorkGraphStoreKind {
            self.inner.kind()
        }

        // The store behind the probe is told what the host states of the
        // ledger, as a store that wraps another forwards it.
        fn attention_ledger_host_stated(&self, statement: &crate::AttentionLedgerHostStart) {
            self.inner.attention_ledger_host_stated(statement);
        }

        // What the bundled store says about audiences is the bundled
        // store's too: a store that wraps another forwards it.
        fn keeps_audiences(&self) -> bool {
            self.inner.keeps_audiences()
        }

        fn reads_items_with_their_targets_at_once(&self) -> bool {
            self.inner.reads_items_with_their_targets_at_once()
        }

        async fn opt_into_named_audiences(&self) -> Result<(), WorkGraphError> {
            self.inner.opt_into_named_audiences().await
        }

        async fn audience_history(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<crate::WorkGraphAudienceHistory, WorkGraphError> {
            self.inner.audience_history(realm_id, namespace).await
        }

        async fn reader_is_given_item(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            id: &crate::WorkItemId,
            reader: &crate::WorkGraphAudienceGrant,
        ) -> Result<bool, WorkGraphError> {
            self.inner
                .reader_is_given_item(realm_id, namespace, id, reader)
                .await
        }

        async fn latest_event_seq_for_reader(
            &self,
            filter: WorkGraphEventFilter,
            reader: &crate::WorkGraphAudienceGrant,
        ) -> Result<Option<i64>, WorkGraphError> {
            self.inner.latest_event_seq_for_reader(filter, reader).await
        }

        async fn get_store_time_utc(
            &self,
        ) -> Result<chrono::DateTime<chrono::Utc>, WorkGraphError> {
            self.inner.get_store_time_utc().await
        }

        async fn insert_item(
            &self,
            item: crate::WorkItem,
            event: crate::WorkGraphEvent,
        ) -> Result<crate::WorkItem, WorkGraphError> {
            self.inner.insert_item(item, event).await
        }

        async fn update_item_cas(
            &self,
            item: crate::WorkItem,
            expected_previous_revision: u64,
            event: crate::WorkGraphEvent,
        ) -> Result<crate::WorkItem, WorkGraphError> {
            self.inner
                .update_item_cas(item, expected_previous_revision, event)
                .await
        }

        async fn update_item_and_attention_cas(
            &self,
            item: crate::WorkItem,
            expected_previous_revision: u64,
            item_event: crate::WorkGraphEvent,
            attention_updates: Vec<(crate::WorkAttentionBinding, u64, crate::WorkGraphEvent)>,
        ) -> Result<crate::WorkItem, WorkGraphError> {
            self.inner
                .update_item_and_attention_cas(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                )
                .await
        }

        async fn get_item(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            id: &crate::WorkItemId,
        ) -> Result<Option<crate::WorkItem>, WorkGraphError> {
            self.inner.get_item(realm_id, namespace, id).await
        }

        async fn list_items(
            &self,
            filter: crate::WorkItemFilter,
        ) -> Result<Vec<crate::WorkItem>, WorkGraphError> {
            self.inner.list_items(filter).await
        }

        async fn list_attention_matching_bounded(
            &self,
            filter: crate::AttentionListRequest,
            observed_at: chrono::DateTime<chrono::Utc>,
            limit: usize,
        ) -> Result<Vec<crate::WorkAttentionBinding>, WorkGraphError> {
            self.inner
                .list_attention_matching_bounded(filter, observed_at, limit)
                .await
        }

        async fn insert_edge(
            &self,
            edge: crate::types::WorkEdge,
            event: crate::WorkGraphEvent,
        ) -> Result<crate::types::WorkEdge, WorkGraphError> {
            self.inner.insert_edge(edge, event).await
        }

        async fn list_edges(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<Vec<crate::types::WorkEdge>, WorkGraphError> {
            self.inner.list_edges(realm_id, namespace).await
        }

        async fn list_events(
            &self,
            filter: WorkGraphEventFilter,
        ) -> Result<Vec<crate::WorkGraphEvent>, WorkGraphError> {
            self.inner.list_events(filter).await
        }

        fn keeps_item_targets(&self) -> bool {
            self.inner.keeps_item_targets()
        }

        async fn claim_item_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            request: ClaimWorkItemRequest,
            observed_at: chrono::DateTime<chrono::Utc>,
        ) -> Result<Option<crate::WorkItem>, WorkGraphError> {
            self.inner
                .claim_item_atomically(realm_id, namespace, request, observed_at)
                .await
        }

        async fn reconcile_child_join_atomically(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            parent_id: &crate::WorkItemId,
            expected_revision: u64,
            observed_at: chrono::DateTime<chrono::Utc>,
        ) -> Result<Option<crate::WorkItem>, WorkGraphError> {
            self.inner
                .reconcile_child_join_atomically(
                    realm_id,
                    namespace,
                    parent_id,
                    expected_revision,
                    observed_at,
                )
                .await
        }

        async fn list_attention(
            &self,
            filter: crate::AttentionListRequest,
        ) -> Result<Vec<crate::WorkAttentionBinding>, WorkGraphError> {
            self.inner.list_attention(filter).await
        }

        async fn read_item_targets(
            &self,
            items: &[crate::types::WorkItemRef],
        ) -> Result<Vec<crate::WorkItemTargets>, WorkGraphError> {
            self.count_a_read_of_targets()?;
            self.inner.read_item_targets(items).await
        }

        // The four reads that answer items with their targets are the
        // bundled store's own single reads. Each is a read of targets: it is
        // counted, and failed when the probe is told to fail them, so no row
        // goes green because a read of targets went past the probe.

        async fn get_item_with_targets(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
            id: &crate::WorkItemId,
        ) -> Result<Option<(crate::WorkItem, crate::WorkItemTargets)>, WorkGraphError> {
            self.count_a_read_of_targets()?;
            self.inner
                .get_item_with_targets(realm_id, namespace, id)
                .await
        }

        async fn list_items_with_targets(
            &self,
            filter: crate::WorkItemFilter,
        ) -> Result<(Vec<crate::WorkItem>, Vec<crate::WorkItemTargets>), WorkGraphError> {
            self.count_a_read_of_targets()?;
            self.inner.list_items_with_targets(filter).await
        }

        async fn read_namespace_graph_with_targets(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<
            (
                chrono::DateTime<chrono::Utc>,
                Vec<crate::WorkItem>,
                Vec<crate::WorkItemTargets>,
                Vec<crate::types::WorkEdge>,
            ),
            WorkGraphError,
        > {
            self.count_a_read_of_targets()?;
            self.inner
                .read_namespace_graph_with_targets(realm_id, namespace)
                .await
        }

        async fn read_namespace_snapshot_with_targets(
            &self,
            realm_id: &str,
            namespace: &WorkNamespace,
        ) -> Result<(crate::WorkGraphNamespaceRead, Vec<crate::WorkItemTargets>), WorkGraphError>
        {
            self.count_a_read_of_targets()?;
            self.inner
                .read_namespace_snapshot_with_targets(realm_id, namespace)
                .await
        }

        async fn insert_item_with_targets(
            &self,
            item: crate::WorkItem,
            event: crate::WorkGraphEvent,
            targets: crate::WorkItemTargets,
        ) -> Result<crate::WorkItem, WorkGraphError> {
            self.inner
                .insert_item_with_targets(item, event, targets)
                .await
        }

        async fn update_item_with_targets_cas(
            &self,
            item: crate::WorkItem,
            expected_previous_revision: u64,
            event: crate::WorkGraphEvent,
            targets: crate::WorkItemTargetsUpdate,
        ) -> Result<(crate::WorkItem, crate::WorkItemTargets), WorkGraphError> {
            self.inner
                .update_item_with_targets_cas(item, expected_previous_revision, event, targets)
                .await
        }
    }

    /// A service over a probe of each bundled store. The directory is the
    /// SQLite store's and lives as long as the row holds it.
    fn probed_stores() -> Vec<(
        &'static str,
        WorkGraphService,
        Arc<TargetsReadProbe>,
        Option<tempfile::TempDir>,
    )> {
        let dir = tempfile::tempdir().expect("temporary directory");
        let sqlite =
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite")).expect("open");
        let memory = TargetsReadProbe::over(Arc::new(MemoryWorkGraphStore::new()));
        let sqlite = TargetsReadProbe::over(Arc::new(sqlite));
        vec![
            (
                "memory",
                WorkGraphService::with_scope(memory.clone(), "realm", WorkNamespace::default()),
                memory,
                None,
            ),
            (
                "sqlite",
                WorkGraphService::with_scope(sqlite.clone(), "realm", WorkNamespace::default()),
                sqlite,
                Some(dir),
            ),
        ]
    }

    /// A RECEIPT COSTS NO READ OF THE TARGETS, AND AN UPDATE ASKS NONE
    /// AFTER ITS WRITE. An update that keeps the item's target and answers
    /// a receipt asks the store for no targets: the receipt names none. The
    /// same update asked whole answers the item with the target it keeps
    /// from its own write, and reads none either. An update that names a
    /// target answers from its own write as well, whichever answer it gives.
    /// That is so for a reader of every audience and, once the realm and
    /// namespace has held an audience, for a reader an audience could hide
    /// something from: its update was admitted on the item it was given and
    /// is bound to that revision, and its answer is of its own write. The
    /// row prints both counts.
    #[tokio::test]
    async fn an_update_that_keeps_the_target_and_answers_a_receipt_reads_no_targets() {
        for (store, service, probe, _dir) in probed_stores() {
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY }),
            )
            .await;
            let id = created["receipt"]["id"].clone();
            probe.forget();

            let renamed = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": created["receipt"]["revision"],
                    "title": "renamed, the target kept",
                }),
            )
            .await;
            assert_eq!(
                renamed["receipt"]["changed"]["fields"],
                json!(["title"]),
                "{store}: {renamed}"
            );
            assert_eq!(
                probe.reads(),
                0,
                "{store}: an update that keeps the target and answers a receipt reads no targets"
            );

            let whole = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": renamed["receipt"]["revision"],
                    "title": "renamed again, asked whole",
                    "answer": "full",
                }),
            )
            .await;
            assert_eq!(whole["item"]["finish_by"], FINISH_BY, "{store}: {whole}");
            assert_eq!(
                probe.reads(),
                0,
                "{store}: the same update asked whole answers from its own write and reads no targets"
            );

            probe.forget();
            let set = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": whole["item"]["revision"],
                    "finish_by": { "op": "set", "value": LATER_FINISH_BY },
                }),
            )
            .await;
            assert_eq!(
                set["receipt"]["changed"]["finish_by"], LATER_FINISH_BY,
                "{store}: {set}"
            );
            let cleared = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": set["receipt"]["revision"],
                    "finish_by": { "op": "clear" },
                    "answer": "full",
                }),
            )
            .await;
            assert!(
                cleared["item"].get("finish_by").is_none(),
                "{store}: {cleared}"
            );
            assert_eq!(
                probe.reads(),
                0,
                "{store}: an update that names a target answers from its own write"
            );

            // The count is the same once the realm and namespace has held
            // an audience: the host opts the store in and writes an item
            // with an audience there. The item gets its target back.
            let finance = crate::WorkAudience::new("finance").expect("an audience name");
            let host = service.clone().with_audience_grant(
                crate::WorkGraphAudienceGrant::host().assigning([finance.clone()]),
            );
            host.store()
                .opt_into_named_audiences()
                .await
                .expect("the host's opt-in");
            host.create_with_audience(
                crate::CreateWorkItemRequest {
                    title: "an item with an audience".to_string(),
                    ..Default::default()
                },
                finance,
            )
            .await
            .expect("an item with an audience");
            let set_again = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": cleared["item"]["revision"],
                    "finish_by": { "op": "set", "value": FINISH_BY },
                }),
            )
            .await;
            let mut revision = set_again["receipt"]["revision"].clone();
            let mut counts = Vec::new();
            for (reader, asked_by) in [
                ("a reader of every audience", &host),
                ("a reader an audience could hide something from", &service),
            ] {
                probe.forget();
                let whole = agent_call(
                    asked_by,
                    "workgraph_update",
                    json!({
                        "id": id,
                        "expected_revision": revision,
                        "title": format!("asked whole by {reader}"),
                        "answer": "full",
                    }),
                )
                .await;
                assert_eq!(whole["item"]["finish_by"], FINISH_BY, "{store}: {whole}");
                revision = whole["item"]["revision"].clone();
                counts.push(probe.reads());
            }
            println!(
                "{store}: an update asked whole reads the targets: a reader of every audience \
                 {}, a reader an audience could hide something from {} (its realm and namespace \
                 has held an audience)",
                counts[0], counts[1]
            );
            assert_eq!(
                counts,
                [0, 0],
                "{store}: an update asked whole answers from its own write for both readers"
            );
        }
    }

    /// A COMMITTED WRITE IS NEVER ANSWERED AS A FAILURE FOR A READ MADE
    /// AFTER IT. A write that is no create and no update, asked for the
    /// whole item, reads the item's targets after it committed. Where that
    /// read fails the call still succeeds: it answers the item as the write
    /// left it, its released members exactly and no target, and beside it
    /// `targets_not_read` with the one cause, so the caller reads the item
    /// and does not repeat the write. An update asks no such read: asked
    /// whole while the targets cannot be read alone, it answers the item
    /// with the target it keeps, from its own write, and nothing beside it.
    /// A receipt asks no targets and is answered as ever. A read back shows
    /// every write committed, and the target the item holds.
    #[tokio::test]
    async fn a_write_asked_whole_whose_targets_cannot_be_read_answers_the_item_and_says_so() {
        for (store, service, probe, _dir) in probed_stores() {
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY }),
            )
            .await;
            let id = created["receipt"]["id"].clone();
            let item_id: crate::WorkItemId = serde_json::from_value(id.clone()).expect("item id");
            let mut revision = created["receipt"]["revision"].clone();

            probe.fail_with(Some("the targets cannot be read"));
            for (name, arguments) in [
                (
                    "workgraph_add_evidence",
                    json!({ "evidence": { "kind": "finding", "id": "e1" } }),
                ),
                (
                    "workgraph_claim",
                    json!({ "owner": { "key": { "kind": "agent", "id": "a-worker" } } }),
                ),
                ("workgraph_release", json!({})),
                ("workgraph_block", json!({})),
                ("workgraph_unblock", json!({})),
            ] {
                let mut arguments = arguments;
                arguments["id"] = id.clone();
                arguments["expected_revision"] = revision.clone();
                arguments["answer"] = json!("full");
                let answered = agent_call(&service, name, arguments).await;
                assert_eq!(
                    answered["targets_not_read"],
                    json!({ "cause": "read_failed_after_write" }),
                    "{store}: {name}: {answered}"
                );
                assert_eq!(
                    answered.as_object().map(serde_json::Map::len),
                    Some(2),
                    "{store}: {name} answers the item and the one typed member: {answered}"
                );
                assert!(
                    answered["item"].get("finish_by").is_none(),
                    "{store}: {name} names no target it could not read: {answered}"
                );
                // The item is the write's own: the released members, exactly.
                let written = service
                    .get(None, None, item_id.clone())
                    .await
                    .unwrap_or_else(|error| panic!("{store}: {name}: get: {error}"));
                assert_eq!(
                    answered["item"],
                    serde_json::to_value(&written).expect("item"),
                    "{store}: {name} answers the item as the write left it"
                );
                assert!(
                    answered["item"]["revision"].as_u64() > revision.as_u64(),
                    "{store}: {name} moved the item: {answered}"
                );
                revision = answered["item"]["revision"].clone();
            }

            // An update that keeps the target asks no read after its write:
            // while the targets cannot be read alone its whole answer is the
            // item with the target it keeps, and nothing beside it.
            let renamed = agent_call(
                &service,
                "workgraph_update",
                json!({
                    "id": id,
                    "expected_revision": revision,
                    "title": "renamed",
                    "answer": "full",
                }),
            )
            .await;
            assert_eq!(
                renamed.as_object().map(serde_json::Map::len),
                Some(1),
                "{store}: an update that keeps the target answers the item alone: {renamed}"
            );
            assert_eq!(
                renamed["item"]["finish_by"], FINISH_BY,
                "{store}: with the target it keeps, from its own write: {renamed}"
            );
            assert_eq!(renamed["item"]["title"], "renamed", "{store}: {renamed}");
            assert!(
                renamed["item"]["revision"].as_u64() > revision.as_u64(),
                "{store}: the update moved the item: {renamed}"
            );
            revision = renamed["item"]["revision"].clone();

            // A receipt asks no targets: it is answered while they cannot be
            // read, and says nothing of them.
            probe.forget();
            let closed = agent_call(
                &service,
                "workgraph_close",
                json!({ "id": id, "expected_revision": revision, "status": "cancelled" }),
            )
            .await;
            assert_eq!(
                closed["receipt"]["changed"]["kind"], "closed",
                "{store}: {closed}"
            );
            assert!(
                closed.get("targets_not_read").is_none(),
                "{store}: {closed}"
            );
            assert_eq!(probe.reads(), 0, "{store}: a receipt reads no targets");

            probe.fail_with(None);
            let read = agent_call(&service, "workgraph_get", json!({ "id": id })).await;
            assert_eq!(
                read["item"]["revision"], closed["receipt"]["revision"],
                "{store}: every write committed: {read}"
            );
            assert_eq!(read["item"]["status"], "cancelled", "{store}: {read}");
            assert_eq!(read["item"]["title"], "renamed", "{store}: {read}");
            assert_eq!(
                read["item"]["finish_by"], FINISH_BY,
                "{store}: the item holds its target all along: {read}"
            );
        }
    }

    /// The warn lines logged while this is the thread's subscriber, each as
    /// its fields in the order logged.
    #[derive(Clone, Default)]
    struct WarnLines(Arc<std::sync::Mutex<Vec<String>>>);

    impl tracing::Subscriber for WarnLines {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() <= tracing::Level::WARN
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            struct Line(String);
            impl tracing::field::Visit for Line {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    self.0.push_str(&format!("{}={value:?};", field.name()));
                }
            }
            let mut line = Line(String::new());
            event.record(&mut line);
            self.0.lock().expect("lines").push(line.0);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// THE LOG LINE OF AN UNREAD TARGETS ANSWER SAYS THE SAME FOR EVERY
    /// FAILURE. Two writes asked whole meet two different failures of the
    /// targets read, one whose text names an item of another realm. Each
    /// logs one warn line, the two lines are the same, and the line holds
    /// the one cause and nothing of either failure's text or of the item.
    #[tokio::test]
    async fn the_log_line_of_unread_targets_is_the_same_for_two_failures() {
        let probe = TargetsReadProbe::over(Arc::new(MemoryWorkGraphStore::new()));
        let service =
            WorkGraphService::with_scope(probe.clone(), "realm", WorkNamespace::default());
        let created = agent_call(
            &service,
            "workgraph_create",
            json!({ "title": "with a target", "finish_by": FINISH_BY }),
        )
        .await;
        let id = created["receipt"]["id"].clone();

        let lines = WarnLines::default();
        // A second registered dispatcher makes a callsite's interest come
        // from every dispatcher, so a warn line another thread reached
        // first under no subscriber still reaches this one.
        let _anchor = tracing::Dispatch::new(WarnLines::default());
        let subscriber = tracing::subscriber::set_default(lines.clone());
        probe.fail_with(Some(
            "item work-of-another in realm other-realm is not readable",
        ));
        let claimed = agent_call(
            &service,
            "workgraph_claim",
            json!({
                "id": id,
                "expected_revision": created["receipt"]["revision"],
                "owner": { "key": { "kind": "agent", "id": "a-worker" } },
                "answer": "full",
            }),
        )
        .await;
        probe.fail_with(Some("disk I/O error"));
        agent_call(
            &service,
            "workgraph_release",
            json!({
                "id": id,
                "expected_revision": claimed["item"]["revision"],
                "answer": "full",
            }),
        )
        .await;
        drop(subscriber);

        let logged = lines.0.lock().expect("lines").clone();
        let unread = logged
            .iter()
            .filter(|line| line.contains("could not be read"))
            .collect::<Vec<_>>();
        assert_eq!(
            unread.len(),
            2,
            "one warn line for each failed read: {logged:?}"
        );
        assert_eq!(unread[0], unread[1], "the two failures log the same line");
        let line = unread[0];
        assert!(line.contains("read_failed_after_write"), "{line}");
        for kept_out in [
            "other-realm",
            "work-of-another",
            "disk I/O",
            id.as_str().expect("id"),
            "realm=",
        ] {
            assert!(
                !line.contains(kept_out),
                "the line names {kept_out}: {line}"
            );
        }
    }

    /// THE SERVICE'S WHOLE ANSWER IS THE TOOL'S. A surface that answers a
    /// write with the whole item asks the service for that answer
    /// ([`WorkGraphService::written_item_answer`]); the tools do. For the
    /// same committed item the service's answer is the tool's own, where
    /// the targets read answers and where it fails.
    #[tokio::test]
    async fn the_services_whole_answer_of_a_write_is_the_tools_own() {
        for (store, service, probe, _dir) in probed_stores() {
            let created = agent_call(
                &service,
                "workgraph_create",
                json!({ "title": "with a target", "finish_by": FINISH_BY }),
            )
            .await;
            let id = created["receipt"]["id"].clone();
            let item_id: crate::WorkItemId = serde_json::from_value(id.clone()).expect("item id");

            let claimed = agent_call(
                &service,
                "workgraph_claim",
                json!({
                    "id": id,
                    "expected_revision": created["receipt"]["revision"],
                    "owner": { "key": { "kind": "agent", "id": "a-worker" } },
                    "answer": "full",
                }),
            )
            .await;
            assert_eq!(
                claimed["item"]["finish_by"], FINISH_BY,
                "{store}: {claimed}"
            );
            let written = service
                .get(None, None, item_id.clone())
                .await
                .unwrap_or_else(|error| panic!("{store}: get: {error}"));
            assert_eq!(
                service.written_item_answer(written).await,
                claimed,
                "{store}: the targets read answers"
            );

            probe.fail_with(Some("the targets cannot be read"));
            let released = agent_call(
                &service,
                "workgraph_release",
                json!({
                    "id": id,
                    "expected_revision": claimed["item"]["revision"],
                    "answer": "full",
                }),
            )
            .await;
            assert_eq!(
                released["targets_not_read"],
                json!({ "cause": "read_failed_after_write" }),
                "{store}: {released}"
            );
            let written = service
                .get(None, None, item_id.clone())
                .await
                .unwrap_or_else(|error| panic!("{store}: get: {error}"));
            assert_eq!(
                service.written_item_answer(written).await,
                released,
                "{store}: the targets read fails"
            );
        }
    }
}
