use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use strum::IntoEnumIterator;

use crate::store::WorkGraphEventFilter;
use crate::targets::{CreateWorkItemWithTargets, UpdateWorkItemWithTargets};
use crate::types::{
    AddEvidenceRequest, AttentionReassignRequest, ClaimWorkItemRequest, CloseWorkItemRequest,
    LinkWorkItemsRequest, PolicyEscalateRequest, ReadyWorkFilter, ReleaseWorkItemRequest,
    WorkGraphSnapshotFilter, WorkItem, WorkItemFilter, WorkItemId, WorkNamespace,
};
use crate::{WorkGraphError, WorkGraphFeedFilter, WorkGraphService};

mod evidence_page;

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
            Self::Create => "Create a durable WorkGraph item.",
            Self::Get => {
                "Read one WorkGraph item in full. An explicit evidence_limit instead returns a page of its newest evidence; pass evidence_page.next_cursor as evidence_cursor with evidence_limit to continue to older entries."
            }
            Self::List => {
                "List WorkGraph items, most recently updated first. A result that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`."
            }
            Self::Ready => {
                "List ready, claimable WorkGraph items by priority (highest first), then age (oldest first). A result that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`."
            }
            Self::Snapshot => {
                "Read a WorkGraph observability snapshot, most recently updated items first. A snapshot that ends early has `truncated: true` and a `next_cursor` to pass back as `cursor`."
            }
            Self::Events => {
                "Read WorkGraph event history in sequence order. A result that ends early has `truncated: true` and a `next_after_seq` to pass back as `after_seq`. Each event names its `actor`, the caller that wrote it, when the host knew one. `exclude_own: true` leaves out the events you wrote yourself; `labels` keeps only the events of items that carried every named label before the event or after it, so the event that takes a label off an item is still in that label's feed."
            }
            Self::Claim => "Claim a ready WorkGraph item with CAS revision checking.",
            Self::Release => "Release a claimed WorkGraph item.",
            Self::Update => "Update non-terminal WorkGraph item fields.",
            Self::PolicyEscalate => "Monotonically tighten a WorkGraph completion policy.",
            Self::Block => "Mark a WorkGraph item blocked.",
            Self::Close => "Close a WorkGraph item with a terminal status.",
            Self::Link => "Create a dependency or relationship edge.",
            Self::AddEvidence => {
                "Attach a typed evidence reference to a WorkGraph item. To withdraw earlier evidence on the same item, list its ids in `evidence.withdraws`: a ref whose id a later ref lists in `withdraws` is withdrawn and stays on the item."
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

/// The names of every WorkGraph tool, including the attention-scoped ones
/// only a runtime-scoped surface advertises.
pub fn workgraph_tool_names() -> Vec<&'static str> {
    WorkGraphToolContract::iter()
        .map(|contract| contract.name())
        .collect()
}

pub fn workgraph_tools_list() -> Vec<Value> {
    WorkGraphToolContract::iter()
        .map(|contract| tool(contract.name(), contract.description(), contract.schema()))
        .collect()
}

/// Public WorkGraph MCP/default surface.
///
/// Attention-only operations require a runtime-injected attention projection
/// witness before dispatch, so they are advertised only by
/// [`WorkGraphToolSurface::with_attention_projection`](crate::WorkGraphToolSurface::with_attention_projection)
/// and rejected by [`handle_unscoped_workgraph_tools_call`].
pub fn unscoped_workgraph_tools_list() -> Vec<Value> {
    WorkGraphToolContract::iter()
        .filter(|contract| contract.is_unscoped_surface_allowed())
        .map(|contract| tool(contract.name(), contract.description(), contract.schema()))
        .collect()
}

pub async fn handle_unscoped_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkGraphToolError> {
    let contract = WorkGraphToolContract::parse(name)?;
    if !contract.is_unscoped_surface_allowed() {
        return Err(WorkGraphToolError::new(
            WorkGraphToolErrorCode::NotFound,
            format!("unknown WorkGraph tool '{name}'"),
        ));
    }
    handle_workgraph_tools_call(service, name, arguments).await
}

pub(crate) async fn handle_workgraph_tools_call(
    service: &WorkGraphService,
    name: &str,
    arguments: &Value,
) -> Result<Value, WorkGraphToolError> {
    match WorkGraphToolContract::parse(name)? {
        WorkGraphToolContract::Create => {
            // The released request and, beside it in the same arguments, the
            // targets the new item starts with.
            let create: CreateWorkItemWithTargets = parse(arguments)?;
            service
                .create_with_targets(create.request, create.targets)
                .await
                .map(|item| json!({ "item": item }))
                .map_err(map_error)
        }
        WorkGraphToolContract::Get => {
            let request: IdParams = parse(arguments)?;
            // Preserve the existing read and its scope refusal before parsing
            // presentation options. A cursor never supplies read authority.
            let item = service
                .get_view(request.realm_id, request.namespace, request.id)
                .await
                .map_err(map_error)?;
            evidence_page::project(item, arguments)
        }
        WorkGraphToolContract::List => {
            let filter: WorkItemFilter = parse(arguments)?;
            let page = service.list_page_views(filter).await.map_err(map_error)?;
            page_value(&page)
        }
        WorkGraphToolContract::Ready => {
            let filter: ReadyWorkFilter = parse(arguments)?;
            let page = service.ready_page_views(filter).await.map_err(map_error)?;
            page_value(&page)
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
            let request: ClaimWorkItemRequest = parse(arguments)?;
            item_answer(service, service.claim(request).await).await
        }
        WorkGraphToolContract::Release => {
            let request: ReleaseWorkItemRequest = parse(arguments)?;
            item_answer(service, service.release(request).await).await
        }
        WorkGraphToolContract::Update => {
            // The released request and, beside it in the same arguments, what
            // the update does to the item's targets.
            let update: UpdateWorkItemWithTargets = parse(arguments)?;
            service
                .update_with_targets(update.request, update.targets)
                .await
                .map(|item| json!({ "item": item }))
                .map_err(map_error)
        }
        WorkGraphToolContract::PolicyEscalate => {
            let request: PolicyEscalateRequest = parse(arguments)?;
            item_answer(service, service.escalate_policy(request).await).await
        }
        WorkGraphToolContract::Block => {
            let request: RevisionIdParams = parse(arguments)?;
            item_answer(
                service,
                service
                    .block(
                        request.realm_id,
                        request.namespace,
                        request.id,
                        request.expected_revision,
                    )
                    .await,
            )
            .await
        }
        WorkGraphToolContract::Close => {
            let request: CloseWorkItemRequest = parse(arguments)?;
            item_answer(service, service.close(request).await).await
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
            let request: AddEvidenceRequest = parse(arguments)?;
            item_answer(service, service.add_evidence(request).await).await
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

/// The answer of a verb that returns its item: the item with its targets
/// beside its released members, as every item is answered.
async fn item_answer(
    service: &WorkGraphService,
    item: Result<WorkItem, WorkGraphError>,
) -> Result<Value, WorkGraphToolError> {
    let item = item.map_err(map_error)?;
    service
        .item_view(item)
        .await
        .map(|item| json!({ "item": item }))
        .map_err(map_error)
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
    let mut properties = base_properties();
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
            "evidence_cursor".to_string(),
            json!({
                "type": "string",
                "description": "Pass back evidence_page.next_cursor with evidence_limit to read older evidence. Access is checked on every page. The cursor belongs to one item, scope and revision; if the item changes, restart without the cursor."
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
    let mut properties = base_properties();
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

fn list_schema() -> Value {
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
    object(properties, &[])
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
    ]);
    object(properties, &[])
}

fn snapshot_schema() -> Value {
    list_schema()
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
    let mut properties = base_properties();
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
    let mut properties = base_properties();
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
    let mut properties = base_properties();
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
    let mut properties = base_properties();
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
    let mut properties = base_properties();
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

    #[test]
    fn tool_names_match_the_tool_definitions() {
        let defined: Vec<String> = workgraph_tools_list()
            .iter()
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
        let not_made = map_error(WorkGraphError::AttentionMarkNotMade {
            binding_id: Some("binding".to_string()),
            detail: "the record does not read".to_string(),
        });
        assert_eq!(not_made.code, WorkGraphToolErrorCode::AttentionMarkNotMade);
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

        for tool in workgraph_tools_list() {
            let name = tool["name"].as_str().expect("tool name");
            assert_schema_is_provider_safe(name, &tool["inputSchema"]);
        }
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
}
