//! `workgraph/*` method handlers.

use std::sync::Arc;

use meerkat::{
    AttentionListRequest, GoalStatusRequest, ReadyWorkFilter, WorkGraphError, WorkGraphEventFilter,
    WorkGraphIdParams, WorkGraphPublicErrorClass, WorkGraphSnapshotFilter, WorkItemFilter,
    WorkOrderError, WorkOrderFilter, WorkOrderRefusal, WorkRegisterError, WorkRegisterRefusal,
    WorkWaitStatusRequest,
};
use meerkat_contracts::{
    WireWorkOrderRefusal, WireWorkRegisterRefusal, WorkOrderErrorData, WorkOrderIdParams,
    WorkOrdersResult, WorkRegisterErrorData, WorkRegisterReadParams,
};
use serde_json::value::RawValue;

use super::{RpcResponseExt, parse_params};
use crate::error;
use crate::protocol::{RpcId, RpcResponse, bounded_collection_limit};
use crate::session_runtime::SessionRuntime;

fn map_workgraph_error(id: Option<RpcId>, error: WorkGraphError) -> RpcResponse {
    let message = error.to_string();
    match meerkat::WorkGraphMachine::public_error_class(&error) {
        Ok(public_class) => map_workgraph_public_error_class(id, public_class, message),
        Err(classification_error) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!(
                "generated WorkGraph error classification failed: {classification_error}; original error: {message}"
            ),
        ),
    }
}

fn map_workgraph_public_error_class(
    id: Option<RpcId>,
    public_class: WorkGraphPublicErrorClass,
    message: String,
) -> RpcResponse {
    match public_class {
        WorkGraphPublicErrorClass::NotFound
        | WorkGraphPublicErrorClass::Conflict
        | WorkGraphPublicErrorClass::InvalidTransition
        | WorkGraphPublicErrorClass::InvalidArguments => {
            RpcResponse::error(id, error::INVALID_PARAMS, message)
        }
        WorkGraphPublicErrorClass::CapabilityUnavailable => RpcResponse::error(
            id,
            meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
            message,
        ),
        WorkGraphPublicErrorClass::StoreError => {
            RpcResponse::error(id, error::INTERNAL_ERROR, message)
        }
    }
}

/// Resolve the realm-scoped WorkGraph service or surface the typed
/// no-realm-identity fault (never an invented "default" scope).
#[allow(clippy::result_large_err)]
fn workgraph_service_or_error(
    id: &Option<RpcId>,
    runtime: &SessionRuntime,
) -> Result<meerkat::WorkGraphService, RpcResponse> {
    runtime
        .workgraph_service()
        .map_err(|err| RpcResponse::from_error(id.clone(), err))
}

/// `workgraph/get`: the item with its targets beside its released members,
/// both from one store read, as the list, ready and snapshot methods
/// answer an item.
pub async fn handle_get(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: WorkGraphIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service
        .get_view(params.realm_id, params.namespace, params.id)
        .await
    {
        Ok(item) => RpcResponse::success(id, item),
        Err(error) => map_workgraph_error(id, error),
    }
}

pub async fn handle_goal_status(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let request: GoalStatusRequest = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.goal_attention_status(request).await {
        Ok(result) => RpcResponse::success(id, result),
        Err(error) => map_workgraph_error(id, error),
    }
}

pub async fn handle_attention_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let request: AttentionListRequest = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => AttentionListRequest::default(),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list_attention(request).await {
        Ok(result) => RpcResponse::success(id, result),
        Err(error) => map_workgraph_error(id, error),
    }
}

pub async fn handle_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let mut filter: WorkItemFilter = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => WorkItemFilter::default(),
    };
    filter.limit = match bounded_collection_limit(filter.limit) {
        Ok(limit) => Some(limit),
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.list_page_views(filter).await {
        Ok(page) => work_items_response(id, &page),
        Err(error) => map_workgraph_error(id, error),
    }
}

/// Serialize a typed work-item page into the contracts `WorkItemsResult`
/// wire payload, failing closed on serialization (K17). Each item is
/// answered with its targets beside its released members.
fn work_items_response(
    id: Option<RpcId>,
    page: &meerkat::WorkGraphItemViewsResponse,
) -> RpcResponse {
    #[derive(serde::Serialize)]
    struct WorkItemsResultRef<'a> {
        items: &'a [meerkat::WorkItemView],
        #[serde(skip_serializing_if = "Option::is_none")]
        total_items: Option<usize>,
        #[serde(skip_serializing_if = "Option::is_none")]
        truncated: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        next_cursor: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        anchor_event_seq: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        changed_since_anchor: Option<bool>,
    }

    RpcResponse::success(
        id,
        WorkItemsResultRef {
            items: &page.items,
            total_items: page.total_items,
            truncated: page.truncated,
            next_cursor: page.next_cursor.as_deref(),
            anchor_event_seq: page.anchor_event_seq,
            changed_since_anchor: page.changed_since_anchor,
        },
    )
}

pub async fn handle_ready(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let mut filter: ReadyWorkFilter = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => ReadyWorkFilter::default(),
    };
    filter.limit = match bounded_collection_limit(filter.limit) {
        Ok(limit) => Some(limit),
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.ready_page_views(filter).await {
        Ok(page) => work_items_response(id, &page),
        Err(error) => map_workgraph_error(id, error),
    }
}

pub async fn handle_snapshot(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let mut filter: WorkGraphSnapshotFilter = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => WorkGraphSnapshotFilter::default(),
    };
    filter.limit = match bounded_collection_limit(filter.limit) {
        Ok(limit) => Some(limit),
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.snapshot_views(filter).await {
        Ok(snapshot) => RpcResponse::success(id, snapshot),
        Err(error) => map_workgraph_error(id, error),
    }
}

pub async fn handle_events(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let mut filter: WorkGraphEventFilter = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => WorkGraphEventFilter::default(),
    };
    filter.limit = match bounded_collection_limit(filter.limit) {
        Ok(limit) => Some(limit),
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    // The feed page is the event page answer with what the store recorded
    // beside each event (who wrote it, the labels before it); this method
    // asks for no feed filter.
    match service
        .events_page_in_feed(filter, &meerkat::WorkGraphFeedFilter::default())
        .await
    {
        Ok(page) => RpcResponse::success(id, page),
        Err(error) => map_workgraph_error(id, error),
    }
}

/// `workgraph/waits`: how the waits of the realm and their wakes stand, the
/// rows the tool `workgraph_wait_status` shows. The caller is the realm's
/// own client, so `waiter` is a filter it may name or leave out; a wait
/// asked for by an id under another waiter is refused as a wait that does
/// not exist.
pub async fn handle_waits(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let request: WorkWaitStatusRequest = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(request) => request,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => WorkWaitStatusRequest::default(),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    match service.wait_status(request).await {
        Ok(page) => RpcResponse::success(id, page),
        Err(error) => map_workgraph_error(id, error),
    }
}

// ---------------------------------------------------------------------------
// Work orders: `workgraph/orders/get` and `workgraph/orders/list`.
//
// READS ONLY, made for the party the HOST bound on the WorkGraph service.
// An order read answers a party about its own orders and nobody else, so
// the service needs a bound party (`WorkGraphService::bound_to`), and no
// request field can name one. This handler binds none and invents none: it
// calls `get_order` / `orders_page` on the service the runtime hands it, and
// answers what the service answers. That holds for the one read that is
// wider than a party's, too: an operator the host marked on its binding
// (`WorkGraphService::as_order_operator`) reads one order by its id through
// `get_order`, so it reaches this RPC through the same call and the same
// binding, and nothing here widens it.
//
// This server builds its WorkGraph service bound to no party
// (`SessionRuntime::workgraph_service`: a realm and a namespace, nothing
// else). Register bindings are separate from this service. Both order reads answer
// the typed refusal `actor_required` and read nothing. They are served
// where a host serves these methods over a service it bound to a party (a
// gateway's own authenticated door, a mob host for its members).
//
// No order input (offer, accept, decline, withdraw, close, sever) is an RPC
// method: those go through the agent tools and a host's own authenticated
// door.
// ---------------------------------------------------------------------------

/// The response to a refused work order call: JSON-RPC invalid params, the
/// refusal's own sentence as the message, and the refusal as `data`
/// ([`WorkOrderErrorData`]), whose `work_order_refusal.code` is the stable
/// error code string.
///
/// A refusal no caller may see (a host that is not set up) has no wire form:
/// it is answered as this server's fault, with no code, no data and no word
/// of the reason.
fn work_order_refusal_response(id: Option<RpcId>, refusal: WorkOrderRefusal) -> RpcResponse {
    let message = refusal.to_string();
    let Ok(work_order_refusal) = WireWorkOrderRefusal::try_from(refusal) else {
        return RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            "the work order service could not answer this call",
        );
    };
    match serde_json::to_value(WorkOrderErrorData::new(work_order_refusal)) {
        Ok(data) => RpcResponse::error_with_data(id, error::INVALID_PARAMS, message, data),
        Err(serialize_error) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!("failed to serialize work order error data: {serialize_error}"),
        ),
    }
}

/// The response to a failed work order call. A refusal is typed (see
/// [`work_order_refusal_response`]); a WorkGraph error keeps the mapping of
/// every other `workgraph/*` method; anything else is the server's fault.
fn map_work_order_error(id: Option<RpcId>, error: WorkOrderError) -> RpcResponse {
    match error {
        WorkOrderError::Refused(refusal) => work_order_refusal_response(id, refusal),
        WorkOrderError::Graph(error) => map_workgraph_error(id, error),
        // A stored input digest this build cannot read, and whatever a
        // later release adds.
        other => RpcResponse::error(id, error::INTERNAL_ERROR, other.to_string()),
    }
}

/// `workgraph/orders/get`: what the bound party reads of one of its orders.
///
/// The read is made for the party the host bound on the service (see the
/// section comment); a service bound to none refuses `actor_required`. An
/// order the party is no party of answers exactly as one that does not
/// exist (`order_not_found`), unless the host marked the party as an
/// operator of work orders: the service then reads it any one order by its
/// id.
pub async fn handle_order_get(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let params: WorkOrderIdParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    order_get_response(id, &service, &params.order_id).await
}

/// The answer of `workgraph/orders/get` from `service`: the read the
/// service makes for the party bound on it, or its refusal. The handler has
/// no other way to an order.
async fn order_get_response(
    id: Option<RpcId>,
    service: &meerkat::WorkGraphService,
    order_id: &meerkat::WorkOrderId,
) -> RpcResponse {
    match service.get_order(order_id).await {
        Ok(order) => RpcResponse::success(id, order),
        Err(error) => map_work_order_error(id, error),
    }
}

/// `workgraph/orders/list`: one page of the bound party's orders that the
/// filter selects, newest first, each as that party may have it.
///
/// The read is made for the party the host bound on the service (see the
/// section comment); a service bound to none refuses `actor_required`.
/// `limit` defaults to and is capped at the RPC collection bounds, like
/// every other list.
pub async fn handle_order_list(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    let mut filter: WorkOrderFilter = match params {
        Some(raw) => match serde_json::from_str(raw.get()) {
            Ok(filter) => filter,
            Err(error) => {
                return RpcResponse::error(
                    id,
                    error::INVALID_PARAMS,
                    format!("invalid params: {error}"),
                );
            }
        },
        None => WorkOrderFilter::default(),
    };
    filter.limit = match bounded_collection_limit(filter.limit) {
        Ok(limit) => Some(limit),
        Err(message) => return RpcResponse::error(id, error::INVALID_PARAMS, message),
    };
    let service = match workgraph_service_or_error(&id, &runtime) {
        Ok(service) => service,
        Err(response) => return response,
    };
    order_list_response(id, &service, filter).await
}

/// The answer of `workgraph/orders/list` from `service`: the page the
/// service makes for the party bound on it, in the named envelope, or its
/// refusal.
async fn order_list_response(
    id: Option<RpcId>,
    service: &meerkat::WorkGraphService,
    filter: WorkOrderFilter,
) -> RpcResponse {
    match service.orders_page(filter).await {
        Ok((orders, next_cursor)) => {
            RpcResponse::success(id, WorkOrdersResult::new(orders, next_cursor))
        }
        Err(error) => map_work_order_error(id, error),
    }
}

// ---------------------------------------------------------------------------
// The responsibility register: history, citation and participant input.
//
// Both reads are for the party the HOST bound on the register service. A
// readback answers a party that takes part in a responsibility and nobody
// else, so the service needs a bound party
// (`WorkRegisterService::bound_to`), and no request field can name one.
// A connection's resolver supplies that service on every call. Without
// a resolver, only reads may use the runtime's single-party binding.
//
// A host can keep a bound service across calls, so the binding must not
// outlive the seat it was made for: the handler reads through the
// service's in-seat forms, which judge a bound member's seat against the
// seat the host answers NOW, at each call and before any record is read.
// A member the host moved or seats nowhere reads exactly as a party with
// no part (`responsibility_not_found`); a host that cannot read its roster
// answers `authority_not_known`, which says nothing of any responsibility.
//
// A server whose host bound no register service has no register store and
// no party: it answers the refusal the service itself gives an unbound
// caller, `actor_required`, and reads nothing. No stock host binds one.
//
// Citation additionally needs a source owner and a host principal.
// Grant declarations and successions stay with the host.
// ---------------------------------------------------------------------------

/// The response to a refused register call: JSON-RPC invalid params, the
/// refusal's own sentence as the message, and the refusal as `data`
/// ([`WorkRegisterErrorData`]), whose `work_register_refusal.code` is the
/// stable error code string.
///
/// A refusal the wire mirror does not name yet is answered as this
/// server's fault, with no code and no data.
fn work_register_refusal_response(id: Option<RpcId>, refusal: WorkRegisterRefusal) -> RpcResponse {
    let message = refusal.to_string();
    let Ok(refusal) = WireWorkRegisterRefusal::try_from(refusal) else {
        return RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            "the register service could not answer this call",
        );
    };
    match serde_json::to_value(WorkRegisterErrorData::new(refusal)) {
        Ok(data) => RpcResponse::error_with_data(id, error::INVALID_PARAMS, message, data),
        Err(serialize_error) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!("failed to serialize register error data: {serialize_error}"),
        ),
    }
}

/// The response to a failed register call. A refusal is typed (see
/// [`work_register_refusal_response`]); a WorkGraph error keeps the mapping
/// of every other `workgraph/*` method; anything else is the server's
/// fault.
fn map_work_register_error(id: Option<RpcId>, error: WorkRegisterError) -> RpcResponse {
    match error {
        WorkRegisterError::Refused(refusal) => work_register_refusal_response(id, refusal),
        WorkRegisterError::Graph(error) => map_workgraph_error(id, error),
        // Whatever a later release adds.
        other => RpcResponse::error(id, error::INTERNAL_ERROR, other.to_string()),
    }
}

/// Only the connection's participant binding reaches this handler.
/// The service checks the party, version and key and fences the commit.
#[cfg(feature = "workgraph")]
pub(crate) async fn handle_register_input(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    service: Option<meerkat::WorkRegisterService>,
) -> RpcResponse {
    let Some(service) = service else {
        return work_register_refusal_response(id, WorkRegisterRefusal::ActorRequired);
    };
    let params: meerkat_contracts::WorkRegisterInputParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    match service.input(params.into()).await {
        Ok(outcome) => RpcResponse::success(id, outcome),
        Err(error) => map_work_register_error(id, error),
    }
}

/// `workgraph/register/read`: what the bound party reads of one
/// responsibility, named by its id or by the work item it stands for.
///
/// The read is made for the party the host bound on the register service
/// (see the section comment); a server with none refuses `actor_required`.
/// A responsibility the party takes no part in answers exactly as one that
/// does not exist (`responsibility_not_found`), and so does every read of a
/// server bound for a seat its member no longer sits in. While the host
/// cannot read its roster the read answers `authority_not_known`.
pub async fn handle_register_read(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    register_read_for(id, params, runtime.work_register_service()).await
}

pub(crate) async fn register_read_for(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    service: Option<meerkat::WorkRegisterService>,
) -> RpcResponse {
    let params: WorkRegisterReadParams = match parse_params(params) {
        Ok(params) => params,
        Err(response) => return response.with_id(id),
    };
    register_read_response(id, service.as_ref(), params).await
}

/// The answer of `workgraph/register/read` from the register service the
/// host bound, or the refusal of a server whose host bound none. The
/// handler has no other way to a responsibility.
async fn register_read_response(
    id: Option<RpcId>,
    service: Option<&meerkat::WorkRegisterService>,
    params: WorkRegisterReadParams,
) -> RpcResponse {
    let (by_id, for_work) = (params.responsibility_id, params.work_id);
    if by_id.is_some() == for_work.is_some() {
        return RpcResponse::error(
            id,
            error::INVALID_PARAMS,
            "invalid params: pass exactly one of `responsibility_id` and `work_id`",
        );
    }
    let Some(service) = service else {
        return work_register_refusal_response(id, WorkRegisterRefusal::ActorRequired);
    };
    let readback = match (by_id, for_work) {
        (Some(responsibility), _) => service.readback_in_seat(&responsibility).await,
        (None, Some(work)) => service.readback_for_work_in_seat(&work).await,
        // Excluded above: exactly one of the two is given.
        (None, None) => Err(WorkRegisterRefusal::ResponsibilityNotFound.into()),
    };
    // The tool's own encoding of the readback, so the result is the same
    // document in the same bytes.
    match readback.map(|readback| serde_json::to_value(&readback)) {
        Ok(Ok(document)) => RpcResponse::success(id, document),
        Ok(Err(serialize_error)) => RpcResponse::error(
            id,
            error::INTERNAL_ERROR,
            format!("failed to serialize the register readback: {serialize_error}"),
        ),
        Err(error) => map_work_register_error(id, error),
    }
}

/// Read exact words from a host-authorized session. Missing authority,
/// an unavailable source, a stale citation and an unrelated decision
/// disclose neither the source nor which component failed the check.
#[cfg(feature = "workgraph")]
pub async fn handle_register_cite(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    runtime: Arc<SessionRuntime>,
) -> RpcResponse {
    register_cite_for(id, params, runtime.work_register_service()).await
}

#[cfg(feature = "workgraph")]
pub(crate) async fn register_cite_for(
    id: Option<RpcId>,
    params: Option<&RawValue>,
    service: Option<meerkat::WorkRegisterService>,
) -> RpcResponse {
    use meerkat::WorkInstructionCitationError as CitationError;
    use meerkat_contracts::{WorkRegisterCitation, WorkRegisterCiteParams};

    let request: WorkRegisterCiteParams = match parse_params(params) {
        Ok(request) => request,
        Err(response) => return response.with_id(id),
    };
    let Some(service) = service else {
        return work_register_refusal_response(id, WorkRegisterRefusal::ActorRequired);
    };
    let slot = meerkat_core::InstructionSlot {
        namespace: request.namespace.clone(),
        key: request.key.clone(),
    };
    let citation = match service
        .cite_current_operator_instruction(&slot, &request.responsibility_id, &request.proposal_id)
        .await
    {
        Ok(citation) => WorkRegisterCitation::checked(&request, &citation),
        Err(
            CitationError::HostPrincipalRequired
            | CitationError::Register(WorkRegisterError::Refused(WorkRegisterRefusal::ActorRequired)),
        ) => {
            return work_register_refusal_response(id, WorkRegisterRefusal::ActorRequired);
        }
        Err(CitationError::Register(WorkRegisterError::Graph(_))) => {
            return RpcResponse::error(
                id,
                error::INTERNAL_ERROR,
                "the register could not verify the citation",
            );
        }
        Err(_) => None,
    };
    match citation {
        Some(document) => RpcResponse::success(id, document),
        None => work_register_refusal_response(id, WorkRegisterRefusal::ResponsibilityNotFound),
    }
}

#[cfg(test)]
mod register_read_rows;

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::{
        handle_events, handle_get, handle_goal_status, handle_list, handle_order_get,
        handle_order_list, handle_snapshot, map_work_order_error, order_get_response,
        order_list_response, work_items_response, work_order_refusal_response,
    };
    use crate::error;
    use crate::protocol::{RpcId, RpcResponse};
    use crate::session_runtime::SessionRuntime;

    fn result_json(response: &RpcResponse) -> Value {
        let raw = response.result.as_ref().expect("result");
        serde_json::from_str(raw.get()).expect("result json")
    }

    fn raw_params(params: Value) -> Box<serde_json::value::RawValue> {
        serde_json::value::to_raw_value(&params).expect("raw params")
    }

    /// A WorkGraph write whose attention mark could not be made is answered
    /// with the service's own text and nothing of this door's: the internal
    /// error number, the error's sentence as the message, no data.
    #[test]
    fn a_mark_that_could_not_be_made_is_answered_with_the_services_text_alone() {
        let service_answer = meerkat::WorkGraphError::AttentionMarkNotMade {
            binding_id: None,
            detail: "one fixed sentence".to_string(),
        };
        let service_text = service_answer.to_string();
        let response = super::map_workgraph_error(Some(RpcId::Num(1)), service_answer);
        let answered = response.error.as_ref().expect("an error answer");
        assert_eq!(answered.code, crate::error::INTERNAL_ERROR);
        assert_eq!(answered.message, service_text);
        assert!(answered.data.is_none(), "{:?}", answered.data);
    }

    /// An RPC runtime of realm `realm-a` over an in-memory WorkGraph store.
    fn workgraph_runtime(temp: &tempfile::TempDir) -> Arc<SessionRuntime> {
        let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let runtime = SessionRuntime::new(
            meerkat::AgentFactory::new(temp.path().join("sessions")),
            meerkat_core::Config::default(),
            10,
            meerkat::PersistenceBundle::new_with_subsystem_stores(
                store,
                Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
                Arc::new(meerkat::MemoryScheduleStore::new()),
                Arc::new(meerkat::MemoryWorkGraphStore::new()),
            )
            .expect("persistence"),
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime");
        runtime.set_realm_context(
            Some(meerkat_core::connection::RealmId::parse("realm-a").expect("realm id")),
            None,
            None,
        );
        Arc::new(runtime)
    }

    /// `workgraph/list` and `workgraph/ready` answer through
    /// `work_items_response`: the rows, then the page's `total_items` and
    /// `truncated`, each left out when the page carries none.
    #[tokio::test]
    async fn work_items_response_carries_the_page_fields() {
        let service =
            meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new()));
        for title in ["first", "second"] {
            service
                .create(meerkat::CreateWorkItemRequest {
                    title: title.to_string(),
                    ..Default::default()
                })
                .await
                .expect("create");
        }
        let page = service
            .list_page_views(meerkat::WorkItemFilter {
                limit: Some(1),
                ..Default::default()
            })
            .await
            .expect("list page");

        let result = result_json(&work_items_response(Some(RpcId::Num(1)), &page));
        assert_eq!(
            result["items"].as_array().map(Vec::len),
            Some(1),
            "{result}"
        );
        assert_eq!(result["total_items"], json!(2), "{result}");
        assert_eq!(result["truncated"], json!(true), "{result}");
        assert_eq!(result["next_cursor"], json!(page.next_cursor), "{result}");
        assert_eq!(result["changed_since_anchor"], json!(false), "{result}");
        assert_eq!(
            result["anchor_event_seq"],
            json!(page.anchor_event_seq),
            "{result}"
        );

        let bare = meerkat::WorkGraphItemViewsResponse::new(
            meerkat::WorkGraphItemsResponse {
                items: page.items.into_iter().map(|view| view.item).collect(),
                total_items: None,
                truncated: None,
                next_cursor: None,
                anchor_event_seq: None,
                changed_since_anchor: None,
            },
            Vec::new(),
        );
        let result = result_json(&work_items_response(Some(RpcId::Num(2)), &bare));
        let keys = result.as_object().expect("result object");
        assert!(keys.contains_key("items"), "{result}");
        for absent in [
            "total_items",
            "truncated",
            "next_cursor",
            "anchor_event_seq",
            "changed_since_anchor",
        ] {
            assert!(!keys.contains_key(absent), "{absent}: {result}");
        }
    }

    /// `workgraph/goal/status` answers the service's goal status whole: the
    /// item, the binding, what the attention weighing ledger holds for the
    /// binding and the machine's answer to the host's switch, each a typed
    /// member of the answer. This runtime's store has no weighing ledger
    /// and its host has not opted in, and the answer says both; neither
    /// member is left out. A binding the caller cannot read is refused as
    /// before and carries nothing of the ledger.
    #[tokio::test]
    async fn goal_status_answers_the_attention_weighing_ledger_read() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        let service = runtime.workgraph_service().expect("realm-scoped WorkGraph");
        let request: meerkat::GoalCreateRequest = serde_json::from_value(json!({
            "title": "keep the release notes current",
            "target": { "kind": "session", "session_id": meerkat_core::SessionId::new() },
        }))
        .expect("goal request");
        let goal = service.create_goal(request).await.expect("create goal");
        let binding_id = goal.attention.binding_id.to_string();

        let params = raw_params(json!({ "binding_id": binding_id }));
        let response = handle_goal_status(
            Some(RpcId::Num(1)),
            Some(params.as_ref()),
            Arc::clone(&runtime),
        )
        .await;
        let result = result_json(&response);
        assert_eq!(result["item"]["id"], json!(goal.item.id), "{result}");
        assert_eq!(
            result["attention"]["binding_id"],
            json!(binding_id),
            "{result}"
        );
        assert_eq!(
            result["attention_weighing"],
            json!({ "ledger": "no_ledger" }),
            "{result}"
        );
        // This host has not opted in to starting attention turns, and the
        // answer says so as a member of its own.
        assert_eq!(
            result["attention_turn_starts"],
            json!("opted_out"),
            "{result}"
        );
        // With no ledger there is no head whose continuity could be read.
        assert_eq!(
            result["attention_continuity"],
            json!({ "continuity": "no_head" }),
            "{result}"
        );
        // And this host reports no start-time pass: that is said too, not
        // left out and not called a pass that did not run.
        assert_eq!(
            result["attention_start_pass"],
            json!({ "pass": "unanswered" }),
            "{result}"
        );

        // The surface adds nothing and drops nothing: its answer is the
        // service's.
        let status = service
            .goal_attention_status(meerkat::GoalStatusRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("goal status");
        assert_eq!(
            status.attention_weighing,
            Some(meerkat::AttentionWeighingView::NoLedger)
        );
        assert_eq!(
            result,
            serde_json::to_value(&status).expect("the service's answer")
        );

        // An unknown binding: the read's own refusal, with no result.
        let params = raw_params(json!({ "binding_id": "attn_unknown" }));
        let refused = handle_goal_status(Some(RpcId::Num(2)), Some(params.as_ref()), runtime).await;
        assert!(refused.result.is_none(), "an unknown binding has no answer");
        let error = refused.error.as_ref().expect("the refusal");
        assert_eq!(error.code, crate::error::INVALID_PARAMS);
    }

    /// `workgraph/events` answers each event with what its store recorded
    /// beside it: `actor` for an event a caller bound by the host wrote, and
    /// `previous_labels` for an update that changed the item's labels. An
    /// event written with no caller has neither key. The page's own members
    /// are those of the released answer.
    #[tokio::test]
    async fn workgraph_events_answers_who_wrote_an_event() {
        let temp = tempfile::tempdir().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        let service = runtime.workgraph_service().expect("workgraph service");
        let writer = meerkat::WorkOwnerKey::session("019e63c2-0000-7000-8000-0000000000a1")
            .expect("session key");
        let bound = service
            .for_caller(writer.clone())
            .await
            .expect("a service value bound to the writer");
        let created = bound
            .create(meerkat::CreateWorkItemRequest {
                title: "written by a bound caller".to_string(),
                labels: std::collections::BTreeSet::from(["x".to_string()]),
                ..Default::default()
            })
            .await
            .expect("create");
        let relabel: meerkat::UpdateWorkItemRequest = serde_json::from_value(json!({
            "id": created.id,
            "expected_revision": created.revision,
            "labels": ["y"],
        }))
        .expect("update request");
        bound.update(relabel).await.expect("relabel");
        service
            .create(meerkat::CreateWorkItemRequest {
                title: "written by the host".to_string(),
                ..Default::default()
            })
            .await
            .expect("the host's create");

        let result = result_json(&handle_events(Some(RpcId::Num(1)), None, runtime).await);
        let events = result["events"].as_array().expect("events");
        assert_eq!(events.len(), 3, "{result}");
        assert_eq!(events[0]["actor"], json!(writer), "{result}");
        assert!(events[0].get("previous_labels").is_none(), "{result}");
        assert_eq!(events[1]["actor"], json!(writer), "{result}");
        assert_eq!(events[1]["previous_labels"], json!(["x"]), "{result}");
        assert!(events[2].get("actor").is_none(), "{result}");
        assert!(events[2].get("previous_labels").is_none(), "{result}");
        assert_eq!(result["truncated"], json!(false), "{result}");
        let page_keys: Vec<&str> = result
            .as_object()
            .expect("result object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            page_keys,
            ["event_high_water_mark", "events", "truncated"],
            "{result}"
        );
    }

    /// `workgraph/events` gives its reader none of the events of an item
    /// the reader is not given. The method reads with the runtime's own
    /// service value, which the host put in no audience. Nothing of a
    /// confidential item is in any member of the answer, the page's cut and
    /// its mark are of what the reader is given, and the answer is byte for
    /// byte the same when the confidential item has one event and when it
    /// has ten.
    ///
    /// The residual, stated as its own assertion at the end: an event's
    /// sequence is its place in the one ledger of the store, so the
    /// sequences of two events the reader is given are apart by the places
    /// it was not given.
    #[tokio::test]
    async fn workgraph_events_gives_a_reader_outside_an_audience_none_of_its_events() {
        const MORE_CONFIDENTIAL_EVENTS: usize = 9;
        const CONFIDENTIAL_TITLE: &str = "the acquisition's price";

        let temp = tempfile::tempdir().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
        // The host's own value over the same store: it writes the items.
        let host = runtime
            .workgraph_service()
            .expect("workgraph service")
            .with_audience_grant(
                meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]),
            );
        // The host opts its store into named audiences before it writes one.
        meerkat::WorkGraphStore::opt_into_named_audiences(host.store().as_ref())
            .await
            .expect("the host's opt-in");
        let retitled = |item: meerkat::WorkItem, title: String| {
            let host = host.clone();
            async move {
                let request: meerkat::UpdateWorkItemRequest = serde_json::from_value(json!({
                    "id": item.id,
                    "expected_revision": item.revision,
                    "title": title,
                }))
                .expect("update request");
                host.update(request).await.expect("the write")
            }
        };
        let read = |params: Value| {
            let runtime = Arc::clone(&runtime);
            async move {
                let params = raw_params(params);
                result_json(
                    &handle_events(Some(RpcId::Num(1)), Some(params.as_ref()), runtime).await,
                )
            }
        };
        let seqs = |page: &Value| -> Vec<i64> {
            page["events"]
                .as_array()
                .expect("events")
                .iter()
                .map(|event| event["seq"].as_i64().expect("a sequence"))
                .collect()
        };

        let public = host
            .create(meerkat::CreateWorkItemRequest {
                title: "the quarter's plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("the public item");
        let mut confidential = host
            .create_with_audience(
                meerkat::CreateWorkItemRequest {
                    title: CONFIDENTIAL_TITLE.to_string(),
                    labels: std::collections::BTreeSet::from(["price-sensitive".to_string()]),
                    ..Default::default()
                },
                finance,
            )
            .await
            .expect("the confidential item");

        // One confidential event, then ten: the same answer, byte for byte.
        let with_one = read(json!({})).await;
        for n in 0..MORE_CONFIDENTIAL_EVENTS {
            confidential =
                retitled(confidential, format!("{CONFIDENTIAL_TITLE}, revision {n}")).await;
        }
        let with_ten = read(json!({})).await;
        assert_eq!(with_one.to_string(), with_ten.to_string());

        // None of the item's events, and nothing of the item in any member.
        let own = seqs(&with_ten);
        assert_eq!(own.len(), 1, "{with_ten}");
        assert_eq!(
            with_ten["events"][0]["item_id"],
            json!(public.id),
            "{with_ten}"
        );
        let answer = with_ten.to_string();
        for told in [
            confidential.id.as_str(),
            CONFIDENTIAL_TITLE,
            "price-sensitive",
            "finance",
        ] {
            assert!(
                !answer.contains(told),
                "the answer holds {told:?}: {answer}"
            );
        }
        // Count, cut and mark are of what the reader is given.
        assert_eq!(with_ten["truncated"], json!(false), "{with_ten}");
        assert!(with_ten.get("next_after_seq").is_none(), "{with_ten}");
        assert_eq!(
            with_ten["event_high_water_mark"],
            json!(own[0]),
            "{with_ten}"
        );

        // The reader's next event: its page is cut and continued over its
        // own events alone.
        retitled(public, "the quarter's plan, revised".to_string()).await;
        let first = read(json!({ "limit": 1 })).await;
        assert_eq!(seqs(&first), vec![own[0]], "{first}");
        assert_eq!(first["truncated"], json!(true), "{first}");
        assert_eq!(first["next_after_seq"], json!(own[0]), "{first}");
        let second = read(json!({ "after_seq": own[0], "limit": 1 })).await;
        let later = seqs(&second);
        assert_eq!(later.len(), 1, "{second}");
        assert_eq!(second["truncated"], json!(false), "{second}");
        assert_eq!(second["event_high_water_mark"], json!(later[0]), "{second}");
        assert!(
            !second.to_string().contains(confidential.id.as_str()),
            "{second}"
        );

        // THE RESIDUAL. The reader's two events are apart by the places of
        // the events it was not given: one confidential create and the
        // writes after it. This is what a sequence still tells; a feed that
        // gives a reader no place in the ledger turns exactly this
        // assertion.
        let withheld = i64::try_from(1 + MORE_CONFIDENTIAL_EVENTS).expect("a count");
        assert_eq!(later[0] - own[0] - 1, withheld);
    }

    /// `workgraph/list` and `workgraph/snapshot` continue a walk from the
    /// `next_cursor` the previous page returned.
    #[tokio::test]
    async fn workgraph_rpc_list_and_snapshot_cursor_round_trip() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        let service = runtime.workgraph_service().expect("realm-scoped WorkGraph");
        let mut created = Vec::new();
        for title in ["first", "second", "third"] {
            let item = service
                .create(meerkat::CreateWorkItemRequest {
                    title: title.to_string(),
                    ..Default::default()
                })
                .await
                .expect("create");
            created.push(item.id.to_string());
        }
        created.sort();

        for method in ["workgraph/list", "workgraph/snapshot"] {
            let call = |params: Value| {
                let runtime = Arc::clone(&runtime);
                async move {
                    let params = raw_params(params);
                    let response = if method == "workgraph/list" {
                        handle_list(Some(RpcId::Num(1)), Some(params.as_ref()), runtime).await
                    } else {
                        handle_snapshot(Some(RpcId::Num(1)), Some(params.as_ref()), runtime).await
                    };
                    result_json(&response)
                }
            };
            let first = call(json!({ "limit": 2 })).await;
            assert_eq!(first["truncated"], json!(true), "{method}: {first}");
            let cursor = first["next_cursor"]
                .as_str()
                .expect("a truncated page names its next cursor")
                .to_string();
            let second = call(json!({ "limit": 2, "cursor": cursor })).await;
            assert_eq!(second["truncated"], json!(false), "{method}: {second}");
            assert!(second.get("next_cursor").is_none(), "{method}: {second}");
            let mut walked = first["items"]
                .as_array()
                .expect("items")
                .iter()
                .chain(second["items"].as_array().expect("items"))
                .map(|item| item["id"].as_str().expect("id").to_string())
                .collect::<Vec<_>>();
            walked.sort();
            assert_eq!(walked, created, "{method}");
        }
    }

    /// `workgraph/get` answers an item as `workgraph/list` answers it: the
    /// released members with the item's targets beside them. An item with a
    /// finish-by target is answered with `finish_by`; an item without one
    /// is answered as its released members and nothing else.
    #[tokio::test]
    async fn workgraph_get_answers_an_item_with_its_target() {
        let temp = tempfile::tempdir().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        let service = runtime.workgraph_service().expect("workgraph service");
        let finish_by = "2030-01-02T03:04:05Z";
        let create: meerkat::CreateWorkItemWithTargets = serde_json::from_value(json!({
            "title": "has a target",
            "finish_by": finish_by,
        }))
        .expect("a create with a target");
        let targeted = service
            .create_with_targets(create.request, create.targets)
            .await
            .expect("create with a target");
        let plain = service
            .create(meerkat::CreateWorkItemRequest {
                title: "has none".to_string(),
                ..Default::default()
            })
            .await
            .expect("create");

        // The handler's raw result text for one item.
        let get = |id: &meerkat::WorkItemId| {
            let runtime = Arc::clone(&runtime);
            let params = raw_params(json!({ "id": id }));
            async move {
                let response =
                    handle_get(Some(RpcId::Num(1)), Some(params.as_ref()), runtime).await;
                response.result.as_ref().expect("result").get().to_string()
            }
        };

        let raw = get(&targeted.item.id).await;
        let answer: Value = serde_json::from_str(&raw).expect("result json");
        assert_eq!(answer["finish_by"], json!(finish_by), "{raw}");
        assert_eq!(answer["id"], json!(targeted.item.id), "{raw}");
        assert_eq!(answer["revision"], json!(targeted.item.revision), "{raw}");
        let params = raw_params(json!({}));
        let listed = result_json(
            &handle_list(
                Some(RpcId::Num(2)),
                Some(params.as_ref()),
                Arc::clone(&runtime),
            )
            .await,
        );
        let listed = listed["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item["id"] == answer["id"])
            .expect("the list answers the item");
        assert_eq!(
            &answer, listed,
            "the get and the list answer one object: {raw}"
        );

        let raw = get(&plain.id).await;
        let answer: Value = serde_json::from_str(&raw).expect("result json");
        assert!(answer.get("finish_by").is_none(), "{raw}");
        assert_eq!(
            answer,
            serde_json::to_value(&plain).expect("the released item"),
            "an item with no target is answered as its released members: {raw}"
        );
    }

    fn error_parts(response: &RpcResponse) -> (i32, Option<Value>) {
        assert!(response.result.is_none(), "an error carries no result");
        let error = response.error.as_ref().expect("error");
        (error.code, error.data.clone())
    }

    async fn order_get(runtime: &Arc<SessionRuntime>, params: Option<Value>) -> RpcResponse {
        let params = params.map(raw_params);
        handle_order_get(Some(RpcId::Num(1)), params.as_deref(), Arc::clone(runtime)).await
    }

    async fn order_list(runtime: &Arc<SessionRuntime>, params: Option<Value>) -> RpcResponse {
        let params = params.map(raw_params);
        handle_order_list(Some(RpcId::Num(1)), params.as_deref(), Arc::clone(runtime)).await
    }

    /// The service's own refusal of the JSON form `refusal`.
    fn refusal_of(refusal: Value) -> meerkat::WorkOrderRefusal {
        serde_json::from_value(refusal).expect("a refusal of the service")
    }

    /// A refused order call answers invalid params with the refusal as
    /// `data`: `work_order_refusal.code` is the refusal's stable code and
    /// its fields ride beside it.
    #[test]
    fn a_refused_order_call_carries_the_refusal_as_typed_data() {
        let unbound = meerkat::WorkOrderRefusal::ActorRequired;
        let code = unbound.code();
        let (rpc_code, data) = error_parts(&map_work_order_error(
            Some(RpcId::Num(1)),
            meerkat::WorkOrderError::from(unbound),
        ));
        assert_eq!(rpc_code, error::INVALID_PARAMS);
        assert_eq!(data, Some(json!({"work_order_refusal": {"code": code}})));
        assert_eq!(code, "actor_required");

        let missing = json!({"code": "order_not_found", "order_id": "order_0001"});
        let response =
            work_order_refusal_response(Some(RpcId::Num(2)), refusal_of(missing.clone()));
        let (rpc_code, data) = error_parts(&response);
        assert_eq!(rpc_code, error::INVALID_PARAMS);
        assert_eq!(data, Some(json!({"work_order_refusal": missing})));
        assert_eq!(
            response.error.as_ref().expect("error").message,
            "work order order_0001 not found"
        );

        // The data is the contracts envelope, and reads back as it.
        let read: meerkat_contracts::WorkOrderErrorData =
            serde_json::from_value(data.expect("data")).expect("the data is the wire envelope");
        assert_eq!(read.work_order_refusal.code(), "order_not_found");
    }

    /// The one refusal that is the host's alone never reaches a caller: no
    /// code, no data, and no word of the reason in the message.
    #[test]
    fn a_refusal_no_caller_may_see_is_answered_as_the_servers_fault() {
        let hidden = refusal_of(json!({"code": "authority_not_installed"}));
        let reason = hidden.to_string();
        let response =
            map_work_order_error(Some(RpcId::Num(1)), meerkat::WorkOrderError::from(hidden));
        assert_eq!(error_parts(&response), (error::INTERNAL_ERROR, None));
        let shown = serde_json::to_string(&response).expect("the response writes");
        for word in ["authority_not_installed", "installed", "governed"] {
            assert!(!shown.contains(word), "{word}: {shown}");
        }
        assert!(!shown.contains(&reason), "{shown}");
    }

    /// An order call that fails without a refusal keeps the mapping of the
    /// other `workgraph/*` methods, and a fault that is neither is the
    /// server's.
    #[test]
    fn an_order_call_error_that_is_no_refusal_keeps_the_workgraph_mapping() {
        let unsupported = meerkat::WorkOrderError::from(
            meerkat::WorkGraphError::UnsupportedBackend("memory".to_string()),
        );
        assert_eq!(
            error_parts(&map_work_order_error(Some(RpcId::Num(1)), unsupported)),
            (
                meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
                None
            )
        );
        let invalid = meerkat::WorkOrderError::from(meerkat::WorkGraphError::InvalidInput(
            "cursor".to_string(),
        ));
        assert_eq!(
            error_parts(&map_work_order_error(Some(RpcId::Num(2)), invalid)),
            (error::INVALID_PARAMS, None)
        );
        assert_eq!(
            error_parts(&map_work_order_error(
                Some(RpcId::Num(3)),
                meerkat::WorkOrderError::DigestMalformed
            )),
            (error::INTERNAL_ERROR, None)
        );
    }

    /// Both order reads refuse malformed params before the service is
    /// asked: no field of either request names a party, and a list is
    /// bounded like every other.
    #[tokio::test]
    async fn order_reads_refuse_malformed_params() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let runtime = workgraph_runtime(&temp);

        for params in [
            None,
            Some(json!({})),
            Some(json!({"order_id": ""})),
            Some(json!({"order_id": "order_0001", "actor": {"kind": "local"}})),
            Some(json!({"order_id": "order_0001", "mine": "holder"})),
        ] {
            let shown = format!("{params:?}");
            assert_eq!(
                error_parts(&order_get(&runtime, params).await),
                (error::INVALID_PARAMS, None),
                "workgraph/orders/get {shown}"
            );
        }

        for params in [
            json!({"limit": 1001}),
            json!({"offered_by": "liaison"}),
            json!({"states": ["levitating"]}),
            json!({"actor": {"kind": "local"}}),
        ] {
            let shown = params.to_string();
            assert_eq!(
                error_parts(&order_list(&runtime, Some(params)).await),
                (error::INVALID_PARAMS, None),
                "workgraph/orders/list {shown}"
            );
        }
    }

    /// This server binds no party on its WorkGraph service, and the handler
    /// invents none: both order reads answer the typed refusal
    /// `actor_required` and read nothing, whatever the request selects and
    /// whatever the store holds. No request field changes that.
    #[tokio::test]
    async fn the_plain_server_answers_actor_required_and_reads_nothing() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        assert!(
            runtime
                .workgraph_service()
                .expect("realm-scoped WorkGraph")
                .bound_actor()
                .is_none(),
            "the runtime's WorkGraph service is bound to no party"
        );
        let actor_required = (
            error::INVALID_PARAMS,
            Some(json!({"work_order_refusal": {"code": "actor_required"}})),
        );

        let get = order_get(&runtime, Some(json!({"order_id": "order_0001"}))).await;
        assert_eq!(error_parts(&get), actor_required, "workgraph/orders/get");

        for params in [
            None,
            Some(json!({})),
            Some(json!({"states": ["offered"]})),
            Some(json!({"mine": "acceptor"})),
            Some(json!({"mine": "holder", "limit": 5})),
            Some(json!({"realm_id": "realm-a", "namespace": "default"})),
        ] {
            let shown = format!("{params:?}");
            let list = order_list(&runtime, params).await;
            assert_eq!(
                error_parts(&list),
                actor_required,
                "workgraph/orders/list {shown}"
            );
        }
    }

    /// Where a host serves these methods over a service it bound to a
    /// party, the handler's own body answers that party's read: the read
    /// the service makes for it (how the order stood, and the key of an
    /// input only where the reader made it), an order it is no party of as
    /// one that does not exist, and nothing without a bound party.
    #[tokio::test]
    async fn a_service_a_host_bound_answers_the_read_made_for_that_party() {
        let service = meerkat::WorkGraphService::with_scope(
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            "realm-a",
            meerkat::WorkNamespace::default(),
        );
        let principal = |name: &str| meerkat::WorkOwnerKey::principal(name).expect("owner key");
        let bound = |name: &str| {
            service
                .clone()
                .bound_to(meerkat::WorkActor::host_principal(principal(name)).expect("actor"))
        };
        let (liaison, reviewer, outsider) =
            (bound("liaison"), bound("reviewer"), bound("outsider"));

        liaison
            .offer_order(
                meerkat::OfferWorkOrderRequest::assign(
                    meerkat::WorkOrderDesignation::local(principal("reviewer")),
                    meerkat::ProposedWorkItem::new("Write the release notes"),
                ),
                meerkat::WorkAdmissionKey::new("liaison-offer-key").expect("key"),
            )
            .await
            .expect("the offer commits");

        let everything = meerkat::WorkOrderFilter::default;
        let page =
            result_json(&order_list_response(Some(RpcId::Num(1)), &reviewer, everything()).await);
        assert_eq!(page["orders"].as_array().map(Vec::len), Some(1), "{page}");
        assert!(page.get("next_cursor").is_none(), "{page}");
        let read = &page["orders"][0];
        assert_eq!(read["state"], json!("offered"), "{page}");
        assert_eq!(read["standing"], json!("current"), "{page}");
        assert_eq!(read["decisions"][0]["step"], json!("offer"), "{page}");
        assert!(
            read["decisions"][0].get("identity").is_none(),
            "the acceptor does not read the key of the offerer's input: {page}"
        );
        let order_id = read["id"].as_str().expect("order id").to_string();
        let id = meerkat::WorkOrderId::new(order_id.clone()).expect("order id");

        let as_liaison = result_json(&order_get_response(Some(RpcId::Num(2)), &liaison, &id).await);
        assert_eq!(as_liaison["id"], json!(order_id), "{as_liaison}");
        assert_eq!(
            as_liaison["decisions"][0]["identity"]["key"],
            json!("liaison-offer-key"),
            "the offerer reads the key of its own input: {as_liaison}"
        );

        // A party of no order: the order answers as one that does not
        // exist, and its page is empty.
        let hidden = order_get_response(Some(RpcId::Num(3)), &outsider, &id).await;
        assert_eq!(
            error_parts(&hidden),
            (
                error::INVALID_PARAMS,
                Some(json!({
                    "work_order_refusal": {"code": "order_not_found", "order_id": order_id}
                }))
            )
        );
        assert_eq!(
            result_json(&order_list_response(Some(RpcId::Num(4)), &outsider, everything()).await),
            json!({"orders": []})
        );

        // The same store through a service bound to no party: nothing.
        let actor_required = (
            error::INVALID_PARAMS,
            Some(json!({"work_order_refusal": {"code": "actor_required"}})),
        );
        assert_eq!(
            error_parts(&order_get_response(Some(RpcId::Num(5)), &service, &id).await),
            actor_required
        );
        assert_eq!(
            error_parts(&order_list_response(Some(RpcId::Num(6)), &service, everything()).await),
            actor_required
        );
    }

    /// The operator's read reaches this RPC through the host's binding and
    /// nothing wider: a service the host bound to a principal AND marked as
    /// an operator answers `workgraph/orders/get` for one order it is no
    /// party of, by its id; the same principal without the mark gets
    /// `order_not_found`; and the mark lists nothing (`workgraph/orders/list`
    /// stays the party's own). No request field sets the mark.
    #[tokio::test]
    async fn an_operator_the_host_marked_reads_one_order_by_id_and_lists_none() {
        let service = meerkat::WorkGraphService::with_scope(
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            "realm-a",
            meerkat::WorkNamespace::default(),
        );
        let principal = |name: &str| meerkat::WorkOwnerKey::principal(name).expect("owner key");
        let bound = |name: &str| {
            service
                .clone()
                .bound_to(meerkat::WorkActor::host_principal(principal(name)).expect("actor"))
        };
        let liaison = bound("liaison");
        liaison
            .offer_order(
                meerkat::OfferWorkOrderRequest::assign(
                    meerkat::WorkOrderDesignation::local(principal("reviewer")),
                    meerkat::ProposedWorkItem::new("Write the release notes"),
                ),
                meerkat::WorkAdmissionKey::new("liaison-offer-key").expect("key"),
            )
            .await
            .expect("the offer commits");
        let everything = meerkat::WorkOrderFilter::default;
        let page =
            result_json(&order_list_response(Some(RpcId::Num(1)), &liaison, everything()).await);
        let order_id = page["orders"][0]["id"]
            .as_str()
            .expect("order id")
            .to_string();
        let id = meerkat::WorkOrderId::new(order_id.clone()).expect("order id");

        // "ops" is no party of the order. Unmarked, it is nobody.
        let ops = bound("ops");
        assert_eq!(
            error_parts(&order_get_response(Some(RpcId::Num(2)), &ops, &id).await),
            (
                error::INVALID_PARAMS,
                Some(json!({
                    "work_order_refusal": {"code": "order_not_found", "order_id": order_id}
                }))
            )
        );

        // Marked by the host at binding: the one order by its id, as a
        // party reads it (no key of another party's input), and no list.
        let operator = bound("ops").as_order_operator();
        let read = result_json(&order_get_response(Some(RpcId::Num(3)), &operator, &id).await);
        assert_eq!(read["id"], json!(order_id), "{read}");
        assert_eq!(read["standing"], json!("current"), "{read}");
        assert!(
            read["decisions"][0].get("identity").is_none(),
            "the operator made no input on this order: {read}"
        );
        assert_eq!(
            result_json(&order_list_response(Some(RpcId::Num(4)), &operator, everything()).await),
            json!({"orders": []}),
            "an operator lists nothing it is no party of"
        );

        // The plain server's service carries no mark, and a request that
        // tries to name one is refused before the service is asked.
        let temp = tempfile::TempDir::new().expect("temp dir");
        let runtime = workgraph_runtime(&temp);
        assert!(
            !runtime
                .workgraph_service()
                .expect("realm-scoped WorkGraph")
                .is_order_operator()
        );
        let named = order_get(
            &runtime,
            Some(json!({"order_id": order_id, "operator": true})),
        )
        .await;
        assert_eq!(error_parts(&named), (error::INVALID_PARAMS, None));
    }
}
