//! `meta/workgraph/*` method dispatch, shared by the unified stdin RPC and
//! the console RPC surfaces (docs/design/workgraph-wire-contract.md).
//!
//! Params deserialize into meerkat's typed requests and results serialize the
//! typed results verbatim, with these meta-side rules:
//! - `realm_id` is never accepted over the wire — the service is scoped to
//!   this runtime's realm (the mob definition id) at construction.
//! - The authority witness (`authority_projection`) for `policy/escalate`
//!   and `attention/reassign` is fetched server-side from `binding_id`;
//!   wire-supplied witnesses are rejected (they are unforgeable by design).
//! - Attention targets accept an additional `{kind:"identity", identity}`
//!   form, which takes an identity's name: the name is mapped to its member
//!   id and lowered through `meerkat_mob::lower_agent_identity_attention_target`
//!   with this runtime's mob id, so the stored key is the member's own (a
//!   name that begins with the marker of an encoded member id is refused),
//!   and `{kind:"lowered_owner", owner_key}` as
//!   an alias of `owner` — the spelling results serialize, so a result's
//!   `attention.target` round-trips verbatim into params. Session targets
//!   that resolve to a member (roster, or the shared session store's
//!   member-binding metadata) are ALSO lowered to the member's owner form
//!   before the write (`goal/create`, `attention/reassign`) — see the
//!   normalize-at-write section of [`crate::workgraph_admission`]'s module
//!   docs.
//! - `goal/create`, `attention/resume` and `attention/reassign` refuse to
//!   give a target a second Active-or-Paused binding. Upstream ask 25 refuses
//!   the Active-vs-Active, identical-target-key half of that in the store
//!   itself; meta still owns the paused, cross-spelling and
//!   session-identity-alias cases, where an admitted duplicate makes the turn
//!   overlay arbitrate newest-binding-wins and silently starve the losing
//!   goal. The check lives in [`crate::workgraph_admission::WorkGraphAdmission`] —
//!   shared with the agent tool plane's `workgraph_attention_reassign` —
//!   which resolves session↔identity target aliases through the mob roster
//!   and the shared session store's member-binding metadata, and serializes
//!   every check-then-act window on one runtime-wide gate (plus a
//!   cross-process sidecar lock for SQLite-backed stores).
//! - Goal/attention methods only accept the service's default namespace —
//!   upstream turn overlays resolve nowhere else.
//! - The `attention/list` `status` filter accepts the SDKs' bare-string
//!   spelling beside upstream's internally-tagged object form.
//! - `events` already carries meerkat's TRANSACTIONAL `WorkGraphFact` rows:
//!   `WorkGraphEvent::facts` serializes verbatim through this dispatch (it is
//!   only elided when empty). `facts` is its projected sibling - the same
//!   ledger page reduced to
//!   [`WorkGraphFactEnvelope`](crate::workgraph_events::WorkGraphFactEnvelope)
//!   rows, which is exactly the shape the fact stream publishes. It exists so
//!   a reconnecting stream client has a catch-up read in the stream's own
//!   shape instead of every SDK re-deriving the projection. Facts are LOSSY
//!   WAKE ACCELERANTS: they carry identifiers only, and a client reconciles
//!   authoritative state through `get`/`list`/`ready`/`snapshot`. Nothing on
//!   this surface may treat a fact as authority.

mod history;
mod holders;
mod operational;

use meerkat::{
    AddEvidenceRequest, AttentionListRequest, AttentionPauseRequest, AttentionProjectionRequest,
    AttentionPruneRequest, AttentionReassignRequest, AttentionResumeRequest,
    BreakGlassAttentionReassignRequest, BreakGlassReleaseWorkItemRequest, ClaimWorkItemRequest,
    CloseWorkItemRequest, GoalAttentionTarget, GoalConfirmRequest, GoalRequestCloseRequest,
    GoalStatusRequest, LinkWorkItemsRequest, PolicyEscalateRequest, ReadyWorkFilter,
    ReleaseWorkItemRequest, WorkAttentionBindingId, WorkGraphError, WorkGraphEventFilter,
    WorkGraphIdParams, WorkGraphService, WorkGraphSnapshotFilter, WorkItemFilter, WorkItemId,
    WorkNamespace, WorkOwnerKey,
};
use serde_json::Map;

use crate::workgraph_admission::{WorkGraphAdmission, WorkGraphAdmissionError};

use super::*;

/// Read methods (console ABAC action `workgraph.view`).
pub(crate) const WORKGRAPH_READ_METHODS: &[&str] = &[
    "meta/workgraph/snapshot",
    "meta/workgraph/list",
    "meta/workgraph/get",
    "meta/workgraph/ready",
    "meta/workgraph/events",
    "meta/workgraph/facts",
    "meta/workgraph/attention/list",
    "meta/workgraph/goal/status",
];

/// Mutating methods (console ABAC action `workgraph.manage`; additionally
/// gated by the console read-only switch).
pub(crate) const WORKGRAPH_MUTATE_METHODS: &[&str] = &[
    "meta/workgraph/create",
    "meta/workgraph/update",
    "meta/workgraph/claim",
    "meta/workgraph/release",
    "meta/workgraph/close",
    "meta/workgraph/block",
    "meta/workgraph/unblock",
    "meta/workgraph/link",
    "meta/workgraph/evidence/add",
    "meta/workgraph/policy/escalate",
    "meta/workgraph/goal/create",
    "meta/workgraph/goal/confirm",
    "meta/workgraph/goal/request_close",
    "meta/workgraph/attention/pause",
    "meta/workgraph/attention/resume",
    "meta/workgraph/attention/reassign",
    "meta/workgraph/attention/prune",
];

/// Console-surface-only mutating methods (ABAC `workgraph.manage` + the
/// read-only switch, like [`WORKGRAPH_MUTATE_METHODS`]). Break-glass
/// reassignment is an operator recovery act (upstream ask 23): its principal
/// is the AUTHENTICATED console principal, so the method does not exist on
/// the host stdin surface, which carries no wire principal to attribute.
/// The reconciliation of an attention ledger record is the same kind of
/// act: it records the authenticated console principal in its receipt, and
/// it is an access admin's alone (see its arm in
/// [`handle_workgraph_method`]).
pub(crate) const WORKGRAPH_CONSOLE_MUTATE_METHODS: &[&str] = &[
    "meta/workgraph/dispose",
    "meta/workgraph/attention/break_glass_reassign",
    "meta/workgraph/attention/reconcile",
];

/// Whether `method` belongs to the workgraph RPC namespace (known or not).
pub(crate) fn is_workgraph_method(method: &str) -> bool {
    method.starts_with("meta/workgraph/")
}

/// Whether `method` reads the WorkGraph: an item read, or a read of the
/// caller's work orders ([`super::work_order_methods`]).
pub(crate) fn is_workgraph_read_method(method: &str) -> bool {
    WORKGRAPH_READ_METHODS.contains(&method)
        || super::work_order_methods::WORK_ORDER_READ_METHODS.contains(&method)
}

/// Whether `method` writes the WorkGraph: an item write, a work order write
/// ([`super::work_order_methods`]), or the apply of the host's work order
/// exchange declaration ([`super::work_order_exchange_methods`]).
pub(crate) fn is_workgraph_mutating_method(method: &str) -> bool {
    WORKGRAPH_MUTATE_METHODS.contains(&method)
        || WORKGRAPH_CONSOLE_MUTATE_METHODS.contains(&method)
        || super::work_order_methods::WORK_ORDER_MUTATE_METHODS.contains(&method)
        || method == super::work_order_exchange_methods::EXCHANGES_APPLY_METHOD
}

fn invalid_params(message: impl std::fmt::Display) -> JsonRpcError {
    JsonRpcError {
        code: -32602,
        message: format!("Invalid params: {message}"),
        data: None,
    }
}

fn method_not_found() -> JsonRpcError {
    JsonRpcError {
        code: -32601,
        message: "Method not found".to_string(),
        data: None,
    }
}

pub(crate) fn workgraph_unavailable_error() -> JsonRpcError {
    JsonRpcError {
        code: WORKGRAPH_UNAVAILABLE_CODE,
        message: "workgraph is not configured on this runtime".to_string(),
        data: Some(serde_json::json!({ "kind": "workgraph_unavailable" })),
    }
}

/// Upstream `validate_workgraph_attention_projection_current` spells a stale
/// authority witness as a generic `InvalidTransition` with this message
/// prefix (meerkat 0.8.22, meerkat-workgraph/src/tool_surface.rs). The
/// variant carries no structure to match on, so the prefix is pinned by
/// `stale_attention_witness_maps_to_conflict`.
const STALE_ATTENTION_WITNESS_PREFIX: &str = "stale WorkGraph attention projection";

fn workgraph_conflict(detail: String) -> JsonRpcError {
    JsonRpcError {
        code: WORKGRAPH_CONFLICT_CODE,
        message: format!("workgraph conflict: {detail}"),
        data: Some(serde_json::json!({
            "kind": "workgraph_conflict",
            "detail": detail,
        })),
    }
}

/// Map a WorkGraph domain error onto the wire taxonomy: CAS conflicts and
/// stale authority witnesses (a retryable race — the binding or item moved
/// between witness fetch and use) get the typed conflict code, domain-level
/// input rejections read as invalid params, everything else is a workgraph
/// error with full detail.
/// `data.kind` of the -32602 refusal for a goal, binding or reassignment
/// whose target names a member of another mob (its bindings live only in
/// that mob's realm; see `crate::workgraph_realm`).
pub(crate) const ATTENTION_TARGET_REALM_MISMATCH_KIND: &str = "attention_target_realm_mismatch";

fn workgraph_error_to_rpc(error: WorkGraphError) -> JsonRpcError {
    let detail = error.to_string();
    match error {
        WorkGraphError::StaleRevision { .. } | WorkGraphError::Conflict(_) => {
            workgraph_conflict(detail)
        }
        WorkGraphError::InvalidTransition(ref message)
            if message.starts_with(STALE_ATTENTION_WITNESS_PREFIX) =>
        {
            workgraph_conflict(detail)
        }
        WorkGraphError::InvalidInput(_) => invalid_params(detail),
        // A member-bound target outside its mob realm: refused at the call
        // (meerkat classifies it InvalidArguments) with the typed fields so
        // a client can name the realm the binding must be created in.
        WorkGraphError::AttentionTargetRealmMismatch {
            owner_key,
            mob_id,
            required_realm_id,
            realm_id,
        } => JsonRpcError {
            code: -32602,
            message: format!("Invalid params: {detail}"),
            data: Some(serde_json::json!({
                "kind": ATTENTION_TARGET_REALM_MISMATCH_KIND,
                "owner_key": owner_key,
                "mob_id": mob_id,
                "required_realm_id": required_realm_id,
                "realm_id": realm_id,
            })),
        },
        _ => JsonRpcError {
            code: WORKGRAPH_ERROR_CODE,
            message: detail.clone(),
            data: Some(serde_json::json!({
                "kind": "workgraph_error",
                "detail": detail,
            })),
        },
    }
}

/// `data.kind` of a refused `attention/reconcile`. The refusal itself, the
/// store's or the machine's own by its kind, is under `data.refusal`.
pub(crate) const ATTENTION_RECONCILIATION_REFUSED_KIND: &str = "attention_reconciliation_refused";

/// Map a refused reconciliation onto the wire taxonomy by its variant: a
/// statement the store refuses before the machine is asked reads as invalid
/// params; the machine's refusal and a row another writer moved are the
/// typed conflict (the statement differs from what the store holds, or the
/// record is not one a reconciliation takes: read it again); everything
/// else is a workgraph error. Each carries the typed refusal. No text is
/// read.
fn reconciliation_refusal_to_rpc(refusal: meerkat::AttentionReconciliationRefusal) -> JsonRpcError {
    use meerkat::AttentionReconciliationRefusal as Refusal;
    let detail = refusal.to_string();
    let (code, message) = match &refusal {
        Refusal::InvalidInput { .. } => (-32602, format!("Invalid params: {detail}")),
        Refusal::MachineRefused { .. } | Refusal::StaleRow => (
            WORKGRAPH_CONFLICT_CODE,
            format!("workgraph conflict: {detail}"),
        ),
        _ => (WORKGRAPH_ERROR_CODE, detail.clone()),
    };
    JsonRpcError {
        code,
        message,
        data: Some(serde_json::json!({
            "kind": ATTENTION_RECONCILIATION_REFUSED_KIND,
            "refusal": refusal,
            "detail": detail,
        })),
    }
}

fn to_result_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// The answer of a write that returns its item: the item as the write left
/// it, with its targets, read after the write, beside its released members.
/// The write is committed when this is asked, so the answer never fails:
/// where the read of the targets fails it is the item without a target and
/// `targets_not_read` beside it (`WorkGraphService::written_item_answer`),
/// and the caller reads the item again and does not repeat the write.
/// A read of an item does not answer through this: it takes the item and
/// its targets from one store read (`get_view` and the page views).
async fn item_answer(service: &WorkGraphService, item: meerkat::WorkItem) -> Value {
    service.written_item_answer(item).await
}

/// The answer of a goal write: the goal's item as the write left it, with
/// its targets read after the write, and its attention binding. It never
/// fails either: `item` and `attention` are whole, and `targets_not_read`
/// stands beside them where the targets could not be read.
async fn goal_answer(
    service: &WorkGraphService,
    item: meerkat::WorkItem,
    attention: meerkat::WorkAttentionBinding,
) -> Value {
    let mut answer = service.written_item_answer(item).await;
    if let Value::Object(members) = &mut answer {
        members.insert("attention".to_string(), to_result_value(&attention));
    }
    answer
}

/// Clone the request params as an object map. `null`/absent params are an
/// empty object (every read filter is fully optional); anything else is a
/// params error.
fn params_object(params: &Value) -> Result<Map<String, Value>, JsonRpcError> {
    match params {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => Ok(map.clone()),
        _ => Err(invalid_params("params must be a JSON object")),
    }
}

fn parse_request<T: serde::de::DeserializeOwned>(
    object: Map<String, Value>,
) -> Result<T, JsonRpcError> {
    serde_json::from_value(Value::Object(object)).map_err(invalid_params)
}

fn parse_binding_id(object: &Map<String, Value>) -> Result<WorkAttentionBindingId, JsonRpcError> {
    let raw = object
        .get("binding_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid_params("binding_id must be a non-empty string"))?;
    WorkAttentionBindingId::new(raw).map_err(invalid_params)
}

fn parse_expected_revision(object: &Map<String, Value>) -> Result<u64, JsonRpcError> {
    object
        .get("expected_revision")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid_params("expected_revision must be a non-negative integer"))
}

fn parse_namespace(object: &Map<String, Value>) -> Result<Option<WorkNamespace>, JsonRpcError> {
    match object.get("namespace") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(|error| invalid_params(format!("namespace is invalid: {error}"))),
    }
}

/// Both SDKs write the attention-list `status` filter as a bare string
/// ("active"), but upstream `WorkAttentionStatus` is internally tagged
/// (`#[serde(tag = "state")]`) and rejects plain strings — the filter could
/// never match anything. Map the four bare spellings onto the tagged form
/// ("paused" carries no `until`); tagged objects pass through verbatim.
fn normalize_attention_status_param(object: &mut Map<String, Value>) -> Result<(), JsonRpcError> {
    let Some(value) = object.get("status") else {
        return Ok(());
    };
    let Some(text) = value.as_str() else {
        return Ok(());
    };
    match text {
        "active" | "paused" | "superseded" | "stopped" => {
            let tagged = serde_json::json!({ "state": text });
            object.insert("status".to_string(), tagged);
            Ok(())
        }
        other => Err(invalid_params(format!(
            "status '{other}' is unknown (allowed: active, paused, superseded, stopped)"
        ))),
    }
}

/// Goal/attention methods must stay in the service's default namespace:
/// upstream turn-overlay resolution lists attention with `namespace: None`
/// — the default only (meerkat 0.8.22, meerkat/src/surface.rs,
/// `resolve_workgraph_attention_projection_for_session`) — so a goal or
/// binding filed anywhere else is silently inert: it never reaches its
/// member. Reject rather than accept-and-strand.
///
/// ITEM-LEVEL PASSTHROUGH IS GONE AS OF 0.8.22 and this comment used to say
/// otherwise. One `WorkGraphService` owns ONE IMMUTABLE namespace grant -
/// upstream states it directly: "a namespace grant authorizes exactly one
/// immutable namespace" (meerkat-workgraph/src/service.rs). Meta installs a
/// single service scoped to the canonical mob realm + default namespace, so an
/// item filed into a sidecar namespace is refused by the grant, typed and
/// fail-closed, rather than passed through. That refusal is CORRECT: a sidecar
/// namespace needs its own service, grant and surface, not a wildcard on this
/// one. Never widen the grant to restore the old passthrough.
fn reject_non_default_namespace(
    service: &WorkGraphService,
    object: &Map<String, Value>,
) -> Result<(), JsonRpcError> {
    let Some(namespace) = parse_namespace(object)? else {
        return Ok(());
    };
    if namespace == *service.default_namespace() {
        return Ok(());
    }
    Err(invalid_params(format!(
        "namespace '{}' is not accepted on goal/attention methods: turn attention overlays \
         resolve only in the default namespace '{}', so a goal filed elsewhere would never \
         reach its member",
        namespace.as_str(),
        service.default_namespace().as_str(),
    )))
}

/// Resolve a goal/attention target, accepting the meta-only
/// `{kind:"identity", identity}` form beside upstream `session`/`owner`,
/// plus `lowered_owner` — the spelling every RESULT serializes (the stored
/// binding target is a `WorkAttentionTarget`, whose owner arm is
/// `LoweredOwner`) — so a result's `attention.target` round-trips verbatim
/// back into `goal/create`/`attention/reassign` params.
///
/// The identity form takes an identity's NAME. The name is mapped to its
/// member id, the roster's spelling of the member seated for that name
/// ([`crate::member_comms_id::roster_member_id_for_identity`]), before it is
/// lowered, so the stored key is the member's own: the key the session form
/// stores for that member and the one the member's own writes carry. A
/// string that begins with the marker of an encoded member id is no name
/// and is refused, as every top-level member field refuses it
/// ([`crate::member_comms_id::validate_public_member_alias`]): encoded as a
/// name it would name no member, and decoded it would be a second spelling
/// of one. A name that holds a `/` is refused as it was before the name was
/// mapped, with the same answer: the name is first put to the validation a
/// member owner key gives its last segment
/// ([`WorkOwnerKey::mob_agent`]), which is what refused it when the name
/// itself was that segment. The `session` and `owner` forms are other forms:
/// a session id, and an owner key taken as it is written.
fn resolve_goal_target(
    mob_id: &meerkat_mob::MobId,
    value: &Value,
) -> Result<GoalAttentionTarget, JsonRpcError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid_params("target must be a JSON object"))?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "identity" => {
            let identity = object
                .get("identity")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| invalid_params("target.identity must be a non-empty string"))?;
            // What was refused when the name itself was the key's last
            // segment stays refused, with the same answer: a name that
            // holds a `/`, or a mob id that does.
            WorkOwnerKey::mob_agent(mob_id.as_str(), identity).map_err(invalid_params)?;
            crate::member_comms_id::validate_public_member_alias("target.identity", identity)
                .map_err(invalid_params)?;
            meerkat_mob::lower_agent_identity_attention_target(
                mob_id,
                &crate::member_comms_id::roster_member_id_for_identity(identity),
            )
            .map_err(invalid_params)
        }
        "session" | "owner" => serde_json::from_value(value.clone())
            .map_err(|error| invalid_params(format!("target is invalid: {error}"))),
        // Alias of `owner` with the same `owner_key` payload shape.
        "lowered_owner" => {
            let mut object = object.clone();
            object.insert("kind".to_string(), Value::String("owner".to_string()));
            serde_json::from_value(Value::Object(object))
                .map_err(|error| invalid_params(format!("target is invalid: {error}")))
        }
        other => Err(invalid_params(format!(
            "target.kind '{other}' is unsupported (allowed: session, owner, lowered_owner, \
             identity)"
        ))),
    }
}

/// The member of this runtime's mob `mob_id` an owner key names: an agent
/// key `mob/<mob>/agent/<member>` of that mob. Any other key names none.
fn owner_key_member(mob_id: &meerkat_mob::MobId, owner_key: &WorkOwnerKey) -> Option<String> {
    if owner_key.kind != meerkat::WorkOwnerKind::Agent {
        return None;
    }
    let (mob, member) = owner_key.id.strip_prefix("mob/")?.split_once("/agent/")?;
    (mob == mob_id.as_str() && !member.is_empty() && !member.contains('/'))
        .then(|| member.to_string())
}

/// The member a goal or attention target lowered by
/// `lower_member_session_target` names: the owner forms carry the member's
/// key, and a session form a member holds is lowered to that member's key.
/// A session no member holds names none.
pub(crate) fn target_member(
    mob_id: &meerkat_mob::MobId,
    target: &GoalAttentionTarget,
) -> Option<String> {
    match target {
        GoalAttentionTarget::Owner { owner_key } => owner_key_member(mob_id, owner_key),
        GoalAttentionTarget::Session { .. } => None,
    }
}

/// The words a caller spelled a target with, before any lowering: the member
/// an agent key of this mob names, the session id of a session target, and
/// the id of any other owner key. A refusal that tells a console caller the
/// target names no member they may see carries these words, and no name the
/// caller did not give.
fn target_spelling(mob_id: &meerkat_mob::MobId, target: &GoalAttentionTarget) -> String {
    match target {
        GoalAttentionTarget::Owner { owner_key } => {
            owner_key_member(mob_id, owner_key).unwrap_or_else(|| owner_key.id.clone())
        }
        GoalAttentionTarget::Session { session_id } => session_id.to_string(),
    }
}

/// On the console, a member hidden from the caller
/// ([`crate::access::AccessView::hides_agent`]) named by a target is refused
/// as an unknown member's, as the console refuses one named in a target's
/// identity form before the method runs: nothing is recorded for it, and
/// nothing tells the caller it exists. The refusal carries the words the
/// caller spelled the target with (`spelled`, [`target_spelling`]): a caller
/// who named a session reads the session's id and not the name of the member
/// that holds it.
fn refuse_hidden_member(
    surface: &WorkgraphSurface<'_>,
    member: Option<&str>,
    spelled: &str,
) -> Result<(), JsonRpcError> {
    let (
        WorkgraphSurface::Console {
            access: Some(view), ..
        },
        Some(member),
    ) = (surface, member)
    else {
        return Ok(());
    };
    if view.hides_agent(member) {
        return Err(crate::http_console::unknown_identity_rpc_error(spelled));
    }
    Ok(())
}

/// [`refuse_hidden_member`] for the member a lowered target names.
fn refuse_hidden_target(
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
    target: &GoalAttentionTarget,
    spelled: &str,
) -> Result<(), JsonRpcError> {
    refuse_hidden_member(surface, target_member(mob_id, target).as_deref(), spelled)
}

/// `data.kind` of the -32602 refusal for a goal, reassignment or supervisor
/// key that names a member private to a person: such a member is built
/// without WorkGraph tools, and every turn of a bound member takes the
/// binding's tools, so no binding can serve it and it confirms nothing.
pub(crate) const PRIVATE_MEMBER_WORKGRAPH_TARGET_KIND: &str = "private_member_workgraph_target";

/// Refuse a lowered target (or supervisor key) that names a member private
/// to a person (its roster labels name a private owner), for every caller:
/// the member's owner and an access admin too, who may see it
/// ([`WorkGraphAdmission::refuse_private_member_target`], which the agent
/// tool plane asks too). A caller it is hidden from was already refused as
/// naming an unknown member ([`refuse_hidden_target`]).
///
/// A console view decides whom a member is shown to by the entry it holds of
/// that member. A console caller whose view holds no entry of the member
/// ([`crate::access::AccessView::knows_agent`]) has none to be decided by,
/// and reads the unknown member's refusal as well
/// ([`private_member_refusal`]): the refusal that names the member is given
/// on the host's own surface, on a console with no access view, and to a
/// caller whose view holds the member's entry and shows it.
async fn refuse_private_member_target(
    surface: &WorkgraphSurface<'_>,
    admission: &WorkGraphAdmission,
    target: &GoalAttentionTarget,
    spelled: &str,
) -> Result<(), JsonRpcError> {
    admission
        .refuse_private_member_target(target)
        .await
        .map_err(|error| private_member_refusal(surface, error, spelled))
}

/// An admission refusal as the caller of `surface` reads it. The refusal
/// that names a member private to a person
/// ([`PRIVATE_MEMBER_WORKGRAPH_TARGET_KIND`]) is read by a caller who may
/// see the member. A console caller whose access view hides the member, or
/// holds no entry of it to decide that by, reads the unknown member's
/// refusal in its place, as for a target that names the member
/// ([`refuse_hidden_member`]): in a goal, a reassignment and a supervisor's
/// key. That refusal carries the words the caller spelled (`spelled`), and
/// never the member's name where the caller did not give it. The resume of
/// a binding whose target is the member (a pause with a deadline included)
/// reaches this for a caller who is shown the member; any other console
/// caller was answered before, as for a binding id no binding holds
/// ([`refuse_withheld_binding`]). Every other refusal is projected as it
/// is ([`admission_error_to_rpc`]).
fn private_member_refusal(
    surface: &WorkgraphSurface<'_>,
    error: WorkGraphAdmissionError,
    spelled: &str,
) -> JsonRpcError {
    match error {
        WorkGraphAdmissionError::PrivateMember { member }
            if matches!(
                surface,
                WorkgraphSurface::Console { access: Some(view), .. }
                    if view.hides_agent(&member) || !view.knows_agent(&member)
            ) =>
        {
            crate::http_console::unknown_identity_rpc_error(spelled)
        }
        // The same caller, where the member's row could not be read: the
        // answer says what could not be read in the caller's own words.
        WorkGraphAdmissionError::MemberUnreadable { member, .. }
            if matches!(
                surface,
                WorkgraphSurface::Console { access: Some(view), .. }
                    if view.hides_agent(&member) || !view.knows_agent(&member)
            ) =>
        {
            let detail = format!("the target '{spelled}' could not be read");
            JsonRpcError {
                code: WORKGRAPH_ERROR_CODE,
                message: detail.clone(),
                data: Some(serde_json::json!({
                    "kind": "workgraph_error",
                    "detail": detail,
                })),
            }
        }
        other => admission_error_to_rpc(other),
    }
}

/// [`refuse_hidden_member`] for the supervisor a completion policy names,
/// in any form of its key, then [`refuse_private_member_target`]: a member
/// built without WorkGraph tools confirms nothing.
async fn refuse_hidden_supervisor(
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
    admission: &WorkGraphAdmission,
    policy: &meerkat::WorkCompletionPolicy,
) -> Result<(), JsonRpcError> {
    let meerkat::WorkCompletionPolicy::Supervisor { owner_key } = policy else {
        return Ok(());
    };
    let named = GoalAttentionTarget::Owner {
        owner_key: owner_key.clone(),
    };
    let spelled = target_spelling(mob_id, &named);
    let supervisor = admission
        .lower_member_session_target(named)
        .await
        .map_err(admission_error_to_rpc)?;
    refuse_hidden_target(surface, mob_id, &supervisor, &spelled)?;
    refuse_private_member_target(surface, admission, &supervisor, &spelled).await
}

/// An attention list filter that names a member hidden from the caller,
/// swapped for a target no member holds: the list answers as it answers a
/// name that does not exist.
async fn absent_if_hidden(
    surface: &WorkgraphSurface<'_>,
    mob_id: &meerkat_mob::MobId,
    admission: &WorkGraphAdmission,
    target: meerkat::WorkAttentionTarget,
) -> Result<meerkat::WorkAttentionTarget, JsonRpcError> {
    let named = match &target {
        meerkat::WorkAttentionTarget::Session { session_id } => GoalAttentionTarget::Session {
            session_id: session_id.clone(),
        },
        meerkat::WorkAttentionTarget::LoweredOwner { owner_key } => GoalAttentionTarget::Owner {
            owner_key: owner_key.clone(),
        },
    };
    let lowered = admission
        .lower_member_session_target(named)
        .await
        .map_err(admission_error_to_rpc)?;
    if refuse_hidden_target(surface, mob_id, &lowered, "").is_err() {
        return Ok(meerkat::WorkAttentionTarget::Session {
            session_id: meerkat::SessionId::new(),
        });
    }
    Ok(target)
}

/// Whom a console read of the WorkGraph answers: the caller's access view,
/// and the namespace under which that console names the members of the mob
/// the read is answered for. A mob's own console names its members bare (an
/// empty namespace); a console shared by several runtimes names them
/// `<namespace>/<member>`, and its view holds them under that name.
#[derive(Clone, Copy)]
pub(crate) struct WorkgraphReadAudience<'a> {
    pub(crate) view: &'a crate::access::AccessView,
    pub(crate) namespace: &'a str,
}

impl WorkgraphReadAudience<'_> {
    /// A fact is one entry of the pull's outer `facts` array. Apply the
    /// same reference judgment as `read_answer_for_audience` to its wire
    /// payload, including session targets and the owner of an expired lease.
    pub(crate) async fn reads_fact(
        self,
        runtime: &crate::mob_handle_runtime::MobRuntime,
        stored_mob: Option<&meerkat_mob::MobId>,
        event: &crate::types::ModuleEvent,
    ) -> Result<bool, JsonRpcError> {
        // Resolve references against the graph whose admission authority
        // judges them, just as withheld_in does for a pull.
        let admission = runtime.workgraph_admission();
        let named = NamedInAnswer::collect(&admission.mob_handle().definition().id, &event.payload);
        if named.is_empty() {
            return Ok(true);
        }
        // A stream may have its own controller, and the member may have
        // joined since it opened. Load the roster and current runtime aliases
        // as the Console does, only for facts that need that judgment.
        crate::http_console::prime_access_cache_from_runtime_of(
            runtime,
            &self.view.controller(),
            stored_mob,
        )
        .await;
        Ok(withheld_names(&admission, self, named).await?.is_empty())
    }
}

/// What a read's answer names: the members of this mob its owner keys name,
/// and the sessions its session targets name.
#[derive(Default)]
struct NamedInAnswer {
    members: std::collections::BTreeSet<String>,
    sessions: std::collections::BTreeSet<String>,
}

impl NamedInAnswer {
    fn collect(mob_id: &meerkat_mob::MobId, value: &Value) -> Self {
        let mut named = Self::default();
        collect_named_in_answer(mob_id, value, &mut named);
        named
    }

    fn is_empty(&self) -> bool {
        self.members.is_empty() && self.sessions.is_empty()
    }
}

/// The member of the mob `mob_id` a string of an answer names: the id of an
/// agent owner key of that mob (`mob/<mob>/agent/<member>`), as it stands or
/// in the key's canonical spelling (`agent:<id>`).
fn answer_string_member<'a>(mob_id: &meerkat_mob::MobId, text: &'a str) -> Option<&'a str> {
    let id = text.strip_prefix("agent:").unwrap_or(text);
    let (mob, member) = id.strip_prefix("mob/")?.split_once("/agent/")?;
    (mob == mob_id.as_str() && !member.is_empty() && !member.contains('/')).then_some(member)
}

/// The session an object of an answer names: a session target
/// (`{kind: "session", session_id}`), or an owner key of the session kind
/// (`{kind: "session", id}`).
fn answer_object_session(fields: &Map<String, Value>) -> Option<&str> {
    if fields.get("kind").and_then(Value::as_str) != Some("session") {
        return None;
    }
    fields
        .get("session_id")
        .or_else(|| fields.get("id"))
        .and_then(Value::as_str)
}

/// The session a string of an answer names: an owner key of the session
/// kind in its canonical spelling (`session:<id>`).
fn answer_string_session(text: &str) -> Option<&str> {
    text.strip_prefix("session:")
}

/// Every member and session `value` names, at any depth.
fn collect_named_in_answer(mob_id: &meerkat_mob::MobId, value: &Value, named: &mut NamedInAnswer) {
    match value {
        Value::String(text) => {
            if let Some(member) = answer_string_member(mob_id, text) {
                named.members.insert(member.to_string());
            }
            if let Some(session) = answer_string_session(text) {
                named.sessions.insert(session.to_string());
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                collect_named_in_answer(mob_id, entry, named);
            }
        }
        Value::Object(fields) => {
            if let Some(session) = answer_object_session(fields) {
                named.sessions.insert(session.to_string());
            }
            for field in fields.values() {
                collect_named_in_answer(mob_id, field, named);
            }
        }
        _ => {}
    }
}

/// Whether `value` names, at any depth, a member or a session of `withheld`.
fn answer_names_withheld(
    mob_id: &meerkat_mob::MobId,
    value: &Value,
    withheld: &NamedInAnswer,
) -> bool {
    match value {
        Value::String(text) => {
            answer_string_member(mob_id, text)
                .is_some_and(|member| withheld.members.contains(member))
                || answer_string_session(text)
                    .is_some_and(|session| withheld.sessions.contains(session))
        }
        Value::Array(entries) => entries
            .iter()
            .any(|entry| answer_names_withheld(mob_id, entry, withheld)),
        Value::Object(fields) => {
            answer_object_session(fields).is_some_and(|session| withheld.sessions.contains(session))
                || fields
                    .values()
                    .any(|field| answer_names_withheld(mob_id, field, withheld))
        }
        _ => false,
    }
}

/// Leave out of every list in `value` the entries that name a member or a
/// session of `withheld`: the outermost list an entry sits in loses it whole.
fn leave_out_withheld(mob_id: &meerkat_mob::MobId, value: &mut Value, withheld: &NamedInAnswer) {
    match value {
        Value::Array(entries) => {
            entries.retain(|entry| !answer_names_withheld(mob_id, entry, withheld));
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                leave_out_withheld(mob_id, field, withheld);
            }
        }
        _ => {}
    }
}

/// The answer of a read that could not judge what its answer names: one
/// fixed text, with no name in it.
fn read_not_judged() -> JsonRpcError {
    let detail = "a member or session this WorkGraph answer names could not be read".to_string();
    JsonRpcError {
        code: WORKGRAPH_ERROR_CODE,
        message: detail.clone(),
        data: Some(serde_json::json!({
            "kind": "workgraph_error",
            "detail": detail,
        })),
    }
}

/// Whether a read withholds what names `member`, a member name of this mob,
/// from the caller of `audience`: the caller's view hides the member
/// ([`crate::access::AccessView::hides_agent`]), or holds no entry of it to
/// decide that by ([`crate::access::AccessView::knows_agent`]) while the
/// roster holds it as a member private to a person. A name no member holds,
/// and a member the view holds and shows, is withheld from nobody.
async fn read_withholds_member(
    admission: &WorkGraphAdmission,
    audience: WorkgraphReadAudience<'_>,
    mob_id: &meerkat_mob::MobId,
    member: &str,
) -> Result<bool, JsonRpcError> {
    let named = crate::http_console::namespace_console_identity(member, audience.namespace);
    if audience.view.hides_agent(&named) {
        return Ok(true);
    }
    if audience.view.knows_agent(&named) {
        return Ok(false);
    }
    let Ok(owner_key) = WorkOwnerKey::mob_agent(mob_id.as_str(), member) else {
        return Ok(false);
    };
    match admission
        .refuse_private_member_target(&GoalAttentionTarget::Owner { owner_key })
        .await
    {
        Ok(()) => Ok(false),
        Err(WorkGraphAdmissionError::PrivateMember { .. }) => Ok(true),
        Err(_) => Err(read_not_judged()),
    }
}

/// What `value` names that the caller of `audience` is not shown: every
/// member of this mob it names ([`read_withholds_member`]) and every
/// session such a member holds. One judgment, asked by the reads and by
/// the writes that name a binding ([`refuse_withheld_binding`]).
async fn withheld_in(
    admission: &WorkGraphAdmission,
    audience: WorkgraphReadAudience<'_>,
    value: &Value,
) -> Result<NamedInAnswer, JsonRpcError> {
    let named = NamedInAnswer::collect(&admission.mob_handle().definition().id, value);
    withheld_names(admission, audience, named).await
}

async fn withheld_names(
    admission: &WorkGraphAdmission,
    audience: WorkgraphReadAudience<'_>,
    named: NamedInAnswer,
) -> Result<NamedInAnswer, JsonRpcError> {
    let mob_id = &admission.mob_handle().definition().id;
    let mut withheld = NamedInAnswer::default();
    for session in named.sessions {
        let Ok(session_id) = meerkat::SessionId::parse(&session) else {
            continue;
        };
        let lowered = admission
            .lower_member_session_target(GoalAttentionTarget::Session { session_id })
            .await
            .map_err(|_| read_not_judged())?;
        if let Some(member) = target_member(mob_id, &lowered)
            && read_withholds_member(admission, audience, mob_id, &member).await?
        {
            withheld.sessions.insert(session);
        }
    }
    for member in named.members {
        if read_withholds_member(admission, audience, mob_id, &member).await? {
            withheld.members.insert(member);
        }
    }
    Ok(withheld)
}

/// A write that names a binding is judged before it is taken, by the
/// judgment the reads use ([`withheld_in`]): where the binding names a
/// member the console caller is not shown, the write answers the service's
/// own not-found for the binding id the caller gave, as `goal/status` reads
/// it, and nothing is written. Each write asks this where it first looks
/// the binding up, so the answer is the one a binding id no binding holds
/// gets there. A binding the service does not hold is answered by the write
/// itself, and only the service's not-found says that it holds none. Where
/// the read of the binding fails in any other way nothing is decided: the
/// write is answered that failure and nothing is written. A caller with no
/// access view, and the host's own surface, are not judged.
async fn refuse_withheld_binding(
    surface: &WorkgraphSurface<'_>,
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    namespace: Option<WorkNamespace>,
    binding_id: &WorkAttentionBindingId,
) -> Result<(), JsonRpcError> {
    let WorkgraphSurface::Console {
        access: Some(view), ..
    } = surface
    else {
        return Ok(());
    };
    let found = match service
        .attention_binding(meerkat::AttentionBindingRequest {
            binding_id: binding_id.clone(),
            realm_id: None,
            namespace: namespace.clone(),
        })
        .await
    {
        Ok(found) => found,
        Err(WorkGraphError::AttentionNotFound { .. }) => return Ok(()),
        Err(error) => return Err(workgraph_error_to_rpc(error)),
    };
    let binding = to_result_value(&found.attention);
    let audience = WorkgraphReadAudience {
        view,
        namespace: "",
    };
    let withheld = withheld_in(admission, audience, &binding).await?;
    if withheld.is_empty() {
        return Ok(());
    }
    Err(workgraph_error_to_rpc(WorkGraphError::attention_not_found(
        service.default_realm_id().to_string(),
        namespace.unwrap_or_else(|| service.default_namespace().clone()),
        binding_id.clone(),
    )))
}

/// A write that moves a binding onto a target answers the binding as its
/// caller reads it before the target is read. Whether a target is occupied
/// is read as the host reads, and that read leaves out the binding the call
/// names ([`WorkGraphAdmission::check_target_free`]). Asked first, it finds
/// the target free for a binding the caller is not given that holds it, and
/// occupied for a binding id that names nothing: the two calls would be
/// answered apart, and the refusal would tell which binding holds the
/// target. So the binding is looked up here, as the caller. One the
/// caller's access view withholds, one the caller is not given and one that
/// names nothing all answer the service's not-found, whatever holds the
/// target.
async fn binding_as_its_caller_reads_it(
    surface: &WorkgraphSurface<'_>,
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    namespace: Option<WorkNamespace>,
    binding_id: &WorkAttentionBindingId,
) -> Result<(), JsonRpcError> {
    refuse_withheld_binding(surface, service, admission, namespace.clone(), binding_id).await?;
    service
        .attention_binding(meerkat::AttentionBindingRequest {
            binding_id: binding_id.clone(),
            realm_id: None,
            namespace,
        })
        .await
        .map_err(workgraph_error_to_rpc)?;
    Ok(())
}

/// The access view of a console caller that has one.
fn console_view<'a>(surface: &WorkgraphSurface<'a>) -> Option<&'a crate::access::AccessView> {
    match surface {
        WorkgraphSurface::Console { access, .. } => *access,
        WorkgraphSurface::HostStdin => None,
    }
}

/// The service's own not-found for the item id the caller gave, as the item
/// read answers an id no item holds.
fn item_not_found(
    service: &WorkGraphService,
    namespace: Option<WorkNamespace>,
    id: &WorkItemId,
) -> JsonRpcError {
    workgraph_error_to_rpc(WorkGraphError::not_found(
        service.default_realm_id().to_string(),
        namespace.unwrap_or_else(|| service.default_namespace().clone()),
        id.clone(),
    ))
}

/// An item id no item is ever stored under: one control character. The
/// WorkGraph makes every item's id itself (`work_` and a generated id; a
/// create carries no id of the caller's), and its id type refuses to build
/// an id that holds a control character ([`WorkItemId::new`]), so no item
/// is created under this one. It is built as an id arrives in a request,
/// which takes any string. `None` when the id type would build it after
/// all, or when a request no longer takes it: the id is then not used.
fn unheld_item_id() -> Option<WorkItemId> {
    const UNHELD: &str = "\u{1}";
    if WorkItemId::new(UNHELD).is_ok() {
        return None;
    }
    serde_json::from_value(Value::String(UNHELD.to_string())).ok()
}

/// Whether the item `id`, as the item read answers it, names a member the
/// console caller of `view` is not shown ([`withheld_in`]): the item read
/// answers such a caller the service's own not-found for it. An item the
/// service does not hold is not withheld: a write answers for it itself.
/// Only the service's not-found says so. Where the read fails in any other
/// way nothing is decided: the write is answered that failure and nothing
/// is written. A caller with no access view, and the host's own surface,
/// are not judged.
async fn item_withheld(
    view: Option<&crate::access::AccessView>,
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    namespace: Option<WorkNamespace>,
    id: &WorkItemId,
) -> Result<bool, JsonRpcError> {
    let Some(view) = view else {
        return Ok(false);
    };
    // The item and its targets from one store read, as the item read
    // answers them.
    let item = match service.get_view(None, namespace, id.clone()).await {
        Ok(item) => item,
        Err(WorkGraphError::NotFound { .. }) => return Ok(false),
        Err(error) => return Err(workgraph_error_to_rpc(error)),
    };
    item_view_withheld(view, admission, &item).await
}

/// Judge the same item and targets that the caller would disclose.
pub(crate) async fn item_view_withheld(
    view: &crate::access::AccessView,
    admission: &WorkGraphAdmission,
    item: &meerkat::WorkItemView,
) -> Result<bool, JsonRpcError> {
    let answer = serde_json::json!({ "item": item });
    let audience = WorkgraphReadAudience {
        view,
        namespace: "",
    };
    let withheld = withheld_in(admission, audience, &answer).await?;
    let mob_id = &admission.mob_handle().definition().id;
    Ok(!withheld.is_empty() && answer_names_withheld(mob_id, &answer, &withheld))
}

/// A write that names an item by its id is judged before it is taken, by
/// the judgment the reads use ([`item_withheld`]): where the item read
/// answers the caller not-found, the write answers that not-found for the
/// item id the caller gave, and nothing is written. Each write asks this
/// where it first looks the item up, so the answer is the one an id no
/// item holds gets there.
async fn refuse_withheld_item(
    view: Option<&crate::access::AccessView>,
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    namespace: Option<WorkNamespace>,
    id: &WorkItemId,
) -> Result<(), JsonRpcError> {
    if item_withheld(view, service, admission, namespace.clone(), id).await? {
        return Err(item_not_found(service, namespace, id));
    }
    Ok(())
}

/// A read's answer as a console caller reads it: a read answers a caller
/// what that caller may see. What names a member of this mob the caller's
/// view does not show ([`read_withholds_member`]), by an agent owner key in
/// any spelling, by a session target that member holds or by an owner key
/// of the session kind for such a session, is not in it:
///
/// - every list of the answer (items, attention bindings, edges, events,
///   facts) is answered without the entries that name such a member;
/// - `get` and `goal/status`, which answer one item or one binding, answer
///   the service's own not-found for the id the caller gave.
///
/// The answer of a caller with no access view, and the host's own surface,
/// are not passed here. A read that cannot judge a name answers one fixed
/// refusal ([`read_not_judged`]).
pub(crate) async fn read_answer_for_audience(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    audience: WorkgraphReadAudience<'_>,
    method: &str,
    params: &Value,
    mut answer: Value,
) -> Result<Value, JsonRpcError> {
    let mob_id = &admission.mob_handle().definition().id;
    let withheld = withheld_in(admission, audience, &answer).await?;
    if withheld.is_empty() {
        return Ok(answer);
    }
    match method {
        "meta/workgraph/goal/status" => {
            if !answer_names_withheld(mob_id, &answer, &withheld) {
                return Ok(answer);
            }
            let object = params_object(params)?;
            let binding_id = parse_binding_id(&object)?;
            let namespace =
                parse_namespace(&object)?.unwrap_or_else(|| service.default_namespace().clone());
            Err(workgraph_error_to_rpc(WorkGraphError::attention_not_found(
                service.default_realm_id().to_string(),
                namespace,
                binding_id,
            )))
        }
        "meta/workgraph/get" => {
            if !answer_names_withheld(mob_id, &answer, &withheld) {
                return Ok(answer);
            }
            let request: WorkGraphIdParams = parse_request(params_object(params)?)?;
            let namespace = request
                .namespace
                .unwrap_or_else(|| service.default_namespace().clone());
            Err(workgraph_error_to_rpc(WorkGraphError::not_found(
                service.default_realm_id().to_string(),
                namespace,
                request.id,
            )))
        }
        _ => {
            leave_out_withheld(mob_id, &mut answer, &withheld);
            if method == "meta/workgraph/snapshot" {
                operational::restrict_to_visible_items(&mut answer);
            }
            if answer_names_withheld(mob_id, &answer, &withheld) {
                return Err(read_not_judged());
            }
            Ok(answer)
        }
    }
}

/// Synthesize the confirm evidence for an evidence-less wire call: the kind
/// literal the goal's completion policy admits (mirrors the machine's
/// `required_confirmation_evidence_kind` vocabulary), keyed on the binding.
/// The service still validates the confirming principal and stamps the
/// canonical confirmation classification.
fn default_confirm_evidence(
    policy: &meerkat::WorkCompletionPolicy,
    binding_id: &WorkAttentionBindingId,
) -> meerkat::WorkEvidenceRef {
    let kind = match policy {
        meerkat::WorkCompletionPolicy::SelfAttest => "self_attest",
        meerkat::WorkCompletionPolicy::HostConfirmed => "host_confirmation",
        meerkat::WorkCompletionPolicy::PrincipalConfirmed => "principal_confirmation",
        meerkat::WorkCompletionPolicy::Supervisor { .. } => "supervisor_confirmation",
        meerkat::WorkCompletionPolicy::ReviewerQuorum { .. } => "reviewer_confirmation",
    };
    // Confirmation evidence is keyed on the ATTENTION binding; a work
    // EXECUTION binding (meerkat 0.8.16 flow-execution provenance) does not
    // exist on this path, and the constructor leaves it unset.
    meerkat::WorkEvidenceRef::new(kind, binding_id.as_str())
}

/// Parse wire-supplied `goal/confirm` evidence. Only provenance fields are
/// accepted — the canonical confirmation classification
/// (`confirmation_kind`/`confirming_owner_key`) is stamped by the service
/// from the completion policy + trusted principal, so wire callers cannot
/// mint it directly.
fn parse_confirm_evidence(value: &Value) -> Result<meerkat::WorkEvidenceRef, JsonRpcError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid_params("evidence must be a JSON object"))?;
    for key in object.keys() {
        if !matches!(key.as_str(), "kind" | "id" | "label" | "summary") {
            return Err(invalid_params(format!(
                "evidence.{key} is not accepted (allowed: kind, id, label, summary; \
                 confirmation classification is stamped server-side)"
            )));
        }
    }
    let field = |name: &str| -> Result<String, JsonRpcError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or_else(|| invalid_params(format!("evidence.{name} must be a non-empty string")))
    };
    let optional = |name: &str| -> Result<Option<String>, JsonRpcError> {
        match object.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_str()
                .map(|value| Some(value.to_string()))
                .ok_or_else(|| invalid_params(format!("evidence.{name} must be a string"))),
        }
    };
    // The wire surface does not carry an execution binding; typed execution
    // provenance stays server-minted (0.8.16 vocabulary), and the constructor
    // leaves it unset.
    let mut evidence = meerkat::WorkEvidenceRef::new(field("kind")?, field("id")?);
    evidence.label = optional("label")?;
    evidence.summary = optional("summary")?;
    Ok(evidence)
}

/// Fetch the live attention projection for `binding_id` — the server-side
/// authority witness `policy/escalate` and `attention/reassign` require.
async fn fetch_authority_projection(
    service: &WorkGraphService,
    binding_id: WorkAttentionBindingId,
    namespace: Option<WorkNamespace>,
) -> Result<meerkat::AttentionContextProjection, JsonRpcError> {
    let result = service
        .attention_projection(AttentionProjectionRequest {
            binding_id,
            realm_id: None,
            namespace,
        })
        .await
        .map_err(workgraph_error_to_rpc)?;
    Ok(result.projection)
}

/// `attention/reassign` demands `can_link_derived_from`, which the authority
/// machine derives only for coordinate-mode bindings — so for every other
/// mode the server-side witness ALWAYS fails the upstream authority check,
/// as a generic `InvalidInput`. Name the binding's mode and the restriction
/// so the caller learns why instead of retrying a request that can never
/// succeed. Everything else keeps the standard taxonomy.
fn reassign_error_to_rpc(
    error: WorkGraphError,
    binding_id: &WorkAttentionBindingId,
    mode: meerkat::WorkAttentionMode,
) -> JsonRpcError {
    match &error {
        WorkGraphError::InvalidInput(message)
            if message.contains("requires derived_from link authority") =>
        {
            let mode = serde_json::to_value(mode)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_else(|| format!("{mode:?}"));
            let detail = format!(
                "attention binding {binding_id} is in '{mode}' mode; meerkat 0.8.22 derives the \
                 derived_from link authority reassignment requires only for coordinate-mode \
                 bindings — pause the binding or recreate the goal with mode 'coordinate'",
            );
            JsonRpcError {
                code: WORKGRAPH_ERROR_CODE,
                message: format!("workgraph attention reassignment denied: {detail}"),
                data: Some(serde_json::json!({
                    "kind": "workgraph_error",
                    "detail": detail,
                })),
            }
        }
        _ => workgraph_error_to_rpc(error),
    }
}

/// Project an admission refusal onto the RPC wire taxonomy: occupancy
/// conflicts get the typed conflict code (the caller can free the target and
/// retry), check failures keep the standard workgraph error mapping, and a
/// failed cross-process sidecar lock fails CLOSED as a workgraph error — an
/// unserialized admission is exactly the race the lock exists to prevent.
pub(super) fn admission_error_to_rpc(error: WorkGraphAdmissionError) -> JsonRpcError {
    match error {
        WorkGraphAdmissionError::Occupied { detail } => workgraph_conflict(detail),
        WorkGraphAdmissionError::Service(error) => workgraph_error_to_rpc(error),
        WorkGraphAdmissionError::Lock(detail) => {
            let detail = format!("workgraph admission lock failed: {detail}");
            JsonRpcError {
                code: WORKGRAPH_ERROR_CODE,
                message: detail.clone(),
                data: Some(serde_json::json!({
                    "kind": "workgraph_error",
                    "detail": detail,
                })),
            }
        }
        WorkGraphAdmissionError::PrivateMember { member } => JsonRpcError {
            code: -32602,
            message: format!(
                "Invalid params: member '{member}' is private to a person and is built without \
                 WorkGraph tools, so no WorkGraph goal, attention binding or supervisor may name it"
            ),
            data: Some(serde_json::json!({
                "kind": PRIVATE_MEMBER_WORKGRAPH_TARGET_KIND,
                "member": member,
            })),
        },
        WorkGraphAdmissionError::MemberUnreadable { member, detail } => {
            let detail = format!("the target member '{member}' could not be read: {detail}");
            JsonRpcError {
                code: WORKGRAPH_ERROR_CODE,
                message: detail.clone(),
                data: Some(serde_json::json!({
                    "kind": "workgraph_error",
                    "detail": detail,
                })),
            }
        }
    }
}

/// Dispatch one `meta/workgraph/*` request against `service`.
///
/// `trusted_principal` is the console surface's authenticated principal,
/// promoted into `goal/confirm` via `with_trusted_principal`; the unified
/// stdin surface passes `None` (the host process itself is the trusted
/// party there).
///
/// `admission` is the runtime-wide [`WorkGraphAdmission`]: its mob handle
/// (with the shared session store's member-binding metadata as the
/// roster-miss fallback) backs identity-target lowering and the
/// session↔identity alias resolution the duplicate-binding guards need, and
/// its gate serializes the guards' check-then-act windows — both RPC
/// surfaces (unified stdin + console) and the agent tool plane must pass the
/// SAME instance or concurrent creates race past the check.
/// Which RPC surface a workgraph call arrived on. The host stdin surface is
/// host-trusted but carries no wire principal; the console surface carries
/// the authenticated console principal (`None` for an open console's
/// caller without a token), which owns the caller's claims and which
/// `attention/break_glass_reassign` requires for audit attribution, and the
/// signed-in person, whom `goal/confirm` promotes into the trusted
/// confirmation seam.
#[derive(Debug, Clone, Copy)]
pub(crate) enum WorkgraphSurface<'a> {
    HostStdin,
    Console {
        authenticated_principal: Option<&'a str>,
        /// The signed-in person the connection names, when it names one:
        /// the only console caller that confirms a goal.
        person: Option<&'a crate::http_console::ConsoleApprovalDecider>,
        /// The request's access view, when an access controller is wired: a
        /// release re-reads it under the configuration committed after its
        /// last await (an access admin releases anyone's claim).
        access: Option<&'a crate::access::AccessView>,
    },
}

/// Params for `meta/workgraph/facts`.
///
/// Deliberately narrower than `events`: `namespace` is not accepted, because
/// the projection is scoped exactly like the fact tail (this service's realm
/// and default namespace). `deny_unknown_fields` makes that refusal explicit -
/// silently ignoring a supplied `namespace` would read to a caller as a filter
/// that works.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FactsParams {
    /// Exclusive lower bound; pass back
    /// `WorkGraphFactPage::next_after_seq`.
    #[serde(default)]
    after_seq: Option<i64>,
    /// Page size, clamped into `1..=MAX_FACT_POLL_LIMIT` by the projection.
    #[serde(default)]
    limit: Option<usize>,
}

/// Answer a `meta/workgraph/*` request of `surface`. A read of a console
/// caller with an access view is answered as that caller reads it
/// ([`read_answer_for_audience`]), under the names the mob's own console
/// gives its members.
pub(crate) async fn handle_workgraph_method(
    service: Option<&WorkGraphService>,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    let audience = match surface {
        WorkgraphSurface::Console {
            access: Some(view), ..
        } if is_workgraph_read_method(method) => Some(WorkgraphReadAudience {
            view,
            namespace: "",
        }),
        _ => None,
    };
    answer_as_read_by(service, admission, surface, audience, method, params, true).await
}

/// Answer a `meta/workgraph/*` read of a Console shared by several
/// runtimes, for the runtime the Console selected. The caller is the person
/// that Console authenticated for the connection, bound to the call as the
/// runtime's own Console binds it. The answer is the one `audience` reads:
/// the caller's access view under the names that Console gives the
/// runtime's members. The route serves reads only, so it names no deciding
/// person.
pub(crate) async fn handle_workgraph_read_of_a_shared_console(
    service: Option<&WorkGraphService>,
    admission: &WorkGraphAdmission,
    authenticated_principal: Option<&str>,
    audience: Option<WorkgraphReadAudience<'_>>,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    let surface = WorkgraphSurface::Console {
        authenticated_principal,
        person: None,
        access: None,
    };
    answer_as_read_by(service, admission, surface, audience, method, params, false).await
}

/// One answer of the door, whole: the answer of the call
/// ([`answer_through`]), then what `audience` reads of it where the
/// entry names one ([`read_answer_for_audience`]), then what the answer
/// says of its caller ([`SaidOfTheCaller`]).
///
/// What is said of the caller is put on last, on whatever is answered: a
/// refusal the access view makes carries it as one the WorkGraph makes
/// does, so the two stay one refusal to the caller.
async fn answer_as_read_by(
    service: Option<&WorkGraphService>,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    audience: Option<WorkgraphReadAudience<'_>>,
    method: &str,
    params: &Value,
    primary: bool,
) -> Result<Value, JsonRpcError> {
    let scoped = service_for_the_call(service, surface, method).await?;
    let said = SaidOfTheCaller::of(&scoped);
    let answer = answer_through(&scoped, admission, surface, method, params).await;
    let mut answer = match (answer, audience, service) {
        (Ok(answer), Some(audience), Some(service)) => {
            read_answer_for_audience(service, admission, audience, method, params, answer).await
        }
        (answer, _, _) => answer,
    };
    if method == "meta/workgraph/snapshot"
        && let Ok(ref mut visible) = answer
    {
        holders::observe(admission, visible).await;
        if !primary {
            visible["supports_disposition"] = Value::Bool(false);
            visible["supports_wait_note"] = Value::Bool(false);
        }
    }
    // Use exactly the snapshot's caller and grant. Never append personal
    // history to the shared Console route or an incomplete audience view.
    if primary
        && method == "meta/workgraph/snapshot"
        && said.audience_membership.is_none()
        && let Ok(ref mut visible) = answer
    {
        meerkat_runtime::stack_relief::box_in_own_frame(|| {
            history::add_history(&scoped, admission, surface, visible)
        })
        .await;
    }
    said.put_on(answer)
}

/// What an answer of the door says of the caller it was made for, beside
/// what was asked. Today one thing: that the host could not read the
/// caller's audience membership, under the name and with the value the
/// WorkGraph tools use ([`meerkat::WORK_AUDIENCE_MEMBERSHIP_MEMBER`],
/// [`meerkat::WorkAudienceMembershipMarker`]). Such a caller is answered as
/// a caller of no audience, so its view may be incomplete, and an id it was
/// refused as unknown may name an item it is in fact given.
///
/// It depends on the caller alone: it is on every answer and every refusal
/// made for such a caller, whatever was asked and whatever the store holds.
/// A refusal that carried it only where an audience withheld the item
/// would be told apart from the refusal of an id that names nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SaidOfTheCaller {
    audience_membership: Option<meerkat::WorkAudienceMembershipMarker>,
}

impl SaidOfTheCaller {
    /// What the answers made through `service`, the value the call is
    /// answered through, say of the caller it is bound to.
    fn of(service: &WorkGraphService) -> Self {
        Self {
            audience_membership: service
                .audience_membership_unreadable()
                .then_some(meerkat::WorkAudienceMembershipMarker::Unreadable),
        }
    }

    /// Put it on what the door answers: as a member of an answer's object,
    /// and as a member of a refusal's `data`.
    fn put_on(self, answer: Result<Value, JsonRpcError>) -> Result<Value, JsonRpcError> {
        let Some(marker) = self.audience_membership else {
            return answer;
        };
        let member = meerkat::WORK_AUDIENCE_MEMBERSHIP_MEMBER.to_string();
        let marker = serde_json::json!(marker);
        match answer {
            Ok(mut answer) => {
                if let Some(members) = answer.as_object_mut() {
                    members.insert(member, marker);
                }
                Ok(answer)
            }
            Err(mut refusal) => {
                match refusal.data.as_mut() {
                    Some(Value::Object(data)) => {
                        data.insert(member, marker);
                    }
                    // A refusal with `data` of another shape keeps it.
                    Some(_) => {}
                    None => {
                        refusal.data = Some(Value::Object(Map::from_iter([(member, marker)])));
                    }
                }
                Err(refusal)
            }
        }
    }
}

/// The WorkGraph value one call of `surface` is answered through: the
/// launch's value, or the copy of it this door makes for the call.
async fn service_for_the_call<'a>(
    service: Option<&'a WorkGraphService>,
    surface: WorkgraphSurface<'_>,
    method: &str,
) -> Result<std::borrow::Cow<'a, WorkGraphService>, JsonRpcError> {
    if !is_workgraph_read_method(method) && !is_workgraph_mutating_method(method) {
        return Err(method_not_found());
    }
    // Console-only methods do not exist on the host stdin surface (mirrors
    // the console-methods-HTTP-only split in docs/api/rpc.mdx).
    if WORKGRAPH_CONSOLE_MUTATE_METHODS.contains(&method)
        && matches!(surface, WorkgraphSurface::HostStdin)
    {
        return Err(method_not_found());
    }
    let Some(service) = service else {
        return Err(workgraph_unavailable_error());
    };
    // The one place a Console caller is bound to its call, and the one
    // place a host operator is named as the origin of a WorkGraph write.
    // Both come from the principal this door authenticated for the
    // connection, and nothing a request carries is read for either.
    //
    // The origin is set for every signed-in caller. The caller is bound
    // only where the launch's value says something of audiences
    // (`WorkGraphService::audiences_are_judged_per_caller`, the question
    // Core's own tool entry asks). There a signed-in caller reads and
    // writes as itself: with what the host's membership source gives its
    // principal key, with nothing of a reach set on the value by hand, and
    // as the actor of the events its writes append. A caller with no
    // sign-in, and one whose principal makes no owner key, belong to no
    // audience there. On a launch that says nothing of audiences no caller
    // is bound and every answer is as it was. The host's stdin door
    // authenticates nobody: it reads the value as it was handed in, and its
    // writes stay attributed to nobody. The service made here is used for
    // this one call; every copy the handler makes of it below carries the
    // same caller and the same origin.
    Ok(match surface {
        WorkgraphSurface::Console {
            authenticated_principal: Some(principal),
            ..
        } if !principal.trim().is_empty() => {
            let operators =
                service
                    .clone()
                    .with_commit_origin(meerkat::WorkGraphCommitOrigin::Operator {
                        principal: principal.trim().to_string(),
                    });
            std::borrow::Cow::Owned(if service.audiences_are_judged_per_caller() {
                match console_trusted_principal(Some(principal)) {
                    Some(caller) => operators
                        .for_caller(caller)
                        .await
                        .map_err(workgraph_error_to_rpc)?,
                    None => outside_every_audience(operators),
                }
            } else {
                operators
            })
        }
        WorkgraphSurface::Console { .. } if service.audiences_are_judged_per_caller() => {
            std::borrow::Cow::Owned(outside_every_audience(service.clone()))
        }
        WorkgraphSurface::Console { .. } | WorkgraphSurface::HostStdin => {
            std::borrow::Cow::Borrowed(service)
        }
    })
}

/// The answer of one call through `service`, the value
/// [`service_for_the_call`] gave it.
async fn answer_through(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    method: &str,
    params: &Value,
) -> Result<Value, JsonRpcError> {
    let mob_id = &admission.mob_handle().definition().id;
    let object = params_object(params)?;
    // The service is realm-scoped at construction; a caller-supplied realm
    // would silently address foreign realm rows in the shared store file.
    if object.contains_key("realm_id") {
        return Err(invalid_params(
            "realm_id is not accepted; workgraph is scoped to this runtime's realm",
        ));
    }
    match method {
        "meta/workgraph/snapshot" => {
            let filter: WorkGraphSnapshotFilter = parse_request(object)?;
            meerkat_runtime::stack_relief::box_in_own_frame(|| {
                operational::snapshot(service, admission, surface, filter)
            })
            .await
        }
        "meta/workgraph/list" => {
            let filter: WorkItemFilter = parse_request(object)?;
            let page = service
                .list_page_views(filter)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&page))
        }
        "meta/workgraph/get" => {
            let request: WorkGraphIdParams = parse_request(object)?;
            // The item and its targets from one store read, as every read
            // of an item answers them.
            let item = service
                .get_view(None, request.namespace, request.id)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(serde_json::json!({ "item": item }))
        }
        "meta/workgraph/ready" => {
            let filter: ReadyWorkFilter = parse_request(object)?;
            let page = service
                .ready_page_views(filter)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&page))
        }
        "meta/workgraph/events" => {
            let filter: WorkGraphEventFilter = parse_request(object)?;
            // The event page answer with what the store recorded beside each
            // event (who wrote it, the labels before it); no feed filter.
            let page = service
                .events_page_in_feed(filter, &meerkat::WorkGraphFeedFilter::default())
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&page))
        }
        "meta/workgraph/facts" => {
            let request: FactsParams = parse_request(object)?;
            let page = crate::workgraph_events::poll_workgraph_facts(
                service,
                request.after_seq,
                request
                    .limit
                    .unwrap_or(crate::workgraph_events::DEFAULT_FACT_POLL_LIMIT),
            )
            .await
            .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&page))
        }
        "meta/workgraph/attention/list" => {
            reject_non_default_namespace(service, &object)?;
            let mut object = object;
            normalize_attention_status_param(&mut object)?;
            let mut request: AttentionListRequest = parse_request(object)?;
            // A filter naming a member hidden from the caller lists what a
            // name no member holds lists.
            if let Some(target) = request.target.take() {
                request.target = Some(absent_if_hidden(&surface, mob_id, admission, target).await?);
            }
            let result = service
                .list_attention(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/goal/status" => {
            // The goal status with its item's targets and, beside them, what
            // the attention weighing ledger holds for the binding.
            let request: GoalStatusRequest = parse_request(object)?;
            let result = service
                .goal_attention_status(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            let mut answer = to_result_value(&result);
            // Console access to this mob is not access to activity in other
            // mobs sharing the ledger. Keep the public continuity facts, not
            // the store-wide counters. The binding's own weighing is intact.
            if matches!(surface, WorkgraphSurface::Console { .. })
                && let Some(read) = answer
                    .get_mut("attention_continuity")
                    .and_then(Value::as_object_mut)
            {
                read.retain(|key, _| {
                    matches!(
                        key.as_str(),
                        "continuity" | "enrolled" | "ledger_epoch" | "verdict" | "witness"
                    )
                });
                if let Some(witness) = read.get_mut("witness").and_then(Value::as_object_mut) {
                    witness.retain(|key, _| {
                        matches!(key.as_str(), "witness" | "names_ledger" | "epoch")
                    });
                }
            }
            Ok(answer)
        }
        _ => {
            meerkat_runtime::stack_relief::box_in_own_frame(|| {
                workgraph_write_answer(service, admission, surface, method, params, object)
            })
            .await
        }
    }
}

// A graph read must not carry the construction frames of the mutation arms.
// The write still runs on the same task with the same admission and caller.
async fn workgraph_write_answer(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    surface: WorkgraphSurface<'_>,
    method: &str,
    params: &Value,
    object: Map<String, Value>,
) -> Result<Value, JsonRpcError> {
    let mob_id = &admission.mob_handle().definition().id;
    match method {
        "meta/workgraph/create" => {
            // The released request and, beside it in the same params, the
            // targets the new item starts with.
            let create: meerkat::CreateWorkItemWithTargets = parse_request(object)?;
            let item = service
                .create_with_targets(create.request, create.targets)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(serde_json::json!({ "item": item }))
        }
        "meta/workgraph/update" => {
            // The released request and, beside it in the same params, what
            // the update does to the item's targets.
            let update: meerkat::UpdateWorkItemWithTargets = parse_request(object)?;
            refuse_withheld_item(
                console_view(&surface),
                service,
                admission,
                update.request.namespace.clone(),
                &update.request.id,
            )
            .await?;
            let item = service
                .update_with_targets(update.request, update.targets)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(serde_json::json!({ "item": item }))
        }
        "meta/workgraph/claim" => {
            let mut object = object;
            let decider = requested_decider(surface, &mut object)?;
            if decider.is_some() {
                reject_non_default_namespace(service, &object)?;
            }
            // On the console a claim is owned by its caller: the owner comes
            // from the connection, and an owner that names anyone else is
            // refused.
            if let WorkgraphSurface::Console {
                authenticated_principal,
                ..
            } = surface
            {
                let owner = match decider {
                    Some(person) => serde_json::json!({"key": person.decision_owner()?}),
                    None => console_claim_owner(authenticated_principal, object.get("owner"))?,
                };
                object.insert("owner".to_string(), owner);
            }
            // The wire contract writes owner flat ({kind, id, display_name?});
            // upstream WorkOwner nests the key. Accept both shapes.
            if let Some(Value::Object(owner)) = object.get("owner")
                && !owner.contains_key("key")
                && owner.contains_key("kind")
            {
                let mut normalized = Map::new();
                normalized.insert(
                    "key".to_string(),
                    serde_json::json!({
                        "kind": owner.get("kind"),
                        "id": owner.get("id"),
                    }),
                );
                if let Some(display_name) = owner.get("display_name") {
                    normalized.insert("display_name".to_string(), display_name.clone());
                }
                object.insert("owner".to_string(), Value::Object(normalized));
            }
            let request: ClaimWorkItemRequest = parse_request(object)?;
            refuse_withheld_item(
                console_view(&surface),
                service,
                admission,
                request.namespace.clone(),
                &request.id,
            )
            .await?;
            if let Some(person) = decider {
                person.recheck(method, params)?;
                if !crate::console_work_grants::can_claim(person, mob_id.as_str(), &request.id) {
                    return Err(decider_claim_denied());
                }
            }
            let item = service
                .claim(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/release" => {
            let mut object = object;
            let decider = requested_decider(surface, &mut object)?;
            if decider.is_some() {
                reject_non_default_namespace(service, &object)?;
            }
            let request: ReleaseWorkItemRequest = parse_request(object)?;
            // On the console the claim's owner releases it; an access admin
            // releases anyone's, as a break-glass release the work graph
            // records with the admin and the claim released.
            let admin = match surface {
                WorkgraphSurface::HostStdin => None,
                WorkgraphSurface::Console {
                    authenticated_principal,
                    access,
                    ..
                } => {
                    console_release_admin(
                        service,
                        admission,
                        authenticated_principal,
                        decider,
                        access,
                        &request,
                        params,
                    )
                    .await?
                }
            };
            let item = match admin {
                None => service.release(request).await,
                Some(principal) => {
                    service
                        .break_glass_release(BreakGlassReleaseWorkItemRequest {
                            id: request.id,
                            realm_id: request.realm_id,
                            namespace: request.namespace,
                            expected_revision: request.expected_revision,
                            principal,
                        })
                        .await
                }
            }
            .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/dispose" => {
            let request = parse_request(object)?;
            meerkat_runtime::stack_relief::box_in_own_frame(|| {
                operational::dispose(service, admission, surface, request, params)
            })
            .await
        }
        "meta/workgraph/close" => {
            let request: CloseWorkItemRequest = parse_request(object)?;
            if meerkat::WorkGraphMachine::close_target(request.status)
                .map_err(workgraph_error_to_rpc)?
                .is_none()
            {
                return Err(invalid_params(
                    "status must be one of: completed, cancelled, failed",
                ));
            }
            refuse_withheld_item(
                console_view(&surface),
                service,
                admission,
                request.namespace.clone(),
                &request.id,
            )
            .await?;
            let item = service
                .close(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/block" => {
            #[derive(serde::Deserialize)]
            struct BlockParams {
                #[serde(default)]
                wait_note: Option<meerkat::WorkWaitNote>,
                id: WorkItemId,
                expected_revision: u64,
                #[serde(default)]
                namespace: Option<WorkNamespace>,
            }
            let request: BlockParams = parse_request(object)?;
            refuse_withheld_item(
                console_view(&surface),
                service,
                admission,
                request.namespace.clone(),
                &request.id,
            )
            .await?;
            if let Some(note) = request.wait_note {
                let item = service
                    .block_with_note(
                        None,
                        request.namespace,
                        request.id,
                        request.expected_revision,
                        note,
                    )
                    .await
                    .map_err(workgraph_error_to_rpc)?;
                return Ok(serde_json::json!({ "item": item }));
            }
            let item = service
                .block(
                    None,
                    request.namespace,
                    request.id,
                    request.expected_revision,
                )
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/unblock" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct UnblockParams {
                id: WorkItemId,
                expected_revision: u64,
                namespace: Option<WorkNamespace>,
            }
            let request: UnblockParams = parse_request(object)?;
            refuse_withheld_item(
                console_view(&surface),
                service,
                admission,
                request.namespace.clone(),
                &request.id,
            )
            .await?;
            let item = service
                .unblock(
                    None,
                    request.namespace,
                    request.id,
                    request.expected_revision,
                )
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/link" => {
            let request: LinkWorkItemsRequest = parse_request(object)?;
            let edge = service
                .link(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(serde_json::json!({ "edge": edge }))
        }
        "meta/workgraph/evidence/add" => {
            let request: AddEvidenceRequest = parse_request(object)?;
            if item_withheld(
                console_view(&surface),
                service,
                admission,
                request.namespace.clone(),
                &request.id,
            )
            .await?
            {
                // The item is answered as an id no item holds. The service
                // refuses two kinds of evidence before it looks the item up,
                // so the write is handed to it under such an id: what it
                // refuses of the request itself comes first, and its
                // not-found is spelled for the id the caller gave. The id
                // is one no item is ever stored under ([`unheld_item_id`]),
                // so nothing is written.
                let namespace = request.namespace.clone();
                let id = request.id.clone();
                let Some(unheld_id) = unheld_item_id() else {
                    return Err(item_not_found(service, namespace, &id));
                };
                let mut unheld = request;
                unheld.id = unheld_id;
                return Err(match service.add_evidence(unheld).await {
                    Err(WorkGraphError::NotFound { .. }) | Ok(_) => {
                        item_not_found(service, namespace, &id)
                    }
                    Err(refusal) => workgraph_error_to_rpc(refusal),
                });
            }
            let item = service
                .add_evidence(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/policy/escalate" => {
            reject_non_default_namespace(service, &object)?;
            if object.contains_key("authority_projection") {
                return Err(invalid_params(
                    "authority_projection is not accepted; the authority witness is fetched \
                     server-side from binding_id",
                ));
            }
            #[derive(serde::Deserialize)]
            struct PolicyEscalateParams {
                id: WorkItemId,
                expected_revision: u64,
                completion_policy: meerkat::WorkCompletionPolicy,
                #[serde(default)]
                namespace: Option<WorkNamespace>,
            }
            let binding_id = parse_binding_id(&object)?;
            let mut object = object;
            object.remove("binding_id");
            let params: PolicyEscalateParams = parse_request(object)?;
            refuse_hidden_supervisor(&surface, mob_id, admission, &params.completion_policy)
                .await?;
            refuse_withheld_binding(
                &surface,
                service,
                admission,
                params.namespace.clone(),
                &binding_id,
            )
            .await?;
            let projection =
                fetch_authority_projection(service, binding_id, params.namespace.clone()).await?;
            let item = service
                .escalate_policy(PolicyEscalateRequest {
                    id: params.id,
                    realm_id: None,
                    namespace: params.namespace,
                    expected_revision: params.expected_revision,
                    authority_projection: projection,
                    completion_policy: params.completion_policy,
                })
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(item_answer(service, item).await)
        }
        "meta/workgraph/goal/create" => {
            reject_non_default_namespace(service, &object)?;
            let mut object = object;
            let target_value = object
                .remove("target")
                .ok_or_else(|| invalid_params("target is required"))?;
            let target = resolve_goal_target(mob_id, &target_value)?;
            let spelled = target_spelling(mob_id, &target);
            let target = admission
                .lower_member_session_target(target)
                .await
                .map_err(admission_error_to_rpc)?;
            refuse_hidden_target(&surface, mob_id, &target, &spelled)?;
            refuse_private_member_target(&surface, admission, &target, &spelled).await?;
            crate::workgraph_realm::refuse_foreign_mob_target(&target, service)
                .map_err(workgraph_error_to_rpc)?;
            object.insert("target".to_string(), to_result_value(&target));
            // The released request and, beside it in the same params, the
            // targets the goal's item starts with.
            let meerkat::GoalCreateWithTargets {
                request, targets, ..
            } = parse_request(object)?;
            refuse_hidden_supervisor(&surface, mob_id, admission, &request.completion_policy)
                .await?;
            let _permit = admission.acquire().await.map_err(admission_error_to_rpc)?;
            admission
                .check_target_free(
                    service,
                    request.namespace.clone(),
                    &request.target.to_attention_target(),
                    None,
                    "creating another goal for the same target",
                )
                .await
                .map_err(admission_error_to_rpc)?;
            let result = service
                .create_goal_with_targets(request, targets)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/goal/confirm" => {
            let binding_id = parse_binding_id(&object)?;
            let expected_revision = parse_expected_revision(&object)?;
            let namespace = parse_namespace(&object)?;
            // A confirmation follows the console's decide rule: only a
            // signed-in person confirms, as itself.
            let person = match surface {
                WorkgraphSurface::HostStdin => None,
                WorkgraphSurface::Console { person, .. } => {
                    Some(person.ok_or_else(crate::http_console::approver_unauthenticated_error)?)
                }
            };
            let evidence = match object.get("evidence") {
                None | Some(Value::Null) => {
                    // Evidence-less confirm: derive the admissible evidence
                    // kind from the goal's completion policy.
                    refuse_withheld_binding(
                        &surface,
                        service,
                        admission,
                        namespace.clone(),
                        &binding_id,
                    )
                    .await?;
                    let status = service
                        .goal_status(GoalStatusRequest {
                            binding_id: binding_id.clone(),
                            realm_id: None,
                            namespace: namespace.clone(),
                        })
                        .await
                        .map_err(workgraph_error_to_rpc)?;
                    default_confirm_evidence(&status.item.completion_policy, &binding_id)
                }
                Some(value) => parse_confirm_evidence(value)?,
            };
            // A confirmation that carries its evidence looks the binding up
            // when it is applied. It is judged here, before the last await,
            // and answered after the person is checked again, where the
            // confirmation's own lookup answers.
            let judged = refuse_withheld_binding(
                &surface,
                service,
                admission,
                namespace.clone(),
                &binding_id,
            )
            .await;
            #[cfg(test)]
            crate::http_console::console_decide_holds::pass(&binding_id.to_string()).await;
            // After the last await, right before the confirmation is
            // applied: the person must still be current, and the access
            // configuration committed now must still grant the confirmation.
            if let Some(person) = person {
                person.recheck(method, params)?;
            }
            judged?;
            let request = GoalConfirmRequest {
                binding_id,
                realm_id: None,
                namespace,
                expected_revision,
                evidence,
                principal: None,
                trusted_principal: None,
            }
            .with_trusted_principal(
                person.and_then(|person| console_trusted_principal(Some(person.principal()))),
            );
            let result = service
                .goal_confirm(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(goal_answer(service, result.item, result.attention).await)
        }
        "meta/workgraph/goal/request_close" => {
            let request: GoalRequestCloseRequest = parse_request(object)?;
            refuse_withheld_binding(
                &surface,
                service,
                admission,
                request.namespace.clone(),
                &request.binding_id,
            )
            .await?;
            let result = service
                .goal_request_close(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(goal_answer(service, result.item, result.attention).await)
        }
        "meta/workgraph/attention/pause" => {
            reject_non_default_namespace(service, &object)?;
            let request: AttentionPauseRequest = parse_request(object)?;
            refuse_withheld_binding(
                &surface,
                service,
                admission,
                request.namespace.clone(),
                &request.binding_id,
            )
            .await?;
            // A pause with a deadline ends by itself: at the deadline the
            // binding is active again and no method is asked. For a binding
            // that names a member private to a person that is a resume, so
            // it is refused as one; a pause with no deadline is taken.
            if request.until.is_some() {
                admission
                    .refuse_private_member_resume(
                        service,
                        request.namespace.clone(),
                        &request.binding_id,
                    )
                    .await
                    .map_err(|error| {
                        private_member_refusal(&surface, error, &request.binding_id.to_string())
                    })?;
            }
            let result = service
                .pause_attention(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/attention/resume" => {
            reject_non_default_namespace(service, &object)?;
            let request: AttentionResumeRequest = parse_request(object)?;
            refuse_withheld_binding(
                &surface,
                service,
                admission,
                request.namespace.clone(),
                &request.binding_id,
            )
            .await?;
            // A binding that names a member private to a person is not
            // resumed, as none is made onto one.
            admission
                .refuse_private_member_resume(
                    service,
                    request.namespace.clone(),
                    &request.binding_id,
                )
                .await
                .map_err(|error| {
                    private_member_refusal(&surface, error, &request.binding_id.to_string())
                })?;
            let _permit = admission.acquire().await.map_err(admission_error_to_rpc)?;
            admission
                .check_resume_target_free(service, request.namespace.clone(), &request.binding_id)
                .await
                .map_err(admission_error_to_rpc)?;
            let result = service
                .resume_attention(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/attention/reassign" => {
            reject_non_default_namespace(service, &object)?;
            if object.contains_key("authority_projection") {
                return Err(invalid_params(
                    "authority_projection is not accepted; the authority witness is fetched \
                     server-side from binding_id",
                ));
            }
            let binding_id = parse_binding_id(&object)?;
            let expected_revision = parse_expected_revision(&object)?;
            let namespace = parse_namespace(&object)?;
            let target_value = object
                .get("target")
                .ok_or_else(|| invalid_params("target is required"))?;
            let target = resolve_goal_target(mob_id, target_value)?;
            let spelled = target_spelling(mob_id, &target);
            let target = admission
                .lower_member_session_target(target)
                .await
                .map_err(admission_error_to_rpc)?;
            refuse_hidden_target(&surface, mob_id, &target, &spelled)?;
            refuse_private_member_target(&surface, admission, &target, &spelled).await?;
            crate::workgraph_realm::refuse_foreign_mob_target(&target, service)
                .map_err(workgraph_error_to_rpc)?;
            let _permit = admission.acquire().await.map_err(admission_error_to_rpc)?;
            binding_as_its_caller_reads_it(
                &surface,
                service,
                admission,
                namespace.clone(),
                &binding_id,
            )
            .await?;
            admission
                .check_target_free(
                    service,
                    namespace.clone(),
                    &target.to_attention_target(),
                    Some(&binding_id),
                    "reassigning this binding onto the same target",
                )
                .await
                .map_err(admission_error_to_rpc)?;
            let projection =
                fetch_authority_projection(service, binding_id.clone(), namespace.clone()).await?;
            let binding_mode = projection.mode;
            let result = service
                .reassign_attention(AttentionReassignRequest {
                    binding_id: binding_id.clone(),
                    realm_id: None,
                    namespace,
                    expected_revision,
                    authority_projection: projection,
                    target,
                })
                .await
                .map_err(|error| reassign_error_to_rpc(error, &binding_id, binding_mode))?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/attention/prune" => {
            // Terminal-binding GC (upstream ask 24): deletes only
            // superseded/stopped binding rows; the event stream keeps the
            // audit history. Scope narrowing beyond this runtime's realm and
            // default namespace is the caller's `updated_before` bound.
            reject_non_default_namespace(service, &object)?;
            // A prune deletes every ended binding of the graph up to its
            // bound, whatever audience the binding's goal belongs to, and a
            // caller bound to its call is given only what the host's
            // audiences give it. So where the value says something of
            // audiences the prune at the Console is an access admin's
            // alone, under the configuration committed now, as the
            // reconciliation below is: a caller who holds
            // `workgraph.manage` and is no access admin is refused, a
            // member of an audience included, and so is every caller of a
            // console with no access configuration. The host's stdin door
            // authenticates nobody and is no Console caller: its prune is
            // carried out as before, and so is every caller's where the
            // value says nothing of audiences.
            if service.audiences_are_judged_per_caller()
                && let WorkgraphSurface::Console { access, .. } = surface
                && !access
                    .map(crate::access::AccessView::refreshed)
                    .as_ref()
                    .is_some_and(crate::access::AccessView::can_administer)
            {
                return Err(JsonRpcError {
                    code: crate::http_console::ACCESS_DENIED_RPC_CODE,
                    message: "only an access admin prunes attention bindings where the \
                              WorkGraph names audiences; nothing was deleted"
                        .to_string(),
                    data: Some(serde_json::json!({ "kind": "access_denied" })),
                });
            }
            let request: AttentionPruneRequest = parse_request(object)?;
            let result = service
                .prune_terminal_attention(request)
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/attention/break_glass_reassign" => {
            // Upstream ask 23, doctrine-reframed: the ONE host-plane recovery
            // for a binding stuck on a wedged/retired agent with no
            // coordinator holding authority. Console surface only (the
            // HostStdin gate above); the principal is the authenticated
            // console principal — never a wire parameter — and a non-empty
            // reason is mandatory. Upstream records both in the workgraph
            // event stream and bypasses the authority witness while keeping
            // revision CAS, item non-terminality, and target occupancy.
            reject_non_default_namespace(service, &object)?;
            let WorkgraphSurface::Console {
                authenticated_principal,
                ..
            } = surface
            else {
                return Err(method_not_found());
            };
            let Some(principal) = authenticated_principal
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return Err(JsonRpcError {
                    code: -32030,
                    message: "break-glass reassignment requires an authenticated console \
                              principal for audit attribution"
                        .to_string(),
                    data: Some(serde_json::json!({ "kind": "access_denied" })),
                });
            };
            if object.contains_key("principal") {
                return Err(invalid_params(
                    "principal is not accepted; the authenticated console principal is recorded",
                ));
            }
            if object.contains_key("authority_projection") {
                return Err(invalid_params(
                    "authority_projection is not accepted; break-glass bypasses the witness \
                     by design and is audited instead",
                ));
            }
            let binding_id = parse_binding_id(&object)?;
            let expected_revision = parse_expected_revision(&object)?;
            let namespace = parse_namespace(&object)?;
            let reason = object
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| invalid_params("reason is required and must be non-empty"))?
                .to_string();
            let target_value = object
                .get("target")
                .ok_or_else(|| invalid_params("target is required"))?;
            let target = resolve_goal_target(mob_id, target_value)?;
            let spelled = target_spelling(mob_id, &target);
            let target = admission
                .lower_member_session_target(target)
                .await
                .map_err(admission_error_to_rpc)?;
            refuse_hidden_target(&surface, mob_id, &target, &spelled)?;
            refuse_private_member_target(&surface, admission, &target, &spelled).await?;
            crate::workgraph_realm::refuse_foreign_mob_target(&target, service)
                .map_err(workgraph_error_to_rpc)?;
            let _permit = admission.acquire().await.map_err(admission_error_to_rpc)?;
            binding_as_its_caller_reads_it(
                &surface,
                service,
                admission,
                namespace.clone(),
                &binding_id,
            )
            .await?;
            admission
                .check_target_free(
                    service,
                    namespace.clone(),
                    &target.to_attention_target(),
                    Some(&binding_id),
                    "break-glass reassigning this binding onto the same target",
                )
                .await
                .map_err(admission_error_to_rpc)?;
            let result = service
                .break_glass_reassign_attention(BreakGlassAttentionReassignRequest {
                    binding_id,
                    realm_id: None,
                    namespace,
                    expected_revision,
                    target,
                    principal: principal.to_string(),
                    reason,
                })
                .await
                .map_err(workgraph_error_to_rpc)?;
            Ok(to_result_value(&result))
        }
        "meta/workgraph/attention/reconcile" => {
            // The online form of the operator's reconciliation of one
            // attention ledger record (the offline form is `meta_gateway
            // storage-reconcile-attention`). Console surface only (the
            // HostStdin gate above). The act carries the host's grant, so
            // this door says who the host's operator is: an access admin
            // under the configuration committed now. A caller that holds
            // `workgraph.manage` and is no access admin is refused, and so
            // is every caller of a console with no access configuration:
            // such a host's operator reconciles offline. The principal is
            // the authenticated console principal, never a wire parameter;
            // it and the mandatory reason are kept in the receipt. One
            // named record per request. The handler compares nothing: the
            // store's machine checks the statement against what the store
            // holds.
            reject_non_default_namespace(service, &object)?;
            let WorkgraphSurface::Console {
                authenticated_principal,
                access,
                ..
            } = surface
            else {
                return Err(method_not_found());
            };
            let denied = |message: &str| JsonRpcError {
                code: crate::http_console::ACCESS_DENIED_RPC_CODE,
                message: message.to_string(),
                data: Some(serde_json::json!({ "kind": "access_denied" })),
            };
            let Some(principal) = authenticated_principal
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return Err(denied(
                    "an attention reconciliation requires an authenticated console principal: \
                     its receipt records who reconciled",
                ));
            };
            if !access
                .map(crate::access::AccessView::refreshed)
                .as_ref()
                .is_some_and(crate::access::AccessView::can_administer)
            {
                return Err(denied(
                    "only an access admin reconciles an attention record; nothing was written",
                ));
            }
            if object.contains_key("principal") {
                return Err(invalid_params(
                    "principal is not accepted; the authenticated console principal is recorded",
                ));
            }
            if object.contains_key("scope") {
                return Err(invalid_params(
                    "scope is not accepted; a request reconciles the one record it names",
                ));
            }
            let binding_id = parse_binding_id(&object)?;
            let binding_revision = parse_expected_revision(&object)?;
            let stated = |field: &str| {
                object.get(field).and_then(Value::as_u64).ok_or_else(|| {
                    invalid_params(format!("{field} must be a non-negative integer"))
                })
            };
            let item_revision = stated("item_revision")?;
            let starts = stated("starts")?;
            let reason = object
                .get("reason")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| invalid_params("reason is required and must be non-empty"))?
                .to_string();
            let namespace = parse_namespace(&object)?;
            refuse_withheld_binding(&surface, service, admission, namespace.clone(), &binding_id)
                .await?;
            // The binding as this mob's graph holds it: a graph without it
            // answers as it answers every read of that binding.
            service
                .goal_status(GoalStatusRequest {
                    binding_id: binding_id.clone(),
                    realm_id: None,
                    namespace,
                })
                .await
                .map_err(workgraph_error_to_rpc)?;
            let reconciled = service
                .reconcile_attention_ledger_record(
                    &binding_id,
                    &meerkat::AttentionOperatorReconciliation {
                        scope: meerkat::AttentionReconciliationScope::NamedRecord,
                        binding_revision,
                        item_revision,
                        starts,
                        principal: principal.to_string(),
                        reason,
                    },
                )
                .await
                .map_err(reconciliation_refusal_to_rpc)?;
            Ok(serde_json::json!({ "reconciled": reconciled }))
        }
        _ => Err(method_not_found()),
    }
}

/// A decision seat belongs to the signed-in issuer and subject. Only
/// explicit requests switch owner keys. Audience checks still use the
/// policy principal on the original connection.
fn requested_decider<'a>(
    surface: WorkgraphSurface<'a>,
    object: &mut Map<String, Value>,
) -> Result<Option<&'a crate::http_console::ConsoleApprovalDecider>, JsonRpcError> {
    match object.remove("as_decider") {
        None | Some(Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => {}
        Some(_) => return Err(invalid_params("as_decider must be boolean")),
    }
    if object.contains_key("owner") {
        return Err(invalid_params("omit owner when claiming as a decider"));
    }
    match surface {
        WorkgraphSurface::Console {
            person: Some(person),
            ..
        } => Ok(Some(person)),
        WorkgraphSurface::Console { .. } => {
            Err(crate::http_console::person_authentication_required_error())
        }
        WorkgraphSurface::HostStdin => Err(invalid_params(
            "as_decider requires a signed-in Console user",
        )),
    }
}

fn decider_claim_denied() -> JsonRpcError {
    JsonRpcError {
        code: crate::http_console::ACCESS_DENIED_RPC_CODE,
        message: "The signed-in person cannot change this decision claim".into(),
        data: Some(serde_json::json!({"kind": "access_denied"})),
    }
}

/// The owner of a console claim: the caller the connection names. An open
/// console's caller without a token owns nothing
/// (`person_authentication_required`), and an `owner` param that names
/// anyone else, or carries a display name, is refused: the owner never
/// comes from the request.
fn console_claim_owner(
    authenticated_principal: Option<&str>,
    supplied: Option<&Value>,
) -> Result<Value, JsonRpcError> {
    let Some(key) = console_trusted_principal(authenticated_principal) else {
        return Err(crate::http_console::person_authentication_required_error());
    };
    if let Some(supplied) = supplied.filter(|owner| !owner.is_null()) {
        let supplied_key = supplied.get("key").unwrap_or(supplied);
        let names_caller = match (
            supplied_key.get("kind").and_then(Value::as_str),
            supplied_key.get("id").and_then(Value::as_str),
        ) {
            (Some(kind), Some(id)) => format!("{kind}:{id}") == key.canonical(),
            _ => false,
        };
        let display_name = supplied
            .get("display_name")
            .is_some_and(|name| !name.is_null());
        if !names_caller || display_name {
            return Err(invalid_params(
                "owner is not accepted: a console claim is owned by the signed-in caller",
            ));
        }
    }
    Ok(serde_json::json!({ "key": key }))
}

/// Who releases a console claim. An item the item read answers the caller
/// not-found is answered so here too, before anything of the item is told
/// ([`refuse_withheld_item`]). The check then reads the item at the release's
/// expected revision, and the release commits only at that revision, so the
/// claim checked is the claim released. After that read, the route's last
/// await, the caller's grants are read again under the access configuration
/// committed now. The claim's owner releases it with the plain release
/// (`Ok(None)`); an access admin under that configuration releases anyone's
/// claim as a break-glass release (`Ok(Some(admin))`); anyone else is
/// refused (`access_denied`). An open console's caller without a token owns
/// nothing (`person_authentication_required`).
async fn console_release_admin(
    service: &WorkGraphService,
    admission: &WorkGraphAdmission,
    authenticated_principal: Option<&str>,
    decider: Option<&crate::http_console::ConsoleApprovalDecider>,
    access: Option<&crate::access::AccessView>,
    request: &ReleaseWorkItemRequest,
    params: &Value,
) -> Result<Option<String>, JsonRpcError> {
    let Some(caller) = console_trusted_principal(authenticated_principal) else {
        return Err(crate::http_console::person_authentication_required_error());
    };
    refuse_withheld_item(
        access,
        service,
        admission,
        request.namespace.clone(),
        &request.id,
    )
    .await?;
    let item = service
        .get(None, request.namespace.clone(), request.id.clone())
        .await
        .map_err(workgraph_error_to_rpc)?;
    #[cfg(test)]
    crate::http_console::console_decide_holds::pass(&request.id.to_string()).await;
    if item.revision != request.expected_revision {
        return Err(workgraph_error_to_rpc(WorkGraphError::StaleRevision {
            id: request.id.clone(),
            expected: request.expected_revision,
            actual: item.revision,
        }));
    }
    let live = access.map(crate::access::AccessView::refreshed);
    if let Some(error) = crate::http_console::console_rpc_access_violation(
        live.as_ref(),
        "meta/workgraph/release",
        params,
    ) {
        return Err(error);
    }
    // The qualified holder may relinquish the lease even if the work
    // grant has since ended. Never fall through to an admin release.
    if let Some(person) = decider {
        person.recheck("meta/workgraph/release", params)?;
        let owner = person.decision_owner()?;
        return if item.claim.as_ref().map(|claim| &claim.owner.key) == Some(&owner) {
            Ok(None)
        } else {
            Err(decider_claim_denied())
        };
    }
    if item.claim.as_ref().map(|claim| &claim.owner.key) == Some(&caller) {
        return Ok(None);
    }
    if live
        .as_ref()
        .is_some_and(crate::access::AccessView::can_administer)
    {
        return Ok(Some(caller.id));
    }
    Err(JsonRpcError {
        code: crate::http_console::ACCESS_DENIED_RPC_CODE,
        message: "only the claim's owner or an access admin releases it; nothing was released"
            .to_string(),
        data: Some(serde_json::json!({ "kind": "access_denied" })),
    })
}

/// Resolve the console surface's trusted principal for `goal/confirm`.
/// Invalid principal tokens degrade to `None` (the confirm then fails loudly
/// for policies that require a principal) rather than silently minting a
/// malformed owner key.
pub(crate) fn console_trusted_principal(
    authenticated_principal: Option<&str>,
) -> Option<WorkOwnerKey> {
    let principal = authenticated_principal
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    match WorkOwnerKey::principal(principal) {
        Ok(key) => Some(key),
        Err(error) => {
            tracing::warn!(
                target: "meta::workgraph",
                error = %error,
                "console principal could not be lowered to a workgraph owner key",
            );
            None
        }
    }
}

/// `service` as a reader and a writer of no audience.
fn outside_every_audience(service: WorkGraphService) -> WorkGraphService {
    service.with_audience_grant(meerkat::WorkGraphAudienceGrant::outside_every_audience())
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use meerkat::WorkAttentionStatus;

    use super::*;

    #[test]
    fn decision_claim_requires_a_person_and_never_uses_a_supplied_owner() {
        let console = WorkgraphSurface::Console {
            authenticated_principal: Some("ordinary"),
            person: None,
            access: None,
        };
        let mut object = Map::new();
        assert!(matches!(requested_decider(console, &mut object), Ok(None)));
        object.insert("as_decider".into(), Value::Bool(false));
        assert!(matches!(requested_decider(console, &mut object), Ok(None)));
        for value in [
            Value::Null,
            Value::from("true"),
            Value::from(1),
            Value::Bool(true),
        ] {
            object.insert("as_decider".into(), value);
            assert!(requested_decider(console, &mut object).is_err());
        }
        object.insert("as_decider".into(), Value::Bool(true));
        assert!(requested_decider(WorkgraphSurface::HostStdin, &mut object).is_err());
        object.insert("as_decider".into(), Value::Bool(true));
        object.insert("owner".into(), serde_json::json!({"id":"ordinary"}));
        assert!(matches!(requested_decider(console, &mut object), Err(e) if e.code == -32602));
    }

    /// A member's row that cannot be read while a request's target is judged
    /// is answered to a console caller whose view does not show the member
    /// in the words the caller spelled, with no member name in the answer.
    /// The host's own surface, and a console with no access view, read the
    /// answer that names the member. The row is at the refusal function: it
    /// hands it the error a failing roster read makes, and no fixture makes
    /// a roster read fail.
    #[test]
    fn an_unreadable_member_is_answered_in_the_callers_words_where_the_view_does_not_show_it() {
        let unreadable = || WorkGraphAdmissionError::MemberUnreadable {
            member: "alpha-side".to_string(),
            detail: "the roster of alpha-side is closed".to_string(),
        };
        let controller = crate::access::AccessController::audience_only();
        let no_entry = controller.view_for_caller(Some("bob@example.test"), Some("bob-key"));
        assert!(
            !no_entry.knows_agent("alpha-side"),
            "control: the view holds no entry of the member"
        );
        let spelled = "attention_spelled-by-the-caller";
        let answer = private_member_refusal(
            &WorkgraphSurface::Console {
                authenticated_principal: Some("bob@example.test"),
                person: None,
                access: Some(&no_entry),
            },
            unreadable(),
            spelled,
        );
        let text = format!("{answer:?}");
        println!(
            "ROW: a console caller whose view holds no entry: names the member {}, carries the \
             caller's words {}",
            text.contains("alpha-side"),
            answer.message.contains(spelled)
        );
        assert!(
            !text.contains("alpha-side") && answer.message.contains(spelled),
            "the answer carries the caller's words and no member name: {text}"
        );
        for (who, surface) in [
            ("the host's own surface", WorkgraphSurface::HostStdin),
            (
                "a console with no access view",
                WorkgraphSurface::Console {
                    authenticated_principal: Some("bob@example.test"),
                    person: None,
                    access: None,
                },
            ),
        ] {
            let named = private_member_refusal(&surface, unreadable(), spelled);
            println!(
                "ROW: control: {who}: names the member {}",
                named.message.contains("alpha-side")
            );
            assert!(
                named.message.contains("alpha-side"),
                "control: {who} reads the answer that names the member: {named:?}"
            );
        }
    }

    #[test]
    fn method_predicates_partition_the_namespace() {
        for method in WORKGRAPH_READ_METHODS {
            assert!(is_workgraph_method(method));
            assert!(is_workgraph_read_method(method));
            assert!(!is_workgraph_mutating_method(method));
        }
        for method in WORKGRAPH_MUTATE_METHODS {
            assert!(is_workgraph_method(method));
            assert!(is_workgraph_mutating_method(method));
            assert!(!is_workgraph_read_method(method));
        }
        assert!(is_workgraph_method("meta/workgraph/bogus"));
        assert!(!is_workgraph_method("meta/memory/query"));
    }

    /// The fact projection is a READ. Every surface catalog and ABAC gate is
    /// driven off these arrays (`rpc.rs` advertises `WORKGRAPH_READ_METHODS`,
    /// `http_console.rs` maps `is_workgraph_read_method` to `workgraph.view`),
    /// so a fact page can never reach a caller who may not read WorkGraph.
    #[test]
    fn facts_is_a_read_method_on_every_surface() {
        assert!(WORKGRAPH_READ_METHODS.contains(&"meta/workgraph/facts"));
        assert!(is_workgraph_read_method("meta/workgraph/facts"));
        assert!(!is_workgraph_mutating_method("meta/workgraph/facts"));
        // Positive control: the predicate can say yes to a known mutator.
        assert!(is_workgraph_mutating_method("meta/workgraph/close"));
    }

    #[test]
    fn facts_params_refuse_a_silently_ignored_namespace() {
        let empty: FactsParams =
            serde_json::from_value(serde_json::json!({})).expect("empty params parse");
        assert_eq!(empty.after_seq, None);
        assert_eq!(empty.limit, None);

        let cursor: FactsParams = serde_json::from_value(serde_json::json!({
            "after_seq": 42,
            "limit": 8,
        }))
        .expect("cursor params parse");
        assert_eq!(cursor.after_seq, Some(42));
        assert_eq!(cursor.limit, Some(8));

        // A namespace filter does not exist here; accepting and dropping it
        // would read as a working scope narrowing.
        serde_json::from_value::<FactsParams>(serde_json::json!({ "namespace": "other" }))
            .expect_err("namespace must be refused, not ignored");
    }

    #[test]
    fn error_taxonomy_matches_wire_contract() {
        let conflict = workgraph_error_to_rpc(WorkGraphError::StaleRevision {
            id: WorkItemId::new("work_1").expect("id"),
            expected: 1,
            actual: 2,
        });
        assert_eq!(conflict.code, WORKGRAPH_CONFLICT_CODE);
        assert_eq!(
            conflict.data.as_ref().unwrap()["kind"],
            serde_json::json!("workgraph_conflict")
        );

        let conflict = workgraph_error_to_rpc(WorkGraphError::Conflict("busy".to_string()));
        assert_eq!(conflict.code, WORKGRAPH_CONFLICT_CODE);

        let params = workgraph_error_to_rpc(WorkGraphError::InvalidInput("bad".to_string()));
        assert_eq!(params.code, -32602);

        let other = workgraph_error_to_rpc(WorkGraphError::Store("io".to_string()));
        assert_eq!(other.code, WORKGRAPH_ERROR_CODE);
        assert_eq!(
            other.data.as_ref().unwrap()["kind"],
            serde_json::json!("workgraph_error")
        );
        assert!(
            other.data.as_ref().unwrap()["detail"]
                .as_str()
                .unwrap()
                .contains("io"),
            "full detail is disclosed (K2 posture)"
        );

        assert_eq!(
            workgraph_unavailable_error().code,
            WORKGRAPH_UNAVAILABLE_CODE
        );
    }

    /// Round-5 S2: `lowered_owner` — the spelling every serialized RESULT
    /// target carries — parses as an alias of `owner` with the same
    /// `owner_key` payload, so read-back targets round-trip into params.
    #[test]
    fn resolve_goal_target_accepts_the_lowered_owner_result_spelling() {
        let mob_id = meerkat_mob::MobId::from("round-trip-mob");
        let owner_key = WorkOwnerKey::principal("operator@example.test").expect("owner key");
        let owner_form = serde_json::json!({ "kind": "owner", "owner_key": owner_key });
        let lowered_form = serde_json::json!({ "kind": "lowered_owner", "owner_key": owner_key });

        let from_owner = resolve_goal_target(&mob_id, &owner_form).expect("owner form parses");
        let from_lowered =
            resolve_goal_target(&mob_id, &lowered_form).expect("lowered_owner form parses");
        assert_eq!(from_owner, from_lowered);

        // The serialized stored-target shape round-trips exactly: what a
        // result carries is what `to_attention_target` re-produces.
        assert_eq!(
            to_result_value(&from_lowered.to_attention_target()),
            lowered_form,
        );

        let error = resolve_goal_target(&mob_id, &serde_json::json!({ "kind": "mob" }))
            .expect_err("unknown kinds stay rejected");
        assert_eq!(error.code, -32602);
        assert!(error.message.contains("lowered_owner"), "{}", error.message);
    }

    /// The owner key the identity form of `identity` lowers to.
    fn identity_form_key(mob_id: &meerkat_mob::MobId, identity: &str) -> WorkOwnerKey {
        resolve_goal_target(
            mob_id,
            &serde_json::json!({ "kind": "identity", "identity": identity }),
        )
        .expect("the identity form parses")
        .to_attention_target()
        .owner_key()
        .expect("the identity form lowers to an owner key")
    }

    /// The identity form names a member by its name. The key it lowers to
    /// holds the member id, the one every other writer of a member's key
    /// writes: the name itself where the name is its own member id, and
    /// its encoding where it is not. The mapping is applied once.
    #[test]
    fn resolve_goal_target_identity_form_keys_the_member_id() {
        let mob_id = meerkat_mob::MobId::from("identity-form-mob");

        // A name that is its own member id.
        assert_eq!(
            identity_form_key(&mob_id, "helper").id,
            "mob/identity-form-mob/agent/helper"
        );

        // A name that is not: the key holds the member id.
        let key = identity_form_key(&mob_id, "team:helper");
        assert_eq!(key.kind, meerkat::WorkOwnerKind::Agent);
        assert_eq!(key.id, "mob/identity-form-mob/agent/mk--team_chelper");
        // It is the key the member's own lowering writes (a session form,
        // a member's own commit origin).
        assert_eq!(
            key,
            meerkat_mob::lower_agent_identity_owner_key(
                &mob_id,
                &meerkat_mob::AgentIdentity::from("mk--team_chelper"),
            )
            .expect("the member's own key"),
        );
        // The name is trimmed.
        assert_eq!(identity_form_key(&mob_id, "  team:helper  "), key);
    }

    /// The identity form takes names. A string that begins with the marker
    /// of an encoded member id is refused there as it is in every
    /// top-level member field: encoded as a name it would name no member,
    /// and decoded it would be a second spelling of one.
    #[test]
    fn resolve_goal_target_identity_form_refuses_the_encoded_spelling() {
        let mob_id = meerkat_mob::MobId::from("identity-form-mob");
        for identity in ["mk--team_chelper", "  mk--team_chelper", "mk--helper"] {
            let error = resolve_goal_target(
                &mob_id,
                &serde_json::json!({ "kind": "identity", "identity": identity }),
            )
            .expect_err("the encoded spelling is no name");
            assert_eq!(error.code, -32602, "{identity:?}");
            assert!(error.data.is_none(), "{identity:?}");
            assert_eq!(
                error.message,
                "Invalid params: target.identity may not use the reserved encoded roster-id \
                 namespace",
                "{identity:?}"
            );
        }
    }

    /// A generated runtime alias in the identity form is a name like any
    /// other: it is never reduced to the identity it was generated for.
    #[test]
    fn resolve_goal_target_identity_form_never_reduces_a_generated_alias() {
        let mob_id = meerkat_mob::MobId::from("identity-form-mob");
        assert_eq!(
            identity_form_key(&mob_id, "rt:team:helper:0").id,
            "mob/identity-form-mob/agent/mk--rt_cteam_chelper_c0"
        );
    }

    /// A run that executes under a goal made in the identity form is its
    /// worker's own to the resume gate, which knows a worker by the key
    /// its member id lowers to.
    #[tokio::test]
    async fn the_resume_gate_knows_the_worker_of_an_identity_form_goal() {
        use crate::workgraph_resume_gate::{ResumeCheck, ResumingWorker, WorkGraphResumeGate};
        use meerkat::GoalCreateRequest;

        const MOB: &str = "identity-form-resume";
        let mob_id = meerkat_mob::MobId::from(MOB);
        let service = WorkGraphService::with_scope(
            std::sync::Arc::new(meerkat::MemoryWorkGraphStore::new()),
            meerkat_core::mob_realm_id(MOB)
                .expect("mob realm")
                .as_str()
                .to_string(),
            WorkNamespace::default(),
        );
        let target = resolve_goal_target(
            &mob_id,
            &serde_json::json!({ "kind": "identity", "identity": "team:helper" }),
        )
        .expect("the identity form parses");
        let request: GoalCreateRequest = serde_json::from_value(serde_json::json!({
            "title": "durable work",
            "target": target,
        }))
        .expect("goal request");
        let created = service.create_goal(request).await.expect("create goal");
        let projection = service
            .attention_projection(AttentionProjectionRequest {
                binding_id: created.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("attention projection")
            .projection;

        // The worker as a resume request names it: by its member id.
        let member = meerkat_mob::AgentIdentity::from("mk--team_chelper");
        let session_id = meerkat_core::SessionId::new();
        let run_id = meerkat_core::lifecycle::RunId::new();
        let gate = WorkGraphResumeGate::new(service);
        assert_eq!(
            gate.check_worker(ResumingWorker {
                mob_id: &mob_id,
                agent_identity: &member,
                session_id: &session_id,
                run_id: &run_id,
                attention_projection: Some(&projection),
                attention_projection_unreadable: None,
            })
            .await,
            ResumeCheck::Continue
        );
    }

    #[test]
    fn console_principal_lowering_is_tolerant() {
        assert!(console_trusted_principal(None).is_none());
        assert!(console_trusted_principal(Some("   ")).is_none());
        let key = console_trusted_principal(Some("alice@example.test")).expect("principal key");
        assert_eq!(key.canonical(), "principal:alice@example.test");
    }

    /// Round-2 finding B: SDKs send the attention-list `status` filter as a
    /// bare string, upstream `WorkAttentionStatus` is internally tagged.
    /// Both spellings must parse; unknown strings are a params error.
    #[test]
    fn attention_status_param_accepts_both_wire_spellings() {
        for state in ["active", "paused", "superseded", "stopped"] {
            let mut object = Map::new();
            object.insert("status".to_string(), Value::String(state.to_string()));
            normalize_attention_status_param(&mut object).expect("bare string accepted");
            assert_eq!(object["status"], serde_json::json!({ "state": state }));
            let request: AttentionListRequest =
                parse_request(object).expect("normalized status parses upstream");
            assert!(request.status.is_some(), "{state}");
        }

        let mut object = Map::new();
        object.insert(
            "status".to_string(),
            serde_json::json!({ "state": "paused" }),
        );
        normalize_attention_status_param(&mut object).expect("tagged form passes through");
        let request: AttentionListRequest = parse_request(object).expect("tagged form parses");
        assert!(matches!(
            request.status,
            Some(WorkAttentionStatus::Paused { until: None })
        ));

        let mut object = Map::new();
        object.insert("status".to_string(), Value::String("bogus".to_string()));
        let error =
            normalize_attention_status_param(&mut object).expect_err("unknown string rejected");
        assert_eq!(error.code, -32602);
        assert!(error.message.contains("active"), "{}", error.message);
    }

    /// Adversarial finding F12: a witness that goes stale between fetch and
    /// use (the item moved underneath) must surface as the retryable -32042
    /// conflict, not the generic -32000. Drives the real service so the
    /// upstream `InvalidTransition` spelling the message-guard matches on
    /// stays pinned.
    #[tokio::test]
    async fn stale_attention_witness_maps_to_conflict() {
        use meerkat::{
            AttentionProjectionRequest, GoalAttentionTarget, GoalCreateRequest,
            PolicyEscalateRequest, UpdateWorkItemRequest, WorkCompletionPolicy,
        };

        let service = crate::workgraph_wiring::ephemeral_workgraph_service("stale-realm");
        let goal = service
            .create_goal(GoalCreateRequest {
                realm_id: None,
                namespace: None,
                title: "goes stale".to_string(),
                description: None,
                target: GoalAttentionTarget::Owner {
                    owner_key: WorkOwnerKey::principal("operator@example.test").expect("key"),
                },
                mode: Default::default(),
                completion_policy: Default::default(),
                // meerkat 0.8.22 promoted the item-shaping fields of
                // `CreateWorkItemRequest` onto `GoalCreateRequest`. Eight of
                // the ten already existed on `CreateWorkItemRequest` in
                // 0.8.21, where `create_goal` filled them from
                // `..CreateWorkItemRequest::default()`; the two join policies
                // are new in 0.8.22 and so had no prior value to preserve.
                // The values below therefore reproduce the pre-port item
                // exactly. Both join policies are inert here in any case:
                // this fixture creates no `parent` edges, so no child can
                // fail or cancel into this goal.
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                delegated_authority: Default::default(),
                projection_policy: Default::default(),
            })
            .await
            .expect("create goal");
        let stale_witness = service
            .attention_projection(AttentionProjectionRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("attention projection")
            .projection;
        // Bump the item revision underneath the witness.
        let bumped = service
            .update(UpdateWorkItemRequest {
                id: goal.item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: goal.item.revision,
                title: Some("moved underneath".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .expect("bump item revision");
        let error = service
            .escalate_policy(PolicyEscalateRequest {
                id: goal.item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: bumped.revision,
                authority_projection: stale_witness,
                completion_policy: WorkCompletionPolicy::HostConfirmed,
            })
            .await
            .expect_err("a stale witness must be rejected");
        assert!(
            matches!(&error, WorkGraphError::InvalidTransition(message)
                if message.starts_with(STALE_ATTENTION_WITNESS_PREFIX)),
            "pins the upstream stale-witness spelling: {error}"
        );

        let rpc_error = workgraph_error_to_rpc(error);
        assert_eq!(rpc_error.code, WORKGRAPH_CONFLICT_CODE, "{rpc_error:?}");
        assert_eq!(
            rpc_error.data.as_ref().unwrap()["kind"],
            serde_json::json!("workgraph_conflict")
        );
        assert!(
            rpc_error.data.as_ref().unwrap()["detail"]
                .as_str()
                .unwrap()
                .contains(STALE_ATTENTION_WITNESS_PREFIX),
            "{rpc_error:?}"
        );
    }

    /// What these methods answer for a write whose attention mark could
    /// not be made: the service's own text, and nothing of this door's.
    mod mark_not_made_answer {
        use meerkat::WorkGraphError;

        use super::super::{WORKGRAPH_ERROR_CODE, workgraph_error_to_rpc};

        /// A binding id the row's caller is not shown, and a text a store
        /// could give for it: neither is in the service's answer, and the
        /// door adds neither.
        const A_FOREIGN_BINDING: &str = "attention_of_another_target_of_the_row";
        const A_STORE_TEXT: &str = "raw detail of the row's store";

        /// The service answers a mark that could not be made with no
        /// binding the caller is not shown and one fixed sentence. The
        /// mapping passes that text on as the error's message and as
        /// `data.detail`, under the WorkGraph error's code and kind, and
        /// puts nothing else into either.
        #[test]
        fn a_mark_that_could_not_be_made_is_answered_with_the_services_text_alone() {
            let service_answer = WorkGraphError::AttentionMarkNotMade {
                binding_id: None,
                detail: "one fixed sentence".to_string(),
            };
            let service_text = service_answer.to_string();
            let answered = workgraph_error_to_rpc(service_answer);
            assert_eq!(answered.code, WORKGRAPH_ERROR_CODE);
            assert_eq!(answered.message, service_text);
            let data = answered.data.expect("the error's data");
            assert_eq!(data["kind"], "workgraph_error");
            assert_eq!(data["detail"], service_text.as_str());
            assert_eq!(
                data.as_object().map(serde_json::Map::len),
                Some(2),
                "the data holds the kind and the detail and nothing else: {data}"
            );
            let detail = data["detail"].as_str().expect("the detail is a text");
            for held in [answered.message.as_str(), detail] {
                assert!(
                    !held.contains(A_FOREIGN_BINDING) && !held.contains(A_STORE_TEXT),
                    "the answer holds neither a binding the caller is not shown nor a store's \
                     text: {held}"
                );
            }
        }
    }
}
